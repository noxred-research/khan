//! Bounded, immutable ground-type descriptors. Validation grants no source,
//! execution, layout, loan, foreign-interface, or runtime-storage authority.
use crate::ast::{LoanPathStep, Type};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::mem::size_of;
use std::sync::Arc;

/// Share describes the payload capability, never permission to mutate it.
/// Copy does not imply equality, printing, arithmetic, or scalar ABI admission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub copy: bool,
    pub transfer: bool,
    pub share: bool,
    pub numeric: bool,
    pub integer: bool,
}

pub const fn primitive_capabilities(ty: Type) -> Capabilities {
    let (copy, numeric, integer) = match ty {
        Type::I64 | Type::I32 => (true, true, true),
        Type::Bool => (true, false, false),
        Type::F32 | Type::F64 => (true, true, false),
        Type::BufferI64 => (false, false, false),
        Type::Defined(_) => {
            return Capabilities {
                copy: false,
                transfer: false,
                share: false,
                numeric: false,
                integer: false,
            };
        }
    };
    Capabilities {
        copy,
        transfer: true,
        share: true,
        numeric,
        integer,
    }
}

/// Stable legacy encoding, independent of Rust enum layout and arena indices.
pub const fn primitive_tag(ty: Type) -> Option<u8> {
    Some(match ty {
        Type::I64 => 0,
        Type::I32 => 1,
        Type::Bool => 2,
        Type::F32 => 3,
        Type::F64 => 4,
        Type::BufferI64 => 5,
        Type::Defined(_) => return None,
    })
}

/// The caller-supplied digest is descriptor identity, not authorized provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NominalIdentity {
    pub source_digest: [u8; 32],
    pub declaration: String,
    pub arguments: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub ty: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variant {
    pub name: String,
    pub fields: Vec<Field>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeDefinition {
    Primitive(Type),
    Record {
        identity: NominalIdentity,
        fields: Vec<Field>,
    },
    TaggedUnion {
        identity: NominalIdentity,
        variants: Vec<Variant>,
    },
    /// Standalone owned UTF-8 storage; no reference/shared family is implied.
    OwnedText,
    /// Standalone owned arbitrary-byte storage.
    OwnedBytes,
    /// Affine process-scope numeric cell; descriptor grants no executable storage.
    ProcessAtomic {
        scalar: Type,
    },
    /// Affine thread-confined cell, including through shared metadata.
    ThreadAtomic {
        scalar: Type,
    },
    LocalShared {
        payload: usize,
    },
    LocalWeak {
        payload: usize,
    },
    AtomicShared {
        payload: usize,
    },
    AtomicWeak {
        payload: usize,
    },
    LocalUpgrade {
        payload: usize,
    },
    AtomicUpgrade {
        payload: usize,
    },
    LocalUnwrap {
        payload: usize,
    },
    AtomicUnwrap {
        payload: usize,
    },
}

impl TypeDefinition {
    pub fn is_shared_descriptor(&self) -> bool {
        shared_parts(self).is_some()
    }
}

/// Exact descriptor family; this identity grants no runtime count or access.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SharedHandleFamily {
    LocalStrong,
    LocalWeak,
    AtomicStrong,
    AtomicWeak,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RawTypeTable {
    pub types: Vec<TypeDefinition>,
}

impl RawTypeTable {
    pub fn legacy() -> Self {
        Self {
            types: [
                Type::I64,
                Type::I32,
                Type::Bool,
                Type::F32,
                Type::F64,
                Type::BufferI64,
            ]
            .into_iter()
            .map(TypeDefinition::Primitive)
            .collect(),
        }
    }
}

/// Logical work and live metadata allowances, not allocator RSS measurements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypeContextLimits {
    pub max_types: usize,
    pub max_edges: usize,
    pub max_metadata_bytes: usize,
    pub max_work: usize,
}
impl Default for TypeContextLimits {
    fn default() -> Self {
        Self {
            max_types: 4096,
            max_edges: 65_536,
            max_metadata_bytes: 1_048_576,
            max_work: 1_000_000,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeContextError {
    ControlInData,
    InvalidLimits,
    InvalidPrimitive { owner: usize },
    InvalidAtomicScalar { owner: usize },
    DuplicateAtomic { owner: usize },
    MissingPrimitive { ty: Type },
    NonCanonicalReference { index: usize },
    BudgetExceeded { resource: &'static str },
    InvalidReference { owner: usize, referenced: usize },
    InvalidName { owner: usize },
    DuplicatePrimitive { owner: usize },
    DuplicateOwner { owner: usize },
    DuplicateNominal { owner: usize },
    DuplicateShared { owner: usize },
    DuplicateField { owner: usize },
    DuplicateVariant { owner: usize },
    EmptyUnion { owner: usize },
    Cycle { owner: usize },
    ForeignTypeId,
    InvalidRecordPath,
    UnsupportedSharedStorage { owner: usize },
}
impl fmt::Display for TypeContextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ControlInData => f.write_str("control sort is not an ordinary data type"),
            Self::InvalidPrimitive { owner } => {
                write!(f, "type {owner} uses a defined reference as a primitive")
            }
            Self::InvalidAtomicScalar { owner } => {
                write!(f, "type {owner} requires an i32, i64 or bool atomic scalar")
            }
            Self::DuplicateAtomic { owner } => {
                write!(f, "type {owner} duplicates a numeric atomic descriptor")
            }
            Self::NonCanonicalReference { index } => {
                write!(f, "defined reference {index} names a primitive descriptor")
            }
            Self::MissingPrimitive { ty } => {
                write!(f, "primitive {ty} is absent from this context")
            }
            Self::InvalidLimits => f.write_str("invalid ground type context limits"),
            Self::BudgetExceeded { resource } => {
                write!(f, "ground type context {resource} budget exceeded")
            }
            Self::InvalidReference { owner, referenced } => {
                write!(f, "type {owner} has invalid reference {referenced}")
            }
            Self::InvalidName { owner } => {
                write!(f, "type {owner} has an empty or control-containing name")
            }
            Self::DuplicatePrimitive { owner } => write!(f, "type {owner} duplicates a primitive"),
            Self::DuplicateOwner { owner } => {
                write!(f, "type {owner} duplicates an owned storage singleton")
            }
            Self::DuplicateNominal { owner } => {
                write!(f, "type {owner} duplicates a nominal identity")
            }
            Self::DuplicateShared { owner } => {
                write!(f, "type {owner} duplicates an intrinsic shared descriptor")
            }
            Self::DuplicateField { owner } => write!(f, "type {owner} has duplicate field names"),
            Self::DuplicateVariant { owner } => {
                write!(f, "type {owner} has duplicate variant names")
            }
            Self::EmptyUnion { owner } => {
                write!(f, "type {owner} is an unsupported empty tagged union")
            }
            Self::Cycle { owner } => write!(
                f,
                "type {owner} has a cyclic by-value or ground-argument dependency"
            ),
            Self::ForeignTypeId => f.write_str("type ID belongs to a different context"),
            Self::InvalidRecordPath => f.write_str("invalid sealed record field path"),
            Self::UnsupportedSharedStorage { owner } => {
                write!(
                    f,
                    "type {owner} requires unsupported shared storage or layout"
                )
            }
        }
    }
}
impl std::error::Error for TypeContextError {}

#[derive(Debug)]
struct ContextIdentity;

/// An invocation-local opaque handle. It is deliberately not serializable.
#[derive(Clone, Debug)]
pub struct TypeId {
    identity: Arc<ContextIdentity>,
    index: usize,
}
impl PartialEq for TypeId {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && Arc::ptr_eq(&self.identity, &other.identity)
    }
}
impl Eq for TypeId {}

#[derive(Debug)]
struct ValidatedTypes {
    types: Vec<TypeDefinition>,
    capabilities: Vec<Capabilities>,
    hashes: Vec<[u8; 32]>,
    primitives: [Option<usize>; 6],
    ownership: Arc<OwnershipShapeData>,
    // Empty for legacy-only contexts; otherwise one flag per descriptor.
    shared_reachable: Vec<bool>,
    has_shared_descriptors: bool,
    has_numeric_cells: bool,
    // Exact payload/family lookup, shared by source typing and outcome contracts.
    shared_companions: Vec<[usize; 8]>,
}

#[derive(Clone, Debug)]
pub struct TypeContext {
    identity: Arc<ContextIdentity>,
    inner: Arc<ValidatedTypes>,
}

impl PartialEq for TypeContext {
    fn eq(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.inner, &other.inner) {
            return true;
        }
        if self.len() != other.len() {
            return false;
        }
        // Compare validated descriptor data using canonical child identities,
        // independently of invocation identity and raw table ordering.
        let mut a: Vec<_> = (0..self.len()).collect();
        let mut b: Vec<_> = (0..other.len()).collect();
        a.sort_unstable_by_key(|i| self.inner.hashes[*i]);
        b.sort_unstable_by_key(|i| other.inner.hashes[*i]);
        a.into_iter().zip(b).all(|(a, b)| {
            self.inner.hashes[a] == other.inner.hashes[b]
                && self.inner.capabilities[a] == other.inner.capabilities[b]
                && definitions_equal(
                    &self.inner.types[a],
                    &other.inner.types[b],
                    &self.inner.hashes,
                    &other.inner.hashes,
                )
        })
    }
}
impl Eq for TypeContext {}

struct Budget {
    limits: TypeContextLimits,
    metadata: usize,
    edges: usize,
    work: usize,
}
impl Budget {
    fn add(
        counter: &mut usize,
        amount: usize,
        limit: usize,
        resource: &'static str,
    ) -> Result<(), TypeContextError> {
        *counter = counter
            .checked_add(amount)
            .filter(|v| *v <= limit)
            .ok_or(TypeContextError::BudgetExceeded { resource })?;
        Ok(())
    }
    fn metadata(&mut self, amount: usize) -> Result<(), TypeContextError> {
        Self::add(
            &mut self.metadata,
            amount,
            self.limits.max_metadata_bytes,
            "metadata",
        )
    }
    fn array(&mut self, count: usize, width: usize) -> Result<(), TypeContextError> {
        self.metadata(
            count
                .checked_mul(width)
                .ok_or(TypeContextError::BudgetExceeded {
                    resource: "metadata",
                })?,
        )
    }
    fn work(&mut self, amount: usize) -> Result<(), TypeContextError> {
        Self::add(&mut self.work, amount, self.limits.max_work, "work")
    }
    fn edges(&mut self, count: usize) -> Result<(), TypeContextError> {
        Self::add(&mut self.edges, count, self.limits.max_edges, "edges")?;
        // Forward adjacency, nominal argument digest keys, and graph scratch.
        self.array(count, 64)?;
        self.work(count)
    }
    fn name(&mut self, name: &str, owner: usize) -> Result<(), TypeContextError> {
        self.metadata(name.len())?;
        self.work(name.len())?;
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err(TypeContextError::InvalidName { owner });
        }
        Ok(())
    }
    fn comparison(
        &mut self,
        left_bytes: usize,
        right_bytes: usize,
    ) -> Result<(), TypeContextError> {
        // One work unit covers one byte-pair comparison. The longer complete
        // key bounds every byte pair, including unequal common prefixes.
        self.work(left_bytes.max(right_bytes))
    }
}

// Sort only Copy validation keys, never the descriptor data. Every allocation,
// item copy, and actual key comparison is charged before it happens.
fn validation_sort<T: Copy>(
    items: &mut [T],
    budget: &mut Budget,
    mut compare: impl FnMut(&T, &T, &mut Budget) -> Result<Ordering, TypeContextError>,
) -> Result<(), TypeContextError> {
    let count = items.len();
    if count < 2 {
        return Ok(());
    }
    budget.array(count, size_of::<T>())?;
    budget.work(count)?;
    let mut scratch = vec![items[0]; count];
    let mut width = 1;
    let mut in_scratch = false;
    while width < count {
        budget.work(count)?;
        let (source, target) = if in_scratch {
            (&scratch[..], &mut items[..])
        } else {
            (&items[..], &mut scratch[..])
        };
        let mut start = 0;
        while start < count {
            let middle = start + width.min(count - start);
            let end = middle + width.min(count - middle);
            let (mut left, mut right) = (start, middle);
            for destination in &mut target[start..end] {
                let take_left = right == end
                    || (left < middle
                        && compare(&source[left], &source[right], budget)? != Ordering::Greater);
                *destination = if take_left {
                    let value = source[left];
                    left += 1;
                    value
                } else {
                    let value = source[right];
                    right += 1;
                    value
                };
            }
            start = end;
        }
        in_scratch = !in_scratch;
        width = width
            .checked_mul(2)
            .ok_or(TypeContextError::BudgetExceeded { resource: "work" })?;
    }
    if in_scratch {
        budget.work(count)?;
        items.copy_from_slice(&scratch);
    }
    Ok(())
}

fn compare_names(
    left: &str,
    right: &str,
    budget: &mut Budget,
) -> Result<Ordering, TypeContextError> {
    budget.comparison(left.len(), right.len())?;
    Ok(left.cmp(right))
}

fn validate_unique_names<'a>(
    names: impl ExactSizeIterator<Item = &'a str>,
    budget: &mut Budget,
    duplicate: TypeContextError,
) -> Result<(), TypeContextError> {
    let count = names.len();
    if count < 2 {
        return Ok(());
    }
    budget.array(count, size_of::<&str>())?;
    budget.work(count)?;
    let mut keys = Vec::with_capacity(count);
    keys.extend(names);
    validation_sort(&mut keys, budget, |a, b, budget| {
        compare_names(a, b, budget)
    })?;
    for pair in keys.windows(2) {
        if compare_names(pair[0], pair[1], budget)? == Ordering::Equal {
            return Err(duplicate);
        }
    }
    Ok(())
}

impl TypeContext {
    pub fn legacy() -> Self {
        let raw = RawTypeTable::legacy();
        // The constant six-entry table is below every default bound.
        Self::validate(&raw, &TypeContextLimits::default()).expect("fixed primitive table is valid")
    }

    pub fn validate(
        raw: &RawTypeTable,
        limits: &TypeContextLimits,
    ) -> Result<Self, TypeContextError> {
        Self::validate_with_work(raw, limits).map(|(context, _)| context)
    }

    /// Runs the same whole-table validation and reports its charged logical work.
    pub(crate) fn validate_with_work(
        raw: &RawTypeTable,
        limits: &TypeContextLimits,
    ) -> Result<(Self, usize), TypeContextError> {
        if limits.max_types == 0
            || limits.max_types > 65_536
            || limits.max_edges > 1_048_576
            || limits.max_metadata_bytes == 0
            || limits.max_metadata_bytes > 16_777_216
            || limits.max_work == 0
            || limits.max_work > 16_000_000
        {
            return Err(TypeContextError::InvalidLimits);
        }
        if raw.types.len() > limits.max_types {
            return Err(TypeContextError::BudgetExceeded { resource: "types" });
        }
        let mut budget = Budget {
            limits: *limits,
            metadata: 0,
            edges: 0,
            work: 0,
        };
        budget.metadata(
            size_of::<ValidatedTypes>() + size_of::<TypeContext>() + 4 * size_of::<usize>(),
        )?;
        // Charge all fixed-size live arrays and traversal frontier before
        // allocating or cloning any input descriptors.
        budget.array(
            raw.types.len(),
            size_of::<TypeDefinition>()
                + size_of::<Capabilities>()
                + 32
                + size_of::<Vec<usize>>()
                + 1
                + 3 * size_of::<usize>(),
        )?;
        budget.work(raw.types.len())?;
        let mut primitives = [None; 6];
        let mut owners = [false; 2];
        for (owner, definition) in raw.types.iter().enumerate() {
            match definition {
                TypeDefinition::Primitive(ty) => {
                    let tag =
                        primitive_tag(*ty).ok_or(TypeContextError::InvalidPrimitive { owner })?;
                    let slot = &mut primitives[usize::from(tag)];
                    if slot.replace(owner).is_some() {
                        return Err(TypeContextError::DuplicatePrimitive { owner });
                    }
                }
                TypeDefinition::ProcessAtomic { scalar }
                | TypeDefinition::ThreadAtomic { scalar } => {
                    if !matches!(scalar, Type::I32 | Type::I64 | Type::Bool) {
                        return Err(TypeContextError::InvalidAtomicScalar { owner });
                    }
                }
                TypeDefinition::OwnedText | TypeDefinition::OwnedBytes => {
                    let index = usize::from(matches!(definition, TypeDefinition::OwnedBytes));
                    if owners[index] {
                        return Err(TypeContextError::DuplicateOwner { owner });
                    }
                    owners[index] = true;
                }
                TypeDefinition::Record { identity, fields } => {
                    validate_identity(identity, owner, raw.types.len(), &mut budget)?;
                    validate_fields(fields, owner, raw.types.len(), &mut budget)?;
                }
                TypeDefinition::TaggedUnion { identity, variants } => {
                    validate_identity(identity, owner, raw.types.len(), &mut budget)?;
                    if variants.is_empty() {
                        return Err(TypeContextError::EmptyUnion { owner });
                    }
                    budget.array(variants.len(), size_of::<Variant>())?;
                    budget.work(variants.len())?;
                    for variant in variants {
                        budget.name(&variant.name, owner)?;
                        validate_fields(&variant.fields, owner, raw.types.len(), &mut budget)?;
                    }
                    validate_unique_names(
                        variants.iter().map(|variant| variant.name.as_str()),
                        &mut budget,
                        TypeContextError::DuplicateVariant { owner },
                    )?;
                }
                descriptor => {
                    if let Some((_, payload)) = shared_parts(descriptor) {
                        budget.edges(1)?;
                        reference(payload, owner, raw.types.len())?;
                    }
                }
            }
        }
        if raw.types.iter().any(|definition| {
            definition.is_shared_descriptor() || cpu_atomic_parts(definition).is_some()
        }) {
            let inner = validate_shared_graph(raw, primitives, &mut budget)?;
            return Ok((
                Self {
                    identity: Arc::new(ContextIdentity),
                    inner: Arc::new(inner),
                },
                budget.work,
            ));
        }
        // No recursive calls: at most one frame per descriptor, each edge once.
        let edges: Vec<Vec<usize>> = raw.types.iter().map(dependencies).collect();
        let mut state = vec![0_u8; raw.types.len()];
        let mut order = Vec::with_capacity(raw.types.len());
        let mut stack = Vec::with_capacity(raw.types.len());
        for root in 0..raw.types.len() {
            if state[root] != 0 {
                continue;
            }
            state[root] = 1;
            stack.push((root, 0));
            while let Some((node, next)) = stack.last_mut() {
                budget.work(1)?;
                if *next == edges[*node].len() {
                    state[*node] = 2;
                    order.push(*node);
                    stack.pop();
                    continue;
                }
                let child = edges[*node][*next];
                *next += 1;
                match state[child] {
                    0 => {
                        state[child] = 1;
                        stack.push((child, 0));
                    }
                    1 => return Err(TypeContextError::Cycle { owner: child }),
                    _ => {}
                }
            }
        }
        let owner_caps = Capabilities {
            copy: false,
            transfer: true,
            share: true,
            numeric: false,
            integer: false,
        };
        let mut capabilities = vec![owner_caps; raw.types.len()];
        let mut hashes = vec![[0; 32]; raw.types.len()];
        budget.array(
            raw.types.len(),
            size_of::<Option<Vec<usize>>>() + 3 * size_of::<usize>(),
        )?;
        let mut ownership_nodes = vec![None; raw.types.len()];
        let mut ownership_leaves = vec![usize::MAX; raw.types.len()];
        let mut ownership_depths = vec![usize::MAX; raw.types.len()];
        for &index in &order {
            let definition = &raw.types[index];
            budget.work(1)?;
            capabilities[index] = match definition {
                TypeDefinition::Primitive(ty) => primitive_capabilities(*ty),
                TypeDefinition::OwnedText | TypeDefinition::OwnedBytes => owner_caps,
                TypeDefinition::Record { fields, .. } => derive_fields(fields, &capabilities),
                TypeDefinition::TaggedUnion { variants, .. } => {
                    let mut result = Capabilities {
                        copy: true,
                        transfer: true,
                        share: true,
                        numeric: false,
                        integer: false,
                    };
                    for variant in variants {
                        meet(&mut result, derive_fields(&variant.fields, &capabilities));
                    }
                    result
                }
                _ => return Err(TypeContextError::UnsupportedSharedStorage { owner: index }),
            };
            match definition {
                TypeDefinition::OwnedText | TypeDefinition::OwnedBytes => {
                    ownership_leaves[index] = 1;
                    ownership_depths[index] = 1;
                }
                TypeDefinition::Primitive(ty) => {
                    ownership_leaves[index] = usize::from(*ty == Type::BufferI64);
                    ownership_depths[index] = 1;
                }
                TypeDefinition::Record { fields, .. } => {
                    budget.array(fields.len(), size_of::<usize>())?;
                    budget.work(fields.len())?;
                    ownership_nodes[index] = Some(fields.iter().map(|f| f.ty).collect());
                    ownership_leaves[index] = fields
                        .iter()
                        .fold(0usize, |n, f| n.saturating_add(ownership_leaves[f.ty]));
                    ownership_depths[index] = fields
                        .iter()
                        .map(|f| ownership_depths[f.ty])
                        .max()
                        .unwrap_or(0)
                        .saturating_add(1);
                }
                _ => {}
            }
            hashes[index] = definition_hash(definition, &hashes, &mut budget)?;
        }
        validate_nominal_keys(raw, &hashes, &order, &mut budget)?;
        let context = Self {
            identity: Arc::new(ContextIdentity),
            inner: Arc::new(ValidatedTypes {
                types: raw.types.clone(),
                capabilities,
                hashes,
                primitives,
                shared_reachable: Vec::new(),
                has_shared_descriptors: false,
                has_numeric_cells: false,
                shared_companions: Vec::new(),
                ownership: Arc::new(OwnershipShapeData {
                    nodes: ownership_nodes,
                    leaves: ownership_leaves,
                    depths: ownership_depths,
                }),
            }),
        };
        Ok((context, budget.work))
    }

    pub fn len(&self) -> usize {
        self.inner.types.len()
    }
    pub fn is_empty(&self) -> bool {
        self.inner.types.is_empty()
    }
    pub fn has_shared_descriptors(&self) -> bool {
        self.inner.has_shared_descriptors
    }
    pub(crate) fn has_numeric_cells(&self) -> bool {
        self.inner.has_numeric_cells
    }
    fn require_legacy_storage(&self, ty: Type) -> Result<(), TypeContextError> {
        if self.inner.shared_reachable.is_empty() {
            return Ok(());
        }
        let owner = self.index(&self.type_id_of(ty)?)?;
        if self.inner.shared_reachable[owner] {
            return Err(TypeContextError::UnsupportedSharedStorage { owner });
        }
        Ok(())
    }
    pub fn type_id(&self, index: usize) -> Option<TypeId> {
        (index < self.len()).then(|| TypeId {
            identity: self.identity.clone(),
            index,
        })
    }
    pub fn primitive(&self, ty: Type) -> Option<TypeId> {
        self.inner.primitives[usize::from(primitive_tag(ty)?)].and_then(|index| self.type_id(index))
    }
    /// Resolves a raw reference only within this validated program context.
    pub fn type_id_of(&self, ty: Type) -> Result<TypeId, TypeContextError> {
        match ty {
            Type::Defined(index) => {
                let id = self
                    .type_id(index)
                    .ok_or(TypeContextError::InvalidReference {
                        owner: index,
                        referenced: index,
                    })?;
                if matches!(self.type_definition(&id)?, TypeDefinition::Primitive(_)) {
                    return Err(TypeContextError::NonCanonicalReference { index });
                }
                Ok(id)
            }
            primitive => self
                .primitive(primitive)
                .ok_or(TypeContextError::MissingPrimitive { ty: primitive }),
        }
    }
    pub fn capabilities_of(&self, ty: Type) -> Result<Capabilities, TypeContextError> {
        self.capabilities(&self.type_id_of(ty)?)
    }
    pub fn hash_of(&self, ty: Type) -> Result<[u8; 32], TypeContextError> {
        self.canonical_hash(&self.type_id_of(ty)?)
    }
    pub fn definition_of(&self, ty: Type) -> Result<&TypeDefinition, TypeContextError> {
        let id = self.type_id_of(ty)?;
        self.type_definition(&id)
    }
    /// Resolve only an exact cell descriptor in this validated context.
    /// A matching capability or scalar type never substitutes for its constructor.
    pub fn cpu_atomic(&self, ty: Type) -> Option<(crate::cpu_atomic_contract::Scope, Type)> {
        cpu_atomic_parts(self.definition_of(ty).ok()?)
    }
    pub(crate) fn source_intrinsic_type(
        &self,
        intrinsic: crate::constructors::Intrinsic,
        payload: Type,
    ) -> Result<Type, TypeContextError> {
        use crate::constructors::Intrinsic::*;
        let scalar = payload;
        let payload = self.index(&self.type_id_of(payload)?)?;
        let definition = match intrinsic {
            LocalShared => TypeDefinition::LocalShared { payload },
            LocalWeak => TypeDefinition::LocalWeak { payload },
            AtomicShared => TypeDefinition::AtomicShared { payload },
            AtomicWeak => TypeDefinition::AtomicWeak { payload },
            LocalUpgrade => TypeDefinition::LocalUpgrade { payload },
            AtomicUpgrade => TypeDefinition::AtomicUpgrade { payload },
            LocalUnwrap => TypeDefinition::LocalUnwrap { payload },
            AtomicUnwrap => TypeDefinition::AtomicUnwrap { payload },
            Atomic => TypeDefinition::ProcessAtomic { scalar },
            ThreadAtomic => TypeDefinition::ThreadAtomic { scalar },
        };
        let index = if let Some((family, _)) = shared_parts(&definition) {
            self.inner
                .shared_companions
                .get(payload)
                .map(|families| families[family as usize])
                .filter(|index| *index != usize::MAX)
                .ok_or(TypeContextError::InvalidRecordPath)?
        } else {
            self.inner
                .types
                .iter()
                .position(|candidate| candidate == &definition)
                .ok_or(TypeContextError::InvalidRecordPath)?
        };
        self.ground_type(index)
    }
    pub fn ground_type_of(&self, id: &TypeId) -> Result<Type, TypeContextError> {
        self.ground_type(self.index(id)?)
    }
    pub fn ground_type(&self, index: usize) -> Result<Type, TypeContextError> {
        let id = self
            .type_id(index)
            .ok_or(TypeContextError::InvalidReference {
                owner: index,
                referenced: index,
            })?;
        Ok(match self.type_definition(&id)? {
            TypeDefinition::Primitive(ty) => *ty,
            _ => Type::Defined(index),
        })
    }
    /// Source-level spelling of a ground type for diagnostics, for example
    /// `LocalWeak[i64]`. Unknown indexes and nesting past 16 levels render as `?`.
    pub fn describe_type(&self, ty: Type) -> String {
        match ty {
            Type::Defined(index) => self.describe_index(index, 0),
            primitive => primitive.to_string(),
        }
    }
    fn describe_index(&self, index: usize, depth: usize) -> String {
        let Some(id) = self.type_id(index) else {
            return "?".into();
        };
        let Ok(definition) = self.type_definition(&id) else {
            return "?".into();
        };
        if depth > 16 {
            return "?".into();
        }
        let wrap = |name: &str, payload: &usize| {
            format!("{name}[{}]", self.describe_index(*payload, depth + 1))
        };
        match definition {
            TypeDefinition::Primitive(ty) => ty.to_string(),
            TypeDefinition::Record { identity, .. }
            | TypeDefinition::TaggedUnion { identity, .. } => {
                if identity.arguments.is_empty() {
                    identity.declaration.clone()
                } else {
                    let arguments: Vec<String> = identity
                        .arguments
                        .iter()
                        .map(|argument| self.describe_index(*argument, depth + 1))
                        .collect();
                    format!("{}[{}]", identity.declaration, arguments.join(" "))
                }
            }
            TypeDefinition::OwnedText => "Text".into(),
            TypeDefinition::OwnedBytes => "Bytes".into(),
            TypeDefinition::ProcessAtomic { scalar } => format!("Atomic[{scalar}]"),
            TypeDefinition::ThreadAtomic { scalar } => format!("ThreadAtomic[{scalar}]"),
            TypeDefinition::LocalShared { payload } => wrap("LocalShared", payload),
            TypeDefinition::LocalWeak { payload } => wrap("LocalWeak", payload),
            TypeDefinition::AtomicShared { payload } => wrap("AtomicShared", payload),
            TypeDefinition::AtomicWeak { payload } => wrap("AtomicWeak", payload),
            TypeDefinition::LocalUpgrade { payload } => wrap("LocalUpgrade", payload),
            TypeDefinition::AtomicUpgrade { payload } => wrap("AtomicUpgrade", payload),
            TypeDefinition::LocalUnwrap { payload } => wrap("LocalUnwrap", payload),
            TypeDefinition::AtomicUnwrap { payload } => wrap("AtomicUnwrap", payload),
        }
    }
    pub(crate) fn matches_raw_table(&self, raw: &RawTypeTable) -> bool {
        self.inner.types == raw.types
    }
    /// Ordered raw descriptors only, not source or arena-token identity.
    pub(crate) fn same_raw_table(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner) || self.inner.types == other.inner.types
    }
    pub fn raw_table(&self) -> RawTypeTable {
        RawTypeTable {
            types: self.inner.types.clone(),
        }
    }
    fn index(&self, id: &TypeId) -> Result<usize, TypeContextError> {
        if !Arc::ptr_eq(&self.identity, &id.identity) || id.index >= self.len() {
            return Err(TypeContextError::ForeignTypeId);
        }
        Ok(id.index)
    }
    pub fn capabilities(&self, id: &TypeId) -> Result<Capabilities, TypeContextError> {
        Ok(self.inner.capabilities[self.index(id)?])
    }
    pub fn canonical_hash(&self, id: &TypeId) -> Result<[u8; 32], TypeContextError> {
        Ok(self.inner.hashes[self.index(id)?])
    }
    pub fn type_definition(&self, id: &TypeId) -> Result<&TypeDefinition, TypeContextError> {
        Ok(&self.inner.types[self.index(id)?])
    }
}

/// Runtime ownership format; separate from stable semantic ground hashes.
pub const OWNERSHIP_SHAPE_VERSION: &str = "whole-record-ownership-v1";
#[derive(Clone, Copy, Debug)]
pub struct OwnershipShapeLimits {
    pub max_nodes: usize,
    pub max_edges: usize,
    pub max_depth: usize,
    pub max_leaves: usize,
}
impl Default for OwnershipShapeLimits {
    fn default() -> Self {
        Self {
            max_nodes: 4096,
            max_edges: 65536,
            max_depth: 256,
            max_leaves: 4096,
        }
    }
}
#[derive(Clone, Debug)]
struct OwnershipShapeData {
    // Shared descriptor indices: occurrences are never expanded into nodes.
    nodes: Vec<Option<Vec<usize>>>,
    leaves: Vec<usize>,
    depths: Vec<usize>,
}
struct GuardedShapeWork {
    nodes: usize,
    edges: usize,
    bytes: usize,
    limits: OwnershipShapeLimits,
    max_metadata_bytes: usize,
    max_work: usize,
    affine: bool,
}
impl GuardedShapeWork {
    fn reserve(
        &mut self,
        nodes: usize,
        edges: usize,
        bytes: usize,
    ) -> Result<(), TypeContextError> {
        self.nodes = self
            .nodes
            .checked_add(nodes)
            .filter(|n| *n <= self.limits.max_nodes.min(4096))
            .ok_or(TypeContextError::BudgetExceeded {
                resource: "nested active nodes",
            })?;
        self.edges = self
            .edges
            .checked_add(edges)
            .filter(|n| *n <= self.limits.max_edges.min(65536))
            .ok_or(TypeContextError::BudgetExceeded {
                resource: "nested active edges",
            })?;
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .filter(|n| *n <= self.max_metadata_bytes.min(1_048_576))
            .ok_or(TypeContextError::BudgetExceeded {
                resource: "nested active metadata",
            })?;
        if self.nodes.saturating_add(self.edges) > self.max_work.min(1_000_000) {
            return Err(TypeContextError::BudgetExceeded {
                resource: "nested active work",
            });
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum GuardedShapeFields<'a> {
    Declared(&'a [Field]),
    Intrinsic(Option<usize>),
}
impl GuardedShapeFields<'_> {
    fn len(self) -> usize {
        match self {
            Self::Declared(fields) => fields.len(),
            Self::Intrinsic(payload) => usize::from(payload.is_some()),
        }
    }
    fn index(self, field: usize) -> usize {
        match self {
            Self::Declared(fields) => fields[field].ty,
            Self::Intrinsic(payload) => {
                assert_eq!(field, 0);
                payload.expect("sealed intrinsic payload")
            }
        }
    }
}
/// Only a validated context can construct this immutable ownership contract.
#[derive(Clone, Debug)]
pub struct OwnershipShape {
    context: TypeContext,
    root: TypeId,
    data: Arc<OwnershipShapeData>,
    // Sealed selection of one active payload. This is descriptor identity only;
    // construction and elimination must authenticate the actual owner/tag.
    active_variant: Option<usize>,
    selection: Option<Arc<OwnershipSelection>>,
    requires_shared_outcome_operations: bool,
}
#[derive(Clone, Debug)]
struct OwnershipSelection {
    active_fields: Option<Vec<usize>>,
    // Exact selected shapes for resource-bearing nested sums at this occurrence.
    children: Option<Vec<OwnershipShape>>,
    leaf_count: usize,
    depth_bound: usize,
    selection_work: usize,
    retained_cost: (usize, usize),
    selected_nodes_edges: (usize, usize),
}
impl PartialEq for OwnershipShape {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
            && self.active_variant == other.active_variant
            && (self
                .selection
                .as_ref()
                .zip(other.selection.as_ref())
                .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
                || self.selected_children() == other.selected_children())
    }
}
impl Eq for OwnershipShape {}
impl std::hash::Hash for OwnershipShape {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&(Arc::as_ptr(&self.root.identity) as usize), state);
        std::hash::Hash::hash(&self.root.index, state);
        std::hash::Hash::hash(&self.active_variant, state);
        std::hash::Hash::hash(&self.selected_children(), state);
    }
}
impl OwnershipShape {
    fn active_fields(&self) -> Option<&Vec<usize>> {
        self.selection.as_ref()?.active_fields.as_ref()
    }
    fn selected_children(&self) -> Option<&Vec<Self>> {
        self.selection.as_ref()?.children.as_ref()
    }
    /// Descriptive admission guard, not evidence of a live outcome or active tag.
    /// Opaque shared handles do not inherit their payload's outcome requirements.
    pub fn requires_shared_outcome_operations(&self) -> bool {
        self.requires_shared_outcome_operations
    }
    /// Shared handles are affine leaves, including empty or dead weak handles.
    /// The payload identity is descriptive, never a storage projection.
    pub fn shared_handle(&self) -> Option<(SharedHandleFamily, TypeId)> {
        let (family, payload) = match self.context.inner.types[self.root.index] {
            TypeDefinition::LocalShared { payload } => (SharedHandleFamily::LocalStrong, payload),
            TypeDefinition::LocalWeak { payload } => (SharedHandleFamily::LocalWeak, payload),
            TypeDefinition::AtomicShared { payload } => (SharedHandleFamily::AtomicStrong, payload),
            TypeDefinition::AtomicWeak { payload } => (SharedHandleFamily::AtomicWeak, payload),
            _ => return None,
        };
        Some((family, self.context.type_id(payload)?))
    }
    /// Describes the exact intrinsic root; this does not authenticate a live tag.
    pub(crate) fn shared_outcome(&self) -> Option<(SharedOutcomeFamily, TypeId)> {
        let (family, payload) = match self.context.inner.types[self.root.index] {
            TypeDefinition::LocalUpgrade { payload } => {
                (SharedOutcomeFamily::LocalUpgrade, payload)
            }
            TypeDefinition::AtomicUpgrade { payload } => {
                (SharedOutcomeFamily::AtomicUpgrade, payload)
            }
            TypeDefinition::LocalUnwrap { payload } => (SharedOutcomeFamily::LocalUnwrap, payload),
            TypeDefinition::AtomicUnwrap { payload } => {
                (SharedOutcomeFamily::AtomicUnwrap, payload)
            }
            _ => return None,
        };
        Some((family, self.context.type_id(payload)?))
    }
    /// Match the exact payload identity, including its validating invocation.
    pub(crate) fn shared_payload_matches(&self, payload: &Self) -> bool {
        self.shared_handle()
            .is_some_and(|(_, expected)| expected == payload.root)
    }
    /// Exact sealed owned octet leaf family, independent of raw descriptor indices.
    pub fn is_octets(&self) -> bool {
        matches!(
            self.context.inner.types[self.root.index],
            TypeDefinition::OwnedText | TypeDefinition::OwnedBytes
        )
    }
    /// Exact invocation-bound nominal identity, independent of selected cases.
    pub(crate) fn same_type(&self, other: &Self) -> bool {
        self.root == other.root
    }
    pub fn same_union(&self, other: &Self) -> bool {
        self.active_variant.is_some() && other.active_variant.is_some() && self.root == other.root
    }
    pub fn variant_count(&self) -> Option<usize> {
        match &self.context.inner.types[self.root.index] {
            TypeDefinition::TaggedUnion { variants, .. } => Some(variants.len()),
            TypeDefinition::LocalUpgrade { .. }
            | TypeDefinition::AtomicUpgrade { .. }
            | TypeDefinition::LocalUnwrap { .. }
            | TypeDefinition::AtomicUnwrap { .. } => Some(2),
            _ => None,
        }
    }
    pub fn capabilities(&self) -> Capabilities {
        self.context.inner.capabilities[self.root.index]
    }
    pub fn canonical_hash(&self) -> [u8; 32] {
        self.context.inner.hashes[self.root.index]
    }
    pub fn is_copy(&self) -> bool {
        self.capabilities().copy
    }
    pub fn field_type(&self, index: usize) -> Option<Type> {
        self.field(index).map(|s| s.ground_type())
    }
    pub fn leaf_count(&self) -> usize {
        self.selection
            .as_ref()
            .map_or(self.data.leaves[self.root.index], |selection| {
                selection.leaf_count
            })
    }
    fn depth_bound(&self) -> usize {
        self.selection
            .as_ref()
            .map_or(self.data.depths[self.root.index], |selection| {
                selection.depth_bound
            })
    }
    pub fn ground_type(&self) -> Type {
        self.context
            .ground_type(self.root.index)
            .expect("sealed shape")
    }
    pub fn belongs_to(&self, context: &TypeContext) -> bool {
        Arc::ptr_eq(&self.root.identity, &context.identity)
    }
    pub fn is_record(&self) -> bool {
        matches!(
            self.context.inner.types[self.root.index],
            TypeDefinition::Record { .. }
        )
    }
    pub(crate) fn selection_work(&self) -> usize {
        self.selection
            .as_ref()
            .map_or(0, |selection| selection.selection_work)
    }
    // Semantic comparisons of shared immutable selections never walk siblings.
    // Distinct selections use their cached traversal bounds before comparison.
    fn equality_work(&self, other: &Self) -> usize {
        if self.root != other.root
            || self.active_variant != other.active_variant
            || self
                .selection
                .as_ref()
                .zip(other.selection.as_ref())
                .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
            || (self.selected_children().is_none() && other.selected_children().is_none())
        {
            1
        } else {
            self.selection_work()
                .saturating_add(other.selection_work())
                .saturating_add(1)
        }
    }
    fn retained_selection_cost(&self) -> (usize, usize) {
        self.selection
            .as_ref()
            .map_or((size_of::<Self>(), 1), |selection| selection.retained_cost)
    }
    fn selected_nodes_edges(&self) -> (usize, usize) {
        self.selection
            .as_ref()
            .map_or((1, 0), |selection| selection.selected_nodes_edges)
    }
    pub(crate) fn has_nested_selection(&self) -> bool {
        self.selected_children().is_some()
    }
    pub fn active_variant(&self) -> Option<usize> {
        self.active_variant
    }
    /// A record or a checked, active union payload has product storage paths.
    pub fn is_product(&self) -> bool {
        self.is_record() || self.active_variant.is_some()
    }
    fn fields_at(&self, index: usize) -> Option<&Vec<usize>> {
        if index == self.root.index && self.active_variant.is_some() {
            self.selection.as_ref()?.active_fields.as_ref()
        } else {
            self.data.nodes[index].as_ref()
        }
    }
    pub fn field_count(&self) -> usize {
        self.fields_at(self.root.index).map_or(0, Vec::len)
    }
    pub fn field(&self, index: usize) -> Option<Self> {
        if let Some(children) = self.selected_children() {
            return children.get(index).cloned();
        }
        let root = *self.fields_at(self.root.index)?.get(index)?;
        Some(Self {
            context: self.context.clone(),
            root: self.context.type_id(root)?,
            data: self.data.clone(),
            active_variant: None,
            selection: None,
            requires_shared_outcome_operations: false,
        })
    }
    pub fn project(&self, path: &[usize]) -> Option<Self> {
        let mut shape = self.clone();
        for index in path {
            shape = shape.field(*index)?;
        }
        Some(shape)
    }
    /// Validate a root-relative record path without expanding Copy occurrences.
    /// The resulting handle grants type/path identity, not ownership or access.
    pub fn record_path(
        &self,
        indices: &[usize],
        budget: &mut PathBudget,
    ) -> Result<CheckedRecordPath, TypeContextError> {
        budget.work(indices.len().saturating_add(1))?;
        if indices.len() >= 256 {
            return Err(TypeContextError::BudgetExceeded {
                resource: "record path depth",
            });
        }
        budget.metadata(path_bytes(indices.len(), size_of::<CheckedRecordPath>())?)?;
        let target = self
            .project(indices)
            .ok_or(TypeContextError::InvalidRecordPath)?;
        let mut path = Vec::new();
        path.try_reserve_exact(indices.len())
            .map_err(|_| path_allocation_error())?;
        path.extend_from_slice(indices);
        Ok(CheckedRecordPath {
            root: self.clone(),
            target,
            indices: path,
        })
    }
    /// Describe a whole-field install through record parents only. This does
    /// not authenticate an incoming owner, its active tag, or write permission.
    pub fn replace_record_field(
        &self,
        path: CheckedRecordPath,
        replacement: &Self,
        budget: &mut PathBudget,
    ) -> Result<RecordFieldUpdate, TypeContextError> {
        budget.work(path_add(
            self.equality_work(&path.root),
            path.indices.len(),
        )?)?;
        if self != &path.root || !path.target.same_type(replacement) {
            return Err(TypeContextError::ForeignTypeId);
        }
        if path.indices.is_empty() {
            return Err(TypeContextError::InvalidRecordPath);
        }
        if path.indices.len() >= 256 {
            return Err(TypeContextError::BudgetExceeded {
                resource: "record path depth",
            });
        }
        budget.work(path.target.equality_work(replacement))?;
        let unchanged = path.target == *replacement;
        let stack_bytes = if unchanged {
            size_of::<Vec<OwnershipShape>>()
        } else {
            path_add(
                size_of::<Vec<OwnershipShape>>(),
                path.indices
                    .len()
                    .checked_mul(size_of::<OwnershipShape>())
                    .ok_or(TypeContextError::BudgetExceeded {
                        resource: "initialized path metadata",
                    })?,
            )?
        };
        let mut bytes = path_add(
            path_add(
                self.retained_selection_cost().0,
                replacement.retained_selection_cost().0,
            )?,
            path_add(
                stack_bytes,
                path_bytes(path.indices.len(), size_of::<RecordFieldUpdate>())?,
            )?,
        )?;
        budget.metadata(bytes)?;
        budget.work(stack_bytes)?;
        let mut ancestors = Vec::new();
        if !unchanged {
            ancestors
                .try_reserve_exact(path.indices.len())
                .map_err(|_| path_allocation_error())?;
        }
        let mut target = self.clone();
        for &index in &path.indices {
            if !target.is_record() {
                return Err(TypeContextError::InvalidRecordPath);
            }
            let child = target
                .field(index)
                .ok_or(TypeContextError::InvalidRecordPath)?;
            if !unchanged {
                ancestors.push(target);
            }
            target = child;
        }
        if unchanged {
            return Ok(RecordFieldUpdate {
                old_path: path,
                shape: self.clone(),
            });
        }
        let mut installed = replacement.clone();
        for (parent, &index) in ancestors.into_iter().zip(&path.indices).rev() {
            let count = parent.field_count();
            let allocation = path_add(
                size_of::<OwnershipSelection>() + 2 * size_of::<usize>(),
                count.checked_mul(size_of::<OwnershipShape>()).ok_or(
                    TypeContextError::BudgetExceeded {
                        resource: "initialized path metadata",
                    },
                )?,
            )?;
            bytes = path_add(bytes, allocation)?;
            budget.metadata(bytes)?;
            budget.work(path_add(allocation, count.saturating_mul(10))?)?;
            let mut children = Vec::new();
            children
                .try_reserve_exact(count)
                .map_err(|_| path_allocation_error())?;
            let mut leaves = 0usize;
            let mut depth = 0usize;
            let mut selection_work = 1usize;
            let mut selected_nodes_edges = (1usize, count);
            let mut retained_cost = (
                size_of::<OwnershipShape>()
                    + size_of::<OwnershipSelection>()
                    + 2 * size_of::<usize>(),
                1usize,
            );
            let mut nested = false;
            let mut requires_shared_outcome_operations = false;
            for field in 0..count {
                let child = if field == index {
                    installed.clone()
                } else {
                    parent.field(field).expect("sealed record child")
                };
                leaves = path_add(leaves, child.leaf_count())?;
                depth = depth.max(child.depth_bound());
                selection_work = path_add(selection_work, child.selection_work().max(1))?;
                let (child_bytes, child_work) = child.retained_selection_cost();
                retained_cost.0 = path_add(retained_cost.0, child_bytes)?;
                retained_cost.1 = path_add(retained_cost.1, child_work)?;
                let (nodes, edges) = child.selected_nodes_edges();
                selected_nodes_edges.0 = path_add(selected_nodes_edges.0, nodes)?;
                selected_nodes_edges.1 = path_add(selected_nodes_edges.1, edges)?;
                nested |= child.active_variant.is_some() || child.selected_children().is_some();
                requires_shared_outcome_operations |= child.requires_shared_outcome_operations();
                children.push(child);
            }
            if leaves > 4096 || depth >= 256 {
                return Err(TypeContextError::BudgetExceeded {
                    resource: "nested active leaves/depth",
                });
            }
            if selected_nodes_edges.0 > 4096 || selected_nodes_edges.1 > 65536 {
                return Err(TypeContextError::BudgetExceeded {
                    resource: "nested active nodes/edges",
                });
            }
            if retained_cost.0 > 1_048_576
                || retained_cost.1 > 1_000_000
                || selection_work > 1_000_000
            {
                return Err(TypeContextError::BudgetExceeded {
                    resource: "nested active metadata/work",
                });
            }
            installed = Self {
                context: parent.context,
                root: parent.root,
                data: parent.data,
                active_variant: parent.active_variant,
                selection: nested.then(|| {
                    Arc::new(OwnershipSelection {
                        active_fields: None,
                        children: Some(children),
                        leaf_count: leaves,
                        depth_bound: depth + 1,
                        selection_work,
                        retained_cost,
                        selected_nodes_edges,
                    })
                }),
                requires_shared_outcome_operations,
            };
        }
        Ok(RecordFieldUpdate {
            old_path: path,
            shape: installed,
        })
    }
    /// Declaration-path order, bounded at derivation before occurrence expansion.
    pub fn leaf_paths(&self) -> Vec<Vec<usize>> {
        if self.leaf_count() == 0 {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(self.leaf_count());
        let mut stack = vec![(self.clone(), Vec::new())];
        while let Some((shape, path)) = stack.pop() {
            if shape.leaf_count() == 0 {
                continue;
            }
            if !shape.is_product() {
                out.push(path);
                continue;
            }
            for field in (0..shape.field_count()).rev() {
                let child = shape.field(field).expect("sealed child shape");
                if child.leaf_count() != 0 {
                    let mut next = path.clone();
                    next.push(field);
                    stack.push((child, next));
                }
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SharedOutcomeFamily {
    LocalUpgrade,
    AtomicUpgrade,
    LocalUnwrap,
    AtomicUnwrap,
}

/// Sealed nominal sum interface. The payload cases retain independent shapes,
/// leaf counts and context identity. It is not a flattened record or an active
/// tag proof; the CFG switch selects the actual case at each boundary.
#[derive(Clone, Debug)]
pub struct UnionOwnershipShape {
    cases: Arc<Vec<OwnershipShape>>,
    requires_shared_outcome_operations: bool,
    // Charged derivation bounds include temporary metadata, conservatively
    // covering the retained selected contracts without traversing them again.
    derivation_cost: (usize, usize),
    max_leaf_count: usize,
}
impl PartialEq for UnionOwnershipShape {
    fn eq(&self, other: &Self) -> bool {
        self.cases == other.cases
            && self.requires_shared_outcome_operations == other.requires_shared_outcome_operations
    }
}
impl Eq for UnionOwnershipShape {}
impl std::hash::Hash for UnionOwnershipShape {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // Accounting costs do not change the authenticated semantic contract.
        std::hash::Hash::hash(&self.cases, state);
        std::hash::Hash::hash(&self.requires_shared_outcome_operations, state);
    }
}

impl UnionOwnershipShape {
    /// Named single-payload descriptor query; never authenticates a live tag.
    /// Ordered intrinsic cases make this constant work even when Extracted has
    /// several nested selections and `case(0)` cannot name one selected product.
    pub fn payload_type(&self, variant: usize) -> Option<Type> {
        let root = self.cases.first()?;
        let index = match &root.context.inner.types[root.root.index] {
            TypeDefinition::TaggedUnion { variants, .. } => {
                let fields = &variants.get(variant)?.fields;
                if fields.len() != 1 || fields[0].name != "payload" {
                    return None;
                }
                fields[0].ty
            }
            TypeDefinition::LocalUpgrade { .. } | TypeDefinition::AtomicUpgrade { .. }
                if variant == 0 =>
            {
                *root.active_fields()?.first()?
            }
            TypeDefinition::LocalUnwrap { payload } | TypeDefinition::AtomicUnwrap { payload } => {
                match variant {
                    0 => *payload,
                    1 => *self.cases.last()?.active_fields()?.first()?,
                    _ => return None,
                }
            }
            _ => return None,
        };
        root.context.ground_type(index).ok()
    }
    /// Describes the exact intrinsic root; this does not authenticate a live tag.
    pub(crate) fn shared_outcome(&self) -> Option<(SharedOutcomeFamily, TypeId)> {
        self.cases[0].shared_outcome()
    }

    pub(crate) fn derivation_cost(&self) -> (usize, usize) {
        self.derivation_cost
    }

    pub fn requires_shared_outcome_operations(&self) -> bool {
        self.requires_shared_outcome_operations
    }
    pub fn ground_type(&self) -> Type {
        self.cases[0].ground_type()
    }
    pub fn canonical_hash(&self) -> [u8; 32] {
        self.cases[0].canonical_hash()
    }
    pub fn capabilities(&self) -> Capabilities {
        self.cases[0].capabilities()
    }
    pub fn case_count(&self) -> usize {
        self.cases[0].variant_count().expect("sealed union")
    }
    pub fn alternative_count(&self) -> usize {
        self.cases.len()
    }
    pub fn alternatives(&self) -> &[OwnershipShape] {
        &self.cases
    }
    pub fn case(&self, variant: usize) -> Option<&OwnershipShape> {
        let mut cases = self
            .cases
            .iter()
            .filter(|shape| shape.active_variant() == Some(variant));
        let shape = cases.next()?;
        cases.next().is_none().then_some(shape)
    }
    pub fn max_leaf_count(&self) -> usize {
        self.max_leaf_count
    }
}

/// Sealed selected ownership cases for any authenticated root. Record cases
/// retain nested active paths without inventing a root discriminant. These
/// descriptor choices grant neither a live tag nor intrinsic minting authority.
#[derive(Clone, Debug)]
pub struct OwnershipAlternatives {
    cases: Arc<Vec<OwnershipShape>>,
    max_leaf_count: usize,
    requires_shared_outcome_operations: bool,
    derivation_cost: (usize, usize),
}
impl PartialEq for OwnershipAlternatives {
    fn eq(&self, other: &Self) -> bool {
        self.cases == other.cases
            && self.requires_shared_outcome_operations == other.requires_shared_outcome_operations
    }
}
impl Eq for OwnershipAlternatives {}
impl std::hash::Hash for OwnershipAlternatives {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&self.cases, state);
        std::hash::Hash::hash(&self.requires_shared_outcome_operations, state);
    }
}
impl OwnershipAlternatives {
    pub fn alternatives(&self) -> &[OwnershipShape] {
        &self.cases
    }
    pub fn alternative_count(&self) -> usize {
        self.cases.len()
    }
    pub fn max_leaf_count(&self) -> usize {
        self.max_leaf_count
    }
    pub fn capabilities(&self) -> Capabilities {
        self.cases[0].capabilities()
    }
    pub fn ground_type(&self) -> Type {
        self.cases[0].ground_type()
    }
    pub fn is_record(&self) -> bool {
        self.cases[0].is_record()
    }
    pub fn requires_shared_outcome_operations(&self) -> bool {
        self.requires_shared_outcome_operations
    }
    pub(crate) fn derivation_cost(&self) -> (usize, usize) {
        self.derivation_cost
    }
    pub(crate) fn single(&self) -> Option<&OwnershipShape> {
        (self.cases.len() == 1).then(|| &self.cases[0])
    }
}
impl From<OwnershipShape> for OwnershipAlternatives {
    fn from(shape: OwnershipShape) -> Self {
        // Retaining one selected descriptor does not authenticate its live tag.
        let (metadata, work) = shape.retained_selection_cost();
        let bytes = metadata.saturating_add(
            size_of::<Self>() + size_of::<Vec<OwnershipShape>>() + 2 * size_of::<usize>(),
        );
        Self {
            max_leaf_count: shape.leaf_count(),
            requires_shared_outcome_operations: shape.requires_shared_outcome_operations(),
            cases: Arc::new(vec![shape]),
            derivation_cost: (bytes, work),
        }
    }
}
impl From<UnionOwnershipShape> for OwnershipAlternatives {
    fn from(shape: UnionOwnershipShape) -> Self {
        Self {
            cases: shape.cases,
            max_leaf_count: shape.max_leaf_count,
            requires_shared_outcome_operations: shape.requires_shared_outcome_operations,
            derivation_cost: shape.derivation_cost,
        }
    }
}

/// Authenticated immutable storage descriptions behind one exact strong handle.
/// This descriptor grants no live loan, owning payload, runtime storage, or
/// executable access authority. Only a validated context can construct it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SharedPayloadProjection {
    handle: OwnershipShape,
    payload: OwnershipAlternatives,
}
impl SharedPayloadProjection {
    /// Additional retained wrapper bytes and constant-time validation work when
    /// both input contracts have already been derived and charged.
    pub(crate) const FROM_CONTRACTS_COST: (usize, usize) = (size_of::<Self>(), 3);

    pub(crate) fn from_contracts(
        handle: OwnershipShape,
        payload: OwnershipAlternatives,
    ) -> Result<Self, TypeContextError> {
        if !matches!(
            handle.shared_handle(),
            Some((
                SharedHandleFamily::LocalStrong | SharedHandleFamily::AtomicStrong,
                _
            ))
        ) {
            return Err(TypeContextError::UnsupportedSharedStorage {
                owner: handle.root.index,
            });
        }
        // Every sealed alternatives contract has one exact invocation-bound
        // root across all selections, so validation never walks the cases.
        let storage = &payload.cases[0];
        if !handle.shared_payload_matches(storage) {
            return Err(TypeContextError::ForeignTypeId);
        }
        if storage.is_copy() {
            return Err(TypeContextError::UnsupportedSharedStorage {
                owner: handle.root.index,
            });
        }
        Ok(Self { handle, payload })
    }

    pub fn handle(&self) -> &OwnershipShape {
        &self.handle
    }
    pub fn payload(&self) -> &OwnershipAlternatives {
        &self.payload
    }
    #[cfg(test)]
    pub(crate) fn derivation_cost(&self) -> (usize, usize) {
        let (bytes, work) = self.payload.derivation_cost();
        (
            bytes.saturating_add(size_of::<Self>() - size_of::<OwnershipAlternatives>()),
            work.saturating_add(1 + Self::FROM_CONTRACTS_COST.1),
        )
    }
}

/// A source-authenticated, input-relative immutable storage description.
/// This sealed descriptor grants no ownership, live loan, or executable authority.
#[derive(Clone, Debug)]
pub struct SourceLoanProjection {
    input: OwnershipAlternatives,
    target: OwnershipAlternatives,
    path: Arc<Vec<LoanPathStep>>,
    steps: Arc<Vec<SourceLoanProjectionStep>>,
    derivation_cost: (usize, usize),
    crosses_payload: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SourceLoanProjectionStep {
    RecordField {
        parent: OwnershipAlternatives,
        field: usize,
        child: OwnershipAlternatives,
    },
    SharedPayload {
        projection: SharedPayloadProjection,
    },
}

impl PartialEq for SourceLoanProjection {
    fn eq(&self, other: &Self) -> bool {
        self.input == other.input
            && self.target == other.target
            && self.path == other.path
            && self.steps == other.steps
    }
}
impl Eq for SourceLoanProjection {}

impl std::hash::Hash for SourceLoanProjection {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&self.input, state);
        std::hash::Hash::hash(&self.target, state);
        std::hash::Hash::hash(&self.steps, state);
    }
}

impl SourceLoanProjection {
    pub fn input(&self) -> &OwnershipAlternatives {
        &self.input
    }
    pub fn target(&self) -> &OwnershipAlternatives {
        &self.target
    }
    pub fn path(&self) -> &[LoanPathStep] {
        &self.path
    }
    pub fn crosses_payload(&self) -> bool {
        self.crosses_payload
    }
    pub(crate) fn steps(&self) -> &[SourceLoanProjectionStep] {
        &self.steps
    }
    /// Additional retained wrappers and validation work, excluding cached contracts.
    pub(crate) fn derivation_cost(&self) -> (usize, usize) {
        self.derivation_cost
    }
}

impl TypeContext {
    /// Authenticate a tagged source path using already charged invocation-local
    /// contracts. Opaque payload metadata never adds a type to these maps.
    pub(crate) fn source_loan_projection_from_contracts(
        &self,
        root: Type,
        path: &[LoanPathStep],
        contracts: &BTreeMap<Type, OwnershipAlternatives>,
        projections: &BTreeMap<Type, SharedPayloadProjection>,
        limits: OwnershipShapeLimits,
        allowances: (usize, usize),
    ) -> Result<SourceLoanProjection, TypeContextError> {
        if path.len() >= limits.max_depth.min(256)
            || path.len().saturating_add(1) > limits.max_nodes.min(4096)
            || path.len() > limits.max_edges.min(65536)
            || limits.max_leaves == 0
        {
            return Err(TypeContextError::BudgetExceeded {
                resource: "source loan projection path",
            });
        }
        if allowances.0 == 0 || allowances.1 == 0 {
            return Err(TypeContextError::BudgetExceeded {
                resource: "source loan projection allowances",
            });
        }
        let mut budget = PathBudget::new(PathLimits {
            max_metadata_bytes: allowances.0.min(1_048_576),
            max_work: allowances.1.min(1_000_000),
            ..Default::default()
        })?;
        let bytes = path_add(
            size_of::<SourceLoanProjection>()
                + 2 * (size_of::<Vec<usize>>() + 2 * size_of::<usize>()),
            path.len()
                .checked_mul(size_of::<LoanPathStep>() + size_of::<SourceLoanProjectionStep>())
                .ok_or_else(path_allocation_error)?,
        )?;
        budget.metadata(bytes)?;
        // A BTreeMap node has at most eleven keys. This conservative height
        // bound charges every map search before traversing or retaining steps.
        let lookup_work = 12
            * (usize::BITS as usize - contracts.len().leading_zeros() as usize
                + usize::BITS as usize
                - projections.len().leading_zeros() as usize
                + 2);
        budget.work(
            path.len()
                .saturating_mul(2)
                .saturating_add(1)
                .saturating_mul(lookup_work + 16),
        )?;
        let input = self.source_loan_contract(root, contracts, limits, &mut budget)?;
        let mut current = input;
        let mut crosses_payload = false;
        for step in path {
            match *step {
                LoanPathStep::RecordField(field) => {
                    let parent = &current.cases[0];
                    let TypeDefinition::Record { fields, .. } =
                        &self.inner.types[parent.root.index]
                    else {
                        return Err(TypeContextError::InvalidRecordPath);
                    };
                    let child = fields
                        .get(field)
                        .ok_or(TypeContextError::InvalidRecordPath)?;
                    let child = self.source_loan_contract(
                        self.ground_type(child.ty)?,
                        contracts,
                        limits,
                        &mut budget,
                    )?;
                    current = child;
                }
                LoanPathStep::SharedPayload { family } => {
                    let handle = &current.cases[0];
                    let (actual_family, payload_id) = handle
                        .shared_handle()
                        .ok_or(TypeContextError::InvalidRecordPath)?;
                    if family != actual_family
                        || !matches!(
                            family,
                            SharedHandleFamily::LocalStrong | SharedHandleFamily::AtomicStrong
                        )
                    {
                        return Err(TypeContextError::InvalidRecordPath);
                    }
                    let projection = projections
                        .get(&handle.ground_type())
                        .ok_or(TypeContextError::InvalidRecordPath)?;
                    let payload = self.source_loan_contract(
                        self.ground_type_of(&payload_id)?,
                        contracts,
                        limits,
                        &mut budget,
                    )?;
                    if projection.handle.root != handle.root
                        || projection.payload.cases[0].root != payload_id
                    {
                        return Err(TypeContextError::ForeignTypeId);
                    }
                    if !Arc::ptr_eq(&projection.payload.cases, &payload.cases) {
                        budget.work(
                            projection
                                .payload
                                .derivation_cost
                                .1
                                .saturating_add(payload.derivation_cost.1),
                        )?;
                        if projection.payload != *payload {
                            return Err(TypeContextError::ForeignTypeId);
                        }
                    }
                    current = payload;
                    crosses_payload = true;
                }
            }
        }
        let target = &current.cases[0];
        if target.is_copy() || target.variant_count().is_some() && !crosses_payload {
            return Err(TypeContextError::UnsupportedSharedStorage {
                owner: target.root.index,
            });
        }
        let target = current;
        // Validation is complete before any heap allocation. Retention revisits
        // only direct cached edges, never selected products or payload graphs.
        let mut steps = Vec::new();
        steps
            .try_reserve_exact(path.len())
            .map_err(|_| path_allocation_error())?;
        current = input;
        for step in path {
            match *step {
                LoanPathStep::RecordField(field) => {
                    let TypeDefinition::Record { fields, .. } =
                        &self.inner.types[current.cases[0].root.index]
                    else {
                        unreachable!("validated source record step");
                    };
                    let child_ty = self
                        .ground_type(fields[field].ty)
                        .expect("validated source field type");
                    let child = &contracts[&child_ty];
                    steps.push(SourceLoanProjectionStep::RecordField {
                        parent: current.clone(),
                        field,
                        child: child.clone(),
                    });
                    current = child;
                }
                LoanPathStep::SharedPayload { .. } => {
                    let projection = &projections[&current.ground_type()];
                    steps.push(SourceLoanProjectionStep::SharedPayload {
                        projection: projection.clone(),
                    });
                    current = &contracts[&projection.payload().ground_type()];
                }
            }
        }
        let mut retained_path = Vec::new();
        retained_path
            .try_reserve_exact(path.len())
            .map_err(|_| path_allocation_error())?;
        retained_path.extend_from_slice(path);
        Ok(SourceLoanProjection {
            input: input.clone(),
            target: target.clone(),
            path: Arc::new(retained_path),
            steps: Arc::new(steps),
            crosses_payload,
            derivation_cost: (bytes, budget.work_used()),
        })
    }

    fn source_loan_contract<'a>(
        &self,
        ty: Type,
        contracts: &'a BTreeMap<Type, OwnershipAlternatives>,
        limits: OwnershipShapeLimits,
        budget: &mut PathBudget,
    ) -> Result<&'a OwnershipAlternatives, TypeContextError> {
        let contract = contracts
            .get(&ty)
            .ok_or(TypeContextError::InvalidRecordPath)?;
        budget.work(contract.alternative_count().saturating_add(1))?;
        let expected = self.type_id_of(ty)?;
        // Inspect cached bounds only; do not expand selected products or walk
        // recursive payload graphs a second time.
        for shape in contract.alternatives() {
            if shape.root != expected {
                return Err(TypeContextError::ForeignTypeId);
            }
            let (nodes, edges) = shape.selected_nodes_edges();
            if shape.depth_bound() > limits.max_depth.min(256)
                || shape.leaf_count() > limits.max_leaves.min(4096)
                || nodes > limits.max_nodes.min(4096)
                || edges > limits.max_edges.min(65536)
            {
                return Err(TypeContextError::BudgetExceeded {
                    resource: "source loan projection contract",
                });
            }
        }
        Ok(contract)
    }
}

#[cfg(test)]
mod source_loan_projection_tests {
    use super::*;

    fn context() -> TypeContext {
        let nominal = |name: &str| NominalIdentity {
            source_digest: [19; 32],
            declaration: name.into(),
            arguments: vec![],
        };
        let field = |name: &str, ty| Field {
            name: name.into(),
            ty,
        };
        TypeContext::validate(
            &RawTypeTable {
                types: vec![
                    TypeDefinition::OwnedText,
                    TypeDefinition::OwnedBytes,
                    TypeDefinition::Primitive(Type::I64),
                    TypeDefinition::Primitive(Type::BufferI64),
                    TypeDefinition::TaggedUnion {
                        identity: nominal("Choice"),
                        variants: vec![Variant {
                            name: "Text".into(),
                            fields: vec![field("value", 0)],
                        }],
                    },
                    TypeDefinition::Record {
                        identity: nominal("Payload"),
                        fields: vec![field("text", 0), field("buffer", 3), field("count", 2)],
                    },
                    TypeDefinition::LocalShared { payload: 5 },
                    TypeDefinition::AtomicShared { payload: 5 },
                    TypeDefinition::LocalWeak { payload: 5 },
                    TypeDefinition::Record {
                        identity: nominal("OtherPayload"),
                        fields: vec![field("text", 0)],
                    },
                    TypeDefinition::LocalShared { payload: 9 },
                    TypeDefinition::Record {
                        identity: nominal("Root"),
                        fields: vec![field("local", 6), field("atomic", 7)],
                    },
                    TypeDefinition::Record {
                        identity: nominal("Nested"),
                        fields: vec![field("next", 7)],
                    },
                    TypeDefinition::LocalShared { payload: 12 },
                    TypeDefinition::LocalShared { payload: 2 },
                    TypeDefinition::LocalShared { payload: 4 },
                    TypeDefinition::Record {
                        identity: nominal("SumField"),
                        fields: vec![field("choice", 4), field("strong", 6)],
                    },
                ],
            },
            &TypeContextLimits::default(),
        )
        .unwrap()
    }

    fn contracts(c: &TypeContext) -> BTreeMap<Type, OwnershipAlternatives> {
        (0..c.len())
            .map(|index| {
                let ty = c.ground_type(index).unwrap();
                (
                    ty,
                    c.affine_ownership_alternatives(ty, Default::default())
                        .unwrap(),
                )
            })
            .collect()
    }

    fn projections(
        contracts: &BTreeMap<Type, OwnershipAlternatives>,
    ) -> BTreeMap<Type, SharedPayloadProjection> {
        [(6, 5), (7, 5), (10, 9), (13, 12)]
            .into_iter()
            .map(|(handle, payload)| {
                let ty = Type::Defined(handle);
                (
                    ty,
                    SharedPayloadProjection::from_contracts(
                        contracts[&ty].single().unwrap().clone(),
                        contracts[&Type::Defined(payload)].clone(),
                    )
                    .unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn exact_tagged_steps_bind_nominal_types_and_reuse_cached_storage() {
        use LoanPathStep::{RecordField, SharedPayload};
        let c = context();
        let contracts = contracts(&c);
        let projections = projections(&contracts);
        for (root, path, target, payload) in [
            (
                11,
                vec![
                    RecordField(0),
                    SharedPayload {
                        family: SharedHandleFamily::LocalStrong,
                    },
                    RecordField(0),
                ],
                Type::Defined(0),
                true,
            ),
            (
                11,
                vec![
                    RecordField(1),
                    SharedPayload {
                        family: SharedHandleFamily::AtomicStrong,
                    },
                    RecordField(1),
                ],
                Type::BufferI64,
                true,
            ),
            (
                13,
                vec![
                    SharedPayload {
                        family: SharedHandleFamily::LocalStrong,
                    },
                    RecordField(0),
                    SharedPayload {
                        family: SharedHandleFamily::AtomicStrong,
                    },
                    RecordField(0),
                ],
                Type::Defined(0),
                true,
            ),
            (5, vec![RecordField(0)], Type::Defined(0), false),
            (6, vec![], Type::Defined(6), false),
        ] {
            let result = c
                .source_loan_projection_from_contracts(
                    Type::Defined(root),
                    &path,
                    &contracts,
                    &projections,
                    Default::default(),
                    (1_048_576, 1_000_000),
                )
                .unwrap();
            assert_eq!(result.input(), &contracts[&Type::Defined(root)]);
            assert_eq!(result.target().ground_type(), target);
            assert_eq!(result.path(), path);
            assert_eq!(result.crosses_payload(), payload);
            for step in result.steps() {
                match step {
                    SourceLoanProjectionStep::RecordField {
                        parent,
                        field,
                        child,
                    } => {
                        assert_eq!(
                            parent.alternatives()[0].field_type(*field),
                            Some(child.ground_type())
                        );
                        assert!(Arc::ptr_eq(
                            &parent.cases,
                            &contracts[&parent.ground_type()].cases
                        ));
                        assert!(Arc::ptr_eq(
                            &child.cases,
                            &contracts[&child.ground_type()].cases
                        ));
                    }
                    SourceLoanProjectionStep::SharedPayload { projection } => {
                        let cached = &projections[&projection.handle().ground_type()];
                        assert_eq!(projection, cached);
                        assert!(Arc::ptr_eq(
                            &projection.payload.cases,
                            &cached.payload.cases
                        ));
                    }
                }
            }
            let cloned = result.clone();
            assert_eq!(cloned, result);
            assert!(Arc::ptr_eq(&result.steps, &cloned.steps));
            assert!(Arc::ptr_eq(&result.path, &cloned.path));
        }
    }

    #[test]
    fn malformed_paths_and_unsupported_retained_targets_are_refused() {
        use LoanPathStep::{RecordField, SharedPayload};
        let c = context();
        let contracts = contracts(&c);
        let projections = projections(&contracts);
        for (root, path) in [
            (
                6,
                vec![SharedPayload {
                    family: SharedHandleFamily::AtomicStrong,
                }],
            ),
            (
                8,
                vec![SharedPayload {
                    family: SharedHandleFamily::LocalWeak,
                }],
            ),
            (
                8,
                vec![SharedPayload {
                    family: SharedHandleFamily::LocalStrong,
                }],
            ),
            (
                5,
                vec![SharedPayload {
                    family: SharedHandleFamily::LocalStrong,
                }],
            ),
            (6, vec![RecordField(0)]),
            (5, vec![RecordField(usize::MAX)]),
            (5, vec![RecordField(2)]),
            (16, vec![RecordField(0)]),
            (16, vec![RecordField(0), RecordField(0)]),
            (
                14,
                vec![SharedPayload {
                    family: SharedHandleFamily::LocalStrong,
                }],
            ),
            (
                15,
                vec![SharedPayload {
                    family: SharedHandleFamily::LocalStrong,
                }],
            ),
        ] {
            assert!(
                c.source_loan_projection_from_contracts(
                    Type::Defined(root),
                    &path,
                    &contracts,
                    &projections,
                    Default::default(),
                    (1_048_576, 1_000_000),
                )
                .is_err()
            );
        }
        assert!(
            c.source_loan_projection_from_contracts(
                Type::I64,
                &[],
                &contracts,
                &projections,
                Default::default(),
                (1_048_576, 1_000_000),
            )
            .is_err()
        );
    }

    #[test]
    fn every_intermediate_and_cached_payload_requires_exact_source_authority() {
        let c = context();
        let original = contracts(&c);
        let cached = projections(&original);
        let path = [
            LoanPathStep::RecordField(0),
            LoanPathStep::SharedPayload {
                family: SharedHandleFamily::LocalStrong,
            },
            LoanPathStep::RecordField(0),
        ];
        for missing in [11, 6, 5, 0] {
            let mut contracts = original.clone();
            contracts.remove(&Type::Defined(missing));
            assert!(
                c.source_loan_projection_from_contracts(
                    Type::Defined(11),
                    &path,
                    &contracts,
                    &cached,
                    Default::default(),
                    (1_048_576, 1_000_000),
                )
                .is_err()
            );
        }
        let foreign = contracts(&context());
        for replaced in [11, 6, 5, 0] {
            let mut contracts = original.clone();
            contracts.insert(
                Type::Defined(replaced),
                foreign[&Type::Defined(replaced)].clone(),
            );
            assert!(matches!(
                c.source_loan_projection_from_contracts(
                    Type::Defined(11),
                    &path,
                    &contracts,
                    &cached,
                    Default::default(),
                    (1_048_576, 1_000_000),
                ),
                Err(TypeContextError::ForeignTypeId)
            ));
        }
        for substitute in [7, 10] {
            let mut projections = cached.clone();
            projections.insert(Type::Defined(6), cached[&Type::Defined(substitute)].clone());
            assert!(
                c.source_loan_projection_from_contracts(
                    Type::Defined(11),
                    &path,
                    &original,
                    &projections,
                    Default::default(),
                    (1_048_576, 1_000_000),
                )
                .is_err()
            );
        }
        let mut no_payload = original.clone();
        no_payload.remove(&Type::Defined(5));
        assert!(
            c.source_loan_projection_from_contracts(
                Type::Defined(5),
                &[],
                &no_payload,
                &cached,
                Default::default(),
                (1_048_576, 1_000_000),
            )
            .is_err()
        );
        assert!(
            c.source_loan_projection_from_contracts(
                Type::Defined(11),
                &path,
                &original,
                &BTreeMap::new(),
                Default::default(),
                (1_048_576, 1_000_000),
            )
            .is_err()
        );
    }

    #[test]
    fn exact_remaining_allowances_precharge_whole_descriptor_without_cache_changes() {
        let c = context();
        let contracts = contracts(&c);
        let projections = projections(&contracts);
        let path = [LoanPathStep::SharedPayload {
            family: SharedHandleFamily::LocalStrong,
        }];
        let derive = |allowances, limits| {
            c.source_loan_projection_from_contracts(
                Type::Defined(6),
                &path,
                &contracts,
                &projections,
                limits,
                allowances,
            )
        };
        let expected = derive((1_048_576, 1_000_000), Default::default()).unwrap();
        let (bytes, work) = expected.derivation_cost();
        assert_eq!(derive((bytes, work), Default::default()).unwrap(), expected);
        for allowances in [(bytes - 1, work), (bytes, work - 1), (0, work), (bytes, 0)] {
            assert!(matches!(
                derive(allowances, Default::default()),
                Err(TypeContextError::BudgetExceeded { .. })
            ));
        }
        for limits in [
            OwnershipShapeLimits {
                max_nodes: 1,
                ..Default::default()
            },
            OwnershipShapeLimits {
                max_edges: 0,
                ..Default::default()
            },
            OwnershipShapeLimits {
                max_depth: 1,
                ..Default::default()
            },
            OwnershipShapeLimits {
                max_leaves: 0,
                ..Default::default()
            },
        ] {
            assert!(matches!(
                derive((bytes, work), limits),
                Err(TypeContextError::BudgetExceeded { .. })
            ));
        }
        assert_eq!(derive((bytes, work), Default::default()).unwrap(), expected);
        assert_eq!(
            contracts[&Type::Defined(6)].alternatives()[0].leaf_count(),
            1
        );
    }

    #[test]
    fn semantic_projection_identity_ignores_cache_accounting_but_not_nominal_context() {
        let c = context();
        let contracts = contracts(&c);
        let cached = projections(&contracts);
        let path = [LoanPathStep::SharedPayload {
            family: SharedHandleFamily::LocalStrong,
        }];
        let derive = |projections: &BTreeMap<Type, SharedPayloadProjection>| {
            c.source_loan_projection_from_contracts(
                Type::Defined(6),
                &path,
                &contracts,
                projections,
                Default::default(),
                (1_048_576, 1_000_000),
            )
        };
        let original = derive(&cached).unwrap();
        // A separately derived equivalent cache remains the same semantic
        // descriptor, despite the additional charged comparison work.
        let mut equivalent = cached.clone();
        equivalent.insert(
            Type::Defined(6),
            c.shared_payload_projection(Type::Defined(6), Default::default())
                .unwrap(),
        );
        let repeated = derive(&equivalent).unwrap();
        assert_eq!(original, repeated);
        let hash = |projection: &SourceLoanProjection| {
            use std::hash::{Hash, Hasher};
            let mut state = std::collections::hash_map::DefaultHasher::new();
            projection.hash(&mut state);
            state.finish()
        };
        assert_eq!(hash(&original), hash(&repeated));
        let foreign = context()
            .shared_payload_projection(Type::Defined(6), Default::default())
            .unwrap();
        equivalent.insert(Type::Defined(6), foreign);
        assert!(matches!(
            derive(&equivalent),
            Err(TypeContextError::ForeignTypeId)
        ));
        let mut wrong_nominal = contracts.clone();
        wrong_nominal.insert(Type::Defined(5), contracts[&Type::Defined(9)].clone());
        assert!(matches!(
            c.source_loan_projection_from_contracts(
                Type::Defined(6),
                &path,
                &wrong_nominal,
                &cached,
                Default::default(),
                (1_048_576, 1_000_000),
            ),
            Err(TypeContextError::ForeignTypeId)
        ));
        for ty in [
            Type::Defined(0),
            Type::Defined(1),
            Type::BufferI64,
            Type::Defined(5),
        ] {
            let empty = c
                .source_loan_projection_from_contracts(
                    ty,
                    &[],
                    &contracts,
                    &cached,
                    Default::default(),
                    (1_048_576, 1_000_000),
                )
                .unwrap();
            assert_eq!(empty.input(), empty.target());
            assert!(!empty.crosses_payload());
        }
        let relation = |field, family| {
            c.source_loan_projection_from_contracts(
                Type::Defined(11),
                &[
                    LoanPathStep::RecordField(field),
                    LoanPathStep::SharedPayload { family },
                    LoanPathStep::RecordField(0),
                ],
                &contracts,
                &cached,
                Default::default(),
                (1_048_576, 1_000_000),
            )
            .unwrap()
        };
        let local = relation(0, SharedHandleFamily::LocalStrong);
        let atomic = relation(1, SharedHandleFamily::AtomicStrong);
        assert_eq!(local.input(), atomic.input());
        assert_eq!(local.target(), atomic.target());
        assert_ne!(local, atomic);
    }

    #[test]
    fn recursive_payload_paths_stay_finite_and_capped_without_unrolling_owners() {
        let c = TypeContext::validate(
            &RawTypeTable {
                types: vec![
                    TypeDefinition::Record {
                        identity: NominalIdentity {
                            source_digest: [21; 32],
                            declaration: "Node".into(),
                            arguments: vec![],
                        },
                        fields: vec![
                            Field {
                                name: "next".into(),
                                ty: 1,
                            },
                            Field {
                                name: "text".into(),
                                ty: 2,
                            },
                        ],
                    },
                    TypeDefinition::AtomicShared { payload: 0 },
                    TypeDefinition::OwnedText,
                ],
            },
            &TypeContextLimits::default(),
        )
        .unwrap();
        let contracts = contracts(&c);
        let projections = BTreeMap::from([(
            Type::Defined(1),
            SharedPayloadProjection::from_contracts(
                contracts[&Type::Defined(1)].single().unwrap().clone(),
                contracts[&Type::Defined(0)].clone(),
            )
            .unwrap(),
        )]);
        let mut path = Vec::new();
        for _ in 0..64 {
            path.push(LoanPathStep::SharedPayload {
                family: SharedHandleFamily::AtomicStrong,
            });
            path.push(LoanPathStep::RecordField(0));
        }
        let result = c
            .source_loan_projection_from_contracts(
                Type::Defined(1),
                &path,
                &contracts,
                &projections,
                Default::default(),
                (1_048_576, 1_000_000),
            )
            .unwrap();
        assert_eq!(result.target().ground_type(), Type::Defined(1));
        assert_eq!(result.input().max_leaf_count(), 1);
        assert_eq!(projections[&Type::Defined(1)].payload().max_leaf_count(), 2);
        path.extend_from_within(..);
        path.pop();
        let deepest = c
            .source_loan_projection_from_contracts(
                Type::Defined(1),
                &path,
                &contracts,
                &projections,
                Default::default(),
                (1_048_576, 1_000_000),
            )
            .unwrap();
        assert_eq!(deepest.target().ground_type(), Type::Defined(0));
        path.push(LoanPathStep::RecordField(0));
        assert!(matches!(
            c.source_loan_projection_from_contracts(
                Type::Defined(1),
                &path,
                &contracts,
                &projections,
                OwnershipShapeLimits {
                    max_depth: usize::MAX,
                    ..Default::default()
                },
                (usize::MAX, usize::MAX),
            ),
            Err(TypeContextError::BudgetExceeded { .. })
        ));
    }
}

#[cfg(test)]
mod shared_payload_projection_tests {
    use super::*;

    fn context() -> TypeContext {
        let field = |name: &str, ty| Field {
            name: name.into(),
            ty,
        };
        let nominal = |name: &str| NominalIdentity {
            source_digest: [5; 32],
            declaration: name.into(),
            arguments: vec![],
        };
        TypeContext::validate(
            &RawTypeTable {
                types: vec![
                    TypeDefinition::OwnedText,
                    TypeDefinition::OwnedBytes,
                    TypeDefinition::Primitive(Type::I64),
                    TypeDefinition::TaggedUnion {
                        identity: nominal("Choice"),
                        variants: vec![
                            Variant {
                                name: "Empty".into(),
                                fields: vec![],
                            },
                            Variant {
                                name: "Text".into(),
                                fields: vec![field("text", 0)],
                            },
                        ],
                    },
                    TypeDefinition::Record {
                        identity: nominal("Record"),
                        fields: vec![field("count", 2), field("choice", 3)],
                    },
                    TypeDefinition::LocalShared { payload: 0 },
                    TypeDefinition::AtomicShared { payload: 0 },
                    TypeDefinition::LocalWeak { payload: 0 },
                    TypeDefinition::LocalShared { payload: 2 },
                    TypeDefinition::LocalShared { payload: 3 },
                    TypeDefinition::AtomicShared { payload: 4 },
                ],
            },
            &TypeContextLimits::default(),
        )
        .unwrap()
    }

    #[test]
    fn charged_contract_constructor_shares_storage_and_rejects_substituted_contracts() {
        let c = context();
        let handle = |ty| {
            c.affine_handle_shape(Type::Defined(ty), Default::default())
                .unwrap()
        };
        let payload = |ty| {
            c.affine_ownership_alternatives(ty, Default::default())
                .unwrap()
        };
        let source_handle = handle(10);
        let source_payload = payload(Type::Defined(4));
        let projection =
            SharedPayloadProjection::from_contracts(source_handle.clone(), source_payload.clone())
                .unwrap();
        assert!(Arc::ptr_eq(&projection.handle.data, &source_handle.data));
        assert!(Arc::ptr_eq(
            &projection.payload.cases,
            &source_payload.cases
        ));
        assert_eq!(projection.payload.alternative_count(), 2);
        let foreign = context()
            .affine_ownership_alternatives(Type::Defined(0), Default::default())
            .unwrap();
        for wrong_payload in [foreign, payload(Type::Defined(1))] {
            assert_eq!(
                SharedPayloadProjection::from_contracts(handle(5), wrong_payload).unwrap_err(),
                TypeContextError::ForeignTypeId
            );
        }
        for (owner, storage) in [(7, Type::Defined(0)), (8, Type::I64)] {
            assert_eq!(
                SharedPayloadProjection::from_contracts(handle(owner), payload(storage))
                    .unwrap_err(),
                TypeContextError::UnsupportedSharedStorage { owner }
            );
        }
        let variant =
            SharedPayloadProjection::from_contracts(handle(9), payload(Type::Defined(3))).unwrap();
        assert_eq!(variant.payload().alternative_count(), 2);
        assert!(
            variant
                .payload()
                .alternatives()
                .iter()
                .all(|shape| shape.active_variant().is_some())
        );
    }

    #[test]
    fn projection_derivation_precharges_wrapper_and_payload_metadata_and_work() {
        let c = context();
        for owner in [5, 6, 10] {
            let ty = Type::Defined(owner);
            let expected = c.shared_payload_projection(ty, Default::default()).unwrap();
            let (bytes, work) = expected.derivation_cost();
            assert_eq!(
                c.shared_payload_projection_budgeted(ty, Default::default(), bytes, work)
                    .unwrap(),
                expected
            );
            for (metadata, operations) in
                [(bytes - 1, work), (bytes, work - 1), (0, work), (bytes, 0)]
            {
                assert!(matches!(
                    c.shared_payload_projection_budgeted(
                        ty,
                        Default::default(),
                        metadata,
                        operations,
                    ),
                    Err(TypeContextError::BudgetExceeded { .. })
                ));
            }
            assert_eq!(
                c.shared_payload_projection_budgeted(ty, Default::default(), bytes, work)
                    .unwrap(),
                expected
            );
        }
    }
}

/// Allowances for initialization facts and individual charged path operations.
/// These do not enlarge the existing ownership leaf or depth limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathLimits {
    pub max_exceptions: usize,
    pub max_metadata_bytes: usize,
    pub max_work: usize,
}
impl Default for PathLimits {
    fn default() -> Self {
        Self {
            max_exceptions: 4096,
            max_metadata_bytes: 1_048_576,
            max_work: 1_000_000,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PathBudget {
    limits: PathLimits,
    work: usize,
    metadata_peak: usize,
}
impl PathBudget {
    pub fn new(mut limits: PathLimits) -> Result<Self, TypeContextError> {
        if limits.max_work == 0 || limits.max_metadata_bytes == 0 {
            return Err(TypeContextError::InvalidLimits);
        }
        limits.max_exceptions = limits.max_exceptions.min(4096);
        limits.max_metadata_bytes = limits.max_metadata_bytes.min(64 * 1024 * 1024);
        Ok(Self {
            limits,
            work: 0,
            metadata_peak: 0,
        })
    }
    pub fn work_used(&self) -> usize {
        self.work
    }
    pub fn metadata_peak(&self) -> usize {
        self.metadata_peak
    }
    fn work(&mut self, amount: usize) -> Result<(), TypeContextError> {
        self.work = self
            .work
            .checked_add(amount)
            .ok_or(TypeContextError::BudgetExceeded {
                resource: "record path work",
            })?;
        if self.work > self.limits.max_work {
            return Err(TypeContextError::BudgetExceeded {
                resource: "record path work",
            });
        }
        Ok(())
    }
    fn metadata(&mut self, bytes: usize) -> Result<(), TypeContextError> {
        if bytes > self.limits.max_metadata_bytes {
            return Err(TypeContextError::BudgetExceeded {
                resource: "initialized path metadata",
            });
        }
        self.metadata_peak = self.metadata_peak.max(bytes);
        Ok(())
    }
}

/// An invocation-local path bound to the exact nominal root and sealed context.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CheckedRecordPath {
    root: OwnershipShape,
    target: OwnershipShape,
    indices: Vec<usize>,
}
impl CheckedRecordPath {
    pub fn indices(&self) -> &[usize] {
        &self.indices
    }
    pub fn target(&self) -> &OwnershipShape {
        &self.target
    }
    /// Only differing record siblings prove disjointness. Foreign roots reject.
    pub fn overlaps(
        &self,
        other: &Self,
        budget: &mut PathBudget,
    ) -> Result<bool, TypeContextError> {
        if self.root != other.root {
            return Err(TypeContextError::ForeignTypeId);
        }
        budget.work(
            self.indices
                .len()
                .saturating_add(other.indices.len())
                .saturating_add(1),
        )?;
        Ok(self.indices.starts_with(&other.indices) || other.indices.starts_with(&self.indices))
    }
}

/// Sealed descriptive relationship for one checked whole-record-field install.
/// It grants no storage, tag, ownership, or permission authority.
#[derive(Debug)]
pub struct RecordFieldUpdate {
    old_path: CheckedRecordPath,
    shape: OwnershipShape,
}
impl RecordFieldUpdate {
    pub fn shape(&self) -> &OwnershipShape {
        &self.shape
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct InitializationException {
    path: Vec<usize>,
    initialized: bool,
}

/// Uniform logical initialization plus sparse subtree overrides. All fields,
/// including Copy data and empty records, have initialization facts. Descriptor
/// occurrences are never enumerated, and updates return a new state only after
/// checked work/metadata reservations. No syntax or runtime ABI is admitted.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct InitializedPaths {
    shape: OwnershipShape,
    uniform: bool,
    exceptions: Vec<InitializationException>,
    metadata_bytes: usize,
}
#[derive(Clone, Copy)]
struct InitializationPairFrame {
    index: usize,
    depth: usize,
    a_first: usize,
    a_end: usize,
    b_first: usize,
    b_end: usize,
    a_bit: bool,
    b_bit: bool,
}
impl InitializedPaths {
    pub fn new(
        shape: OwnershipShape,
        initialized: bool,
        budget: &mut PathBudget,
    ) -> Result<Self, TypeContextError> {
        budget.work(1)?;
        budget.metadata(size_of::<Self>())?;
        Ok(Self {
            shape,
            uniform: initialized,
            exceptions: Vec::new(),
            metadata_bytes: size_of::<Self>(),
        })
    }
    pub fn metadata_entries(&self) -> usize {
        self.exceptions.len()
    }
    pub fn metadata_bytes(&self) -> usize {
        self.metadata_bytes
    }
    // Compiler-private candidates, not permission or an initialization proof.
    // Every consumer checks these paths against the same sealed shape and budget.
    pub(crate) fn exception_paths(&self) -> impl Iterator<Item = &[usize]> {
        self.exceptions.iter().map(|entry| entry.path.as_slice())
    }
    fn validate_path(&self, path: &CheckedRecordPath) -> Result<(), TypeContextError> {
        if self.shape != path.root {
            return Err(TypeContextError::ForeignTypeId);
        }
        Ok(())
    }
    pub fn with_path(
        &self,
        path: &CheckedRecordPath,
        initialized: bool,
        budget: &mut PathBudget,
    ) -> Result<Self, TypeContextError> {
        self.validate_path(path)?;
        budget.work(path.indices.len().saturating_add(1))?;
        let mut inherited = self.uniform;
        let mut ancestor_depth = 0;
        for entry in &self.exceptions {
            budget.work(
                entry
                    .path
                    .len()
                    .saturating_add(path.indices.len())
                    .saturating_add(1),
            )?;
            if entry.path.len() < path.indices.len()
                && path.indices.starts_with(&entry.path)
                && entry.path.len() >= ancestor_depth
            {
                inherited = entry.initialized;
                ancestor_depth = entry.path.len();
            }
        }
        let root_update = path.indices.is_empty();
        let insert = !root_update && initialized != inherited;
        let mut count = usize::from(insert);
        let mut bytes = size_of::<Self>();
        if insert {
            bytes = path_add(
                bytes,
                path_bytes(path.indices.len(), size_of::<InitializationException>())?,
            )?;
        }
        for entry in &self.exceptions {
            budget.work(
                entry
                    .path
                    .len()
                    .saturating_add(path.indices.len())
                    .saturating_add(1),
            )?;
            if !entry.path.starts_with(&path.indices) {
                count = path_add(count, 1)?;
                bytes = path_add(
                    bytes,
                    path_bytes(entry.path.len(), size_of::<InitializationException>())?,
                )?;
            }
        }
        if count > budget.limits.max_exceptions {
            return Err(TypeContextError::BudgetExceeded {
                resource: "initialized path exceptions",
            });
        }
        // Original and prospective state coexist until publication.
        budget.metadata(path_add(self.metadata_bytes, bytes)?)?;
        budget.work(bytes)?;
        let mut exceptions = Vec::new();
        exceptions
            .try_reserve_exact(count)
            .map_err(|_| path_allocation_error())?;
        let mut inserted = false;
        for entry in &self.exceptions {
            if entry.path.starts_with(&path.indices) {
                continue;
            }
            if insert && !inserted && entry.path > path.indices {
                exceptions.push(InitializationException {
                    path: copy_path(&path.indices)?,
                    initialized,
                });
                inserted = true;
            }
            exceptions.push(InitializationException {
                path: copy_path(&entry.path)?,
                initialized: entry.initialized,
            });
        }
        if insert && !inserted {
            exceptions.push(InitializationException {
                path: copy_path(&path.indices)?,
                initialized,
            });
        }
        Ok(Self {
            shape: self.shape.clone(),
            uniform: if root_update {
                initialized
            } else {
                self.uniform
            },
            exceptions,
            metadata_bytes: bytes,
        })
    }
    /// Rebase facts through a sealed field install, initializing only that
    /// subtree while retaining every unrelated sparse override.
    pub fn rebase_after_field_install(
        &self,
        update: &RecordFieldUpdate,
        budget: &mut PathBudget,
    ) -> Result<Self, TypeContextError> {
        budget.work(self.shape.equality_work(&update.old_path.root))?;
        self.validate_path(&update.old_path)?;
        self.check_exception_limit(budget)?;
        let prefix = &update.old_path.indices;
        let mut inherited = self.uniform;
        let mut ancestor_depth = 0;
        let mut count = 0usize;
        let mut bytes = size_of::<Self>();
        for entry in &self.exceptions {
            budget.work(path_add(path_add(entry.path.len(), prefix.len())?, 1)?)?;
            if entry.path.len() < prefix.len()
                && prefix.starts_with(&entry.path)
                && entry.path.len() >= ancestor_depth
            {
                inherited = entry.initialized;
                ancestor_depth = entry.path.len();
            }
            if !entry.path.starts_with(prefix) {
                count = path_add(count, 1)?;
                bytes = path_add(
                    bytes,
                    path_bytes(entry.path.len(), size_of::<InitializationException>())?,
                )?;
            }
        }
        let insert = !inherited;
        if insert {
            count = path_add(count, 1)?;
            bytes = path_add(
                bytes,
                path_bytes(prefix.len(), size_of::<InitializationException>())?,
            )?;
        }
        if count > budget.limits.max_exceptions {
            return Err(TypeContextError::BudgetExceeded {
                resource: "initialized path exceptions",
            });
        }
        budget.metadata(path_add(
            path_add(self.metadata_bytes, bytes)?,
            path_bytes(prefix.len(), size_of::<RecordFieldUpdate>())?,
        )?)?;
        // Charge copying and the second prefix comparison before reserving.
        budget.work(path_add(
            bytes,
            self.exceptions
                .len()
                .checked_mul(path_add(prefix.len(), 1)?)
                .ok_or(TypeContextError::BudgetExceeded {
                    resource: "record path work",
                })?,
        )?)?;
        let mut exceptions = Vec::new();
        exceptions
            .try_reserve_exact(count)
            .map_err(|_| path_allocation_error())?;
        let mut inserted = false;
        for entry in &self.exceptions {
            if entry.path.starts_with(prefix) {
                continue;
            }
            if insert && !inserted && entry.path > *prefix {
                exceptions.push(InitializationException {
                    path: copy_path(prefix)?,
                    initialized: true,
                });
                inserted = true;
            }
            exceptions.push(InitializationException {
                path: copy_path(&entry.path)?,
                initialized: entry.initialized,
            });
        }
        if insert && !inserted {
            exceptions.push(InitializationException {
                path: copy_path(prefix)?,
                initialized: true,
            });
        }
        Ok(Self {
            shape: update.shape.clone(),
            uniform: self.uniform,
            exceptions,
            metadata_bytes: bytes,
        })
    }
    /// Compare logical initialization facts without changing exact Eq/Hash.
    /// Only exceptional prefix ranges are traversed; shared Copy descriptor
    /// occurrences and unmentioned siblings are never expanded.
    pub fn semantic_equal(
        &self,
        other: &Self,
        budget: &mut PathBudget,
    ) -> Result<bool, TypeContextError> {
        if self.shape != other.shape {
            return Err(TypeContextError::ForeignTypeId);
        }
        self.check_exception_limit(budget)?;
        other.check_exception_limit(budget)?;
        let capacity = path_add(path_add(self.exceptions.len(), other.exceptions.len())?, 1)?;
        let scratch = capacity
            .checked_mul(size_of::<InitializationPairFrame>())
            .ok_or(TypeContextError::BudgetExceeded {
                resource: "initialized path metadata",
            })?;
        budget.metadata(path_add(
            path_add(self.metadata_bytes, other.metadata_bytes)?,
            path_add(scratch, size_of::<Vec<InitializationPairFrame>>())?,
        )?)?;
        budget.work(capacity)?;
        let mut stack = Vec::new();
        stack
            .try_reserve_exact(capacity)
            .map_err(|_| path_allocation_error())?;
        stack.push(InitializationPairFrame {
            index: self.shape.root.index,
            depth: 0,
            a_first: 0,
            a_end: self.exceptions.len(),
            b_first: 0,
            b_end: other.exceptions.len(),
            a_bit: self.uniform,
            b_bit: other.uniform,
        });
        while let Some(mut frame) = stack.pop() {
            budget.work(1)?;
            if frame.a_first < frame.a_end
                && self.exceptions[frame.a_first].path.len() == frame.depth
            {
                frame.a_bit = self.exceptions[frame.a_first].initialized;
                frame.a_first += 1;
            }
            if frame.b_first < frame.b_end
                && other.exceptions[frame.b_first].path.len() == frame.depth
            {
                frame.b_bit = other.exceptions[frame.b_first].initialized;
                frame.b_first += 1;
            }
            let fields = self.shape.fields_at(frame.index);
            let mut children = 0;
            while frame.a_first < frame.a_end || frame.b_first < frame.b_end {
                budget.work(1)?;
                let a_child = (frame.a_first < frame.a_end)
                    .then(|| self.exceptions[frame.a_first].path[frame.depth]);
                let b_child = (frame.b_first < frame.b_end)
                    .then(|| other.exceptions[frame.b_first].path[frame.depth]);
                let child = match (a_child, b_child) {
                    (Some(a), Some(b)) => a.min(b),
                    (Some(a), None) => a,
                    (None, Some(b)) => b,
                    (None, None) => unreachable!(),
                };
                let a_first = frame.a_first;
                while frame.a_first < frame.a_end
                    && self.exceptions[frame.a_first].path[frame.depth] == child
                {
                    budget.work(1)?;
                    frame.a_first += 1;
                }
                let b_first = frame.b_first;
                while frame.b_first < frame.b_end
                    && other.exceptions[frame.b_first].path[frame.depth] == child
                {
                    budget.work(1)?;
                    frame.b_first += 1;
                }
                let index = *fields
                    .and_then(|fields| fields.get(child))
                    .ok_or(TypeContextError::InvalidRecordPath)?;
                if frame.depth >= 255 {
                    return Err(TypeContextError::BudgetExceeded {
                        resource: "record path depth",
                    });
                }
                // Each queued branch owns at least one disjoint exception.
                // Thus the sum-of-exceptions reservation bounds this worklist.
                stack.push(InitializationPairFrame {
                    index,
                    depth: frame.depth + 1,
                    a_first,
                    a_end: frame.a_first,
                    b_first,
                    b_end: frame.b_first,
                    a_bit: frame.a_bit,
                    b_bit: frame.b_bit,
                });
                children += 1;
            }
            if frame.a_bit != frame.b_bit
                && (children == 0 || fields.is_none_or(|fields| fields.len() != children))
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn check_exception_limit(&self, budget: &PathBudget) -> Result<(), TypeContextError> {
        if self.exceptions.len() > budget.limits.max_exceptions {
            return Err(TypeContextError::BudgetExceeded {
                resource: "initialized path exceptions",
            });
        }
        Ok(())
    }
    fn effective_bit(
        &self,
        path: &CheckedRecordPath,
        include_target: bool,
        budget: &mut PathBudget,
    ) -> Result<bool, TypeContextError> {
        self.validate_path(path)?;
        self.check_exception_limit(budget)?;
        budget.work(path.indices.len().saturating_add(1))?;
        let mut bit = self.uniform;
        let mut depth = 0;
        for entry in &self.exceptions {
            budget.work(path_add(
                path_add(entry.path.len(), path.indices.len())?,
                1,
            )?)?;
            if (include_target || entry.path.len() < path.indices.len())
                && entry.path.len() >= depth
                && path.indices.starts_with(&entry.path)
            {
                bit = entry.initialized;
                depth = entry.path.len();
            }
        }
        Ok(bit)
    }
    /// Snapshot a checked subtree, retaining its exact sealed target identity
    /// and sparse holes. Result reservations precede every copied path.
    pub fn subtree(
        &self,
        path: &CheckedRecordPath,
        budget: &mut PathBudget,
    ) -> Result<Self, TypeContextError> {
        let uniform = self.effective_bit(path, true, budget)?;
        let mut count = 0;
        let mut bytes = size_of::<Self>();
        for entry in &self.exceptions {
            budget.work(path_add(
                path_add(entry.path.len(), path.indices.len())?,
                1,
            )?)?;
            if entry.path.len() > path.indices.len() && entry.path.starts_with(&path.indices) {
                count = path_add(count, 1)?;
                bytes = path_add(
                    bytes,
                    path_bytes(
                        entry.path.len() - path.indices.len(),
                        size_of::<InitializationException>(),
                    )?,
                )?;
            }
        }
        budget.metadata(path_add(
            path_add(self.metadata_bytes, bytes)?,
            path_bytes(path.indices.len(), size_of::<CheckedRecordPath>())?,
        )?)?;
        budget.work(bytes)?;
        let mut exceptions = Vec::new();
        exceptions
            .try_reserve_exact(count)
            .map_err(|_| path_allocation_error())?;
        for entry in &self.exceptions {
            if entry.path.len() > path.indices.len() && entry.path.starts_with(&path.indices) {
                exceptions.push(InitializationException {
                    path: copy_path(&entry.path[path.indices.len()..])?,
                    initialized: entry.initialized,
                });
            }
        }
        Ok(Self {
            shape: path.target.clone(),
            uniform,
            exceptions,
            metadata_bytes: bytes,
        })
    }
    /// Replace initialization facts only. This is not ownership, permission or
    /// an allocation transition; callers must prove those independently.
    pub fn with_subtree(
        &self,
        path: &CheckedRecordPath,
        incoming: &Self,
        budget: &mut PathBudget,
    ) -> Result<Self, TypeContextError> {
        self.validate_path(path)?;
        if path.target != incoming.shape {
            return Err(TypeContextError::ForeignTypeId);
        }
        incoming.check_exception_limit(budget)?;
        let inherited = self.effective_bit(path, false, budget)?;
        let root = path.indices.is_empty();
        let insert = !root && inherited != incoming.uniform;
        let mut count = path_add(incoming.exceptions.len(), usize::from(insert))?;
        let mut bytes = size_of::<Self>();
        if insert {
            bytes = path_add(
                bytes,
                path_bytes(path.indices.len(), size_of::<InitializationException>())?,
            )?;
        }
        for entry in &incoming.exceptions {
            budget.work(1)?;
            let depth = path_add(path.indices.len(), entry.path.len())?;
            if depth >= 256 {
                return Err(TypeContextError::BudgetExceeded {
                    resource: "record path depth",
                });
            }
            bytes = path_add(
                bytes,
                path_bytes(depth, size_of::<InitializationException>())?,
            )?;
        }
        for entry in &self.exceptions {
            budget.work(path_add(
                path_add(entry.path.len(), path.indices.len())?,
                1,
            )?)?;
            if !entry.path.starts_with(&path.indices) {
                count = path_add(count, 1)?;
                bytes = path_add(
                    bytes,
                    path_bytes(entry.path.len(), size_of::<InitializationException>())?,
                )?;
            }
        }
        if count > budget.limits.max_exceptions {
            return Err(TypeContextError::BudgetExceeded {
                resource: "initialized path exceptions",
            });
        }
        let inputs = path_add(self.metadata_bytes, incoming.metadata_bytes)?;
        budget.metadata(path_add(
            path_add(inputs, bytes)?,
            path_bytes(path.indices.len(), size_of::<CheckedRecordPath>())?,
        )?)?;
        budget.work(bytes)?;
        let mut exceptions = Vec::new();
        exceptions
            .try_reserve_exact(count)
            .map_err(|_| path_allocation_error())?;
        let mut installed = false;
        for entry in &self.exceptions {
            if entry.path.starts_with(&path.indices) {
                continue;
            }
            if !installed && entry.path > path.indices {
                Self::append_subtree(&mut exceptions, path, incoming, insert)?;
                installed = true;
            }
            exceptions.push(InitializationException {
                path: copy_path(&entry.path)?,
                initialized: entry.initialized,
            });
        }
        if !installed {
            Self::append_subtree(&mut exceptions, path, incoming, insert)?;
        }
        Ok(Self {
            shape: self.shape.clone(),
            uniform: if root { incoming.uniform } else { self.uniform },
            exceptions,
            metadata_bytes: bytes,
        })
    }
    fn append_subtree(
        exceptions: &mut Vec<InitializationException>,
        path: &CheckedRecordPath,
        incoming: &Self,
        insert: bool,
    ) -> Result<(), TypeContextError> {
        if insert {
            exceptions.push(InitializationException {
                path: copy_path(&path.indices)?,
                initialized: incoming.uniform,
            });
        }
        for entry in &incoming.exceptions {
            let mut joined = Vec::new();
            joined
                .try_reserve_exact(path_add(path.indices.len(), entry.path.len())?)
                .map_err(|_| path_allocation_error())?;
            joined.extend_from_slice(&path.indices);
            joined.extend_from_slice(&entry.path);
            exceptions.push(InitializationException {
                path: joined,
                initialized: entry.initialized,
            });
        }
        Ok(())
    }
    pub fn is_initialized(
        &self,
        path: &CheckedRecordPath,
        budget: &mut PathBudget,
    ) -> Result<bool, TypeContextError> {
        self.is_uniform(path, true, budget)
    }
    /// True only when every logical value in the requested subtree is absent.
    /// An incomplete subtree can still contain present fields.
    pub fn is_empty(
        &self,
        path: &CheckedRecordPath,
        budget: &mut PathBudget,
    ) -> Result<bool, TypeContextError> {
        self.is_uniform(path, false, budget)
    }
    fn is_uniform(
        &self,
        path: &CheckedRecordPath,
        expected: bool,
        budget: &mut PathBudget,
    ) -> Result<bool, TypeContextError> {
        self.validate_path(path)?;
        if self.exceptions.len() > budget.limits.max_exceptions {
            return Err(TypeContextError::BudgetExceeded {
                resource: "initialized path exceptions",
            });
        }
        // Sorted prefix ranges restrict each frame to its own exceptions.
        // Prefix slices borrow immutable storage. Every exception is visited at
        // most once per path level; Copy-only sibling occurrences are skipped.
        let capacity = path_add(self.exceptions.len(), 1)?;
        let scratch = capacity
            .checked_mul(size_of::<(usize, &[usize], usize, usize, bool)>())
            .ok_or(TypeContextError::BudgetExceeded {
                resource: "initialized path metadata",
            })?;
        budget.metadata(path_add(self.metadata_bytes, scratch)?)?;
        budget.work(capacity)?;
        let mut inherited = self.uniform;
        let mut ancestor_depth = 0;
        let mut first = self.exceptions.len();
        let mut end = first;
        for (i, entry) in self.exceptions.iter().enumerate() {
            budget.work(
                path.indices
                    .len()
                    .saturating_add(entry.path.len())
                    .saturating_add(1),
            )?;
            if path.indices.starts_with(&entry.path) && entry.path.len() >= ancestor_depth {
                inherited = entry.initialized;
                ancestor_depth = entry.path.len();
            }
            if entry.path.len() > path.indices.len() && entry.path.starts_with(&path.indices) {
                first = first.min(i);
                end = i + 1;
            }
        }
        let mut stack = Vec::new();
        stack
            .try_reserve_exact(capacity)
            .map_err(|_| path_allocation_error())?;
        stack.push((
            path.target.root.index,
            path.indices.as_slice(),
            first,
            end,
            inherited,
        ));
        while let Some((index, prefix, mut first, end, mut inherited)) = stack.pop() {
            budget.work(1)?;
            if first < end && self.exceptions[first].path.len() == prefix.len() {
                inherited = self.exceptions[first].initialized;
                first += 1;
            }
            let fields = self.shape.fields_at(index);
            let mut exceptional_children = 0;
            let mut next = first;
            while next < end {
                budget.work(1)?;
                let entry = &self.exceptions[next];
                let child = entry.path[prefix.len()];
                let child_first = next;
                next += 1;
                while next < end && self.exceptions[next].path[prefix.len()] == child {
                    budget.work(1)?;
                    next += 1;
                }
                exceptional_children += 1;
                let child_index = *fields
                    .and_then(|fields| fields.get(child))
                    .ok_or(TypeContextError::InvalidRecordPath)?;
                stack.push((
                    child_index,
                    &entry.path[..prefix.len() + 1],
                    child_first,
                    next,
                    inherited,
                ));
            }
            if inherited != expected {
                // Empty records are logical values: initialization is not the
                // vacuous completeness of their zero-child set.
                if exceptional_children == 0
                    || fields.is_none_or(|fields| fields.len() != exceptional_children)
                {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

fn path_add(a: usize, b: usize) -> Result<usize, TypeContextError> {
    a.checked_add(b).ok_or(TypeContextError::BudgetExceeded {
        resource: "initialized path metadata",
    })
}
fn path_bytes(length: usize, header: usize) -> Result<usize, TypeContextError> {
    path_add(
        header,
        length
            .checked_mul(size_of::<usize>())
            .ok_or(TypeContextError::BudgetExceeded {
                resource: "initialized path metadata",
            })?,
    )
}
fn path_allocation_error() -> TypeContextError {
    TypeContextError::BudgetExceeded {
        resource: "initialized path allocation",
    }
}
fn copy_path(path: &[usize]) -> Result<Vec<usize>, TypeContextError> {
    let mut copy = Vec::new();
    copy.try_reserve_exact(path.len())
        .map_err(|_| path_allocation_error())?;
    copy.extend_from_slice(path);
    Ok(copy)
}
impl TypeContext {
    /// The initial experimental source form has one named payload type per arm.
    /// This descriptor query is never active-tag or extraction authority.
    pub fn variant_payload_type(&self, ty: Type, variant: usize) -> Result<Type, TypeContextError> {
        self.require_legacy_storage(ty)?;
        let TypeDefinition::TaggedUnion { variants, .. } = self.definition_of(ty)? else {
            return Err(TypeContextError::InvalidRecordPath);
        };
        let fields = &variants
            .get(variant)
            .ok_or(TypeContextError::InvalidRecordPath)?
            .fields;
        if fields.len() != 1 || fields[0].name != "payload" {
            return Err(TypeContextError::InvalidRecordPath);
        }
        self.ground_type(fields[0].ty)
    }
    pub fn union_ownership_shape(
        &self,
        ty: Type,
        limits: OwnershipShapeLimits,
    ) -> Result<UnionOwnershipShape, TypeContextError> {
        self.require_legacy_storage(ty)?;
        if !matches!(self.definition_of(ty)?, TypeDefinition::TaggedUnion { .. }) {
            return Err(TypeContextError::InvalidRecordPath);
        }
        let (cases, derivation_cost) =
            self.guarded_shape_cases(ty, limits, false, (1_048_576, 1_000_000))?;
        Ok(UnionOwnershipShape {
            max_leaf_count: cases
                .iter()
                .map(OwnershipShape::leaf_count)
                .max()
                .unwrap_or(0),
            cases: Arc::new(cases),
            requires_shared_outcome_operations: false,
            derivation_cost,
        })
    }
    /// Describe one named payload without granting construction or extraction.
    /// Intrinsic outcomes require their exact local/atomic strong companion.
    pub fn affine_variant_payload_type(
        &self,
        ty: Type,
        variant: usize,
    ) -> Result<Type, TypeContextError> {
        let definition = self.definition_of(ty)?;
        if let Some((family, payload)) = shared_parts(definition).filter(|(family, _)| *family >= 4)
        {
            if variant >= 2 {
                return Err(TypeContextError::InvalidRecordPath);
            }
            let owner = self.type_id_of(ty)?.index;
            let strong_type = self
                .source_intrinsic_type(
                    if family % 2 != 0 {
                        crate::constructors::Intrinsic::AtomicShared
                    } else {
                        crate::constructors::Intrinsic::LocalShared
                    },
                    self.ground_type(payload)?,
                )
                .map_err(|_| TypeContextError::UnsupportedSharedStorage { owner })?;
            let strong = self.type_id_of(strong_type)?.index;
            let index = match (family >= 6, variant) {
                (false, 0) | (true, 1) => strong,
                (true, 0) => payload,
                _ => return Err(TypeContextError::InvalidRecordPath),
            };
            return self.ground_type(index);
        }
        let TypeDefinition::TaggedUnion { variants, .. } = definition else {
            return Err(TypeContextError::InvalidRecordPath);
        };
        let fields = &variants
            .get(variant)
            .ok_or(TypeContextError::InvalidRecordPath)?
            .fields;
        if fields.len() != 1 || fields[0].name != "payload" {
            return Err(TypeContextError::InvalidRecordPath);
        }
        self.ground_type(fields[0].ty)
    }

    /// Bounded affine alternatives are descriptor contracts, never active-tag
    /// evidence or permission to execute a shared outcome operation.
    pub fn affine_union_shape(
        &self,
        ty: Type,
        limits: OwnershipShapeLimits,
    ) -> Result<UnionOwnershipShape, TypeContextError> {
        self.affine_union_shape_budgeted(ty, limits, 1_048_576, 1_000_000)
    }

    pub(crate) fn affine_union_shape_budgeted(
        &self,
        ty: Type,
        limits: OwnershipShapeLimits,
        max_metadata_bytes: usize,
        max_work: usize,
    ) -> Result<UnionOwnershipShape, TypeContextError> {
        let definition = self.definition_of(ty)?;
        if !matches!(definition, TypeDefinition::TaggedUnion { .. })
            && !shared_parts(definition).is_some_and(|(family, _)| family >= 4)
        {
            return Err(TypeContextError::InvalidRecordPath);
        }
        let (cases, derivation_cost) =
            self.guarded_shape_cases(ty, limits, true, (max_metadata_bytes, max_work))?;
        let requires_shared_outcome_operations = cases
            .iter()
            .any(OwnershipShape::requires_shared_outcome_operations);
        Ok(UnionOwnershipShape {
            max_leaf_count: cases
                .iter()
                .map(OwnershipShape::leaf_count)
                .max()
                .unwrap_or(0),
            cases: Arc::new(cases),
            requires_shared_outcome_operations,
            derivation_cost,
        })
    }

    /// Bounded selected contracts for primitive, product and genuine sum roots.
    /// This query does not grant construction or active-tag authority.
    pub fn affine_ownership_alternatives(
        &self,
        ty: Type,
        limits: OwnershipShapeLimits,
    ) -> Result<OwnershipAlternatives, TypeContextError> {
        self.affine_ownership_alternatives_budgeted(ty, limits, 1_048_576, 1_000_000)
    }

    pub(crate) fn affine_ownership_alternatives_budgeted(
        &self,
        ty: Type,
        limits: OwnershipShapeLimits,
        max_metadata_bytes: usize,
        max_work: usize,
    ) -> Result<OwnershipAlternatives, TypeContextError> {
        let root = self.type_id_of(ty)?;
        if limits.max_nodes == 0
            || limits.max_edges == 0
            || limits.max_depth == 0
            || limits.max_leaves == 0
        {
            return Err(TypeContextError::InvalidLimits);
        }
        if self.inner.ownership.leaves[root.index] != usize::MAX {
            // Precharge descriptor-sized DAG scratch before the existing product
            // derivation allocates it. No companion index is needed for products
            // or opaque handles, even when their payload names an outcome.
            let product = self.inner.ownership.nodes[root.index].is_some();
            let scratch = if product {
                self.len()
                    .saturating_mul(size_of::<bool>() + 2 * size_of::<usize>())
            } else {
                0
            };
            let metadata = scratch
                .saturating_add(size_of::<OwnershipAlternatives>())
                .saturating_add(size_of::<OwnershipShape>())
                .saturating_add(size_of::<Vec<OwnershipShape>>() + 2 * size_of::<usize>());
            let mut work = if product {
                self.len().saturating_mul(3)
            } else {
                0
            }
            .saturating_add(1);
            if metadata > max_metadata_bytes.min(1_048_576) || work > max_work.min(1_000_000) {
                return Err(TypeContextError::BudgetExceeded {
                    resource: "ownership contract metadata/work",
                });
            }
            if product {
                for fields in self.inner.ownership.nodes.iter().flatten() {
                    work = work.saturating_add(fields.len().saturating_mul(2));
                    if work > max_work.min(1_000_000) {
                        return Err(TypeContextError::BudgetExceeded {
                            resource: "ownership contract work",
                        });
                    }
                }
            }
            let shape = self.affine_handle_shape(ty, limits)?;
            return Ok(OwnershipAlternatives {
                max_leaf_count: shape.leaf_count(),
                requires_shared_outcome_operations: false,
                cases: Arc::new(vec![shape]),
                derivation_cost: (metadata, work),
            });
        }
        let (cases, derivation_cost) =
            self.guarded_shape_cases(ty, limits, true, (max_metadata_bytes, max_work))?;
        Ok(OwnershipAlternatives {
            max_leaf_count: cases
                .iter()
                .map(OwnershipShape::leaf_count)
                .max()
                .unwrap_or(0),
            requires_shared_outcome_operations: cases
                .iter()
                .any(OwnershipShape::requires_shared_outcome_operations),
            cases: Arc::new(cases),
            derivation_cost,
        })
    }

    /// Describe immutable retained storage behind an exact local/atomic strong
    /// handle. Copy and outer-variant storage do not support retained views;
    /// ordinary records preserve all authenticated nested selected alternatives.
    /// The handle remains one affine leaf, independent of payload structure.
    pub fn shared_payload_projection(
        &self,
        ty: Type,
        limits: OwnershipShapeLimits,
    ) -> Result<SharedPayloadProjection, TypeContextError> {
        self.shared_payload_projection_budgeted(ty, limits, 1_048_576, 1_000_000)
    }

    pub(crate) fn shared_payload_projection_budgeted(
        &self,
        ty: Type,
        limits: OwnershipShapeLimits,
        max_metadata_bytes: usize,
        max_work: usize,
    ) -> Result<SharedPayloadProjection, TypeContextError> {
        let root = self.type_id_of(ty)?;
        let payload = match self.inner.types[root.index] {
            TypeDefinition::LocalShared { payload } | TypeDefinition::AtomicShared { payload } => {
                payload
            }
            _ => return Err(TypeContextError::UnsupportedSharedStorage { owner: root.index }),
        };
        if self.inner.capabilities[payload].copy
            || matches!(
                self.inner.types[payload],
                TypeDefinition::TaggedUnion { .. }
                    | TypeDefinition::LocalUpgrade { .. }
                    | TypeDefinition::AtomicUpgrade { .. }
                    | TypeDefinition::LocalUnwrap { .. }
                    | TypeDefinition::AtomicUnwrap { .. }
            )
        {
            return Err(TypeContextError::UnsupportedSharedStorage { owner: root.index });
        }
        // Alternatives precharge all selected products and cached DAG scratch.
        // Reserve the additional handle/wrapper before that derivation allocates.
        let bytes = size_of::<SharedPayloadProjection>() - size_of::<OwnershipAlternatives>();
        let remaining_bytes = max_metadata_bytes.min(1_048_576).checked_sub(bytes).ok_or(
            TypeContextError::BudgetExceeded {
                resource: "shared payload projection metadata",
            },
        )?;
        let remaining_work = max_work
            .min(1_000_000)
            .checked_sub(1 + SharedPayloadProjection::FROM_CONTRACTS_COST.1)
            .ok_or(TypeContextError::BudgetExceeded {
                resource: "shared payload projection work",
            })?;
        let handle = self.affine_handle_shape(ty, limits)?;
        let payload = self.affine_ownership_alternatives_budgeted(
            self.ground_type(payload)?,
            limits,
            remaining_bytes,
            remaining_work,
        )?;
        SharedPayloadProjection::from_contracts(handle, payload)
    }
    /// Derive bounded exact active-case products. These are descriptor choices,
    /// never tag authority: a construction, input contract or actual switch must
    /// bind each selection to the same live owner occurrence.
    fn guarded_shape_cases(
        &self,
        ty: Type,
        limits: OwnershipShapeLimits,
        affine: bool,
        budget: (usize, usize),
    ) -> Result<(Vec<OwnershipShape>, (usize, usize)), TypeContextError> {
        if !affine {
            self.require_legacy_storage(ty)?;
        }
        if limits.max_nodes == 0
            || limits.max_edges == 0
            || limits.max_depth == 0
            || limits.max_leaves == 0
        {
            return Err(TypeContextError::InvalidLimits);
        }
        let mut work = GuardedShapeWork {
            nodes: 0,
            edges: 0,
            bytes: 0,
            limits,
            max_metadata_bytes: budget.0,
            max_work: budget.1,
            affine,
        };
        // Charge the descriptor scan and all cached product edges before the
        // guarded visitor uses summaries. Companion lookups use the validated
        // context index, never a repeated scan or per-query index allocation.
        work.reserve(
            if affine { self.len() } else { 0 },
            if affine { self.len() } else { 0 },
            size_of::<OwnershipAlternatives>()
                .saturating_add(size_of::<UnionOwnershipShape>())
                .saturating_add(size_of::<Vec<OwnershipShape>>() + 2 * size_of::<usize>()),
        )?;
        if affine {
            for definition in &self.inner.types {
                match definition {
                    TypeDefinition::Record { fields, .. } => {
                        work.reserve(0, fields.len(), 0)?;
                    }
                    TypeDefinition::TaggedUnion { variants, .. } => {
                        work.reserve(0, variants.len(), 0)?;
                        for variant in variants {
                            work.reserve(0, variant.fields.len(), 0)?;
                        }
                    }
                    _ => {}
                }
            }
        }
        let cases = self.guarded_shape_visit(ty, 0, &mut work)?;
        if cases.is_empty() {
            return Err(TypeContextError::InvalidRecordPath);
        }
        work.reserve(0, cases.len().saturating_mul(2), 0)?;
        Ok((cases, (work.bytes, work.nodes + work.edges)))
    }
    fn guarded_shape_visit(
        &self,
        ty: Type,
        depth: usize,
        work: &mut GuardedShapeWork,
    ) -> Result<Vec<OwnershipShape>, TypeContextError> {
        if depth >= work.limits.max_depth.min(256) || self.len() > work.limits.max_nodes.min(4096) {
            return Err(TypeContextError::BudgetExceeded {
                resource: "nested active shape depth/nodes",
            });
        }
        work.reserve(1, 1, size_of::<OwnershipShape>())?;
        let root = self.type_id_of(ty)?;
        let definition = self.definition_of(ty)?;
        let affine = work.affine;
        if !affine
            && !matches!(definition, TypeDefinition::TaggedUnion { .. })
            && self.inner.ownership.leaves[root.index] != usize::MAX
        {
            return Ok(vec![self.ownership_shape(ty, work.limits)?]);
        }
        if affine && self.inner.ownership.leaves[root.index] != usize::MAX {
            if self.inner.ownership.leaves[root.index] > work.limits.max_leaves.min(4096) {
                return Err(TypeContextError::BudgetExceeded {
                    resource: "nested active leaves",
                });
            }
            if self.inner.ownership.depths[root.index]
                > work.limits.max_depth.min(256).saturating_sub(depth)
            {
                return Err(TypeContextError::BudgetExceeded {
                    resource: "nested active depth",
                });
            }
            return Ok(vec![OwnershipShape {
                context: self.clone(),
                root,
                data: self.inner.ownership.clone(),
                active_variant: None,
                selection: None,
                requires_shared_outcome_operations: false,
            }]);
        }
        let outcome = shared_parts(definition).filter(|(family, _)| *family >= 4);
        let row_count = match definition {
            TypeDefinition::TaggedUnion { variants, .. } => variants.len(),
            _ if outcome.is_some() => 2,
            _ => 1,
        };
        work.reserve(
            row_count,
            row_count,
            row_count.saturating_mul(size_of::<(Option<usize>, GuardedShapeFields<'_>)>()),
        )?;
        let rows: Vec<(Option<usize>, GuardedShapeFields<'_>)> = match definition {
            TypeDefinition::Record { fields, .. } => {
                vec![(None, GuardedShapeFields::Declared(fields))]
            }
            TypeDefinition::TaggedUnion { variants, .. } => variants
                .iter()
                .enumerate()
                .map(|(tag, row)| (Some(tag), GuardedShapeFields::Declared(&row.fields)))
                .collect(),
            _ if affine && outcome.is_some() => {
                let (family, payload) = outcome.expect("checked outcome family");
                work.reserve(0, 1, 0)?;
                let strong_type = self
                    .source_intrinsic_type(
                        if family % 2 != 0 {
                            crate::constructors::Intrinsic::AtomicShared
                        } else {
                            crate::constructors::Intrinsic::LocalShared
                        },
                        self.ground_type(payload)?,
                    )
                    .map_err(|_| TypeContextError::UnsupportedSharedStorage {
                        owner: root.index,
                    })?;
                let strong = self.type_id_of(strong_type)?.index;
                if family >= 6 {
                    vec![
                        (Some(0), GuardedShapeFields::Intrinsic(Some(payload))),
                        (Some(1), GuardedShapeFields::Intrinsic(Some(strong))),
                    ]
                } else {
                    vec![
                        (Some(0), GuardedShapeFields::Intrinsic(Some(strong))),
                        (Some(1), GuardedShapeFields::Intrinsic(None)),
                    ]
                }
            }
            _ => {
                return Err(TypeContextError::BudgetExceeded {
                    resource: "unsupported executable ownership kind",
                });
            }
        };
        let mut result = Vec::new();
        for (tag, fields) in rows {
            work.reserve(1, 1, size_of::<Vec<OwnershipShape>>())?;
            let mut products: Vec<Vec<OwnershipShape>> = vec![Vec::new()];
            for field in 0..fields.len() {
                let index = fields.index(field);
                let child_type = self.ground_type(index)?;
                let children = if !affine && self.inner.capabilities[index].copy {
                    vec![self.ownership_shape(child_type, work.limits)?]
                } else {
                    self.guarded_shape_visit(child_type, depth + 1, work)?
                };
                let count = products.len().checked_mul(children.len()).ok_or(
                    TypeContextError::BudgetExceeded {
                        resource: "nested active alternatives",
                    },
                )?;
                let bytes = count
                    .checked_mul(
                        (products.first().map_or(0, Vec::len) + 1)
                            .saturating_mul(size_of::<OwnershipShape>())
                            .saturating_add(size_of::<Vec<OwnershipShape>>()),
                    )
                    .ok_or(TypeContextError::BudgetExceeded {
                        resource: "nested active metadata",
                    })?;
                work.reserve(
                    0,
                    children.len().saturating_add(
                        products
                            .len()
                            .saturating_mul(products.first().map_or(0, Vec::len)),
                    ),
                    0,
                )?;
                let max_child_leaves = children
                    .iter()
                    .map(OwnershipShape::leaf_count)
                    .max()
                    .unwrap_or(0);
                for product in &products {
                    let leaves = product.iter().try_fold(max_child_leaves, |n, child| {
                        n.checked_add(child.leaf_count())
                    });
                    if leaves.is_none_or(|n| n > work.limits.max_leaves.min(4096)) {
                        return Err(TypeContextError::BudgetExceeded {
                            resource: "nested active leaves",
                        });
                    }
                }
                work.reserve(
                    count,
                    count.saturating_mul(products.first().map_or(0, Vec::len).saturating_add(1)),
                    bytes,
                )?;
                let mut next = Vec::new();
                next.try_reserve_exact(count)
                    .map_err(|_| path_allocation_error())?;
                for product in &products {
                    for child in &children {
                        let mut selected = Vec::new();
                        selected
                            .try_reserve_exact(product.len() + 1)
                            .map_err(|_| path_allocation_error())?;
                        selected.extend(product.iter().cloned());
                        selected.push(child.clone());
                        next.push(selected);
                    }
                }
                products = next;
            }
            work.reserve(
                products.len(),
                products
                    .len()
                    .saturating_mul(fields.len().saturating_mul(7).saturating_add(1)),
                products.len().saturating_mul(size_of::<OwnershipShape>()),
            )?;
            result
                .try_reserve_exact(products.len())
                .map_err(|_| path_allocation_error())?;
            for children in products {
                let leaves = children
                    .iter()
                    .try_fold(0usize, |n, shape| n.checked_add(shape.leaf_count()))
                    .ok_or(TypeContextError::BudgetExceeded {
                        resource: "nested active leaves",
                    })?;
                if leaves > work.limits.max_leaves.min(4096) {
                    return Err(TypeContextError::BudgetExceeded {
                        resource: "nested active leaves",
                    });
                }
                let nested = children.iter().any(|child| {
                    child.active_variant.is_some() || child.selected_children().is_some()
                });
                let requires_shared_outcome_operations = outcome.is_some()
                    || children
                        .iter()
                        .any(OwnershipShape::requires_shared_outcome_operations);
                let selection = if tag.is_some() || nested {
                    work.reserve(
                        0,
                        0,
                        size_of::<OwnershipSelection>()
                            .saturating_add(2 * size_of::<usize>())
                            .saturating_add(fields.len().saturating_mul(size_of::<usize>())),
                    )?;
                    let active_fields = if tag.is_some() {
                        let mut indices = Vec::new();
                        indices
                            .try_reserve_exact(fields.len())
                            .map_err(|_| path_allocation_error())?;
                        indices.extend((0..fields.len()).map(|field| fields.index(field)));
                        Some(indices)
                    } else {
                        None
                    };
                    let depth_bound = children
                        .iter()
                        .map(OwnershipShape::depth_bound)
                        .max()
                        .unwrap_or(0)
                        .saturating_add(1);
                    let selection_work = if nested {
                        children.iter().fold(1usize, |n, child| {
                            n.saturating_add(child.selection_work().max(1))
                        })
                    } else {
                        0
                    };
                    let mut retained_cost = (
                        size_of::<OwnershipShape>()
                            + size_of::<OwnershipSelection>()
                            + 2 * size_of::<usize>()
                            + if tag.is_some() {
                                fields.len().saturating_mul(size_of::<usize>())
                            } else {
                                0
                            },
                        1usize.saturating_add(if tag.is_some() { fields.len() } else { 0 }),
                    );
                    let mut selected_nodes_edges = (1usize, children.len());
                    if nested {
                        for child in &children {
                            let (bytes, operations) = child.retained_selection_cost();
                            retained_cost.0 = retained_cost.0.saturating_add(bytes);
                            retained_cost.1 = retained_cost.1.saturating_add(operations);
                            let (nodes, edges) = child.selected_nodes_edges();
                            selected_nodes_edges.0 = selected_nodes_edges.0.saturating_add(nodes);
                            selected_nodes_edges.1 = selected_nodes_edges.1.saturating_add(edges);
                        }
                    } else {
                        selected_nodes_edges.0 =
                            selected_nodes_edges.0.saturating_add(children.len());
                    }
                    Some(Arc::new(OwnershipSelection {
                        leaf_count: leaves,
                        depth_bound,
                        selection_work,
                        retained_cost,
                        selected_nodes_edges,
                        active_fields,
                        children: nested.then_some(children),
                    }))
                } else {
                    None
                };
                let shape = OwnershipShape {
                    context: self.clone(),
                    root: root.clone(),
                    data: self.inner.ownership.clone(),
                    active_variant: tag,
                    selection,
                    requires_shared_outcome_operations,
                };
                if shape.depth_bound() > work.limits.max_depth.min(256) {
                    return Err(TypeContextError::BudgetExceeded {
                        resource: "nested active depth",
                    });
                }
                result.push(shape);
            }
        }
        Ok(result)
    }
    /// Constant-time classification from validated descriptor capabilities and
    /// bounded ownership summaries; it grants no source or loan authority.
    pub fn executable_owner(&self, ty: Type) -> Result<bool, TypeContextError> {
        self.require_legacy_storage(ty)?;
        let index = self.index(&self.type_id_of(ty)?)?;
        if matches!(self.inner.types[index], TypeDefinition::TaggedUnion { .. })
            && !self.inner.capabilities[index].copy
        {
            return self
                .union_ownership_shape(ty, Default::default())
                .map(|_| true);
        }
        let data = &self.inner.ownership;
        Ok(!self.inner.capabilities[index].copy
            && data.leaves[index] <= 4096
            && data.depths[index] <= 256)
    }
    pub fn ownership_shape(
        &self,
        ty: Type,
        limits: OwnershipShapeLimits,
    ) -> Result<OwnershipShape, TypeContextError> {
        self.require_legacy_storage(ty)?;
        self.affine_handle_shape(ty, limits)
    }

    /// Descriptor-derived affine shape only, not source or resource approval.
    /// Four shared/weak families terminate expansion; outcomes remain unsupported.
    /// Executable consumers must continue using `ownership_shape`.
    pub fn affine_handle_shape(
        &self,
        ty: Type,
        limits: OwnershipShapeLimits,
    ) -> Result<OwnershipShape, TypeContextError> {
        let root = self.type_id_of(ty)?;
        if limits.max_nodes == 0 || limits.max_depth == 0 || limits.max_leaves == 0 {
            return Err(TypeContextError::InvalidLimits);
        }
        // Precharge table-indexed scratch; context already bounded this table.
        if self.len() > limits.max_nodes.min(4096) {
            return Err(TypeContextError::BudgetExceeded {
                resource: "ownership nodes",
            });
        }
        let data = &self.inner.ownership;
        if data.leaves[root.index] == usize::MAX || data.depths[root.index] == usize::MAX {
            return Err(TypeContextError::BudgetExceeded {
                resource: "unsupported executable ownership kind",
            });
        }
        if data.leaves[root.index] > limits.max_leaves.min(4096) {
            return Err(TypeContextError::BudgetExceeded {
                resource: "expanded ownership leaves",
            });
        }
        if data.depths[root.index] > limits.max_depth.min(256) {
            return Err(TypeContextError::BudgetExceeded {
                resource: "ownership depth",
            });
        }
        let shape = OwnershipShape {
            context: self.clone(),
            root,
            data: data.clone(),
            active_variant: None,
            selection: None,
            requires_shared_outcome_operations: false,
        };
        if data.nodes[shape.root.index].is_none() {
            return Ok(shape);
        }
        // Mark on insertion: repeated fields cannot expand the frontier from
        // descriptor-sized scratch into edge-sized duplicate pending entries.
        let mut seen = vec![false; self.len()];
        seen[shape.root.index] = true;
        let mut stack = vec![shape.root.index];
        let mut edges = 0usize;
        while let Some(index) = stack.pop() {
            if let Some(fields) = &data.nodes[index] {
                edges =
                    edges
                        .checked_add(fields.len())
                        .ok_or(TypeContextError::BudgetExceeded {
                            resource: "ownership edges",
                        })?;
                if edges > limits.max_edges.min(65536) {
                    return Err(TypeContextError::BudgetExceeded {
                        resource: "ownership edges",
                    });
                }
                for &field in fields {
                    if !seen[field] {
                        seen[field] = true;
                        stack.push(field);
                    }
                }
            }
        }
        Ok(shape)
    }

    /// Select a payload product from a validated tagged union. This method
    /// grants no source, loan, active-tag or runtime access authority. The
    /// resource kernel must bind the selection to a real construction/tag.
    /// Unrefined nested unions remain closed rather than guessed or flattened.
    pub fn active_variant_shape(
        &self,
        ty: Type,
        variant: usize,
        limits: OwnershipShapeLimits,
    ) -> Result<OwnershipShape, TypeContextError> {
        self.union_ownership_shape(ty, limits)?
            .case(variant)
            .cloned()
            .ok_or(TypeContextError::BudgetExceeded {
                resource: "unrefined nested variant",
            })
    }
}

fn reference(index: usize, owner: usize, count: usize) -> Result<(), TypeContextError> {
    if index >= count {
        return Err(TypeContextError::InvalidReference {
            owner,
            referenced: index,
        });
    }
    Ok(())
}
fn validate_identity(
    identity: &NominalIdentity,
    owner: usize,
    count: usize,
    budget: &mut Budget,
) -> Result<(), TypeContextError> {
    budget.name(&identity.declaration, owner)?;
    budget.array(identity.arguments.len(), size_of::<usize>())?;
    budget.edges(identity.arguments.len())?;
    for argument in &identity.arguments {
        reference(*argument, owner, count)?;
    }
    Ok(())
}
fn validate_fields(
    fields: &[Field],
    owner: usize,
    count: usize,
    budget: &mut Budget,
) -> Result<(), TypeContextError> {
    budget.array(fields.len(), size_of::<Field>())?;
    budget.edges(fields.len())?;
    for field in fields {
        budget.name(&field.name, owner)?;
        reference(field.ty, owner, count)?;
    }
    validate_unique_names(
        fields.iter().map(|field| field.name.as_str()),
        budget,
        TypeContextError::DuplicateField { owner },
    )
}
fn nominal_identity(definition: &TypeDefinition) -> Option<&NominalIdentity> {
    match definition {
        TypeDefinition::Record { identity, .. } | TypeDefinition::TaggedUnion { identity, .. } => {
            Some(identity)
        }
        _ => None,
    }
}

fn compare_nominal_keys(
    left: &NominalIdentity,
    right: &NominalIdentity,
    hashes: &[[u8; 32]],
    budget: &mut Budget,
) -> Result<Ordering, TypeContextError> {
    let width = |identity: &NominalIdentity| {
        identity
            .arguments
            .len()
            .checked_mul(32)
            .and_then(|bytes| bytes.checked_add(32))
            .and_then(|bytes| bytes.checked_add(identity.declaration.len()))
            .ok_or(TypeContextError::BudgetExceeded { resource: "work" })
    };
    budget.comparison(width(left)?, width(right)?)?;
    Ok(left
        .source_digest
        .cmp(&right.source_digest)
        .then_with(|| left.declaration.cmp(&right.declaration))
        .then_with(|| {
            left.arguments
                .iter()
                .map(|index| &hashes[*index])
                .cmp(right.arguments.iter().map(|index| &hashes[*index]))
        }))
}

fn validate_nominal_keys(
    raw: &RawTypeTable,
    hashes: &[[u8; 32]],
    order: &[usize],
    budget: &mut Budget,
) -> Result<(), TypeContextError> {
    budget.work(order.len())?;
    let count = order
        .iter()
        .filter(|index| nominal_identity(&raw.types[**index]).is_some())
        .count();
    if count < 2 {
        return Ok(());
    }
    budget.array(count, size_of::<(usize, usize, &NominalIdentity)>())?;
    budget.work(order.len())?;
    budget.work(count)?;
    let mut keys = Vec::with_capacity(count);
    keys.extend(order.iter().enumerate().filter_map(|(rank, index)| {
        nominal_identity(&raw.types[*index]).map(|identity| (*index, rank, identity))
    }));
    validation_sort(&mut keys, budget, |a, b, budget| {
        compare_nominal_keys(a.2, b.2, hashes, budget)
    })?;
    // Equal keys retain dependency traversal order. Among groups, preserve
    // the earliest duplicate encountered by the legacy validator.
    let mut duplicate: Option<(usize, usize)> = None;
    for pair in keys.windows(2) {
        if compare_nominal_keys(pair[0].2, pair[1].2, hashes, budget)? == Ordering::Equal {
            let (owner, rank, _) = pair[1];
            if duplicate.is_none_or(|(_, previous)| rank < previous) {
                duplicate = Some((owner, rank));
            }
        }
    }
    if let Some((owner, _)) = duplicate {
        return Err(TypeContextError::DuplicateNominal { owner });
    }
    Ok(())
}
fn dependencies(definition: &TypeDefinition) -> Vec<usize> {
    let mut out = Vec::new();
    if let Some(identity) = nominal_identity(definition) {
        out.extend_from_slice(&identity.arguments);
    }
    match definition {
        TypeDefinition::Record { fields, .. } => out.extend(fields.iter().map(|field| field.ty)),
        TypeDefinition::TaggedUnion { variants, .. } => out.extend(
            variants
                .iter()
                .flat_map(|variant| variant.fields.iter().map(|field| field.ty)),
        ),
        _ => {}
    }
    out
}
fn meet(result: &mut Capabilities, child: Capabilities) {
    result.copy &= child.copy;
    result.transfer &= child.transfer;
    result.share &= child.share;
}
fn derive_fields(fields: &[Field], caps: &[Capabilities]) -> Capabilities {
    let mut result = Capabilities {
        copy: true,
        transfer: true,
        share: true,
        numeric: false,
        integer: false,
    };
    for field in fields {
        meet(&mut result, caps[field.ty]);
    }
    result
}

struct Encoder<'a> {
    hash: Sha256,
    budget: &'a mut Budget,
}
impl Encoder<'_> {
    fn bytes(&mut self, bytes: &[u8]) -> Result<(), TypeContextError> {
        self.budget.work(bytes.len())?;
        self.hash.update(bytes);
        Ok(())
    }
    fn count(&mut self, count: usize) -> Result<(), TypeContextError> {
        self.bytes(&(count as u64).to_le_bytes())
    }
    fn name(&mut self, name: &str) -> Result<(), TypeContextError> {
        self.count(name.len())?;
        self.bytes(name.as_bytes())
    }
    fn fields(&mut self, fields: &[Field], hashes: &[[u8; 32]]) -> Result<(), TypeContextError> {
        self.count(fields.len())?;
        for field in fields {
            self.name(&field.name)?;
            self.bytes(&hashes[field.ty])?;
        }
        Ok(())
    }
}
fn definition_hash(
    definition: &TypeDefinition,
    hashes: &[[u8; 32]],
    budget: &mut Budget,
) -> Result<[u8; 32], TypeContextError> {
    let mut out = Encoder {
        hash: Sha256::new(),
        budget,
    };
    out.bytes(b"khan-ground-type\0v1\0")?;
    let tag = match definition {
        TypeDefinition::Primitive(_) => 0,
        TypeDefinition::Record { .. } => 1,
        TypeDefinition::TaggedUnion { .. } => 2,
        TypeDefinition::OwnedText => 3,
        TypeDefinition::OwnedBytes => 4,
        _ => return Err(TypeContextError::UnsupportedSharedStorage { owner: 0 }),
    };
    out.bytes(&[tag])?;
    if let Some(identity) = nominal_identity(definition) {
        out.bytes(&identity.source_digest)?;
        out.name(&identity.declaration)?;
        out.count(identity.arguments.len())?;
        for argument in &identity.arguments {
            out.bytes(&hashes[*argument])?;
        }
    }
    match definition {
        TypeDefinition::Primitive(ty) => out
            .bytes(&[primitive_tag(*ty).ok_or(TypeContextError::InvalidPrimitive { owner: 0 })?])?,
        TypeDefinition::Record { fields, .. } => out.fields(fields, hashes)?,
        TypeDefinition::TaggedUnion { variants, .. } => {
            out.count(variants.len())?;
            for variant in variants {
                out.name(&variant.name)?;
                out.fields(&variant.fields, hashes)?;
            }
        }
        _ => {}
    }
    Ok(out.hash.finalize().into())
}
fn fields_equal(a: &[Field], b: &[Field], ah: &[[u8; 32]], bh: &[[u8; 32]]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| a.name == b.name && ah[a.ty] == bh[b.ty])
}
fn definitions_equal(
    a: &TypeDefinition,
    b: &TypeDefinition,
    ah: &[[u8; 32]],
    bh: &[[u8; 32]],
) -> bool {
    let identity_equal = match (nominal_identity(a), nominal_identity(b)) {
        (Some(a), Some(b)) => {
            a.source_digest == b.source_digest
                && a.declaration == b.declaration
                && a.arguments.len() == b.arguments.len()
                && a.arguments
                    .iter()
                    .zip(&b.arguments)
                    .all(|(a, b)| ah[*a] == bh[*b])
        }
        (None, None) => true,
        _ => false,
    };
    identity_equal
        && match (a, b) {
            (TypeDefinition::Primitive(a), TypeDefinition::Primitive(b)) => a == b,
            (
                TypeDefinition::ProcessAtomic { scalar: a },
                TypeDefinition::ProcessAtomic { scalar: b },
            )
            | (
                TypeDefinition::ThreadAtomic { scalar: a },
                TypeDefinition::ThreadAtomic { scalar: b },
            ) => a == b,
            (TypeDefinition::OwnedText, TypeDefinition::OwnedText)
            | (TypeDefinition::OwnedBytes, TypeDefinition::OwnedBytes) => true,
            (a, b) if shared_parts(a).is_some() && shared_parts(b).is_some() => {
                let (at, ap) = shared_parts(a).unwrap();
                let (bt, bp) = shared_parts(b).unwrap();
                at == bt && ah[ap] == bh[bp]
            }
            (
                TypeDefinition::Record { fields: a, .. },
                TypeDefinition::Record { fields: b, .. },
            ) => fields_equal(a, b, ah, bh),
            (
                TypeDefinition::TaggedUnion { variants: a, .. },
                TypeDefinition::TaggedUnion { variants: b, .. },
            ) => {
                a.len() == b.len()
                    && a.iter().zip(b).all(|(a, b)| {
                        a.name == b.name && fields_equal(&a.fields, &b.fields, ah, bh)
                    })
            }
            _ => false,
        }
}

fn cpu_atomic_parts(
    definition: &TypeDefinition,
) -> Option<(crate::cpu_atomic_contract::Scope, Type)> {
    use crate::cpu_atomic_contract::Scope;
    match definition {
        TypeDefinition::ProcessAtomic { scalar } => Some((Scope::Process, *scalar)),
        TypeDefinition::ThreadAtomic { scalar } => Some((Scope::Thread, *scalar)),
        _ => None,
    }
}

/// Fixed tags are semantic identities, not Rust discriminants or storage ABIs.
fn shared_parts(definition: &TypeDefinition) -> Option<(u8, usize)> {
    Some(match definition {
        TypeDefinition::LocalShared { payload } => (0, *payload),
        TypeDefinition::LocalWeak { payload } => (1, *payload),
        TypeDefinition::AtomicShared { payload } => (2, *payload),
        TypeDefinition::AtomicWeak { payload } => (3, *payload),
        TypeDefinition::LocalUpgrade { payload } => (4, *payload),
        TypeDefinition::AtomicUpgrade { payload } => (5, *payload),
        TypeDefinition::LocalUnwrap { payload } => (6, *payload),
        TypeDefinition::AtomicUnwrap { payload } => (7, *payload),
        TypeDefinition::Primitive(_)
        | TypeDefinition::Record { .. }
        | TypeDefinition::TaggedUnion { .. }
        | TypeDefinition::OwnedText
        | TypeDefinition::ProcessAtomic { .. }
        | TypeDefinition::ThreadAtomic { .. }
        | TypeDefinition::OwnedBytes => return None,
    })
}

fn graph_order(edges: &[Vec<usize>], budget: &mut Budget) -> Result<Vec<usize>, TypeContextError> {
    let mut state = vec![0_u8; edges.len()];
    let mut stack = Vec::with_capacity(edges.len());
    let mut order = Vec::with_capacity(edges.len());
    for root in 0..edges.len() {
        if state[root] != 0 {
            continue;
        }
        state[root] = 1;
        stack.push((root, 0));
        while let Some((node, next)) = stack.last_mut() {
            budget.work(1)?;
            if *next == edges[*node].len() {
                state[*node] = 2;
                order.push(*node);
                stack.pop();
            } else {
                let child = edges[*node][*next];
                *next += 1;
                match state[child] {
                    0 => {
                        state[child] = 1;
                        stack.push((child, 0));
                    }
                    1 => return Err(TypeContextError::Cycle { owner: child }),
                    _ => {}
                }
            }
        }
    }
    Ok(order)
}

fn checked_bytes(a: usize, b: usize) -> Result<usize, TypeContextError> {
    a.checked_add(b).ok_or(TypeContextError::BudgetExceeded {
        resource: "metadata",
    })
}

fn key_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(bytes);
}

/// Full, length-framed keys avoid order-dependent identity aliases. Their
/// potentially expanding argument bytes are charged before reserving memory.
fn descriptor_key(
    definition: &TypeDefinition,
    keys: &[Vec<u8>],
    budget: &mut Budget,
) -> Result<Vec<u8>, TypeContextError> {
    let mut length = 2usize;
    if let Some(identity) = nominal_identity(definition) {
        budget.work(identity.arguments.len())?;
        length = checked_bytes(length, 32 + 8 + 8)?;
        length = checked_bytes(length, identity.declaration.len())?;
        for argument in &identity.arguments {
            length = checked_bytes(length, checked_bytes(8, keys[*argument].len())?)?;
        }
    } else if let Some((_, payload)) = shared_parts(definition) {
        length = checked_bytes(length, checked_bytes(9, keys[payload].len())?)?;
    } else if matches!(
        definition,
        TypeDefinition::Primitive(_)
            | TypeDefinition::ProcessAtomic { .. }
            | TypeDefinition::ThreadAtomic { .. }
    ) {
        length = checked_bytes(length, 1)?;
    }
    budget.metadata(length)?;
    budget.work(length)?;
    let mut out = Vec::new();
    out.try_reserve_exact(length)
        .map_err(|_| path_allocation_error())?;
    out.push(1); // Key encoding version.
    match definition {
        TypeDefinition::Primitive(ty) => {
            out.push(0);
            out.push(primitive_tag(*ty).ok_or(TypeContextError::InvalidPrimitive { owner: 0 })?);
        }
        TypeDefinition::ProcessAtomic { scalar } | TypeDefinition::ThreadAtomic { scalar } => {
            out[0] = 2; // Numeric-cell key domain; legacy keys remain byte-for-byte.
            out.push(
                if matches!(definition, TypeDefinition::ProcessAtomic { .. }) {
                    5
                } else {
                    6
                },
            );
            out.push(
                primitive_tag(*scalar).ok_or(TypeContextError::InvalidAtomicScalar { owner: 0 })?,
            );
        }
        TypeDefinition::Record { identity, .. } | TypeDefinition::TaggedUnion { identity, .. } => {
            out.push(1);
            out.extend_from_slice(&identity.source_digest);
            key_bytes(&mut out, identity.declaration.as_bytes());
            out.extend_from_slice(&(identity.arguments.len() as u64).to_le_bytes());
            for argument in &identity.arguments {
                key_bytes(&mut out, &keys[*argument]);
            }
        }
        TypeDefinition::OwnedText => out.push(2),
        TypeDefinition::OwnedBytes => out.push(3),
        descriptor => {
            let (tag, payload) = shared_parts(descriptor)
                .ok_or(TypeContextError::UnsupportedSharedStorage { owner: 0 })?;
            out.push(4);
            out.push(tag);
            key_bytes(&mut out, &keys[payload]);
        }
    }
    Ok(out)
}

fn graph_capabilities(
    definition: &TypeDefinition,
    caps: &[Capabilities],
    budget: &mut Budget,
) -> Result<Capabilities, TypeContextError> {
    let mut result = Capabilities {
        copy: true,
        transfer: true,
        share: true,
        numeric: false,
        integer: false,
    };
    match definition {
        TypeDefinition::Primitive(ty) => return Ok(primitive_capabilities(*ty)),
        TypeDefinition::OwnedText | TypeDefinition::OwnedBytes => result.copy = false,
        TypeDefinition::ProcessAtomic { .. } => result.copy = false,
        TypeDefinition::ThreadAtomic { .. } => {
            result.copy = false;
            result.transfer = false;
            result.share = false;
        }
        TypeDefinition::Record { fields, .. } => return Ok(derive_fields(fields, caps)),
        TypeDefinition::TaggedUnion { variants, .. } => {
            budget.work(variants.len())?;
            for variant in variants {
                meet(&mut result, derive_fields(&variant.fields, caps));
            }
        }
        descriptor => {
            result.copy = false;
            if let Some((tag, payload)) = shared_parts(descriptor) {
                // Outcomes meet their fixed strong-handle arm with T for
                // unwrap. The atomic handle already requires both T bits.
                let atomic = matches!(tag, 2 | 3 | 5 | 7);
                result.transfer = atomic && caps[payload].transfer && caps[payload].share;
                result.share = result.transfer;
            }
        }
    }
    Ok(result)
}

impl Encoder<'_> {
    fn key(&mut self, key: &[u8]) -> Result<(), TypeContextError> {
        self.count(key.len())?;
        self.bytes(key)
    }
    fn keyed_fields(&mut self, fields: &[Field], keys: &[Vec<u8>]) -> Result<(), TypeContextError> {
        self.count(fields.len())?;
        for field in fields {
            self.name(&field.name)?;
            self.key(&keys[field.ty])?;
        }
        Ok(())
    }
    fn keyed_definition(
        &mut self,
        definition: &TypeDefinition,
        keys: &[Vec<u8>],
    ) -> Result<(), TypeContextError> {
        match definition {
            TypeDefinition::Primitive(ty) => {
                self.bytes(&[
                    0,
                    primitive_tag(*ty).ok_or(TypeContextError::InvalidPrimitive { owner: 0 })?,
                ])?;
            }
            TypeDefinition::Record { fields, .. } => {
                self.bytes(&[1])?;
                self.keyed_fields(fields, keys)?;
            }
            TypeDefinition::TaggedUnion { variants, .. } => {
                self.bytes(&[2])?;
                self.count(variants.len())?;
                for variant in variants {
                    self.name(&variant.name)?;
                    self.keyed_fields(&variant.fields, keys)?;
                }
            }
            TypeDefinition::OwnedText => self.bytes(&[3])?,
            TypeDefinition::OwnedBytes => self.bytes(&[4])?,
            TypeDefinition::ProcessAtomic { scalar } | TypeDefinition::ThreadAtomic { scalar } => {
                self.bytes(&[
                    if matches!(definition, TypeDefinition::ProcessAtomic { .. }) {
                        6
                    } else {
                        7
                    },
                    primitive_tag(*scalar)
                        .ok_or(TypeContextError::InvalidAtomicScalar { owner: 0 })?,
                ])?;
            }
            descriptor => {
                let (tag, payload) = shared_parts(descriptor)
                    .ok_or(TypeContextError::UnsupportedSharedStorage { owner: 0 })?;
                self.bytes(&[5, tag])?;
                self.key(&keys[payload])?;
                // These contract identities fix intrinsic variant and
                // destruction semantics, but grant no executable layout.
                self.name(match tag {
                    0 | 2 => "strong.immutable-affine.v1",
                    1 | 3 => "weak.no-payload-lifetime.v1",
                    4 | 5 => "upgrade.Present-strong.Absent.v1",
                    _ => "unwrap.Extracted-payload.StillShared-strong.v1",
                })?;
            }
        }
        Ok(())
    }
}

fn validate_shared_graph(
    raw: &RawTypeTable,
    primitives: [Option<usize>; 6],
    budget: &mut Budget,
) -> Result<ValidatedTypes, TypeContextError> {
    let count = raw.types.len();
    // All graph headers, key slots, DFS frames, reverse-edge counts,
    // worklists, hash closure scratch and ownership summaries are precharged.
    budget.array(count, 8 * size_of::<Vec<usize>>() + 192)?;
    let mut semantic = Vec::with_capacity(count);
    let mut identity = Vec::with_capacity(count);
    let mut layout = Vec::with_capacity(count);
    for definition in &raw.types {
        let arguments = nominal_identity(definition).map_or(&[][..], |id| id.arguments.as_slice());
        let fields = match definition {
            TypeDefinition::Record { fields, .. } => fields.len(),
            TypeDefinition::TaggedUnion { variants, .. } => {
                budget.work(variants.len())?;
                variants.iter().map(|row| row.fields.len()).sum()
            }
            _ => 0,
        };
        let shared = shared_parts(definition);
        let all_len = arguments.len() + fields + usize::from(shared.is_some());
        let key_len = arguments.len() + usize::from(shared.is_some());
        let value_len = fields + usize::from(shared.is_some_and(|(tag, _)| matches!(tag, 6 | 7)));
        budget.work(all_len + key_len + value_len)?;
        // Exact capacities avoid minimum-growth allocations for unary edges.
        let mut all = Vec::with_capacity(all_len);
        let mut key = Vec::with_capacity(key_len);
        let mut value = Vec::with_capacity(value_len);
        all.extend_from_slice(arguments);
        key.extend_from_slice(arguments);
        match definition {
            TypeDefinition::Record { fields, .. } => {
                value.extend(fields.iter().map(|field| field.ty));
            }
            TypeDefinition::TaggedUnion { variants, .. } => {
                value.extend(
                    variants
                        .iter()
                        .flat_map(|row| row.fields.iter().map(|f| f.ty)),
                );
            }
            _ => {}
        }
        all.extend_from_slice(&value);
        if let Some((tag, payload)) = shared {
            all.push(payload);
            key.push(payload);
            if matches!(tag, 6 | 7) {
                value.push(payload); // Extracted(T), unlike Present(strong).
            }
        }
        semantic.push(all);
        identity.push(key);
        layout.push(value);
    }
    let key_order = graph_order(&identity, budget)?;
    let layout_order = graph_order(&layout, budget)?;
    // Every anonymous node has only identity-key edges. The identity DAG
    // therefore proves every semantic cyclic SCC has a nominal anchor.
    let mut keys = vec![Vec::new(); count];
    for index in key_order {
        keys[index] = descriptor_key(&raw.types[index], &keys, budget)?;
    }
    budget.array(count, size_of::<usize>())?;
    budget.work(count)?;
    let mut canonical: Vec<_> = (0..count).collect();
    let compare_keys = |a: &usize, b: &usize, budget: &mut Budget| {
        budget.comparison(keys[*a].len(), keys[*b].len())?;
        Ok(keys[*a].cmp(&keys[*b]))
    };
    validation_sort(&mut canonical, budget, compare_keys)?;
    // Stable sorting retains raw owner order within each equal-key group.
    // Report the first duplicate owner, not the first lexicographic key.
    let mut duplicate = None;
    for pair in canonical.windows(2) {
        if compare_keys(&pair[0], &pair[1], budget)? == Ordering::Equal {
            duplicate = Some(duplicate.map_or(pair[1], |owner: usize| owner.min(pair[1])));
        }
    }
    if let Some(index) = duplicate {
        return Err(if raw.types[index].is_shared_descriptor() {
            TypeContextError::DuplicateShared { owner: index }
        } else if cpu_atomic_parts(&raw.types[index]).is_some() {
            TypeContextError::DuplicateAtomic { owner: index }
        } else {
            TypeContextError::DuplicateNominal { owner: index }
        });
    }
    let mut incoming = vec![0usize; count];
    for edges in &semantic {
        for child in edges {
            budget.work(1)?;
            incoming[*child] += 1;
        }
    }
    let mut reverse: Vec<Vec<usize>> = incoming.iter().map(|n| Vec::with_capacity(*n)).collect();
    for (owner, edges) in semantic.iter().enumerate() {
        for child in edges {
            budget.work(1)?;
            reverse[*child].push(owner);
        }
    }
    let mut shared_reachable = vec![false; count];
    let mut queue = VecDeque::with_capacity(count);
    let mut has_shared_descriptors = false;
    let mut has_numeric_cells = false;
    for index in &canonical {
        has_shared_descriptors |= raw.types[*index].is_shared_descriptor();
        has_numeric_cells |= cpu_atomic_parts(&raw.types[*index]).is_some();
        if raw.types[*index].is_shared_descriptor()
            || cpu_atomic_parts(&raw.types[*index]).is_some()
        {
            shared_reachable[*index] = true;
            queue.push_back(*index);
        }
    }
    while let Some(index) = queue.pop_front() {
        for parent in &reverse[index] {
            budget.work(1)?;
            if !shared_reachable[*parent] {
                shared_reachable[*parent] = true;
                queue.push_back(*parent);
            }
        }
    }
    // Legacy roots keep the old combined argument/body cycle rule and hash
    // order even inside a context containing unrelated shared descriptors.
    let mut legacy_edges = Vec::with_capacity(count);
    for (index, edges) in semantic.iter().enumerate() {
        budget.work(1)?;
        if shared_reachable[index] {
            legacy_edges.push(Vec::new());
        } else {
            budget.array(edges.len(), size_of::<usize>())?;
            budget.work(edges.len())?;
            legacy_edges.push(edges.clone());
        }
    }
    let value_order = graph_order(&legacy_edges, budget)?;
    let top = Capabilities {
        copy: true,
        transfer: true,
        share: true,
        numeric: false,
        integer: false,
    };
    let mut capabilities = vec![top; count];
    let mut pending = vec![true; count];
    queue.extend(canonical.iter().copied());
    while let Some(index) = queue.pop_front() {
        pending[index] = false;
        budget.work(1 + semantic[index].len())?;
        let result = graph_capabilities(&raw.types[index], &capabilities, budget)?;
        if result != capabilities[index] {
            capabilities[index] = result;
            for parent in &reverse[index] {
                budget.work(1)?;
                if !pending[*parent] {
                    pending[*parent] = true;
                    queue.push_back(*parent);
                }
            }
        }
    }
    let mut hashes = vec![[0; 32]; count];
    let mut nodes = vec![None; count];
    let mut leaves = vec![usize::MAX; count];
    let mut depths = vec![usize::MAX; count];
    for index in value_order {
        if shared_reachable[index] {
            continue;
        }
        let definition = &raw.types[index];
        hashes[index] = definition_hash(definition, &hashes, budget)?;
        match definition {
            TypeDefinition::Primitive(ty) => {
                leaves[index] = usize::from(*ty == Type::BufferI64);
                depths[index] = 1;
            }
            TypeDefinition::OwnedText | TypeDefinition::OwnedBytes => {
                leaves[index] = 1;
                depths[index] = 1;
            }
            TypeDefinition::Record { fields, .. } => {
                budget.array(fields.len(), size_of::<usize>())?;
                budget.work(fields.len())?;
                nodes[index] = Some(fields.iter().map(|f| f.ty).collect());
                leaves[index] = fields
                    .iter()
                    .fold(0usize, |n, f| n.saturating_add(leaves[f.ty]));
                depths[index] = fields
                    .iter()
                    .map(|f| depths[f.ty])
                    .max()
                    .unwrap_or(0)
                    .saturating_add(1);
            }
            _ => {}
        }
    }
    // The by-value DAG excludes handle payload edges. Recursive payload graphs
    // therefore contribute exactly one handle leaf, never unique payload owners.
    for index in layout_order {
        if !shared_reachable[index] {
            continue;
        }
        match &raw.types[index] {
            TypeDefinition::LocalShared { .. }
            | TypeDefinition::LocalWeak { .. }
            | TypeDefinition::AtomicShared { .. }
            | TypeDefinition::ProcessAtomic { .. }
            | TypeDefinition::ThreadAtomic { .. }
            | TypeDefinition::AtomicWeak { .. } => {
                leaves[index] = 1;
                depths[index] = 1;
            }
            TypeDefinition::Record { fields, .. } => {
                budget.array(fields.len(), size_of::<usize>())?;
                budget.work(fields.len())?;
                nodes[index] = Some(fields.iter().map(|field| field.ty).collect());
                leaves[index] = fields
                    .iter()
                    .fold(0usize, |n, field| n.saturating_add(leaves[field.ty]));
                depths[index] = fields
                    .iter()
                    .map(|field| depths[field.ty])
                    .max()
                    .unwrap_or(0)
                    .saturating_add(1);
            }
            _ => {}
        }
    }
    let mut visited = vec![false; count];
    let mut frontier = Vec::with_capacity(count);
    let mut closure = Vec::with_capacity(count);
    for root in 0..count {
        if !shared_reachable[root] {
            continue;
        }
        budget.work(count * 2)?;
        visited.fill(false);
        frontier.clear();
        closure.clear();
        visited[root] = true;
        frontier.push(root);
        while let Some(index) = frontier.pop() {
            budget.work(1 + semantic[index].len())?;
            for child in &semantic[index] {
                if !visited[*child] {
                    visited[*child] = true;
                    frontier.push(*child);
                }
            }
        }
        // Filter the already sorted keys rather than sorting each closure.
        closure.extend(canonical.iter().copied().filter(|index| visited[*index]));
        let mut out = Encoder {
            hash: Sha256::new(),
            budget,
        };
        let numeric_cells = if has_numeric_cells {
            out.budget.work(closure.len())?;
            closure
                .iter()
                .any(|index| cpu_atomic_parts(&raw.types[*index]).is_some())
        } else {
            false
        };
        out.bytes(if numeric_cells {
            b"khan.cpu-descriptor.v1\0"
        } else {
            b"khan.shared-descriptor.v1\0"
        })?;
        out.key(&keys[root])?;
        out.count(closure.len())?;
        for index in &closure {
            out.key(&keys[*index])?;
            out.keyed_definition(&raw.types[*index], &keys)?;
        }
        hashes[root] = out.hash.finalize().into();
    }
    budget.array(count, size_of::<[usize; 8]>())?;
    budget.work(count)?;
    let mut shared_companions = vec![[usize::MAX; 8]; count];
    for (index, definition) in raw.types.iter().enumerate() {
        if let Some((family, payload)) = shared_parts(definition) {
            shared_companions[payload][family as usize] = index;
        }
    }
    Ok(ValidatedTypes {
        types: raw.types.clone(),
        capabilities,
        hashes,
        primitives,
        ownership: Arc::new(OwnershipShapeData {
            nodes,
            leaves,
            depths,
        }),
        shared_reachable,
        has_shared_descriptors,
        has_numeric_cells,
        shared_companions,
    })
}

#[cfg(test)]
mod shared_work_budget_tests {
    use super::*;

    fn budget() -> Budget {
        Budget {
            limits: TypeContextLimits::default(),
            metadata: 0,
            edges: 0,
            work: 0,
        }
    }

    #[test]
    fn validation_sort_is_stable_for_empty_odd_and_even_inputs() {
        for count in 0..65 {
            let mut items: Vec<_> = (0..count)
                .map(|index| ((count - index) % 7, index))
                .collect();
            let mut expected = items.clone();
            expected.sort_by_key(|item| item.0);
            validation_sort(&mut items, &mut budget(), |a, b, budget| {
                budget.comparison(size_of::<usize>(), size_of::<usize>())?;
                Ok(a.0.cmp(&b.0))
            })
            .unwrap();
            assert_eq!(items, expected);
        }
    }

    #[test]
    fn validation_sort_precharges_scratch_and_each_comparison() {
        let names = ["bbbb", "aaaa"];
        let mut items = names;
        let mut metadata_limited = budget();
        metadata_limited.limits.max_metadata_bytes = 2 * size_of::<&str>() - 1;
        assert!(matches!(
            validation_sort(&mut items, &mut metadata_limited, |_, _, _| {
                panic!("comparison before scratch admission")
            }),
            Err(TypeContextError::BudgetExceeded {
                resource: "metadata"
            })
        ));
        assert_eq!(items, names);

        let mut comparison_limited = budget();
        // Scratch initialization and one merge pass precede the comparison.
        comparison_limited.limits.max_work = 2 + 2 + names[0].len().max(names[1].len()) - 1;
        let mut inspected = false;
        assert!(matches!(
            validation_sort(&mut items, &mut comparison_limited, |a, b, budget| {
                budget.comparison(a.len(), b.len())?;
                inspected = true;
                Ok(a.cmp(b))
            }),
            Err(TypeContextError::BudgetExceeded { resource: "work" })
        ));
        assert!(!inspected);
        assert_eq!(items, names);
    }

    #[test]
    fn validation_sort_charges_final_copy_at_exact_work_boundary() {
        let names = ["bbbb", "aaaa"];
        let required = 2 + 2 + names[0].len().max(names[1].len()) + 2;
        let mut admitted = budget();
        admitted.limits.max_work = required;
        let mut items = names;
        validation_sort(&mut items, &mut admitted, |a, b, budget| {
            compare_names(a, b, budget)
        })
        .unwrap();
        assert_eq!(items, ["aaaa", "bbbb"]);
        assert_eq!(admitted.work, required);

        let mut denied = budget();
        denied.limits.max_work = required - 1;
        let mut items = names;
        assert!(matches!(
            validation_sort(&mut items, &mut denied, |a, b, budget| compare_names(
                a, b, budget
            )),
            Err(TypeContextError::BudgetExceeded { resource: "work" })
        ));
        assert_eq!(items, names);
    }

    #[test]
    fn duplicate_name_inspection_requires_its_own_work() {
        let mut admitted = budget();
        assert!(matches!(
            validate_unique_names(
                ["same", "same"].into_iter(),
                &mut admitted,
                TypeContextError::DuplicateField { owner: 0 },
            ),
            Err(TypeContextError::DuplicateField { owner: 0 })
        ));
        let mut denied = budget();
        denied.limits.max_work = admitted.work - 1;
        assert!(matches!(
            validate_unique_names(
                ["same", "same"].into_iter(),
                &mut denied,
                TypeContextError::DuplicateField { owner: 0 },
            ),
            Err(TypeContextError::BudgetExceeded { resource: "work" })
        ));
    }

    #[test]
    fn empty_union_variants_consume_work_on_every_capability_visit() {
        let variants = (0..32)
            .map(|index| Variant {
                name: format!("Case{index}"),
                fields: Vec::new(),
            })
            .collect::<Vec<_>>();
        let allowance = variants.len() * 2 - 1;
        let definition = TypeDefinition::TaggedUnion {
            identity: NominalIdentity {
                source_digest: [0; 32],
                declaration: "Choices".into(),
                arguments: Vec::new(),
            },
            variants,
        };
        let mut budget = Budget {
            limits: TypeContextLimits {
                max_work: allowance,
                ..Default::default()
            },
            metadata: 0,
            edges: 0,
            work: 0,
        };
        let first = graph_capabilities(&definition, &[], &mut budget).unwrap();
        assert!(first.copy && first.transfer && first.share);
        assert!(matches!(
            graph_capabilities(&definition, &[], &mut budget),
            Err(TypeContextError::BudgetExceeded { resource: "work" })
        ));
    }

    #[test]
    fn nominal_key_sizing_is_charged_even_when_encoding_is_denied() {
        let count = 1000;
        let definition = TypeDefinition::Record {
            identity: NominalIdentity {
                source_digest: [0; 32],
                declaration: "R".into(),
                arguments: vec![0; count],
            },
            fields: Vec::new(),
        };
        let mut budget = budget();
        budget.limits.max_work = count;
        assert!(matches!(
            descriptor_key(&definition, &[vec![1, 0, 0]], &mut budget),
            Err(TypeContextError::BudgetExceeded { resource: "work" })
        ));
        assert!(budget.work >= count);
    }
}
