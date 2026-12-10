//! Bounded first-order stack rows. Variables never reach executable KIR.
use crate::{
    ast::{ControlRef, InterfaceSort, Type},
    source::{Diagnostic, Limits, Span},
};
use std::collections::BTreeMap;

/// Minted by the declaration resolver, independent of parameter spelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct BinderId {
    pub(crate) declaration: u32,
    pub(crate) ordinal: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Ty(u64);
impl Ty {
    // The low-word high bit separates controls from every data arena index.
    const CONTROL_BIT: usize = 1 << 31;

    fn control(index: usize, owner: u64) -> Self {
        Self::new(index | Self::CONTROL_BIT, owner)
    }
    fn is_control(self) -> bool {
        self.index() & Self::CONTROL_BIT != 0
    }
    fn new(index: usize, owner: u64) -> Self {
        Self((owner << 32) | index as u64)
    }
    fn index(self) -> usize {
        (self.0 & 0xffff_ffff) as usize
    }
    fn owner(self) -> u64 {
        self.0 >> 32
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Row(usize);

pub(crate) struct NodeRowCapture {
    owner: u64,
    depth: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowStep {
    Empty,
    Open { identity: Row, dead: bool },
    Push { prefix: Row, sort: Ty },
}

/// Immutable original inference facts. These are types, never resource owners.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FrozenSort {
    Ground(Type),
    Rigid {
        binder: BinderId,
        bounds: crate::ast::CapabilitySet,
        domain: u8,
    },
    Application {
        constructor: usize,
        arguments: Vec<usize>,
    },
    Control {
        head: Option<SymbolicControlHead>,
        reference: Option<ControlRef>,
        arguments: Vec<usize>,
    },
    Variable {
        domain: u8,
        nominal: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FrozenTypeFact {
    identity: Ty,
    kind: FrozenSort,
    capabilities: crate::ast::CapabilitySet,
}
impl FrozenTypeFact {
    pub(crate) fn identity(&self) -> Ty {
        self.identity
    }
    pub(crate) fn kind(&self) -> &FrozenSort {
        &self.kind
    }
    pub(crate) fn capabilities(&self) -> crate::ast::CapabilitySet {
        self.capabilities
    }
}
/// Ordered binder substitution shared by every cached frozen import scope.
type FrozenBinders = std::rc::Rc<Vec<(BinderId, Ty)>>;

/// Identity of an authenticated canonical substitution in its importing solver.
/// Only the original frozen graph and the existing import-scope issuer mint it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FrozenSubstitution {
    original_owner: u64,
    target_owner: u64,
    scope: usize,
}

/// Checked source-type import, not permission to identify distinct source
/// variables that happen to share a target-solver alias or scalar domain.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FrozenSortImport {
    source_index: usize,
    source_identity: Ty,
    substitution: FrozenSubstitution,
    imported: Ty,
}
impl FrozenSortImport {
    pub(crate) fn source_index(&self) -> usize {
        self.source_index
    }
    #[cfg(test)]
    pub(crate) fn source_identity(&self) -> Ty {
        self.source_identity
    }
    pub(crate) fn sort(&self) -> Ty {
        self.imported
    }
    pub(crate) fn substitution_token(&self) -> &FrozenSubstitution {
        &self.substitution
    }
    pub(crate) fn same_source_sort(&self, other: &Self) -> bool {
        self.substitution == other.substitution && self.source_identity == other.source_identity
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CpuFrozenTypeProjection {
    RecordField(usize),
    ControlArgument(usize),
    /// Ordered input slot of the exact worker instantiated by this Task-family control.
    WorkerInput(usize),
    /// Ordered output slot of the exact worker instantiated by this Task-family control.
    WorkerOutput(usize),
    SharedPayload(crate::type_context::SharedHandleFamily),
}

/// One original worker declaration instantiated with solved arguments.
#[derive(Clone, Debug)]
struct SolverWorkerInterface {
    declaration: u32,
    arguments: Vec<Ty>,
    inputs: Vec<Ty>,
    outputs: Vec<Ty>,
}

/// An original type occurrence and checked projection, not an owning binding.
#[derive(Clone)]
pub(crate) struct CpuSymbolicBottomTypeBinding {
    rows: std::sync::Arc<FrozenRows>,
    root: FrozenSortImport,
    projection: std::rc::Rc<[CpuFrozenTypeProjection]>,
    projected: Ty,
    copy: bool,
}

impl std::fmt::Debug for CpuSymbolicBottomTypeBinding {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("CpuSymbolicBottomTypeBinding")
            .field("original_sort", &self.root.source_index())
            .field("substitution", self.root.substitution_token())
            .field("projection", &self.projection)
            .field("copy", &self.copy)
            .finish()
    }
}

impl PartialEq for CpuSymbolicBottomTypeBinding {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.rows, &other.rows)
            && self.root.source_index() == other.root.source_index()
            && self.root.same_source_sort(&other.root)
            && self.projection == other.projection
            && self.projected == other.projected
            && self.copy == other.copy
    }
}
impl Eq for CpuSymbolicBottomTypeBinding {}

impl CpuSymbolicBottomTypeBinding {
    pub(crate) fn original(&self) -> &FrozenSortImport {
        &self.root
    }
    pub(crate) fn rows(&self) -> &std::sync::Arc<FrozenRows> {
        &self.rows
    }
    pub(crate) fn projection(&self) -> &[CpuFrozenTypeProjection] {
        &self.projection
    }
    pub(crate) fn sort(&self) -> Ty {
        self.projected
    }
    pub(crate) fn proves_copy(&self) -> bool {
        self.copy
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrozenRow {
    Empty,
    Open { identity: Row, dead: bool },
    Push { prefix: usize, sort: usize },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FrozenRows {
    owner: u64,
    catalogue_origin: Option<usize>,
    context: crate::type_context::TypeContext,
    binder_bounds: BTreeMap<BinderId, crate::ast::CapabilitySet>,
    rows: Vec<FrozenRow>,
    sorts: Vec<FrozenTypeFact>,
    row_roots: Vec<usize>,
    sort_roots: Vec<usize>,
}
impl FrozenRows {
    /// Namespace for descriptive type symbols, never executable authority.
    pub(crate) fn cpu_solver_namespace(&self) -> u64 {
        self.owner
    }
    pub(crate) fn rows(&self) -> &[FrozenRow] {
        &self.rows
    }
    pub(crate) fn sorts(&self) -> &[FrozenTypeFact] {
        &self.sorts
    }
    pub(crate) fn row_roots(&self) -> &[usize] {
        &self.row_roots
    }
    pub(crate) fn sort_roots(&self) -> &[usize] {
        &self.sort_roots
    }
    pub(crate) fn binder_bounds(&self) -> &BTreeMap<BinderId, crate::ast::CapabilitySet> {
        &self.binder_bounds
    }
    pub(crate) fn matches_source_context(&self, source: &crate::ast::SourceProgram) -> bool {
        self.context.matches_raw_table(&source.types)
            && self
                .catalogue_origin
                .map_or(source.constructors.declarations.is_empty(), |origin| {
                    origin == &source.constructors as *const crate::constructors::Catalogue as usize
                })
    }

    fn validate_acyclic(
        &self,
        budget: &mut crate::ownership::CursorBudget,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let count = self
            .rows
            .len()
            .checked_add(self.sorts.len())
            .ok_or_else(|| Diagnostic::new("I900", "frozen graph node count overflow", span))?;
        budget
            .charge_metadata(count, count.saturating_mul(2), count.saturating_mul(24))
            .map_err(|cause| Diagnostic::new(cause.code, cause.message, span))?;
        let mut state = Vec::new();
        state
            .try_reserve_exact(count)
            .map_err(|_| Diagnostic::new("I900", "frozen graph audit allocation failed", span))?;
        state.resize(count, 0u8);
        let mut pending = Vec::new();
        for start in 0..count {
            if state[start] == 2 {
                continue;
            }
            pending.try_reserve(1).map_err(|_| {
                Diagnostic::new(
                    "I900",
                    "frozen graph audit frontier allocation failed",
                    span,
                )
            })?;
            pending.push((start, false));
            while let Some((node, expanded)) = pending.pop() {
                budget
                    .charge_metadata(1, 0, 0)
                    .map_err(|cause| Diagnostic::new(cause.code, cause.message, span))?;
                if expanded {
                    state[node] = 2;
                    continue;
                }
                if state[node] == 2 {
                    continue;
                }
                if state[node] == 1 {
                    return Err(Diagnostic::new(
                        "G001",
                        "frozen source type or row graph contains a cycle",
                        span,
                    ));
                }
                state[node] = 1;
                let arguments = if node >= self.rows.len() {
                    match &self.sorts[node - self.rows.len()].kind {
                        FrozenSort::Application { arguments, .. }
                        | FrozenSort::Control { arguments, .. } => arguments.as_slice(),
                        _ => &[],
                    }
                } else {
                    &[]
                };
                let edges = if matches!(self.rows.get(node), Some(FrozenRow::Push { .. })) {
                    2
                } else {
                    arguments.len()
                };
                budget
                    .charge_metadata(
                        edges.saturating_add(1),
                        edges.saturating_add(1),
                        edges
                            .saturating_add(1)
                            .saturating_mul(std::mem::size_of::<(usize, bool)>()),
                    )
                    .map_err(|cause| Diagnostic::new(cause.code, cause.message, span))?;
                pending.try_reserve(edges.saturating_add(1)).map_err(|_| {
                    Diagnostic::new(
                        "I900",
                        "frozen graph audit frontier allocation failed",
                        span,
                    )
                })?;
                pending.push((node, true));
                if let Some(FrozenRow::Push { prefix, sort }) = self.rows.get(node) {
                    if *prefix >= self.rows.len() || *sort >= self.sorts.len() {
                        return Err(Diagnostic::new(
                            "G001",
                            "frozen row edge is outside source graph",
                            span,
                        ));
                    }
                    pending.push((self.rows.len() + *sort, false));
                    pending.push((*prefix, false));
                } else {
                    for argument in arguments.iter().rev() {
                        if *argument >= self.sorts.len() {
                            return Err(Diagnostic::new(
                                "G001",
                                "frozen sort edge is outside source graph",
                                span,
                            ));
                        }
                        pending.push((self.rows.len() + *argument, false));
                    }
                }
            }
        }
        Ok(())
    }

    /// Compare two solver arenas only through the same original catalogue,
    /// rigid declarations and complete structural headers. Flexible variables
    /// retain exact solver identity; equal finite domains are not equality.
    #[cfg(test)]
    pub(crate) fn sorts_equal(
        &self,
        left: usize,
        other: &Self,
        right: usize,
        budget: &mut crate::ownership::CursorBudget,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        budget
            .charge_metadata(self.context.len().saturating_add(other.context.len()), 0, 0)
            .map_err(|cause| Diagnostic::new(cause.code, cause.message, span))?;
        if self.catalogue_origin != other.catalogue_origin
            || !self.context.same_raw_table(&other.context)
        {
            return Ok(false);
        }
        let mut pending = Vec::new();
        pending.try_reserve(1).map_err(|_| {
            Diagnostic::new("I900", "frozen sort comparison allocation failed", span)
        })?;
        pending.push((left, right));
        let mut seen = std::collections::BTreeSet::new();
        while let Some((left, right)) = pending.pop() {
            budget
                .charge_metadata(1, 1, 96)
                .map_err(|cause| Diagnostic::new(cause.code, cause.message, span))?;
            if !seen.insert((left, right)) {
                continue;
            }
            let left = self.sorts.get(left).ok_or_else(|| {
                Diagnostic::new("G001", "frozen left sort is outside source graph", span)
            })?;
            let right = other.sorts.get(right).ok_or_else(|| {
                Diagnostic::new("G001", "frozen right sort is outside source graph", span)
            })?;
            let children = match (&left.kind, &right.kind) {
                (FrozenSort::Ground(left), FrozenSort::Ground(right)) if left == right => None,
                (
                    FrozenSort::Rigid {
                        binder: a,
                        bounds: ab,
                        domain: ad,
                    },
                    FrozenSort::Rigid {
                        binder: b,
                        bounds: bb,
                        domain: bd,
                    },
                ) if a == b && ab == bb && ad == bd => None,
                (
                    FrozenSort::Variable {
                        domain: a,
                        nominal: an,
                    },
                    FrozenSort::Variable {
                        domain: b,
                        nominal: bn,
                    },
                ) if self.owner == other.owner
                    && left.identity == right.identity
                    && a == b
                    && an == bn =>
                {
                    None
                }
                (
                    FrozenSort::Application {
                        constructor: a,
                        arguments: aa,
                    },
                    FrozenSort::Application {
                        constructor: b,
                        arguments: ba,
                    },
                ) if a == b => Some((aa, ba)),
                (
                    FrozenSort::Control {
                        head: a,
                        reference: ar,
                        arguments: aa,
                    },
                    FrozenSort::Control {
                        head: b,
                        reference: br,
                        arguments: ba,
                    },
                ) if a == b && ar == br => Some((aa, ba)),
                _ => return Ok(false),
            };
            if let Some((left, right)) = children {
                if left.len() != right.len() {
                    return Ok(false);
                }
                budget
                    .charge_metadata(left.len(), left.len(), left.len().saturating_mul(16))
                    .map_err(|cause| Diagnostic::new(cause.code, cause.message, span))?;
                pending.try_reserve(left.len()).map_err(|_| {
                    Diagnostic::new(
                        "I900",
                        "frozen sort comparison frontier allocation failed",
                        span,
                    )
                })?;
                pending.extend(left.iter().copied().zip(right.iter().copied()));
            }
        }
        Ok(true)
    }
}

/// Declaration ordinals and control arities are authenticated by the source checker.
/// These heads alone establish no capability or execution authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum SymbolicControlHead {
    Task { declaration: u32 },
    TaskSpawn { declaration: u32 },
    TaskOutcome { declaration: u32 },
    Sender,
    Receiver,
    ChannelSend,
    ChannelReceive,
    TaskError,
}

enum ControlNode {
    Raw(ControlRef),
    Symbolic {
        head: SymbolicControlHead,
        arguments: Vec<Ty>,
        reference: Option<ControlRef>,
    },
}

impl ControlNode {
    fn reference(&self) -> Option<ControlRef> {
        match self {
            Self::Raw(reference) => Some(*reference),
            Self::Symbolic { reference, .. } => *reference,
        }
    }

    fn parts(&self) -> Option<(SymbolicControlHead, &[Ty])> {
        match self {
            Self::Raw(_) => None,
            Self::Symbolic {
                head, arguments, ..
            } => Some((*head, arguments)),
        }
    }

    fn arguments(&self) -> &[Ty] {
        match self {
            Self::Raw(_) => &[],
            Self::Symbolic { arguments, .. } => arguments,
        }
    }
}

#[cfg(test)]
mod rigid_tests {
    use super::*;
    #[test]
    fn primitive_capability_domains_preserve_the_legacy_masks() {
        use crate::ast::TypeConstraint;
        assert_eq!(SCALAR, 0b01_1111);
        assert_eq!(NUMERIC, 0b01_1011);
        assert_eq!(INTEGER, 0b00_0011);
        for (constraint, expected) in [
            (TypeConstraint::Copy, SCALAR),
            (TypeConstraint::Numeric, NUMERIC),
            (TypeConstraint::Integer, INTEGER),
        ] {
            assert_eq!(primitive_domain(constraint), expected);
            for (index, ty) in TYPES.iter().enumerate() {
                let caps = crate::type_context::primitive_capabilities(*ty);
                let admitted = match constraint {
                    TypeConstraint::Copy => caps.copy,
                    TypeConstraint::Numeric => caps.numeric,
                    TypeConstraint::Integer => caps.integer,
                    TypeConstraint::Transfer => caps.transfer,
                    TypeConstraint::Share => caps.share,
                };
                assert_eq!(expected & (1 << index) != 0, admitted);
            }
        }
    }
    #[test]
    fn rigid_binders_do_not_unify_from_overlapping_capability_domains() {
        let mut solver = Solver::new(&Limits::default());
        let span = Span::new(7, 11);
        let first = BinderId {
            declaration: 1,
            ordinal: 0,
        };
        let t = solver.rigid(first, NUMERIC, span).unwrap();
        let u = solver
            .rigid(
                BinderId {
                    declaration: 1,
                    ordinal: 1,
                },
                NUMERIC,
                span,
            )
            .unwrap();
        let other_t = solver
            .rigid(
                BinderId {
                    declaration: 2,
                    ordinal: 0,
                },
                NUMERIC,
                span,
            )
            .unwrap();
        assert_eq!(t, solver.rigid(first, NUMERIC, span).unwrap());
        for other in [u, other_t, solver.concrete(Type::I64, span).unwrap()] {
            assert_eq!(solver.unify_type(t, other, span).unwrap_err().code, "G002");
        }
        solver
            .require(t, NUMERIC, "numeric required", span)
            .unwrap();
        assert_eq!(solver.resolve(t, span).unwrap_err().code, "G003");
    }
    #[test]
    fn rigid_bounds_are_proved_without_narrowing_or_sample_instantiation() {
        let mut solver = Solver::new(&Limits::default());
        let span = Span::default();
        let t = solver
            .rigid(
                BinderId {
                    declaration: 0,
                    ordinal: 0,
                },
                SCALAR,
                span,
            )
            .unwrap();
        assert_eq!(
            solver
                .require(t, NUMERIC, "numeric required", span)
                .unwrap_err()
                .code,
            "G002"
        );
        let flexible = solver.fresh_type(span, SCALAR).unwrap();
        solver.unify_type(flexible, t, span).unwrap();
        assert_eq!(
            solver
                .require(flexible, INTEGER, "integer required", span)
                .unwrap_err()
                .code,
            "G002"
        );
        let narrowed = solver.fresh_type(span, INTEGER).unwrap();
        assert_eq!(
            solver.unify_type(narrowed, t, span).unwrap_err().code,
            "G002"
        );
        let singleton = solver
            .rigid(
                BinderId {
                    declaration: 0,
                    ordinal: 1,
                },
                1,
                span,
            )
            .unwrap();
        assert_eq!(solver.resolve(singleton, span).unwrap_err().code, "G003");
        assert_eq!(
            solver
                .unify_type(singleton, solver.concrete(Type::I64, span).unwrap(), span)
                .unwrap_err()
                .code,
            "G002"
        );
    }
    #[test]
    fn rigid_interning_rejects_changed_assumptions_and_charges_before_allocation() {
        let mut solver = Solver::new(&Limits {
            max_tokens: 7,
            ..Limits::default()
        });
        let id = BinderId {
            declaration: 0,
            ordinal: 0,
        };
        let t = solver.rigid(id, SCALAR, Span::default()).unwrap();
        assert_eq!(solver.rigid(id, SCALAR, Span::default()).unwrap(), t);
        assert_eq!(
            solver.rigid(id, INTEGER, Span::default()).unwrap_err().code,
            "G001"
        );
        assert_eq!(
            solver
                .rigid(
                    BinderId {
                        declaration: 1,
                        ordinal: 0
                    },
                    SCALAR,
                    Span::default()
                )
                .unwrap_err()
                .code,
            "I900"
        );
        assert_eq!(solver.types.len(), 7);
    }
}
#[derive(Clone, Copy)]
enum RowNode {
    Empty,
    DeadFloor,
    Variable(Option<Row>, u8),
    Push(Row, Ty, Option<usize>),
}
#[derive(Clone)]
struct ApplicationNode {
    constructor: usize,
    arguments: Vec<Ty>,
    copy: bool,
}
struct TypeNode {
    parent: usize,
    domain: u8,
    rigid: Option<BinderId>,
    ground: Option<Type>,
    nominal: bool,
    application: Option<ApplicationNode>,
}
pub(crate) const SCALAR: u8 = primitive_domain(crate::ast::TypeConstraint::Copy);
pub(crate) const NUMERIC: u8 = primitive_domain(crate::ast::TypeConstraint::Numeric);
pub(crate) const INTEGER: u8 = primitive_domain(crate::ast::TypeConstraint::Integer);
const TYPES: [Type; 6] = [
    Type::I64,
    Type::I32,
    Type::Bool,
    Type::F32,
    Type::F64,
    Type::BufferI64,
];

// Closed masks describe primitive overload choices only; exact nominal grounds
// and open Copy predicates are represented separately from those masks.
const fn primitive_domain(constraint: crate::ast::TypeConstraint) -> u8 {
    let mut domain = 0;
    let mut index = 0;
    while index < TYPES.len() {
        let caps = crate::type_context::primitive_capabilities(TYPES[index]);
        let admitted = match constraint {
            crate::ast::TypeConstraint::Copy => caps.copy,
            crate::ast::TypeConstraint::Numeric => caps.numeric,
            crate::ast::TypeConstraint::Integer => caps.integer,
            crate::ast::TypeConstraint::Transfer => caps.transfer,
            crate::ast::TypeConstraint::Share => caps.share,
        };
        if admitted {
            domain |= 1 << index;
        }
        index += 1;
    }
    domain
}

static NEXT_SOLVER_OWNER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Intrinsic application constructors follow the catalogue declarations in this order.
const INTRINSIC_TAGS: [crate::constructors::Intrinsic; 10] = {
    use crate::constructors::Intrinsic;
    [
        Intrinsic::LocalShared,
        Intrinsic::LocalWeak,
        Intrinsic::AtomicShared,
        Intrinsic::AtomicWeak,
        Intrinsic::LocalUpgrade,
        Intrinsic::AtomicUpgrade,
        Intrinsic::LocalUnwrap,
        Intrinsic::AtomicUnwrap,
        Intrinsic::Atomic,
        Intrinsic::ThreadAtomic,
    ]
};

pub(crate) struct Solver {
    owner: u64,
    types: Vec<TypeNode>,
    // Control nodes remain separate from data inference and grant no capabilities.
    controls: Vec<ControlNode>,
    control_handles: BTreeMap<ControlRef, Ty>,
    symbolic_controls: BTreeMap<(SymbolicControlHead, Vec<Ty>), Ty>,
    rows: Vec<RowNode>,
    node_row_captures: Vec<Vec<(Row, Ty)>>,
    worker_interfaces: Vec<SolverWorkerInterface>,
    work: usize,
    max_work: usize,
    max_items: usize,
    max_vars: usize,
    max_rows: usize,
    rigids: BTreeMap<BinderId, Ty>,
    rigid_bounds: BTreeMap<BinderId, crate::ast::CapabilitySet>,
    grounds: BTreeMap<Type, Ty>,
    context: crate::type_context::TypeContext,
    open_copy: bool,
    catalogue: Option<crate::constructors::Catalogue>,
    catalogue_origin: Option<usize>,
    frozen_imports: BTreeMap<(usize, Ty), Ty>,
    frozen_contexts: std::collections::BTreeSet<u64>,
    frozen_import_scopes: BTreeMap<u64, BTreeMap<FrozenBinders, usize>>,
    next_frozen_import_scope: usize,
    applications: BTreeMap<(usize, Vec<Ty>), Ty>,
    constructor_copy: Vec<bool>,
    application_edges: usize,
    application_bytes: usize,
    max_depth: usize,
}
impl Solver {
    pub(crate) fn work_used(&self) -> usize {
        self.work
    }
    pub(crate) fn new(limits: &Limits) -> Self {
        let owner = NEXT_SOLVER_OWNER
            .try_update(
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
                |owner| owner.checked_add(1).filter(|next| *next <= u32::MAX as u64),
            )
            .unwrap_or(0);
        Self {
            owner,
            types: TYPES
                .iter()
                .enumerate()
                .map(|(i, _)| TypeNode {
                    parent: i,
                    domain: 1 << i,
                    rigid: None,
                    ground: Some(TYPES[i]),
                    nominal: false,
                    application: None,
                })
                .collect(),
            controls: Vec::new(),
            control_handles: BTreeMap::new(),
            symbolic_controls: BTreeMap::new(),
            rows: vec![RowNode::Empty],
            node_row_captures: Vec::new(),
            worker_interfaces: Vec::new(),
            work: 0,
            max_work: limits.max_steps.min(10_000_000),
            max_items: limits.max_stack_items.min(65_536),
            max_vars: limits.max_tokens.min(262_144),
            // Stack shuffles allocate several persistent row nodes per source
            // token. Arena capacity is independent of lexical token count;
            // every node still consumes constraint work before allocation.
            max_rows: limits.max_steps.clamp(1, 2_000_000),
            rigids: BTreeMap::new(),
            rigid_bounds: BTreeMap::new(),
            grounds: TYPES
                .iter()
                .enumerate()
                .map(|(i, t)| (*t, Ty::new(i, owner)))
                .collect(),
            context: crate::type_context::TypeContext::legacy(),
            open_copy: false,
            catalogue: None,
            catalogue_origin: None,
            frozen_imports: BTreeMap::new(),
            frozen_contexts: std::collections::BTreeSet::new(),
            frozen_import_scopes: BTreeMap::new(),
            next_frozen_import_scope: 1,
            applications: BTreeMap::new(),
            constructor_copy: Vec::new(),
            application_edges: 0,
            application_bytes: 0,
            max_depth: limits.max_depth.min(128),
        }
    }
    pub(crate) fn with_context(
        limits: &Limits,
        context: &crate::type_context::TypeContext,
        open_copy: bool,
    ) -> Result<Self, Diagnostic> {
        Self::with_context_inner(limits, context, open_copy, false)
    }
    pub(crate) fn with_shared_context(
        limits: &Limits,
        context: &crate::type_context::TypeContext,
    ) -> Result<Self, Diagnostic> {
        Self::with_context_inner(limits, context, true, true)
    }
    fn with_context_inner(
        limits: &Limits,
        context: &crate::type_context::TypeContext,
        open_copy: bool,
        shared: bool,
    ) -> Result<Self, Diagnostic> {
        if !shared && context.has_shared_descriptors() {
            return Err(Diagnostic::new(
                "DT001",
                "shared descriptors are unsupported in source inference, including unused entries",
                Span::default(),
            ));
        }
        let mut solver = Self::new(limits);
        solver.context = context.clone();
        solver.open_copy = open_copy;
        for index in 0..context.len() {
            solver.charge(Span::default())?;
            let ty = context
                .ground_type(index)
                .map_err(|e| crate::check::type_context_error(e, Span::default()))?;
            if !solver.grounds.contains_key(&ty) {
                if solver.types.len() >= solver.max_vars.max(6) {
                    return Err(Diagnostic::new(
                        "I900",
                        "inference ground-type limit exceeded",
                        Span::default(),
                    ));
                }
                let at = solver.types.len();
                solver.types.push(TypeNode {
                    parent: at,
                    domain: 0,
                    rigid: None,
                    ground: Some(ty),
                    nominal: true,
                    application: None,
                });
                solver.grounds.insert(ty, Ty::new(at, solver.owner));
            }
        }
        Ok(solver)
    }
    /// One catalogue belongs to this compilation; application indices never
    /// escape into ground descriptors or persistent nominal identities.
    pub(crate) fn with_catalogue(
        limits: &Limits,
        context: &crate::type_context::TypeContext,
        catalogue: &crate::constructors::Catalogue,
    ) -> Result<Self, Diagnostic> {
        for declaration in &catalogue.declarations {
            for binder in &declaration.binders {
                if !catalogue.shared_source && binder.bounds.legacy_constraint().is_none() {
                    return Err(Diagnostic::new(
                        "G001",
                        "capability set is not supported by executable inference",
                        binder.span,
                    ));
                }
            }
        }
        if !catalogue.shared_source {
            for application in &catalogue.applications {
                application.nominal()?;
            }
        }
        let mut solver = Self::with_context_inner(limits, context, true, catalogue.shared_source)?;
        for _ in 0..catalogue.declarations.len() + catalogue.instances.len() {
            solver.charge(Span::default())?;
        }
        solver.constructor_copy = vec![false; catalogue.declarations.len()];
        // All declared bounds imply Copy. Derive aggregate Copy from the
        // validated field graph, rather than taking a supplied capability bit.
        let mut pending: Vec<_> = (0..catalogue.declarations.len()).collect();
        let mut done = vec![false; pending.len()];
        while !pending.is_empty() {
            let before = pending.len();
            let mut next = Vec::new();
            for id in pending {
                solver.charge(catalogue.declarations[id].span)?;
                let mut ready = true;
                let mut copy = true;
                for field in &catalogue.declarations[id].fields {
                    solver.charge(field.span)?;
                    match field.expression {
                        crate::ast::TypeExpr::Ground(ty) => {
                            copy &= context
                                .capabilities_of(ty)
                                .map_err(|e| Diagnostic::new("DT001", e.to_string(), field.span))?
                                .copy;
                        }
                        crate::ast::TypeExpr::Parameter(n) => {
                            if n as usize >= catalogue.declarations[id].binders.len() {
                                return Err(Diagnostic::new(
                                    "G001",
                                    "field binder is outside its declaration",
                                    field.span,
                                ));
                            }
                            copy &= catalogue.declarations[id].binders[n as usize]
                                .bounds
                                .contains(crate::ast::TypeConstraint::Copy);
                        }
                        crate::ast::TypeExpr::Application(at) => {
                            let application = catalogue.applications.get(at).ok_or_else(|| {
                                Diagnostic::new(
                                    "G001",
                                    "application handle is outside its catalogue",
                                    field.span,
                                )
                            })?;
                            match application.target {
                                crate::constructors::ApplicationTarget::Intrinsic(_)
                                    if catalogue.shared_source =>
                                {
                                    copy = false
                                }
                                crate::constructors::ApplicationTarget::Nominal(target)
                                    if target < done.len() =>
                                {
                                    ready &= done[target];
                                    copy &= solver.constructor_copy[target];
                                }
                                _ => {
                                    return Err(Diagnostic::new(
                                        "G001",
                                        "constructor handle is outside its catalogue",
                                        field.span,
                                    ));
                                }
                            }
                        }
                    }
                }
                if ready {
                    done[id] = true;
                    solver.constructor_copy[id] = copy;
                } else {
                    next.push(id);
                }
            }
            if next.len() == before {
                return Err(Diagnostic::new(
                    "DT001",
                    "recursive constructor field dependency",
                    Span::default(),
                ));
            }
            pending = next;
        }
        // Charge before cloning the already validated, bounded catalogue.
        for declaration in &catalogue.declarations {
            for _ in
                0..1 + declaration.name.len() + declaration.binders.len() + declaration.fields.len()
            {
                solver.charge(declaration.span)?;
            }
            for binder in &declaration.binders {
                for _ in 0..binder.name.len() {
                    solver.charge(binder.span)?;
                }
            }
            for field in &declaration.fields {
                for _ in 0..field.name.len() {
                    solver.charge(field.span)?;
                }
            }
        }
        for application in &catalogue.applications {
            for _ in 0..1 + application.arguments.len() {
                solver.charge(application.span)?;
            }
        }
        solver.catalogue = Some(catalogue.clone());
        solver.catalogue_origin = Some(catalogue as *const crate::constructors::Catalogue as usize);
        for instance in &catalogue.instances {
            let span = catalogue
                .declarations
                .get(instance.constructor)
                .ok_or_else(|| {
                    Diagnostic::new(
                        "G001",
                        "instance constructor is outside catalogue",
                        Span::default(),
                    )
                })?
                .span;
            solver.reserve_application(instance.arguments.len(), span)?;
            let mut arguments = Vec::new();
            for arg in &instance.arguments {
                solver.charge(span)?;
                arguments.push(solver.concrete(*arg, span)?);
            }
            let ground = solver.concrete(instance.ty, span)?;
            solver.types[ground.index()].application = Some(ApplicationNode {
                constructor: instance.constructor,
                arguments,
                copy: context
                    .capabilities_of(instance.ty)
                    .map_err(|e| Diagnostic::new("DT001", e.to_string(), span))?
                    .copy,
            });
        }
        Ok(solver)
    }

    pub(crate) fn expression(
        &mut self,
        expression: crate::ast::TypeExpr,
        parameters: &[Ty],
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        use crate::ast::TypeExpr;
        for parameter in parameters {
            if parameter.is_control() {
                self.type_root(*parameter, span)?;
            }
        }
        let mut todo = vec![(expression, false, 0usize)];
        let mut resolved = BTreeMap::new();
        while let Some((expr, leave, depth)) = todo.pop() {
            self.charge(span)?;
            if resolved.contains_key(&expr) {
                continue;
            }
            if depth > self.max_depth {
                return Err(Diagnostic::new(
                    "I900",
                    "type expression depth limit exceeded",
                    span,
                ));
            }
            let ty = match expr {
                TypeExpr::Ground(Type::BufferI64) if !self.open_copy => {
                    return Err(Diagnostic::new(
                        "G004",
                        "generic arguments cannot carry owned buffers",
                        span,
                    ));
                }
                TypeExpr::Ground(ty) => self.concrete(ty, span)?,
                TypeExpr::Parameter(n) => {
                    let parameter = *parameters.get(n as usize).ok_or_else(|| {
                        Diagnostic::new(
                            "G001",
                            "type parameter is outside its owning declaration",
                            span,
                        )
                    })?;
                    Ty::new(self.type_root(parameter, span)?, self.owner)
                }
                TypeExpr::Application(at) => {
                    let application = self
                        .catalogue
                        .as_ref()
                        .and_then(|c| c.applications.get(at))
                        .ok_or_else(|| {
                            Diagnostic::new(
                                "G001",
                                "application handle is outside its catalogue",
                                span,
                            )
                        })?;
                    let constructor = application.target;
                    let count = application.arguments.len();
                    for _ in 0..count {
                        self.charge(span)?;
                    }
                    let arguments = self.catalogue.as_ref().unwrap().applications[at]
                        .arguments
                        .clone();
                    if !leave {
                        if todo.len().saturating_add(arguments.len() + 1) > self.max_vars {
                            return Err(Diagnostic::new(
                                "I900",
                                "type expression worklist limit exceeded",
                                span,
                            ));
                        }
                        todo.push((expr, true, depth));
                        for arg in arguments.into_iter().rev() {
                            todo.push((arg, false, depth + 1));
                        }
                        continue;
                    }
                    let children = arguments
                        .iter()
                        .map(|arg| {
                            resolved.get(arg).copied().ok_or_else(|| {
                                Diagnostic::new("G001", "cyclic application expression", span)
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    match constructor {
                        crate::constructors::ApplicationTarget::Nominal(constructor) => {
                            self.application(constructor, &children, span)?
                        }
                        crate::constructors::ApplicationTarget::Intrinsic(intrinsic) => {
                            if children.len() != 1 {
                                return Err(Diagnostic::new(
                                    "G001",
                                    "intrinsic requires exactly one payload",
                                    span,
                                ));
                            }
                            self.intrinsic_application(intrinsic, children[0], span)?
                        }
                    }
                }
            };
            resolved.insert(expr, ty);
        }
        resolved
            .get(&expression)
            .copied()
            .ok_or_else(|| Diagnostic::new("G001", "invalid type expression", span))
    }

    pub(crate) fn application(
        &mut self,
        constructor: usize,
        arguments: &[Ty],
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        self.charge(span)?;
        let declaration = self
            .catalogue
            .as_ref()
            .and_then(|c| c.declarations.get(constructor))
            .ok_or_else(|| {
                Diagnostic::new("G001", "constructor handle is outside its catalogue", span)
            })?;
        if arguments.len() != declaration.binders.len() || arguments.len() > 8 {
            return Err(Diagnostic::new(
                "G001",
                "constructor argument count mismatch",
                span,
            ));
        }
        for _ in 0..arguments.len() {
            self.charge(span)?;
        }
        let bounds: Vec<_> = self.catalogue.as_ref().unwrap().declarations[constructor]
            .binders
            .iter()
            .map(|b| b.bounds)
            .collect();
        let mut children = Vec::new();
        for (arg, bound) in arguments.iter().zip(bounds) {
            let root = Ty::new(self.type_root(*arg, span)?, self.owner);
            self.require_bounds(root, bound, span)?;
            children.push(root);
        }
        let key = (constructor, children);
        if let Some(&ty) = self.applications.get(&key) {
            return Ok(ty);
        }
        if self.types.len() >= self.max_vars.max(6) || self.applications.len() >= 65_536 {
            return Err(Diagnostic::new(
                "I900",
                "inference application limit exceeded",
                span,
            ));
        }
        self.reserve_application(key.1.len(), span)?;
        let ty = Ty::new(self.types.len(), self.owner);
        self.types.push(TypeNode {
            parent: ty.index(),
            domain: 0,
            rigid: None,
            ground: None,
            nominal: true,
            application: Some(ApplicationNode {
                constructor,
                arguments: key.1.clone(),
                copy: self.constructor_copy[constructor],
            }),
        });
        self.applications.insert(key, ty);
        Ok(ty)
    }

    fn admits_atomic_scalar(&mut self, ty: Ty, span: Span) -> Result<bool, Diagnostic> {
        let root = self.type_root(ty, span)?;
        let node = &self.types[root];
        if let Some(ground) = node.ground {
            return Ok(matches!(ground, Type::I32 | Type::I64 | Type::Bool));
        }
        // Integer binders and already-constrained primitive variables retain
        // their exact identities; no representative scalar is substituted.
        let admitted = INTEGER | (1 << 2); // i64, i32, bool in TYPES.
        Ok(node.application.is_none()
            && !node.nominal
            && node.domain != 0
            && node.domain & !admitted == 0)
    }

    pub(crate) fn intrinsic_application(
        &mut self,
        intrinsic: crate::constructors::Intrinsic,
        payload: Ty,
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        self.charge(span)?;
        let root = self.type_root(payload, span)?;
        let payload = Ty::new(root, self.owner);
        if matches!(
            intrinsic,
            crate::constructors::Intrinsic::Atomic | crate::constructors::Intrinsic::ThreadAtomic
        ) {
            if !self.admits_atomic_scalar(payload, span)? {
                return Err(Diagnostic::new(
                    "G002",
                    "atomic payload requires only i32, i64 or bool scalar possibilities",
                    span,
                ));
            }
            if let Some(scalar) = self.types[root].ground {
                let ty =
                    crate::check::shared_intrinsic_type(&self.context, intrinsic, scalar, span)?;
                return self.concrete(ty, span);
            }
            if !self
                .catalogue
                .as_ref()
                .is_some_and(|catalogue| catalogue.cpu_source)
            {
                return Err(Diagnostic::new(
                    "G001",
                    "symbolic atomic data interfaces require the CPU source profile",
                    span,
                ));
            }
        }
        if let Some(ground) = self.types[root].ground
            && let Ok(ty) =
                crate::check::shared_intrinsic_type(&self.context, intrinsic, ground, span)
        {
            return self.concrete(ty, span);
        }
        if !self
            .catalogue
            .as_ref()
            .is_some_and(|catalogue| catalogue.shared_source)
        {
            return Err(Diagnostic::new(
                "G001",
                "intrinsic symbolic types require shared source profile",
                span,
            ));
        }
        let constructor = self.catalogue.as_ref().unwrap().declarations.len() + intrinsic as usize;
        let key = (constructor, vec![payload]);
        if let Some(ty) = self.applications.get(&key) {
            return Ok(*ty);
        }
        if self.types.len() >= self.max_vars.max(6) || self.applications.len() >= 65_536 {
            return Err(Diagnostic::new(
                "I900",
                "inference intrinsic application limit exceeded",
                span,
            ));
        }
        self.reserve_application(1, span)?;
        let ty = Ty::new(self.types.len(), self.owner);
        self.types.push(TypeNode {
            parent: ty.index(),
            domain: 0,
            rigid: None,
            ground: None,
            nominal: true,
            application: Some(ApplicationNode {
                constructor,
                arguments: vec![payload],
                copy: false,
            }),
        });
        self.applications.insert(key, ty);
        Ok(ty)
    }

    pub(crate) fn shared_payload_type(
        &mut self,
        ty: Ty,
        family: crate::type_context::SharedHandleFamily,
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        let root = self.type_root(ty, span)?;
        let expected = self
            .catalogue
            .as_ref()
            .map(|c| c.declarations.len())
            .unwrap_or(0)
            + crate::check::shared_intrinsic(family) as usize;
        if let Some(application) = &self.types[root].application
            && application.constructor == expected
            && application.arguments.len() == 1
        {
            return Ok(application.arguments[0]);
        }
        let ground = self.types[root].ground.ok_or_else(|| {
            Diagnostic::new("G002", "shared path requires exact handle family", span)
        })?;
        let payload = match (family, self.context.definition_of(ground)) {
            (
                crate::type_context::SharedHandleFamily::LocalStrong,
                Ok(crate::type_context::TypeDefinition::LocalShared { payload }),
            )
            | (
                crate::type_context::SharedHandleFamily::LocalWeak,
                Ok(crate::type_context::TypeDefinition::LocalWeak { payload }),
            )
            | (
                crate::type_context::SharedHandleFamily::AtomicStrong,
                Ok(crate::type_context::TypeDefinition::AtomicShared { payload }),
            )
            | (
                crate::type_context::SharedHandleFamily::AtomicWeak,
                Ok(crate::type_context::TypeDefinition::AtomicWeak { payload }),
            ) => *payload,
            _ => {
                return Err(Diagnostic::new(
                    "G002",
                    "shared path has wrong handle family",
                    span,
                ));
            }
        };
        self.concrete(
            self.context
                .ground_type(payload)
                .map_err(|e| crate::check::type_context_error(e, span))?,
            span,
        )
    }

    pub(crate) fn prove_payload_access(&mut self, ty: Ty, span: Span) -> Result<(), Diagnostic> {
        if self.proves_structural_fact(ty, crate::ast::TypeConstraint::Copy, span)? {
            return Ok(());
        }
        self.require_loan_type(ty, crate::ast::ParameterMode::In, span)
    }

    fn proves_structural_fact(
        &mut self,
        ty: Ty,
        fact: crate::ast::TypeConstraint,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        use crate::{ast::TypeConstraint, constructors::Intrinsic};
        let mut todo = vec![(ty, fact)];
        let mut visited = std::collections::BTreeSet::new();
        while let Some((ty, fact)) = todo.pop() {
            self.charge(span)?;
            let root = self.type_root(ty, span)?;
            if !visited.insert((root, fact)) {
                continue;
            }
            if let Some(ground) = self.types[root].ground {
                let caps = self
                    .context
                    .capabilities_of(ground)
                    .map_err(|e| crate::check::type_context_error(e, span))?;
                if !match fact {
                    TypeConstraint::Copy => caps.copy,
                    TypeConstraint::Numeric => caps.numeric,
                    TypeConstraint::Integer => caps.integer,
                    TypeConstraint::Transfer => caps.transfer,
                    TypeConstraint::Share => caps.share,
                } {
                    return Ok(false);
                }
            } else if let Some(id) = self.types[root].rigid {
                let proven = self.rigid_bounds.get(&id).map_or_else(
                    || match fact {
                        TypeConstraint::Copy => self.types[root].domain & !SCALAR == 0,
                        TypeConstraint::Numeric => {
                            !self.types[root].nominal && self.types[root].domain & !NUMERIC == 0
                        }
                        TypeConstraint::Integer => {
                            !self.types[root].nominal && self.types[root].domain & !INTEGER == 0
                        }
                        _ => false,
                    },
                    |bounds| bounds.contains(fact),
                );
                if !proven {
                    return Ok(false);
                }
            } else if let Some(application) = self.types[root].application.clone() {
                let count = self.catalogue.as_ref().unwrap().declarations.len();
                if application.constructor >= count {
                    if matches!(
                        fact,
                        TypeConstraint::Copy | TypeConstraint::Numeric | TypeConstraint::Integer
                    ) {
                        return Ok(false);
                    }
                    let tag = application.constructor - count;
                    if tag == Intrinsic::LocalShared as usize
                        || tag == Intrinsic::LocalWeak as usize
                        || tag == Intrinsic::LocalUpgrade as usize
                        || tag == Intrinsic::LocalUnwrap as usize
                        || tag == Intrinsic::ThreadAtomic as usize
                    {
                        return Ok(false);
                    }
                    if tag == Intrinsic::Atomic as usize {
                        if !self.admits_atomic_scalar(application.arguments[0], span)? {
                            return Ok(false);
                        }
                        continue;
                    }
                    todo.push((application.arguments[0], TypeConstraint::Transfer));
                    todo.push((application.arguments[0], TypeConstraint::Share));
                } else {
                    if matches!(fact, TypeConstraint::Numeric | TypeConstraint::Integer) {
                        return Ok(false);
                    }
                    let fields = self.catalogue.as_ref().unwrap().declarations
                        [application.constructor]
                        .fields
                        .iter()
                        .map(|field| field.expression)
                        .collect::<Vec<_>>();
                    for field in fields {
                        let child = self.expression(field, &application.arguments, span)?;
                        todo.push((child, fact));
                    }
                }
                if todo.len() > self.max_vars {
                    return Err(Diagnostic::new(
                        "I900",
                        "capability proof frontier exceeded",
                        span,
                    ));
                }
            } else {
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub(crate) fn proves_copy(&mut self, ty: Ty, span: Span) -> Result<bool, Diagnostic> {
        self.proves_structural_fact(ty, crate::ast::TypeConstraint::Copy, span)
    }

    pub(crate) fn proves_capability(
        &mut self,
        ty: Ty,
        bound: crate::ast::TypeConstraint,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        self.proves_structural_fact(ty, bound, span)
    }

    pub(crate) fn proves_noncopy(&mut self, ty: Ty, span: Span) -> Result<bool, Diagnostic> {
        let mut todo = vec![ty];
        let mut visited = std::collections::BTreeSet::new();
        while let Some(ty) = todo.pop() {
            self.charge(span)?;
            let root = self.type_root(ty, span)?;
            if !visited.insert(root) {
                continue;
            }
            if let Some(ground) = self.types[root].ground {
                if !self
                    .context
                    .capabilities_of(ground)
                    .map_err(|e| crate::check::type_context_error(e, span))?
                    .copy
                {
                    return Ok(true);
                }
            } else if let Some(application) = self.types[root].application.clone() {
                let catalogue = self.catalogue.as_ref().unwrap();
                if application.constructor >= catalogue.declarations.len() {
                    return Ok(true);
                }
                let fields = catalogue.declarations[application.constructor]
                    .fields
                    .iter()
                    .map(|field| field.expression)
                    .collect::<Vec<_>>();
                for field in fields {
                    todo.push(self.expression(field, &application.arguments, span)?);
                }
                if todo.len() > self.max_vars {
                    return Err(Diagnostic::new(
                        "I900",
                        "non-Copy proof frontier exceeded",
                        span,
                    ));
                }
            }
        }
        Ok(false)
    }

    pub(crate) fn intrinsic_parts(
        &mut self,
        ty: Ty,
        span: Span,
    ) -> Result<Option<(crate::constructors::Intrinsic, Ty)>, Diagnostic> {
        use crate::constructors::Intrinsic;
        let root = self.type_root(ty, span)?;
        if let Some(ground) = self.types[root].ground {
            let (tag, payload) = match self
                .context
                .definition_of(ground)
                .map_err(|e| crate::check::type_context_error(e, span))?
            {
                crate::type_context::TypeDefinition::ProcessAtomic { scalar } => {
                    return Ok(Some((Intrinsic::Atomic, self.concrete(*scalar, span)?)));
                }
                crate::type_context::TypeDefinition::ThreadAtomic { scalar } => {
                    return Ok(Some((
                        Intrinsic::ThreadAtomic,
                        self.concrete(*scalar, span)?,
                    )));
                }
                crate::type_context::TypeDefinition::LocalShared { payload } => {
                    (Intrinsic::LocalShared, *payload)
                }
                crate::type_context::TypeDefinition::LocalWeak { payload } => {
                    (Intrinsic::LocalWeak, *payload)
                }
                crate::type_context::TypeDefinition::AtomicShared { payload } => {
                    (Intrinsic::AtomicShared, *payload)
                }
                crate::type_context::TypeDefinition::AtomicWeak { payload } => {
                    (Intrinsic::AtomicWeak, *payload)
                }
                crate::type_context::TypeDefinition::LocalUpgrade { payload } => {
                    (Intrinsic::LocalUpgrade, *payload)
                }
                crate::type_context::TypeDefinition::AtomicUpgrade { payload } => {
                    (Intrinsic::AtomicUpgrade, *payload)
                }
                crate::type_context::TypeDefinition::LocalUnwrap { payload } => {
                    (Intrinsic::LocalUnwrap, *payload)
                }
                crate::type_context::TypeDefinition::AtomicUnwrap { payload } => {
                    (Intrinsic::AtomicUnwrap, *payload)
                }
                _ => return Ok(None),
            };
            let payload = self
                .context
                .ground_type(payload)
                .map_err(|e| crate::check::type_context_error(e, span))?;
            return Ok(Some((tag, self.concrete(payload, span)?)));
        }
        let Some(application) = self.types[root].application.as_ref() else {
            return Ok(None);
        };
        let count = self.catalogue.as_ref().unwrap().declarations.len();
        if application.constructor < count {
            return Ok(None);
        }
        let tag = INTRINSIC_TAGS.get(application.constructor - count).copied();
        let payload = application.arguments.first().copied();
        let (Some(tag), Some(payload)) = (tag, payload) else {
            return Ok(None);
        };
        // Arguments are stored as the roots current at construction; later
        // unification must be visible through the exact payload identity.
        Ok(Some((
            tag,
            Ty::new(self.type_root(payload, span)?, self.owner),
        )))
    }

    pub(crate) fn symbolic_fields(
        &mut self,
        ty: Ty,
        span: Span,
    ) -> Result<Option<Vec<Ty>>, Diagnostic> {
        let root = self.type_root(ty, span)?;
        if let Some(ground) = self.types[root].ground {
            let crate::type_context::TypeDefinition::Record { fields, .. } = self
                .context
                .definition_of(ground)
                .map_err(|e| crate::check::type_context_error(e, span))?
            else {
                return Ok(None);
            };
            let fields = fields.iter().map(|field| field.ty).collect::<Vec<_>>();
            let mut result = Vec::with_capacity(fields.len());
            for field in fields {
                self.charge(span)?;
                let ground = self
                    .context
                    .ground_type(field)
                    .map_err(|e| crate::check::type_context_error(e, span))?;
                result.push(self.concrete(ground, span)?);
            }
            return Ok(Some(result));
        }
        let Some(application) = self.types[root].application.as_ref() else {
            return Ok(None);
        };
        let Some(declaration) = self
            .catalogue
            .as_ref()
            .unwrap()
            .declarations
            .get(application.constructor)
        else {
            return Ok(None);
        };
        if declaration.tagged_union {
            return Ok(None);
        }
        self.application_fields(ty, span).map(Some)
    }

    pub(crate) fn symbolic_variants(
        &mut self,
        ty: Ty,
        span: Span,
    ) -> Result<Option<Vec<Option<Ty>>>, Diagnostic> {
        if let Some((intrinsic, payload)) = self.intrinsic_parts(ty, span)? {
            use crate::constructors::Intrinsic::*;
            let strong = match intrinsic {
                LocalUpgrade | LocalUnwrap => LocalShared,
                AtomicUpgrade | AtomicUnwrap => AtomicShared,
                _ => return Ok(None),
            };
            let strong = self.intrinsic_application(strong, payload, span)?;
            return Ok(Some(if matches!(intrinsic, LocalUpgrade | AtomicUpgrade) {
                vec![Some(strong), None]
            } else {
                vec![Some(payload), Some(strong)]
            }));
        }
        let root = self.type_root(ty, span)?;
        if let Some(ground) = self.types[root].ground {
            let crate::type_context::TypeDefinition::TaggedUnion { variants, .. } = self
                .context
                .definition_of(ground)
                .map_err(|e| crate::check::type_context_error(e, span))?
            else {
                return Ok(None);
            };
            let count = variants.len();
            let mut result = Vec::with_capacity(count);
            for tag in 0..count {
                self.charge(span)?;
                let payload = self
                    .context
                    .variant_payload_type(ground, tag)
                    .map_err(|e| crate::check::type_context_error(e, span))?;
                result.push(Some(self.concrete(payload, span)?));
            }
            return Ok(Some(result));
        }
        let Some(application) = self.types[root].application.as_ref() else {
            return Ok(None);
        };
        let Some(declaration) = self
            .catalogue
            .as_ref()
            .unwrap()
            .declarations
            .get(application.constructor)
        else {
            return Ok(None);
        };
        if !declaration.tagged_union {
            return Ok(None);
        }
        Ok(Some(
            self.application_variants(ty, span)?
                .into_iter()
                .map(Some)
                .collect(),
        ))
    }

    fn reserve_application(&mut self, arguments: usize, span: Span) -> Result<(), Diagnostic> {
        let edges = self
            .application_edges
            .checked_add(arguments)
            .filter(|n| *n <= 65_536);
        let bytes = self
            .application_bytes
            .checked_add(128 + arguments * std::mem::size_of::<Ty>())
            .filter(|n| *n <= 1_048_576);
        match (edges, bytes) {
            (Some(edges), Some(bytes)) => {
                self.application_edges = edges;
                self.application_bytes = bytes;
                Ok(())
            }
            _ => Err(Diagnostic::new(
                "I900",
                "inference application metadata limit exceeded",
                span,
            )),
        }
    }

    pub(crate) fn application_fields(&mut self, ty: Ty, span: Span) -> Result<Vec<Ty>, Diagnostic> {
        let root = self.type_root(ty, span)?;
        if self.types[root].ground.is_some() {
            return self.symbolic_fields(ty, span)?.ok_or_else(|| {
                Diagnostic::new(
                    "DT001",
                    "record operation requires a record descriptor",
                    span,
                )
            });
        }
        let application = self.types[root].application.clone().ok_or_else(|| {
            Diagnostic::new(
                "G001",
                "record operation requires a constructor application",
                span,
            )
        })?;
        let declaration = self
            .catalogue
            .as_ref()
            .unwrap()
            .declarations
            .get(application.constructor)
            .ok_or_else(|| {
                Diagnostic::new("DT001", "intrinsic handles have no record fields", span)
            })?;
        if declaration.tagged_union {
            return Err(Diagnostic::new(
                "DT001",
                "record operations cannot access a union payload without active-tag elimination",
                span,
            ));
        }
        for _ in 0..declaration.fields.len() {
            self.charge(span)?;
        }
        let fields: Vec<_> = self.catalogue.as_ref().unwrap().declarations[application.constructor]
            .fields
            .iter()
            .map(|field| field.expression)
            .collect();
        fields
            .into_iter()
            .map(|field| self.expression(field, &application.arguments, span))
            .collect()
    }

    pub(crate) fn application_variants(
        &mut self,
        ty: Ty,
        span: Span,
    ) -> Result<Vec<Ty>, Diagnostic> {
        let root = self.type_root(ty, span)?;
        let application = self.types[root].application.clone().ok_or_else(|| {
            Diagnostic::new(
                "G001",
                "variant operation requires a constructor application",
                span,
            )
        })?;
        let declaration = self
            .catalogue
            .as_ref()
            .unwrap()
            .declarations
            .get(application.constructor)
            .ok_or_else(|| {
                Diagnostic::new(
                    "DT001",
                    "intrinsic outcomes require dedicated guarded match",
                    span,
                )
            })?;
        if !declaration.tagged_union {
            return Err(Diagnostic::new(
                "DT001",
                "variant operation requires a tagged union declaration",
                span,
            ));
        }
        for _ in 0..declaration.fields.len() {
            self.charge(span)?;
        }
        let fields: Vec<_> = self.catalogue.as_ref().unwrap().declarations[application.constructor]
            .fields
            .iter()
            .map(|field| field.expression)
            .collect();
        fields
            .into_iter()
            .map(|field| self.expression(field, &application.arguments, span))
            .collect()
    }

    pub(crate) fn application_is_copy(&mut self, ty: Ty, span: Span) -> Result<bool, Diagnostic> {
        self.proves_structural_fact(ty, crate::ast::TypeConstraint::Copy, span)
    }
    fn occurs(&mut self, variable: usize, value: usize, span: Span) -> Result<(), Diagnostic> {
        let mut todo = vec![Ty::new(value, self.owner)];
        let mut visited = std::collections::BTreeSet::new();
        while let Some(ty) = todo.pop() {
            self.charge(span)?;
            let root = self.type_root(ty, span)?;
            if root == variable {
                return Err(Diagnostic::new(
                    "G002",
                    "infinite constructor application type",
                    span,
                ));
            }
            if !visited.insert(root) {
                continue;
            }
            if let Some(application) = &self.types[root].application {
                let count = application.arguments.len();
                if todo.len().saturating_add(count) > self.max_vars {
                    return Err(Diagnostic::new(
                        "I900",
                        "application occurs-check worklist limit exceeded",
                        span,
                    ));
                }
                for _ in 0..count {
                    self.charge(span)?;
                }
                todo.extend(
                    self.types[root]
                        .application
                        .as_ref()
                        .unwrap()
                        .arguments
                        .iter()
                        .copied(),
                );
            }
        }
        Ok(())
    }
    pub(crate) fn context(&self) -> &crate::type_context::TypeContext {
        &self.context
    }
    pub(crate) fn loan_field_type(
        &mut self,
        ty: Ty,
        field: usize,
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        let root = self.type_root(ty, span)?;
        if self.types[root].application.is_some() {
            return self
                .application_fields(ty, span)?
                .get(field)
                .copied()
                .ok_or_else(|| {
                    Diagnostic::new("RL005", "invalid symbolic loan field ordinal", span)
                });
        }
        let ground = self.types[root]
            .ground
            .ok_or_else(|| Diagnostic::new("RL005", "loan path cannot cross a binder", span))?;
        let crate::type_context::TypeDefinition::Record { fields, .. } = self
            .context
            .definition_of(ground)
            .map_err(|e| Diagnostic::new("RL005", e.to_string(), span))?
        else {
            return Err(Diagnostic::new(
                "RL005",
                "loan path requires a nominal record",
                span,
            ));
        };
        let field_ty = self
            .context
            .ground_type(
                fields
                    .get(field)
                    .ok_or_else(|| Diagnostic::new("RL005", "invalid loan field ordinal", span))?
                    .ty,
            )
            .map_err(|e| Diagnostic::new("RL005", e.to_string(), span))?;
        self.concrete(field_ty, span)
    }

    pub(crate) fn require_loan_type(
        &mut self,
        ty: Ty,
        mode: crate::ast::ParameterMode,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.charge(span)?;
        let root = self.type_root(ty, span)?;
        let supported = if let Some(application) = &self.types[root].application {
            let storage = self
                .catalogue
                .as_ref()
                .unwrap()
                .declarations
                .get(application.constructor)
                .map_or_else(
                    || {
                        let catalogue = self.catalogue.as_ref().unwrap();
                        let count = catalogue.declarations.len();
                        application.constructor < count + 4
                            || catalogue.cpu_source
                                && matches!(
                                    application.constructor - count,
                                    tag if tag == crate::constructors::Intrinsic::Atomic as usize
                                        || tag == crate::constructors::Intrinsic::ThreadAtomic as usize
                                )
                    },
                    |declaration| {
                        !declaration.tagged_union
                            || self.catalogue.as_ref().unwrap().shared_source
                                && mode == crate::ast::ParameterMode::In
                    },
                );
            storage && self.proves_noncopy(ty, span)?
        } else if let Some(ground) = self.types[root].ground {
            crate::check::supported_loan_type(&self.context, ground)?
        } else {
            false
        };
        if !supported
            || !matches!(
                mode,
                crate::ast::ParameterMode::In | crate::ast::ParameterMode::InOut
            )
        {
            return Err(Diagnostic::new(
                "RL004",
                "loan requires a supported known non-Copy type and permission",
                span,
            ));
        }
        Ok(())
    }

    pub(crate) fn require_result_loan_type(
        &mut self,
        ty: Ty,
        mode: crate::ast::ParameterMode,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.require_loan_type(ty, mode, span)?;
        let root = self.type_root(ty, span)?;
        if mode == crate::ast::ParameterMode::InOut
            && self.types[root].ground.is_some_and(|ground| {
                matches!(
                    self.context.definition_of(ground),
                    Ok(crate::type_context::TypeDefinition::OwnedText
                        | crate::type_context::TypeDefinition::OwnedBytes)
                )
            })
        {
            return Err(Diagnostic::new(
                "RL004",
                "Text/Bytes borrowed results must be immutable",
                span,
            ));
        }
        Ok(())
    }

    pub(crate) fn require_copy(
        &mut self,
        t: Ty,
        message: &str,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !self.open_copy {
            return self.require(t, SCALAR, message, span);
        }
        self.charge(span)?;
        let root = self.type_root(t, span)?;
        if let Some(application) = &self.types[root].application {
            // Legacy constructors validate Copy bounds when each application
            // is formed, including flexible variables constrained by those bounds.
            // Shared templates must instead prove every structural binder fact.
            if !self
                .catalogue
                .as_ref()
                .is_some_and(|catalogue| catalogue.shared_source)
            {
                return if application.copy {
                    Ok(())
                } else {
                    Err(Diagnostic::new("G002", message, span))
                };
            }
            if !self.proves_structural_fact(t, crate::ast::TypeConstraint::Copy, span)? {
                return Err(Diagnostic::new("G002", message, span));
            }
            return Ok(());
        }
        if let Some(ground) = self.types[root].ground {
            if !self
                .context
                .capabilities_of(ground)
                .map_err(|e| Diagnostic::new("DT001", e.to_string(), span))?
                .copy
            {
                return Err(Diagnostic::new("E0205", message, span));
            }
        } else if self.types[root].rigid.is_some() {
            if self
                .rigid_bounds
                .get(&self.types[root].rigid.unwrap())
                .is_some_and(|bounds| !bounds.contains(crate::ast::TypeConstraint::Copy))
            {
                return Err(Diagnostic::new(
                    "G002",
                    "generic assumptions do not prove Copy",
                    span,
                ));
            }
            if self.types[root].domain & !SCALAR != 0 {
                return Err(Diagnostic::new(
                    "G002",
                    format!("generic assumptions do not prove {message}"),
                    span,
                ));
            }
        } else {
            self.types[root].domain &= SCALAR;
            if self.types[root].domain == 0 && !self.types[root].nominal {
                return Err(Diagnostic::new("E0205", message, span));
            }
        }
        Ok(())
    }
    pub(crate) fn charge(&mut self, span: Span) -> Result<(), Diagnostic> {
        if self.work >= self.max_work {
            return Err(Diagnostic::new(
                "I900",
                "inference constraint work limit exceeded",
                span,
            ));
        }
        self.work += 1;
        Ok(())
    }
    pub(crate) fn concrete(&self, t: Type, span: Span) -> Result<Ty, Diagnostic> {
        self.context
            .type_id_of(t)
            .map_err(|e| Diagnostic::new("DT001", e.to_string(), span))?;
        self.grounds.get(&t).copied().ok_or_else(|| {
            Diagnostic::new("DT001", "type reference is outside inference context", span)
        })
    }

    pub(crate) fn known_interface(
        &self,
        sort: InterfaceSort,
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        match sort {
            InterfaceSort::Data(ty) => self.concrete(ty, span),
            InterfaceSort::Control(reference) => {
                let ty = self
                    .control_handles
                    .get(&reference)
                    .copied()
                    .ok_or_else(|| {
                        Diagnostic::new(
                            "G001",
                            "control reference is not registered in inference",
                            span,
                        )
                    })?;
                self.control_index(ty, span)?;
                Ok(ty)
            }
        }
    }
    /// Preserve interface sorts without granting authority to raw control references.
    pub(crate) fn interface(&mut self, sort: InterfaceSort, span: Span) -> Result<Ty, Diagnostic> {
        let reference = match sort {
            InterfaceSort::Data(ty) => return self.concrete(ty, span),
            InterfaceSort::Control(reference) => reference,
        };
        self.charge(span)?;
        if self.owner == 0 {
            return Err(Diagnostic::new(
                "I900",
                "inference owner namespace exhausted",
                span,
            ));
        }
        if let Some(&ty) = self.control_handles.get(&reference) {
            return Ok(ty);
        }
        if self.controls.len() >= self.max_vars {
            return Err(Diagnostic::new(
                "I900",
                "inference control-sort limit exceeded",
                span,
            ));
        }
        let ty = Ty::control(self.controls.len(), self.owner);
        self.controls.push(ControlNode::Raw(reference));
        self.control_handles.insert(reference, ty);
        Ok(ty)
    }

    fn control_index(&self, t: Ty, span: Span) -> Result<Option<usize>, Diagnostic> {
        if self.owner == 0 {
            return Err(Diagnostic::new(
                "I900",
                "inference owner namespace exhausted",
                span,
            ));
        }
        let index = t.index();
        if t.owner() != self.owner
            || if t.is_control() {
                (index & !Ty::CONTROL_BIT) >= self.controls.len()
            } else {
                index >= self.types.len()
            }
        {
            return Err(Diagnostic::new(
                "G001",
                "type handle is outside inference arena",
                span,
            ));
        }
        Ok(if t.is_control() {
            Some(index & !Ty::CONTROL_BIT)
        } else {
            None
        })
    }

    fn control_arguments(&mut self, arguments: &[Ty], span: Span) -> Result<Vec<Ty>, Diagnostic> {
        if self.owner == 0 {
            return Err(Diagnostic::new(
                "I900",
                "inference owner namespace exhausted",
                span,
            ));
        }
        if arguments.len() > self.max_vars.min(65_536) {
            return Err(Diagnostic::new(
                "I900",
                "inference control argument limit exceeded",
                span,
            ));
        }
        let mut normalized = Vec::new();
        for argument in arguments {
            self.charge(span)?;
            normalized.push(Ty::new(self.type_root(*argument, span)?, self.owner));
        }
        Ok(normalized)
    }

    pub(crate) fn symbolic_control(
        &mut self,
        head: SymbolicControlHead,
        arguments: &[Ty],
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        self.charge(span)?;
        let arguments = self.control_arguments(arguments, span)?;
        let key = (head, arguments);
        if let Some(&ty) = self.symbolic_controls.get(&key) {
            return Ok(ty);
        }
        if self.controls.len() >= self.max_vars {
            return Err(Diagnostic::new(
                "I900",
                "inference control-sort limit exceeded",
                span,
            ));
        }
        self.reserve_application(key.1.len(), span)?;
        let ty = Ty::control(self.controls.len(), self.owner);
        self.controls.push(ControlNode::Symbolic {
            head,
            arguments: key.1.clone(),
            reference: None,
        });
        self.symbolic_controls.insert(key, ty);
        Ok(ty)
    }

    pub(crate) fn bind_control(
        &mut self,
        reference: ControlRef,
        head: SymbolicControlHead,
        arguments: &[Ty],
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        self.charge(span)?;
        let arguments = self.control_arguments(arguments, span)?;
        if let Some(&ty) = self.control_handles.get(&reference) {
            let index = ty.index() & !Ty::CONTROL_BIT;
            if let Some((old_head, old_arguments)) = self.controls[index].parts() {
                if old_head != head || old_arguments.len() != arguments.len() {
                    return Err(Diagnostic::new(
                        "G001",
                        "control reference reused with a different normalized identity",
                        span,
                    ));
                }
                for (ordinal, argument) in arguments.iter().enumerate() {
                    let old_argument = self.controls[index].arguments()[ordinal];
                    if self.type_root(old_argument, span)? != argument.index() {
                        return Err(Diagnostic::new(
                            "G001",
                            "control reference reused with different normalized arguments",
                            span,
                        ));
                    }
                }
                return Ok(ty);
            }
            self.reserve_application(arguments.len(), span)?;
            self.controls[index] = ControlNode::Symbolic {
                head,
                arguments,
                reference: Some(reference),
            };
            return Ok(ty);
        }
        if self.controls.len() >= self.max_vars {
            return Err(Diagnostic::new(
                "I900",
                "inference control-sort limit exceeded",
                span,
            ));
        }
        self.reserve_application(arguments.len(), span)?;
        let ty = Ty::control(self.controls.len(), self.owner);
        self.controls.push(ControlNode::Symbolic {
            head,
            arguments,
            reference: Some(reference),
        });
        self.control_handles.insert(reference, ty);
        Ok(ty)
    }

    pub(crate) fn control_parts(
        &mut self,
        ty: Ty,
        span: Span,
    ) -> Result<Option<(SymbolicControlHead, Vec<Ty>)>, Diagnostic> {
        self.charge(span)?;
        let Some(index) = self.control_index(ty, span)? else {
            return Ok(None);
        };
        let Some((head, arguments)) = self.controls[index].parts() else {
            return Ok(None);
        };
        let count = arguments.len();
        let mut normalized = Vec::new();
        for ordinal in 0..count {
            self.charge(span)?;
            let argument = self.controls[index].arguments()[ordinal];
            normalized.push(Ty::new(self.type_root(argument, span)?, self.owner));
        }
        Ok(Some((head, normalized)))
    }
    pub(crate) fn empty(&self) -> Row {
        Row(0)
    }
    /// Preserve solved equality, not merely equal finite scalar domains.
    pub(crate) fn sort_identity(&mut self, sort: Ty, span: Span) -> Result<Ty, Diagnostic> {
        self.charge(span)?;
        if self.control_index(sort, span)?.is_some() {
            return Ok(sort);
        }
        Ok(Ty::new(self.type_root(sort, span)?, self.owner))
    }

    fn frozen_sort_index(
        &mut self,
        ty: Ty,
        indices: &mut BTreeMap<Ty, usize>,
        pending: &mut Vec<Ty>,
        budget: &mut crate::ownership::CursorBudget,
        span: Span,
    ) -> Result<usize, Diagnostic> {
        let ty = self.sort_identity(ty, span)?;
        if let Some(index) = indices.get(&ty) {
            return Ok(*index);
        }
        if pending.len() >= self.max_vars.max(TYPES.len()).saturating_mul(2) {
            return Err(Diagnostic::new(
                "I900",
                "frozen sort graph limit exceeded",
                span,
            ));
        }
        budget
            .charge_metadata(
                1,
                3,
                std::mem::size_of::<FrozenTypeFact>().saturating_add(128),
            )
            .map_err(|cause| Diagnostic::new(cause.code, cause.message, span))?;
        pending
            .try_reserve(1)
            .map_err(|_| Diagnostic::new("I900", "frozen sort frontier allocation failed", span))?;
        let index = pending.len();
        pending.push(ty);
        indices.insert(ty, index);
        Ok(index)
    }

    fn frozen_row_index(
        &mut self,
        row: Row,
        indices: &mut BTreeMap<Row, usize>,
        pending: &mut Vec<Row>,
        budget: &mut crate::ownership::CursorBudget,
        span: Span,
    ) -> Result<usize, Diagnostic> {
        if row.0 >= self.rows.len() {
            return Err(Diagnostic::new(
                "G001",
                "frozen row is outside inference arena",
                span,
            ));
        }
        let row = self.row_root(row, span)?;
        if let Some(index) = indices.get(&row) {
            return Ok(*index);
        }
        if pending.len() >= self.max_rows {
            return Err(Diagnostic::new(
                "I900",
                "frozen row graph limit exceeded",
                span,
            ));
        }
        budget
            .charge_metadata(1, 3, std::mem::size_of::<FrozenRow>().saturating_add(128))
            .map_err(|cause| Diagnostic::new(cause.code, cause.message, span))?;
        pending
            .try_reserve(1)
            .map_err(|_| Diagnostic::new("I900", "frozen row frontier allocation failed", span))?;
        let index = pending.len();
        pending.push(row);
        indices.insert(row, index);
        Ok(index)
    }

    /// Freeze the solved source graph without instantiating any rigid binder.
    /// Call once after checking a declaration set, not while unification runs.
    pub(crate) fn freeze_rows(
        &mut self,
        rows: &[Row],
        sorts: &[Ty],
        budget: &mut crate::ownership::CursorBudget,
        span: Span,
    ) -> Result<FrozenRows, Diagnostic> {
        let roots = rows
            .len()
            .checked_add(sorts.len())
            .ok_or_else(|| Diagnostic::new("I900", "frozen source root count overflow", span))?;
        if rows.len() > self.max_rows
            || sorts.len() > self.max_vars.max(TYPES.len()).saturating_mul(2)
        {
            return Err(Diagnostic::new(
                "I900",
                "frozen source root limit exceeded",
                span,
            ));
        }
        budget
            .charge_metadata(
                roots.saturating_add(1),
                roots,
                roots.saturating_mul(std::mem::size_of::<usize>()),
            )
            .map_err(|cause| Diagnostic::new(cause.code, cause.message, span))?;
        budget
            .charge_metadata(
                self.rigid_bounds.len(),
                self.rigid_bounds.len(),
                self.rigid_bounds.len().saturating_mul(96),
            )
            .map_err(|cause| Diagnostic::new(cause.code, cause.message, span))?;
        let mut frozen = FrozenRows {
            owner: self.owner,
            catalogue_origin: self.catalogue_origin,
            context: self.context.clone(),
            binder_bounds: self.rigid_bounds.clone(),
            rows: Vec::new(),
            sorts: Vec::new(),
            row_roots: Vec::new(),
            sort_roots: Vec::new(),
        };
        frozen
            .row_roots
            .try_reserve_exact(rows.len())
            .map_err(|_| Diagnostic::new("I900", "frozen row root allocation failed", span))?;
        frozen
            .sort_roots
            .try_reserve_exact(sorts.len())
            .map_err(|_| Diagnostic::new("I900", "frozen sort root allocation failed", span))?;
        let mut row_indices = BTreeMap::new();
        let mut sort_indices = BTreeMap::new();
        let mut row_pending = Vec::new();
        let mut sort_pending = Vec::new();
        for row in rows {
            frozen.row_roots.push(self.frozen_row_index(
                *row,
                &mut row_indices,
                &mut row_pending,
                budget,
                span,
            )?);
        }
        for ty in sorts {
            frozen.sort_roots.push(self.frozen_sort_index(
                *ty,
                &mut sort_indices,
                &mut sort_pending,
                budget,
                span,
            )?);
        }
        let mut cursor = 0usize;
        while cursor < row_pending.len() {
            let row = match self.row_step(row_pending[cursor], span)? {
                RowStep::Empty => FrozenRow::Empty,
                RowStep::Open { identity, dead } => FrozenRow::Open { identity, dead },
                RowStep::Push { prefix, sort } => FrozenRow::Push {
                    prefix: self.frozen_row_index(
                        prefix,
                        &mut row_indices,
                        &mut row_pending,
                        budget,
                        span,
                    )?,
                    sort: self.frozen_sort_index(
                        sort,
                        &mut sort_indices,
                        &mut sort_pending,
                        budget,
                        span,
                    )?,
                },
            };
            frozen
                .rows
                .try_reserve(1)
                .map_err(|_| Diagnostic::new("I900", "frozen row graph allocation failed", span))?;
            frozen.rows.push(row);
            cursor += 1;
        }
        cursor = 0;
        while cursor < sort_pending.len() {
            let ty = sort_pending[cursor];
            let control = self.control_index(ty, span)?;
            let argument_count = match control {
                Some(index) => self.controls[index].arguments().len(),
                None => self.types[ty.index()]
                    .application
                    .as_ref()
                    .map_or(0, |application| application.arguments.len()),
            };
            budget
                .charge_metadata(
                    argument_count.saturating_add(1),
                    argument_count.saturating_mul(2),
                    argument_count.saturating_mul(
                        std::mem::size_of::<Ty>().saturating_add(std::mem::size_of::<usize>()),
                    ),
                )
                .map_err(|cause| Diagnostic::new(cause.code, cause.message, span))?;
            let mut arguments = Vec::new();
            arguments.try_reserve_exact(argument_count).map_err(|_| {
                Diagnostic::new("I900", "frozen type arguments allocation failed", span)
            })?;
            match control {
                Some(index) => arguments.extend_from_slice(self.controls[index].arguments()),
                None => {
                    if let Some(application) = &self.types[ty.index()].application {
                        arguments.extend_from_slice(&application.arguments);
                    }
                }
            }
            let mut child_indices = Vec::new();
            child_indices
                .try_reserve_exact(argument_count)
                .map_err(|_| {
                    Diagnostic::new("I900", "frozen type edges allocation failed", span)
                })?;
            for argument in arguments {
                child_indices.push(self.frozen_sort_index(
                    argument,
                    &mut sort_indices,
                    &mut sort_pending,
                    budget,
                    span,
                )?);
            }
            let mut capabilities = crate::ast::CapabilitySet::EMPTY;
            if control.is_none() {
                for bound in crate::ast::TypeConstraint::ALL {
                    if self.proves_capability(ty, bound, span)? {
                        capabilities = capabilities.union(crate::ast::CapabilitySet::single(bound));
                    }
                }
            }
            let kind = if let Some(index) = control {
                FrozenSort::Control {
                    head: self.controls[index].parts().map(|(head, _)| head),
                    reference: self.controls[index].reference(),
                    arguments: child_indices,
                }
            } else {
                let node = &self.types[ty.index()];
                if let Some(ground) = node.ground {
                    FrozenSort::Ground(ground)
                } else if let Some(binder) = node.rigid {
                    FrozenSort::Rigid {
                        binder,
                        bounds: self
                            .rigid_bounds
                            .get(&binder)
                            .copied()
                            .unwrap_or(capabilities),
                        domain: node.domain,
                    }
                } else if let Some(application) = &node.application {
                    FrozenSort::Application {
                        constructor: application.constructor,
                        arguments: child_indices,
                    }
                } else {
                    if node.domain & !SCALAR == 0 && (node.domain != 0 || node.nominal) {
                        capabilities = capabilities.union(crate::ast::CapabilitySet::single(
                            crate::ast::TypeConstraint::Copy,
                        ));
                    }
                    if !node.nominal && node.domain != 0 && node.domain & !NUMERIC == 0 {
                        capabilities = capabilities.union(crate::ast::CapabilitySet::single(
                            crate::ast::TypeConstraint::Numeric,
                        ));
                    }
                    if !node.nominal && node.domain != 0 && node.domain & !INTEGER == 0 {
                        capabilities = capabilities.union(crate::ast::CapabilitySet::single(
                            crate::ast::TypeConstraint::Integer,
                        ));
                    }
                    FrozenSort::Variable {
                        domain: node.domain,
                        nominal: node.nominal,
                    }
                }
            };
            frozen.sorts.try_reserve(1).map_err(|_| {
                Diagnostic::new("I900", "frozen type graph allocation failed", span)
            })?;
            frozen.sorts.push(FrozenTypeFact {
                identity: ty,
                kind,
                capabilities,
            });
            cursor += 1;
        }
        frozen.validate_acyclic(budget, span)?;
        Ok(frozen)
    }

    fn matches_frozen_context(
        &mut self,
        facts: &FrozenRows,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        if self.catalogue_origin != facts.catalogue_origin {
            return Ok(false);
        }
        if self.frozen_contexts.contains(&facts.owner) {
            return Ok(true);
        }
        for _ in 0..self
            .context
            .len()
            .saturating_add(facts.context.len())
            .saturating_add(1)
        {
            self.charge(span)?;
        }
        if !self.context.same_raw_table(&facts.context) {
            return Ok(false);
        }
        self.frozen_contexts.insert(facts.owner);
        Ok(true)
    }

    /// Import only inference structure from an immutable original typed graph.
    /// Resource authority must still come from its separate source-bound seal.
    #[cfg(test)]
    pub(crate) fn import_frozen_sort(
        &mut self,
        facts: &FrozenRows,
        sort: usize,
        cache: &mut BTreeMap<usize, Ty>,
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        self.import_frozen_sort_in_scope(facts, sort, cache, &[], 0, span)
    }

    fn frozen_import_scope(
        &mut self,
        facts: &FrozenRows,
        binders: &[(BinderId, Ty)],
        span: Span,
    ) -> Result<(usize, Option<FrozenBinders>), Diagnostic> {
        if !self.matches_frozen_context(facts, span)? {
            return Err(Diagnostic::new(
                "G001",
                "frozen substitution crosses original source context",
                span,
            ));
        }
        if binders.is_empty() {
            return Ok((0, None));
        }
        if binders.len() > self.max_vars || binders.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
            return Err(Diagnostic::new(
                "G001",
                "frozen substitution binders are excessive, duplicated or out of order",
                span,
            ));
        }
        let mut canonical = Vec::new();
        for _ in binders {
            self.charge(span)?;
        }
        canonical
            .try_reserve_exact(binders.len())
            .map_err(|_| Diagnostic::new("I900", "frozen substitution allocation failed", span))?;
        for (binder, actual) in binders {
            let root = self.type_root(*actual, span)?;
            canonical.push((*binder, Ty::new(root, self.owner)));
        }
        if let Some((bindings, scope)) = self
            .frozen_import_scopes
            .get(&facts.owner)
            .and_then(|scopes| scopes.get_key_value(&canonical))
        {
            return Ok((*scope, Some(std::rc::Rc::clone(bindings))));
        }
        for (binder, actual) in &canonical {
            let mut bounds = facts.binder_bounds.get(binder).copied();
            if bounds.is_none() {
                for fact in &facts.sorts {
                    self.charge(span)?;
                    if let FrozenSort::Rigid {
                        binder: original,
                        bounds: original_bounds,
                        ..
                    } = &fact.kind
                        && original == binder
                    {
                        bounds = Some(*original_bounds);
                        break;
                    }
                }
            }
            let bounds = bounds.ok_or_else(|| {
                Diagnostic::new(
                    "G001",
                    "frozen substitution names no original rigid binder",
                    span,
                )
            })?;
            for bound in bounds.facts() {
                if !self.proves_capability(*actual, bound, span)? {
                    return Err(Diagnostic::new(
                        "G002",
                        "frozen substitution does not prove original binder bounds",
                        span,
                    ));
                }
            }
        }
        if self.next_frozen_import_scope > self.max_vars {
            return Err(Diagnostic::new(
                "I900",
                "frozen substitution scope limit exceeded",
                span,
            ));
        }
        self.charge(span)?;
        let scope = self.next_frozen_import_scope;
        self.next_frozen_import_scope = scope
            .checked_add(1)
            .ok_or_else(|| Diagnostic::new("I900", "frozen substitution scope overflow", span))?;
        let bindings = std::rc::Rc::new(canonical);
        self.frozen_import_scopes
            .entry(facts.owner)
            .or_default()
            .insert(std::rc::Rc::clone(&bindings), scope);
        Ok((scope, Some(bindings)))
    }

    pub(crate) fn frozen_substitution(
        &mut self,
        facts: &FrozenRows,
        binders: &[(BinderId, Ty)],
        span: Span,
    ) -> Result<FrozenSubstitution, Diagnostic> {
        let (scope, _) = self.frozen_import_scope(facts, binders, span)?;
        Ok(FrozenSubstitution {
            original_owner: facts.owner,
            target_owner: self.owner,
            scope,
        })
    }

    pub(crate) fn import_frozen_sort_instantiated(
        &mut self,
        facts: &FrozenRows,
        sort: usize,
        cache: &mut BTreeMap<usize, Ty>,
        binders: &[(BinderId, Ty)],
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        let (scope, binders) = self.frozen_import_scope(facts, binders, span)?;
        self.import_frozen_sort_in_scope(
            facts,
            sort,
            cache,
            binders.as_ref().map_or(&[], |binders| binders.as_slice()),
            scope,
            span,
        )
    }

    fn import_frozen_sort_in_scope(
        &mut self,
        facts: &FrozenRows,
        sort: usize,
        cache: &mut BTreeMap<usize, Ty>,
        binders: &[(BinderId, Ty)],
        scope: usize,
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        self.charge(span)?;
        if !self.matches_frozen_context(facts, span)? {
            return Err(Diagnostic::new(
                "G001",
                "frozen sort import crosses original catalogue or type context",
                span,
            ));
        }
        if sort >= facts.sorts.len() {
            return Err(Diagnostic::new(
                "G001",
                "frozen sort import is outside source graph",
                span,
            ));
        }
        let mut pending = Vec::new();
        pending
            .try_reserve(1)
            .map_err(|_| Diagnostic::new("I900", "frozen sort import allocation failed", span))?;
        pending.push((sort, false));
        let mut visiting = std::collections::BTreeSet::new();
        while let Some((index, expanded)) = pending.pop() {
            self.charge(span)?;
            let fact = facts.sorts.get(index).ok_or_else(|| {
                Diagnostic::new(
                    "G001",
                    "frozen sort import edge is outside source graph",
                    span,
                )
            })?;
            if let Some(imported) = self.frozen_imports.get(&(scope, fact.identity)).copied() {
                let imported = self.sort_identity(imported, span)?;
                if let Some(cached) = cache.get(&index).copied()
                    && self.sort_identity(cached, span)? != imported
                {
                    return Err(Diagnostic::new(
                        "G001",
                        "frozen sort cache aliases distinct source identities",
                        span,
                    ));
                }
                cache.insert(index, imported);
                continue;
            }
            if cache.contains_key(&index) {
                return Err(Diagnostic::new(
                    "G001",
                    "frozen sort cache has no original import binding",
                    span,
                ));
            }
            let arguments = match &fact.kind {
                FrozenSort::Application { arguments, .. }
                | FrozenSort::Control { arguments, .. } => arguments.as_slice(),
                _ => &[],
            };
            if !expanded {
                if !visiting.insert(index) {
                    return Err(Diagnostic::new(
                        "G001",
                        "frozen sort import contains a cycle",
                        span,
                    ));
                }
                if pending
                    .len()
                    .saturating_add(arguments.len())
                    .saturating_add(1)
                    > self.max_work
                {
                    return Err(Diagnostic::new(
                        "I900",
                        "frozen sort import frontier limit exceeded",
                        span,
                    ));
                }
                pending
                    .try_reserve(arguments.len().saturating_add(1))
                    .map_err(|_| {
                        Diagnostic::new(
                            "I900",
                            "frozen sort import frontier allocation failed",
                            span,
                        )
                    })?;
                pending.push((index, true));
                for argument in arguments.iter().rev() {
                    pending.push((*argument, false));
                }
                continue;
            }
            let mut imported_arguments = Vec::new();
            for _ in arguments {
                self.charge(span)?;
            }
            imported_arguments
                .try_reserve_exact(arguments.len())
                .map_err(|_| {
                    Diagnostic::new(
                        "I900",
                        "frozen sort import arguments allocation failed",
                        span,
                    )
                })?;
            for argument in arguments {
                imported_arguments.push(*cache.get(argument).ok_or_else(|| {
                    Diagnostic::new("G001", "frozen sort import lost an original child", span)
                })?);
            }
            let imported = match &fact.kind {
                FrozenSort::Ground(ty) => self.concrete(*ty, span)?,
                FrozenSort::Rigid {
                    binder,
                    bounds,
                    domain,
                } => {
                    if binders.is_empty() {
                        let ty = self.rigid_with_bounds(*binder, *bounds, span)?;
                        if self.types[ty.index()].domain != *domain {
                            return Err(Diagnostic::new(
                                "G001",
                                "frozen rigid import changed its original assumptions",
                                span,
                            ));
                        }
                        ty
                    } else {
                        binders
                            .binary_search_by_key(binder, |(binder, _)| *binder)
                            .map(|index| binders[index].1)
                            .map_err(|_| {
                                Diagnostic::new(
                                    "G001",
                                    "frozen substitution omits an original rigid binder",
                                    span,
                                )
                            })?
                    }
                }
                FrozenSort::Application { constructor, .. } => {
                    let count = self
                        .catalogue
                        .as_ref()
                        .map_or(0, |catalogue| catalogue.declarations.len());
                    match (
                        constructor
                            .checked_sub(count)
                            .and_then(|tag| INTRINSIC_TAGS.get(tag)),
                        imported_arguments.as_slice(),
                    ) {
                        (Some(intrinsic), &[payload]) => {
                            self.intrinsic_application(*intrinsic, payload, span)?
                        }
                        (Some(_), _) => {
                            return Err(Diagnostic::new(
                                "G001",
                                "frozen intrinsic application lost its payload",
                                span,
                            ));
                        }
                        (None, _) => self.application(*constructor, &imported_arguments, span)?,
                    }
                }
                FrozenSort::Control {
                    head: Some(head),
                    reference: Some(reference),
                    ..
                } => self.bind_control(*reference, *head, &imported_arguments, span)?,
                FrozenSort::Control {
                    head: Some(head),
                    reference: None,
                    ..
                } => self.symbolic_control(*head, &imported_arguments, span)?,
                FrozenSort::Control {
                    head: None,
                    reference: Some(reference),
                    ..
                } if imported_arguments.is_empty() => {
                    self.interface(InterfaceSort::Control(*reference), span)?
                }
                FrozenSort::Control { .. } => {
                    return Err(Diagnostic::new(
                        "G001",
                        "frozen control import lost its original header",
                        span,
                    ));
                }
                FrozenSort::Variable { domain, nominal } => {
                    let ty = self.fresh_type(span, *domain)?;
                    self.types[ty.index()].nominal = *nominal;
                    ty
                }
            };
            self.charge(span)?;
            if self.frozen_imports.len() >= self.max_vars.max(TYPES.len()).saturating_mul(2) {
                return Err(Diagnostic::new(
                    "I900",
                    "frozen sort import binding limit exceeded",
                    span,
                ));
            }
            self.frozen_imports.insert((scope, fact.identity), imported);
            cache.insert(index, imported);
            visiting.remove(&index);
        }
        cache.get(&sort).copied().ok_or_else(|| {
            Diagnostic::new("G001", "frozen sort import lost its original root", span)
        })
    }

    #[cfg(test)]
    pub(crate) fn frozen_sort_import(
        &mut self,
        facts: &FrozenRows,
        sort: usize,
        cache: &mut BTreeMap<usize, Ty>,
        span: Span,
    ) -> Result<FrozenSortImport, Diagnostic> {
        let imported = self.import_frozen_sort(facts, sort, cache, span)?;
        Ok(FrozenSortImport {
            source_index: sort,
            source_identity: facts.sorts[sort].identity,
            substitution: FrozenSubstitution {
                original_owner: facts.owner,
                target_owner: self.owner,
                scope: 0,
            },
            imported,
        })
    }

    pub(crate) fn frozen_sort_import_instantiated(
        &mut self,
        facts: &FrozenRows,
        sort: usize,
        cache: &mut BTreeMap<usize, Ty>,
        binders: &[(BinderId, Ty)],
        span: Span,
    ) -> Result<FrozenSortImport, Diagnostic> {
        let (substitution, binders) = self.frozen_import_scope(facts, binders, span)?;
        let imported = self.import_frozen_sort_in_scope(
            facts,
            sort,
            cache,
            binders.as_ref().map_or(&[], |binders| binders.as_slice()),
            substitution,
            span,
        )?;
        Ok(FrozenSortImport {
            source_index: sort,
            source_identity: facts.sorts[sort].identity,
            substitution: FrozenSubstitution {
                original_owner: facts.owner,
                target_owner: self.owner,
                scope: substitution,
            },
            imported,
        })
    }

    pub(crate) fn matches_frozen_import(
        &mut self,
        facts: &FrozenRows,
        witness: &FrozenSortImport,
        actual: Ty,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        self.charge(span)?;
        if witness.substitution.target_owner != self.owner
            || witness.substitution.original_owner != facts.owner
            || facts
                .sorts
                .get(witness.source_index)
                .is_none_or(|fact| fact.identity != witness.source_identity)
            || !self.matches_frozen_context(facts, span)?
        {
            return Ok(false);
        }
        let Some(imported) = self
            .frozen_imports
            .get(&(witness.substitution.scope, witness.source_identity))
            .copied()
        else {
            return Ok(false);
        };
        let expected = self.sort_identity(imported, span)?;
        Ok(expected == self.sort_identity(witness.imported, span)?
            && expected == self.sort_identity(actual, span)?)
    }
    fn derive_frozen_bottom_projection(
        &mut self,
        rows: &FrozenRows,
        root: &FrozenSortImport,
        projection: &[CpuFrozenTypeProjection],
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        if projection.len() > 256 || !self.matches_frozen_import(rows, root, root.sort(), span)? {
            return Err(Diagnostic::new(
                "G001",
                "descriptor type projection lacks its checked original source root",
                span,
            ));
        }
        let mut sort = root.sort();
        for step in projection {
            self.charge(span)?;
            sort = match *step {
                step @ (CpuFrozenTypeProjection::WorkerInput(ordinal)
                | CpuFrozenTypeProjection::WorkerOutput(ordinal)) => {
                    let (head, arguments) = self.control_parts(sort, span)?.ok_or_else(|| {
                        Diagnostic::new(
                            "DT001",
                            "worker slot projection requires an original control header",
                            span,
                        )
                    })?;
                    let declaration = match head {
                        SymbolicControlHead::Task { declaration }
                        | SymbolicControlHead::TaskSpawn { declaration }
                        | SymbolicControlHead::TaskOutcome { declaration } => declaration,
                        _ => {
                            return Err(Diagnostic::new(
                                "DT001",
                                "worker slot projection requires a Task, TaskSpawn or TaskOutcome",
                                span,
                            ));
                        }
                    };
                    let index = self.worker_interface_index(declaration, &arguments, span)?.ok_or_else(||
                        Diagnostic::new("DT001", "worker slot projection precedes its original instantiated worker interface", span))?;
                    let slots = if matches!(step, CpuFrozenTypeProjection::WorkerInput(_)) {
                        &self.worker_interfaces[index].inputs
                    } else {
                        &self.worker_interfaces[index].outputs
                    };
                    *slots.get(ordinal).ok_or_else(|| {
                        Diagnostic::new(
                            "DT001",
                            "worker slot projection exceeds its original ordered interface",
                            span,
                        )
                    })?
                }
                CpuFrozenTypeProjection::RecordField(field) => {
                    let fields = self.symbolic_fields(sort, span)?.ok_or_else(|| {
                        Diagnostic::new(
                            "DT001",
                            "descriptor type projection requires an original record header",
                            span,
                        )
                    })?;
                    *fields.get(field).ok_or_else(|| {
                        Diagnostic::new(
                            "DT001",
                            "descriptor type projection exceeds its original record fields",
                            span,
                        )
                    })?
                }
                CpuFrozenTypeProjection::ControlArgument(ordinal) => {
                    let (_, arguments) = self.control_parts(sort, span)?.ok_or_else(|| {
                        Diagnostic::new(
                            "DT001",
                            "control type projection requires its original authenticated header",
                            span,
                        )
                    })?;
                    *arguments.get(ordinal).ok_or_else(|| {
                        Diagnostic::new(
                            "DT001",
                            "control type projection exceeds original ordered arguments",
                            span,
                        )
                    })?
                }
                CpuFrozenTypeProjection::SharedPayload(family) => {
                    let (intrinsic, payload) =
                        self.intrinsic_parts(sort, span)?.ok_or_else(|| {
                            Diagnostic::new(
                                "DT001",
                                "descriptor payload projection requires its original shared header",
                                span,
                            )
                        })?;
                    let expected = match family {
                        crate::type_context::SharedHandleFamily::LocalStrong => {
                            crate::constructors::Intrinsic::LocalShared
                        }
                        crate::type_context::SharedHandleFamily::AtomicStrong => {
                            crate::constructors::Intrinsic::AtomicShared
                        }
                        crate::type_context::SharedHandleFamily::LocalWeak
                        | crate::type_context::SharedHandleFamily::AtomicWeak => {
                            return Err(Diagnostic::new(
                                "DT001",
                                "weak descriptor cannot authorize a shared payload projection",
                                span,
                            ));
                        }
                    };
                    if intrinsic != expected {
                        return Err(Diagnostic::new(
                            "DT001",
                            "descriptor payload projection changed its original strong shared family",
                            span,
                        ));
                    }
                    payload
                }
            };
        }
        Ok(sort)
    }

    /// Only the original worker normalizer may record an instantiated worker,
    /// immediately after deriving it from the source declaration. Equal solved
    /// arguments must reproduce the identical ordered interface.
    pub(crate) fn record_worker_interface(
        &mut self,
        declaration: u32,
        arguments: &[Ty],
        inputs: &[Ty],
        outputs: &[Ty],
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.charge(span)?;
        if let Some(index) = self.worker_interface_index(declaration, arguments, span)? {
            let (known_inputs, known_outputs) = {
                let known = &self.worker_interfaces[index];
                (known.inputs.clone(), known.outputs.clone())
            };
            if known_inputs.len() != inputs.len() || known_outputs.len() != outputs.len() {
                return Err(Diagnostic::new(
                    "G001",
                    "worker interface changed its ordered slot count",
                    span,
                ));
            }
            for (left, right) in known_inputs
                .iter()
                .zip(inputs)
                .chain(known_outputs.iter().zip(outputs))
            {
                self.charge(span)?;
                if self.sort_identity(*left, span)? != self.sort_identity(*right, span)? {
                    return Err(Diagnostic::new(
                        "G001",
                        "worker interface changed an instantiated slot sort",
                        span,
                    ));
                }
            }
            return Ok(());
        }
        if self.worker_interfaces.len() >= 4096 {
            return Err(Diagnostic::new(
                "I900",
                "worker interface registry limit exceeded",
                span,
            ));
        }
        let (mut a, mut i, mut o) = (Vec::new(), Vec::new(), Vec::new());
        for (target, source) in [(&mut a, arguments), (&mut i, inputs), (&mut o, outputs)] {
            target.try_reserve_exact(source.len()).map_err(|_| {
                Diagnostic::new("I900", "worker interface reservation failed", span)
            })?;
            target.extend_from_slice(source);
        }
        self.worker_interfaces.try_reserve(1).map_err(|_| {
            Diagnostic::new("I900", "worker interface registry reservation failed", span)
        })?;
        self.worker_interfaces.push(SolverWorkerInterface {
            declaration,
            arguments: a,
            inputs: i,
            outputs: o,
        });
        Ok(())
    }

    fn worker_interface_index(
        &mut self,
        declaration: u32,
        arguments: &[Ty],
        span: Span,
    ) -> Result<Option<usize>, Diagnostic> {
        for index in 0..self.worker_interfaces.len() {
            self.charge(span)?;
            if self.worker_interfaces[index].declaration != declaration
                || self.worker_interfaces[index].arguments.len() != arguments.len()
            {
                continue;
            }
            let mut same = true;
            for (ordinal, &argument) in arguments.iter().enumerate() {
                self.charge(span)?;
                let known = self.worker_interfaces[index].arguments[ordinal];
                if self.sort_identity(known, span)? != self.sort_identity(argument, span)? {
                    same = false;
                    break;
                }
            }
            if same {
                return Ok(Some(index));
            }
        }
        Ok(None)
    }

    pub(crate) fn frozen_bottom_type_binding(
        &mut self,
        rows: std::sync::Arc<FrozenRows>,
        root: FrozenSortImport,
        projection: &[CpuFrozenTypeProjection],
        actual: Ty,
        budget: &mut crate::ownership::CursorBudget,
        span: Span,
    ) -> Result<CpuSymbolicBottomTypeBinding, Diagnostic> {
        let projected = self.derive_frozen_bottom_projection(&rows, &root, projection, span)?;
        if self.sort_identity(projected, span)? != self.sort_identity(actual, span)? {
            return Err(Diagnostic::new(
                "G001",
                "descriptor leaf type differs from its original header derivation",
                span,
            ));
        }
        let copy = if self.control_parts(projected, span)?.is_some() {
            false
        } else {
            self.proves_copy(projected, span)?
        };
        let bytes = projection
            .len()
            .checked_mul(std::mem::size_of::<CpuFrozenTypeProjection>())
            .and_then(|n| n.checked_add(std::mem::size_of::<CpuSymbolicBottomTypeBinding>()))
            .and_then(|n| n.checked_add(2 * std::mem::size_of::<usize>()))
            .ok_or_else(|| {
                Diagnostic::new("I900", "descriptor type projection metadata overflow", span)
            })?;
        budget
            .charge_metadata(
                projection.len().saturating_add(1),
                projection.len().saturating_add(1),
                bytes,
            )
            .map_err(|cause| Diagnostic::new(cause.code, cause.message, span))?;
        let mut steps = Vec::new();
        steps.try_reserve_exact(projection.len()).map_err(|_| {
            Diagnostic::new(
                "I900",
                "descriptor type projection reservation failed",
                span,
            )
        })?;
        steps.extend_from_slice(projection);
        Ok(CpuSymbolicBottomTypeBinding {
            rows,
            root,
            projection: steps.into(),
            projected,
            copy,
        })
    }

    pub(crate) fn validate_frozen_bottom_binding(
        &mut self,
        binding: &CpuSymbolicBottomTypeBinding,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let projected = self.derive_frozen_bottom_projection(
            &binding.rows,
            &binding.root,
            &binding.projection,
            span,
        )?;
        if self.sort_identity(projected, span)? != self.sort_identity(binding.projected, span)? {
            return Err(Diagnostic::new(
                "G001",
                "descriptor type binding changed its original structural derivation",
                span,
            ));
        }
        Ok(())
    }

    pub(crate) fn require_same_frozen_bottom_type(
        &mut self,
        left: &CpuSymbolicBottomTypeBinding,
        right: &CpuSymbolicBottomTypeBinding,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !std::sync::Arc::ptr_eq(&left.rows, &right.rows)
            || left.root.substitution.target_owner != right.root.substitution.target_owner
        {
            return Err(Diagnostic::new(
                "G001",
                "descriptor type comparison crosses original source or target solver",
                span,
            ));
        }
        // Each occurrence keeps its original Job and checked substitution.
        self.validate_frozen_bottom_binding(left, span)?;
        self.validate_frozen_bottom_binding(right, span)?;
        if self.sort_identity(left.projected, span)? != self.sort_identity(right.projected, span)? {
            return Err(Diagnostic::new(
                "G001",
                "descriptor storage receives a different original substituted type",
                span,
            ));
        }
        // Type compatibility never inserts an owner, root, or loan alias.
        Ok(())
    }

    fn type_root(&mut self, t: Ty, span: Span) -> Result<usize, Diagnostic> {
        if self.control_index(t, span)?.is_some() {
            return Err(Diagnostic::new(
                "E0205",
                "control sort cannot be used as a data type",
                span,
            ));
        }
        let mut at = t.index();
        while self.types[at].parent != at {
            self.charge(span)?;
            let next = self.types[at].parent;
            self.types[at].parent = self.types[next].parent;
            at = next;
        }
        Ok(at)
    }
    fn fresh_type(&mut self, span: Span, domain: u8) -> Result<Ty, Diagnostic> {
        self.charge(span)?;
        if self.types.len() >= self.max_vars.max(6) {
            return Err(Diagnostic::new(
                "I900",
                "inference type-variable limit exceeded",
                span,
            ));
        }
        let i = self.types.len();
        self.types.push(TypeNode {
            parent: i,
            domain,
            rigid: None,
            ground: None,
            nominal: self.open_copy && matches!(domain, 0b11_1111 | SCALAR),
            application: None,
        });
        Ok(Ty::new(i, self.owner))
    }
    pub(crate) fn rigid(&mut self, id: BinderId, domain: u8, span: Span) -> Result<Ty, Diagnostic> {
        self.charge(span)?;
        if domain == 0 || domain & !0b11_1111 != 0 {
            return Err(Diagnostic::new(
                "G001",
                "invalid generic capability assumptions",
                span,
            ));
        }
        if let Some(&ty) = self.rigids.get(&id) {
            if self.types[ty.index()].domain != domain {
                return Err(Diagnostic::new(
                    "G001",
                    "generic binder reused with different assumptions",
                    span,
                ));
            }
            return Ok(ty);
        }
        let ty = self.fresh_type(span, domain)?;
        self.types[ty.index()].rigid = Some(id);
        self.types[ty.index()].nominal = self.open_copy && domain == SCALAR;
        self.rigids.insert(id, ty);
        Ok(ty)
    }

    pub(crate) fn rigid_with_bounds(
        &mut self,
        id: BinderId,
        bounds: crate::ast::CapabilitySet,
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        use crate::ast::TypeConstraint;
        let domain = if bounds.contains(TypeConstraint::Integer) {
            INTEGER
        } else if bounds.contains(TypeConstraint::Numeric) {
            NUMERIC
        } else if bounds.contains(TypeConstraint::Copy) {
            SCALAR
        } else {
            0b11_1111
        };
        if self.rigid_bounds.get(&id).is_some_and(|old| *old != bounds) {
            return Err(Diagnostic::new(
                "G001",
                "generic binder reused with different bounds",
                span,
            ));
        }
        let ty = self.rigid(id, domain, span)?;
        self.types[ty.index()].nominal = !bounds.contains(TypeConstraint::Numeric);
        self.rigid_bounds.insert(id, bounds);
        Ok(ty)
    }

    pub(crate) fn require_bounds(
        &mut self,
        ty: Ty,
        bounds: crate::ast::CapabilitySet,
        span: Span,
    ) -> Result<(), Diagnostic> {
        use crate::ast::TypeConstraint;
        if ty.is_control() {
            self.type_root(ty, span)?;
        }
        for fact in [
            TypeConstraint::Copy,
            TypeConstraint::Numeric,
            TypeConstraint::Integer,
            TypeConstraint::Transfer,
            TypeConstraint::Share,
        ] {
            if !bounds.contains(fact) {
                continue;
            }
            self.charge(span)?;
            let root = self.type_root(ty, span)?;
            if let Some(id) = self.types[root].rigid
                && let Some(assumptions) = self.rigid_bounds.get(&id)
            {
                if !assumptions.contains(fact) {
                    return Err(Diagnostic::new(
                        "G002",
                        "generic assumptions do not prove required capability",
                        span,
                    ));
                }
                continue;
            }
            match fact {
                TypeConstraint::Copy => self.require_copy(ty, "required Copy capability", span)?,
                TypeConstraint::Numeric => {
                    self.require(ty, NUMERIC, "required Numeric capability", span)?
                }
                TypeConstraint::Integer => {
                    self.require(ty, INTEGER, "required Integer capability", span)?
                }
                TypeConstraint::Transfer | TypeConstraint::Share => {
                    if !self.proves_structural_fact(ty, fact, span)? {
                        let name = match self.types[root].ground {
                            Some(ground) => self.context.describe_type(ground),
                            None => self.describe(ty),
                        };
                        return Err(Diagnostic::new(
                            "G002",
                            format!("type {name} does not prove the required {fact:?} capability"),
                            span,
                        ));
                    }
                }
            }
        }
        Ok(())
    }
    fn add_row(&mut self, node: RowNode, span: Span) -> Result<Row, Diagnostic> {
        self.charge(span)?;
        if self.rows.len() >= self.max_rows {
            return Err(Diagnostic::new(
                "I900",
                "inference row-node limit exceeded",
                span,
            ));
        }
        let r = Row(self.rows.len());
        self.rows.push(node);
        Ok(r)
    }
    pub(crate) fn fresh_row(&mut self, span: Span) -> Result<Row, Diagnostic> {
        self.add_row(RowNode::Variable(None, 0b11_1111), span)
    }
    pub(crate) fn fresh_dead_row(&mut self, span: Span) -> Result<Row, Diagnostic> {
        self.add_row(RowNode::DeadFloor, span)
    }
    pub(crate) fn push(&mut self, row: Row, ty: Ty, span: Span) -> Result<Row, Diagnostic> {
        let root = self.row_root(row, span)?;
        let count = match self.rows[root.0] {
            RowNode::Empty => Some(1),
            RowNode::Push(_, _, Some(n)) => Some(n + 1),
            _ => None,
        };
        if count.is_some_and(|n| n > self.max_items) {
            return Err(Diagnostic::new(
                "E0200",
                "operand stack limit exceeded",
                span,
            ));
        }
        self.add_row(RowNode::Push(row, ty, count), span)
    }
    pub(crate) fn row_step(&mut self, row: Row, span: Span) -> Result<RowStep, Diagnostic> {
        self.charge(span)?;
        if row.0 >= self.rows.len() {
            return Err(Diagnostic::new(
                "G001",
                "row handle is outside inference arena",
                span,
            ));
        }
        let root = self.row_root(row, span)?;
        Ok(match self.rows[root.0] {
            RowNode::Empty => RowStep::Empty,
            RowNode::DeadFloor => RowStep::Open {
                identity: root,
                dead: true,
            },
            RowNode::Variable(None, _) => RowStep::Open {
                identity: root,
                dead: false,
            },
            RowNode::Push(prefix, sort, _) => RowStep::Push { prefix, sort },
            RowNode::Variable(Some(_), _) => unreachable!("row_root returns an unbound row layer"),
        })
    }

    /// Capture only operands read by this source node, not nested child nodes.
    /// Missing dead-floor operands remain declarations, never live row cells.
    pub(crate) fn begin_node_row_capture(
        &mut self,
        span: Span,
    ) -> Result<NodeRowCapture, Diagnostic> {
        self.charge(span)?;
        if self.node_row_captures.len() >= self.max_rows {
            return Err(Diagnostic::new(
                "I900",
                "source row capture limit exceeded",
                span,
            ));
        }
        self.node_row_captures
            .try_reserve(1)
            .map_err(|_| Diagnostic::new("I900", "source row capture allocation failed", span))?;
        self.node_row_captures.push(Vec::new());
        Ok(NodeRowCapture {
            owner: self.owner,
            depth: self.node_row_captures.len(),
        })
    }

    /// Freeze the exact conditional input suffix without linking dead floors.
    pub(crate) fn finish_node_row_capture(
        &mut self,
        capture: NodeRowCapture,
        before: Row,
        span: Span,
    ) -> Result<Row, Diagnostic> {
        if capture.owner != self.owner || capture.depth != self.node_row_captures.len() {
            return Err(Diagnostic::new(
                "G001",
                "source row captures must close in original nesting order",
                span,
            ));
        }
        let missing = self
            .node_row_captures
            .pop()
            .ok_or_else(|| Diagnostic::new("G001", "source row capture is not active", span))?;
        if missing.is_empty() {
            return Ok(before);
        }
        let (floor, suffix) = self.split(before, span)?;
        if missing
            .len()
            .checked_add(suffix.len())
            .is_none_or(|count| count > self.max_items)
        {
            return Err(Diagnostic::new(
                "E0200",
                "operand stack limit exceeded",
                span,
            ));
        }
        if !matches!(self.rows[floor.0], RowNode::DeadFloor)
            || missing.iter().any(|(actual, _)| *actual != floor)
        {
            return Err(Diagnostic::new(
                "G001",
                "source row capture changed its original dead floor",
                span,
            ));
        }
        let mut row = floor;
        for (_, ty) in missing.into_iter().rev() {
            row = self.push(row, ty, span)?;
        }
        for ty in suffix {
            row = self.push(row, ty, span)?;
        }
        Ok(row)
    }

    fn row_root(&mut self, mut r: Row, span: Span) -> Result<Row, Diagnostic> {
        while let RowNode::Variable(Some(next), _) = self.rows[r.0] {
            self.charge(span)?;
            r = next;
        }
        Ok(r)
    }
    pub(crate) fn pop(&mut self, row: &mut Row, span: Span) -> Result<Ty, Diagnostic> {
        self.charge(span)?;
        let root = self.row_root(*row, span)?;
        match self.rows[root.0] {
            RowNode::Empty => Err(Diagnostic::new("E0204", "operand stack underflow", span)),
            // An unreachable underflow consumes no real stack cell. In
            // particular, sibling branches must not share phantom operands.
            RowNode::DeadFloor => {
                let ty = self.fresh_type(span, SCALAR)?;
                if let Some(capture) = self.node_row_captures.last_mut() {
                    if capture.len() >= self.max_items {
                        return Err(Diagnostic::new(
                            "E0200",
                            "operand stack limit exceeded",
                            span,
                        ));
                    }
                    capture.try_reserve(1).map_err(|_| {
                        Diagnostic::new("I900", "source operand capture allocation failed", span)
                    })?;
                    capture.push((root, ty));
                }
                Ok(ty)
            }
            RowNode::Push(tail, ty, _) => {
                *row = tail;
                Ok(ty)
            }
            RowNode::Variable(None, domain) => {
                let tail = self.add_row(RowNode::Variable(None, domain), span)?;
                let ty = self.fresh_type(span, domain)?;
                let extended = self.push(tail, ty, span)?;
                self.rows[root.0] = RowNode::Variable(Some(extended), domain);
                *row = tail;
                Ok(ty)
            }
            RowNode::Variable(Some(_), _) => unreachable!(),
        }
    }
    pub(crate) fn unify_type(&mut self, a: Ty, b: Ty, span: Span) -> Result<(), Diagnostic> {
        let mut todo = vec![(a, b)];
        while let Some((a, b)) = todo.pop() {
            self.unify_type_step(a, b, span, &mut todo)?;
        }
        Ok(())
    }
    fn unify_type_step(
        &mut self,
        a: Ty,
        b: Ty,
        span: Span,
        todo: &mut Vec<(Ty, Ty)>,
    ) -> Result<(), Diagnostic> {
        self.charge(span)?;
        if a.is_control() || b.is_control() {
            let left = self.control_index(a, span)?;
            let right = self.control_index(b, span)?;
            if let (Some(left), Some(right)) = (left, right) {
                if left == right {
                    return Ok(());
                }
                if let (Some((left_head, left_args)), Some((right_head, right_args))) =
                    (self.controls[left].parts(), self.controls[right].parts())
                    && left_head == right_head
                    && left_args.len() == right_args.len()
                {
                    let count = left_args.len();
                    if todo.len().saturating_add(count) > self.max_vars {
                        return Err(Diagnostic::new(
                            "I900",
                            "control unification frontier exceeded",
                            span,
                        ));
                    }
                    for _ in 0..count {
                        self.charge(span)?;
                    }
                    let left_args = self.controls[left].arguments();
                    let right_args = self.controls[right].arguments();
                    todo.extend(left_args.iter().copied().zip(right_args.iter().copied()));
                    return Ok(());
                }
            }
            return Err(Diagnostic::new(
                "E0205",
                "interface sorts differ; controls require the same exact identity and arguments",
                span,
            ));
        }
        let a = self.type_root(a, span)?;
        let b = self.type_root(b, span)?;
        if a == b {
            return Ok(());
        }
        if let (Some(left), Some(right)) = (self.types[a].ground, self.types[b].ground) {
            if left != right {
                return Err(Diagnostic::new(
                    "E0205",
                    format!("nominal/ground types differ: {left} and {right}"),
                    span,
                ));
            }
            return Ok(());
        }
        if self.types[a].rigid.is_some() || self.types[b].rigid.is_some() {
            let (rigid, flexible) = if self.types[a].rigid.is_some() {
                (a, b)
            } else {
                (b, a)
            };
            if self.types[flexible].rigid.is_some()
                || self.types[flexible].ground.is_some()
                || self.types[flexible].application.is_some()
                || (self.types[rigid].nominal && !self.types[flexible].nominal)
                || self.types[rigid].domain & !self.types[flexible].domain != 0
            {
                return Err(Diagnostic::new(
                    "G002",
                    format!(
                        "generic types cannot be equated: {} and {}",
                        self.describe(Ty::new(a, self.owner)),
                        self.describe(Ty::new(b, self.owner))
                    ),
                    span,
                ));
            }
            self.types[flexible].parent = rigid;
            return Ok(());
        }
        if self.types[a].application.is_some() || self.types[b].application.is_some() {
            if let (Some(left), Some(right)) =
                (&self.types[a].application, &self.types[b].application)
            {
                if left.constructor != right.constructor
                    || left.arguments.len() != right.arguments.len()
                {
                    return Err(Diagnostic::new(
                        "E0205",
                        "nominal constructors differ",
                        span,
                    ));
                }
                let count = left.arguments.len();
                if todo.len().saturating_add(count) > self.max_vars {
                    return Err(Diagnostic::new(
                        "I900",
                        "application unification worklist limit exceeded",
                        span,
                    ));
                }
                for _ in 0..count {
                    self.charge(span)?;
                }
                let left = self.types[a].application.as_ref().unwrap();
                let right = self.types[b].application.as_ref().unwrap();
                todo.extend(
                    left.arguments
                        .iter()
                        .copied()
                        .zip(right.arguments.iter().copied()),
                );
                return Ok(());
            }
            let (application, flexible) = if self.types[a].application.is_some() {
                (a, b)
            } else {
                (b, a)
            };
            if self.types[flexible].ground.is_some()
                || !self.types[flexible].nominal
                || !self.types[application].application.as_ref().unwrap().copy
            {
                return Err(Diagnostic::new(
                    "E0205",
                    "constructor application does not satisfy inference constraints",
                    span,
                ));
            }
            // Complete the bounded occurs check before mutating this link.
            self.occurs(flexible, application, span)?;
            self.types[flexible].parent = application;
            return Ok(());
        }
        if self.types[a].ground.is_some() || self.types[b].ground.is_some() {
            let (ground, flexible) = if self.types[a].ground.is_some() {
                (a, b)
            } else {
                (b, a)
            };
            let accepted = if self.types[ground].nominal {
                self.types[flexible].nominal
                    && self
                        .context
                        .capabilities_of(self.types[ground].ground.unwrap())
                        .map_err(|e| Diagnostic::new("DT001", e.to_string(), span))?
                        .copy
            } else {
                self.types[ground].domain & self.types[flexible].domain != 0
            };
            if !accepted {
                return Err(Diagnostic::new(
                    "E0205",
                    "ground type does not satisfy inference constraints",
                    span,
                ));
            }
            self.types[flexible].parent = ground;
            return Ok(());
        }
        let nominal = self.types[a].nominal && self.types[b].nominal;
        let intersection = self.types[a].domain & self.types[b].domain;
        if intersection == 0 && !nominal {
            return Err(Diagnostic::new(
                "E0205",
                format!(
                    "expected {}, found {}",
                    self.describe(Ty::new(b, self.owner)),
                    self.describe(Ty::new(a, self.owner))
                ),
                span,
            ));
        }
        // Concrete canonical nodes never become children of ambiguous variables.
        let (parent, child) = if a < b { (a, b) } else { (b, a) };
        self.types[child].parent = parent;
        self.types[parent].domain = intersection;
        self.types[parent].nominal = nominal;
        Ok(())
    }
    pub(crate) fn require(
        &mut self,
        t: Ty,
        domain: u8,
        message: &str,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.charge(span)?;
        let t = self.type_root(t, span)?;
        if self.types[t].application.is_some() {
            return Err(Diagnostic::new("E0205", message, span));
        }
        if self.types[t].rigid.is_some() {
            if self.types[t].nominal || self.types[t].domain & !domain != 0 {
                return Err(Diagnostic::new(
                    "G002",
                    format!("generic assumptions do not prove {message}"),
                    span,
                ));
            }
            return Ok(());
        }
        self.types[t].nominal = false;
        let narrowed = self.types[t].domain & domain;
        if narrowed == 0 {
            return Err(Diagnostic::new("E0205", message, span));
        }
        self.types[t].domain = narrowed;
        Ok(())
    }
    pub(crate) fn resolve(&mut self, t: Ty, span: Span) -> Result<Type, Diagnostic> {
        let root = self.type_root(t, span)?;
        if self.types[root].rigid.is_some() || self.types[root].application.is_some() {
            return Err(Diagnostic::new(
                "G003",
                "generic parameter cannot reach concrete code generation",
                span,
            ));
        }
        if let Some(ground) = self.types[root].ground {
            return Ok(ground);
        }
        let domain = self.types[root].domain;
        if self.types[root].nominal || domain.count_ones() != 1 {
            return Err(Diagnostic::new(
                "I901",
                "unresolved element type; add an explicit stack signature",
                span,
            ));
        }
        let resolved = TYPES[domain.trailing_zeros() as usize];
        self.context
            .type_id_of(resolved)
            .map_err(|e| Diagnostic::new("DT001", e.to_string(), span))?;
        Ok(resolved)
    }
    pub(crate) fn resolve_sort(&mut self, t: Ty, span: Span) -> Result<InterfaceSort, Diagnostic> {
        if let Some(index) = self.control_index(t, span)? {
            return self.controls[index]
                .reference()
                .map(InterfaceSort::Control)
                .ok_or_else(|| {
                    Diagnostic::new(
                        "G003",
                        "symbolic control requires a checked concrete control reference",
                        span,
                    )
                });
        }
        self.resolve(t, span).map(InterfaceSort::Data)
    }
    pub(crate) fn is_control_sort(&self, t: Ty, span: Span) -> Result<bool, Diagnostic> {
        Ok(self.control_index(t, span)?.is_some())
    }
    /// Abstract possibilities for conservative primitive-effect summaries.
    /// This does not instantiate a binder or certify a template's typing.
    pub(crate) fn possible_types(&mut self, t: Ty, span: Span) -> Result<Vec<Type>, Diagnostic> {
        self.charge(span)?;
        let root = self.type_root(t, span)?;
        if let Some(ground) = self.types[root].ground {
            return Ok(vec![ground]);
        }
        if self.types[root].application.is_some() {
            return Ok(Vec::new());
        }
        let domain = self.types[root].domain;
        let mut result = Vec::new();
        for (index, ty) in TYPES.iter().enumerate() {
            self.charge(span)?;
            if domain & (1 << index) != 0 {
                result.push(*ty);
            }
        }
        Ok(result)
    }
    pub(crate) fn describe(&self, t: Ty) -> String {
        if t.is_control() {
            return match self.control_index(t, Span::default()) {
                Ok(Some(index)) => match &self.controls[index] {
                    ControlNode::Raw(reference) => InterfaceSort::Control(*reference).to_string(),
                    ControlNode::Symbolic {
                        head, reference, ..
                    } => reference.map_or_else(
                        || format!("control {head:?}"),
                        |reference| InterfaceSort::Control(reference).to_string(),
                    ),
                },
                _ => "foreign type".into(),
            };
        }
        if t.owner() != self.owner || t.index() >= self.types.len() {
            return "foreign type".into();
        }
        let mut at = t.index();
        for _ in 0..128 {
            if self.types[at].parent == at {
                break;
            }
            at = self.types[at].parent;
        }
        if self.types[at].parent != at {
            return "?".into();
        }
        if let Some(id) = self.types[at].rigid {
            return format!("parameter {}:{}", id.declaration, id.ordinal);
        }
        if let Some(ground) = self.types[at].ground {
            return ground.to_string();
        }
        if let Some(application) = &self.types[at].application {
            return format!("constructor {} application", application.constructor);
        }
        let mask = self.types[at].domain;
        if mask.count_ones() == 1 {
            TYPES[mask.trailing_zeros() as usize].to_string()
        } else {
            "?".into()
        }
    }
    fn bind_row(&mut self, var: Row, value: Row, span: Span) -> Result<(), Diagnostic> {
        let domain = match self.rows[var.0] {
            RowNode::Variable(_, domain) => domain,
            _ => unreachable!(),
        };
        let mut at = value;
        loop {
            self.charge(span)?;
            at = self.row_root(at, span)?;
            if at == var {
                return Err(Diagnostic::new(
                    "I902",
                    "infinite stack row; branches and loops must preserve finite stack shapes",
                    span,
                ));
            }
            match self.rows[at.0] {
                RowNode::Push(tail, ty, _) => {
                    if domain != 0b11_1111 {
                        self.require(
                            ty,
                            domain,
                            "unreachable affine values require source ownership validation",
                            span,
                        )?;
                    }
                    at = tail;
                }
                RowNode::Variable(None, other) => {
                    self.rows[at.0] = RowNode::Variable(None, other & domain);
                    break;
                }
                _ => break,
            }
        }
        self.rows[var.0] = RowNode::Variable(Some(value), domain);
        Ok(())
    }
    pub(crate) fn unify_row(
        &mut self,
        mut a: Row,
        mut b: Row,
        span: Span,
    ) -> Result<(), Diagnostic> {
        loop {
            self.charge(span)?;
            a = self.row_root(a, span)?;
            b = self.row_root(b, span)?;
            if a == b {
                return Ok(());
            }
            match (self.rows[a.0], self.rows[b.0]) {
                // Distinct immutable dead floors describe the same missing
                // scalar tail. Neither becomes linked to the other, a known
                // pushed value, or an executable ownership identity.
                (RowNode::DeadFloor, RowNode::DeadFloor) => return Ok(()),
                (RowNode::Variable(None, _), _) => return self.bind_row(a, b, span),
                (_, RowNode::Variable(None, _)) => return self.bind_row(b, a, span),
                (RowNode::Push(at, ta, _), RowNode::Push(bt, tb, _)) => {
                    self.unify_type(ta, tb, span)?;
                    a = at;
                    b = bt;
                }
                _ => return Err(Diagnostic::new("I902", "stack row shapes differ", span)),
            }
        }
    }
    pub(crate) fn split(&mut self, mut row: Row, span: Span) -> Result<(Row, Vec<Ty>), Diagnostic> {
        let mut values = Vec::new();
        loop {
            self.charge(span)?;
            row = self.row_root(row, span)?;
            match self.rows[row.0] {
                RowNode::Push(tail, t, _) => {
                    if values.len() >= self.max_items {
                        return Err(Diagnostic::new(
                            "E0200",
                            "operand stack limit exceeded",
                            span,
                        ));
                    }
                    values.push(t);
                    row = tail;
                }
                _ => {
                    values.reverse();
                    return Ok((row, values));
                }
            }
        }
    }
    pub(crate) fn check_stack(&mut self, row: Row, span: Span) -> Result<(), Diagnostic> {
        let root = self.row_root(row, span)?;
        match self.rows[root.0] {
            RowNode::Empty | RowNode::Push(_, _, Some(_)) => Ok(()),
            _ => self.split(row, span).map(|_| ()),
        }
    }

    pub(crate) fn join_dead(&mut self, a: Row, b: Row, span: Span) -> Result<Row, Diagnostic> {
        let (a_floor, a_values) = self.split(a, span)?;
        let (b_floor, b_values) = self.split(b, span)?;
        if !matches!(self.rows[a_floor.0], RowNode::DeadFloor)
            || !matches!(self.rows[b_floor.0], RowNode::DeadFloor)
        {
            return Err(Diagnostic::new(
                "I902",
                "unreachable row lacks its validation floor",
                span,
            ));
        }
        // Preserve the entire known suffix from either branch, unifying the
        // overlap at the top. Only unmatched operands meet a missing scalar
        // floor. Overlapping known buffers retain their type; the mandatory
        // source ownership pass separately checks every incoming identity.
        let (longer, shorter) = if a_values.len() >= b_values.len() {
            (a_values, b_values)
        } else {
            (b_values, a_values)
        };
        for (left, right) in longer.iter().rev().zip(shorter.iter().rev()) {
            self.unify_type(*left, *right, span)?;
        }
        let unmatched = longer.len() - shorter.len();
        let mut result = self.fresh_dead_row(span)?;
        for (index, ty) in longer.into_iter().enumerate() {
            if index < unmatched {
                self.require_copy(
                    ty,
                    "a missing unreachable operand cannot supply an affine value",
                    span,
                )?;
            }
            result = self.push(result, ty, span)?;
        }
        Ok(result)
    }
    pub(crate) fn view(&self, mut row: Row) -> String {
        let mut values = Vec::new();
        let mut more = false;
        let mut total = None;
        // Diagnostics have their own fixed traversal bound, even for chains of
        // substitutions. They must not defeat inference resource limits.
        for _ in 0..128 {
            match self.rows[row.0] {
                RowNode::Variable(Some(r), _) => row = r,
                RowNode::Push(r, t, count) => {
                    if total.is_none() {
                        total = count;
                    }
                    if values.len() == 8 {
                        more = true;
                        break;
                    }
                    values.push(self.describe(t));
                    row = r;
                }
                RowNode::Variable(None, _) | RowNode::DeadFloor => {
                    more = true;
                    break;
                }
                RowNode::Empty => break,
            }
        }
        values.reverse();
        let prefix = if more {
            total.map_or_else(|| "... ".into(), |n| format!("... {n} values total; "))
        } else {
            String::new()
        };
        format!("[{prefix}{}]", values.join(", "))
    }
    pub(crate) fn row_from_sorts(
        &mut self,
        sorts: &[InterfaceSort],
        span: Span,
    ) -> Result<Row, Diagnostic> {
        let mut row = self.empty();
        for sort in sorts {
            let ty = self.interface(*sort, span)?;
            row = self.push(row, ty, span)?;
        }
        Ok(row)
    }
}

#[cfg(test)]
mod interface_sort_tests {
    use super::*;
    use crate::ast::{CapabilitySet, ParameterMode, TypeConstraint, TypeExpr};

    #[test]
    fn mixed_rows_preserve_order_and_exact_raw_control_references() {
        let mut solver = Solver::new(&Limits::default());
        let span = Span::new(3, 9);
        let sorts = [
            InterfaceSort::Data(Type::I64),
            InterfaceSort::Control(ControlRef(usize::MAX)),
            InterfaceSort::Data(Type::Bool),
            InterfaceSort::Control(ControlRef(7)),
        ];
        let row = solver.row_from_sorts(&sorts, span).unwrap();
        let (floor, values) = solver.split(row, span).unwrap();
        assert_eq!(floor, solver.empty());
        let resolved = values
            .into_iter()
            .map(|ty| solver.resolve_sort(ty, span).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(resolved, sorts);
        assert_eq!(solver.types.len(), TYPES.len());
        assert_eq!(solver.controls.len(), 2);
        assert_eq!(
            solver.view(row),
            format!("[i64, control#{}, bool, control#7]", usize::MAX)
        );
    }

    #[test]
    fn controls_unify_only_with_the_same_exact_reference() {
        let mut solver = Solver::new(&Limits::default());
        let span = Span::default();
        let control = solver
            .interface(InterfaceSort::Control(ControlRef(0)), span)
            .unwrap();
        let same = solver
            .interface(InterfaceSort::Control(ControlRef(0)), span)
            .unwrap();
        let other = solver
            .interface(InterfaceSort::Control(ControlRef(1)), span)
            .unwrap();
        assert_eq!(control, same);
        solver.unify_type(control, same, span).unwrap();
        assert!(solver.unify_type(control, other, span).is_err());
        let ground = solver.concrete(Type::I64, span).unwrap();
        let flexible = solver.fresh_type(span, SCALAR).unwrap();
        let rigid = solver
            .rigid(
                BinderId {
                    declaration: 0,
                    ordinal: 0,
                },
                SCALAR,
                span,
            )
            .unwrap();
        for data in [ground, flexible, rigid] {
            assert!(solver.unify_type(control, data, span).is_err());
            assert!(solver.unify_type(data, control, span).is_err());
        }
        solver.unify_type(flexible, ground, span).unwrap();
        assert_eq!(solver.resolve(flexible, span).unwrap(), Type::I64);
        assert_eq!(solver.controls.len(), 2);
    }

    #[test]
    fn data_queries_reject_controls_before_accessing_data_nodes() {
        for open_copy in [false, true] {
            let mut solver = Solver::new(&Limits::default());
            solver.open_copy = open_copy;
            let span = Span::default();
            let control = solver
                .interface(InterfaceSort::Control(ControlRef(0)), span)
                .unwrap();
            assert_eq!(control.index(), Ty::CONTROL_BIT);
            assert!(solver.resolve(control, span).is_err());
            assert!(solver.possible_types(control, span).is_err());
            assert!(solver.require(control, NUMERIC, "numeric", span).is_err());
            assert!(solver.require_copy(control, "Copy", span).is_err());
            assert!(solver.proves_copy(control, span).is_err());
            assert!(solver.proves_noncopy(control, span).is_err());
            assert!(solver.application_is_copy(control, span).is_err());
            for bounds in [
                CapabilitySet::EMPTY,
                CapabilitySet::single(TypeConstraint::Transfer),
                CapabilitySet::single(TypeConstraint::Share),
            ] {
                assert!(solver.require_bounds(control, bounds, span).is_err());
            }
            assert!(solver.intrinsic_parts(control, span).is_err());
            assert!(solver.symbolic_fields(control, span).is_err());
            assert!(solver.symbolic_variants(control, span).is_err());
            assert!(solver.application_fields(control, span).is_err());
            assert!(solver.application_variants(control, span).is_err());
            assert!(solver.loan_field_type(control, 0, span).is_err());
            assert!(
                solver
                    .require_loan_type(control, ParameterMode::In, span)
                    .is_err()
            );
            assert!(
                solver
                    .require_result_loan_type(control, ParameterMode::In, span)
                    .is_err()
            );
            assert!(solver.prove_payload_access(control, span).is_err());
            assert!(
                solver
                    .shared_payload_type(
                        control,
                        crate::type_context::SharedHandleFamily::AtomicStrong,
                        span,
                    )
                    .is_err()
            );
            assert!(
                solver
                    .intrinsic_application(
                        crate::constructors::Intrinsic::AtomicShared,
                        control,
                        span,
                    )
                    .is_err()
            );
            assert!(
                solver
                    .expression(TypeExpr::Parameter(0), &[control], span)
                    .is_err()
            );
            assert!(
                solver
                    .expression(TypeExpr::Ground(Type::I64), &[control], span)
                    .is_err()
            );
            assert_eq!(solver.types.len(), TYPES.len());
        }
    }

    #[test]
    fn row_equality_and_dead_joins_keep_known_controls_but_do_not_infer_them() {
        let mut solver = Solver::new(&Limits::default());
        let span = Span::default();
        let sort = InterfaceSort::Control(ControlRef(0));
        let left = solver.row_from_sorts(&[sort], span).unwrap();
        let right = solver.row_from_sorts(&[sort], span).unwrap();
        solver.unify_row(left, right, span).unwrap();
        let inferred = solver.fresh_row(span).unwrap();
        solver.unify_row(inferred, left, span).unwrap();
        let mut row = inferred;
        let control = solver.pop(&mut row, span).unwrap();
        assert_eq!(solver.resolve_sort(control, span).unwrap(), sort);
        assert_eq!(row, solver.empty());
        let mut data_row = solver.fresh_row(span).unwrap();
        let data = solver.pop(&mut data_row, span).unwrap();
        assert!(solver.unify_type(data, control, span).is_err());
        let a_floor = solver.fresh_dead_row(span).unwrap();
        let b_floor = solver.fresh_dead_row(span).unwrap();
        let a = solver.push(a_floor, control, span).unwrap();
        let b = solver.push(b_floor, control, span).unwrap();
        let joined = solver.join_dead(a, b, span).unwrap();
        let (_, values) = solver.split(joined, span).unwrap();
        assert_eq!(values, [control]);
        assert!(solver.join_dead(a, b_floor, span).is_err());
        assert!(solver.join_dead(a_floor, b, span).is_err());
    }

    #[test]
    fn control_handles_check_owner_bounds_and_allocation_limits() {
        let span = Span::default();
        let mut solver = Solver::new(&Limits::default());
        let control = solver
            .interface(InterfaceSort::Control(ControlRef(0)), span)
            .unwrap();
        let mut other = Solver::new(&Limits::default());
        assert_eq!(other.resolve_sort(control, span).unwrap_err().code, "G001");
        assert_eq!(
            other.unify_type(control, control, span).unwrap_err().code,
            "G001"
        );
        let forged = Ty::control(solver.controls.len(), solver.owner);
        assert_eq!(solver.resolve_sort(forged, span).unwrap_err().code, "G001");
        assert_eq!(solver.resolve(forged, span).unwrap_err().code, "G001");
        solver.max_vars = 1;
        assert_eq!(
            solver
                .interface(InterfaceSort::Control(ControlRef(0)), span)
                .unwrap(),
            control
        );
        assert_eq!(
            solver
                .interface(InterfaceSort::Control(ControlRef(1)), span)
                .unwrap_err()
                .code,
            "I900"
        );
        assert_eq!(solver.controls.len(), 1);
        assert_eq!(solver.controls[0].reference(), Some(ControlRef(0)));
        assert_eq!(solver.control_handles.len(), 1);
        solver.max_work = solver.work;
        assert_eq!(
            solver
                .interface(InterfaceSort::Control(ControlRef(2)), span)
                .unwrap_err()
                .code,
            "I900"
        );
        assert_eq!(solver.controls.len(), 1);
    }

    #[test]
    fn numeric_atomics_require_exact_admitted_data_and_preserve_intrinsic_tags() {
        use crate::{
            constructors::Intrinsic,
            type_context::{RawTypeTable, TypeContext, TypeContextLimits, TypeDefinition},
        };
        let mut raw = RawTypeTable::legacy();
        for scalar in [Type::I32, Type::I64, Type::Bool] {
            raw.types.push(TypeDefinition::ProcessAtomic { scalar });
            raw.types.push(TypeDefinition::ThreadAtomic { scalar });
        }
        let context = TypeContext::validate(&raw, &TypeContextLimits::default()).unwrap();
        let mut solver = Solver::with_shared_context(&Limits::default(), &context).unwrap();
        let span = Span::default();
        let transfer_share = CapabilitySet::single(TypeConstraint::Transfer)
            .union(CapabilitySet::single(TypeConstraint::Share));
        for intrinsic in [Intrinsic::Atomic, Intrinsic::ThreadAtomic] {
            for scalar in [Type::I32, Type::I64, Type::Bool] {
                let payload = solver.concrete(scalar, span).unwrap();
                let cell = solver
                    .intrinsic_application(intrinsic, payload, span)
                    .unwrap();
                assert_eq!(
                    solver.intrinsic_parts(cell, span).unwrap(),
                    Some((intrinsic, payload))
                );
                assert!(solver.require_copy(cell, "Copy", span).is_err());
                assert_eq!(
                    solver.require_bounds(cell, transfer_share, span).is_ok(),
                    intrinsic == Intrinsic::Atomic
                );
            }
            for scalar in [Type::F32, Type::F64, Type::BufferI64] {
                let payload = solver.concrete(scalar, span).unwrap();
                assert!(
                    solver
                        .intrinsic_application(intrinsic, payload, span)
                        .is_err()
                );
            }
            let flexible = solver.fresh_type(span, INTEGER).unwrap();
            assert!(
                solver
                    .intrinsic_application(intrinsic, flexible, span)
                    .is_err()
            );
            let rigid = solver
                .rigid(
                    BinderId {
                        declaration: 1,
                        ordinal: intrinsic as u8,
                    },
                    INTEGER,
                    span,
                )
                .unwrap();
            assert!(
                solver
                    .intrinsic_application(intrinsic, rigid, span)
                    .is_err()
            );
        }
    }

    #[test]
    fn symbolic_controls_unify_data_arguments_without_becoming_data() {
        use SymbolicControlHead::*;
        let mut solver = Solver::new(&Limits::default());
        let span = Span::default();
        let data = solver.concrete(Type::I64, span).unwrap();
        let variable = solver.fresh_type(span, SCALAR).unwrap();
        let sender = solver.symbolic_control(Sender, &[variable], span).unwrap();
        let ground_sender = solver.symbolic_control(Sender, &[data], span).unwrap();
        solver.unify_type(sender, ground_sender, span).unwrap();
        assert_eq!(solver.resolve(variable, span).unwrap(), Type::I64);
        assert_eq!(
            solver.control_parts(sender, span).unwrap(),
            Some((Sender, vec![data]))
        );
        assert!(solver.resolve_sort(sender, span).is_err());
        assert!(solver.resolve(sender, span).is_err());
        assert!(solver.proves_copy(sender, span).is_err());
        assert!(
            solver
                .require_bounds(sender, CapabilitySet::EMPTY, span)
                .is_err()
        );
        assert!(solver.symbolic_control(Receiver, &[sender], span).is_err());
        assert!(solver.unify_type(sender, data, span).is_err());
        let receiver = solver.symbolic_control(Receiver, &[data], span).unwrap();
        assert!(solver.unify_type(sender, receiver, span).is_err());
        let wrong_arity = solver.symbolic_control(Sender, &[], span).unwrap();
        assert!(solver.unify_type(sender, wrong_arity, span).is_err());
        let first = solver
            .symbolic_control(Task { declaration: 0 }, &[data], span)
            .unwrap();
        let second = solver
            .symbolic_control(Task { declaration: 1 }, &[data], span)
            .unwrap();
        let spawn = solver
            .symbolic_control(TaskSpawn { declaration: 0 }, &[data], span)
            .unwrap();
        assert!(solver.unify_type(first, second, span).is_err());
        assert!(solver.unify_type(first, spawn, span).is_err());
        assert!(solver.control_parts(data, span).unwrap().is_none());
    }

    #[test]
    fn raw_controls_require_explicit_exact_normalized_bindings() {
        use SymbolicControlHead::*;
        let mut solver = Solver::new(&Limits::default());
        let span = Span::default();
        let data = solver.concrete(Type::I64, span).unwrap();
        let other_data = solver.concrete(Type::Bool, span).unwrap();
        let reference = ControlRef(9);
        let raw = solver
            .interface(InterfaceSort::Control(reference), span)
            .unwrap();
        let symbolic = solver.symbolic_control(Sender, &[data], span).unwrap();
        assert!(solver.unify_type(raw, symbolic, span).is_err());
        assert!(solver.control_parts(raw, span).unwrap().is_none());
        let bound = solver
            .bind_control(reference, Sender, &[data], span)
            .unwrap();
        assert_eq!(raw, bound);
        solver.unify_type(raw, symbolic, span).unwrap();
        assert_eq!(
            solver.resolve_sort(bound, span).unwrap(),
            InterfaceSort::Control(reference)
        );
        assert_eq!(
            solver
                .bind_control(reference, Sender, &[data], span)
                .unwrap(),
            bound
        );
        assert!(
            solver
                .bind_control(reference, Receiver, &[data], span)
                .is_err()
        );
        assert!(
            solver
                .bind_control(reference, Sender, &[other_data], span)
                .is_err()
        );
        assert!(solver.bind_control(reference, Sender, &[], span).is_err());
        let other_reference = ControlRef(10);
        let other = solver
            .bind_control(other_reference, Sender, &[data], span)
            .unwrap();
        solver.unify_type(bound, other, span).unwrap();
        assert_eq!(
            solver.resolve_sort(other, span).unwrap(),
            InterfaceSort::Control(other_reference)
        );
        let unbound = solver
            .interface(InterfaceSort::Control(ControlRef(11)), span)
            .unwrap();
        assert!(solver.unify_type(unbound, bound, span).is_err());
        let captured = solver.bind_control(ControlRef(12), Sender, &[bound], span);
        assert!(captured.is_err());
        assert!(!solver.control_handles.contains_key(&ControlRef(12)));
    }

    #[test]
    fn symbolic_controls_preserve_rigid_binder_identity_and_ordered_arguments() {
        let mut solver = Solver::new(&Limits::default());
        let span = Span::default();
        let mut parameters = Vec::new();
        for ordinal in 0..2 {
            parameters.push(
                solver
                    .rigid(
                        BinderId {
                            declaration: 1,
                            ordinal,
                        },
                        SCALAR,
                        span,
                    )
                    .unwrap(),
            );
        }
        let head = SymbolicControlHead::TaskOutcome { declaration: 3 };
        let left = solver.symbolic_control(head, &parameters, span).unwrap();
        let same = solver.symbolic_control(head, &parameters, span).unwrap();
        assert_eq!(left, same);
        parameters.reverse();
        let reversed = solver.symbolic_control(head, &parameters, span).unwrap();
        assert!(solver.unify_type(left, reversed, span).is_err());
        let foreign = Solver::new(&Limits::default())
            .concrete(Type::I64, span)
            .unwrap();
        assert_eq!(
            solver
                .symbolic_control(SymbolicControlHead::Sender, &[foreign], span)
                .unwrap_err()
                .code,
            "G001"
        );
        solver.max_work = solver.work;
        let controls = solver.controls.len();
        assert_eq!(
            solver
                .symbolic_control(SymbolicControlHead::TaskError, &[], span)
                .unwrap_err()
                .code,
            "I900"
        );
        assert_eq!(solver.controls.len(), controls);
    }
}

#[cfg(test)]
mod dead_join_tests {
    use super::*;

    #[test]
    fn overlapping_known_buffers_survive_dead_join_without_widening_missing_floor() {
        let mut solver = Solver::new(&Limits::default());
        let span = Span::new(3, 9);
        let buffer = solver.concrete(Type::BufferI64, span).unwrap();
        let left_floor = solver.fresh_dead_row(span).unwrap();
        let right_floor = solver.fresh_dead_row(span).unwrap();
        let left = solver.push(left_floor, buffer, span).unwrap();
        let right = solver.push(right_floor, buffer, span).unwrap();
        let mut joined = solver.join_dead(left, right, span).unwrap();
        let known = solver.pop(&mut joined, span).unwrap();
        assert_eq!(solver.resolve(known, span).unwrap(), Type::BufferI64);
        let missing = solver.pop(&mut joined, span).unwrap();
        assert_eq!(
            solver.unify_type(missing, buffer, span).unwrap_err().code,
            "E0205"
        );
    }

    #[test]
    fn known_buffer_cannot_match_a_missing_dead_suffix_in_either_branch_order() {
        for reverse in [false, true] {
            let mut solver = Solver::new(&Limits::default());
            let span = Span::new(3, 9);
            let buffer = solver.concrete(Type::BufferI64, span).unwrap();
            let empty = solver.fresh_dead_row(span).unwrap();
            let full = solver.push(empty, buffer, span).unwrap();
            let (left, right) = if reverse {
                (empty, full)
            } else {
                (full, empty)
            };
            assert!(solver.join_dead(left, right, span).is_err());
        }
    }

    #[test]
    fn captured_dead_inputs_keep_touched_order_below_existing_suffix() {
        let mut solver = Solver::new(&Limits::default());
        let span = Span::default();
        let floor = solver.fresh_dead_row(span).unwrap();
        let boolean = solver.concrete(Type::Bool, span).unwrap();
        let before = solver.push(floor, boolean, span).unwrap();
        let capture = solver.begin_node_row_capture(span).unwrap();
        let mut row = before;
        assert_eq!(solver.pop(&mut row, span).unwrap(), boolean);
        let first = solver.pop(&mut row, span).unwrap();
        let second = solver.pop(&mut row, span).unwrap();
        let integer = solver.concrete(Type::I64, span).unwrap();
        let float = solver.concrete(Type::F64, span).unwrap();
        solver.unify_type(first, integer, span).unwrap();
        solver.unify_type(second, float, span).unwrap();
        let captured = solver
            .finish_node_row_capture(capture, before, span)
            .unwrap();
        let (actual_floor, inputs) = solver.split(captured, span).unwrap();
        assert_eq!(actual_floor, floor);
        assert_eq!(inputs, vec![second, first, boolean]);
        assert_eq!(row, floor);
        assert!(matches!(solver.row_step(floor, span).unwrap(),
            RowStep::Open { identity, dead: true } if identity == floor));
    }

    #[test]
    fn nested_dead_input_captures_do_not_share_phantom_operands() {
        let mut solver = Solver::new(&Limits::default());
        let span = Span::default();
        let floor = solver.fresh_dead_row(span).unwrap();
        let outer = solver.begin_node_row_capture(span).unwrap();
        let mut row = floor;
        let outer_input = solver.pop(&mut row, span).unwrap();
        let inner = solver.begin_node_row_capture(span).unwrap();
        let inner_input = solver.pop(&mut row, span).unwrap();
        let inner_row = solver.finish_node_row_capture(inner, floor, span).unwrap();
        let outer_row = solver.finish_node_row_capture(outer, floor, span).unwrap();
        assert_ne!(outer_input, inner_input);
        assert_eq!(
            solver.split(inner_row, span).unwrap(),
            (floor, vec![inner_input])
        );
        assert_eq!(
            solver.split(outer_row, span).unwrap(),
            (floor, vec![outer_input])
        );
        let mut untouched = floor;
        let next = solver.pop(&mut untouched, span).unwrap();
        assert_ne!(next, outer_input);
        assert_ne!(next, inner_input);
        assert_eq!(untouched, floor);
    }

    #[test]
    fn dead_input_capture_bounds_full_suffix_and_preserves_data_only_floor() {
        let mut solver = Solver::new(&Limits::default());
        let span = Span::default();
        let floor = solver.fresh_dead_row(span).unwrap();
        let integer = solver.concrete(Type::I64, span).unwrap();
        let before = solver.push(floor, integer, span).unwrap();
        let capture = solver.begin_node_row_capture(span).unwrap();
        let mut row = before;
        solver.pop(&mut row, span).unwrap();
        let missing = solver.pop(&mut row, span).unwrap();
        let owner = solver.concrete(Type::BufferI64, span).unwrap();
        assert!(solver.unify_type(missing, owner, span).is_err());
        let control = solver
            .interface(InterfaceSort::Control(ControlRef(0)), span)
            .unwrap();
        assert!(solver.unify_type(missing, control, span).is_err());
        solver.max_items = 1;
        assert_eq!(
            solver
                .finish_node_row_capture(capture, before, span)
                .unwrap_err()
                .code,
            "E0200"
        );
    }

    #[test]
    fn frozen_sort_identity_requires_solved_equality_not_equal_domains() {
        let mut solver = Solver::new(&Limits::default());
        let span = Span::default();
        let mut floor = solver.fresh_dead_row(span).unwrap();
        let left = solver.pop(&mut floor, span).unwrap();
        let right = solver.pop(&mut floor, span).unwrap();
        assert_eq!(
            solver.possible_types(left, span).unwrap(),
            solver.possible_types(right, span).unwrap()
        );
        assert_ne!(
            solver.sort_identity(left, span).unwrap(),
            solver.sort_identity(right, span).unwrap()
        );
        solver.unify_type(left, right, span).unwrap();
        assert_eq!(
            solver.sort_identity(left, span).unwrap(),
            solver.sort_identity(right, span).unwrap()
        );
    }
}

#[cfg(test)]
mod constructor_solver_tests {
    use super::*;
    use crate::ast::{TypeConstraint, TypeExpr, TypeParameter};
    use crate::constructors::{Catalogue, ConstructorDeclaration, ConstructorField};

    fn solver() -> Solver {
        let span = Span::default();
        let mut catalogue = Catalogue::default();
        for name in ["Box", "Other"] {
            catalogue.declarations.push(ConstructorDeclaration {
                tagged_union: false,
                name: name.into(),
                source_digest: [7; 32],
                binders: vec![TypeParameter {
                    name: "T".into(),
                    bounds: crate::ast::CapabilitySet::single(TypeConstraint::Copy),
                    span,
                }],
                fields: vec![ConstructorField {
                    name: "value".into(),
                    expression: TypeExpr::Parameter(0),
                    span,
                    name_span: span,
                    type_span: span,
                    public: true,
                }],
                span,
                public: true,
            });
        }
        catalogue
            .validate(
                &crate::type_context::RawTypeTable::legacy(),
                &Limits::default(),
            )
            .unwrap();
        Solver::with_catalogue(
            &Limits::default(),
            &crate::type_context::TypeContext::legacy(),
            &catalogue,
        )
        .unwrap()
    }

    #[test]
    fn direct_occurrence_rejects_before_linking() {
        let mut s = solver();
        let span = Span::default();
        let variable = s.fresh_type(span, SCALAR).unwrap();
        let application = s.application(0, &[variable], span).unwrap();
        assert_eq!(
            s.unify_type(variable, application, span).unwrap_err().code,
            "G002"
        );
        assert_eq!(s.type_root(variable, span).unwrap(), variable.index());
    }

    #[test]
    fn indirect_occurrence_follows_existing_substitutions() {
        let mut s = solver();
        let span = Span::default();
        let a = s.fresh_type(span, SCALAR).unwrap();
        let b = s.fresh_type(span, SCALAR).unwrap();
        let box_b = s.application(0, &[b], span).unwrap();
        s.unify_type(a, box_b, span).unwrap();
        let other_a = s.application(1, &[a], span).unwrap();
        assert_eq!(s.unify_type(b, other_a, span).unwrap_err().code, "G002");
        assert_eq!(s.type_root(b, span).unwrap(), b.index());
    }

    #[test]
    fn nominal_identity_and_rigid_children_are_exact() {
        let mut s = solver();
        let span = Span::default();
        let t = s
            .rigid(
                BinderId {
                    declaration: 0,
                    ordinal: 0,
                },
                SCALAR,
                span,
            )
            .unwrap();
        let u = s
            .rigid(
                BinderId {
                    declaration: 0,
                    ordinal: 1,
                },
                SCALAR,
                span,
            )
            .unwrap();
        let left = s.application(0, &[t], span).unwrap();
        assert_eq!(left, s.application(0, &[t], span).unwrap());
        let other = s.application(1, &[t], span).unwrap();
        assert_eq!(s.unify_type(left, other, span).unwrap_err().code, "E0205");
        let right = s.application(0, &[u], span).unwrap();
        assert_eq!(s.unify_type(left, right, span).unwrap_err().code, "G002");
        assert_eq!(s.application_fields(left, span).unwrap(), vec![t]);
        assert_eq!(s.resolve(left, span).unwrap_err().code, "G003");
    }

    #[test]
    fn malformed_handles_and_arity_are_diagnostics() {
        let mut s = solver();
        let span = Span::default();
        assert_eq!(s.application(0, &[], span).unwrap_err().code, "G001");
        assert_eq!(
            s.application(usize::MAX, &[], span).unwrap_err().code,
            "G001"
        );
        assert_eq!(
            s.application(0, &[Ty::new(u32::MAX as usize, s.owner)], span)
                .unwrap_err()
                .code,
            "G001"
        );
        assert_eq!(
            s.expression(TypeExpr::Application(usize::MAX), &[], span)
                .unwrap_err()
                .code,
            "G001"
        );
        let other = solver();
        let foreign = other.concrete(Type::I64, span).unwrap();
        assert_eq!(s.application(0, &[foreign], span).unwrap_err().code, "G001");
    }

    #[test]
    fn constructor_arguments_cannot_capture_interface_controls() {
        let mut s = solver();
        let span = Span::default();
        let control = s
            .interface(InterfaceSort::Control(ControlRef(0)), span)
            .unwrap();
        let applications = s.applications.len();
        let data_nodes = s.types.len();
        assert_eq!(
            s.application(0, &[control], span).unwrap_err().code,
            "E0205"
        );
        assert_eq!(s.applications.len(), applications);
        assert_eq!(s.types.len(), data_nodes);
        assert_eq!(
            s.resolve_sort(control, span).unwrap(),
            InterfaceSort::Control(ControlRef(0))
        );
    }

    #[test]
    fn exhausted_occurs_check_does_not_install_a_substitution() {
        let mut s = solver();
        let span = Span::default();
        let variable = s.fresh_type(span, SCALAR).unwrap();
        let ground = s.concrete(Type::I64, span).unwrap();
        let application = s.application(0, &[ground], span).unwrap();
        s.max_work = s.work + 1;
        assert_eq!(
            s.unify_type(variable, application, span).unwrap_err().code,
            "I900"
        );
        assert_eq!(s.types[variable.index()].parent, variable.index());
    }

    #[test]
    fn validated_ground_instances_decompose_into_ordered_solver_children() {
        let limits = Limits::default();
        let text = "record Box generic [T] where [T Copy] {value T} fn make()->Box[i64] effects [] {1 record.new Box[i64]}";
        let parsed = crate::parser::parse_source(
            &crate::lexer::lex(text, &limits).unwrap(),
            &limits,
            crate::check::LanguageProfile::DataTypesExperiment0,
        )
        .unwrap();
        parsed
            .constructors
            .validate_instances(&parsed.types, &limits)
            .unwrap();
        let context =
            crate::type_context::TypeContext::validate(&parsed.types, &Default::default()).unwrap();
        let mut s = Solver::with_catalogue(&limits, &context, &parsed.constructors).unwrap();
        let span = Span::default();
        let instance = parsed
            .constructors
            .instances
            .iter()
            .find(|instance| !instance.arguments.is_empty())
            .unwrap();
        let ground = s.concrete(instance.ty, span).unwrap();
        let i64_term = s.concrete(Type::I64, span).unwrap();
        let bool_term = s.concrete(Type::Bool, span).unwrap();
        let same = s
            .application(instance.constructor, &[i64_term], span)
            .unwrap();
        s.unify_type(ground, same, span).unwrap();
        let different = s
            .application(instance.constructor, &[bool_term], span)
            .unwrap();
        assert_eq!(
            s.unify_type(ground, different, span).unwrap_err().code,
            "E0205"
        );
    }
}

#[cfg(test)]
mod symbolic_atomic_interface_tests {
    use super::*;
    use crate::ast::{CapabilitySet, TypeConstraint};
    use crate::constructors::{Catalogue, Intrinsic};

    #[test]
    fn integer_binders_stay_symbolic_inside_exact_atomic_families() {
        let mut catalogue = Catalogue::default();
        catalogue.shared_source = true;
        catalogue.cpu_source = true;
        let mut solver = Solver::with_catalogue(
            &Limits::default(),
            &crate::type_context::TypeContext::legacy(),
            &catalogue,
        )
        .unwrap();
        let span = Span::default();
        let scalar = solver
            .rigid(
                BinderId {
                    declaration: 7,
                    ordinal: 0,
                },
                INTEGER,
                span,
            )
            .unwrap();
        let bounds = CapabilitySet::single(TypeConstraint::Transfer)
            .union(CapabilitySet::single(TypeConstraint::Share));
        assert!(solver.require_bounds(scalar, bounds, span).is_err());
        let process = solver
            .intrinsic_application(Intrinsic::Atomic, scalar, span)
            .unwrap();
        let thread = solver
            .intrinsic_application(Intrinsic::ThreadAtomic, scalar, span)
            .unwrap();
        assert_eq!(
            solver.intrinsic_parts(process, span).unwrap(),
            Some((Intrinsic::Atomic, scalar))
        );
        assert_eq!(
            solver.intrinsic_parts(thread, span).unwrap(),
            Some((Intrinsic::ThreadAtomic, scalar))
        );
        assert!(solver.require_bounds(process, bounds, span).is_ok());
        assert!(solver.require_bounds(thread, bounds, span).is_err());
        assert!(solver.proves_noncopy(process, span).unwrap());
        assert!(solver.proves_noncopy(thread, span).unwrap());
        for cell in [process, thread] {
            for mode in [
                crate::ast::ParameterMode::In,
                crate::ast::ParameterMode::InOut,
            ] {
                assert!(solver.require_loan_type(cell, mode, span).is_ok());
            }
        }
        assert!(!solver.proves_copy(process, span).unwrap());
        assert!(solver.require(process, NUMERIC, "numeric", span).is_err());
        assert!(solver.require(thread, INTEGER, "integer", span).is_err());
        assert!(solver.resolve(process, span).is_err());
        assert!(solver.resolve(scalar, span).is_err());
        assert!(solver.unify_type(process, thread, span).is_err());
        let same = solver
            .intrinsic_application(Intrinsic::Atomic, scalar, span)
            .unwrap();
        assert_eq!(same, process);
    }

    #[test]
    fn scalar_admission_does_not_narrow_generic_numeric_or_copy_binders() {
        let mut catalogue = Catalogue::default();
        catalogue.shared_source = true;
        catalogue.cpu_source = true;
        let mut solver = Solver::with_catalogue(
            &Limits::default(),
            &crate::type_context::TypeContext::legacy(),
            &catalogue,
        )
        .unwrap();
        let span = Span::default();
        for (ordinal, domain) in [NUMERIC, SCALAR].into_iter().enumerate() {
            let scalar = solver
                .rigid(
                    BinderId {
                        declaration: 8,
                        ordinal: ordinal as u8,
                    },
                    domain,
                    span,
                )
                .unwrap();
            assert!(
                solver
                    .intrinsic_application(Intrinsic::Atomic, scalar, span)
                    .is_err()
            );
            assert_eq!(solver.types[scalar.index()].domain, domain);
        }
        let flexible = solver.fresh_type(span, INTEGER).unwrap();
        let cell = solver
            .intrinsic_application(Intrinsic::Atomic, flexible, span)
            .unwrap();
        let i32_type = solver.concrete(Type::I32, span).unwrap();
        solver.unify_type(flexible, i32_type, span).unwrap();
        assert_eq!(
            solver.intrinsic_parts(cell, span).unwrap(),
            Some((Intrinsic::Atomic, i32_type))
        );
    }
}

#[cfg(test)]
mod frozen_source_rows_tests {
    use super::*;
    use crate::ast::{CapabilitySet, TypeConstraint};

    fn budget() -> crate::ownership::CursorBudget {
        crate::ownership::CursorBudget::new(1_000_000, 4_000_000, 64 * 1024 * 1024)
    }

    #[test]
    fn rigid_bounds_remain_symbolic_across_original_row_freeze_and_import() {
        let limits = Limits::default();
        let span = Span::default();
        let mut catalogue = crate::constructors::Catalogue::default();
        catalogue.shared_source = true;
        catalogue.cpu_source = true;
        let context = crate::type_context::TypeContext::legacy();
        let mut solver = Solver::with_catalogue(&limits, &context, &catalogue).unwrap();
        let bounds = CapabilitySet::single(TypeConstraint::Transfer)
            .union(CapabilitySet::single(TypeConstraint::Share));
        let binder = BinderId {
            declaration: 3,
            ordinal: 0,
        };
        let ty = solver.rigid_with_bounds(binder, bounds, span).unwrap();
        let row = solver.push(solver.empty(), ty, span).unwrap();
        let facts = solver
            .freeze_rows(&[row], &[ty], &mut budget(), span)
            .unwrap();
        let fact = &facts.sorts()[facts.sort_roots()[0]];
        assert!(
            matches!(fact.kind(), FrozenSort::Rigid { binder: actual, bounds: actual_bounds, .. }
            if *actual == binder && *actual_bounds == bounds)
        );
        assert_eq!(fact.capabilities(), bounds);
        let mut lower = Solver::with_catalogue(&limits, &context, &catalogue).unwrap();
        let imported = lower
            .import_frozen_sort(&facts, facts.sort_roots()[0], &mut BTreeMap::new(), span)
            .unwrap();
        assert!(lower.resolve(imported, span).is_err());
        assert!(
            lower
                .proves_capability(imported, TypeConstraint::Transfer, span)
                .unwrap()
        );
        assert!(
            lower
                .proves_capability(imported, TypeConstraint::Share, span)
                .unwrap()
        );
        assert!(!lower.proves_copy(imported, span).unwrap());
        let lower_facts = lower
            .freeze_rows(&[], &[imported], &mut budget(), span)
            .unwrap();
        assert!(
            facts
                .sorts_equal(
                    facts.sort_roots()[0],
                    &lower_facts,
                    lower_facts.sort_roots()[0],
                    &mut budget(),
                    span
                )
                .unwrap()
        );
    }

    #[test]
    fn frozen_application_and_control_keep_ordered_rigid_arguments() {
        let limits = Limits::default();
        let span = Span::default();
        let mut catalogue = crate::constructors::Catalogue::default();
        catalogue.shared_source = true;
        catalogue.cpu_source = true;
        let context = crate::type_context::TypeContext::legacy();
        let mut solver = Solver::with_catalogue(&limits, &context, &catalogue).unwrap();
        let ty = solver
            .rigid_with_bounds(
                BinderId {
                    declaration: 4,
                    ordinal: 0,
                },
                CapabilitySet::single(TypeConstraint::Integer),
                span,
            )
            .unwrap();
        let cell = solver
            .intrinsic_application(crate::constructors::Intrinsic::Atomic, ty, span)
            .unwrap();
        let control = solver
            .symbolic_control(
                SymbolicControlHead::TaskOutcome { declaration: 5 },
                &[ty],
                span,
            )
            .unwrap();
        let facts = solver
            .freeze_rows(&[], &[ty, cell, control], &mut budget(), span)
            .unwrap();
        let mut lower = Solver::with_catalogue(&limits, &context, &catalogue).unwrap();
        let mut cache = BTreeMap::new();
        let imported = facts
            .sort_roots()
            .iter()
            .map(|sort| {
                lower
                    .import_frozen_sort(&facts, *sort, &mut cache, span)
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            lower.intrinsic_parts(imported[1], span).unwrap(),
            Some((crate::constructors::Intrinsic::Atomic, imported[0]))
        );
        assert_eq!(
            lower.control_parts(imported[2], span).unwrap(),
            Some((
                SymbolicControlHead::TaskOutcome { declaration: 5 },
                vec![imported[0]]
            ))
        );
        assert!(lower.resolve(imported[0], span).is_err());
    }

    #[test]
    fn frozen_flexible_sorts_preserve_solved_equality_without_domain_sampling() {
        let limits = Limits::default();
        let span = Span::default();
        let mut solver = Solver::new(&limits);
        let left = solver.fresh_type(span, NUMERIC).unwrap();
        let same = solver.fresh_type(span, NUMERIC).unwrap();
        let distinct = solver.fresh_type(span, NUMERIC).unwrap();
        solver.unify_type(left, same, span).unwrap();
        let facts = solver
            .freeze_rows(&[], &[left, same, distinct], &mut budget(), span)
            .unwrap();
        assert_eq!(facts.sort_roots()[0], facts.sort_roots()[1]);
        assert_ne!(facts.sort_roots()[0], facts.sort_roots()[2]);
        let mut lower = Solver::new(&limits);
        let mut cache = BTreeMap::new();
        let first = lower
            .import_frozen_sort(&facts, facts.sort_roots()[0], &mut cache, span)
            .unwrap();
        let again = lower
            .import_frozen_sort(&facts, facts.sort_roots()[1], &mut cache, span)
            .unwrap();
        let other = lower
            .import_frozen_sort(&facts, facts.sort_roots()[2], &mut cache, span)
            .unwrap();
        assert_eq!(first, again);
        assert_ne!(first, other);
        assert!(lower.resolve(first, span).is_err());
        assert!(lower.resolve(other, span).is_err());
        let first_witness = lower
            .frozen_sort_import(&facts, facts.sort_roots()[0], &mut cache, span)
            .unwrap();
        let other_witness = lower
            .frozen_sort_import(&facts, facts.sort_roots()[2], &mut cache, span)
            .unwrap();
        assert_ne!(
            first_witness.source_identity(),
            other_witness.source_identity()
        );
        assert!(
            lower
                .matches_frozen_import(&facts, &first_witness, first, span)
                .unwrap()
        );
        assert!(
            !lower
                .matches_frozen_import(&facts, &first_witness, other, span)
                .unwrap()
        );
        assert!(
            !Solver::new(&limits)
                .matches_frozen_import(&facts, &first_witness, first, span)
                .unwrap()
        );
    }

    #[test]
    fn per_job_substitutions_keep_caller_rigids_and_unused_declared_bounds() {
        let limits = Limits::default();
        let span = Span::default();
        let mut source = Solver::new(&limits);
        let binder = BinderId {
            declaration: 7,
            ordinal: 0,
        };
        let unused = BinderId {
            declaration: 7,
            ordinal: 1,
        };
        let copy = CapabilitySet::single(TypeConstraint::Copy);
        let transfer_share = CapabilitySet::single(TypeConstraint::Transfer)
            .union(CapabilitySet::single(TypeConstraint::Share));
        let ty = source.rigid_with_bounds(binder, copy, span).unwrap();
        source
            .rigid_with_bounds(unused, transfer_share, span)
            .unwrap();
        let flexible = source.fresh_type(span, NUMERIC).unwrap();
        let facts = source
            .freeze_rows(&[], &[ty, flexible], &mut budget(), span)
            .unwrap();
        assert_eq!(facts.binder_bounds().get(&unused), Some(&transfer_share));
        let mut lower = Solver::new(&limits);
        let caller = lower
            .rigid_with_bounds(
                BinderId {
                    declaration: 8,
                    ordinal: 0,
                },
                copy,
                span,
            )
            .unwrap();
        let integer = lower.concrete(Type::I64, span).unwrap();
        let boolean = lower.concrete(Type::Bool, span).unwrap();
        let first_map = [(binder, caller), (unused, integer)];
        let second_map = [(binder, boolean), (unused, integer)];
        let mut first_cache = BTreeMap::new();
        let mut second_cache = BTreeMap::new();
        let first = lower
            .frozen_sort_import_instantiated(
                &facts,
                facts.sort_roots()[0],
                &mut first_cache,
                &first_map,
                span,
            )
            .unwrap();
        let second = lower
            .frozen_sort_import_instantiated(
                &facts,
                facts.sort_roots()[0],
                &mut second_cache,
                &second_map,
                span,
            )
            .unwrap();
        assert_eq!(first.sort(), caller);
        assert_eq!(second.sort(), boolean);
        assert_eq!(first.source_identity(), second.source_identity());
        assert!(!first.same_source_sort(&second));
        assert!(lower.resolve(first.sort(), span).is_err());
        let left = lower
            .frozen_sort_import_instantiated(
                &facts,
                facts.sort_roots()[1],
                &mut first_cache,
                &first_map,
                span,
            )
            .unwrap();
        let right = lower
            .frozen_sort_import_instantiated(
                &facts,
                facts.sort_roots()[1],
                &mut second_cache,
                &second_map,
                span,
            )
            .unwrap();
        assert_ne!(left.sort(), right.sort());
        assert_eq!(left.source_identity(), right.source_identity());
        assert_ne!(left.substitution_token(), right.substitution_token());
    }

    #[test]
    fn instantiated_import_proves_bounds_and_rejects_cross_job_cache() {
        let limits = Limits::default();
        let span = Span::default();
        let mut source = Solver::new(&limits);
        let binder = BinderId {
            declaration: 9,
            ordinal: 0,
        };
        let ty = source
            .rigid_with_bounds(binder, CapabilitySet::single(TypeConstraint::Copy), span)
            .unwrap();
        let facts = source.freeze_rows(&[], &[ty], &mut budget(), span).unwrap();
        let mut lower = Solver::new(&limits);
        let owner = lower.concrete(Type::BufferI64, span).unwrap();
        assert_eq!(
            lower
                .import_frozen_sort_instantiated(
                    &facts,
                    facts.sort_roots()[0],
                    &mut BTreeMap::new(),
                    &[(binder, owner)],
                    span
                )
                .unwrap_err()
                .code,
            "G002"
        );
        let integer = lower.concrete(Type::I64, span).unwrap();
        let boolean = lower.concrete(Type::Bool, span).unwrap();
        let mut cache = BTreeMap::new();
        lower
            .import_frozen_sort_instantiated(
                &facts,
                facts.sort_roots()[0],
                &mut cache,
                &[(binder, integer)],
                span,
            )
            .unwrap();
        assert_eq!(
            lower
                .import_frozen_sort_instantiated(
                    &facts,
                    facts.sort_roots()[0],
                    &mut cache,
                    &[(binder, boolean)],
                    span
                )
                .unwrap_err()
                .code,
            "G001"
        );
        assert_eq!(
            lower
                .import_frozen_sort_instantiated(
                    &facts,
                    facts.sort_roots()[0],
                    &mut BTreeMap::new(),
                    &[(binder, boolean)],
                    span
                )
                .unwrap(),
            boolean
        );
    }

    #[test]
    fn frozen_source_graph_rejects_foreign_sorts_and_precharges_empty_budget() {
        let limits = Limits::default();
        let span = Span::default();
        let mut solver = Solver::new(&limits);
        let foreign = Solver::new(&limits).concrete(Type::I64, span).unwrap();
        assert_eq!(
            solver
                .freeze_rows(&[], &[foreign], &mut budget(), span)
                .unwrap_err()
                .code,
            "G001"
        );
        let ty = solver.concrete(Type::I64, span).unwrap();
        assert!(
            solver
                .freeze_rows(
                    &[],
                    &[ty],
                    &mut crate::ownership::CursorBudget::new(0, 0, 0),
                    span
                )
                .is_err()
        );
    }
}
