//! Reachable validated descriptors to concrete host carrier schemas.
//!
//! This native-only boundary grants no source, layout/backend, package, or foreign
//! authority. Each call owns one generative arena. Reuse child views from that
//! arena; independently adapted nominal schemas intentionally do not match.
use crate::ast::Type;
use crate::shared_payload::{
    Family, PayloadSchema, PayloadType, ScalarKind, SchemaDefinition, SchemaError, SchemaLimits,
    Strength,
};
use crate::type_context::{TypeContext, TypeContextError, TypeDefinition, TypeId};
use std::collections::HashMap;
use std::fmt;
use std::mem::size_of;

pub type AdapterLimits = SchemaLimits;

#[derive(Debug, PartialEq, Eq)]
pub enum AdapterError {
    Context(TypeContextError),
    Admission(SchemaError),
    CpuSourceContract,
}
impl fmt::Display for AdapterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Context(error) => write!(f, "payload schema context: {error}"),
            Self::Admission(error) => write!(f, "payload schema admission: {error:?}"),
            Self::CpuSourceContract => {
                f.write_str("CPU source requires a separate native CPU carrier contract")
            }
        }
    }
}
impl std::error::Error for AdapterError {}
impl From<TypeContextError> for AdapterError {
    fn from(error: TypeContextError) -> Self {
        Self::Context(error)
    }
}
impl From<SchemaError> for AdapterError {
    fn from(error: SchemaError) -> Self {
        Self::Admission(error)
    }
}

fn primitive_kind(ty: Type) -> Result<ScalarKind, AdapterError> {
    Ok(match ty {
        Type::I64 => ScalarKind::I64,
        Type::I32 => ScalarKind::I32,
        Type::Bool => ScalarKind::Bool,
        Type::F32 => ScalarKind::F32,
        Type::F64 => ScalarKind::F64,
        Type::BufferI64 => unreachable!("buffer payloads are not scalar leaves"),
        Type::Defined(index) => {
            return Err(TypeContextError::InvalidPrimitive { owner: index }.into());
        }
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Descriptor(usize),
    Strong { atomic: bool, payload: usize },
}
struct Budget {
    limits: AdapterLimits,
    nodes: usize,
    edges: usize,
    bytes: usize,
    work: usize,
}
impl Budget {
    fn add(
        total: &mut usize,
        amount: usize,
        limit: usize,
        error: SchemaError,
    ) -> Result<(), AdapterError> {
        *total = total.checked_add(amount).ok_or(SchemaError::Overflow)?;
        if *total > limit {
            return Err(error.into());
        }
        Ok(())
    }
    fn bytes(&mut self, count: usize, size: usize) -> Result<(), AdapterError> {
        Self::add(
            &mut self.bytes,
            count.checked_mul(size).ok_or(SchemaError::Overflow)?,
            self.limits.max_bytes,
            SchemaError::Bytes,
        )
    }
    fn work(&mut self, count: usize) -> Result<(), AdapterError> {
        Self::add(
            &mut self.work,
            count,
            self.limits.max_work,
            SchemaError::Work,
        )
    }
    fn node(&mut self) -> Result<(), AdapterError> {
        self.work(1)?;
        Self::add(
            &mut self.nodes,
            1,
            self.limits.max_nodes,
            SchemaError::Nodes,
        )?;
        // Includes queue, definitions, and a conservative HashMap bucket allowance.
        self.bytes(
            1,
            4 * (size_of::<SchemaDefinition>()
                + size_of::<Key>()
                + size_of::<Key>()
                + size_of::<usize>()
                + 1),
        )
    }
    fn edge(&mut self) -> Result<(), AdapterError> {
        self.work(1)?;
        Self::add(
            &mut self.edges,
            1,
            self.limits.max_edges,
            SchemaError::Edges,
        )?;
        self.bytes(1, size_of::<usize>())
    }
    fn arm(&mut self) -> Result<(), AdapterError> {
        self.work(1)?;
        Self::add(
            &mut self.edges,
            1,
            self.limits.max_edges,
            SchemaError::Edges,
        )?;
        self.bytes(1, size_of::<Vec<usize>>())
    }
}
struct Builder<'a> {
    context: &'a TypeContext,
    ids: HashMap<Key, usize>,
    queue: Vec<Key>,
    definitions: Vec<SchemaDefinition>,
    budget: Budget,
}
impl<'a> Builder<'a> {
    fn new(context: &'a TypeContext, limits: AdapterLimits) -> Self {
        Self {
            context,
            ids: HashMap::new(),
            queue: Vec::new(),
            definitions: Vec::new(),
            budget: Budget {
                limits,
                nodes: 0,
                edges: 0,
                bytes: 0,
                work: 0,
            },
        }
    }
    fn root(&mut self, root: &TypeId) -> Result<Option<usize>, AdapterError> {
        match self.context.ground_type_of(root)? {
            Type::Defined(index) => {
                let key = self.key(index)?;
                Ok(Some(self.intern(key)?))
            }
            _ => Ok(None),
        }
    }
    fn build(mut self) -> Result<Option<PayloadSchema>, AdapterError> {
        let mut cursor = 0;
        while cursor < self.queue.len() {
            self.budget.work(1)?;
            let definition = self.lower(self.queue[cursor])?;
            self.definitions.push(definition);
            cursor += 1;
        }
        if self.definitions.is_empty() {
            return Ok(None);
        }
        let limits = self.budget.limits;
        let runtime_limits = SchemaLimits {
            max_bytes: limits
                .max_bytes
                .checked_sub(self.budget.bytes)
                .ok_or(SchemaError::Bytes)?,
            max_work: limits
                .max_work
                .checked_sub(self.budget.work)
                .ok_or(SchemaError::Work)?,
            ..limits
        };
        Ok(Some(PayloadSchema::new(self.definitions, runtime_limits)?))
    }
    fn definition(&self, index: usize) -> Result<&TypeDefinition, AdapterError> {
        let id = self
            .context
            .type_id(index)
            .ok_or(TypeContextError::InvalidReference {
                owner: index,
                referenced: index,
            })?;
        Ok(self.context.type_definition(&id)?)
    }
    fn key(&self, index: usize) -> Result<Key, AdapterError> {
        let definition = self.definition(index)?;
        Ok(match definition {
            TypeDefinition::LocalShared { payload } => Key::Strong {
                atomic: false,
                payload: *payload,
            },
            TypeDefinition::AtomicShared { payload } => Key::Strong {
                atomic: true,
                payload: *payload,
            },
            _ => Key::Descriptor(index),
        })
    }
    fn intern(&mut self, key: Key) -> Result<usize, AdapterError> {
        if let Some(index) = self.ids.get(&key) {
            return Ok(*index);
        }
        self.budget.node()?;
        self.ids
            .try_reserve(1)
            .map_err(|_| SchemaError::Allocation)?;
        self.queue
            .try_reserve(1)
            .map_err(|_| SchemaError::Allocation)?;
        let required = self.queue.len() + 1 - self.definitions.len();
        self.definitions
            .try_reserve(required)
            .map_err(|_| SchemaError::Allocation)?;
        let index = self.queue.len();
        self.queue.push(key);
        self.ids.insert(key, index);
        Ok(index)
    }
    fn edge(&mut self, index: usize) -> Result<usize, AdapterError> {
        self.budget.edge()?;
        let key = self.key(index)?;
        self.intern(key)
    }
    fn fields(
        &mut self,
        fields: &[crate::type_context::Field],
    ) -> Result<Vec<usize>, AdapterError> {
        // Reject the whole field array before reserving or visiting its children.
        let remaining = self
            .budget
            .limits
            .max_edges
            .saturating_sub(self.budget.edges);
        if fields.len() > remaining {
            return Err(SchemaError::Edges.into());
        }
        if fields.len() > self.budget.limits.max_work.saturating_sub(self.budget.work) {
            return Err(SchemaError::Work.into());
        }
        // Edge storage is charged once, before this allocation.
        self.budget.bytes(fields.len(), size_of::<usize>())?;
        let mut result = Vec::new();
        result
            .try_reserve_exact(fields.len())
            .map_err(|_| SchemaError::Allocation)?;
        for field in fields {
            self.budget.work(1)?;
            Budget::add(
                &mut self.budget.edges,
                1,
                self.budget.limits.max_edges,
                SchemaError::Edges,
            )?;
            let key = self.key(field.ty)?;
            result.push(self.intern(key)?);
        }
        Ok(result)
    }
    fn strong(&mut self, atomic: bool, payload: usize) -> Result<usize, AdapterError> {
        self.budget.edge()?;
        self.intern(Key::Strong { atomic, payload })
    }
    fn outcome(
        &mut self,
        atomic: bool,
        payload: usize,
        unwrap: bool,
    ) -> Result<SchemaDefinition, AdapterError> {
        // Exact intrinsic arm order: Present/Absent or Extracted/StillShared.
        self.budget.arm()?;
        self.budget.arm()?;
        let mut alternatives = Vec::new();
        alternatives
            .try_reserve_exact(2)
            .map_err(|_| SchemaError::Allocation)?;
        if unwrap {
            let extracted = self.edge(payload)?;
            let strong = self.strong(atomic, payload)?;
            for index in [extracted, strong] {
                let mut fields = Vec::new();
                fields
                    .try_reserve_exact(1)
                    .map_err(|_| SchemaError::Allocation)?;
                fields.push(index);
                alternatives.push(fields);
            }
        } else {
            let strong = self.strong(atomic, payload)?;
            let mut fields = Vec::new();
            fields
                .try_reserve_exact(1)
                .map_err(|_| SchemaError::Allocation)?;
            fields.push(strong);
            alternatives.push(fields);
            alternatives.push(Vec::new());
        }
        Ok(SchemaDefinition::Variant(alternatives))
    }
    fn lower(&mut self, key: Key) -> Result<SchemaDefinition, AdapterError> {
        if let Key::Strong { atomic, payload } = key {
            let payload = self.edge(payload)?;
            return Ok(SchemaDefinition::Shared {
                family: if atomic {
                    Family::Atomic
                } else {
                    Family::Local
                },
                strength: Strength::Strong,
                payload,
            });
        }
        // Borrow from the context, not from the mutable builder.
        let context = self.context;
        let definition = match key {
            Key::Descriptor(index) => {
                let id = context
                    .type_id(index)
                    .ok_or(TypeContextError::InvalidReference {
                        owner: index,
                        referenced: index,
                    })?;
                context.type_definition(&id)?
            }
            Key::Strong { .. } => unreachable!(),
        };
        if let TypeDefinition::Record { identity, .. }
        | TypeDefinition::TaggedUnion { identity, .. } = definition
        {
            for &argument in &identity.arguments {
                self.edge(argument)?;
            }
        }
        Ok(match definition {
            TypeDefinition::Primitive(Type::BufferI64) => SchemaDefinition::BufferI64,
            TypeDefinition::Primitive(ty) => SchemaDefinition::Scalar(primitive_kind(*ty)?),
            TypeDefinition::OwnedText => SchemaDefinition::Text,
            TypeDefinition::OwnedBytes => SchemaDefinition::Bytes,
            TypeDefinition::ProcessAtomic { .. } | TypeDefinition::ThreadAtomic { .. } => {
                return Err(TypeContextError::UnsupportedSharedStorage {
                    owner: match key {
                        Key::Descriptor(index) => index,
                        Key::Strong { .. } => unreachable!(),
                    },
                }
                .into());
            }
            TypeDefinition::Record { fields, .. } => SchemaDefinition::Record(self.fields(fields)?),
            TypeDefinition::TaggedUnion { variants, .. } => {
                if variants.len()
                    > self
                        .budget
                        .limits
                        .max_edges
                        .saturating_sub(self.budget.edges)
                {
                    return Err(SchemaError::Edges.into());
                }
                if variants.len() > self.budget.limits.max_work.saturating_sub(self.budget.work) {
                    return Err(SchemaError::Work.into());
                }
                self.budget.bytes(variants.len(), size_of::<Vec<usize>>())?;
                let mut alternatives = Vec::new();
                alternatives
                    .try_reserve_exact(variants.len())
                    .map_err(|_| SchemaError::Allocation)?;
                for variant in variants {
                    self.budget.work(1)?;
                    Budget::add(
                        &mut self.budget.edges,
                        1,
                        self.budget.limits.max_edges,
                        SchemaError::Edges,
                    )?;
                    alternatives.push(self.fields(&variant.fields)?);
                }
                SchemaDefinition::Variant(alternatives)
            }
            TypeDefinition::LocalWeak { payload } | TypeDefinition::AtomicWeak { payload } => {
                let family = if matches!(definition, TypeDefinition::LocalWeak { .. }) {
                    Family::Local
                } else {
                    Family::Atomic
                };
                SchemaDefinition::Shared {
                    family,
                    strength: Strength::Weak,
                    payload: self.edge(*payload)?,
                }
            }
            TypeDefinition::LocalUpgrade { payload } => self.outcome(false, *payload, false)?,
            TypeDefinition::AtomicUpgrade { payload } => self.outcome(true, *payload, false)?,
            TypeDefinition::LocalUnwrap { payload } => self.outcome(false, *payload, true)?,
            TypeDefinition::AtomicUnwrap { payload } => self.outcome(true, *payload, true)?,
            TypeDefinition::LocalShared { .. } | TypeDefinition::AtomicShared { .. } => {
                unreachable!()
            }
        })
    }
}

/// Adapt only this authenticated root's reachable semantic graph.
///
/// Validation already established recursive semantic rules. This function only
/// admits concrete closed storage and bounds its own traversal/allocation work.
/// Root and child references share exact identities within this call. Other calls
/// remain generative even when they receive the same context and root.
pub fn adapt(
    context: &TypeContext,
    root: &TypeId,
    limits: AdapterLimits,
) -> Result<PayloadType, AdapterError> {
    let definition = context.type_definition(root)?;
    // Authenticate before inspecting descriptor edges or allocating adapter state.
    context.capabilities(root)?;
    let limits = admitted_limits(limits)?;
    if let Some(ty) = inline(definition)? {
        return Ok(ty);
    }
    let mut builder = Builder::new(context, limits);
    builder.budget.bytes(1, size_of::<PayloadType>())?;
    let root_index = builder.root(root)?.ok_or(SchemaError::InvalidReference)?;
    let schema = builder.build()?.ok_or(SchemaError::InvalidReference)?;
    Ok(schema
        .get(root_index)
        .ok_or(SchemaError::InvalidReference)?
        .to_owned())
}

fn admitted_limits(limits: AdapterLimits) -> Result<AdapterLimits, AdapterError> {
    let limits = AdapterLimits {
        max_nodes: limits
            .max_nodes
            .min(crate::shared_payload::Limits::default().max_type_nodes),
        ..limits
    };
    if limits.max_nodes == 0 {
        return Err(SchemaError::Nodes.into());
    }
    if limits.max_work == 0 {
        return Err(SchemaError::Work.into());
    }
    Ok(limits)
}

fn inline(definition: &TypeDefinition) -> Result<Option<PayloadType>, AdapterError> {
    Ok(match definition {
        TypeDefinition::Primitive(Type::BufferI64) => Some(PayloadType::buffer_i64()),
        TypeDefinition::Primitive(ty) => Some(PayloadType::scalar(primitive_kind(*ty)?)),
        TypeDefinition::OwnedText => Some(PayloadType::text()),
        TypeDefinition::OwnedBytes => Some(PayloadType::bytes()),
        _ => None,
    })
}

/// Adapt an ordered root list in one generative arena, without partial results.
///
/// Repetitions preserve identity and consume root/output budgets. Only the union
/// of reachable semantic closures is visited; unrelated context entries do not
/// grant storage authority or prevent admission.
pub fn adapt_many(
    context: &TypeContext,
    roots: &[TypeId],
    limits: AdapterLimits,
) -> Result<Vec<PayloadType>, AdapterError> {
    if roots.len() > 4096 {
        return Err(SchemaError::Nodes.into());
    }
    if roots.is_empty() {
        return Ok(Vec::new());
    }
    let limits = admitted_limits(limits)?;
    let mut builder = Builder::new(context, limits);
    // Charge authentication, indexing and output publication before any root
    // storage or arena allocation. Repeated roots are not free metadata.
    builder
        .budget
        .work(roots.len().checked_mul(4).ok_or(SchemaError::Overflow)?)?;
    builder.budget.bytes(
        roots.len(),
        size_of::<Option<usize>>() + size_of::<PayloadType>(),
    )?;
    for root in roots {
        context.capabilities(root)?;
        inline(context.type_definition(root)?)?;
    }
    let mut indices = Vec::new();
    indices
        .try_reserve_exact(roots.len())
        .map_err(|_| SchemaError::Allocation)?;
    let mut result = Vec::new();
    result
        .try_reserve_exact(roots.len())
        .map_err(|_| SchemaError::Allocation)?;
    for root in roots {
        indices.push(builder.root(root)?);
    }
    let schema = builder.build()?;
    for (root, index) in roots.iter().zip(indices) {
        let ty = match inline(context.type_definition(root)?)? {
            Some(ty) => ty,
            None => schema
                .as_ref()
                .and_then(|schema| schema.get(index?))
                .ok_or(SchemaError::InvalidReference)?
                .to_owned(),
        };
        result.push(ty);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared_payload::{
        AtomicStrong, AtomicWeak, Limits, ScalarValue, TransferEdge, TransferPayload,
    };
    use crate::test_allocator::{NoAlloc, fail_after};
    use crate::type_context::{Field, NominalIdentity, RawTypeTable, TypeContextLimits};

    #[test]
    fn actual_adapted_recursive_carrier_and_last_metadata_drop_allocate_nothing() {
        let context = TypeContext::validate(
            &RawTypeTable {
                types: vec![
                    TypeDefinition::Record {
                        identity: NominalIdentity {
                            source_digest: [8; 32],
                            declaration: "Node".into(),
                            arguments: vec![],
                        },
                        fields: vec![
                            Field {
                                name: "value".into(),
                                ty: 1,
                            },
                            Field {
                                name: "weakSelf".into(),
                                ty: 2,
                            },
                        ],
                    },
                    TypeDefinition::Primitive(Type::I64),
                    TypeDefinition::AtomicWeak { payload: 0 },
                ],
            },
            &TypeContextLimits::default(),
        )
        .unwrap();
        let ty = adapt(
            &context,
            &context.type_id(0).unwrap(),
            AdapterLimits::default(),
        )
        .unwrap();
        let weak_type = ty.field_types(None).unwrap().get(1).unwrap().to_owned();
        let edge = TransferPayload::edge(
            weak_type,
            TransferEdge::Weak(AtomicWeak::empty(ty.clone()).unwrap()),
            Limits::default(),
        )
        .unwrap();
        let value = TransferPayload::record(
            ty.clone(),
            vec![
                TransferPayload::scalar(ScalarValue::I64(91), Limits::default()).unwrap(),
                edge,
            ],
            Limits::default(),
        )
        .unwrap();
        let owner = AtomicStrong::new(value, Limits::default()).unwrap();
        let weak = owner.downgrade();
        drop(context);
        fail_after(Some(0));
        {
            let _guard = NoAlloc::new();
            assert_eq!(
                ty.field_types(None)
                    .unwrap()
                    .get(1)
                    .unwrap()
                    .shared_payload_type(),
                Some(ty.as_ref())
            );
            drop(owner);
            assert!(weak.upgrade().is_none());
            drop(weak);
            drop(ty);
        }
        fail_after(None);
    }

    #[test]
    fn intrinsic_root_adaptation_needs_no_heap_storage() {
        let context = TypeContext::legacy();
        let root = context.type_id(0).unwrap();
        let limits = AdapterLimits {
            max_nodes: 1,
            max_edges: 0,
            max_bytes: 0,
            max_work: 1,
        };
        fail_after(Some(0));
        {
            let _guard = NoAlloc::new();
            let ty = adapt(&context, &root, limits).unwrap();
            assert_eq!(ty, PayloadType::scalar(ScalarKind::I64));
            drop(ty);
        }
        fail_after(None);
    }
}
