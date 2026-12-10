//! Immutable, owned host payloads with affine shared edges.
//!
//! These concrete schema identities validate this component's actual storage. They
//! are not compiler TypeIds, source witnesses, an erased ABI, or target authority.
//! Constructed schemas are generative, retained identities, not structurally
//! interned. Built-in scalar/text/byte/buffer schemas compare by kind. No address escapes
//! as a persisted identity. Construction and moves never copy descendants.
//! Recursive nominal source types require a separate checked adapter.
//!
//! Primitive scalar/text/bytes/buffer data stays inline without a carrier allocation.
//! Aggregate and edge nodes preallocate boxed continuation slots before publication.
//! Final release drains initialized fields in reverse order without allocation or
//! recursive descent. Typed host retirement guards keep implicit weak obligations
//! alive throughout nested teardown. No payload accepts arbitrary Rust destructors.
//!
//! `LocalPayload`, including atomic-local and typed empty weak edges, cannot cross
//! threads. `TransferPayload` contains only genuinely Send + Sync immutable data.
//! No descriptor or runtime assertion grants Rust thread traits.
//!
//! ```compile_fail
//! use khan::shared_payload::{Limits, LocalPayload, ScalarValue};
//! let value = LocalPayload::scalar(ScalarValue::I64(1), Limits::default()).unwrap();
//! std::thread::spawn(move || drop(value));
//! ```
//!
//! ```compile_fail
//! use khan::shared_payload::{AtomicLocalStrong, Limits, LocalPayload, ScalarValue};
//! let value = LocalPayload::scalar(ScalarValue::I64(1), Limits::default()).unwrap();
//! let owner = AtomicLocalStrong::new(value, Limits::default()).unwrap();
//! std::thread::spawn(move || drop(owner));
//! ```
//!
//! ```compile_fail
//! use khan::shared_payload::{AtomicLocalWeak, PayloadType};
//! let weak = AtomicLocalWeak::empty(PayloadType::text()).unwrap();
//! std::thread::spawn(move || drop(weak));
//! ```
//!
//! ```compile_fail
//! use khan::shared_payload::{LocalWeak, PayloadType};
//! let weak = LocalWeak::empty(PayloadType::bytes()).unwrap();
//! std::thread::spawn(move || drop(weak));
//! ```
//!
//! ```compile_fail
//! use khan::shared_payload::{AtomicStrong, Limits, ScalarValue, TransferPayload};
//! let value = TransferPayload::scalar(ScalarValue::I64(1), Limits::default()).unwrap();
//! let owner = AtomicStrong::new(value, Limits::default()).unwrap();
//! let duplicate = owner.clone(); // Payload obligations require explicit retain.
//! ```

use crate::shared_runtime as host;
use std::alloc::{Layout, alloc};
use std::fmt;
use std::mem::size_of;

/// Admission limits apply before allocation, traversal, or an ownership claim.
/// Bytes charge owned heap capacities and newly admitted schema/control storage,
/// not allocator overhead or already-shared pointees. Type-node counts are cached
/// logical schema sizes, including inactive variant alternatives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_nodes: usize,
    pub max_bytes: usize,
    pub max_type_nodes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_nodes: 1_000_000,
            max_bytes: 64 * 1024 * 1024,
            max_type_nodes: 1_000_000,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Overflow,
    NodeLimit,
    ByteLimit,
    TypeLimit,
    Allocation,
    TypeMismatch,
    ShapeMismatch,
    InvalidVariant,
    NotTransferable,
    NotAggregate,
    NotLeaf,
    NotUnique,
}

/// A rejected destructive operation returns the original obligations, without retain.
#[derive(Debug)]
pub struct Rejected<T> {
    pub error: Error,
    pub input: T,
}

impl<T> Rejected<T> {
    fn new(error: Error, input: T) -> Self {
        Self { error, input }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScalarKind {
    Unit,
    Bool,
    I32,
    I64,
    F32,
    F64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScalarValue {
    Unit,
    Bool(bool),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
}

impl ScalarValue {
    pub fn kind(self) -> ScalarKind {
        match self {
            Self::Unit => ScalarKind::Unit,
            Self::Bool(_) => ScalarKind::Bool,
            Self::I32(_) => ScalarKind::I32,
            Self::I64(_) => ScalarKind::I64,
            Self::F32(_) => ScalarKind::F32,
            Self::F64(_) => ScalarKind::F64,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Local,
    Atomic,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strength {
    Strong,
    Weak,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayloadKind {
    Scalar(ScalarKind),
    Text,
    Bytes,
    BufferI64,
    Record,
    Variant,
    Shared(Family, Strength),
}

#[path = "shared_payload_schema.rs"]
mod schema;
pub use schema::{
    FieldTypes, PayloadSchema, PayloadType, PayloadTypeRef, SchemaDefinition, SchemaError,
    SchemaLimits,
};
use schema::{TypeArena, TypeStats};

fn checked_add(a: usize, b: usize) -> Result<usize, Error> {
    a.checked_add(b).ok_or(Error::Overflow)
}
fn checked_mul(a: usize, b: usize) -> Result<usize, Error> {
    a.checked_mul(b).ok_or(Error::Overflow)
}
fn check_bytes(bytes: usize, limits: Limits) -> Result<(), Error> {
    if bytes > limits.max_bytes {
        Err(Error::ByteLimit)
    } else {
        Ok(())
    }
}
fn check_type_nodes(nodes: usize, limits: Limits) -> Result<(), Error> {
    if nodes > limits.max_type_nodes {
        Err(Error::TypeLimit)
    } else {
        Ok(())
    }
}
fn check_type_work(count: usize, element_size: usize, limits: Limits) -> Result<(), Error> {
    check_type_nodes(checked_add(count, 1)?, limits)?;
    check_bytes(
        checked_add(
            checked_mul(count, element_size)?,
            host::AtomicShared::<TypeArena>::allocation_size(),
        )?,
        limits,
    )
}
fn type_stats<'a>(
    children: impl Iterator<Item = &'a PayloadType>,
    limits: Limits,
) -> Result<TypeStats, Error> {
    let mut stats = TypeStats {
        nodes: 1,
        transferable: true,
    };
    for child in children {
        let child = TypeStats {
            nodes: child.logical_nodes(),
            transferable: child.is_transferable(),
        };
        stats.nodes = checked_add(stats.nodes, child.nodes)?;
        check_type_nodes(stats.nodes, limits)?;
        stats.transferable &= child.transferable;
    }
    check_type_nodes(stats.nodes, limits)?;
    Ok(stats)
}

/// Local mode never acquires Send/Sync, including for scalar or empty carriers.
#[derive(Debug)]
pub struct Confined;
/// Transfer mode has only native Rust Send + Sync storage and atomic edges.
#[derive(Debug)]
pub struct Transferable;

/// Sealed carrier modes. External code cannot add an arbitrary Rust payload type.
pub trait Mode: private::Engine {}
impl Mode for Confined {}
impl Mode for Transferable {}

pub type LocalPayload = Payload<Confined>;
pub type TransferPayload = Payload<Transferable>;

/// Affine immutable carrier. No Clone, Copy, mutable projection, or user Drop value.
#[must_use]
pub struct Payload<M: Mode> {
    storage: Option<Representation<M>>,
}

enum Representation<M: Mode> {
    Inline(Inline<M>),
    Tree(Box<Storage<M>>),
}

// Only primitive data or a destructively emptied Vacant value may live inline.
// These variants never own a recursive resource obligation.
struct Inline<M: Mode> {
    ty: PayloadType,
    data: Data<M>,
    footprint: Footprint,
    #[cfg(test)]
    completion_label: Option<usize>,
}

struct Storage<M: Mode> {
    ty: PayloadType,
    data: Data<M>,
    footprint: Footprint,
    parent: Option<Box<Storage<M>>>,
    retirement: Option<M::Retired>,
    #[cfg(test)]
    completion_label: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
struct Footprint {
    nodes: usize,
    bytes: usize,
}

enum Data<M: Mode> {
    Vacant,
    Scalar(ScalarValue),
    Text(String),
    Bytes(Vec<u8>),
    Buffer(Vec<i64>),
    Fields {
        tag: Option<usize>,
        values: Vec<Payload<M>>,
    },
    Edge(M::Edge),
}

/// The actual owned leaf returned by destructive extraction.
#[derive(Debug)]
pub enum Leaf<M: Mode> {
    Scalar(ScalarValue),
    Text(String),
    Bytes(Vec<u8>),
    Buffer(Vec<i64>),
    Edge(M::Edge),
}

impl<M: Mode> fmt::Debug for Payload<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Payload")
            .field("type", &self.ty())
            .field("footprint", &self.footprint())
            .finish()
    }
}

fn try_box<T>(value: T) -> Result<Box<T>, T> {
    // Storage is nonzero-sized. Allocate before moving any incoming obligation.
    let layout = Layout::new::<T>();
    assert!(layout.size() != 0);
    let raw = unsafe { alloc(layout) }.cast::<T>();
    if raw.is_null() {
        return Err(value);
    }
    unsafe {
        raw.write(value);
        Ok(Box::from_raw(raw))
    }
}

impl<M: Mode> Payload<M> {
    #[cfg(test)]
    fn storage(&self) -> &Storage<M> {
        match self.storage.as_ref().unwrap() {
            Representation::Tree(storage) => storage,
            Representation::Inline(_) => panic!("primitive has no tree storage"),
        }
    }
    pub fn ty(&self) -> &PayloadType {
        match self.storage.as_ref().unwrap() {
            Representation::Inline(storage) => &storage.ty,
            Representation::Tree(storage) => &storage.ty,
        }
    }
    fn footprint(&self) -> Footprint {
        match self.storage.as_ref().unwrap() {
            Representation::Inline(storage) => storage.footprint,
            Representation::Tree(storage) => storage.footprint,
        }
    }
    fn data(&self) -> &Data<M> {
        match self.storage.as_ref().unwrap() {
            Representation::Inline(storage) => &storage.data,
            Representation::Tree(storage) => &storage.data,
        }
    }
    fn data_mut(&mut self) -> &mut Data<M> {
        match self.storage.as_mut().unwrap() {
            Representation::Inline(storage) => &mut storage.data,
            Representation::Tree(storage) => &mut storage.data,
        }
    }
    pub fn view(&self) -> PayloadRef<'_, M> {
        PayloadRef { value: self }
    }

    /// Compiler-private conversion shell. Schema and footprint admission, plus
    /// every continuation allocation, precede movement of an affine source leaf.
    /// Vacant shells own no source obligation and use the ordinary iterative drain.
    pub(crate) fn reserve_leaf(
        ty: PayloadType,
        owned_bytes: usize,
        limits: Limits,
    ) -> Result<Self, Error> {
        if matches!(ty.kind(), PayloadKind::Record | PayloadKind::Variant) {
            return Err(Error::TypeMismatch);
        }
        Self::build(
            ty,
            Data::Vacant,
            Footprint {
                nodes: 1,
                bytes: checked_add(owned_bytes, size_of::<Storage<M>>())?,
            },
            limits,
        )
        .map_err(|rejected| rejected.error)
    }

    /// Used only while an admitted conversion shell remains unpublished.
    /// The caller has checked exact leaf type and capacity before the first move.
    pub(crate) fn fill_reserved_leaf(&mut self, leaf: Leaf<M>) {
        assert!(matches!(self.data(), Data::Vacant));
        let (kind, bytes) = match &leaf {
            Leaf::Scalar(value) => (PayloadKind::Scalar(value.kind()), 0),
            Leaf::Text(value) => (PayloadKind::Text, value.capacity()),
            Leaf::Bytes(value) => (PayloadKind::Bytes, value.capacity()),
            Leaf::Buffer(value) => (
                PayloadKind::BufferI64,
                checked_mul(value.capacity(), size_of::<i64>())
                    .expect("reserved buffer capacity passed preflight"),
            ),
            Leaf::Edge(edge) => {
                let (family, strength, payload) = M::edge_type(edge);
                assert_eq!(self.ty().shared_payload_type(), Some(payload.as_ref()));
                (PayloadKind::Shared(family, strength), 0)
            }
        };
        assert_eq!(self.ty().kind(), kind);
        assert!(bytes <= self.footprint().bytes);
        *self.data_mut() = match leaf {
            Leaf::Scalar(value) => Data::Scalar(value),
            Leaf::Text(value) => Data::Text(value),
            Leaf::Bytes(value) => Data::Bytes(value),
            Leaf::Buffer(value) => Data::Buffer(value),
            Leaf::Edge(value) => Data::Edge(value),
        };
    }

    pub(crate) fn reserved_field_mut(&mut self, index: usize) -> &mut Self {
        let Data::Fields { values, .. } = self.data_mut() else {
            unreachable!("conversion shell has an admitted aggregate shape")
        };
        &mut values[index]
    }

    pub(crate) fn reserved_bytes(&self) -> usize {
        self.footprint().bytes
    }

    fn check(&self, limits: Limits) -> Result<(), Error> {
        check_footprint(self.footprint(), self.ty(), limits)
    }

    fn build(
        ty: PayloadType,
        data: Data<M>,
        footprint: Footprint,
        limits: Limits,
    ) -> Result<Self, Rejected<Data<M>>> {
        if let Err(error) = check_footprint(footprint, &ty, limits) {
            return Err(Rejected::new(error, data));
        }
        if !M::ALLOW_LOCAL && !ty.is_transferable() {
            return Err(Rejected::new(Error::NotTransferable, data));
        }
        if matches!(
            data,
            Data::Scalar(_) | Data::Text(_) | Data::Bytes(_) | Data::Buffer(_)
        ) {
            return Ok(Self {
                storage: Some(Representation::Inline(Inline {
                    ty,
                    data,
                    footprint,
                    #[cfg(test)]
                    completion_label: None,
                })),
            });
        }
        let storage = Storage {
            ty,
            data,
            footprint,
            parent: None,
            retirement: None,
            #[cfg(test)]
            completion_label: None,
        };
        match try_box(storage) {
            Ok(storage) => Ok(Self {
                storage: Some(Representation::Tree(storage)),
            }),
            Err(storage) => Err(Rejected::new(Error::Allocation, storage.data)),
        }
    }

    pub fn scalar(value: ScalarValue, limits: Limits) -> Result<Self, Rejected<ScalarValue>> {
        Self::build(
            PayloadType::scalar(value.kind()),
            Data::Scalar(value),
            leaf_footprint(0),
            limits,
        )
        .map_err(|rejected| Rejected::new(rejected.error, value))
    }

    pub fn text(value: String, limits: Limits) -> Result<Self, Rejected<String>> {
        let footprint = leaf_footprint(value.capacity());
        Self::build(PayloadType::text(), Data::Text(value), footprint, limits).map_err(|rejected| {
            let Data::Text(value) = rejected.input else {
                unreachable!()
            };
            Rejected::new(rejected.error, value)
        })
    }

    pub fn bytes(value: Vec<u8>, limits: Limits) -> Result<Self, Rejected<Vec<u8>>> {
        let footprint = leaf_footprint(value.capacity());
        Self::build(PayloadType::bytes(), Data::Bytes(value), footprint, limits).map_err(
            |rejected| {
                let Data::Bytes(value) = rejected.input else {
                    unreachable!()
                };
                Rejected::new(rejected.error, value)
            },
        )
    }

    pub fn buffer_i64(value: Vec<i64>, limits: Limits) -> Result<Self, Rejected<Vec<i64>>> {
        let footprint = match checked_mul(value.capacity(), size_of::<i64>())
            .and_then(branch_footprint_checked::<M>)
        {
            Ok(footprint) => footprint,
            Err(error) => return Err(Rejected::new(error, value)),
        };
        Self::build(
            PayloadType::buffer_i64(),
            Data::Buffer(value),
            footprint,
            limits,
        )
        .map_err(|rejected| {
            let Data::Buffer(value) = rejected.input else {
                unreachable!()
            };
            Rejected::new(rejected.error, value)
        })
    }

    pub fn record(
        ty: PayloadType,
        fields: Vec<Self>,
        limits: Limits,
    ) -> Result<Self, Rejected<Vec<Self>>> {
        Self::aggregate(ty, None, fields, limits)
    }

    pub fn variant(
        ty: PayloadType,
        tag: usize,
        fields: Vec<Self>,
        limits: Limits,
    ) -> Result<Self, Rejected<Vec<Self>>> {
        Self::aggregate(ty, Some(tag), fields, limits)
    }

    fn aggregate(
        ty: PayloadType,
        tag: Option<usize>,
        fields: Vec<Self>,
        limits: Limits,
    ) -> Result<Self, Rejected<Vec<Self>>> {
        let preflight = (|| {
            check_type_nodes(ty.logical_nodes(), limits)?;
            if !M::ALLOW_LOCAL && !ty.is_transferable() {
                return Err(Error::NotTransferable);
            }
            let expected = ty.field_types(tag).ok_or(if tag.is_some() {
                Error::InvalidVariant
            } else {
                Error::TypeMismatch
            })?;
            if expected.len() != fields.len() {
                return Err(Error::ShapeMismatch);
            }
            if fields.len() > limits.max_nodes {
                return Err(Error::NodeLimit);
            }
            let mut footprint =
                branch_footprint_checked::<M>(checked_mul(fields.capacity(), size_of::<Self>())?)?;
            for (field, expected) in fields.iter().zip(expected.iter()) {
                if field.ty().as_ref() != expected {
                    return Err(Error::TypeMismatch);
                }
                footprint.nodes = checked_add(footprint.nodes, field.footprint().nodes)?;
                footprint.bytes = checked_add(footprint.bytes, field.footprint().bytes)?;
                check_footprint(footprint, &ty, limits)?;
            }
            check_footprint(footprint, &ty, limits)?;
            Ok(footprint)
        })();
        let footprint = match preflight {
            Ok(footprint) => footprint,
            Err(error) => return Err(Rejected::new(error, fields)),
        };
        Self::build(
            ty,
            Data::Fields {
                tag,
                values: fields,
            },
            footprint,
            limits,
        )
        .map_err(|rejected| {
            let Data::Fields { values, .. } = rejected.input else {
                unreachable!()
            };
            Rejected::new(rejected.error, values)
        })
    }

    /// Validates an actual edge's family, strength and exact payload identity.
    pub fn edge(ty: PayloadType, edge: M::Edge, limits: Limits) -> Result<Self, Rejected<M::Edge>> {
        let (family, strength, payload) = M::edge_type(&edge);
        if ty.kind() != PayloadKind::Shared(family, strength)
            || ty.shared_payload_type() != Some(payload.as_ref())
        {
            return Err(Rejected::new(Error::TypeMismatch, edge));
        }
        Self::build(
            ty,
            Data::Edge(edge),
            Footprint {
                nodes: 1,
                bytes: size_of::<Storage<M>>(),
            },
            limits,
        )
        .map_err(|rejected| {
            let Data::Edge(edge) = rejected.input else {
                unreachable!()
            };
            Rejected::new(rejected.error, edge)
        })
    }

    /// Region promotion: an exact deep copy of this immutable tree, preserving every
    /// schema identity, scalar bit pattern, text/byte/buffer content, active variant
    /// and aggregate shape. Shared edges are retained, never copied, so the copy
    /// names the same payloads. The original is untouched and remains owned by its
    /// holder. Admission against `limits` and every allocation precede publication;
    /// on failure no copy exists, all retains made so far are released, and the
    /// source is unchanged. Traversal is iterative: depth is bounded by `max_nodes`,
    /// never by the Rust stack.
    pub fn promote(&self, limits: Limits) -> Result<Self, Error> {
        struct Frame<'a, M: Mode> {
            node: PayloadRef<'a, M>,
            next: usize,
            count: usize,
            done: Vec<Payload<M>>,
        }
        fn frame<M: Mode>(node: PayloadRef<'_, M>, count: usize) -> Result<Frame<'_, M>, Error> {
            let mut done = Vec::new();
            done.try_reserve_exact(count)
                .map_err(|_| Error::Allocation)?;
            Ok(Frame {
                node,
                next: 0,
                count,
                done,
            })
        }
        fn leaf<M: Mode>(node: PayloadRef<'_, M>, limits: Limits) -> Result<Payload<M>, Error> {
            if let Some(value) = node.scalar() {
                return Payload::scalar(value, limits).map_err(|r| r.error);
            }
            if let Some(text) = node.text() {
                let mut copy = String::new();
                copy.try_reserve_exact(text.len())
                    .map_err(|_| Error::Allocation)?;
                copy.push_str(text);
                return Payload::text(copy, limits).map_err(|r| r.error);
            }
            if let Some(bytes) = node.bytes() {
                let mut copy = Vec::new();
                copy.try_reserve_exact(bytes.len())
                    .map_err(|_| Error::Allocation)?;
                copy.extend_from_slice(bytes);
                return Payload::bytes(copy, limits).map_err(|r| r.error);
            }
            if let Some(buffer) = node.buffer_i64() {
                let mut copy = Vec::new();
                copy.try_reserve_exact(buffer.len())
                    .map_err(|_| Error::Allocation)?;
                copy.extend_from_slice(buffer);
                return Payload::buffer_i64(copy, limits).map_err(|r| r.error);
            }
            if let Some(edge) = node.edge() {
                return Payload::edge(node.ty().clone(), M::retain_edge(edge), limits)
                    .map_err(|r| r.error);
            }
            Err(Error::NotLeaf)
        }
        self.check(limits)?;
        let root = self.view();
        let mut stack = Vec::new();
        match root.field_count() {
            None => return leaf(root, limits),
            Some(count) => stack.push(frame(root, count)?),
        }
        loop {
            let top = stack.last_mut().expect("promotion stack holds the root");
            if top.next < top.count {
                let child = top.node.field(top.next).ok_or(Error::ShapeMismatch)?;
                top.next += 1;
                if let Some(count) = child.field_count() {
                    stack.try_reserve(1).map_err(|_| Error::Allocation)?;
                    stack.push(frame(child, count)?);
                } else {
                    top.done.push(leaf(child, limits)?);
                }
                continue;
            }
            let finished = stack.pop().expect("a frame was just inspected");
            let ty = finished.node.ty().clone();
            let built = match finished.node.variant_tag() {
                Some(tag) => Payload::variant(ty, tag, finished.done, limits),
                None => Payload::record(ty, finished.done, limits),
            }
            .map_err(|rejected| rejected.error)?;
            match stack.last_mut() {
                Some(parent) => parent.done.push(built),
                None => return Ok(built),
            }
        }
    }

    /// Preflights the entire owned shape before moving out the initialized fields.
    /// The returned vector is the existing allocation; no staging follows commit.
    pub fn into_fields(mut self, limits: Limits) -> Result<Vec<Self>, Rejected<Self>> {
        if let Err(error) = self.check(limits) {
            return Err(Rejected::new(error, self));
        }
        if !matches!(self.data(), Data::Fields { .. }) {
            return Err(Rejected::new(Error::NotAggregate, self));
        }
        let data = std::mem::replace(self.data_mut(), Data::Vacant);
        let Data::Fields { values, .. } = data else {
            unreachable!()
        };
        Ok(values)
    }

    pub fn into_leaf(mut self, limits: Limits) -> Result<Leaf<M>, Rejected<Self>> {
        if let Err(error) = self.check(limits) {
            return Err(Rejected::new(error, self));
        }
        if matches!(self.data(), Data::Fields { .. }) {
            return Err(Rejected::new(Error::NotLeaf, self));
        }
        let data = std::mem::replace(self.data_mut(), Data::Vacant);
        Ok(match data {
            Data::Scalar(value) => Leaf::Scalar(value),
            Data::Text(value) => Leaf::Text(value),
            Data::Bytes(value) => Leaf::Bytes(value),
            Data::Buffer(value) => Leaf::Buffer(value),
            Data::Edge(value) => Leaf::Edge(value),
            _ => unreachable!(),
        })
    }
}

fn leaf_footprint(bytes: usize) -> Footprint {
    Footprint { nodes: 1, bytes }
}
fn branch_footprint_checked<M: Mode>(extra: usize) -> Result<Footprint, Error> {
    Ok(Footprint {
        nodes: 1,
        bytes: checked_add(size_of::<Storage<M>>(), extra)?,
    })
}
fn check_footprint(footprint: Footprint, ty: &PayloadType, limits: Limits) -> Result<(), Error> {
    if footprint.nodes > limits.max_nodes {
        return Err(Error::NodeLimit);
    }
    check_bytes(footprint.bytes, limits)?;
    check_type_nodes(ty.logical_nodes(), limits)
}

/// Immutable projection borrows the exact owning obligation; it never retains.
pub struct PayloadRef<'a, M: Mode> {
    value: &'a Payload<M>,
}
impl<M: Mode> Copy for PayloadRef<'_, M> {}
impl<M: Mode> Clone for PayloadRef<'_, M> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<'a, M: Mode> PayloadRef<'a, M> {
    pub fn ty(self) -> &'a PayloadType {
        self.value.ty()
    }
    pub fn scalar(self) -> Option<ScalarValue> {
        match self.value.data() {
            Data::Scalar(value) => Some(*value),
            _ => None,
        }
    }
    pub fn text(self) -> Option<&'a str> {
        match self.value.data() {
            Data::Text(value) => Some(value.as_str()),
            _ => None,
        }
    }
    pub fn bytes(self) -> Option<&'a [u8]> {
        match self.value.data() {
            Data::Bytes(value) => Some(value.as_slice()),
            _ => None,
        }
    }
    pub fn buffer_i64(self) -> Option<&'a [i64]> {
        match self.value.data() {
            Data::Buffer(value) => Some(value.as_slice()),
            _ => None,
        }
    }
    pub fn field(self, index: usize) -> Option<Self> {
        match self.value.data() {
            Data::Fields { values, .. } => values.get(index).map(|value| Self { value }),
            _ => None,
        }
    }
    pub fn field_count(self) -> Option<usize> {
        match self.value.data() {
            Data::Fields { values, .. } => Some(values.len()),
            _ => None,
        }
    }
    pub fn variant_tag(self) -> Option<usize> {
        match self.value.data() {
            Data::Fields { tag, .. } => *tag,
            _ => None,
        }
    }
    pub fn edge(self) -> Option<&'a M::Edge> {
        match self.value.data() {
            Data::Edge(edge) => Some(edge),
            _ => None,
        }
    }
    pub(crate) fn reserved_bytes(self) -> usize {
        self.value.footprint().bytes
    }
    pub(crate) fn admit(self, limits: Limits) -> Result<(), Error> {
        self.value.check(limits)
    }
}

// The only recursive storage links are already allocated before teardown starts.
// A parent box or retired host block remains owned until its final child completes.
fn drain<M: Mode>(mut current: Box<Storage<M>>) {
    loop {
        let child = match &mut current.data {
            Data::Fields { values, .. } => loop {
                let Some(mut value) = values.pop() else {
                    break None;
                };
                match value.storage.take().unwrap() {
                    Representation::Inline(storage) => finish_inline(storage),
                    Representation::Tree(storage) => break Some(storage),
                }
            },
            Data::Edge(_) => {
                let Data::Edge(edge) = std::mem::replace(&mut current.data, Data::Vacant) else {
                    unreachable!()
                };
                M::retire(edge).and_then(take_retired_storage::<M>)
            }
            _ => None,
        };
        if let Some(mut child) = child {
            child.parent = Some(current);
            current = child;
        } else {
            let parent = current.parent.take();
            let retired = current.retirement.take();
            // Aggregate vectors are empty, edges removed, continuations detached.
            // Text/bytes/buffers and schema metadata have no user destructor callbacks.
            #[cfg(test)]
            if let Some(label) = current.completion_label {
                tests::record_teardown(label);
            }
            drop(current);
            drop(retired);
            match parent {
                Some(next) => current = next,
                None => break,
            }
        }
    }
}

impl<M: Mode> Drop for Payload<M> {
    fn drop(&mut self) {
        match self.storage.take() {
            Some(Representation::Inline(storage)) => finish_inline(storage),
            Some(Representation::Tree(storage)) => drain(storage),
            None => {}
        }
    }
}

fn finish_inline<M: Mode>(storage: Inline<M>) {
    #[cfg(test)]
    if let Some(label) = storage.completion_label {
        tests::record_teardown(label);
    }
    drop(storage);
}

fn take_retired_storage<M: Mode>(mut retired: M::Retired) -> Option<Box<Storage<M>>> {
    match M::retired_payload(&mut retired).storage.take().unwrap() {
        Representation::Inline(storage) => {
            finish_inline(storage);
            drop(retired);
            None
        }
        Representation::Tree(mut storage) => {
            storage.retirement = Some(retired);
            Some(storage)
        }
    }
}

fn drain_retired<M: Mode>(retired: M::Retired) {
    if let Some(storage) = take_retired_storage::<M>(retired) {
        drain(storage);
    }
}

#[derive(Debug)]
pub enum ConfinedEdge {
    LocalStrong(LocalStrong),
    LocalWeak(LocalWeak),
    AtomicStrong(AtomicLocalStrong),
    AtomicWeak(AtomicLocalWeak),
    TransferStrong(AtomicStrong),
    TransferWeak(AtomicWeak),
}
#[derive(Debug)]
pub enum TransferEdge {
    Strong(AtomicStrong),
    Weak(AtomicWeak),
}

#[doc(hidden)]
pub struct ConfinedRetirement {
    inner: ConfinedRetirementInner,
}
enum ConfinedRetirementInner {
    Local(host::LocalRetired<LocalPayload>),
    Atomic(host::AtomicRetired<LocalPayload>),
}
#[doc(hidden)]
pub struct TransferRetirement {
    inner: host::AtomicRetired<TransferPayload>,
}

mod private {
    use super::*;
    pub trait Engine: Sized {
        type Edge: fmt::Debug;
        type Retired;
        const ALLOW_LOCAL: bool;
        fn edge_type(edge: &Self::Edge) -> (Family, Strength, &PayloadType);
        fn retire(edge: Self::Edge) -> Option<Self::Retired>;
        fn retain_edge(edge: &Self::Edge) -> Self::Edge;
        fn retired_payload(retired: &mut Self::Retired) -> &mut Payload<Self>
        where
            Self: Mode;
    }
}

impl private::Engine for Confined {
    type Edge = ConfinedEdge;
    type Retired = ConfinedRetirement;
    const ALLOW_LOCAL: bool = true;
    fn edge_type(edge: &Self::Edge) -> (Family, Strength, &PayloadType) {
        match edge {
            ConfinedEdge::LocalStrong(value) => (Family::Local, Strength::Strong, value.ty()),
            ConfinedEdge::LocalWeak(value) => (Family::Local, Strength::Weak, value.ty()),
            ConfinedEdge::AtomicStrong(value) => (Family::Atomic, Strength::Strong, value.ty()),
            ConfinedEdge::AtomicWeak(value) => (Family::Atomic, Strength::Weak, value.ty()),
            ConfinedEdge::TransferStrong(value) => (Family::Atomic, Strength::Strong, value.ty()),
            ConfinedEdge::TransferWeak(value) => (Family::Atomic, Strength::Weak, value.ty()),
        }
    }
    fn retire(edge: Self::Edge) -> Option<Self::Retired> {
        match edge {
            ConfinedEdge::LocalStrong(mut value) => {
                value
                    .owner
                    .take()
                    .unwrap()
                    .retire()
                    .map(|inner| ConfinedRetirement {
                        inner: ConfinedRetirementInner::Local(inner),
                    })
            }
            ConfinedEdge::AtomicStrong(mut value) => {
                value
                    .owner
                    .take()
                    .unwrap()
                    .retire()
                    .map(|inner| ConfinedRetirement {
                        inner: ConfinedRetirementInner::Atomic(inner),
                    })
            }
            // Transfer graphs cannot contain local edges, so this adds one bounded
            // engine boundary, never recursive alternating local/transfer descent.
            ConfinedEdge::TransferStrong(value) => {
                drop(value);
                None
            }
            ConfinedEdge::LocalWeak(value) => {
                drop(value);
                None
            }
            ConfinedEdge::AtomicWeak(value) => {
                drop(value);
                None
            }
            ConfinedEdge::TransferWeak(value) => {
                drop(value);
                None
            }
        }
    }
    fn retain_edge(edge: &Self::Edge) -> Self::Edge {
        match edge {
            ConfinedEdge::LocalStrong(value) => ConfinedEdge::LocalStrong(value.retain()),
            ConfinedEdge::LocalWeak(value) => ConfinedEdge::LocalWeak(value.retain()),
            ConfinedEdge::AtomicStrong(value) => ConfinedEdge::AtomicStrong(value.retain()),
            ConfinedEdge::AtomicWeak(value) => ConfinedEdge::AtomicWeak(value.retain()),
            ConfinedEdge::TransferStrong(value) => ConfinedEdge::TransferStrong(value.retain()),
            ConfinedEdge::TransferWeak(value) => ConfinedEdge::TransferWeak(value.retain()),
        }
    }
    fn retired_payload(retired: &mut Self::Retired) -> &mut LocalPayload {
        match &mut retired.inner {
            ConfinedRetirementInner::Local(inner) => inner.payload_mut(),
            ConfinedRetirementInner::Atomic(inner) => inner.payload_mut(),
        }
    }
}
impl private::Engine for Transferable {
    type Edge = TransferEdge;
    type Retired = TransferRetirement;
    const ALLOW_LOCAL: bool = false;
    fn edge_type(edge: &Self::Edge) -> (Family, Strength, &PayloadType) {
        match edge {
            TransferEdge::Strong(value) => (Family::Atomic, Strength::Strong, value.ty()),
            TransferEdge::Weak(value) => (Family::Atomic, Strength::Weak, value.ty()),
        }
    }
    fn retire(edge: Self::Edge) -> Option<Self::Retired> {
        match edge {
            TransferEdge::Strong(mut value) => value
                .owner
                .take()
                .unwrap()
                .retire()
                .map(|inner| TransferRetirement { inner }),
            TransferEdge::Weak(value) => {
                drop(value);
                None
            }
        }
    }
    fn retired_payload(retired: &mut Self::Retired) -> &mut TransferPayload {
        retired.inner.payload_mut()
    }
    fn retain_edge(edge: &Self::Edge) -> Self::Edge {
        match edge {
            TransferEdge::Strong(value) => TransferEdge::Strong(value.retain()),
            TransferEdge::Weak(value) => TransferEdge::Weak(value.retain()),
        }
    }
}

macro_rules! strong_family {
    ($strong:ident, $weak:ident, $mode:ty, $host_strong:ident, $host_weak:ident, $retired:expr) => {
        #[must_use]
        pub struct $strong {
            owner: Option<host::$host_strong<Payload<$mode>>>,
        }
        #[must_use]
        pub struct $weak {
            owner: host::$host_weak<Payload<$mode>>,
            ty: PayloadType,
        }
        impl fmt::Debug for $strong {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_tuple(stringify!($strong)).field(self.ty()).finish()
            }
        }
        impl fmt::Debug for $weak {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_tuple(stringify!($weak)).field(&self.ty).finish()
            }
        }
        impl $strong {
            pub fn new(
                value: Payload<$mode>,
                limits: Limits,
            ) -> Result<Self, Rejected<Payload<$mode>>> {
                let preflight = value.check(limits).and_then(|()| {
                    let bytes = checked_add(
                        value.footprint().bytes,
                        host::$host_strong::<Payload<$mode>>::allocation_size(),
                    )?;
                    check_bytes(bytes, limits)
                });
                if let Err(error) = preflight {
                    return Err(Rejected::new(error, value));
                }
                host::$host_strong::try_new(value)
                    .map(|owner| Self { owner: Some(owner) })
                    .map_err(|value| Rejected::new(Error::Allocation, value))
            }

            pub fn ty(&self) -> &PayloadType {
                self.payload().ty()
            }
            pub fn payload(&self) -> &Payload<$mode> {
                self.owner.as_ref().unwrap().payload()
            }
            pub fn retain(&self) -> Self {
                Self {
                    owner: Some(self.owner.as_ref().unwrap().retain()),
                }
            }
            pub fn downgrade(&self) -> $weak {
                $weak {
                    owner: self.owner.as_ref().unwrap().downgrade(),
                    ty: self.ty().clone(),
                }
            }
            pub fn try_unwrap(mut self, limits: Limits) -> Result<Payload<$mode>, Rejected<Self>> {
                if let Err(error) = self.payload().check(limits) {
                    return Err(Rejected::new(error, self));
                }
                match self.owner.take().unwrap().try_unwrap() {
                    Ok(value) => Ok(value),
                    Err(owner) => {
                        self.owner = Some(owner);
                        Err(Rejected::new(Error::NotUnique, self))
                    }
                }
            }
            pub fn release(self) {
                drop(self);
            }
        }
        impl Drop for $strong {
            fn drop(&mut self) {
                if let Some(owner) = self.owner.take()
                    && let Some(retired) = owner.retire()
                {
                    let wrapped: <$mode as private::Engine>::Retired = ($retired)(retired);
                    drain_retired::<$mode>(wrapped);
                }
            }
        }
        impl $weak {
            pub fn empty(ty: PayloadType) -> Result<Self, Rejected<PayloadType>> {
                if !<$mode as private::Engine>::ALLOW_LOCAL && !ty.is_transferable() {
                    return Err(Rejected::new(Error::NotTransferable, ty));
                }
                Ok(Self {
                    owner: host::$host_weak::empty(),
                    ty,
                })
            }
            pub fn ty(&self) -> &PayloadType {
                &self.ty
            }
            pub fn retain(&self) -> Self {
                Self {
                    owner: self.owner.retain(),
                    ty: self.ty.clone(),
                }
            }
            pub fn upgrade(&self) -> Option<$strong> {
                self.owner
                    .upgrade()
                    .map(|owner| $strong { owner: Some(owner) })
            }
            pub fn release(self) {
                drop(self);
            }
        }
        /// Region promotion of a shared edge retains it: the copy names the same payload.
        impl crate::shared_runtime::region::Promote for $strong {
            fn promote(&self) -> Self {
                self.retain()
            }
        }
        impl crate::shared_runtime::region::Promote for $weak {
            fn promote(&self) -> Self {
                self.retain()
            }
        }
    };
}

strong_family!(
    LocalStrong,
    LocalWeak,
    Confined,
    LocalShared,
    LocalWeak,
    |inner| ConfinedRetirement {
        inner: ConfinedRetirementInner::Local(inner)
    }
);
strong_family!(
    AtomicLocalStrong,
    AtomicLocalWeak,
    Confined,
    AtomicShared,
    AtomicWeak,
    |inner| ConfinedRetirement {
        inner: ConfinedRetirementInner::Atomic(inner)
    }
);
strong_family!(
    AtomicStrong,
    AtomicWeak,
    Transferable,
    AtomicShared,
    AtomicWeak,
    |inner| TransferRetirement { inner }
);

// Only the confined reference evaluator needs unpublished conversion shells.
macro_rules! prepared_confined_family {
    ($strong:ident, $host_strong:ident) => {
        impl $strong {
            /// Reserve the actual host control block before trusted conversion
            /// commits any leaf. No handle or guest callback escapes the fill.
            pub(crate) fn new_prepared(
                value: LocalPayload,
                limits: Limits,
                initialize: impl FnOnce(&mut LocalPayload),
            ) -> Result<Self, Rejected<LocalPayload>> {
                let preflight = value.check(limits).and_then(|()| {
                    check_bytes(
                        checked_add(
                            value.footprint().bytes,
                            host::$host_strong::<LocalPayload>::allocation_size(),
                        )?,
                        limits,
                    )
                });
                if let Err(error) = preflight {
                    return Err(Rejected::new(error, value));
                }
                host::$host_strong::try_new_initialized(value, initialize)
                    .map(|owner| Self { owner: Some(owner) })
                    .map_err(|value| Rejected::new(Error::Allocation, value))
            }
        }
    };
}
prepared_confined_family!(LocalStrong, LocalShared);
prepared_confined_family!(AtomicLocalStrong, AtomicShared);

#[cfg(test)]
#[path = "shared_payload_tests.rs"]
mod tests;
