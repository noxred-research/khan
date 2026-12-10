//! Flat schema graphs. Indexed links never retain their own arena.
use super::*;

#[derive(Clone, Copy, Debug)]
pub(super) struct TypeStats {
    pub(super) nodes: usize,
    pub(super) transferable: bool,
}

enum Identity {
    Scalar(ScalarKind),
    Text,
    Bytes,
    BufferI64,
    Constructed {
        arena: Option<host::AtomicShared<TypeArena>>,
        index: usize,
    },
}

/// Generative concrete storage identity, not a source type certificate.
pub struct PayloadType {
    identity: Identity,
}

pub(super) struct TypeArena {
    first: TypeNode,
    rest: Vec<TypeNode>,
    parent: Option<host::AtomicRetired<TypeArena>>,
}
struct TypeNode {
    shape: TypeShape,
    stats: TypeStats,
}
enum TypeLink {
    Owned(PayloadType),
    Index(usize),
}
enum TypeShape {
    Scalar(ScalarKind),
    Text,
    Bytes,
    BufferI64,
    Record(Vec<TypeLink>),
    Variant(Vec<Vec<TypeLink>>),
    Shared {
        family: Family,
        strength: Strength,
        payload: Option<TypeLink>,
    },
}
impl TypeShape {
    fn pop_child(&mut self) -> Option<PayloadType> {
        loop {
            let link = match self {
                Self::Record(fields) => fields.pop(),
                Self::Variant(alternatives) => loop {
                    let fields = alternatives.last_mut()?;
                    if let Some(child) = fields.pop() {
                        break Some(child);
                    }
                    alternatives.pop();
                },
                Self::Shared { payload, .. } => payload.take(),
                _ => None,
            }?;
            if let TypeLink::Owned(child) = link {
                return Some(child);
            }
        }
    }
    fn kind(&self) -> PayloadKind {
        match self {
            Self::Scalar(kind) => PayloadKind::Scalar(*kind),
            Self::Text => PayloadKind::Text,
            Self::Bytes => PayloadKind::Bytes,
            Self::BufferI64 => PayloadKind::BufferI64,
            Self::Record(_) => PayloadKind::Record,
            Self::Variant(_) => PayloadKind::Variant,
            Self::Shared {
                family, strength, ..
            } => PayloadKind::Shared(*family, *strength),
        }
    }
}
impl TypeArena {
    fn node(&self, index: usize) -> &TypeNode {
        if index == 0 {
            &self.first
        } else {
            &self.rest[index - 1]
        }
    }
    fn pop_child(&mut self) -> Option<PayloadType> {
        while let Some(node) = self.rest.last_mut() {
            if let Some(child) = node.shape.pop_child() {
                return Some(child);
            }
            self.rest.pop();
        }
        self.first.shape.pop_child()
    }
    fn get(owner: &host::AtomicShared<Self>, index: usize) -> PayloadTypeRef<'_> {
        let node = owner.payload().node(index);
        match node.shape.kind() {
            PayloadKind::Scalar(kind) => PayloadTypeRef(TypeRef::Scalar(kind)),
            PayloadKind::Text => PayloadTypeRef(TypeRef::Text),
            PayloadKind::Bytes => PayloadTypeRef(TypeRef::Bytes),
            PayloadKind::BufferI64 => PayloadTypeRef(TypeRef::BufferI64),
            _ => PayloadTypeRef::constructed(owner, index),
        }
    }
}

/// A borrowed schema identity. Queries and equality never allocate or retain.
#[derive(Clone, Copy)]
pub struct PayloadTypeRef<'a>(TypeRef<'a>);
#[derive(Clone, Copy)]
enum TypeRef<'a> {
    Scalar(ScalarKind),
    Text,
    Bytes,
    BufferI64,
    Constructed {
        arena: &'a host::AtomicShared<TypeArena>,
        index: usize,
    },
}
impl<'a> PayloadTypeRef<'a> {
    fn constructed(arena: &'a host::AtomicShared<TypeArena>, index: usize) -> Self {
        Self(TypeRef::Constructed { arena, index })
    }
    pub fn to_owned(self) -> PayloadType {
        let identity = match self.0 {
            TypeRef::Scalar(kind) => Identity::Scalar(kind),
            TypeRef::Text => Identity::Text,
            TypeRef::Bytes => Identity::Bytes,
            TypeRef::BufferI64 => Identity::BufferI64,
            TypeRef::Constructed { arena, index } => Identity::Constructed {
                arena: Some(arena.retain()),
                index,
            },
        };
        PayloadType { identity }
    }
    fn node(self) -> Option<(&'a host::AtomicShared<TypeArena>, &'a TypeNode)> {
        match self.0 {
            TypeRef::Constructed { arena, index } => Some((arena, arena.payload().node(index))),
            _ => None,
        }
    }
    fn stats(self) -> TypeStats {
        self.node().map_or(
            TypeStats {
                nodes: 1,
                transferable: true,
            },
            |(_, node)| node.stats,
        )
    }
    pub fn kind(self) -> PayloadKind {
        match self.0 {
            TypeRef::Scalar(kind) => PayloadKind::Scalar(kind),
            TypeRef::Text => PayloadKind::Text,
            TypeRef::Bytes => PayloadKind::Bytes,
            TypeRef::BufferI64 => PayloadKind::BufferI64,
            TypeRef::Constructed { .. } => self.node().unwrap().1.shape.kind(),
        }
    }
    pub fn is_transferable(self) -> bool {
        self.stats().transferable
    }
    pub fn logical_nodes(self) -> usize {
        self.stats().nodes
    }
    pub fn field_types(self, variant: Option<usize>) -> Option<FieldTypes<'a>> {
        let (arena, node) = self.node()?;
        let links = match &node.shape {
            TypeShape::Record(fields) if variant.is_none() => fields.as_slice(),
            TypeShape::Variant(alternatives) => alternatives.get(variant?)?.as_slice(),
            _ => return None,
        };
        Some(FieldTypes { arena, links })
    }
    pub fn shared_payload_type(self) -> Option<Self> {
        let (arena, node) = self.node()?;
        match &node.shape {
            TypeShape::Shared {
                payload: Some(link),
                ..
            } => Some(link.view(arena)),
            _ => None,
        }
    }
}
impl TypeLink {
    fn view<'a>(&'a self, arena: &'a host::AtomicShared<TypeArena>) -> PayloadTypeRef<'a> {
        match self {
            Self::Owned(ty) => ty.as_ref(),
            Self::Index(index) => TypeArena::get(arena, *index),
        }
    }
}
impl PartialEq for PayloadTypeRef<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self.0, other.0) {
            (TypeRef::Scalar(a), TypeRef::Scalar(b)) => a == b,
            (TypeRef::Text, TypeRef::Text)
            | (TypeRef::Bytes, TypeRef::Bytes)
            | (TypeRef::BufferI64, TypeRef::BufferI64) => true,
            (
                TypeRef::Constructed {
                    arena: a,
                    index: ai,
                },
                TypeRef::Constructed {
                    arena: b,
                    index: bi,
                },
            ) => ai == bi && std::ptr::eq(a.payload(), b.payload()),
            _ => false,
        }
    }
}
impl Eq for PayloadTypeRef<'_> {}
impl fmt::Debug for PayloadTypeRef<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PayloadTypeRef")
            .field("kind", &self.kind())
            .field("nodes", &self.logical_nodes())
            .finish()
    }
}

/// Borrowed ordered fields for a record or one variant alternative.
#[derive(Clone, Copy)]
pub struct FieldTypes<'a> {
    arena: &'a host::AtomicShared<TypeArena>,
    links: &'a [TypeLink],
}
impl<'a> FieldTypes<'a> {
    pub fn len(self) -> usize {
        self.links.len()
    }
    pub fn is_empty(self) -> bool {
        self.links.is_empty()
    }
    pub fn get(self, index: usize) -> Option<PayloadTypeRef<'a>> {
        self.links.get(index).map(|link| link.view(self.arena))
    }
    pub fn iter(self) -> impl ExactSizeIterator<Item = PayloadTypeRef<'a>> {
        self.links.iter().map(move |link| link.view(self.arena))
    }
}

impl Clone for PayloadType {
    fn clone(&self) -> Self {
        self.as_ref().to_owned()
    }
}
impl PartialEq for PayloadType {
    fn eq(&self, other: &Self) -> bool {
        self.as_ref() == other.as_ref()
    }
}
impl Eq for PayloadType {}
impl fmt::Debug for PayloadType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PayloadType")
            .field("kind", &self.kind())
            .field("nodes", &self.logical_nodes())
            .finish()
    }
}
impl PayloadType {
    pub fn scalar(kind: ScalarKind) -> Self {
        Self {
            identity: Identity::Scalar(kind),
        }
    }
    pub fn text() -> Self {
        Self {
            identity: Identity::Text,
        }
    }
    pub fn bytes() -> Self {
        Self {
            identity: Identity::Bytes,
        }
    }
    pub fn buffer_i64() -> Self {
        Self {
            identity: Identity::BufferI64,
        }
    }
    pub fn as_ref(&self) -> PayloadTypeRef<'_> {
        match &self.identity {
            Identity::Scalar(kind) => PayloadTypeRef(TypeRef::Scalar(*kind)),
            Identity::Text => PayloadTypeRef(TypeRef::Text),
            Identity::Bytes => PayloadTypeRef(TypeRef::Bytes),
            Identity::BufferI64 => PayloadTypeRef(TypeRef::BufferI64),
            Identity::Constructed { arena, index } => {
                PayloadTypeRef::constructed(arena.as_ref().unwrap(), *index)
            }
        }
    }
    pub fn kind(&self) -> PayloadKind {
        self.as_ref().kind()
    }
    pub fn is_transferable(&self) -> bool {
        self.as_ref().is_transferable()
    }
    pub fn logical_nodes(&self) -> usize {
        self.as_ref().logical_nodes()
    }
    pub fn field_types(&self, variant: Option<usize>) -> Option<FieldTypes<'_>> {
        self.as_ref().field_types(variant)
    }
    pub fn shared_payload_type(&self) -> Option<PayloadTypeRef<'_>> {
        self.as_ref().shared_payload_type()
    }

    pub fn record(fields: &[Self], limits: Limits) -> Result<Self, Error> {
        check_type_work(fields.len(), size_of::<TypeLink>(), limits)?;
        let stats = type_stats(fields.iter(), limits)?;
        let mut owned = Vec::new();
        owned
            .try_reserve_exact(fields.len())
            .map_err(|_| Error::Allocation)?;
        owned.extend(fields.iter().map(|ty| TypeLink::Owned(ty.clone())));
        Self::construct(TypeShape::Record(owned), stats, limits)
    }
    pub fn variant(alternatives: &[Vec<Self>], limits: Limits) -> Result<Self, Error> {
        if alternatives.is_empty() {
            return Err(Error::InvalidVariant);
        }
        check_type_work(alternatives.len(), size_of::<Vec<TypeLink>>(), limits)?;
        let mut slots = alternatives.len();
        let mut bytes = checked_mul(alternatives.len(), size_of::<Vec<TypeLink>>())?;
        for fields in alternatives {
            slots = checked_add(slots, fields.len())?;
            bytes = checked_add(bytes, checked_mul(fields.len(), size_of::<TypeLink>())?)?;
            check_type_work(slots, 0, limits)?;
            check_bytes(
                checked_add(bytes, host::AtomicShared::<TypeArena>::allocation_size())?,
                limits,
            )?;
        }
        let mut stats = type_stats(alternatives.iter().flat_map(|fields| fields.iter()), limits)?;
        stats.nodes = checked_add(stats.nodes, alternatives.len())?;
        check_type_nodes(stats.nodes, limits)?;
        let mut owned = Vec::new();
        owned
            .try_reserve_exact(alternatives.len())
            .map_err(|_| Error::Allocation)?;
        for fields in alternatives {
            let mut copy = Vec::new();
            copy.try_reserve_exact(fields.len())
                .map_err(|_| Error::Allocation)?;
            copy.extend(fields.iter().map(|ty| TypeLink::Owned(ty.clone())));
            owned.push(copy);
        }
        Self::construct(TypeShape::Variant(owned), stats, limits)
    }
    pub fn shared(
        family: Family,
        strength: Strength,
        payload: &Self,
        limits: Limits,
    ) -> Result<Self, Error> {
        check_type_work(0, 0, limits)?;
        let mut stats = type_stats(std::iter::once(payload), limits)?;
        stats.transferable &= family == Family::Atomic;
        Self::construct(
            TypeShape::Shared {
                family,
                strength,
                payload: Some(TypeLink::Owned(payload.clone())),
            },
            stats,
            limits,
        )
    }
    fn construct(shape: TypeShape, stats: TypeStats, limits: Limits) -> Result<Self, Error> {
        check_bytes(host::AtomicShared::<TypeArena>::allocation_size(), limits)?;
        let arena = TypeArena {
            first: TypeNode { shape, stats },
            rest: Vec::new(),
            parent: None,
        };
        let arena = host::AtomicShared::try_new(arena).map_err(|_| Error::Allocation)?;
        Ok(Self {
            identity: Identity::Constructed {
                arena: Some(arena),
                index: 0,
            },
        })
    }
    fn retire(mut self) -> Option<host::AtomicRetired<TypeArena>> {
        match &mut self.identity {
            Identity::Constructed { arena, .. } => arena.take().unwrap().retire(),
            _ => None,
        }
    }
}
impl Drop for PayloadType {
    fn drop(&mut self) {
        let Identity::Constructed { arena, .. } = &mut self.identity else {
            return;
        };
        let Some(owner) = arena.take() else {
            return;
        };
        let Some(mut current) = owner.retire() else {
            return;
        };
        loop {
            if let Some(child) = current.payload_mut().pop_child() {
                if let Some(mut next) = child.retire() {
                    next.payload_mut().parent = Some(current);
                    current = next;
                }
            } else {
                let parent = current.payload_mut().parent.take();
                drop(current);
                match parent {
                    Some(next) => current = next,
                    None => break,
                }
            }
        }
    }
}

/// Flat schema input. References are invocation-local indices, never source identity.
#[derive(Debug)]
pub enum SchemaDefinition {
    Scalar(ScalarKind),
    Text,
    Bytes,
    BufferI64,
    Record(Vec<usize>),
    Variant(Vec<Vec<usize>>),
    Shared {
        family: Family,
        strength: Strength,
        payload: usize,
    },
}
impl SchemaDefinition {
    fn edges(&self) -> impl Iterator<Item = usize> + '_ {
        let (fields, variants, payload): (&[usize], &[Vec<usize>], Option<usize>) = match self {
            Self::Record(fields) => (fields, &[], None),
            Self::Variant(variants) => (&[], variants, None),
            Self::Shared { payload, .. } => (&[], &[], Some(*payload)),
            _ => (&[], &[], None),
        };
        fields
            .iter()
            .copied()
            .chain(variants.iter().flatten().copied())
            .chain(payload)
    }
}

/// Bounded graph admission; defaults match validated compiler descriptor scales.
#[derive(Clone, Copy, Debug)]
pub struct SchemaLimits {
    pub max_nodes: usize,
    pub max_edges: usize,
    pub max_bytes: usize,
    pub max_work: usize,
}
impl Default for SchemaLimits {
    fn default() -> Self {
        Self {
            max_nodes: 4096,
            max_edges: 65_536,
            max_bytes: 1_048_576,
            max_work: 1_000_000,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchemaError {
    Nodes,
    Edges,
    Bytes,
    Work,
    Overflow,
    Allocation,
    InvalidReference,
    EmptyVariant,
}

/// One retained generative arena. Semantic cycles contain no owning metadata links.
pub struct PayloadSchema {
    owner: host::AtomicShared<TypeArena>,
    len: usize,
}
impl PayloadSchema {
    pub fn get(&self, index: usize) -> Option<PayloadTypeRef<'_>> {
        (index < self.len).then(|| TypeArena::get(&self.owner, index))
    }
    pub fn new(
        definitions: Vec<SchemaDefinition>,
        limits: SchemaLimits,
    ) -> Result<Self, SchemaError> {
        let count = definitions.len();
        if count == 0 || count > limits.max_nodes || count > Limits::default().max_type_nodes {
            return Err(SchemaError::Nodes);
        }
        let mut slots = count;
        if slots > limits.max_work / 8 {
            return Err(SchemaError::Work);
        }
        let mut edges = 0usize;
        let mut arms = 0usize;
        let mut input_bytes = definitions
            .capacity()
            .checked_mul(size_of::<SchemaDefinition>())
            .ok_or(SchemaError::Overflow)?;
        if input_bytes > limits.max_bytes {
            return Err(SchemaError::Bytes);
        }
        for definition in &definitions {
            if let SchemaDefinition::Variant(variants) = definition {
                if variants.is_empty() {
                    return Err(SchemaError::EmptyVariant);
                }
                arms = arms
                    .checked_add(variants.len())
                    .ok_or(SchemaError::Overflow)?;
                if arms.checked_add(edges).ok_or(SchemaError::Overflow)? > limits.max_edges {
                    return Err(SchemaError::Edges);
                }
                slots = count
                    .checked_add(edges)
                    .and_then(|n| n.checked_add(arms))
                    .ok_or(SchemaError::Overflow)?;
                if slots > limits.max_work / 8 {
                    return Err(SchemaError::Work);
                }
            }
            let mut charge = |count: usize, size: usize| -> Result<(), SchemaError> {
                input_bytes = count
                    .checked_mul(size)
                    .and_then(|n| input_bytes.checked_add(n))
                    .ok_or(SchemaError::Overflow)?;
                if input_bytes > limits.max_bytes {
                    return Err(SchemaError::Bytes);
                }
                Ok(())
            };
            match definition {
                SchemaDefinition::Record(fields) => charge(fields.capacity(), size_of::<usize>())?,
                SchemaDefinition::Variant(variants) => {
                    charge(variants.capacity(), size_of::<Vec<usize>>())?;
                    for fields in variants {
                        charge(fields.capacity(), size_of::<usize>())?;
                    }
                }
                _ => {}
            }
            for child in definition.edges() {
                edges = edges.checked_add(1).ok_or(SchemaError::Overflow)?;
                if edges.checked_add(arms).ok_or(SchemaError::Overflow)? > limits.max_edges {
                    return Err(SchemaError::Edges);
                }
                slots = slots.checked_add(1).ok_or(SchemaError::Overflow)?;
                if slots > limits.max_work / 8 {
                    return Err(SchemaError::Work);
                }
                if child >= count {
                    return Err(SchemaError::InvalidReference);
                }
            }
        }
        // Includes both input and output shapes and every temporary reverse-link slot.
        if slots > Limits::default().max_type_nodes {
            return Err(SchemaError::Nodes);
        }
        let bytes = count
            .checked_mul(size_of::<TypeNode>() + 5 * size_of::<usize>() + size_of::<bool>())
            .and_then(|n| {
                edges
                    .checked_mul(size_of::<TypeLink>() + 2 * size_of::<usize>())
                    .and_then(|e| n.checked_add(e))
            })
            .and_then(|n| {
                arms.checked_mul(size_of::<Vec<TypeLink>>())
                    .and_then(|a| n.checked_add(a))
            })
            .and_then(|n| n.checked_add(input_bytes))
            .and_then(|n| n.checked_add(host::AtomicShared::<TypeArena>::allocation_size()))
            .ok_or(SchemaError::Overflow)?;
        if bytes > limits.max_bytes {
            return Err(SchemaError::Bytes);
        }
        let work = slots.checked_mul(8).ok_or(SchemaError::Overflow)?;
        if work > limits.max_work {
            return Err(SchemaError::Work);
        }
        fn filled<T: Clone>(count: usize, value: T) -> Result<Vec<T>, SchemaError> {
            let mut values = Vec::new();
            values
                .try_reserve_exact(count)
                .map_err(|_| SchemaError::Allocation)?;
            values.resize(count, value);
            Ok(values)
        }
        let mut heads = filled(count, usize::MAX)?;
        let mut reverse = Vec::new();
        reverse
            .try_reserve_exact(edges)
            .map_err(|_| SchemaError::Allocation)?;
        let mut transfer = filled(count, true)?;
        let mut queue = Vec::new();
        queue
            .try_reserve_exact(count)
            .map_err(|_| SchemaError::Allocation)?;
        for (parent, definition) in definitions.iter().enumerate() {
            if matches!(
                definition,
                SchemaDefinition::Shared {
                    family: Family::Local,
                    ..
                }
            ) {
                transfer[parent] = false;
                queue.push(parent);
            }
            for child in definition.edges() {
                reverse.push((parent, heads[child]));
                heads[child] = reverse.len() - 1;
            }
        }
        let mut cursor = 0;
        while cursor < queue.len() {
            let mut edge = heads[queue[cursor]];
            cursor += 1;
            while edge != usize::MAX {
                let (parent, next) = reverse[edge];
                if transfer[parent] {
                    transfer[parent] = false;
                    queue.push(parent);
                }
                edge = next;
            }
        }
        let mut first = None;
        let mut nodes = Vec::new();
        nodes
            .try_reserve_exact(count - 1)
            .map_err(|_| SchemaError::Allocation)?;
        for (index, definition) in definitions.into_iter().enumerate() {
            fn links(fields: Vec<usize>) -> Result<Vec<TypeLink>, SchemaError> {
                let mut links = Vec::new();
                links
                    .try_reserve_exact(fields.len())
                    .map_err(|_| SchemaError::Allocation)?;
                links.extend(fields.into_iter().map(TypeLink::Index));
                Ok(links)
            }
            let shape = match definition {
                SchemaDefinition::Scalar(kind) => TypeShape::Scalar(kind),
                SchemaDefinition::Text => TypeShape::Text,
                SchemaDefinition::Bytes => TypeShape::Bytes,
                SchemaDefinition::BufferI64 => TypeShape::BufferI64,
                SchemaDefinition::Record(fields) => TypeShape::Record(links(fields)?),
                SchemaDefinition::Variant(variants) => {
                    let mut alternatives = Vec::new();
                    alternatives
                        .try_reserve_exact(variants.len())
                        .map_err(|_| SchemaError::Allocation)?;
                    for fields in variants {
                        alternatives.push(links(fields)?);
                    }
                    TypeShape::Variant(alternatives)
                }
                SchemaDefinition::Shared {
                    family,
                    strength,
                    payload,
                } => TypeShape::Shared {
                    family,
                    strength,
                    payload: Some(TypeLink::Index(payload)),
                },
            };
            let node = TypeNode {
                shape,
                stats: TypeStats {
                    nodes: slots,
                    transferable: transfer[index],
                },
            };
            if index == 0 {
                first = Some(node);
            } else {
                nodes.push(node);
            }
        }
        let arena = TypeArena {
            first: first.unwrap(),
            rest: nodes,
            parent: None,
        };
        let owner = host::AtomicShared::try_new(arena).map_err(|_| SchemaError::Allocation)?;
        Ok(Self { owner, len: count })
    }
}
