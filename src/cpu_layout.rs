//! Immutable, selected native CPU layout metadata.
//!
//! Construction authenticates semantic descriptors in one `TypeContext`, not
//! source bytes, executable code, a backend ABI, or foreign provenance. This
//! module does not open the source CPU profile or the shared payload adapter.

use crate::ast::Type;
use crate::cpu_domain::{CpuDomain, CpuError, Reservation, Resources};
use crate::type_context::{
    Capabilities, Field, TypeContext, TypeContextError, TypeDefinition, TypeId,
};
use std::alloc::Layout;
use std::fmt;
use std::mem::size_of;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

const MAX_NODES: usize = 4096;
const MAX_EDGES: usize = 65_536;
const MAX_BYTES: usize = 1_048_576;
const MAX_WORK: usize = 1_000_000;

fn arc_allocation_bytes<T>() -> Result<usize, CpuError> {
    Ok(Layout::new::<[AtomicUsize; 2]>()
        .extend(Layout::new::<T>())
        .map_err(|_| CpuError::Overflow("CPU layout table"))?
        .0
        .pad_to_align()
        .size())
}

/// The native reference-count family, not a source execution permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuFamily {
    Local,
    Atomic,
}

/// A shared descriptor's strong or weak ownership form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuStrength {
    Strong,
    Weak,
}

/// Validated native layout category. Capabilities remain a separate fact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuKind {
    Scalar(Type),
    Text,
    Bytes,
    BufferI64,
    ProcessAtomic(Type),
    ThreadAtomic(Type),
    Record,
    Variant,
    Shared {
        family: CpuFamily,
        strength: CpuStrength,
    },
    Upgrade {
        family: CpuFamily,
    },
    Unwrap {
        family: CpuFamily,
    },
}

/// Immutable reachable layouts, pinned and charged until their last handle dies.
#[derive(Clone)]
pub struct CpuTypeTable {
    data: Arc<TableData>,
    // The data Arc deallocates before its paired accounting pin retires.
    _allocation: Arc<Reservation>,
}

/// One exact semantic type in a CPU domain. Cloning creates no guest owner.
#[derive(Clone)]
pub struct CpuType {
    data: Arc<TableData>,
    index: usize,
    _allocation: Arc<Reservation>,
}

struct TableData {
    domain: Arc<CpuDomain>,
    nodes: ChargedVec<Node>,
    roots: ChargedVec<usize>,
}

struct Node {
    kind: CpuKind,
    capabilities: Capabilities,
    source: Option<TypeId>,
    layout: NodeLayout,
}

enum NodeLayout {
    Leaf,
    Record(ChargedVec<usize>),
    Variant(ChargedVec<ChargedVec<usize>>),
    Shared(usize),
}

// Each vector carries its own physical capacity debit. Tokens are inline; their
// sizes are included in the containing allocation, not charged as phantom heaps.
struct ChargedVec<T> {
    values: Vec<T>,
    _capacity: Option<Reservation>,
    _excess: Option<Reservation>,
}

impl<T> ChargedVec<T> {
    fn new() -> Self {
        Self {
            values: Vec::new(),
            _capacity: None,
            _excess: None,
        }
    }

    fn allocated(capacity: usize, budget: &mut Budget<'_>) -> Result<Self, CpuError> {
        if capacity == 0 {
            return Ok(Self::new());
        }
        let bytes = capacity
            .checked_mul(size_of::<T>())
            .ok_or(CpuError::Overflow("CPU layout metadata"))?;
        budget.bytes(bytes)?;
        let charge = budget.domain.reserve(Resources {
            metadata_bytes: bytes,
            ..Resources::default()
        })?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(capacity)
            .map_err(|_| CpuError::Quota("CPU layout allocation"))?;
        let actual = values
            .capacity()
            .checked_mul(size_of::<T>())
            .ok_or(CpuError::Overflow("CPU layout metadata"))?;
        let excess = actual
            .checked_sub(bytes)
            .ok_or(CpuError::Overflow("CPU layout capacity"))?;
        let extra = if excess == 0 {
            None
        } else {
            budget.bytes(excess)?;
            Some(budget.domain.reserve(Resources {
                metadata_bytes: excess,
                ..Resources::default()
            })?)
        };
        Ok(Self {
            values,
            _capacity: Some(charge),
            _excess: extra,
        })
    }

    fn ensure(&mut self, additional: usize, budget: &mut Budget<'_>) -> Result<(), CpuError> {
        let required = self
            .values
            .len()
            .checked_add(additional)
            .ok_or(CpuError::Overflow("CPU layout capacity"))?;
        if required <= self.values.capacity() {
            return Ok(());
        }
        let capacity = required.max(
            self.values
                .capacity()
                .checked_mul(2)
                .ok_or(CpuError::Overflow("CPU layout capacity"))?,
        );
        let retired_bytes = self
            .values
            .capacity()
            .checked_mul(size_of::<T>())
            .ok_or(CpuError::Overflow("CPU layout capacity"))?;
        // Reserve a separate allocation while the complete old allocation still
        // exists. Moving elements does not clone opaque IDs or child vectors.
        let mut replacement = Self::allocated(capacity, budget)?;
        budget.work(self.values.len())?;
        replacement.values.append(&mut self.values);
        *self = replacement;
        // Replacement has physically retired the old allocation. The hard
        // metadata ceiling tracks live/peak bytes; only work stays cumulative.
        budget.bytes = budget
            .bytes
            .checked_sub(retired_bytes)
            .ok_or(CpuError::Invalid("CPU layout retired capacity"))?;
        Ok(())
    }

    fn push(&mut self, value: T, budget: &mut Budget<'_>) -> Result<(), CpuError> {
        self.ensure(1, budget)?;
        self.values.push(value);
        Ok(())
    }
}

struct Budget<'a> {
    domain: &'a Arc<CpuDomain>,
    bytes: usize,
    edges: usize,
    work: usize,
}

impl Budget<'_> {
    fn bytes(&mut self, count: usize) -> Result<(), CpuError> {
        self.bytes = self
            .bytes
            .checked_add(count)
            .ok_or(CpuError::Overflow("CPU layout metadata"))?;
        if self.bytes > MAX_BYTES {
            return Err(CpuError::Quota("CPU layout metadata"));
        }
        Ok(())
    }

    fn work(&mut self, count: usize) -> Result<(), CpuError> {
        self.work = self
            .work
            .checked_add(count)
            .ok_or(CpuError::Overflow("CPU layout work"))?;
        if self.work > MAX_WORK {
            return Err(CpuError::Quota("CPU layout work"));
        }
        self.domain
            .debit_work(u64::try_from(count).map_err(|_| CpuError::Overflow("CPU layout work"))?)
    }

    fn edges(&mut self, count: usize) -> Result<(), CpuError> {
        self.edges = self
            .edges
            .checked_add(count)
            .ok_or(CpuError::Overflow("CPU layout edges"))?;
        if self.edges > MAX_EDGES {
            return Err(CpuError::Quota("CPU layout edges"));
        }
        self.work(count)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Primitive(u8),
    Descriptor(usize),
    Strong { atomic: bool, payload: usize },
}

struct Pending {
    key: Key,
    source: Option<TypeId>,
    capabilities: Capabilities,
}

struct Builder<'a> {
    context: &'a TypeContext,
    budget: Budget<'a>,
    lookup: ChargedVec<(Key, usize)>,
    queue: ChargedVec<Pending>,
    nodes: ChargedVec<Node>,
    roots: ChargedVec<usize>,
}

fn context_error(error: TypeContextError) -> CpuError {
    if error == TypeContextError::ForeignTypeId {
        CpuError::Foreign
    } else {
        CpuError::Invalid("CPU layout descriptor")
    }
}

impl<'a> Builder<'a> {
    fn key(&mut self, id: &TypeId) -> Result<Key, CpuError> {
        self.budget.work(1)?;
        Ok(
            match self.context.ground_type_of(id).map_err(context_error)? {
                Type::Defined(index) => {
                    match self.context.type_definition(id).map_err(context_error)? {
                        TypeDefinition::LocalShared { payload } => Key::Strong {
                            atomic: false,
                            payload: *payload,
                        },
                        TypeDefinition::AtomicShared { payload } => Key::Strong {
                            atomic: true,
                            payload: *payload,
                        },
                        _ => Key::Descriptor(index),
                    }
                }
                primitive => Key::Primitive(
                    crate::type_context::primitive_tag(primitive)
                        .ok_or(CpuError::Invalid("CPU layout primitive"))?,
                ),
            },
        )
    }

    fn intern(&mut self, pending: Pending) -> Result<usize, CpuError> {
        // Sorted, explicitly charged storage avoids opaque HashMap bucket sizes.
        // Charge comparisons and insertion moves, including repeated roots.
        let mut low = 0;
        let mut high = self.lookup.values.len();
        while low < high {
            self.budget.work(1)?;
            let middle = low + (high - low) / 2;
            match self.lookup.values[middle].0.cmp(&pending.key) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
                std::cmp::Ordering::Equal => return Ok(self.lookup.values[middle].1),
            }
        }
        if self.queue.values.len() == MAX_NODES {
            return Err(CpuError::Quota("CPU layout nodes"));
        }
        self.budget.work(1 + self.lookup.values.len() - low)?;
        self.lookup.ensure(1, &mut self.budget)?;
        self.queue.ensure(1, &mut self.budget)?;
        let index = self.queue.values.len();
        self.lookup.values.insert(low, (pending.key, index));
        self.queue.values.push(pending);
        Ok(index)
    }

    fn source(&mut self, id: TypeId) -> Result<usize, CpuError> {
        let key = self.key(&id)?;
        let capabilities = self.context.capabilities(&id).map_err(context_error)?;
        self.intern(Pending {
            key,
            source: Some(id),
            capabilities,
        })
    }

    fn edge(&mut self, index: usize) -> Result<usize, CpuError> {
        self.budget.edges(1)?;
        let id = self
            .context
            .type_id(index)
            .ok_or(CpuError::Invalid("CPU layout edge"))?;
        self.source(id)
    }

    fn strong(
        &mut self,
        atomic: bool,
        payload: usize,
        capabilities: Capabilities,
    ) -> Result<usize, CpuError> {
        self.budget.edges(1)?;
        self.budget.work(1)?;
        let payload_type = self.context.ground_type(payload).map_err(context_error)?;
        let intrinsic = if atomic {
            crate::constructors::Intrinsic::AtomicShared
        } else {
            crate::constructors::Intrinsic::LocalShared
        };
        let source = match self.context.source_intrinsic_type(intrinsic, payload_type) {
            Ok(ty) => Some(self.context.type_id_of(ty).map_err(context_error)?),
            // Valid raw semantic contexts need not contain companion descriptors.
            Err(TypeContextError::InvalidRecordPath) => None,
            Err(error) => return Err(context_error(error)),
        };
        let capabilities = match &source {
            Some(id) => self.context.capabilities(id).map_err(context_error)?,
            // TypeContext validates the exact same capability contract for all
            // forms of this family/payload, including upgrade and unwrap.
            None => capabilities,
        };
        self.intern(Pending {
            key: Key::Strong { atomic, payload },
            source,
            capabilities,
        })
    }

    fn fields(&mut self, fields: &[Field]) -> Result<ChargedVec<usize>, CpuError> {
        self.budget.edges(fields.len())?;
        let mut result = ChargedVec::allocated(fields.len(), &mut self.budget)?;
        for field in fields {
            let id = self
                .context
                .type_id(field.ty)
                .ok_or(CpuError::Invalid("CPU layout field"))?;
            result.values.push(self.source(id)?);
        }
        Ok(result)
    }

    fn outcome(
        &mut self,
        atomic: bool,
        payload: usize,
        unwrap: bool,
        capabilities: Capabilities,
    ) -> Result<NodeLayout, CpuError> {
        // Exact intrinsic arm order: Present/Absent, Extracted/StillShared.
        self.budget.edges(2)?;
        let mut arms = ChargedVec::allocated(2, &mut self.budget)?;
        if unwrap {
            let extracted = self.edge(payload)?;
            let strong = self.strong(atomic, payload, capabilities)?;
            for index in [extracted, strong] {
                let mut fields = ChargedVec::allocated(1, &mut self.budget)?;
                fields.values.push(index);
                arms.values.push(fields);
            }
        } else {
            let strong = self.strong(atomic, payload, capabilities)?;
            let mut fields = ChargedVec::allocated(1, &mut self.budget)?;
            fields.values.push(strong);
            arms.values.push(fields);
            arms.values.push(ChargedVec::new());
        }
        Ok(NodeLayout::Variant(arms))
    }

    fn lower(&mut self, index: usize) -> Result<Node, CpuError> {
        self.budget.work(1)?;
        let pending = &mut self.queue.values[index];
        let key = pending.key;
        let source = pending.source.take();
        let capabilities = pending.capabilities;
        if let Key::Strong { atomic, payload } = key {
            return Ok(Node {
                kind: CpuKind::Shared {
                    family: if atomic {
                        CpuFamily::Atomic
                    } else {
                        CpuFamily::Local
                    },
                    strength: CpuStrength::Strong,
                },
                source,
                capabilities,
                layout: NodeLayout::Shared(self.edge(payload)?),
            });
        }
        let context = self.context;
        let definition = context
            .type_definition(
                source
                    .as_ref()
                    .ok_or(CpuError::Invalid("CPU layout source"))?,
            )
            .map_err(context_error)?;
        if let TypeDefinition::Record { identity, .. }
        | TypeDefinition::TaggedUnion { identity, .. } = definition
        {
            // Generic argument identities are reachable metadata even for a
            // phantom argument; no unrelated context descriptors are scanned.
            for &argument in &identity.arguments {
                self.edge(argument)?;
            }
        }
        let (kind, layout) = match definition {
            TypeDefinition::Primitive(Type::BufferI64) => (CpuKind::BufferI64, NodeLayout::Leaf),
            TypeDefinition::Primitive(ty) => (CpuKind::Scalar(*ty), NodeLayout::Leaf),
            TypeDefinition::OwnedText => (CpuKind::Text, NodeLayout::Leaf),
            TypeDefinition::OwnedBytes => (CpuKind::Bytes, NodeLayout::Leaf),
            TypeDefinition::ProcessAtomic { scalar } => {
                (CpuKind::ProcessAtomic(*scalar), NodeLayout::Leaf)
            }
            TypeDefinition::ThreadAtomic { scalar } => {
                (CpuKind::ThreadAtomic(*scalar), NodeLayout::Leaf)
            }
            TypeDefinition::Record { fields, .. } => {
                (CpuKind::Record, NodeLayout::Record(self.fields(fields)?))
            }
            TypeDefinition::TaggedUnion { variants, .. } => {
                self.budget.edges(variants.len())?;
                let mut arms = ChargedVec::allocated(variants.len(), &mut self.budget)?;
                for variant in variants {
                    arms.values.push(self.fields(&variant.fields)?);
                }
                (CpuKind::Variant, NodeLayout::Variant(arms))
            }
            TypeDefinition::LocalWeak { payload } | TypeDefinition::AtomicWeak { payload } => {
                let family = if matches!(definition, TypeDefinition::LocalWeak { .. }) {
                    CpuFamily::Local
                } else {
                    CpuFamily::Atomic
                };
                (
                    CpuKind::Shared {
                        family,
                        strength: CpuStrength::Weak,
                    },
                    NodeLayout::Shared(self.edge(*payload)?),
                )
            }
            TypeDefinition::LocalUpgrade { payload } => (
                CpuKind::Upgrade {
                    family: CpuFamily::Local,
                },
                self.outcome(false, *payload, false, capabilities)?,
            ),
            TypeDefinition::AtomicUpgrade { payload } => (
                CpuKind::Upgrade {
                    family: CpuFamily::Atomic,
                },
                self.outcome(true, *payload, false, capabilities)?,
            ),
            TypeDefinition::LocalUnwrap { payload } => (
                CpuKind::Unwrap {
                    family: CpuFamily::Local,
                },
                self.outcome(false, *payload, true, capabilities)?,
            ),
            TypeDefinition::AtomicUnwrap { payload } => (
                CpuKind::Unwrap {
                    family: CpuFamily::Atomic,
                },
                self.outcome(true, *payload, true, capabilities)?,
            ),
            TypeDefinition::LocalShared { .. } | TypeDefinition::AtomicShared { .. } => {
                unreachable!("strong descriptors have normalized keys")
            }
        };
        Ok(Node {
            kind,
            capabilities,
            source,
            layout,
        })
    }
}

impl CpuTypeTable {
    /// Authenticate roots, then copy only their bounded reachable layout facts.
    ///
    /// This authenticates semantic metadata, not source bytes or execution.
    /// Foreign IDs, allocation failures and local/domain quotas return errors.
    pub fn new(
        domain: &Arc<CpuDomain>,
        context: &TypeContext,
        roots: &[TypeId],
    ) -> Result<Self, CpuError> {
        if roots.len() > MAX_NODES {
            return Err(CpuError::Quota("CPU layout roots"));
        }
        // Complete authentication before allocating builder/table storage.
        // Domain work is cumulative even when a later root fails authentication.
        let mut budget = Budget {
            domain,
            bytes: 0,
            edges: 0,
            work: 0,
        };
        for root in roots {
            budget.work(1)?;
            context.ground_type_of(root).map_err(context_error)?;
        }
        let allocation_bytes = arc_allocation_bytes::<TableData>()?
            .checked_add(arc_allocation_bytes::<Reservation>()?)
            .ok_or(CpuError::Overflow("CPU layout table"))?;
        budget.bytes(allocation_bytes)?;
        let allocation = domain.reserve(Resources {
            metadata_bytes: allocation_bytes,
            ..Resources::default()
        })?;
        let mut builder = Builder {
            context,
            budget,
            lookup: ChargedVec::new(),
            queue: ChargedVec::new(),
            nodes: ChargedVec::new(),
            roots: ChargedVec::new(),
        };
        builder.roots = ChargedVec::allocated(roots.len(), &mut builder.budget)?;
        for root in roots {
            let index = builder.source(root.clone())?;
            builder.roots.values.push(index);
        }
        let mut cursor = 0;
        while cursor < builder.queue.values.len() {
            let node = builder.lower(cursor)?;
            builder.nodes.push(node, &mut builder.budget)?;
            cursor += 1;
        }
        Ok(Self {
            data: Arc::new(TableData {
                domain: Arc::clone(domain),
                nodes: builder.nodes,
                roots: builder.roots,
            }),
            _allocation: Arc::new(allocation),
        })
    }

    /// Return one root in caller order, preserving repeated roots.
    pub fn root(&self, ordinal: usize) -> Option<CpuType> {
        let index = *self.data.roots.values.get(ordinal)?;
        Some(CpuType {
            data: Arc::clone(&self.data),
            index,
            _allocation: Arc::clone(&self._allocation),
        })
    }

    /// Number of requested roots, including repetitions.
    pub fn root_count(&self) -> usize {
        self.data.roots.values.len()
    }
}

impl CpuType {
    fn node(&self) -> &Node {
        &self.data.nodes.values[self.index]
    }

    /// The exact validated layout category.
    pub fn kind(&self) -> CpuKind {
        self.node().kind
    }

    /// Whole-descriptor capabilities, including every inactive arm.
    pub fn capabilities(&self) -> Capabilities {
        self.node().capabilities
    }

    /// The exact allocation whose quotas and identity govern this layout.
    pub fn domain(&self) -> &Arc<CpuDomain> {
        &self.data.domain
    }

    /// Original opaque descriptor identity, absent only for synthetic strong nodes.
    pub fn source_type_id(&self) -> Option<&TypeId> {
        self.node().source.as_ref()
    }

    fn fields(&self, variant: Option<usize>) -> Option<&[usize]> {
        match (&self.node().layout, variant) {
            (NodeLayout::Record(fields), None) => Some(&fields.values),
            (NodeLayout::Variant(arms), Some(tag)) => Some(&arms.values.get(tag)?.values),
            _ => None,
        }
    }

    /// Record fields require `None`; sum fields require an exact arm ordinal.
    pub fn field_count(&self, variant: Option<usize>) -> Option<usize> {
        Some(self.fields(variant)?.len())
    }

    /// A field's immutable layout, with no active-value or storage authority.
    pub fn field(&self, variant: Option<usize>, ordinal: usize) -> Option<CpuType> {
        let index = *self.fields(variant)?.get(ordinal)?;
        Some(Self {
            data: Arc::clone(&self.data),
            index,
            _allocation: Arc::clone(&self._allocation),
        })
    }

    /// Shared/weak payload metadata; outcomes expose their payload through fields.
    pub fn shared_payload(&self) -> Option<CpuType> {
        let NodeLayout::Shared(index) = &self.node().layout else {
            return None;
        };
        Some(Self {
            data: Arc::clone(&self.data),
            index: *index,
            _allocation: Arc::clone(&self._allocation),
        })
    }

    /// All declared arms, including empty and inactive arms.
    pub fn variant_count(&self) -> Option<usize> {
        let NodeLayout::Variant(arms) = &self.node().layout else {
            return None;
        };
        Some(arms.values.len())
    }
}

impl PartialEq for CpuType {
    fn eq(&self, other: &Self) -> bool {
        if !Arc::ptr_eq(self.domain(), other.domain()) {
            return false;
        }
        match (self.kind(), other.kind()) {
            (
                CpuKind::Shared {
                    family: a,
                    strength: CpuStrength::Strong,
                },
                CpuKind::Shared {
                    family: b,
                    strength: CpuStrength::Strong,
                },
            ) => {
                // Strong outcomes without companion descriptors normalize to the
                // same exact family/payload identity as a real strong descriptor.
                let NodeLayout::Shared(a_payload) = &self.node().layout else {
                    return false;
                };
                let NodeLayout::Shared(b_payload) = &other.node().layout else {
                    return false;
                };
                let Some(a_source) = &self.data.nodes.values[*a_payload].source else {
                    return false;
                };
                a == b && other.data.nodes.values[*b_payload].source.as_ref() == Some(a_source)
            }
            _ => self.source_type_id().is_some() && self.source_type_id() == other.source_type_id(),
        }
    }
}
impl Eq for CpuType {}

impl fmt::Debug for CpuType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuType")
            .field("kind", &self.kind())
            .field("capabilities", &self.capabilities())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "cpu_layout_tests.rs"]
mod tests;
