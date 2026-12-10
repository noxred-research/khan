//! Invocation-local universal equations. Rigid types remain in the inference
//! arena; these tuples contain no concrete representative or kernel identities.
use super::*;

use crate::check::cpu_control_relations::{
    self as control, ChannelControlKind, ControlHeader, ControlSemantics, ControlWorker,
    LocalCaptureIdentity, TaskControlKind,
};
pub(super) use crate::check::cpu_control_relations::{
    ControlIdentity, ControlScope, ControlValue, EnvelopeDataSlot, EnvelopePath,
};

#[path = "source_logical_captures.rs"]
mod source_logical_captures;

#[path = "source_bottom_keys.rs"]
mod source_bottom_keys;
#[path = "source_control_transactions.rs"]
mod source_control_transactions;
#[path = "source_frozen_roots.rs"]
mod source_frozen_roots;
#[path = "source_joint.rs"]
mod source_joint;
#[path = "source_joint_types.rs"]
mod source_joint_types;
#[path = "source_task_custody.rs"]
mod source_task_custody;
#[path = "source_whole_control_helpers.rs"]
mod source_whole_control_helpers;
use source_task_custody::{CpuSourceInheritedCaptureFrame, CpuSourceTaskCompletion};
#[path = "source_value_freezer.rs"]
mod source_value_freezer;
use source_value_freezer::freeze_source_value_with_logical;
#[path = "source_input_outcomes.rs"]
mod source_input_outcomes;
pub(crate) use source_input_outcomes::CpuOriginalInputOutcomeEntryAnchor;
#[path = "source_call.rs"]
mod source_call;
pub(crate) use source_call::{
    CpuSymbolicBottomSourceCallArguments, CpuSymbolicDescriptorSourceCallTransport,
};
#[path = "source_native_invocation_finish.rs"]
mod source_native_invocation_finish;

#[path = "source_known_control_exit.rs"]
mod source_known_control_exit;
#[path = "source_world_fork.rs"]
mod source_world_fork;
pub(crate) use source_known_control_exit::CpuSourceKnownControlExit;
#[path = "source_queue_ports.rs"]
mod source_queue_ports;
use source_bottom_keys::{SourceBottomKeys, source_bottom_metadata, source_bottom_root};
pub(super) use source_control_transactions::{
    SourceCaptureImportReceipt, SourceDeclaredControlReceipt, SourceRecordedControlReceipt,
};
use source_frozen_roots::{
    FrozenSourceRootRelation, FrozenSourceRootSummary, FrozenWorkerCallExit,
};
pub(in crate::check::shared_templates) use source_joint::CpuOriginalSourceAlpha;
use source_joint::{
    CpuOriginalFrozenWorldSidecars, original_joint_cost_fault, original_joint_fault,
};
pub(crate) use source_joint::{CpuOriginalJointBoundary, CpuOriginalJointPairKey};
pub(crate) use source_joint_types::{CpuOriginalJointTypes, CpuOriginalSourceValueMetadata};
#[path = "source_return_bindings.rs"]
mod source_return_bindings;
pub(crate) use source_return_bindings::CpuSourceReturnPacket;
#[path = "source_call_values.rs"]
mod source_call_values;
pub(crate) use source_call_values::{
    CpuSymbolicNativeSourceCallValue, CpuSymbolicNativeSourceCallValueKind,
};
#[path = "source_control_type_history.rs"]
mod source_control_type_history;
pub(in crate::check::shared_templates) use source_control_type_history::{
    CpuPortableControlLane, CpuSourceControlSelectedPhase, CpuSourceControlTypeHistory,
    CpuStampedControlTypeKind, CpuStampedControlTypePort, CpuStampedControlTypes,
};
#[path = "source_control_sort_ports.rs"]
mod source_control_sort_ports;
pub(in crate::check::shared_templates) use source_control_sort_ports::CpuPortableWorkerTypeEvidence;

#[derive(Clone, Debug)]
pub(crate) struct CpuSymbolicQueueValue(Value, std::rc::Rc<CpuOriginalSourceValueMetadata>);
impl PartialEq for CpuSymbolicQueueValue {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl Eq for CpuSymbolicQueueValue {}
impl std::hash::Hash for CpuSymbolicQueueValue {
    // This is an exact private issuing descriptor, NOT a portable key. Contract
    // equality excludes templates; source rows use their actual joint graph.
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        state.write_u8(0);
    }
}
impl o::CpuWholeCallAlpha for CpuSymbolicQueueValue {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        self.1.cpu_alpha(io)
    }
    fn cpu_alpha_copy_cost(&self) -> Result<(usize, usize), o::CursorError> {
        let units = self.0.count();
        let bytes = units
            .checked_mul(256)
            .and_then(|n| n.checked_add(std::mem::size_of::<Self>()))
            .ok_or_else(|| o::CursorError {
                code: "O300",
                message: "typed queue template copy metadata overflow".into(),
            })?;
        Ok((
            units.checked_add(1).ok_or_else(|| o::CursorError {
                code: "O300",
                message: "typed queue template work overflow".into(),
            })?,
            bytes,
        ))
    }
}

impl Lower<'_> {
    fn cpu_record_original_inherited_aggregate(
        &mut self,
        world: &mut World,
        origin: &o::CpuInheritedOrigin,
        mode: InputKind,
        value: &Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !Self::source_affine(value) {
            return Ok(());
        }
        self.charge(
            value
                .count()
                .saturating_add(origin.control_path.len())
                .saturating_add(origin.projection.len())
                .saturating_add(1),
            span,
        )?;
        let schema = Shape::of(value);
        if let Some((old_mode, old_schema)) =
            world.cpu.source_inherited_aggregate_entries.get(origin)
        {
            if *old_mode != mode || *old_schema != schema {
                return Err(error(
                    "original inherited aggregate entry changed its exact mode or selected schema",
                    span,
                ));
            }
            return Ok(());
        }
        world
            .cpu
            .source_inherited_aggregate_entries
            .insert(origin.clone(), (mode, schema));
        Ok(())
    }

    fn bind_source_inherited_aggregate_inputs(
        &mut self,
        world: &mut World,
        declaration: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        #[allow(clippy::too_many_arguments)]
        fn bind(
            lower: &mut Lower<'_>,
            world: &mut World,
            value: &mut Value,
            origin: &o::CpuInheritedOrigin,
            mode: InputKind,
            declaration: usize,
            depth: usize,
            span: Span,
        ) -> Result<(), Diagnostic> {
            if depth >= lower.limits.max_depth.min(128) {
                return Err(error(
                    "inherited logical input structural depth exhausted",
                    span,
                ));
            }
            match &mut value.data {
                Data::Record(values) => {
                    let mut fields = Vec::new();
                    lower.reserve_nodes(&mut fields, values.len(), values.len(), span)?;
                    for (field, value) in values.iter_mut().enumerate() {
                        let mut child = origin.clone();
                        lower.charge(
                            child
                                .control_path
                                .len()
                                .saturating_add(child.projection.len())
                                .saturating_add(1),
                            span,
                        )?;
                        child.projection.try_reserve(1).map_err(|_| {
                            error("inherited aggregate path reservation failed", span)
                        })?;
                        child.projection.push(LoanPathStep::RecordField(field));
                        bind(
                            lower,
                            world,
                            value,
                            &child,
                            mode,
                            declaration,
                            depth + 1,
                            span,
                        )?;
                        if Lower::source_affine(value) {
                            fields.push((
                                field,
                                value
                                    .aggregate_root
                                    .as_ref()
                                    .ok_or_else(|| {
                                        error(
                                            "inherited affine child lost its original entry root",
                                            span,
                                        )
                                    })?
                                    .clone(),
                            ));
                        }
                    }
                    let (entries, bytes) = lower
                        .source_root_frame(world, span)?
                        .copy_cost()
                        .map_err(|cause| cursor_error(cause, span))?;
                    lower
                        .budget
                        .charge_metadata(entries, entries, bytes)
                        .map_err(|cause| cursor_error(cause, span))?;
                    lower.charge(
                        value
                            .count()
                            .saturating_add(fields.len())
                            .saturating_add(origin.control_path.len())
                            .saturating_add(origin.projection.len()),
                        span,
                    )?;
                    let receipt = CpuSymbolicInheritedAggregateInputSource {
                        source: lower.source,
                        declaration,
                        origin: origin.clone(),
                        mode,
                        fields: fields.iter().map(|(field, _)| *field).collect(),
                        frame: lower.source_root_frame(world, span)?.clone(),
                        _selection: Shape::of(value),
                    };
                    let root = world
                        .cursor
                        .actual_mut(span)?
                        .symbolic_cpu_aggregate_inherited_input_at(
                            &receipt,
                            &fields,
                            &mut lower.budget,
                        )
                        .map_err(|cause| cursor_error(cause, span))?;
                    value.root = lower.source_inherited_aggregate_lifetime(world, &root, span)?;
                    lower.source_sync_value_roots(world, value, root, span)?;
                }
                Data::Leaf(leaf) if !leaf.copy => {
                    let (entries, bytes) = lower
                        .source_root_frame(world, span)?
                        .copy_cost()
                        .map_err(|cause| cursor_error(cause, span))?;
                    lower
                        .budget
                        .charge_metadata(entries, entries, bytes)
                        .map_err(|cause| cursor_error(cause, span))?;
                    let frame = lower.source_root_frame(world, span)?.clone();
                    value.aggregate_root = Some(
                        world
                            .cursor
                            .actual_mut(span)?
                            .symbolic_cpu_aggregate_leaf(&frame, leaf.place, &mut lower.budget)
                            .map_err(|cause| cursor_error(cause, span))?,
                    );
                }
                Data::Copy | Data::Leaf(_) => {}
                Data::Control(_) => {
                    return Err(error(
                        "inherited data aggregate cannot hide an affine control",
                        span,
                    ));
                }
            }
            Ok(())
        }
        let mut latent = std::mem::take(&mut world.cpu.latent);
        for (origin, value) in &mut latent {
            if !Self::source_affine(value) {
                continue;
            }
            let (mode, schema) = world
                .cpu
                .source_inherited_aggregate_entries
                .get(origin)
                .ok_or_else(|| {
                    error(
                        "inherited aggregate has no original typed source entry receipt",
                        span,
                    )
                })?;
            if Shape::of(value) != *schema {
                return Err(error(
                    "inherited aggregate changed before its original source entry was sealed",
                    span,
                ));
            }
            let mode = *mode;
            bind(self, world, value, origin, mode, declaration, 0, span)?;
        }
        world.cpu.latent = latent;
        Ok(())
    }

    fn source_inherited_aggregate_lifetime(
        &mut self,
        world: &World,
        root: &o::CpuSymbolicValueRoot,
        span: Span,
    ) -> Result<Term, Diagnostic> {
        let o::CpuSymbolicProducerInput::Entry {
            coordinate: o::CpuSymbolicEntryCoordinate::Inherited(origin),
            ..
        } = root.input()
        else {
            return Err(error(
                "original inherited aggregate has no genuine inherited entry coordinate",
                span,
            ));
        };
        let origins = world
            .cursor
            .actual(span)?
            .symbolic_cpu_inherited_origins(&mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let index = origins.get(origin).copied().ok_or_else(|| {
            error(
                "original inherited aggregate lost its actual registered origin lifetime",
                span,
            )
        })?;
        Ok(Lifetime::CpuCapture(index).into())
    }
}

impl Lower<'_> {
    fn source_check_aggregate_capture(
        &mut self,
        world: &World,
        value: &Value,
        scope: Option<regions::ControlScope>,
        mode: ParameterMode,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !matches!(mode, ParameterMode::In | ParameterMode::InOut) {
            return Ok(());
        }
        if let Some(root) = &value.aggregate_root {
            let scope = scope.ok_or_else(|| {
                error(
                    "borrowed aggregate capture lacks its active lexical scope",
                    span,
                )
            })?;
            let region = world
                .cpu
                .regions
                .get(&scope)
                .ok_or_else(|| {
                    error(
                        "aggregate capture lost its actual lexical scope region",
                        span,
                    )
                })?
                .0;
            world
                .cursor
                .actual(span)?
                .check_symbolic_cpu_value_root_capture(root, region, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
        } else if world.cpu.source_root_frame_present() && matches!(value.data, Data::Record(_)) {
            return Err(error(
                "aggregate capture lost its authentic logical owner",
                span,
            ));
        }
        Ok(())
    }
}

impl Lower<'_> {
    pub(super) fn cpu_record_value_retirements(
        &mut self,
        world: &mut World,
        value: &Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.cpu_record_value_physical_retirements(world, value, span)?;
        if let Some(root) = &value.aggregate_root {
            self.source_record_aggregate_role(world, root, self.region, span)?;
        }
        Ok(())
    }
}

pub(super) type CaptureOrigin = control::CaptureOrigin<SourceConditionalEnvelope>;
pub(super) type ControlEnvelope = control::ControlEnvelope<SourceConditionalEnvelope>;
type ControlSlot = control::ControlSlot<Ty, Value, SourceConditionalEnvelope>;
type PendingControlPack =
    control::PendingControlPack<Ty, UniversalWorker, Value, SourceConditionalEnvelope>;
type ControlPacket = control::ControlPacket<Ty, UniversalWorker, Value, SourceConditionalEnvelope>;
pub(super) type ControlEntry =
    control::ControlEntry<Ty, UniversalWorker, Value, SourceConditionalEnvelope>;
pub(super) type JointControlResult = control::JointControlResult<Ty, SourceConditionalEnvelope>;
pub(super) type JointControlSummary =
    control::FrozenControlSummary<Ty, UniversalWorker, FrozenSourceData, SourceConditionalEnvelope>;
type SourceControlFlow =
    control::ControlFlowState<Ty, UniversalWorker, Value, SourceConditionalEnvelope>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorkerExitKind {
    Failed,
    Cancelled,
    Domain,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WorkerFailureOrigin {
    pub(super) program: o::CpuSymbolicSourceProgram,
    pub(super) declaration: usize,
    pub(super) requested: WorkerExitKind,
    pub(super) phase: WorkerBoundaryPhase,
    pub(super) span: Span,
}
#[derive(Clone, Debug)]
pub(super) struct WorkerCallExit {
    pub(super) kind: Option<WorkerExitKind>,
    pub(super) origin: Option<WorkerFailureOrigin>,
    pub(super) roots: SourceRootSummary,
    pub(super) replay: o::CpuSymbolicRootReplay,
}

impl PartialEq for WorkerCallExit {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind && self.origin == other.origin && self.roots == other.roots
    }
}
impl Eq for WorkerCallExit {}

#[derive(Clone, Debug, PartialEq, Eq)]
enum WorkerJobExit {
    PrestartCancelled,
    Running(WorkerCallExit),
}
impl WorkerJobExit {
    fn kind(&self) -> Option<WorkerExitKind> {
        match self {
            Self::PrestartCancelled => Some(WorkerExitKind::Cancelled),
            Self::Running(exit) => exit.kind,
        }
    }
    fn count(&self) -> usize {
        match self {
            Self::PrestartCancelled => 1,
            Self::Running(exit) => exit.roots.count().saturating_add(1),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::check::shared_templates) enum FrozenWorkerJobExit {
    PrestartCancelled,
    Running(FrozenWorkerCallExit),
}
impl FrozenWorkerJobExit {
    fn count(&self) -> usize {
        match self {
            Self::PrestartCancelled => 1,
            Self::Running(exit) => exit.roots.count().saturating_add(1),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorkerBoundaryPhase {
    LoopFuel,
    Preflight,
    Committed,
    Trap,
    OutputAck,
    Callee,
    Cleanup,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum WorkerRetirement {
    Owner {
        place: Place,
        region: Region,
    },
    Loan {
        loan: LoanId,
        region: Region,
    },
    Aggregate {
        root: o::CpuSymbolicValueRoot,
        region: Region,
    },
    Control {
        control: ControlValue,
        region: Region,
    },
    Region(Region),
    Scope(ControlScope),
}

pub(super) struct WorkerBoundary {}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FrozenSourceLogicalRoot {
    binding: usize,
    loan: Option<usize>,
    mode: InputKind,
    region: usize,
    parents: Vec<(usize, Option<usize>, InputKind, usize)>,
}
impl FrozenSourceLogicalRoot {
    fn count(&self) -> usize {
        self.parents.len().saturating_add(1).saturating_mul(4)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct WorkerBoundaryFreezer {
    control: control::ControlSummaryFreezer,
    regions: BTreeMap<Region, usize>,
    logical_bindings: Vec<o::CpuProducerInstance>,
    logical_loans: Vec<o::CpuLogicalLoanKey>,
    bottom: SourceBottomKeys,
}

fn source_logical_binding(
    keys: &mut Vec<o::CpuProducerInstance>,
    binding: &o::CpuProducerInstance,
) -> Result<usize, Diagnostic> {
    if let Some(index) = keys.iter().position(|actual| actual == binding) {
        return Ok(index);
    }
    keys.try_reserve(1).map_err(|_| {
        error(
            "logical binding alpha registry reservation failed",
            Span::default(),
        )
    })?;
    let index = keys.len();
    keys.push(binding.clone());
    Ok(index)
}
fn source_logical_loan(
    keys: &mut Vec<o::CpuLogicalLoanKey>,
    loan: Option<&o::CpuLogicalLoanKey>,
) -> Result<Option<usize>, Diagnostic> {
    let Some(loan) = loan else {
        return Ok(None);
    };
    if let Some(index) = keys.iter().position(|actual| actual == loan) {
        return Ok(Some(index));
    }
    keys.try_reserve(1).map_err(|_| {
        error(
            "logical loan alpha registry reservation failed",
            Span::default(),
        )
    })?;
    let index = keys.len();
    keys.push(loan.clone());
    Ok(Some(index))
}
fn source_logical_region(keys: &mut BTreeMap<Region, usize>, region: Region) -> usize {
    let next = keys.len();
    *keys.entry(region).or_insert(next)
}
fn freeze_source_logical_root(
    root: &o::CpuSymbolicValueRoot,
    bindings: &mut Vec<o::CpuProducerInstance>,
    loans: &mut Vec<o::CpuLogicalLoanKey>,
    regions: &mut BTreeMap<Region, usize>,
) -> Result<FrozenSourceLogicalRoot, Diagnostic> {
    let binding = source_logical_binding(bindings, root.binding())?;
    let loan = source_logical_loan(loans, root.loan())?;
    let region = source_logical_region(regions, root.binding_context().region());
    let mut parents = Vec::new();
    let mut parent = root.parent();
    while let Some(root) = parent {
        if parents.len() >= 256 {
            return Err(error(
                "logical source ancestor depth exhausted",
                Span::default(),
            ));
        }
        let binding = source_logical_binding(bindings, root.binding())?;
        let loan = source_logical_loan(loans, root.loan())?;
        let region = source_logical_region(regions, root.binding_context().region());
        parents.try_reserve(1).map_err(|_| {
            error(
                "logical source ancestor snapshot reservation failed",
                Span::default(),
            )
        })?;
        parents.push((binding, loan, root.mode(), region));
        parent = root.parent();
    }
    Ok(FrozenSourceLogicalRoot {
        binding,
        loan,
        mode: root.mode(),
        region,
        parents,
    })
}
impl WorkerBoundaryFreezer {
    fn region(&mut self, region: Region) -> usize {
        source_logical_region(&mut self.regions, region)
    }
    fn freeze_value(&mut self, value: Value) -> Result<FrozenSourceData, Diagnostic> {
        freeze_source_value_with_logical(
            value,
            &mut self.control,
            &mut self.logical_bindings,
            &mut self.logical_loans,
            &mut self.regions,
            &mut self.bottom,
        )
    }
    fn freeze_logical_root(
        &mut self,
        root: &o::CpuSymbolicValueRoot,
    ) -> Result<FrozenSourceLogicalRoot, Diagnostic> {
        freeze_source_logical_root(
            root,
            &mut self.logical_bindings,
            &mut self.logical_loans,
            &mut self.regions,
        )
    }
    // Observation engine consumes these exact original positions. It must
    // reject an absent root/loan/region, never infer or allocate another binder.
    fn observation_keys(&self) -> o::CpuSymbolicObservationKeys<'_> {
        o::CpuSymbolicObservationKeys {
            control: &self.control,
            logical_bindings: &self.logical_bindings,
            logical_loans: &self.logical_loans,
            regions: &self.regions,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FrozenWorkerRetirement {
    Owner {
        place: usize,
        region: usize,
    },
    Loan {
        loan: usize,
        region: usize,
    },
    Aggregate {
        root: FrozenSourceLogicalRoot,
        region: usize,
    },
    Control {
        control: ControlValue,
        region: usize,
    },
    Region(usize),
    Scope(ControlScope),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FrozenSourceControlBoundary {
    core: control::FrozenControlBoundary<
        Ty,
        UniversalWorker,
        FrozenSourceData,
        SourceConditionalEnvelope,
    >,
    stack: Vec<FrozenSourceData>,
    locals: Vec<(String, FrozenSourceData)>,
    messages: Vec<(ControlIdentity, FrozenSourceData)>,
    latent: Vec<(o::CpuInheritedOrigin, FrozenSourceData)>,
    pending_exits: Vec<(ControlIdentity, FrozenWorkerJobExit)>,
    call_exit: Option<FrozenWorkerCallExit>,
    data_births: Vec<(usize, Option<ControlScope>)>,
    loan_births: Vec<(usize, Option<ControlScope>)>,
    data_roles: Vec<(usize, Option<ControlScope>)>,
    loan_roles: Vec<(usize, Option<ControlScope>)>,
    control_roles: Vec<(ControlIdentity, Option<ControlScope>)>,
    regions: Vec<(ControlScope, usize, usize)>,
    scopes: Vec<(String, ControlScope)>,
    retirements: Vec<FrozenWorkerRetirement>,
    invocation_region: Option<usize>,
}

impl FrozenSourceControlBoundary {
    fn count(&self) -> usize {
        let worker = |worker: &UniversalWorker| {
            worker
                .parameters
                .len()
                .saturating_add(worker.inputs.len())
                .saturating_add(worker.outputs.len())
                .saturating_add(worker.modes.len())
                .saturating_add(worker.relations.iter().fold(2usize, |cost, relation| {
                    cost.saturating_add(1)
                        .saturating_add(relation.as_ref().map_or(0, |relation| relation.path.len()))
                }))
        };
        self.core
            .count_tokens(FrozenSourceData::count, worker)
            .saturating_add(
                self.stack
                    .iter()
                    .fold(0usize, |cost, value| cost.saturating_add(value.count())),
            )
            .saturating_add(self.locals.iter().fold(0usize, |cost, (name, value)| {
                cost.saturating_add(name.len())
                    .saturating_add(value.count())
            }))
            .saturating_add(self.messages.iter().fold(0usize, |cost, (_, value)| {
                cost.saturating_add(1).saturating_add(value.count())
            }))
            .saturating_add(self.latent.iter().fold(0usize, |cost, (origin, value)| {
                cost.saturating_add(3)
                    .saturating_add(origin.control_path.len())
                    .saturating_add(origin.projection.len())
                    .saturating_add(value.count())
            }))
            .saturating_add(self.pending_exits.iter().fold(0usize, |cost, (_, exit)| {
                cost.saturating_add(exit.count()).saturating_add(1)
            }))
            .saturating_add(
                self.call_exit
                    .as_ref()
                    .map_or(0, |exit| exit.roots.count().saturating_add(1)),
            )
            .saturating_add(self.data_births.len().saturating_mul(2))
            .saturating_add(self.loan_births.len().saturating_mul(2))
            .saturating_add(self.data_roles.len().saturating_mul(2))
            .saturating_add(self.loan_roles.len().saturating_mul(2))
            .saturating_add(self.control_roles.len().saturating_mul(2))
            .saturating_add(self.regions.len().saturating_mul(3))
            .saturating_add(self.scopes.iter().fold(0usize, |cost, (name, _)| {
                cost.saturating_add(name.len()).saturating_add(1)
            }))
            .saturating_add(self.retirements.len().saturating_mul(3))
            .saturating_add(1)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CpuSymbolicExternalJobEntry {
    boundary: std::rc::Rc<FrozenSourceControlBoundary>,
    keys: WorkerBoundaryFreezer,
    envelopes: SourceConditionalOrigins,
    units: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CpuSymbolicExternalJobContract {
    declaration: usize,
    selected: ControlIdentity,
    entry: std::rc::Rc<FrozenSourceControlBoundary>,
    current: FrozenSourceControlBoundary,
}

impl CpuSymbolicExternalJobContract {
    pub(crate) fn count(&self) -> usize {
        self.entry
            .count()
            .saturating_add(self.current.count())
            .saturating_add(2)
    }
}

impl std::hash::Hash for CpuSymbolicExternalJobContract {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // The complete immutable graph decides equality. No digest or header
        // can substitute for that exact contract comparison.
        state.write_u8(0);
    }
}

impl Lower<'_> {
    pub(super) fn cpu_freeze_control_boundary(
        &mut self,
        world: &World,
        keys: &mut WorkerBoundaryFreezer,
        span: Span,
    ) -> Result<FrozenSourceControlBoundary, Diagnostic> {
        self.charge(
            world
                .cpu
                .source_state_count()
                .saturating_add(world.cpu_retirements.len())
                .saturating_add(
                    world
                        .stack
                        .iter()
                        .chain(world.locals.values())
                        .map(Value::count)
                        .sum::<usize>(),
                )
                .saturating_add(world.inputs.iter().map(Value::count).sum::<usize>()),
            span,
        )?;
        keys.seed_logical_captures(world, &mut self.budget, span)?;
        self.budget
            .charge_metadata(
                0,
                0,
                world
                    .locals
                    .keys()
                    .chain(world.cpu_scopes.keys())
                    .map(String::len)
                    .sum(),
            )
            .map_err(|cause| cursor_error(cause, span))?;
        let inputs = if self.source.profile.is_cpu() {
            world.cpu.source_data_inputs.clone()
        } else {
            world
                .inputs
                .iter()
                .enumerate()
                .map(|(ordinal, value)| (ordinal, value.clone()))
                .collect()
        };
        let retained = world
            .cpu
            .pending
            .iter()
            .map(|(identity, (scope, pack))| (*identity, *scope, pack.clone()))
            .collect();
        let core = {
            let WorkerBoundaryFreezer {
                control,
                regions,
                logical_bindings,
                logical_loans,
                bottom,
            } = keys;
            world.cpu.core.freeze_boundary(
                inputs,
                retained,
                control,
                |value, control| {
                    freeze_source_value_with_logical(
                        value,
                        control,
                        logical_bindings,
                        logical_loans,
                        regions,
                        bottom,
                    )
                },
                span,
            )?
        };
        let stack = world
            .stack
            .iter()
            .cloned()
            .map(|value| keys.freeze_value(value))
            .collect::<Result<_, _>>()?;
        let locals = world
            .locals
            .iter()
            .map(|(name, value)| Ok((name.clone(), keys.freeze_value(value.clone())?)))
            .collect::<Result<_, Diagnostic>>()?;
        let messages = world
            .cpu
            .messages
            .iter()
            .map(|(identity, value)| {
                Ok((
                    keys.control.identity(*identity),
                    keys.freeze_value(value.clone())?,
                ))
            })
            .collect::<Result<_, Diagnostic>>()?;
        let latent = world
            .cpu
            .latent
            .iter()
            .map(|(origin, value)| Ok((origin.clone(), keys.freeze_value(value.clone())?)))
            .collect::<Result<_, Diagnostic>>()?;
        let data_births = world
            .cpu
            .data_births
            .iter()
            .map(|(place, scope)| {
                (
                    keys.control.data(u64::from(place.0)),
                    scope.map(|scope| keys.control.scope(scope)),
                )
            })
            .collect();
        let loan_births = world
            .cpu
            .loan_births
            .iter()
            .map(|(loan, scope)| {
                (
                    keys.control.loan(u64::from(loan.0)),
                    scope.map(|scope| keys.control.scope(scope)),
                )
            })
            .collect();
        let data_roles = world
            .cpu
            .data_roles
            .iter()
            .map(|(place, scope)| {
                (
                    keys.control.data(u64::from(place.0)),
                    scope.map(|scope| keys.control.scope(scope)),
                )
            })
            .collect();
        let loan_roles = world
            .cpu
            .loan_roles
            .iter()
            .map(|(loan, scope)| {
                (
                    keys.control.loan(u64::from(loan.0)),
                    scope.map(|scope| keys.control.scope(scope)),
                )
            })
            .collect();
        let control_roles = world
            .cpu
            .control_roles
            .iter()
            .map(|(identity, scope)| {
                (
                    keys.control.identity(*identity),
                    scope.map(|scope| keys.control.scope(scope)),
                )
            })
            .collect();
        let invocation_region = world
            .cpu
            .invocation_region
            .map(|region| keys.region(region));
        let regions = world
            .cpu
            .regions
            .iter()
            .map(|(scope, (region, parent))| {
                (
                    keys.control.scope(*scope),
                    keys.region(*region),
                    keys.region(*parent),
                )
            })
            .collect();
        let scopes = world
            .cpu_scopes
            .iter()
            .map(|(name, scope)| (name.clone(), keys.control.scope(*scope)))
            .collect();
        let retirements = world
            .cpu_retirements
            .iter()
            .map(|role| {
                Ok(match role {
                    WorkerRetirement::Owner { place, region } => FrozenWorkerRetirement::Owner {
                        place: keys.control.data(u64::from(place.0)),
                        region: keys.region(*region),
                    },
                    WorkerRetirement::Loan { loan, region } => FrozenWorkerRetirement::Loan {
                        loan: keys.control.loan(u64::from(loan.0)),
                        region: keys.region(*region),
                    },
                    WorkerRetirement::Aggregate { root, region } => {
                        FrozenWorkerRetirement::Aggregate {
                            root: keys.freeze_logical_root(root)?,
                            region: keys.region(*region),
                        }
                    }
                    WorkerRetirement::Control { control, region } => {
                        FrozenWorkerRetirement::Control {
                            control: ControlValue {
                                identity: control.identity.map(|id| keys.control.identity(id)),
                                alternative: control.alternative,
                                pending: control.pending.map(|id| keys.control.identity(id)),
                            },
                            region: keys.region(*region),
                        }
                    }
                    WorkerRetirement::Region(region) => {
                        FrozenWorkerRetirement::Region(keys.region(*region))
                    }
                    WorkerRetirement::Scope(scope) => {
                        FrozenWorkerRetirement::Scope(keys.control.scope(*scope))
                    }
                })
            })
            .collect::<Result<_, Diagnostic>>()?;
        let pending_exits = world
            .cpu
            .pending_exits
            .iter()
            .map(|(identity, exit)| {
                Ok((
                    keys.control.identity(*identity),
                    FrozenWorkerJobExit::freeze(exit, &mut self.budget)
                        .map_err(|cause| cursor_error(cause, span))?,
                ))
            })
            .collect::<Result<Vec<_>, Diagnostic>>()?;
        let call_exit = world
            .cpu_call_exit
            .as_ref()
            .map(|exit| {
                FrozenWorkerCallExit::freeze(exit, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))
            })
            .transpose()?;
        Ok(FrozenSourceControlBoundary {
            core,
            stack,
            locals,
            messages,
            latent,
            data_births,
            loan_births,
            data_roles,
            loan_roles,
            control_roles,
            regions,
            scopes,
            retirements,
            invocation_region,
            pending_exits,
            call_exit,
        })
    }
}

impl Lower<'_> {
    fn cpu_begin_external_job_entry(
        &mut self,
        world: &mut World,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu()
            || !world
                .inputs
                .iter()
                .any(|value| matches!(value.data, Data::Control(_)))
        {
            return Ok(());
        }
        self.source_root_frame(world, span)?;
        if world.cpu.external_job_entry.is_some() {
            return Err(error("external job entry graph was already captured", span));
        }
        let envelopes = self.cpu_bottom_conditional_origins(world, span)?;
        let mut keys = self.seeded_boundary_keys(world, span)?;
        let boundary = self.cpu_freeze_control_boundary(world, &mut keys, span)?;
        // Eight alpha maps plus lexical-region coordinates are bounded by
        // the complete frozen graph that introduced all of their keys.
        let units = boundary
            .count()
            .saturating_mul(9)
            .saturating_add(envelopes.source_count());
        self.budget
            .charge_metadata(units, units, units.saturating_mul(64))
            .map_err(|cause| cursor_error(cause, span))?;
        world.cpu.external_job_entry = Some(std::rc::Rc::new(CpuSymbolicExternalJobEntry {
            boundary: std::rc::Rc::new(boundary),
            keys,
            envelopes,
            units,
        }));
        Ok(())
    }
}

impl Lower<'_> {
    pub(super) fn cpu_record_retirement(
        &mut self,
        world: &mut World,
        role: WorkerRetirement,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu() || !self.cpu_recording {
            return Ok(());
        }
        self.charge(world.cpu_retirements.len().saturating_add(1), span)?;
        if !world
            .cpu_retirements
            .iter()
            .any(|existing| match (existing, &role) {
                (
                    WorkerRetirement::Aggregate { root: left, .. },
                    WorkerRetirement::Aggregate { root: right, .. },
                ) => left.binding() == right.binding(),
                _ => existing == &role,
            })
        {
            world.cpu_retirements.try_reserve(1).map_err(|_| {
                Diagnostic::new(
                    "O300",
                    "universal CPU lexical retirement staging allocation failed",
                    span,
                )
            })?;
            world.cpu_retirements.push(role);
        }
        Ok(())
    }

    fn cpu_loan_retirement_region(
        &mut self,
        world: &World,
        loan: LoanId,
        span: Span,
    ) -> Result<Region, Diagnostic> {
        self.charge(world.cpu_retirements.len().saturating_add(1), span)?;
        if let Some(region) = world
            .cpu_retirements
            .iter()
            .rev()
            .find_map(|role| match role {
                WorkerRetirement::Loan {
                    loan: original,
                    region,
                } if *original == loan => Some(*region),
                _ => None,
            })
        {
            return Ok(region);
        }
        world
            .cursor
            .actual(span)?
            .symbolic_cpu_loan_region(loan, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))
    }

    pub(super) fn cpu_record_moved_loan_retirement(
        &mut self,
        world: &mut World,
        from: LoanId,
        to: LoanId,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu() || !self.cpu_recording {
            return Ok(());
        }
        let region = world
            .cursor
            .actual(span)?
            .symbolic_cpu_loan_region(to, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        world.cpu.record_loan_move(from, to);
        self.cpu_record_retirement(world, WorkerRetirement::Loan { loan: to, region }, span)
    }

    pub(super) fn cpu_record_value_physical_retirements(
        &mut self,
        world: &mut World,
        value: &Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu() || !self.cpu_recording {
            return Ok(());
        }
        match &value.data {
            Data::Control(control) => {
                self.charge(world.cpu_retirements.len().saturating_add(1), span)?;
                if world.cpu_retirements.iter().any(|role| {
                    matches!(role,
                    WorkerRetirement::Control { control: original, .. }
                        if original.identity == control.identity)
                }) {
                    return Ok(());
                }
                self.cpu_record_retirement(
                    world,
                    WorkerRetirement::Control {
                        control: control.clone(),
                        region: self.region,
                    },
                    span,
                )?;
            }
            Data::Record(fields) => {
                for field in fields {
                    self.cpu_record_value_physical_retirements(world, field, span)?;
                }
            }
            Data::Leaf(leaf) => {
                if let Some(loan) = leaf.loan {
                    let region = self.cpu_loan_retirement_region(world, loan, span)?;
                    self.cpu_record_retirement(
                        world,
                        WorkerRetirement::Loan { loan, region },
                        span,
                    )?;
                } else if !world.cursor.actual(span)?.is_borrowed(leaf.place) {
                    self.charge(world.cpu_retirements.len().saturating_add(1), span)?;
                    if world.cpu_retirements.iter().any(|role| {
                        matches!(role,
                        WorkerRetirement::Owner { place, .. } if *place == leaf.place)
                    }) {
                        return Ok(());
                    }
                    self.cpu_record_retirement(
                        world,
                        WorkerRetirement::Owner {
                            place: leaf.place,
                            region: self.region,
                        },
                        span,
                    )?;
                }
            }
            Data::Copy => {}
        }
        Ok(())
    }

    pub(super) fn cpu_sync_retirements(
        &mut self,
        world: &mut World,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu() || !self.cpu_recording {
            return Ok(());
        }
        let values = world
            .stack
            .iter()
            .chain(world.locals.values())
            .map(|value| self.clone_value(value, span))
            .collect::<Result<Vec<_>, _>>()?;
        for value in values {
            self.cpu_record_value_retirements(world, &value, span)?;
        }
        Ok(())
    }

    pub(super) fn cpu_checkpoint(
        &mut self,
        world: &World,
        kind: WorkerExitKind,
        phase: WorkerBoundaryPhase,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu()
            || self.cpu_evaluating.is_none()
            || !self.cpu_recording
            || world.dead
            || world.cpu_exit.is_some()
        {
            return Ok(());
        }
        self.cpu_stage_boundary(world, kind, phase, span)
    }

    fn cpu_stage_boundary(
        &mut self,
        world: &World,
        kind: WorkerExitKind,
        _phase: WorkerBoundaryPhase,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let cases = world
            .cursor
            .actual(span)?
            .cpu_cases(&mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        self.bound_cases(self.cpu_boundaries.len().saturating_add(cases.len()), span)?;
        for cursor in cases {
            let mut stopped = self.fork(world, span)?;
            stopped.cursor = CpuSourceWorldCursor::Actual(Box::new(cursor));
            stopped.dead = true;
            stopped.cpu_exit = Some(kind);
            self.charge(1, span)?;
            self.cpu_boundaries.try_reserve(1).map_err(|_| {
                Diagnostic::new(
                    "O300",
                    "universal CPU boundary staging allocation failed",
                    span,
                )
            })?;
            self.cpu_boundaries.push(WorkerBoundary {});
        }
        Ok(())
    }

    pub(super) fn cpu_node_checkpoints(
        &mut self,
        world: &World,
        node: &Node,
    ) -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu()
            || self.cpu_evaluating.is_none()
            || !self.cpu_recording
            || world.dead
            || world.cpu_exit.is_some()
        {
            return Ok(());
        }
        use crate::effects::Effect;
        let span = node.span;
        let (failed, domain, cancelled, phase) = match &node.kind {
            NodeKind::Trap => (true, true, false, WorkerBoundaryPhase::Trap),
            NodeKind::Cpu(operation) => {
                use crate::ast::{CpuChannelOperation as C, CpuOperation as O};
                let effects = crate::effects::cpu_source_direct_effects(operation);
                let failed = matches!(
                    operation,
                    O::Scope { .. }
                        | O::ChannelNew { .. }
                        | O::ErrorPropagate
                        | O::Channel {
                            operation: C::SenderFork,
                            ..
                        }
                ) || matches!(operation, O::Atomic { .. })
                    && effects.contains(Effect::Trap);
                let domain = failed
                    || matches!(operation, O::WaitCancelled | O::Channel { .. })
                    || matches!(operation, O::Atomic { .. })
                        && effects.contains(Effect::NonterminationPossible);
                (failed, domain, false, WorkerBoundaryPhase::Preflight)
            }
            NodeKind::SharedOperation {
                operation, family, ..
            } => {
                let allocate = *operation == SharedOperation::New;
                let retry = matches!(
                    operation,
                    SharedOperation::Retain | SharedOperation::Downgrade
                ) && matches!(
                    family,
                    SharedHandleFamily::AtomicStrong | SharedHandleFamily::AtomicWeak
                );
                (
                    allocate,
                    allocate || retry,
                    false,
                    WorkerBoundaryPhase::Preflight,
                )
            }
            NodeKind::SharedMatch { family, .. } => (
                false,
                matches!(
                    family,
                    SharedHandleFamily::AtomicStrong | SharedHandleFamily::AtomicWeak
                ),
                false,
                WorkerBoundaryPhase::Preflight,
            ),
            NodeKind::OctetLiteral { .. } => (true, true, false, WorkerBoundaryPhase::Preflight),
            NodeKind::OctetOperation(operation) => {
                let output = *operation == crate::octets::Operation::TextPrint;
                (
                    !output,
                    true,
                    output,
                    if output {
                        WorkerBoundaryPhase::OutputAck
                    } else {
                        WorkerBoundaryPhase::Preflight
                    },
                )
            }
            NodeKind::OctetWith { .. } => (true, true, false, WorkerBoundaryPhase::Preflight),
            NodeKind::Word(name) if !world.locals.contains_key(name) => {
                let Some(primitive) = Primitive::parse(name) else {
                    return Ok(());
                };
                let numeric_trap = match primitive {
                    Primitive::Div | Primitive::Rem | Primitive::Shl | Primitive::Shr => {
                        let index = world.stack.len().checked_sub(2);
                        if let Some(ty) = index
                            .and_then(|index| world.stack.get(index))
                            .and_then(|value| value.ty)
                        {
                            self.solver
                                .possible_types(ty, span)?
                                .iter()
                                .any(|ty| matches!(ty, Type::I32 | Type::I64))
                        } else {
                            true
                        }
                    }
                    Primitive::CastI32 | Primitive::CastI64 => {
                        if let Some(ty) = world.stack.last().and_then(|value| value.ty) {
                            let output = if primitive == Primitive::CastI32 {
                                Type::I32
                            } else {
                                Type::I64
                            };
                            self.solver.possible_types(ty, span)?.iter().any(|ty| {
                                *ty != output
                                    && (output == Type::I32 || matches!(ty, Type::F32 | Type::F64))
                            })
                        } else {
                            true
                        }
                    }
                    _ => false,
                };
                let output = matches!(primitive, Primitive::Print | Primitive::Println);
                let failed = numeric_trap
                    || matches!(
                        primitive,
                        Primitive::BufferNew | Primitive::BufferGet | Primitive::BufferSet
                    );
                (
                    failed,
                    failed || output,
                    output,
                    if output {
                        WorkerBoundaryPhase::OutputAck
                    } else {
                        WorkerBoundaryPhase::Preflight
                    },
                )
            }
            _ => (false, false, false, WorkerBoundaryPhase::Preflight),
        };
        if failed {
            self.cpu_checkpoint(world, WorkerExitKind::Failed, phase, span)?;
        }
        if domain {
            self.cpu_checkpoint(world, WorkerExitKind::Domain, phase, span)?;
        }
        if cancelled {
            self.cpu_checkpoint(
                world,
                WorkerExitKind::Cancelled,
                WorkerBoundaryPhase::OutputAck,
                span,
            )?;
        }
        Ok(())
    }

    pub(super) fn cpu_collect_call_boundaries(
        &mut self,
        worlds: &mut [World],
        span: Span,
    ) -> Result<(), Diagnostic> {
        for world in worlds {
            if let Some(kind) = world.cpu_exit {
                if self.source.profile.is_cpu()
                    && self.cpu_evaluating.is_some()
                    && self.cpu_recording
                {
                    self.cpu_stage_boundary(world, kind, WorkerBoundaryPhase::Callee, span)?;
                }
                // Only this independent omitted-source world continues checking.
                // The semantic stopped world remains unchanged in the arena.
                world.cpu_exit = None;
                world.dead = true;
            }
        }
        Ok(())
    }
}

impl ControlWorker<Ty> for UniversalWorker {
    fn inputs(&self) -> &[Ty] {
        &self.inputs
    }
    fn modes(&self) -> &[ParameterMode] {
        &self.modes
    }
    fn outputs(&self) -> &[Ty] {
        &self.outputs
    }
    fn relations(&self) -> &[Option<crate::ast::ResultLoan>] {
        &self.relations
    }
}

pub(super) struct SourceControlSemantics<'a> {
    pub(super) source: &'a SourceProgram,
    pub(super) solver: &'a mut Solver,
}

impl ControlSemantics<Ty, UniversalWorker> for SourceControlSemantics<'_> {
    fn header(
        &mut self,
        sort: Ty,
        span: Span,
    ) -> Result<Option<ControlHeader<Ty, UniversalWorker>>, Diagnostic> {
        let Some((head, arguments)) = self.solver.control_parts(sort, span)? else {
            return Ok(None);
        };
        let header = match head {
            SymbolicControlHead::Task { declaration }
            | SymbolicControlHead::TaskSpawn { declaration }
            | SymbolicControlHead::TaskOutcome { declaration } => {
                let item = self
                    .source
                    .declarations
                    .get(declaration as usize)
                    .ok_or_else(|| {
                        error("CPU control indexes an absent worker declaration", span)
                    })?;
                let name = match item {
                    Declaration::Function(function) => &function.name,
                    Declaration::GenericWord(word) => &word.name,
                };
                let worker = InterfaceNormalizer {
                    source: self.source,
                    solver: self.solver,
                    workers: Vec::new(),
                }
                .worker(name, arguments, span)?;
                let kind = match head {
                    SymbolicControlHead::Task { .. } => TaskControlKind::Task,
                    SymbolicControlHead::TaskSpawn { .. } => TaskControlKind::Spawn,
                    _ => TaskControlKind::Outcome,
                };
                ControlHeader::Task { kind, worker }
            }
            SymbolicControlHead::Sender
            | SymbolicControlHead::Receiver
            | SymbolicControlHead::ChannelSend
            | SymbolicControlHead::ChannelReceive => {
                if arguments.len() != 1 {
                    return Err(error(
                        "channel control requires its exact data payload",
                        span,
                    ));
                }
                self.solver.require_bounds(
                    arguments[0],
                    CapabilitySet::single(TypeConstraint::Transfer),
                    span,
                )?;
                let kind = match head {
                    SymbolicControlHead::Sender => ChannelControlKind::Sender,
                    SymbolicControlHead::Receiver => ChannelControlKind::Receiver,
                    SymbolicControlHead::ChannelSend => ChannelControlKind::Send,
                    _ => ChannelControlKind::Receive,
                };
                ControlHeader::Channel {
                    kind,
                    payload: arguments[0],
                }
            }
            SymbolicControlHead::TaskError => {
                if !arguments.is_empty() {
                    return Err(error("TaskError has no data generic arguments", span));
                }
                ControlHeader::TaskError
            }
        };
        Ok(Some(header))
    }

    fn equate(&mut self, actual: Ty, expected: Ty, span: Span) -> Result<(), Diagnostic> {
        self.solver.unify_type(actual, expected, span)
    }

    fn sort(
        &mut self,
        header: &ControlHeader<Ty, UniversalWorker>,
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        match header {
            ControlHeader::Task { kind, worker } => {
                let declaration = u32::try_from(worker.declaration)
                    .map_err(|_| error("CPU worker declaration ordinal overflow", span))?;
                let head = match kind {
                    TaskControlKind::Task => SymbolicControlHead::Task { declaration },
                    TaskControlKind::Spawn => SymbolicControlHead::TaskSpawn { declaration },
                    TaskControlKind::Outcome => SymbolicControlHead::TaskOutcome { declaration },
                };
                self.solver.symbolic_control(head, &worker.parameters, span)
            }
            ControlHeader::Channel { kind, payload } => {
                let head = match kind {
                    ChannelControlKind::Sender => SymbolicControlHead::Sender,
                    ChannelControlKind::Receiver => SymbolicControlHead::Receiver,
                    ChannelControlKind::Send => SymbolicControlHead::ChannelSend,
                    ChannelControlKind::Receive => SymbolicControlHead::ChannelReceive,
                };
                self.solver.symbolic_control(head, &[*payload], span)
            }
            ControlHeader::TaskError => {
                self.solver
                    .symbolic_control(SymbolicControlHead::TaskError, &[], span)
            }
        }
    }

    fn equate_worker(
        &mut self,
        actual: &UniversalWorker,
        expected: &UniversalWorker,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if actual.declaration != expected.declaration
            || actual.modes != expected.modes
            || actual.relations != expected.relations
            || actual.effects != expected.effects
            || actual.parameters.len() != expected.parameters.len()
            || actual.inputs.len() != expected.inputs.len()
            || actual.outputs.len() != expected.outputs.len()
        {
            return Err(error(
                "CPU control differs from its complete authenticated worker interface",
                span,
            ));
        }
        for (actual, expected) in actual
            .parameters
            .iter()
            .chain(&actual.inputs)
            .chain(&actual.outputs)
            .zip(
                expected
                    .parameters
                    .iter()
                    .chain(&expected.inputs)
                    .chain(&expected.outputs),
            )
        {
            self.solver.unify_type(*actual, *expected, span)?;
        }
        Ok(())
    }
}

/// Source storage remains invocation-local and never appears in conditional proofs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ControlRelationState {
    pub(in crate::check::shared_templates) core: SourceControlFlow,
    pub(super) pending: BTreeMap<ControlIdentity, (ControlScope, PendingControlPack)>,
    pending_exits: BTreeMap<ControlIdentity, WorkerJobExit>,
    // Live proof attachments; never part of FrozenSourceControlBoundary or alpha.
    entered_input_outcomes: BTreeMap<usize, std::rc::Rc<CpuOriginalInputOutcomeEntryAnchor>>,
    pub(super) data_births: BTreeMap<Place, Option<ControlScope>>,
    pub(super) loan_births: BTreeMap<LoanId, Option<ControlScope>>,
    pub(super) data_roles: BTreeMap<Place, Option<ControlScope>>,
    pub(super) loan_roles: BTreeMap<LoanId, Option<ControlScope>>,
    pub(super) control_roles: BTreeMap<ControlIdentity, Option<ControlScope>>,
    pub(super) logical_captures: Vec<o::CpuProducerInstance>,
    pub(super) messages: BTreeMap<ControlIdentity, Value>,
    pub(super) regions: BTreeMap<ControlScope, (Region, Region)>,
    pub(super) scope_regions: CpuSymbolicSourceScopeRegionBindings,
    latent: BTreeMap<o::CpuInheritedOrigin, Value>,
    source_inherited_aggregate_entries: BTreeMap<o::CpuInheritedOrigin, (InputKind, Shape)>,
    source_roots: SourceRootSummary,
    source_frame: Option<std::rc::Rc<o::CpuSymbolicSourceFrame>>,
    source_frame_units: usize,
    external_job_entry: Option<std::rc::Rc<CpuSymbolicExternalJobEntry>>,
    // Immutable symbolic interface tokens for the joint alpha binder, not owners.
    source_data_inputs: Vec<(usize, Value)>,
    pub(in crate::check::shared_templates) invocation_region: Option<Region>,
    pub(in crate::check::shared_templates) source_type_history: CpuSourceControlTypeHistory,
}

impl std::ops::Deref for ControlRelationState {
    type Target = SourceControlFlow;
    fn deref(&self) -> &Self::Target {
        &self.core
    }
}
impl std::ops::DerefMut for ControlRelationState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.core
    }
}

impl ControlRelationState {
    pub(super) fn latent_values(&self) -> &BTreeMap<o::CpuInheritedOrigin, Value> {
        &self.latent
    }

    pub(super) fn source_state_count(&self) -> usize {
        let worker_count = |worker: &UniversalWorker| {
            2usize
                .saturating_add(worker.parameters.len())
                .saturating_add(worker.inputs.len())
                .saturating_add(worker.outputs.len())
                .saturating_add(worker.modes.len())
                .saturating_add(worker.relations.iter().fold(0usize, |count, relation| {
                    count.saturating_add(1).saturating_add(
                        relation
                            .as_ref()
                            .map_or(0, |relation| 3usize.saturating_add(relation.path.len())),
                    )
                }))
        };
        self.core
            .count_tokens(Value::count, worker_count)
            .saturating_add(self.pending.values().fold(0usize, |count, (_, pack)| {
                count
                    .saturating_add(2)
                    .saturating_add(pack.count_tokens(Value::count, worker_count))
            }))
            .saturating_add(self.pending_exits.values().fold(0usize, |cost, exit| {
                cost.saturating_add(exit.count()).saturating_add(1)
            }))
            .saturating_add(self.entered_input_outcomes.len().saturating_mul(2))
            .saturating_add(self.messages.values().fold(0usize, |count, value| {
                count.saturating_add(1).saturating_add(value.count())
            }))
            .saturating_add(self.latent.iter().fold(0usize, |count, (origin, value)| {
                count
                    .saturating_add(2)
                    .saturating_add(origin.control_path.len())
                    .saturating_add(origin.projection.len())
                    .saturating_add(value.count())
            }))
            .saturating_add(self.data_births.len().saturating_mul(2))
            .saturating_add(self.loan_births.len().saturating_mul(2))
            .saturating_add(self.data_roles.len().saturating_mul(2))
            .saturating_add(self.loan_roles.len().saturating_mul(2))
            .saturating_add(self.control_roles.len().saturating_mul(2))
            .saturating_add(
                self.logical_captures
                    .len()
                    .saturating_mul(3)
                    .saturating_add(1),
            )
            .saturating_add(self.regions.len().saturating_mul(3))
            .saturating_add(self.source_roots.count())
            .saturating_add(self.source_frame_units)
            .saturating_add(self.scope_regions.count())
            .saturating_add(self.source_inherited_aggregate_entries.iter().fold(
                0usize,
                |sum, (origin, (_, shape))| {
                    sum.saturating_add(origin.control_path.len())
                        .saturating_add(origin.projection.len())
                        .saturating_add(shape.count())
                        .saturating_add(1)
                },
            ))
            .saturating_add(
                self.external_job_entry
                    .as_ref()
                    .map_or(0, |entry| entry.units),
            )
            .saturating_add(
                self.source_data_inputs
                    .iter()
                    .fold(0usize, |cost, (_, value)| {
                        cost.saturating_add(1).saturating_add(value.count())
                    }),
            )
    }

    pub(super) fn source_root_frame_present(&self) -> bool {
        self.source_frame.is_some()
    }

    pub(super) fn record_data_birth(&mut self, place: Place) {
        self.data_births.insert(place, self.current_scope());
        self.record_data_role(place);
    }

    pub(super) fn record_data_move(&mut self, from: Place, to: Place) {
        if let Some(birth) = self.data_births.get(&from).copied() {
            self.data_births.insert(to, birth);
        }
        self.data_roles.remove(&from);
        self.record_data_role(to);
    }

    pub(super) fn record_loan_move(&mut self, from: LoanId, to: LoanId) {
        self.loan_roles.remove(&from);
        self.record_loan_role(to);
    }

    pub(super) fn record_loan_birth(&mut self, loan: LoanId, region: Region) {
        let mut birth = self.current_scope();
        if self.invocation_region == Some(region) {
            birth = None;
        } else {
            for (index, scope) in self.scopes.iter().enumerate().rev() {
                if let Some((actual, enclosing)) = self.regions.get(scope) {
                    if *actual == region {
                        birth = Some(*scope);
                        break;
                    }
                    if *enclosing == region {
                        birth = index.checked_sub(1).map(|parent| self.scopes[parent]);
                        break;
                    }
                }
            }
        }
        self.loan_births.insert(loan, birth);
        self.loan_roles.insert(loan, birth);
    }

    pub(super) fn record_data_role(&mut self, place: Place) {
        self.data_roles.insert(place, self.current_scope());
    }

    pub(super) fn record_loan_role(&mut self, loan: LoanId) {
        self.loan_roles.insert(loan, self.current_scope());
    }

    pub(super) fn record_control_role(&mut self, identity: ControlIdentity) {
        self.control_roles.insert(identity, self.current_scope());
    }

    fn role_strictly_encloses(
        &self,
        role: Option<ControlScope>,
        target: ControlScope,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let destination = self
            .scopes
            .iter()
            .position(|scope| *scope == target)
            .ok_or_else(|| error("CPU borrowed capture names an inactive target scope", span))?;
        if let Some(role) = role {
            let source = self
                .scopes
                .iter()
                .position(|scope| *scope == role)
                .ok_or_else(|| {
                    error(
                        "CPU borrowed capture has an expired current binding role",
                        span,
                    )
                })?;
            if source >= destination {
                return Err(error(
                    "CPU borrowed capture current binding must strictly enclose the named scope",
                    span,
                ));
            }
        }
        Ok(())
    }

    pub(super) fn insert(
        &mut self,
        entry: ControlEntry,
        span: Span,
    ) -> Result<ControlIdentity, Diagnostic> {
        let identity = self.core.insert(entry, span)?;
        self.record_control_role(identity);
        Ok(identity)
    }

    pub(super) fn move_control(
        &mut self,
        input: ControlIdentity,
        span: Span,
    ) -> Result<ControlIdentity, Diagnostic> {
        let output = self.core.move_control(input, span)?;
        self.control_roles.remove(&input);
        self.record_control_role(output);
        Ok(output)
    }

    pub(super) fn borrow_control(
        &mut self,
        input: ControlIdentity,
        mode: ParameterMode,
        span: Span,
    ) -> Result<ControlIdentity, Diagnostic> {
        let output = self.core.borrow_control(input, mode, span)?;
        self.record_control_role(output);
        Ok(output)
    }

    pub(super) fn spawn(
        &mut self,
        source: &SourceProgram,
        solver: &mut Solver,
        scope: ControlScope,
        worker: UniversalWorker,
        slots: Vec<ControlSlot>,
        span: Span,
    ) -> Result<ControlIdentity, Diagnostic> {
        let output = self.core.spawn(
            &mut SourceControlSemantics { source, solver },
            scope,
            worker,
            slots,
            span,
        )?;
        let ControlPacket::Task(pack) = &self.core.entry(output, span)?.packet else {
            return Err(error("CPU spawn lost its exact pending packet", span));
        };
        self.pending.insert(output, (scope, pack.clone()));
        self.record_control_role(output);
        Ok(output)
    }

    fn remove_pending(
        &mut self,
        identity: &ControlIdentity,
        span: Span,
    ) -> Result<Option<(ControlScope, PendingControlPack)>, Diagnostic> {
        if self.pending.contains_key(identity) {
            self.core.retire_job(*identity, span)?;
        }
        self.pending_exits.remove(identity);
        Ok(self.pending.remove(identity))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FrozenSourceRoot {
    Known(Lifetime),
    Inherited(o::CpuInheritedOrigin),
    Pending,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FrozenSourceData {
    ty: Option<Ty>,
    original_type: Option<std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>>,
    data: FrozenSourceDataKind,
    logical: Option<FrozenSourceLogicalRoot>,
    bottom_metadata: Option<usize>,
    bottom_aggregate_root: Option<usize>,
    named: bool,
    scalar: Option<usize>,
    root: FrozenSourceRoot,
    selection: Option<Box<Shape>>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum FrozenSourceDataKind {
    Copy,
    Leaf {
        place: usize,
        loan: Option<usize>,
        origin: Option<(usize, usize, Vec<LoanPathStep>, LoanKind)>,
        inherited_origin: Option<o::CpuInheritedOrigin>,
        slot: bool,
        copy: bool,
        pin: Option<FrozenPayloadPath>,
        payload_chain: Vec<(Vec<LoanPathStep>, FrozenPayloadPath)>,
        grounded: bool,
    },
    Record(Vec<FrozenSourceData>),
    Control(ControlValue),
}
impl FrozenSourceData {
    fn count(&self) -> usize {
        fn inherited(origin: &o::CpuInheritedOrigin) -> usize {
            3usize
                .saturating_add(origin.control_path.len())
                .saturating_add(origin.projection.len())
        }
        let data = match &self.data {
            FrozenSourceDataKind::Copy => 1,
            FrozenSourceDataKind::Control(_) => 4,
            FrozenSourceDataKind::Record(fields) => fields
                .iter()
                .fold(1usize, |n, value| n.saturating_add(value.count())),
            FrozenSourceDataKind::Leaf {
                origin,
                inherited_origin,
                pin,
                payload_chain,
                ..
            } => 8usize
                .saturating_add(
                    origin
                        .as_ref()
                        .map_or(0, |(_, _, path, _)| 4usize.saturating_add(path.len())),
                )
                .saturating_add(inherited_origin.as_ref().map_or(0, inherited))
                .saturating_add(
                    pin.as_ref()
                        .map_or(0, |(_, _, path)| 3usize.saturating_add(path.len())),
                )
                .saturating_add(
                    payload_chain
                        .iter()
                        .fold(0usize, |n, (path, (_, _, payload))| {
                            n.saturating_add(4)
                                .saturating_add(path.len())
                                .saturating_add(payload.len())
                        }),
                ),
        };
        let root = match &self.root {
            FrozenSourceRoot::Inherited(origin) => inherited(origin),
            _ => 1,
        };
        5usize
            .saturating_add(data)
            .saturating_add(root)
            .saturating_add(
                self.original_type
                    .as_ref()
                    .map_or(0, |binding| binding.projection().len().saturating_add(1)),
            )
            .saturating_add(self.logical.as_ref().map_or(0, |root| root.count()))
            .saturating_add(self.bottom_metadata.map_or(0, |_| 2))
            .saturating_add(self.bottom_aggregate_root.map_or(0, |_| 2))
            .saturating_add(self.selection.as_ref().map_or(0, |shape| shape.count()))
    }
}
impl JointControlSummary {
    pub(super) fn source_count(&self) -> usize {
        self.count_tokens(FrozenSourceData::count, |worker| {
            2usize
                .saturating_add(worker.parameters.len())
                .saturating_add(worker.inputs.len())
                .saturating_add(worker.outputs.len())
                .saturating_add(worker.modes.len())
                .saturating_add(worker.relations.iter().fold(0usize, |count, relation| {
                    count.saturating_add(1).saturating_add(
                        relation
                            .as_ref()
                            .map_or(0, |relation| 3usize.saturating_add(relation.path.len())),
                    )
                }))
        })
    }
}

fn source_value_has_descriptor_state(value: &Value) -> bool {
    value.aggregate_root.is_some()
        || value.bottom_metadata.is_some()
        || value.bottom_aggregate_root.is_some()
        || matches!(&value.data, Data::Record(fields) if fields.iter().any(source_value_has_descriptor_state))
}
fn freeze_source_value(
    value: Value,
    keys: &mut control::ControlSummaryFreezer,
) -> Result<FrozenSourceData, Diagnostic> {
    // Legacy/non-CPU adapter only. CPU call sites use the shared complete
    // WorkerBoundaryFreezer; silently resetting logical keys would be unsound.
    if source_value_has_descriptor_state(&value) {
        return Err(error(
            "CPU logical data requires its shared whole-boundary alpha registry",
            Span::default(),
        ));
    }
    freeze_source_value_with_logical(
        value,
        keys,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut BTreeMap::new(),
        &mut SourceBottomKeys::default(),
    )
}

impl Lower<'_> {
    fn cpu_value(
        &mut self,
        world: &World,
        identity: ControlIdentity,
        pending: Option<ControlIdentity>,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let entry = world.cpu.entry(identity, span)?;
        Ok(Value {
            ty: Some(entry.sort),
            original_type: None,
            data: Data::Control(ControlValue {
                identity: Some(identity),
                alternative: entry.alternative,
                pending,
            }),
            aggregate_root: None,
            bottom_metadata: None,
            bottom_aggregate_root: None,
            named: false,
            scalar: None,
            root: Term::Pending,
            selection: None,
        })
    }

    fn cpu_identity(value: &Value, span: Span) -> Result<ControlIdentity, Diagnostic> {
        let Data::Control(control) = &value.data else {
            return Err(error(
                "CPU operation requires a dedicated control sort",
                span,
            ));
        };
        control
            .identity
            .ok_or_else(|| error("CPU control has no live affine identity", span))
    }

    fn cpu_inherit_value_roles(
        &mut self,
        world: &mut World,
        original: &Value,
        proxy: &Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.charge(original.count().saturating_add(proxy.count()), span)?;
        match (&original.data, &proxy.data) {
            (Data::Copy, Data::Copy) => {}
            (Data::Leaf(original), Data::Leaf(proxy)) => {
                let role = if let Some(loan) = original.loan {
                    world.cpu.loan_roles.get(&loan)
                } else {
                    world.cpu.data_roles.get(&original.place)
                }
                .copied()
                .ok_or_else(|| {
                    error(
                        "automatic capture proxy lost its original binding role",
                        span,
                    )
                })?;
                let loan = proxy.loan.ok_or_else(|| {
                    error("automatic borrowed capture proxy has no actual loan", span)
                })?;
                world.cpu.loan_roles.insert(loan, role);
            }
            (Data::Record(original), Data::Record(proxy)) if original.len() == proxy.len() => {
                for (original, proxy) in original.iter().zip(proxy) {
                    self.cpu_inherit_value_roles(world, original, proxy, span)?;
                }
            }
            _ => {
                return Err(error(
                    "automatic capture proxy changed the actual data binding structure",
                    span,
                ));
            }
        }
        Ok(())
    }

    fn cpu_same_operand(actual: &Value, original: &Value) -> bool {
        actual.ty == original.ty
            && match (&actual.data, &original.data) {
                (Data::Copy, Data::Copy) => actual.scalar == original.scalar,
                (Data::Leaf(actual), Data::Leaf(original)) => {
                    actual.place == original.place
                        && actual.loan == original.loan
                        && actual.slot == original.slot
                        && actual.copy == original.copy
                        && actual.origin == original.origin
                        && actual.inherited_origin == original.inherited_origin
                }
                (Data::Record(actual), Data::Record(original)) => {
                    actual.len() == original.len()
                        && actual
                            .iter()
                            .zip(original)
                            .all(|(actual, original)| Self::cpu_same_operand(actual, original))
                }
                (Data::Control(actual), Data::Control(original)) => actual == original,
                _ => false,
            }
    }

    fn cpu_scalar(
        &mut self,
        world: &mut World,
        expected: Ty,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let mut value = self.pop(world, span)?;
        if matches!(value.data, Data::Control(_)) {
            return Err(error("control cannot supply a CPU data operand", span));
        }
        if let Some(actual) = value.ty {
            self.solver.unify_type(actual, expected, span)?;
        } else if matches!(value.data, Data::Copy) {
            // Scalar resource abstraction is refined by the already checked
            // intrinsic data interface, never by substituting for a control.
            value.ty = Some(expected);
        } else {
            return Err(error("CPU data operand lacks an exact type", span));
        }
        self.read(world, &value, AccessKind::Read, span)?;
        Ok(value)
    }

    fn cpu_capture_origin(
        &mut self,
        world: &mut World,
        value: &Value,
        scope: Option<ControlScope>,
        mode: ParameterMode,
        span: Span,
    ) -> Result<(CaptureOrigin, Vec<CaptureOrigin>), Diagnostic> {
        if let Data::Control(control) = &value.data {
            return Ok((
                CaptureOrigin::Control {
                    identity: control
                        .identity
                        .ok_or_else(|| error("capture control has no affine identity", span))?,
                },
                Vec::new(),
            ));
        }
        self.source_check_aggregate_capture(world, value, scope, mode, span)?;
        let leaves = self.leaves(value, span)?;
        let mut origins = Vec::new();
        for leaf in leaves {
            let mut binding_role = None;
            if matches!(mode, ParameterMode::In | ParameterMode::InOut) && !leaf.copy {
                let scope = scope.ok_or_else(|| {
                    error("borrowed CPU capture omits its active lexical scope", span)
                })?;
                let region = world
                    .cpu
                    .regions
                    .get(&scope)
                    .ok_or_else(|| error("CPU capture lost its exact active scope region", span))?
                    .0;
                let role = if let Some(loan) = leaf.loan {
                    world.cpu.loan_roles.get(&loan)
                } else {
                    world.cpu.data_roles.get(&leaf.place)
                }
                .copied()
                .ok_or_else(|| {
                    error(
                        "CPU borrowed capture lost its current lexical binding role",
                        span,
                    )
                })?;
                world.cpu.role_strictly_encloses(role, scope, span)?;
                binding_role = Some(role);
                world
                    .cursor
                    .actual(span)?
                    .check_symbolic_cpu_capture_origin(
                        leaf.place,
                        leaf.loan,
                        region,
                        if mode == ParameterMode::InOut {
                            InputKind::Exclusive
                        } else {
                            InputKind::Shared
                        },
                        &mut self.budget,
                    )
                    .map_err(|error| cursor_error(error, span))?;
            }
            let inherited = match &leaf.inherited_origin {
                Some(origin) => Some(origin.clone()),
                None => world
                    .cursor
                    .actual(span)?
                    .cpu_inherited_origin(leaf.place, &mut self.budget)
                    .map_err(|error| cursor_error(error, span))?,
            };
            let origin = if let Some(origin) = inherited {
                CaptureOrigin::EnvelopeData {
                    input_ordinal: origin.control_input,
                    control_path: origin.control_path,
                    slot: match origin.slot {
                        o::CpuInheritedSlot::Capture(ordinal) => EnvelopeDataSlot::Capture(ordinal),
                        o::CpuInheritedSlot::Result(ordinal) => EnvelopeDataSlot::Result(ordinal),
                        o::CpuInheritedSlot::Message => EnvelopeDataSlot::Message,
                        o::CpuInheritedSlot::Received => EnvelopeDataSlot::Received,
                    },
                    projection: origin.projection,
                    born_in: world.cpu.data_births.get(&leaf.place).copied().flatten(),
                }
            } else if let Some(birth) = world.cpu.data_births.get(&leaf.place) {
                CaptureOrigin::LocalData {
                    identity: LocalCaptureIdentity::Data(u64::from(leaf.place.0)),
                    born_in: *birth,
                }
            } else if let Some(origin) = &leaf.origin {
                CaptureOrigin::DataInput {
                    input_ordinal: origin.input,
                    path: origin.path.clone(),
                    #[cfg(not(test))]
                    envelope: std::marker::PhantomData,
                }
            } else {
                return Err(error(
                    "CPU data capture lacks its actual source birth and storage origin",
                    span,
                ));
            };
            origins.push(origin);
            if let Some(role) = binding_role {
                origins.push(CaptureOrigin::LocalData {
                    identity: leaf.loan.map_or(
                        LocalCaptureIdentity::Data(u64::from(leaf.place.0)),
                        |loan| LocalCaptureIdentity::Loan(u64::from(loan.0)),
                    ),
                    born_in: role,
                });
            }
            if let Some(loan) = leaf.loan {
                let birth = world
                    .cpu
                    .loan_births
                    .get(&loan)
                    .copied()
                    .ok_or_else(|| error("CPU capture lost an actual loan birth", span))?;
                origins.push(CaptureOrigin::LocalData {
                    identity: LocalCaptureIdentity::Loan(u64::from(loan.0)),
                    born_in: birth,
                });
            }
        }
        if origins.is_empty() {
            if let Some(root) = &value.aggregate_root {
                let mut current = Some(root);
                let mut depth = 0usize;
                while let Some(binding) = current {
                    if depth >= self.limits.max_depth.min(256) {
                        return Err(error("logical capture ancestor depth exhausted", span));
                    }
                    let birth = self.logical_capture_birth(world, binding, span)?;
                    if matches!(mode, ParameterMode::In | ParameterMode::InOut) {
                        let target = scope.ok_or_else(|| {
                            error(
                                "borrowed logical capture omits its exact named target",
                                span,
                            )
                        })?;
                        world.cpu.role_strictly_encloses(birth, target, span)?;
                    }
                    let identity = world.cpu.register_logical_capture(
                        binding.binding(),
                        &mut self.budget,
                        span,
                    )?;
                    self.reserve_nodes(&mut origins, 1, 3, span)?;
                    origins.push(CaptureOrigin::LocalData {
                        identity: LocalCaptureIdentity::Logical(identity),
                        born_in: birth,
                    });
                    current = binding.parent();
                    depth += 1;
                }
            } else {
                let ty = value
                    .ty
                    .ok_or_else(|| error("Copy capture has no original inferred type", span))?;
                if !self.solver.proves_copy(ty, span)? {
                    return Err(error(
                        "zero-leaf owning capture lost its actual logical root",
                        span,
                    ));
                }
                let scalar = value.scalar.ok_or_else(|| {
                    error("CPU Copy capture lacks its actual scalar provenance", span)
                })?;
                origins.push(CaptureOrigin::LocalData {
                    identity: LocalCaptureIdentity::Scalar(scalar),
                    born_in: None,
                });
            }
        }
        let origin = origins.remove(0);
        Ok((origin, origins))
    }

    pub(super) fn cpu_node(
        &mut self,
        mut world: World,
        operation: &crate::ast::CpuOperation,
        depth: usize,
        span: Span,
    ) -> Result<Vec<World>, Diagnostic> {
        use crate::ast::{CpuChannelOperation as C, CpuOperation as O};
        if !self.source.profile.is_cpu() {
            return Err(cpu_template_error(span));
        }
        match operation {
            O::Scope { name, body } => {
                let i64_ty = self.solver.concrete(Type::I64, span)?;
                self.cpu_scalar(&mut world, i64_ty, span)?;
                if world.cpu_scopes.contains_key(name)
                    || world.locals.contains_key(name)
                    || self.source.declarations.iter().any(|item| match item {
                        Declaration::Function(function) => function.name == *name,
                        Declaration::GenericWord(word) => word.name == *name,
                    })
                {
                    return Err(error(
                        "CPU scope binder must be fresh against all live bindings and declarations",
                        span,
                    ));
                }
                let prefix = world.stack.len();
                let prefix_values = world.stack.clone();
                let enclosing = self.region;
                let region = Region(self.next_region);
                self.next_region = self
                    .next_region
                    .checked_add(1)
                    .ok_or_else(|| error("symbolic CPU scope region exhausted", span))?;
                let entry = self.cpu_original_block_entry(&mut world, body, region, span)?;
                let scope = self
                    .cpu_whole_enter_control_scope(&mut world, &entry, region, enclosing, span)?;
                world.cpu_scopes.insert(name.clone(), scope);
                self.cpu_whole_enter_region(&mut world, &entry, region, span)?;
                self.cpu_original_seal_block_entry(&mut world, span)?;
                self.region = region;
                self.cpu_record_retirement(&mut world, WorkerRetirement::Scope(scope), span)?;
                let result = self.block(body, vec![world], depth + 1);
                self.region = enclosing;
                let mut results = Vec::new();
                for world in result? {
                    if !world.dead
                        && (world.stack.len() < prefix
                            || !world
                                .stack
                                .iter()
                                .take(prefix)
                                .zip(&prefix_values)
                                .all(|(actual, original)| Self::cpu_same_operand(actual, original)))
                    {
                        return Err(error(
                            "CPU scope consumed its untouched incoming stack prefix",
                            span,
                        ));
                    }
                    let drained = self.cpu_drain_scope(world, scope, span)?;
                    for mut world in drained {
                        let mut escaping = Vec::new();
                        if !world.dead {
                            for value in world.stack.iter().skip(prefix) {
                                for leaf in self.leaves(value, span)? {
                                    if leaf.loan.is_none()
                                        && !world.cursor.actual(span)?.is_borrowed(leaf.place)
                                    {
                                        escaping.push(leaf.place);
                                    }
                                }
                            }
                            let event = self.event(span)?;
                            world
                                .cursor
                                .actual_mut(span)?
                                .symbolic_cpu_scope_exit(
                                    region,
                                    &escaping,
                                    event,
                                    &self.resource_limits,
                                    &mut self.budget,
                                )
                                .map_err(|error| cursor_error(error, span))?;
                        }
                        world.cpu.close_scope(scope, span)?;
                        world
                            .cpu_retirements
                            .retain(|role| *role != WorkerRetirement::Scope(scope));
                        let parent = world.cpu.current_scope();
                        for place in escaping {
                            if world.cpu.data_births.get(&place) == Some(&Some(scope)) {
                                world.cpu.data_births.insert(place, parent);
                            }
                            if world.cpu.data_roles.get(&place) == Some(&Some(scope)) {
                                world.cpu.data_roles.insert(place, parent);
                            }
                        }
                        world.cpu_scopes.remove(name);
                        self.op(&mut world, Op::EndRegion { region }, span)?;
                        self.push_world(&mut results, world, span)?;
                    }
                }
                Ok(results)
            }
            O::Spawn { scope, worker } => self.cpu_spawn(world, scope, worker, span),
            O::Join => self.cpu_join(world, span),
            O::Match { kind, arms } => self.cpu_match(world, *kind, arms, depth, span),
            O::ChannelNew { scope, payload } => {
                let scope = *world.cpu_scopes.get(scope).ok_or_else(|| {
                    error("channel.new requires an active exact lexical scope", span)
                })?;
                let payload = self.ty(*payload, span)?;
                self.solver.require_bounds(
                    payload,
                    CapabilitySet::single(TypeConstraint::Transfer),
                    span,
                )?;
                let i64_ty = self.solver.concrete(Type::I64, span)?;
                self.cpu_scalar(&mut world, i64_ty, span)?;
                let outputs = world.cpu.core.channel_new(
                    &mut SourceControlSemantics {
                        source: self.source,
                        solver: &mut self.solver,
                    },
                    scope,
                    payload,
                    span,
                )?;
                for identity in outputs {
                    world.cpu.record_control_role(identity);
                    let value = self.cpu_value(&world, identity, None, span)?;
                    world.stack.push(value);
                }
                Ok(vec![world])
            }
            O::Channel { operation, payload } => {
                let payload = self.ty(*payload, span)?;
                self.solver.require_bounds(
                    payload,
                    CapabilitySet::single(TypeConstraint::Transfer),
                    span,
                )?;
                let mut message = if matches!(operation, C::Send | C::TrySend) {
                    let message = self.pop(&mut world, span)?;
                    if matches!(message.data, Data::Control(_)) {
                        return Err(error("channel messages are data, never controls", span));
                    }
                    let actual = message
                        .ty
                        .ok_or_else(|| error("channel message lacks exact data type", span))?;
                    self.solver.unify_type(actual, payload, span)?;
                    self.require_owned(&world, &message, span)?;
                    Some(message)
                } else {
                    None
                };
                let endpoint = self.pop(&mut world, span)?;
                let identity = Self::cpu_identity(&endpoint, span)?;
                if matches!(operation, C::SenderClose | C::ReceiverClose) {
                    world.cpu.core.channel(
                        &mut SourceControlSemantics {
                            source: self.source,
                            solver: &mut self.solver,
                        },
                        identity,
                        *operation,
                        payload,
                        None,
                        None,
                        span,
                    )?;
                    self.temporary(&mut world, &endpoint, span)?;
                    return Ok(vec![world]);
                }
                if *operation == C::SenderFork {
                    let output = world
                        .cpu
                        .core
                        .channel(
                            &mut SourceControlSemantics {
                                source: self.source,
                                solver: &mut self.solver,
                            },
                            identity,
                            *operation,
                            payload,
                            None,
                            None,
                            span,
                        )?
                        .into_iter()
                        .next()
                        .ok_or_else(|| error("sender fork lost its exact output relation", span))?;
                    world.cpu.record_control_role(output);
                    self.temporary(&mut world, &endpoint, span)?;
                    let value = self.cpu_value(&world, output, None, span)?;
                    world.stack.push(value);
                    return Ok(vec![world]);
                }
                let moved = message
                    .take()
                    .map(|message| self.move_value(&mut world, message, span))
                    .transpose()?;
                let mut results = Vec::new();
                for alternative in 0..5 {
                    if alternative == 1 && matches!(operation, C::Send | C::Receive) {
                        continue;
                    }
                    let mut branch = self.fork(&world, span)?;
                    let origin = moved
                        .as_ref()
                        .map(|message| {
                            self.cpu_capture_origin(
                                &mut branch,
                                message,
                                None,
                                ParameterMode::Take,
                                span,
                            )
                            .map(|(origin, _)| origin)
                        })
                        .transpose()?;
                    let output = branch
                        .cpu
                        .core
                        .channel(
                            &mut SourceControlSemantics {
                                source: self.source,
                                solver: &mut self.solver,
                            },
                            identity,
                            *operation,
                            payload,
                            origin,
                            Some(alternative),
                            span,
                        )?
                        .into_iter()
                        .next()
                        .ok_or_else(|| {
                            error("channel transfer lost its exact outcome relation", span)
                        })?;
                    branch.cpu.record_control_role(output);
                    if let Some(message) = &moved {
                        if alternative == 0 {
                            let takes = self
                                .leaves(message, span)?
                                .into_iter()
                                .map(|leaf| leaf.place)
                                .collect();
                            self.op(
                                &mut branch,
                                Op::CallBoundary {
                                    callee: "cpu.channel-message-publication".into(),
                                    takes,
                                    results: Vec::new(),
                                },
                                span,
                            )?;
                        } else {
                            branch
                                .cpu
                                .messages
                                .insert(output, self.clone_value(message, span)?);
                        }
                    } else if alternative == 0 {
                        let received = self.allocate(&mut branch, payload, false, span)?;
                        branch.cpu.messages.insert(output, received);
                    }
                    self.temporary(&mut branch, &endpoint, span)?;
                    let pending = branch.cpu.messages.contains_key(&output).then_some(output);
                    let value = self.cpu_value(&branch, output, pending, span)?;
                    branch.stack.push(value);
                    self.push_world(&mut results, branch, span)?;
                }
                Ok(results)
            }
            O::Cancel { scope } => {
                if !world.cpu_scopes.contains_key(scope) {
                    return Err(error(
                        "task.cancel requires its exact live lexical scope",
                        span,
                    ));
                }
                Ok(vec![world])
            }
            O::CancelCurrent | O::WaitCancelled => {
                // Type checking exports/validates the execution-context
                // obligation; these operations create no resource or permit.
                Ok(vec![world])
            }
            O::Cancelled => {
                let ty = self.solver.concrete(Type::Bool, span)?;
                world.stack.push(Value::scalar(Some(ty)));
                Ok(vec![world])
            }
            O::ErrorPropagate => {
                let value = self.pop(&mut world, span)?;
                let identity = Self::cpu_identity(&value, span)?;
                let entry = world.cpu.entry(identity, span)?;
                let expected =
                    self.solver
                        .symbolic_control(SymbolicControlHead::TaskError, &[], span)?;
                self.solver.unify_type(entry.sort, expected, span)?;
                world.cpu.consume(identity, span)?;
                world.dead = true;
                Ok(vec![world])
            }
            O::Atomic {
                operation,
                scalar,
                scope,
                order,
                failure_order,
            } => {
                self.cpu_atomic(
                    &mut world,
                    *operation,
                    *scalar,
                    *scope,
                    *order,
                    *failure_order,
                    span,
                )?;
                Ok(vec![world])
            }
        }
    }

    pub(super) fn cpu_retire_control(
        &mut self,
        world: &mut World,
        control: &ControlValue,
        conditional: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let identity = control
            .identity
            .ok_or_else(|| error("CPU cleanup lacks its affine control identity", span))?;
        if conditional && !world.cpu.is_live(identity) {
            return Ok(());
        }
        let entry = world.cpu.entry(identity, span)?.clone();
        if entry.mode != ParameterMode::Take {
            return world.cpu.discard(identity, span);
        }
        let head = self
            .solver
            .control_parts(entry.sort, span)?
            .ok_or_else(|| error("CPU cleanup lost its normalized control constructor", span))?
            .0;
        match (&entry.packet, head) {
            (ControlPacket::Task(pack), SymbolicControlHead::TaskSpawn { .. })
                if entry
                    .alternative
                    .is_some_and(|alternative| alternative != 0) =>
            {
                self.cpu_retire_captures(world, pack, span)?;
            }
            (ControlPacket::Task(pack), SymbolicControlHead::TaskOutcome { .. }) => {
                self.cpu_retire_captures(world, pack, span)?;
                if let Some(pending) = control.pending {
                    world.cpu.remove_pending(&pending, span)?;
                }
            }
            (ControlPacket::Send { .. }, SymbolicControlHead::ChannelSend)
            | (ControlPacket::Receive { .. }, SymbolicControlHead::ChannelReceive) => {
                if let Some(message) = control
                    .pending
                    .and_then(|pending| world.cpu.messages.remove(&pending))
                {
                    self.retire(world, &message, false, span)?;
                }
            }
            (
                ControlPacket::Task(_),
                SymbolicControlHead::Task { .. } | SymbolicControlHead::TaskSpawn { .. },
            )
            | (
                ControlPacket::Endpoint { .. },
                SymbolicControlHead::Sender | SymbolicControlHead::Receiver,
            )
            | (ControlPacket::Error, SymbolicControlHead::TaskError) => {}
            _ => {
                return Err(error(
                    "CPU cleanup packet differs from its exact control constructor",
                    span,
                ));
            }
        }
        self.cpu_retire_inherited_data(world, &entry, span)?;
        world.cpu.discard(identity, span)
    }

    fn cpu_spawn(
        &mut self,
        mut world: World,
        scope_name: &str,
        reference: &WorkerReferenceExpr,
        span: Span,
    ) -> Result<Vec<World>, Diagnostic> {
        let scope = *world
            .cpu_scopes
            .get(scope_name)
            .ok_or_else(|| error("task.spawn requires an exact active lexical scope", span))?;
        let target_region = world
            .cpu
            .regions
            .get(&scope)
            .map(|(region, _)| *region)
            .ok_or_else(|| {
                error(
                    "task.spawn lost its authenticated named target region",
                    span,
                )
            })?;
        let worker = universal_worker(
            self.source,
            &mut self.solver,
            reference,
            &self.parameters,
            span,
        )?;
        self.register_job(
            CallSignature {
                declaration: worker.declaration,
                parameters: worker.parameters.clone(),
                inputs: worker.inputs.clone(),
                outputs: worker.outputs.clone(),
                modes: worker.modes.clone(),
                relations: worker.relations.clone(),
            },
            span,
        )?;
        let mut arguments = Vec::with_capacity(worker.inputs.len());
        for _ in &worker.inputs {
            arguments.push(self.pop(&mut world, span)?);
        }
        arguments.reverse();
        for (value, sort) in arguments.iter().zip(&worker.inputs) {
            let actual = value
                .ty
                .ok_or_else(|| error("CPU capture lacks exact interface identity", span))?;
            self.solver.unify_type(actual, *sort, span)?;
            self.live(&mut world, value, span)?;
            let places = self
                .leaves(value, span)?
                .into_iter()
                .map(|leaf| leaf.place)
                .collect::<Vec<_>>();
            world
                .cursor
                .actual(span)?
                .check_symbolic_cpu_capture_initialized(&places, &mut self.budget)
                .map_err(|error| cursor_error(error, span))?;
        }
        let mut results = Vec::new();
        for alternative in 0..6 {
            let mut branch = self.fork(&world, span)?;
            let mut slots = Vec::with_capacity(arguments.len());
            for (ordinal, (argument, mode)) in arguments.iter().zip(&worker.modes).enumerate() {
                let (origin, ancestors) =
                    self.cpu_capture_origin(&mut branch, argument, Some(scope), *mode, span)?;
                let value =
                    if *mode == ParameterMode::Take && !matches!(argument.data, Data::Control(_)) {
                        self.require_owned(&branch, argument, span)?;
                        let argument = self.clone_value(argument, span)?;
                        self.move_value(&mut branch, argument, span)?
                    } else {
                        self.clone_value(argument, span)?
                    };
                let guard = if alternative == 0
                    && matches!(mode, ParameterMode::In | ParameterMode::InOut)
                    && !self.solver.proves_copy(worker.inputs[ordinal], span)?
                {
                    Some(self.borrow_value(
                        &mut branch,
                        argument,
                        if *mode == ParameterMode::InOut {
                            LoanKind::Exclusive
                        } else {
                            LoanKind::Shared
                        },
                        target_region,
                        span,
                    )?)
                } else {
                    None
                };
                if let Some(guard) = &guard {
                    self.cpu_inherit_value_roles(&mut branch, argument, guard, span)?;
                }
                slots.push(ControlSlot {
                    input_ordinal: ordinal,
                    sort: worker.inputs[ordinal],
                    mode: *mode,
                    origin,
                    ancestors,
                    value,
                    guard,
                });
            }
            let output = branch.cpu.spawn(
                self.source,
                &mut self.solver,
                scope,
                worker.clone(),
                slots,
                span,
            )?;
            branch
                .cpu
                .select_alternative(output, Some(alternative), span)?;
            if alternative != 0 {
                branch.cpu.remove_pending(&output, span)?;
            }
            let value = self.cpu_value(&branch, output, Some(output), span)?;
            branch.stack.push(value);
            self.push_world(&mut results, branch, span)?;
        }
        Ok(results)
    }

    fn cpu_store_completed_controls(
        &mut self,
        world: &mut World,
        results: &[Value],
        span: Span,
    ) -> Result<Vec<(usize, ControlIdentity)>, Diagnostic> {
        let mut controls = Vec::new();
        for (ordinal, result) in results.iter().enumerate() {
            if let Data::Control(control) = &result.data {
                let identity = control.identity.ok_or_else(|| {
                    error(
                        "completed CPU control lacks its actual affine identity",
                        span,
                    )
                })?;
                let entry = world.cpu.entry(identity, span)?;
                let header = SourceControlSemantics {
                    source: self.source,
                    solver: &mut self.solver,
                }
                .header(entry.sort, span)?;
                if header != Some(ControlHeader::TaskError)
                    || entry.envelope != ControlEnvelope::ScopeFree
                {
                    return Err(error(
                        "worker result cannot retain a scoped CPU control",
                        span,
                    ));
                }
                controls.push((ordinal, identity));
            }
        }
        Ok(controls)
    }

    fn cpu_complete_pack(
        &mut self,
        mut world: World,
        scope: ControlScope,
        pack: &PendingControlPack,
        span: Span,
    ) -> Result<Vec<(World, CpuSourceTaskCompletion)>, Diagnostic> {
        let PendingControlPack::Captured {
            worker,
            slots,
            controls,
        } = pack
        else {
            return Err(error(
                "CPU completion requires its actual retained launch capture pack",
                span,
            ));
        };
        let prefix = world.stack.len();
        for slot in slots {
            if let Some(guard) = &slot.guard {
                self.retire(&mut world, guard, true, span)?;
            }
        }
        for slot in slots {
            let mut value = self.clone_value(&slot.value, span)?;
            if let Data::Control(control) = &mut value.data {
                let original = control
                    .identity
                    .ok_or_else(|| error("retained capture lost its control identity", span))?;
                let saved = controls
                    .iter()
                    .find(|(identity, _)| *identity == original)
                    .ok_or_else(|| {
                        error(
                            "retained capture lost its whole original control packet",
                            span,
                        )
                    })?;
                control.identity = Some(world.cpu.insert(saved.1.clone(), span)?);
            }
            world.stack.push(value);
        }
        let source = self.source;
        let name = match &source.declarations[worker.declaration] {
            Declaration::Function(function) => &function.name,
            Declaration::GenericWord(word) => &word.name,
        };
        let signature = CallSignature {
            declaration: worker.declaration,
            parameters: worker.parameters.clone(),
            inputs: worker.inputs.clone(),
            outputs: worker.outputs.clone(),
            modes: worker.modes.clone(),
            relations: worker.relations.clone(),
        };
        let destination = world
            .cpu
            .regions
            .get(&scope)
            .map(|(_, parent)| *parent)
            .ok_or_else(|| error("fresh task lost its verified enclosing source region", span))?;
        let current = self.region;
        self.region = destination;
        let worker_boundary = self.cpu_worker_boundary;
        self.cpu_worker_boundary = true;
        world.cpu_call_exit = None;
        let completed = self.call_resolved(world, name, signature, span);
        self.cpu_worker_boundary = worker_boundary;
        self.region = current;
        let mut results = Vec::new();
        for mut world in completed? {
            let child = world.cpu_call_exit.as_ref().ok_or_else(|| {
                error(
                    "worker completion lacks its selected sealed full source row receipt",
                    span,
                )
            })?;
            if child.kind.is_some() {
                results.push((world, CpuSourceTaskCompletion::Retired));
                continue;
            }
            if world.stack.len() != prefix.saturating_add(worker.outputs.len()) {
                return Err(error(
                    "CPU completion did not produce its entire ordered result pack",
                    span,
                ));
            }
            let output_values = world.stack.split_off(prefix);
            for value in &output_values {
                self.cpu_record_value_retirements(&mut world, value, span)?;
            }
            let controls = self.cpu_store_completed_controls(&mut world, &output_values, span)?;
            results.push((
                world,
                CpuSourceTaskCompletion::Completed {
                    results: output_values,
                    controls,
                },
            ));
        }
        Ok(results)
    }

    fn cpu_retire_captures(
        &mut self,
        world: &mut World,
        pack: &PendingControlPack,
        span: Span,
    ) -> Result<(), Diagnostic> {
        match pack {
            PendingControlPack::Captured {
                slots, controls, ..
            } => {
                for slot in slots {
                    if let Some(guard) = &slot.guard {
                        self.retire(world, guard, true, span)?;
                    }
                }
                let mut takes = Vec::new();
                for slot in slots {
                    if slot.mode == ParameterMode::Take {
                        if let Data::Control(control) = &slot.value.data {
                            let original = control.identity.ok_or_else(|| {
                                error("captured control identity is absent", span)
                            })?;
                            let saved = controls
                                .iter()
                                .find(|(identity, _)| *identity == original)
                                .ok_or_else(|| {
                                    error("captured cleanup lost its exact original packet", span)
                                })?;
                            let identity = world.cpu.insert(saved.1.clone(), span)?;
                            let value = self.cpu_value(world, identity, control.pending, span)?;
                            self.retire(world, &value, false, span)?;
                        } else {
                            takes.extend(
                                self.leaves(&slot.value, span)?
                                    .into_iter()
                                    .map(|leaf| leaf.place),
                            );
                        }
                    } else {
                        self.temporary(world, &slot.value, span)?;
                    }
                }
                self.op(
                    world,
                    Op::CallBoundary {
                        callee: "cpu.scope-owned-capture-retirement".into(),
                        takes,
                        results: Vec::new(),
                    },
                    span,
                )?;
            }
            PendingControlPack::Completed {
                results, controls, ..
            } => {
                for (ordinal, value) in results.iter().enumerate() {
                    if let Data::Control(control) = &value.data {
                        let original = control.identity.ok_or_else(|| {
                            error("completed cleanup lost its control identity", span)
                        })?;
                        let saved = controls
                            .iter()
                            .find(|(output, identity, _)| {
                                *output == ordinal && *identity == original
                            })
                            .ok_or_else(|| {
                                error(
                                    "completed cleanup lost its exact saved result control",
                                    span,
                                )
                            })?;
                        let identity = world.cpu.insert(saved.2.clone(), span)?;
                        let restored = self.cpu_value(world, identity, control.pending, span)?;
                        self.retire(world, &restored, true, span)?;
                    } else {
                        self.retire(world, value, true, span)?;
                    }
                }
            }
            PendingControlPack::Input { .. } | PendingControlPack::Retired { .. } => {}
            #[cfg(test)]
            PendingControlPack::Conditional { .. } => {}
        }
        Ok(())
    }

    fn cpu_prestart_cancelled(
        &mut self,
        mut world: World,
        pack: &PendingControlPack,
        span: Span,
    ) -> Result<(World, CpuSourceTaskCompletion), Diagnostic> {
        let PendingControlPack::Captured { worker, slots, .. } = pack else {
            return Err(error(
                "prestart cancellation requires its actual unchanged capture packet",
                span,
            ));
        };
        if slots.len() != worker.inputs.len() {
            return Err(error(
                "prestart cancellation omitted an ordered capture slot",
                span,
            ));
        }
        let mut borrowed = Vec::new();
        for (ordinal, slot) in slots.iter().enumerate() {
            if slot.input_ordinal != ordinal || slot.mode != worker.modes[ordinal] {
                return Err(error(
                    "prestart cancellation changed its authenticated capture modes",
                    span,
                ));
            }
            self.solver
                .unify_type(slot.sort, worker.inputs[ordinal], span)?;
            if matches!(slot.mode, ParameterMode::In | ParameterMode::InOut) {
                let leaves = self.leaves(&slot.value, span)?;
                let places = leaves.iter().map(|leaf| leaf.place).collect::<Vec<_>>();
                world
                    .cursor
                    .actual(span)?
                    .check_symbolic_cpu_capture_initialized(&places, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?;
                for leaf in leaves {
                    let snapshot = world
                        .cursor
                        .actual(span)?
                        .cpu_storage_snapshot(leaf.place, &mut self.budget)
                        .map_err(|cause| cursor_error(cause, span))?;
                    borrowed.push((leaf.place, snapshot));
                }
            }
        }
        let recording = self.cpu_recording;
        self.cpu_recording = false;
        let retired = self.cpu_retire_captures(&mut world, pack, span);
        self.cpu_recording = recording;
        retired?;
        for (place, snapshot) in borrowed {
            let actual = world
                .cursor
                .actual(span)?
                .cpu_storage_snapshot(place, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            if actual != snapshot {
                return Err(error(
                    "prestart cancellation changed actual borrowed capture storage",
                    span,
                ));
            }
        }
        Ok((world, CpuSourceTaskCompletion::Retired))
    }

    fn cpu_join(&mut self, mut world: World, span: Span) -> Result<Vec<World>, Diagnostic> {
        let value = self.pop(&mut world, span)?;
        let identity = Self::cpu_identity(&value, span)?;
        let entry = world.cpu.entry(identity, span)?.clone();
        let ControlPacket::Task(original) = &entry.packet else {
            return Err(error(
                "task.join requires its whole authenticated pending worker packet",
                span,
            ));
        };
        let pending = match &value.data {
            Data::Control(value) => value.pending,
            _ => None,
        };
        let pack = pending
            .and_then(|key| world.cpu.pending.get(&key).map(|(_, pack)| pack))
            .unwrap_or(original)
            .clone();
        let mut exits = Vec::new();
        for cursor in world
            .cursor
            .actual(span)?
            .cpu_cases(&mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?
        {
            let mut branch = self.fork(&world, span)?;
            branch.cursor = CpuSourceWorldCursor::Actual(Box::new(cursor));
            let running = self.fork(&branch, span)?;
            let produced = match &pack {
                PendingControlPack::Captured { .. } => {
                    let ControlEnvelope::Fresh { scope } = entry.envelope else {
                        return Err(error(
                            "local launch packet lost its exact fresh scope",
                            span,
                        ));
                    };
                    let (prestart, retired) = self.cpu_prestart_cancelled(branch, &pack, span)?;
                    exits.push((prestart, retired, WorkerJobExit::PrestartCancelled));
                    self.cpu_complete_pack(running, scope, &pack, span)?
                }
                PendingControlPack::Input { .. } => {
                    for (prestart, retired) in
                        self.cpu_complete_inherited_task(branch, identity, false, span)?
                    {
                        exits.push((prestart, retired, WorkerJobExit::PrestartCancelled));
                    }
                    self.cpu_inherited_completion(running, identity, &entry, true, span)?
                }
                PendingControlPack::Completed { .. } => {
                    if original != &pack {
                        return Err(error(
                            "retained completion lacks its genuine current live-holder packet installation",
                            span,
                        ));
                    }
                    let exit = pending
                        .and_then(|key| running.cpu.pending_exits.get(&key))
                        .cloned()
                        .ok_or_else(|| {
                            error(
                                "completed task packet lost its exact selected whole-row receipt",
                                span,
                            )
                        })?;
                    exits.push((running, CpuSourceTaskCompletion::Existing, exit));
                    Vec::new()
                }
                PendingControlPack::Retired { .. } => {
                    return Err(error(
                        "task.join lost the selected completion status of a retired job",
                        span,
                    ));
                }
                #[cfg(test)]
                PendingControlPack::Conditional { .. } => {
                    return Err(error(
                        "conditional task.join requires the genuine missing worker-body and complete result-pack producer",
                        span,
                    ));
                }
            };
            self.bound_cases(exits.len().saturating_add(produced.len()), span)?;
            for (mut branch, completed) in produced {
                let exit = branch.cpu_call_exit.take().ok_or_else(|| {
                    error(
                        "task.join lacks the selected child source replay receipt",
                        span,
                    )
                })?;
                exits.push((branch, completed, WorkerJobExit::Running(exit)));
            }
        }
        let mut results = Vec::new();
        for (mut branch, completed, exit) in exits {
            let kind = exit.kind();
            if kind == Some(WorkerExitKind::Domain) {
                branch.cpu_exit = Some(WorkerExitKind::Domain);
                branch.dead = true;
                branch.cpu.discard(identity, span)?;
                if let Some(pending) = pending {
                    branch.cpu.remove_pending(&pending, span)?;
                    branch.cpu.pending_exits.remove(&pending);
                }
                self.push_world(&mut results, branch, span)?;
                continue;
            }
            if branch.dead || !branch.cursor.actual(span)?.source_may_return() {
                return Err(error(
                    "task.join cannot resume a nonreturning parent source frame",
                    span,
                ));
            }
            let alternative = match kind {
                None => {
                    if !matches!(
                        completed,
                        CpuSourceTaskCompletion::Completed { .. }
                            | CpuSourceTaskCompletion::Existing
                    ) {
                        return Err(error(
                            "completed worker boundary lacks its actual ordered result packet",
                            span,
                        ));
                    }
                    0
                }
                Some(WorkerExitKind::Cancelled) => 1,
                Some(WorkerExitKind::Failed) => 2,
                Some(WorkerExitKind::Domain) => unreachable!(),
            };
            self.cpu_install_task_completion(
                &mut branch,
                control::InputCaptureOwner::Live(identity),
                completed,
                &[&value],
                span,
            )?;
            let output = self.cpu_join_task_recorded(&mut branch, identity, &value, span)?;
            self.cpu_refine_task_recorded(&mut branch, output, alternative, span)?;
            let result_pending = if alternative == 0 {
                if let Some(pending) = pending {
                    let scope = branch
                        .cpu
                        .pending
                        .get(&pending)
                        .ok_or_else(|| {
                            error(
                                "joined completed task lost its actual scope-owned slot",
                                span,
                            )
                        })?
                        .0;
                    self.cpu_retain_joined_task_recorded(
                        &mut branch,
                        pending,
                        scope,
                        output,
                        span,
                    )?;
                    branch.cpu.pending_exits.insert(pending, exit);
                }
                pending
            } else {
                if let Some(pending) = pending {
                    branch.cpu.remove_pending(&pending, span)?;
                    branch.cpu.pending_exits.remove(&pending);
                }
                None
            };
            let value = self.cpu_value(&branch, output, result_pending, span)?;
            branch.stack.push(value);
            self.push_world(&mut results, branch, span)?;
        }
        Ok(results)
    }

    fn cpu_complete_inherited_task(
        &mut self,
        mut world: World,
        identity: ControlIdentity,
        running: bool,
        span: Span,
    ) -> Result<Vec<(World, CpuSourceTaskCompletion)>, Diagnostic> {
        self.charge(world.cpu.source_state_count(), span)?;
        let entry = world.cpu.entry(identity, span)?.clone();
        let ControlPacket::Task(PendingControlPack::Input {
            input_ordinal,
            control_path,
            worker,
        }) = &entry.packet
        else {
            return Err(error(
                "inherited completion lost its original owning Task packet",
                span,
            ));
        };
        let prefix = world.stack.len();
        let operand = self.cpu_value(&world, identity, None, span)?;
        let captures = self.cpu_import_original_task_captures_recorded(
            &mut world,
            control::InputCaptureOwner::Live(identity),
            &[&operand],
            span,
        )?;
        let mut captures = captures.into_iter();
        for (ordinal, (sort, mode)) in worker.inputs.iter().zip(&worker.modes).enumerate() {
            let value = if matches!(mode, ParameterMode::Copy | ParameterMode::Take) {
                let Some(JointControlResult::Recovered {
                    input_ordinal: actual,
                    sort: actual_sort,
                    origin,
                }) = captures.next()
                else {
                    return Err(error(
                        "inherited capture expansion omitted an ordered owning or Copy slot",
                        span,
                    ));
                };
                if actual != ordinal {
                    return Err(error(
                        "inherited capture expansion reordered its original worker slots",
                        span,
                    ));
                }
                self.solver.unify_type(actual_sort, *sort, span)?;
                self.cpu_recovered_value(&mut world, *sort, origin, span)?
            } else {
                let origin = o::CpuInheritedOrigin::new(
                    *input_ordinal,
                    control_path.clone(),
                    o::CpuInheritedSlot::Capture(ordinal),
                    Vec::new(),
                );
                let kind = match mode {
                    ParameterMode::In => InputKind::Shared,
                    ParameterMode::InOut => InputKind::Exclusive,
                    ParameterMode::Copy | ParameterMode::Take => unreachable!(),
                };
                self.cpu_import_data(&mut world, *sort, &origin, kind, span)?
            };
            world.stack.push(value);
        }
        if captures.next().is_some() {
            return Err(error(
                "inherited capture expansion added a slot outside its original worker",
                span,
            ));
        }
        if !running {
            let captures = world.stack.split_off(prefix);
            if captures.len() != worker.inputs.len() {
                return Err(error(
                    "inherited prestart gate lost its entire actual capture packet",
                    span,
                ));
            }
            let mut borrowed = Vec::new();
            for (value, mode) in captures.iter().zip(&worker.modes) {
                let leaves = self.leaves(value, span)?;
                let places = leaves.iter().map(|leaf| leaf.place).collect::<Vec<_>>();
                world
                    .cursor
                    .actual(span)?
                    .check_symbolic_cpu_capture_initialized(&places, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?;
                if matches!(mode, ParameterMode::In | ParameterMode::InOut) {
                    for leaf in leaves {
                        let snapshot = world
                            .cursor
                            .actual(span)?
                            .cpu_storage_snapshot(leaf.place, &mut self.budget)
                            .map_err(|cause| cursor_error(cause, span))?;
                        borrowed.push((leaf.place, snapshot));
                    }
                }
            }
            let recording = self.cpu_recording;
            self.cpu_recording = false;
            let retired = (|| {
                for (value, mode) in captures.iter().zip(&worker.modes).rev() {
                    if *mode == ParameterMode::Take {
                        self.retire(&mut world, value, true, span)?;
                    } else {
                        self.temporary(&mut world, value, span)?;
                    }
                }
                Ok::<(), Diagnostic>(())
            })();
            self.cpu_recording = recording;
            retired?;
            for (place, snapshot) in borrowed {
                let actual = world
                    .cursor
                    .actual(span)?
                    .cpu_storage_snapshot(place, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?;
                if actual != snapshot {
                    return Err(error(
                        "inherited prestart retirement changed actual borrowed storage",
                        span,
                    ));
                }
            }
            return Ok(vec![(world, CpuSourceTaskCompletion::Retired)]);
        }
        let source = self.source;
        let name = match &source.declarations[worker.declaration] {
            Declaration::Function(function) => &function.name,
            Declaration::GenericWord(word) => &word.name,
        };
        let signature = CallSignature {
            declaration: worker.declaration,
            parameters: worker.parameters.clone(),
            inputs: worker.inputs.clone(),
            outputs: worker.outputs.clone(),
            modes: worker.modes.clone(),
            relations: worker.relations.clone(),
        };
        let mut completed = Vec::new();
        let worker_boundary = self.cpu_worker_boundary;
        self.cpu_worker_boundary = true;
        world.cpu_call_exit = None;
        let worlds = self.call_resolved(world, name, signature, span);
        self.cpu_worker_boundary = worker_boundary;
        for mut world in worlds? {
            let child = world.cpu_call_exit.as_ref().ok_or_else(|| {
                error(
                    "inherited worker completion lacks its selected sealed full source row receipt",
                    span,
                )
            })?;
            if child.kind.is_some() {
                completed.push((world, CpuSourceTaskCompletion::Retired));
                continue;
            }
            if world.stack.len() != prefix.saturating_add(worker.outputs.len()) {
                return Err(error(
                    "inherited task completion lost its complete actual worker result row",
                    span,
                ));
            }
            let results = world.stack.split_off(prefix);
            for value in &results {
                self.cpu_record_value_retirements(&mut world, value, span)?;
            }
            let controls = self.cpu_store_completed_controls(&mut world, &results, span)?;
            completed.push((
                world,
                CpuSourceTaskCompletion::Completed { results, controls },
            ));
        }
        Ok(completed)
    }

    fn cpu_bind_terminal_inherited_pending(
        &mut self,
        mut world: World,
        identity: ControlIdentity,
        span: Span,
    ) -> Result<(World, Option<CpuSourceInheritedCaptureFrame>), Diagnostic> {
        let Some((
            scope,
            PendingControlPack::Input {
                input_ordinal,
                control_path,
                worker,
            },
        )) = world.cpu.pending.get(&identity)
        else {
            return Ok((world, None));
        };
        self.charge(world.cpu.source_state_count(), span)?;
        let (scope, input_ordinal, control_path, worker) =
            (*scope, *input_ordinal, control_path.clone(), worker.clone());
        let recovered = self.cpu_import_original_task_captures_recorded(
            &mut world,
            control::InputCaptureOwner::Pending {
                job: identity,
                scope,
            },
            &[],
            span,
        )?;
        let mut recovered = recovered.into_iter();
        let mut values = Vec::new();
        self.reserve_nodes(&mut values, worker.inputs.len(), worker.inputs.len(), span)?;
        for (ordinal, (sort, mode)) in worker.inputs.iter().zip(&worker.modes).enumerate() {
            let value = if matches!(mode, ParameterMode::Copy | ParameterMode::Take) {
                let Some(JointControlResult::Recovered {
                    input_ordinal: actual,
                    sort: actual_sort,
                    origin,
                }) = recovered.next()
                else {
                    return Err(error(
                        "retained inherited packet omitted an ordered Copy or owning slot",
                        span,
                    ));
                };
                if actual != ordinal {
                    return Err(error(
                        "retained inherited packet reordered its original capture slots",
                        span,
                    ));
                }
                self.solver.unify_type(actual_sort, *sort, span)?;
                self.cpu_recovered_value(&mut world, *sort, origin, span)?
            } else {
                let kind = match mode {
                    ParameterMode::In => InputKind::Shared,
                    ParameterMode::InOut => InputKind::Exclusive,
                    ParameterMode::Copy | ParameterMode::Take => unreachable!(),
                };
                let inherited = o::CpuInheritedOrigin::new(
                    input_ordinal,
                    control_path.clone(),
                    o::CpuInheritedSlot::Capture(ordinal),
                    Vec::new(),
                );
                self.cpu_import_data(&mut world, *sort, &inherited, kind, span)?
            };
            values.push(value);
        }
        if recovered.next().is_some() {
            return Err(error(
                "retained inherited packet contains an extra recovered capture",
                span,
            ));
        }
        Ok((
            world,
            Some(CpuSourceInheritedCaptureFrame { worker, values }),
        ))
    }

    fn cpu_inherited_completion(
        &mut self,
        world: World,
        identity: ControlIdentity,
        entry: &ControlEntry,
        newly_joined: bool,
        span: Span,
    ) -> Result<Vec<(World, CpuSourceTaskCompletion)>, Diagnostic> {
        let ControlPacket::Task(PendingControlPack::Input {
            input_ordinal,
            control_path,
            worker,
        }) = &entry.packet
        else {
            return Err(error(
                "inherited task completion lost its whole input-relative envelope",
                span,
            ));
        };
        if newly_joined {
            return self.cpu_complete_inherited_task(world, identity, true, span);
        }
        let mut worlds = vec![(world, Vec::new())];
        for (ordinal, sort) in worker.outputs.iter().enumerate() {
            let mut next = Vec::new();
            for (mut world, mut values) in worlds {
                if let Some(relation) = &worker.relations[ordinal] {
                    let origin = o::CpuInheritedOrigin::new(
                        *input_ordinal,
                        control_path.clone(),
                        o::CpuInheritedSlot::Result(ordinal),
                        Vec::new(),
                    );
                    let input_kind = if relation.mode == ParameterMode::InOut {
                        InputKind::Exclusive
                    } else {
                        InputKind::Shared
                    };
                    let result =
                        self.cpu_import_data(&mut world, *sort, &origin, input_kind, span)?;
                    let kind = if relation.mode == ParameterMode::InOut {
                        LoanKind::Exclusive
                    } else {
                        LoanKind::Shared
                    };
                    let region = world.cpu.invocation_region.ok_or_else(|| {
                        error(
                            "inherited result lacks its real source invocation region",
                            span,
                        )
                    })?;
                    let borrowed = self.borrow_value(&mut world, &result, kind, region, span)?;
                    self.temporary(&mut world, &result, span)?;
                    values.push(borrowed);
                    next.push((world, values));
                } else if self.solver.control_parts(*sort, span)?.is_some() {
                    let identity = world.cpu.insert(
                        ControlEntry {
                            sort: *sort,
                            envelope: ControlEnvelope::ScopeFree,
                            mode: ParameterMode::Take,
                            packet: ControlPacket::Error,
                            alternative: None,
                            path: None,
                        },
                        span,
                    )?;
                    values.push(self.cpu_value(&world, identity, None, span)?);
                    next.push((world, values));
                } else {
                    let origin = o::CpuInheritedOrigin::new(
                        *input_ordinal,
                        control_path.clone(),
                        o::CpuInheritedSlot::Result(ordinal),
                        Vec::new(),
                    );
                    let value =
                        self.cpu_import_data(&mut world, *sort, &origin, InputKind::Owned, span)?;
                    values.push(value);
                    next.push((world, values));
                }
            }
            self.bound_cases(next.len(), span)?;
            worlds = next;
        }
        let mut completed = Vec::with_capacity(worlds.len());
        for (mut world, results) in worlds {
            let controls = self.cpu_store_completed_controls(&mut world, &results, span)?;
            completed.push((
                world,
                CpuSourceTaskCompletion::Completed { results, controls },
            ));
        }
        Ok(completed)
    }

    fn cpu_import_data(
        &mut self,
        world: &mut World,
        sort: Ty,
        origin: &o::CpuInheritedOrigin,
        kind: InputKind,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        if let Some(value) = world.cpu.latent.get(origin) {
            let value = self.clone_value(value, span)?;
            if let Some(actual) = value.ty {
                self.solver.unify_type(actual, sort, span)?;
            }
            if kind == InputKind::Owned {
                self.require_owned(world, &value, span)?;
                world.cpu.latent.remove(origin);
            }
            return Ok(value);
        }
        Err(error(
            "inherited CPU import lost its exact original envelope data binding",
            span,
        ))
    }

    fn cpu_inherited_binding(
        &mut self,
        world: &World,
        arguments: &[Value],
        origin: &o::CpuInheritedOrigin,
        span: Span,
    ) -> Result<(Value, Vec<LoanPathStep>), Diagnostic> {
        #[allow(clippy::too_many_arguments)]
        fn resolve(
            lower: &mut Lower<'_>,
            world: &World,
            value: &Value,
            entry: &ControlEntry,
            path: &[usize],
            slot: &o::CpuInheritedSlot,
            depth: usize,
            span: Span,
        ) -> Result<Value, Diagnostic> {
            if depth >= lower.limits.max_depth.min(128) {
                return Err(error("CPU inherited binding depth exhausted", span));
            }
            lower.charge(path.len().saturating_add(1), span)?;
            if let Some((ordinal, tail)) = path.split_first()
                && let ControlPacket::Task(PendingControlPack::Captured {
                    slots, controls, ..
                }) = &entry.packet
            {
                let nested = slots.get(*ordinal).ok_or_else(|| {
                    error("CPU inherited binding omits a nested capture ordinal", span)
                })?;
                let identity = Lower::cpu_identity(&nested.value, span)?;
                let nested_entry = controls
                    .iter()
                    .find(|(actual, _)| *actual == identity)
                    .map(|(_, entry)| entry)
                    .ok_or_else(|| {
                        error(
                            "CPU inherited binding lost its nested whole control packet",
                            span,
                        )
                    })?;
                return resolve(
                    lower,
                    world,
                    &nested.value,
                    nested_entry,
                    tail,
                    slot,
                    depth + 1,
                    span,
                );
            }
            if path.is_empty() {
                let retained = match (&entry.packet, slot) {
                    (
                        ControlPacket::Task(PendingControlPack::Captured { slots, .. }),
                        o::CpuInheritedSlot::Capture(ordinal),
                    ) => slots
                        .get(*ordinal)
                        .map(|slot| slot.guard.as_ref().unwrap_or(&slot.value)),
                    (
                        ControlPacket::Task(PendingControlPack::Completed { results, .. }),
                        o::CpuInheritedSlot::Result(ordinal),
                    ) => results.get(*ordinal),
                    (ControlPacket::Send { .. }, o::CpuInheritedSlot::Message)
                    | (ControlPacket::Receive { .. }, o::CpuInheritedSlot::Received) => {
                        let Data::Control(control) = &value.data else {
                            return Err(error(
                                "CPU inherited channel binding is not a whole control",
                                span,
                            ));
                        };
                        control
                            .pending
                            .and_then(|pending| world.cpu.messages.get(&pending))
                    }
                    _ => None,
                };
                if let Some(retained) = retained {
                    return lower.clone_value(retained, span);
                }
            }
            let incoming = entry.path.as_ref().ok_or_else(|| {
                error(
                    "CPU inherited binding has no actual retained storage packet",
                    span,
                )
            })?;
            let mut control_path = incoming.control_path.clone();
            control_path.extend_from_slice(path);
            let key = o::CpuInheritedOrigin::new(
                incoming.input_ordinal,
                control_path,
                slot.clone(),
                Vec::new(),
            );
            let retained = world.cpu.latent.get(&key).ok_or_else(|| {
                error(
                    "CPU inherited binding lost its exact incoming data slot",
                    span,
                )
            })?;
            lower.clone_value(retained, span)
        }
        let argument = arguments.get(origin.control_input).ok_or_else(|| {
            error(
                "CPU inherited binding names an absent full input ordinal",
                span,
            )
        })?;
        let identity = Self::cpu_identity(argument, span)?;
        let entry = world.cpu.entry(identity, span)?;
        let value = resolve(
            self,
            world,
            argument,
            entry,
            &origin.control_path,
            &origin.slot,
            0,
            span,
        )?;
        self.charge(origin.projection.len(), span)?;
        Ok((value, origin.projection.clone()))
    }

    pub(super) fn cpu_leaf_projection(
        &mut self,
        world: &World,
        leaf: &Leaf,
        relative: &[LoanPathStep],
        span: Span,
    ) -> Result<Vec<LoanPathStep>, Diagnostic> {
        let lens = world
            .cursor
            .actual(span)?
            .symbolic_cpu_source_lens(leaf.place, leaf.loan, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let prefix = lens.projection();
        let count = prefix
            .len()
            .checked_add(relative.len())
            .ok_or_else(|| error("CPU tagged storage projection length overflow", span))?;
        if count > self.limits.max_depth.min(128) {
            return Err(error("CPU tagged storage projection depth exhausted", span));
        }
        let mut projection = Vec::new();
        self.reserve_nodes(&mut projection, count, count.saturating_add(1), span)?;
        projection.extend_from_slice(prefix);
        projection.extend_from_slice(relative);
        Ok(projection)
    }

    fn cpu_seed_data(
        &mut self,
        world: &mut World,
        sort: Ty,
        origin: &o::CpuInheritedOrigin,
        kind: InputKind,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        if self.solver.control_parts(sort, span)?.is_some() {
            return Err(error(
                "an inherited control cannot become a data storage descriptor",
                span,
            ));
        }
        let mut value = self.layout(sort, false, 0, span)?;
        let required = if kind == InputKind::Shared {
            TypeConstraint::Share
        } else {
            TypeConstraint::Transfer
        };
        self.solver
            .require_bounds(sort, CapabilitySet::single(required), span)?;
        let capabilities = o::Capabilities {
            transfer: self
                .solver
                .proves_capability(sort, TypeConstraint::Transfer, span)?,
            share: self
                .solver
                .proves_capability(sort, TypeConstraint::Share, span)?,
        };
        #[allow(clippy::too_many_arguments)]
        fn seed(
            lower: &mut Lower<'_>,
            world: &mut World,
            value: &mut Value,
            origin: &o::CpuInheritedOrigin,
            kind: InputKind,
            capabilities: o::Capabilities,
            path: &mut Vec<LoanPathStep>,
            span: Span,
        ) -> Result<Term, Diagnostic> {
            let root = match &mut value.data {
                Data::Copy => {
                    value.scalar = Some(lower.scalar_id(span)?);
                    Lifetime::FunctionRoot.into()
                }
                Data::Control(_) => {
                    return Err(error(
                        "control appeared in an inherited data aggregate",
                        span,
                    ));
                }
                Data::Leaf(leaf) => {
                    let mut actual = origin.clone();
                    actual.projection.extend_from_slice(path);
                    if kind == InputKind::Owned {
                        world
                            .cursor
                            .actual_mut(span)?
                            .seed_symbolic_cpu_recovered_owner(
                                &actual,
                                leaf.place,
                                capabilities,
                                &mut lower.budget,
                            )
                    } else {
                        world
                            .cursor
                            .actual_mut(span)?
                            .seed_symbolic_cpu_envelope_path(
                                &actual,
                                leaf.place,
                                kind,
                                capabilities,
                                &mut lower.budget,
                            )
                    }
                    .map_err(|error| cursor_error(error, span))?;
                    // An envelope slot is not an ordinary interface data input.
                    // Only a checked storage equation may establish that relation.
                    leaf.origin = None;
                    leaf.inherited_origin = Some(actual);
                    world.cpu.data_roles.insert(leaf.place, None);
                    world
                        .cursor
                        .actual(span)?
                        .symbolic_lifetime_maybe(leaf.place, &mut lower.budget)
                        .map_err(|error| cursor_error(error, span))?
                        .into()
                }
                Data::Record(fields) => {
                    let mut root = None;
                    for (ordinal, field) in fields.iter_mut().enumerate() {
                        path.push(LoanPathStep::RecordField(ordinal));
                        let term =
                            seed(lower, world, field, origin, kind, capabilities, path, span)?;
                        path.pop();
                        if !matches!(field.data, Data::Copy) {
                            root.get_or_insert(term);
                        }
                    }
                    root.unwrap_or(Lifetime::FunctionRoot.into())
                }
            };
            value.root = root;
            Ok(root)
        }
        seed(
            self,
            world,
            &mut value,
            origin,
            kind,
            capabilities,
            &mut Vec::new(),
            span,
        )?;
        self.register_slots(world, &value, false, span)?;
        self.cpu_record_original_inherited_aggregate(world, origin, kind, &value, span)?;
        Ok(value)
    }

    #[allow(clippy::too_many_arguments)]
    fn bind_symbolic_cpu_input(
        &mut self,
        world: &mut World,
        input: usize,
        path: &[usize],
        sort: Ty,
        alternative: Option<usize>,
        depth: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if depth >= self.limits.max_depth.min(128) {
            return Err(error("inherited CPU input envelope depth exhausted", span));
        }
        self.charge(path.len().saturating_add(1), span)?;
        let Some((head, arguments)) = self.solver.control_parts(sort, span)? else {
            return Err(error(
                "inherited CPU envelope requires its exact control sort",
                span,
            ));
        };
        match head {
            SymbolicControlHead::Task { declaration }
            | SymbolicControlHead::TaskSpawn { declaration }
            | SymbolicControlHead::TaskOutcome { declaration } => {
                let worker = universal_worker_arguments(
                    self.source,
                    &mut self.solver,
                    declaration,
                    &arguments,
                    span,
                )?;
                if matches!(head, SymbolicControlHead::TaskOutcome { .. }) {
                    if alternative.is_none_or(|selected| selected == 0) {
                        for (ordinal, sort) in worker.outputs.iter().enumerate() {
                            if self.solver.control_parts(*sort, span)?.is_some() {
                                continue;
                            }
                            let kind = match &worker.relations[ordinal] {
                                Some(relation) if relation.mode == ParameterMode::InOut => {
                                    InputKind::Exclusive
                                }
                                Some(_) => InputKind::Shared,
                                None => InputKind::Owned,
                            };
                            let origin = o::CpuInheritedOrigin::new(
                                input,
                                path.to_vec(),
                                o::CpuInheritedSlot::Result(ordinal),
                                Vec::new(),
                            );
                            let value = self.cpu_seed_data(world, *sort, &origin, kind, span)?;
                            world.cpu.latent.insert(origin, value);
                        }
                    }
                    return Ok(());
                }
                for (ordinal, (sort, mode)) in worker.inputs.iter().zip(&worker.modes).enumerate() {
                    if self.solver.control_parts(*sort, span)?.is_some() {
                        let mut nested = path.to_vec();
                        nested.push(ordinal);
                        self.bind_symbolic_cpu_input(
                            world,
                            input,
                            &nested,
                            *sort,
                            None,
                            depth + 1,
                            span,
                        )?;
                        continue;
                    }
                    let kind = match mode {
                        ParameterMode::In => InputKind::Shared,
                        ParameterMode::InOut => InputKind::Exclusive,
                        ParameterMode::Take | ParameterMode::Copy => InputKind::Owned,
                    };
                    let origin = o::CpuInheritedOrigin::new(
                        input,
                        path.to_vec(),
                        o::CpuInheritedSlot::Capture(ordinal),
                        Vec::new(),
                    );
                    let value = self.cpu_seed_data(world, *sort, &origin, kind, span)?;
                    world.cpu.latent.insert(origin, value);
                }
            }
            SymbolicControlHead::ChannelSend => {
                let payload = *arguments
                    .first()
                    .ok_or_else(|| error("inherited send omits its exact message sort", span))?;
                if alternative.is_none_or(|selected| selected != 0) {
                    let origin = o::CpuInheritedOrigin::new(
                        input,
                        path.to_vec(),
                        o::CpuInheritedSlot::Message,
                        Vec::new(),
                    );
                    let value =
                        self.cpu_seed_data(world, payload, &origin, InputKind::Owned, span)?;
                    world.cpu.latent.insert(origin, value);
                }
            }
            SymbolicControlHead::ChannelReceive => {
                let payload = *arguments
                    .first()
                    .ok_or_else(|| error("inherited receive omits its exact message sort", span))?;
                if alternative.is_none_or(|selected| selected == 0) {
                    let origin = o::CpuInheritedOrigin::new(
                        input,
                        path.to_vec(),
                        o::CpuInheritedSlot::Received,
                        Vec::new(),
                    );
                    let value =
                        self.cpu_seed_data(world, payload, &origin, InputKind::Owned, span)?;
                    world.cpu.latent.insert(origin, value);
                }
            }
            SymbolicControlHead::Sender
            | SymbolicControlHead::Receiver
            | SymbolicControlHead::TaskError => {}
        }
        Ok(())
    }

    fn cpu_retire_inherited_data(
        &mut self,
        world: &mut World,
        entry: &ControlEntry,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let Some(path) = &entry.path else {
            return Ok(());
        };
        let head = self
            .solver
            .control_parts(entry.sort, span)?
            .ok_or_else(|| error("inherited cleanup lost its exact control constructor", span))?
            .0;
        let external_job = matches!(head, SymbolicControlHead::Task { .. })
            || matches!(head, SymbolicControlHead::TaskSpawn { .. })
                && entry.alternative.is_none_or(|alternative| alternative == 0);
        self.cpu_release_inherited_data(world, path, external_job, span)
    }

    fn cpu_export_inherited_data(
        &mut self,
        world: &mut World,
        identity: ControlIdentity,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let path = world.cpu.entry(identity, span)?.path.clone();
        if let Some(path) = path {
            self.cpu_release_inherited_data(world, &path, true, span)?;
        }
        Ok(())
    }

    fn cpu_release_inherited_data(
        &mut self,
        world: &mut World,
        path: &EnvelopePath,
        transfer: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let keys = world
            .cpu
            .latent
            .keys()
            .filter(|origin| {
                origin.control_input == path.input_ordinal
                    && origin.control_path.starts_with(&path.control_path)
            })
            .cloned()
            .collect::<Vec<_>>();
        self.charge(keys.len(), span)?;
        for origin in keys {
            let value = world
                .cpu
                .latent
                .remove(&origin)
                .ok_or_else(|| error("inherited cleanup lost its exact data slot", span))?;
            for leaf in self.leaves(&value, span)? {
                if leaf.loan.is_some() || world.cursor.actual(span)?.is_borrowed(leaf.place) {
                    continue;
                }
                if transfer {
                    self.op(world, Op::TransferOut { place: leaf.place }, span)?;
                } else {
                    self.op(world, Op::DropIfLive { place: leaf.place }, span)?;
                }
            }
        }
        Ok(())
    }

    fn cpu_match(
        &mut self,
        mut world: World,
        kind: crate::ast::CpuMatchKind,
        arms: &[Block],
        depth: usize,
        span: Span,
    ) -> Result<Vec<World>, Diagnostic> {
        use crate::ast::CpuMatchKind as K;
        let input = self.pop(&mut world, span)?;
        let identity = Self::cpu_identity(&input, span)?;
        let entry = world.cpu.entry(identity, span)?.clone();
        let expected = match kind {
            K::TaskSpawn => 6,
            K::TaskOutcome => 3,
            K::ChannelSend | K::ChannelReceive => 5,
        };
        if arms.len() != expected {
            return Err(error(
                "CPU match omits an ordered intrinsic alternative",
                span,
            ));
        }
        let head = self
            .solver
            .control_parts(entry.sort, span)?
            .ok_or_else(|| {
                error(
                    "CPU match input lacks exact normalized control identity",
                    span,
                )
            })?
            .0;
        if !matches!(
            (kind, head),
            (K::TaskSpawn, SymbolicControlHead::TaskSpawn { .. })
                | (K::TaskOutcome, SymbolicControlHead::TaskOutcome { .. })
                | (K::ChannelSend, SymbolicControlHead::ChannelSend)
                | (K::ChannelReceive, SymbolicControlHead::ChannelReceive)
        ) {
            return Err(error(
                "CPU match kind differs from its exact indexed outcome constructor",
                span,
            ));
        }
        let pending = match &input.data {
            Data::Control(control) => control.pending,
            _ => None,
        };
        let mut results = Vec::new();
        for (alternative, body) in arms.iter().enumerate() {
            if entry
                .alternative
                .is_some_and(|selected| selected != alternative)
            {
                continue;
            }
            let branch = self.fork(&world, span)?;
            let branches = if kind == K::TaskOutcome
                && alternative == 0
                && matches!(
                    &entry.packet,
                    ControlPacket::Task(PendingControlPack::Input { .. })
                ) {
                let mut branches = Vec::new();
                for (mut branch, completed) in
                    self.cpu_inherited_completion(branch, identity, &entry, false, span)?
                {
                    self.cpu_install_task_completion(
                        &mut branch,
                        control::InputCaptureOwner::Live(identity),
                        completed,
                        &[&input],
                        span,
                    )?;
                    branches.push(branch);
                }
                branches
            } else {
                vec![branch]
            };
            for mut branch in branches {
                let entry = branch.cpu.entry(identity, span)?.clone();
                let unpacked = self.cpu_unpack_task_recorded(
                    &mut branch,
                    identity,
                    alternative,
                    &input,
                    pending,
                    span,
                )?;
                let control::ControlTransitionResult::Unpacked(relations) = unpacked.result()
                else {
                    return Err(error(
                        "recorded CPU match lost its exact Unpack results",
                        span,
                    ));
                };
                for relation in relations {
                    let value = match relation {
                        JointControlResult::Control { identity, .. } => {
                            self.cpu_value(&branch, *identity, pending, span)?
                        }
                        #[cfg(test)]
                        JointControlResult::DeclaredControl { .. } => {
                            return Err(error(
                                "declared nested control requires its checked original descriptor Unpack and materialization",
                                span,
                            ));
                        }
                        JointControlResult::Recovered {
                            input_ordinal,
                            sort,
                            origin,
                        } => {
                            if let ControlPacket::Task(PendingControlPack::Captured {
                                slots, ..
                            }) = &entry.packet
                            {
                                let slot = slots.get(*input_ordinal).ok_or_else(|| {
                                    error("CPU rejection lost an exact capture ordinal", span)
                                })?;
                                let mut value = self.clone_value(&slot.value, span)?;
                                if let CaptureOrigin::Control { identity } = origin
                                    && let Data::Control(control) = &mut value.data
                                {
                                    control.identity = Some(*identity);
                                }
                                value
                            } else if let Some(value) =
                                pending.and_then(|key| branch.cpu.messages.remove(&key))
                            {
                                value
                            } else {
                                self.cpu_recovered_value(&mut branch, *sort, origin.clone(), span)?
                            }
                        }
                        JointControlResult::Data {
                            output_ordinal,
                            sort,
                        }
                        | JointControlResult::Borrowed {
                            output_ordinal,
                            sort,
                            ..
                        } => {
                            if let ControlPacket::Task(PendingControlPack::Completed {
                                results,
                                ..
                            }) = &entry.packet
                            {
                                self.clone_value(
                                    results.get(*output_ordinal).ok_or_else(|| {
                                        error(
                                            "completed CPU envelope omits an ordered actual result",
                                            span,
                                        )
                                    })?,
                                    span,
                                )?
                            } else if let ControlPacket::Task(PendingControlPack::Input {
                                ..
                            }) = &entry.packet
                            {
                                return Err(error(
                                    "inherited completed outcome requires joint actual result-pack materialization",
                                    span,
                                ));
                            } else if let Some(value) =
                                pending.and_then(|key| branch.cpu.messages.remove(&key))
                            {
                                value
                            } else if let Some(path) = &entry.path {
                                let origin = o::CpuInheritedOrigin::new(
                                    path.input_ordinal,
                                    path.control_path.clone(),
                                    o::CpuInheritedSlot::Received,
                                    Vec::new(),
                                );
                                self.cpu_import_data(
                                    &mut branch,
                                    *sort,
                                    &origin,
                                    InputKind::Owned,
                                    span,
                                )?
                            } else {
                                return Err(error(
                                    "received CPU result lacks its actual successful receive storage",
                                    span,
                                ));
                            }
                        }
                    };
                    branch.stack.push(value);
                }
                if let Some(pending) = pending
                    && (kind == K::TaskSpawn && alternative != 0 || kind == K::TaskOutcome)
                {
                    branch.cpu.remove_pending(&pending, span)?;
                }
                if kind != K::TaskSpawn || alternative != 0 {
                    self.cpu_retire_inherited_data(&mut branch, &entry, span)?;
                }
                let produced = self.block(body, vec![branch], depth + 1)?;
                self.append_worlds(&mut results, produced, span)?;
            }
        }
        Ok(results)
    }

    fn cpu_recovered_value(
        &mut self,
        world: &mut World,
        sort: Ty,
        origin: CaptureOrigin,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let (input_ordinal, control_path, slot, projection) = match origin {
            CaptureOrigin::EnvelopeData {
                input_ordinal,
                control_path,
                slot,
                projection,
                ..
            } => {
                let slot = match slot {
                    EnvelopeDataSlot::Capture(ordinal) => o::CpuInheritedSlot::Capture(ordinal),
                    EnvelopeDataSlot::Result(ordinal) => o::CpuInheritedSlot::Result(ordinal),
                    EnvelopeDataSlot::Message => o::CpuInheritedSlot::Message,
                    EnvelopeDataSlot::Received => o::CpuInheritedSlot::Received,
                };
                (input_ordinal, control_path, slot, projection)
            }
            CaptureOrigin::Control { identity } => {
                return self.cpu_value(world, identity, None, span);
            }
            #[cfg(test)]
            CaptureOrigin::DeclarationData { .. } => {
                return Err(error(
                    "CPU recovery of a conditional declared capture requires its real descriptor session",
                    span,
                ));
            }
            CaptureOrigin::DataInput { .. } | CaptureOrigin::LocalData { .. } => {
                return Err(error(
                    "CPU recovery lost its exact original owned value binding",
                    span,
                ));
            }
        };
        if self.solver.control_parts(sort, span)?.is_some() {
            return Err(error(
                "inherited control recovery requires its checked original capture identity",
                span,
            ));
        }
        let origin = o::CpuInheritedOrigin::new(input_ordinal, control_path, slot, projection);
        self.cpu_import_data(world, sort, &origin, InputKind::Owned, span)
    }

    fn cpu_drain_scope(
        &mut self,
        world: World,
        scope: ControlScope,
        span: Span,
    ) -> Result<Vec<World>, Diagnostic> {
        let jobs = world
            .cpu
            .pending
            .iter()
            .filter(|(_, (region, _))| *region == scope)
            .map(|(identity, _)| *identity)
            .collect::<Vec<_>>();
        let mut worlds = vec![world];
        for identity in &jobs {
            let mut next = Vec::new();
            for mut world in worlds {
                let inherited = if world.dead {
                    None
                } else {
                    let (resumed, captures) =
                        self.cpu_bind_terminal_inherited_pending(world, *identity, span)?;
                    world = resumed;
                    captures
                };
                let Some((_, pack)) = world.cpu.pending.get(identity).cloned() else {
                    self.push_world(&mut next, world, span)?;
                    continue;
                };
                if world.dead {
                    self.cpu_retire_captures(&mut world, &pack, span)?;
                    world.cpu.remove_pending(identity, span)?;
                    self.push_world(&mut next, world, span)?;
                } else if let Some(frame) = inherited {
                    for (mut world, completed) in
                        self.cpu_complete_retained_inherited_frame(world, scope, frame, span)?
                    {
                        self.cpu_install_task_completion(
                            &mut world,
                            control::InputCaptureOwner::Pending {
                                job: *identity,
                                scope,
                            },
                            completed,
                            &[],
                            span,
                        )?;
                        self.push_world(&mut next, world, span)?;
                    }
                } else if matches!(pack, PendingControlPack::Captured { .. }) {
                    for (mut world, completed) in
                        self.cpu_complete_pack(world, scope, &pack, span)?
                    {
                        self.cpu_install_task_completion(
                            &mut world,
                            control::InputCaptureOwner::Pending {
                                job: *identity,
                                scope,
                            },
                            completed,
                            &[],
                            span,
                        )?;
                        self.push_world(&mut next, world, span)?;
                    }
                } else {
                    self.push_world(&mut next, world, span)?;
                }
            }
            worlds = next;
        }
        for world in &mut worlds {
            for identity in &jobs {
                if let Some((_, pack)) = world.cpu.remove_pending(identity, span)? {
                    self.cpu_retire_captures(world, &pack, span)?;
                }
            }
        }
        Ok(worlds)
    }

    #[allow(clippy::too_many_arguments)]
    fn cpu_atomic(
        &mut self,
        world: &mut World,
        operation: crate::ast::CpuAtomicOperation,
        scalar: TypeExpr,
        scope: crate::cpu_atomic_contract::Scope,
        order: Option<crate::cpu_atomic_contract::Order>,
        failure_order: Option<crate::cpu_atomic_contract::Order>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        use crate::ast::CpuAtomicOperation as A;
        let scalar = self.ty(scalar, span)?;
        let integer = self
            .solver
            .proves_capability(scalar, TypeConstraint::Integer, span)?;
        if !integer {
            let boolean = self.solver.concrete(Type::Bool, span)?;
            self.solver.unify_type(scalar, boolean, span)?;
        }
        let compare = matches!(operation, A::CompareExchange | A::CompareExchangeWeak);
        if operation == A::New {
            if order.is_some() || failure_order.is_some() {
                return Err(error("atomic.new has no memory-order operands", span));
            }
        } else {
            let order = order.ok_or_else(|| {
                error(
                    "CPU atomic operation requires an explicit memory order",
                    span,
                )
            })?;
            if operation == A::Load && !order.permits_load()
                || operation == A::Store && !order.permits_store()
                || compare && !failure_order.is_some_and(|failure| order.permits_failure(failure))
                || !compare && failure_order.is_some()
            {
                return Err(error(
                    "CPU atomic operation has an invalid exact memory-order contract",
                    span,
                ));
            }
        }
        if !integer
            && matches!(
                operation,
                A::FetchAdd
                    | A::FetchSub
                    | A::FetchMul
                    | A::FetchDiv
                    | A::FetchRem
                    | A::FetchShl
                    | A::FetchShr
                    | A::FetchNeg
            )
            || integer && operation == A::FetchNot
        {
            return Err(error(
                "CPU atomic operation is not admitted for its exact scalar",
                span,
            ));
        }
        let arguments = if operation == A::New
            || operation == A::Store
            || operation == A::Exchange
            || matches!(
                operation,
                A::FetchAdd
                    | A::FetchSub
                    | A::FetchMul
                    | A::FetchDiv
                    | A::FetchRem
                    | A::FetchShl
                    | A::FetchShr
                    | A::FetchAnd
                    | A::FetchOr
                    | A::FetchXor
            ) {
            1
        } else if compare {
            2
        } else {
            0
        };
        for _ in 0..arguments {
            self.cpu_scalar(world, scalar, span)?;
        }
        let cell = self.solver.intrinsic_application(
            if scope == crate::cpu_atomic_contract::Scope::Process {
                Intrinsic::Atomic
            } else {
                Intrinsic::ThreadAtomic
            },
            scalar,
            span,
        )?;
        if operation == A::New {
            let value = self.allocate(world, cell, false, span)?;
            world.stack.push(value);
        } else {
            let receiver = self.pop(world, span)?;
            let actual = receiver
                .ty
                .ok_or_else(|| error("CPU atomic receiver lacks exact nominal identity", span))?;
            self.solver.unify_type(actual, cell, span)?;
            // Explicit atomic access borrows the cell handle. It never grants
            // ordinary writable payload authority through a shared loan.
            self.read(world, &receiver, AccessKind::Read, span)?;
            self.temporary(world, &receiver, span)?;
            if operation != A::Store {
                world.stack.push(Value::scalar(Some(scalar)));
            }
            if compare {
                let boolean = self.solver.concrete(Type::Bool, span)?;
                world.stack.push(Value::scalar(Some(boolean)));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Term {
    Known(Lifetime),
    Pending,
}
impl From<Lifetime> for Term {
    fn from(lifetime: Lifetime) -> Self {
        Self::Known(lifetime)
    }
}
impl From<Option<Lifetime>> for Term {
    fn from(lifetime: Option<Lifetime>) -> Self {
        lifetime.map_or(Self::Pending, Self::Known)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PayloadKey {
    pub(super) root: Place,
    pub(super) birth: u64,
    pub(super) path: Vec<LoanPathStep>,
}
impl PayloadKey {
    pub(super) fn count(&self) -> usize {
        self.path.len().saturating_add(1)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PayloadLink {
    pub(super) path: Vec<LoanPathStep>,
    pub(super) key: PayloadKey,
}
impl PayloadLink {
    pub(super) fn count(&self) -> usize {
        self.path
            .len()
            .saturating_add(self.key.count())
            .saturating_add(1)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PayloadFact {
    pub(super) key: PayloadKey,
    pub(super) shape: Shape,
}
impl PayloadFact {
    pub(super) fn count(&self) -> usize {
        self.key
            .count()
            .saturating_add(self.shape.count())
            .saturating_add(1)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct BorrowedLeaf {
    relative: Vec<usize>,
    input: usize,
    path: Vec<LoanPathStep>,
    permission: LoanKind,
    inherited_origin: Option<o::CpuInheritedOrigin>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct BorrowedSelection {
    ordinal: usize,
    input: usize,
    path: Vec<LoanPathStep>,
    permission: LoanKind,
    input_shape: Shape,
    shape: Shape,
    leaves: Vec<BorrowedLeaf>,
    payloads: Vec<(Vec<LoanPathStep>, Shape)>,
}
impl BorrowedSelection {
    fn count(&self) -> usize {
        self.path
            .len()
            .saturating_add(self.input_shape.count())
            .saturating_add(self.shape.count())
            .saturating_add(self.leaves.iter().fold(0usize, |n, leaf| {
                n.saturating_add(leaf.relative.len())
                    .saturating_add(leaf.path.len())
                    .saturating_add(leaf.inherited_origin.as_ref().map_or(0, |origin| {
                        origin
                            .control_path
                            .len()
                            .saturating_add(origin.projection.len())
                            .saturating_add(1)
                    }))
                    .saturating_add(1)
            }))
            .saturating_add(self.payloads.iter().fold(0usize, |n, (path, shape)| {
                n.saturating_add(path.len())
                    .saturating_add(shape.count())
                    .saturating_add(1)
            }))
            .saturating_add(1)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Shape {
    Copy,
    Owner,
    Control {
        alternative: Option<usize>,
    },
    Product {
        selection: Option<usize>,
        fields: Vec<Shape>,
    },
}
impl Shape {
    pub(super) fn of(value: &Value) -> Self {
        if let Some(shape) = &value.selection {
            return (**shape).clone();
        }
        match &value.data {
            Data::Control(control) => Self::Control {
                alternative: control.alternative,
            },
            Data::Copy => Self::Copy,
            Data::Leaf(leaf) if leaf.copy => Self::Copy,
            Data::Leaf(_) => Self::Owner,
            Data::Record(fields) => Self::Product {
                selection: None,
                fields: fields.iter().map(Self::of).collect(),
            },
        }
    }
    pub(super) fn count(&self) -> usize {
        match self {
            Self::Product { fields, .. } => fields
                .iter()
                .fold(1usize, |count, field| count.saturating_add(field.count())),
            _ => 1,
        }
    }
}

type SourceRootOutput = (
    o::CpuSymbolicDataCoordinate,
    Place,
    Option<LoanId>,
    Vec<LoanPathStep>,
    Option<crate::ast::ResultLoan>,
);
type FrozenPayloadPath = (usize, usize, Vec<LoanPathStep>);
type SourceRootInput = (usize, Vec<LoanPathStep>, Place, Option<LoanId>, InputKind);
type SourceOrdinaryBinding = (
    usize,
    Vec<LoanPathStep>,
    Place,
    Option<LoanId>,
    Vec<LoanPathStep>,
);
type SourceInheritedRootBinding = (
    o::CpuInheritedOrigin,
    Place,
    Option<LoanId>,
    Vec<LoanPathStep>,
);

#[derive(Default)]
pub(super) struct SourceBoundaryData {
    pub(super) roots: Vec<SourceRootOutput>,
    pub(super) scalars: Vec<(o::CpuSymbolicDataCoordinate, u64)>,
    pub(super) logical: Vec<(o::CpuSymbolicDataCoordinate, o::CpuSymbolicValueRoot)>,
}

#[derive(Clone, Debug)]
pub(super) struct SourceRootRelation {
    inherited: o::CpuInheritedOrigin,
    input: usize,
    path: Vec<LoanPathStep>,
    permission: LoanKind,
    proof: o::CpuStorageRelation,
    units: usize,
}

impl PartialEq for SourceRootRelation {
    fn eq(&self, other: &Self) -> bool {
        self.inherited == other.inherited
            && self.input == other.input
            && self.path == other.path
            && self.permission == other.permission
            && self.proof == other.proof
    }
}
impl Eq for SourceRootRelation {}

#[derive(Clone, Debug, Default)]
pub(super) struct SourceRootSummary {
    pub(super) origins: Vec<o::CpuInheritedOrigin>,
    relations: Vec<std::rc::Rc<SourceRootRelation>>,
    pub(super) kernel: Option<std::rc::Rc<o::CpuSymbolicRootSummary>>,
    kernel_units: usize,
}

impl PartialEq for SourceRootSummary {
    fn eq(&self, other: &Self) -> bool {
        self.origins == other.origins
            && match (&self.kernel, &other.kernel) {
                (Some(left), Some(right)) => left.stable_key() == right.stable_key(),
                (None, None) => self.relations == other.relations,
                _ => false,
            }
    }
}
impl Eq for SourceRootSummary {}

impl SourceRootSummary {
    fn same_applicability_case(&self, other: &Self) -> bool {
        self.origins == other.origins
            && match (&self.kernel, &other.kernel) {
                (Some(left), Some(right)) => left.stable_key().same_entry(right.stable_key()),
                (None, None) => true,
                _ => false,
            }
    }
    pub(super) fn count(&self) -> usize {
        self.origins
            .iter()
            .fold(0usize, |cost, origin| {
                cost.saturating_add(origin.control_path.len())
                    .saturating_add(origin.projection.len())
                    .saturating_add(1)
            })
            .saturating_add(self.relations.iter().fold(0usize, |cost, relation| {
                cost.saturating_add(relation.units)
                    .saturating_add(relation.path.len())
                    .saturating_add(1)
            }))
            .saturating_add(self.kernel_units)
    }

    pub(super) fn relation_proofs(&self) -> impl Iterator<Item = &o::CpuStorageRelation> {
        self.relations.iter().map(|relation| &relation.proof)
    }

    pub(super) fn with_kernel(
        mut self,
        kernel: o::CpuSymbolicRootSummary,
        span: Span,
    ) -> Result<Self, Diagnostic> {
        self.kernel_units = kernel
            .copy_cost()
            .map_err(|error| cursor_error(error, span))?
            .0;
        self.kernel = Some(std::rc::Rc::new(kernel));
        Ok(self)
    }
}

impl Lower<'_> {
    fn begin_source_root_frame(
        &mut self,
        world: &mut World,
        modes: &[ParameterMode],
        declaration: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        fn append(
            value: &Value,
            ordinal: usize,
            kind: InputKind,
            path: &mut Vec<LoanPathStep>,
            inputs: &mut Vec<SourceRootInput>,
        ) {
            match &value.data {
                Data::Leaf(leaf) => {
                    inputs.push((ordinal, path.clone(), leaf.place, leaf.loan, kind))
                }
                Data::Record(fields) => {
                    for (index, field) in fields.iter().enumerate() {
                        path.push(LoanPathStep::RecordField(index));
                        append(field, ordinal, kind, path, inputs);
                        path.pop();
                    }
                }
                Data::Copy | Data::Control(_) => {}
            }
        }
        if !self.source.profile.is_cpu() {
            return Ok(());
        }
        if world.cpu.source_frame.is_some() || world.inputs.len() != modes.len() {
            return Err(error(
                "source root frame requires one complete original interface binding",
                span,
            ));
        }
        let region = world.cpu.invocation_region.ok_or_else(|| {
            error(
                "source root frame requires its real entered invocation region",
                span,
            )
        })?;
        self.bind_source_root_program(world, declaration, span)?;
        let capacity = world.inputs.iter().map(Value::count).sum::<usize>();
        let mut inputs = Vec::new();
        self.reserve_nodes(&mut inputs, capacity, capacity, span)?;
        for (ordinal, (value, mode)) in world.inputs.iter().zip(modes).enumerate() {
            if matches!(value.data, Data::Copy | Data::Control(_)) {
                continue;
            }
            let kind = match mode {
                ParameterMode::Take => InputKind::Owned,
                ParameterMode::In => InputKind::Shared,
                ParameterMode::InOut => InputKind::Exclusive,
                ParameterMode::Copy => {
                    return Err(error(
                        "affine source frame input cannot have Copy mode",
                        span,
                    ));
                }
            };
            append(value, ordinal, kind, &mut Vec::new(), &mut inputs);
        }
        let frame = world
            .cursor
            .actual_mut(span)?
            .begin_symbolic_cpu_source_frame(&inputs, region, &mut self.budget)
            .map_err(|error| cursor_error(error, span))?;
        world.cpu.source_frame_units = frame
            .copy_cost()
            .map_err(|error| cursor_error(error, span))?
            .0;
        self.budget
            .charge_metadata(
                1,
                1,
                std::mem::size_of::<o::CpuSymbolicSourceFrame>() + 2 * std::mem::size_of::<usize>(),
            )
            .map_err(|cause| cursor_error(cause, span))?;
        world.cpu.source_frame = Some(std::rc::Rc::new(frame));
        self.bind_source_aggregate_inputs(world, modes, declaration, span)?;
        self.bind_source_inherited_aggregate_inputs(world, declaration, span)?;
        fn scalar_inputs(
            value: &Value,
            ordinal: usize,
            path: &mut Vec<usize>,
            out: &mut Vec<(usize, Vec<usize>, u64, Option<Place>)>,
        ) {
            match &value.data {
                Data::Copy => {
                    if let Some(scalar) = value.scalar {
                        out.push((ordinal, path.clone(), scalar, None));
                    }
                }
                Data::Leaf(leaf) if leaf.copy => {
                    if let Some(scalar) = value.scalar {
                        out.push((ordinal, path.clone(), scalar, Some(leaf.place)));
                    }
                }
                Data::Record(fields) => {
                    for (field, value) in fields.iter().enumerate() {
                        path.push(field);
                        scalar_inputs(value, ordinal, path, out);
                        path.pop();
                    }
                }
                Data::Leaf(_) | Data::Control(_) => {}
            }
        }
        let mut scalars = Vec::new();
        for (ordinal, value) in world.inputs.iter().enumerate() {
            scalar_inputs(value, ordinal, &mut Vec::new(), &mut scalars);
        }
        self.charge(scalars.len(), span)?;
        for (ordinal, path, scalar, slot) in scalars {
            world
                .cursor
                .actual_mut(span)?
                .bind_symbolic_cpu_scalar_input(scalar, ordinal, &path, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            if let Some(slot) = slot {
                world
                    .cursor
                    .actual_mut(span)?
                    .bind_symbolic_cpu_entry_copy_slot_scalar(
                        slot,
                        scalar,
                        ordinal,
                        &path,
                        &mut self.budget,
                    )
                    .map_err(|cause| cursor_error(cause, span))?;
            }
        }
        let actual_job = self
            .cpu_evaluating
            .ok_or_else(|| error("original entry lacks its exact registered Job", span))?;
        self.budget
            .charge_metadata(
                1,
                1,
                std::mem::size_of::<std::rc::Rc<CpuOriginalBlockInventory>>(),
            )
            .map_err(|cause| cursor_error(cause, span))?;
        let inventory = std::rc::Rc::clone(
            self.jobs
                .get(actual_job)
                .and_then(|job| job.original_blocks.as_ref())
                .ok_or_else(|| {
                    error(
                        "original entry lacks its canonical registered inventory",
                        span,
                    )
                })?,
        );
        self.budget
            .charge_metadata(1, 0, 0)
            .map_err(|cause| cursor_error(cause, span))?;
        let frame = std::rc::Rc::clone(self.source_root_frame_shared(world, span)?);
        let entry_permit = CpuSymbolicSourceEntryPermit::new(&inventory, &frame, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        self.cpu_bind_source_entry_storage_links(world, &entry_permit, span)?;
        let mut input_values = std::mem::take(&mut world.inputs);
        let refresh = (|| {
            for value in &mut input_values {
                self.cpu_refresh_source_value_lenses(world, value, span)?;
            }
            Ok::<_, Diagnostic>(())
        })();
        world.inputs = input_values;
        refresh?;
        let mut latent = std::mem::take(&mut world.cpu.latent);
        let refresh = (|| {
            for value in latent.values_mut() {
                self.cpu_refresh_source_value_lenses(world, value, span)?;
            }
            Ok::<_, Diagnostic>(())
        })();
        world.cpu.latent = latent;
        refresh?;
        world.stack = world
            .inputs
            .iter()
            .map(|value| self.clone_value(value, span))
            .collect::<Result<Vec<_>, _>>()?;
        let mut data_inputs = Vec::new();
        self.reserve_nodes(&mut data_inputs, world.inputs.len(), capacity, span)?;
        for (ordinal, value) in world.inputs.iter().enumerate() {
            if !matches!(value.data, Data::Control(_)) {
                data_inputs.push((ordinal, self.clone_value(value, span)?));
            }
        }
        world.cpu.source_data_inputs = data_inputs;
        let frame =
            world.cpu.source_frame.as_ref().ok_or_else(|| {
                error("source entry sealing lost its actual original frame", span)
            })?;
        let sealed = world
            .cursor
            .actual_mut(span)?
            .seal_symbolic_cpu_source_entry(frame, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        world.cpu.source_frame_units = sealed
            .copy_cost()
            .map_err(|cause| cursor_error(cause, span))?
            .0;
        world.cpu.source_frame = Some(sealed);
        Ok(())
    }

    pub(super) fn source_root_frame<'w>(
        &self,
        world: &'w World,
        span: Span,
    ) -> Result<&'w o::CpuSymbolicSourceFrame, Diagnostic> {
        world.cpu.source_frame.as_deref().ok_or_else(|| {
            error(
                "source root projection lost its exact original entry frame",
                span,
            )
        })
    }

    pub(super) fn source_root_frame_shared<'w>(
        &self,
        world: &'w World,
        span: Span,
    ) -> Result<&'w std::rc::Rc<o::CpuSymbolicSourceFrame>, Diagnostic> {
        world.cpu.source_frame.as_ref().ok_or_else(|| {
            error(
                "source root projection lost its sealed original entry frame Rc",
                span,
            )
        })
    }

    /// Ordered storage bindings of the ordinary inputs. `lens` asks for each leaf's
    /// source lens projection, which needs the actual storage to be present; an exit boundary
    /// names only the places, because an owning input the body consumed has no storage left.
    pub(super) fn source_ordinary_bindings(
        &mut self,
        world: &World,
        values: &[Value],
        modes: &[ParameterMode],
        lens: bool,
        span: Span,
    ) -> Result<Vec<SourceOrdinaryBinding>, Diagnostic> {
        #[allow(clippy::too_many_arguments)]
        fn append(
            lower: &mut Lower<'_>,
            world: &World,
            value: &Value,
            ordinal: usize,
            path: &mut Vec<LoanPathStep>,
            bindings: &mut Vec<SourceOrdinaryBinding>,
            lens: bool,
            span: Span,
        ) -> Result<(), Diagnostic> {
            match &value.data {
                Data::Leaf(leaf) => bindings.push((
                    ordinal,
                    path.clone(),
                    leaf.place,
                    leaf.loan,
                    if lens {
                        lower.cpu_leaf_projection(world, leaf, &[], span)?
                    } else {
                        Vec::new()
                    },
                )),
                Data::Record(fields) => {
                    for (index, field) in fields.iter().enumerate() {
                        path.push(LoanPathStep::RecordField(index));
                        append(lower, world, field, ordinal, path, bindings, lens, span)?;
                        path.pop();
                    }
                }
                Data::Copy | Data::Control(_) => {}
            }
            Ok(())
        }
        if values.len() != modes.len() {
            return Err(error(
                "source root replay omits a full interface input mode",
                span,
            ));
        }
        let capacity = values.iter().map(Value::count).sum::<usize>();
        let mut bindings = Vec::new();
        self.reserve_nodes(&mut bindings, capacity, capacity, span)?;
        for (ordinal, (value, mode)) in values.iter().zip(modes).enumerate() {
            if *mode == ParameterMode::Copy && !matches!(value.data, Data::Copy) {
                return Err(error(
                    "source root replay cannot grant Copy authority to storage",
                    span,
                ));
            }
            append(
                self,
                world,
                value,
                ordinal,
                &mut Vec::new(),
                &mut bindings,
                lens,
                span,
            )?;
        }
        Ok(bindings)
    }

    /// The caller's actual defining scalar label of every Copy leaf of every argument, keyed by
    /// the original entry coordinate the sealed summary names it by.
    pub(super) fn source_caller_scalars(
        arguments: &[Value],
        span: Span,
    ) -> Result<Vec<(o::CpuSymbolicEntryCoordinate, u64)>, Diagnostic> {
        fn collect(
            value: &Value,
            ordinal: usize,
            path: &mut Vec<(u8, usize)>,
            out: &mut Vec<(o::CpuSymbolicEntryCoordinate, u64)>,
            span: Span,
        ) -> Result<(), Diagnostic> {
            match &value.data {
                Data::Copy => out.push((
                    o::CpuSymbolicEntryCoordinate::Input {
                        ordinal,
                        path: path.clone(),
                    },
                    value.scalar.ok_or_else(|| {
                        error(
                            "source root replay lost an actual Copy argument scalar",
                            span,
                        )
                    })?,
                )),
                Data::Record(fields) => {
                    for (index, field) in fields.iter().enumerate() {
                        path.push(o::cpu_inherited_projection_key(LoanPathStep::RecordField(
                            index,
                        )));
                        collect(field, ordinal, path, out, span)?;
                        path.pop();
                    }
                }
                Data::Leaf(_) | Data::Control(_) => {}
            }
            Ok(())
        }
        let mut scalars = Vec::new();
        for (ordinal, value) in arguments.iter().enumerate() {
            collect(value, ordinal, &mut Vec::new(), &mut scalars, span)?;
        }
        Ok(scalars)
    }

    pub(super) fn source_inherited_root_bindings(
        &mut self,
        world: &World,
        origins: &[o::CpuInheritedOrigin],
        arguments: &[Value],
        span: Span,
    ) -> Result<Vec<SourceInheritedRootBinding>, Diagnostic> {
        let mut bindings = Vec::new();
        let capacity = origins.iter().fold(0usize, |count, origin| {
            count
                .saturating_add(origin.control_path.len())
                .saturating_add(origin.projection.len())
                .saturating_add(1)
        });
        self.reserve_nodes(&mut bindings, origins.len(), capacity, span)?;
        for origin in origins {
            let (value, projection) = self.cpu_inherited_binding(world, arguments, origin, span)?;
            let (leaf, projection) = Self::source_leaf_coordinate(&value, &projection, span)?;
            let projection = self.cpu_leaf_projection(world, leaf, projection, span)?;
            bindings.push((origin.clone(), leaf.place, leaf.loan, projection));
        }
        Ok(bindings)
    }

    fn source_output_bindings(
        &mut self,
        world: &World,
        value: &Value,
        coordinate: o::CpuSymbolicDataCoordinate,
        relation: Option<&crate::ast::ResultLoan>,
        span: Span,
    ) -> Result<SourceBoundaryData, Diagnostic> {
        fn project_coordinate(
            base: &o::CpuSymbolicDataCoordinate,
            relative: &[usize],
        ) -> o::CpuSymbolicDataCoordinate {
            match base {
                o::CpuSymbolicDataCoordinate::Output { ordinal, path } => {
                    let mut path = path.clone();
                    path.extend_from_slice(relative);
                    o::CpuSymbolicDataCoordinate::Output {
                        ordinal: *ordinal,
                        path,
                    }
                }
                o::CpuSymbolicDataCoordinate::Packet { output, origin } => {
                    let mut origin = origin.clone();
                    origin
                        .projection
                        .extend(relative.iter().copied().map(LoanPathStep::RecordField));
                    o::CpuSymbolicDataCoordinate::Packet {
                        output: *output,
                        origin,
                    }
                }
            }
        }
        #[allow(clippy::too_many_arguments)]
        fn append(
            lower: &mut Lower<'_>,
            world: &World,
            value: &Value,
            base: &o::CpuSymbolicDataCoordinate,
            relative: &mut Vec<usize>,
            relation: Option<&crate::ast::ResultLoan>,
            outputs: &mut SourceBoundaryData,
            span: Span,
        ) -> Result<(), Diagnostic> {
            match &value.data {
                Data::Copy => {
                    let scalar = value.scalar.ok_or_else(|| {
                        error("source Copy output lost its actual producer token", span)
                    })?;
                    lower.reserve_nodes(
                        &mut outputs.scalars,
                        1,
                        relative.len().saturating_add(1),
                        span,
                    )?;
                    outputs
                        .scalars
                        .push((project_coordinate(base, relative), scalar));
                }
                Data::Leaf(leaf) => {
                    lower.reserve_nodes(
                        &mut outputs.roots,
                        1,
                        relative.len().saturating_add(1),
                        span,
                    )?;
                    outputs.roots.push((
                        project_coordinate(base, relative),
                        leaf.place,
                        leaf.loan,
                        lower.cpu_leaf_projection(world, leaf, &[], span)?,
                        relation.cloned(),
                    ));
                }
                Data::Record(fields) => {
                    let root = value.aggregate_root.as_ref().ok_or_else(|| {
                        error(
                            "affine record output lost its genuine logical aggregate root",
                            span,
                        )
                    })?;
                    lower.reserve_nodes(
                        &mut outputs.logical,
                        1,
                        relative.len().saturating_add(1),
                        span,
                    )?;
                    outputs
                        .logical
                        .push((project_coordinate(base, relative), root.clone()));
                    for (index, field) in fields.iter().enumerate() {
                        relative.push(index);
                        append(lower, world, field, base, relative, relation, outputs, span)?;
                        relative.pop();
                    }
                }
                Data::Control(_) => {}
            }
            Ok(())
        }
        let mut outputs = SourceBoundaryData::default();
        self.charge(value.count(), span)?;
        append(
            self,
            world,
            value,
            &coordinate,
            &mut Vec::new(),
            relation,
            &mut outputs,
            span,
        )?;
        Ok(outputs)
    }

    fn append_source_boundary_data(
        &mut self,
        destination: &mut SourceBoundaryData,
        source: SourceBoundaryData,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.reserve_nodes(
            &mut destination.roots,
            source.roots.len(),
            source.roots.len(),
            span,
        )?;
        self.reserve_nodes(
            &mut destination.scalars,
            source.scalars.len(),
            source.scalars.len(),
            span,
        )?;
        self.reserve_nodes(
            &mut destination.logical,
            source.logical.len(),
            source.logical.len(),
            span,
        )?;
        destination.roots.extend(source.roots);
        destination.scalars.extend(source.scalars);
        destination.logical.extend(source.logical);
        Ok(())
    }

    fn source_returned_packet_bindings(
        &mut self,
        world: &World,
        ordinal: usize,
        control: &ControlValue,
        span: Span,
    ) -> Result<SourceBoundaryData, Diagnostic> {
        fn latent_path(
            entry: &ControlEntry,
            origin: &o::CpuInheritedOrigin,
            path: &mut Vec<usize>,
            depth: usize,
            span: Span,
        ) -> Result<Option<Vec<usize>>, Diagnostic> {
            if depth >= 128 {
                return Err(error(
                    "returned packet inherited root depth exhausted",
                    span,
                ));
            }
            let external = matches!(
                entry.packet,
                ControlPacket::Task(PendingControlPack::Input { .. })
                    | ControlPacket::Send { .. }
                    | ControlPacket::Receive { .. }
            );
            if external
                && let Some(anchor) = &entry.path
                && origin.control_input == anchor.input_ordinal
                && origin.control_path.starts_with(&anchor.control_path)
            {
                let mut actual = path.clone();
                actual.extend_from_slice(&origin.control_path[anchor.control_path.len()..]);
                return Ok(Some(actual));
            }
            match &entry.packet {
                ControlPacket::Task(PendingControlPack::Captured {
                    slots, controls, ..
                }) => {
                    for slot in slots {
                        let Data::Control(control) = &slot.value.data else {
                            continue;
                        };
                        let identity = control.identity.ok_or_else(|| {
                            error(
                                "returned nested capture lacks its actual control identity",
                                span,
                            )
                        })?;
                        let mut saved = controls.iter().filter(|(actual, _)| *actual == identity);
                        let nested = saved.next().map(|(_, entry)| entry).ok_or_else(|| {
                            error(
                                "returned nested capture lost its complete actual packet",
                                span,
                            )
                        })?;
                        if saved.next().is_some() {
                            return Err(error(
                                "returned nested capture repeats its actual packet",
                                span,
                            ));
                        }
                        path.push(slot.input_ordinal);
                        let actual = latent_path(nested, origin, path, depth + 1, span)?;
                        path.pop();
                        if actual.is_some() {
                            return Ok(actual);
                        }
                    }
                }
                ControlPacket::Task(PendingControlPack::Completed { controls, .. }) => {
                    for (result, _, nested) in controls {
                        path.push(*result);
                        let actual = latent_path(nested, origin, path, depth + 1, span)?;
                        path.pop();
                        if actual.is_some() {
                            return Ok(actual);
                        }
                    }
                }
                _ => {}
            }
            Ok(None)
        }
        let identity = control.identity.ok_or_else(|| {
            error(
                "returned packet root inventory lacks its actual control identity",
                span,
            )
        })?;
        let entry = world.cpu.entry(identity, span)?;
        self.charge(world.cpu.source_state_count(), span)?;
        let mut outputs = SourceBoundaryData::default();
        entry.visit_current_data(&[], span, &mut |path, slot, value, _| {
            let slot = match slot {
                EnvelopeDataSlot::Capture(input) => o::CpuInheritedSlot::Capture(input),
                EnvelopeDataSlot::Result(result) => o::CpuInheritedSlot::Result(result),
                EnvelopeDataSlot::Message => o::CpuInheritedSlot::Message,
                EnvelopeDataSlot::Received => o::CpuInheritedSlot::Received,
            };
            let origin = o::CpuInheritedOrigin::new(ordinal, path.to_vec(), slot, Vec::new());
            let projected = self.source_output_bindings(
                world,
                value,
                o::CpuSymbolicDataCoordinate::Packet {
                    output: true,
                    origin,
                },
                None,
                span,
            )?;
            self.append_source_boundary_data(&mut outputs, projected, span)?;
            Ok(())
        })?;
        for (origin, value) in &world.cpu.latent {
            let Some(path) = latent_path(entry, origin, &mut Vec::new(), 0, span)? else {
                continue;
            };
            let mut origin = origin.clone();
            origin.control_input = ordinal;
            origin.control_path = path;
            let projected = self.source_output_bindings(
                world,
                value,
                o::CpuSymbolicDataCoordinate::Packet {
                    output: true,
                    origin,
                },
                None,
                span,
            )?;
            self.append_source_boundary_data(&mut outputs, projected, span)?;
        }
        let message = control.pending.unwrap_or(identity);
        if let Some(value) = world.cpu.messages.get(&message) {
            let slot = match &entry.packet {
                ControlPacket::Send { .. } => o::CpuInheritedSlot::Message,
                ControlPacket::Receive { .. } => o::CpuInheritedSlot::Received,
                _ => {
                    return Err(error(
                        "returned packet sidecar is not its actual channel message role",
                        span,
                    ));
                }
            };
            let origin = o::CpuInheritedOrigin::new(ordinal, Vec::new(), slot, Vec::new());
            let projected = self.source_output_bindings(
                world,
                value,
                o::CpuSymbolicDataCoordinate::Packet {
                    output: true,
                    origin,
                },
                None,
                span,
            )?;
            self.append_source_boundary_data(&mut outputs, projected, span)?;
        }
        Ok(outputs)
    }

    pub(super) fn snapshot_source_root_boundary_with_keys(
        &mut self,
        world: &World,
        kind: o::CpuSymbolicBoundaryKind,
        modes: &[ParameterMode],
        outputs: &SourceBoundaryData,
        keys: &mut WorkerBoundaryFreezer,
        span: Span,
    ) -> Result<SourceRootSummary, Diagnostic> {
        let roots = self.export_source_roots(world, span)?;
        if !self.source.profile.is_cpu() {
            return Ok(roots);
        }
        self.cpu_freeze_control_boundary(world, keys, span)?;
        let frame = self.source_root_frame(world, span)?;
        let ordinary = self.source_ordinary_bindings(world, &world.inputs, modes, false, span)?;
        let inputs = ordinary
            .into_iter()
            .map(|(ordinal, coordinate, place, _, _)| (ordinal, coordinate, place))
            .collect::<Vec<_>>();
        let relations = roots.relation_proofs().collect::<Vec<_>>();
        self.charge(inputs.len().saturating_add(relations.len()), span)?;
        let mut kernel = world
            .cursor
            .actual(span)?
            .snapshot_symbolic_cpu_source_roots(
                frame,
                kind,
                &inputs,
                &outputs.roots,
                &relations,
                &mut self.budget,
            )
            .map_err(|error| cursor_error(error, span))?;
        world
            .cursor
            .actual(span)?
            .bind_symbolic_cpu_scalar_outputs(&mut kernel, &outputs.scalars, &mut self.budget)
            .map_err(|error| cursor_error(error, span))?;
        world
            .cursor
            .actual(span)?
            .bind_symbolic_cpu_source_observations(
                &mut kernel,
                &keys.observation_keys(),
                &mut self.budget,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        roots.with_kernel(kernel, span)
    }

    pub(super) fn seal_source_root_boundary_with_keys(
        &mut self,
        world: &World,
        mut roots: SourceRootSummary,
        logical: &[(o::CpuSymbolicDataCoordinate, o::CpuSymbolicValueRoot)],
        keys: &mut WorkerBoundaryFreezer,
        span: Span,
    ) -> Result<SourceRootSummary, Diagnostic> {
        if !self.source.profile.is_cpu() {
            return Ok(roots);
        }
        self.cpu_freeze_control_boundary(world, keys, span)?;
        let kernel = roots.kernel.take().ok_or_else(|| {
            error(
                "source root boundary cannot seal without its actual pre-retirement projection",
                span,
            )
        })?;
        let mut kernel = std::rc::Rc::try_unwrap(kernel).map_err(|_| {
            error(
                "unsealed source root projection was shared before terminal proof",
                span,
            )
        })?;
        // Logical outputs bind to the committed whole export graphs, which only
        // exist once the completed-root exports above have run.
        world
            .cursor
            .actual(span)?
            .bind_symbolic_cpu_logical_outputs(&mut kernel, logical, &mut self.budget)
            .map_err(|error| cursor_error(error, span))?;
        world
            .cursor
            .actual(span)?
            .bind_symbolic_cpu_source_observations(
                &mut kernel,
                &keys.observation_keys(),
                &mut self.budget,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        let kernel = world
            .cursor
            .actual(span)?
            .seal_symbolic_cpu_source_roots_with_keys(
                kernel,
                &keys.observation_keys(),
                &mut self.budget,
            )
            .map_err(|error| cursor_error(error, span))?;
        roots.with_kernel(kernel, span)
    }

    fn source_leaf_coordinate<'v>(
        value: &'v Value,
        path: &'v [LoanPathStep],
        span: Span,
    ) -> Result<(&'v Leaf, &'v [LoanPathStep]), Diagnostic> {
        match &value.data {
            Data::Leaf(leaf) => Ok((leaf, path)),
            Data::Record(fields) => {
                let Some((LoanPathStep::RecordField(index), tail)) = path.split_first() else {
                    return Err(error(
                        "source root equation omits its exact record leaf coordinate",
                        span,
                    ));
                };
                let field = fields.get(*index).ok_or_else(|| {
                    error("source root equation selects an absent record field", span)
                })?;
                Self::source_leaf_coordinate(field, tail, span)
            }
            Data::Copy => Err(error(
                "source root equation cannot use Copy data as owning storage",
                span,
            )),
            Data::Control(_) => Err(error(
                "source root equation cannot use a control as data storage",
                span,
            )),
        }
    }

    pub(super) fn export_source_roots(
        &mut self,
        world: &World,
        span: Span,
    ) -> Result<SourceRootSummary, Diagnostic> {
        let registry = if self.source.profile.is_cpu() {
            world
                .cursor
                .actual(span)?
                .symbolic_cpu_inherited_origins(&mut self.budget)
                .map_err(|error| cursor_error(error, span))?
        } else {
            BTreeMap::new()
        };
        self.charge(
            world
                .cpu
                .source_roots
                .count()
                .saturating_add(registry.len()),
            span,
        )?;
        let mut roots = world.cpu.source_roots.clone();
        roots.origins = registry.into_keys().collect();
        Ok(roots)
    }

    fn source_lifetime_normalization(
        &mut self,
        world: &World,
        span: Span,
    ) -> Result<BTreeMap<usize, usize>, Diagnostic> {
        let registry = if self.source.profile.is_cpu() {
            world
                .cursor
                .actual(span)?
                .symbolic_cpu_inherited_origins(&mut self.budget)
                .map_err(|error| cursor_error(error, span))?
        } else {
            BTreeMap::new()
        };
        self.charge(registry.len(), span)?;
        Ok(registry
            .into_iter()
            .enumerate()
            .map(|(normalized, (_, actual))| (actual, normalized))
            .collect())
    }

    fn normalize_source_lifetime(
        lifetime: Lifetime,
        normalization: &BTreeMap<usize, usize>,
        span: Span,
    ) -> Result<Lifetime, Diagnostic> {
        match lifetime {
            Lifetime::CpuCapture(index) => normalization
                .get(&index)
                .copied()
                .map(Lifetime::CpuCapture)
                .ok_or_else(|| {
                    error(
                        "source lifetime names an absent full inherited origin",
                        span,
                    )
                }),
            lifetime => Ok(lifetime),
        }
    }

    pub(super) fn source_capture_substitutions(
        &mut self,
        world: &World,
        roots: &SourceRootSummary,
        arguments: &[Value],
        span: Span,
    ) -> Result<Vec<Term>, Diagnostic> {
        let mut captures = Vec::new();
        self.reserve_nodes(&mut captures, roots.origins.len(), roots.count(), span)?;
        for origin in &roots.origins {
            let (value, projection) = self.cpu_inherited_binding(world, arguments, origin, span)?;
            let (leaf, projection) = Self::source_leaf_coordinate(&value, &projection, span)?;
            let projection = self.cpu_leaf_projection(world, leaf, projection, span)?;
            world
                .cursor
                .actual(span)?
                .symbolic_cpu_storage_identity(
                    leaf.place,
                    leaf.loan,
                    &projection,
                    AccessKind::Read,
                    &mut self.budget,
                )
                .map_err(|error| cursor_error(error, span))?;
            captures.push(
                world
                    .cursor
                    .actual(span)?
                    .symbolic_lifetime_maybe(leaf.place, &mut self.budget)
                    .map_err(|error| cursor_error(error, span))?
                    .into(),
            );
        }
        Ok(captures)
    }

    pub(super) fn verify_source_root_applicability(
        &mut self,
        world: &mut World,
        roots: &SourceRootSummary,
        arguments: &[Value],
        modes: &[ParameterMode],
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.charge(roots.count(), span)?;
        if let Some(kernel) = &roots.kernel {
            let caller_frame = self.source_root_frame(world, span)?.clone();
            let (frame_entries, frame_bytes) = caller_frame
                .copy_cost()
                .map_err(|error| cursor_error(error, span))?;
            self.budget
                .charge_metadata(frame_entries, frame_entries, frame_bytes)
                .map_err(|error| cursor_error(error, span))?;
            let ordinary = self.source_ordinary_bindings(world, arguments, modes, true, span)?;
            let inherited = self.source_inherited_root_bindings(
                world,
                kernel.entry_origins(),
                arguments,
                span,
            )?;
            let scalars = Self::source_caller_scalars(arguments, span)?;
            let mut fresh = Vec::with_capacity(kernel.scalar_construction_count());
            for _ in 0..kernel.scalar_construction_count() {
                fresh.push(self.scalar_id(span)?);
            }
            let context = if world.dead || world.cpu_exit.is_some() {
                o::CpuSymbolicReplayContext::TerminalParent
            } else if self.cpu_worker_boundary {
                o::CpuSymbolicReplayContext::WorkerJoin
            } else {
                o::CpuSymbolicReplayContext::Synchronous
            };
            let replay = world
                .cursor
                .actual_mut(span)?
                .verify_symbolic_cpu_source_roots(
                    &caller_frame,
                    kernel,
                    &ordinary,
                    &inherited,
                    &scalars,
                    &fresh,
                    context,
                    &self.resource_limits,
                    &mut self.budget,
                )
                .map_err(|error| cursor_error(error, span))?;
            // The receipt must be the replay of exactly this call: same context, a completed
            // terminal, and only original data outputs rebound to caller labels.
            if replay.context() != context
                || replay.kind() != o::CpuSymbolicBoundaryKind::Completed
                || replay.terminal().outputs().iter().any(|(coordinate, _)| {
                    !matches!(coordinate, o::CpuSymbolicDataCoordinate::Output { .. })
                })
            {
                return Err(error(
                    "source root replay receipt does not match its call",
                    span,
                ));
            }
            return Ok(());
        }
        for relation in &roots.relations {
            let (value, projection) =
                self.cpu_inherited_binding(world, arguments, &relation.inherited, span)?;
            let (inherited, projection) = Self::source_leaf_coordinate(&value, &projection, span)?;
            let argument = arguments.get(relation.input).ok_or_else(|| {
                error("source root equation names an absent ordinary input", span)
            })?;
            let (ordinary, path) = Self::source_leaf_coordinate(argument, &relation.path, span)?;
            let projection = self.cpu_leaf_projection(world, inherited, projection, span)?;
            let path = self.cpu_leaf_projection(world, ordinary, path, span)?;
            let access = if relation.permission == LoanKind::Exclusive {
                AccessKind::Write
            } else {
                AccessKind::Read
            };
            let inherited = world
                .cursor
                .actual(span)?
                .symbolic_cpu_storage_identity(
                    inherited.place,
                    inherited.loan,
                    &projection,
                    access,
                    &mut self.budget,
                )
                .map_err(|error| cursor_error(error, span))?;
            let ordinary = world
                .cursor
                .actual(span)?
                .symbolic_cpu_storage_identity(
                    ordinary.place,
                    ordinary.loan,
                    &path,
                    access,
                    &mut self.budget,
                )
                .map_err(|error| cursor_error(error, span))?;
            world
                .cursor
                .actual(span)?
                .verify_cpu_storage_substitution(
                    &relation.proof,
                    &inherited,
                    &ordinary,
                    &mut self.budget,
                )
                .map_err(|error| cursor_error(error, span))?;
        }
        Ok(())
    }

    fn prove_source_control_retention(
        &mut self,
        world: &mut World,
        requirement: Requirement,
        roots: &SourceRootSummary,
        values: &[Value],
        captures: &[Term],
        span: Span,
    ) -> Result<bool, Diagnostic> {
        let Requirement::StrictOutlives(Lifetime::CpuCapture(index), Lifetime::Input(input)) =
            requirement
        else {
            return Ok(false);
        };
        let Some(Value {
            data: Data::Control(control),
            ..
        }) = values.get(input)
        else {
            return Ok(false);
        };
        let origin = roots.origins.get(index).ok_or_else(|| {
            error(
                "control retention requirement omits its exact inherited capture origin",
                span,
            )
        })?;
        if origin.control_input != input {
            return Err(error(
                "control retention requirement names a different whole input envelope",
                span,
            ));
        }
        let identity = control.identity.ok_or_else(|| {
            error(
                "control retention requirement has no actual affine input identity",
                span,
            )
        })?;
        let envelope = world
            .cpu
            .resolved_envelope(world.cpu.entry(identity, span)?.envelope);
        match envelope {
            ControlEnvelope::Input { input_ordinal } => {
                let capture = captures.get(index).copied().ok_or_else(|| {
                    error(
                        "control retention requirement has no full capture lifetime substitution",
                        span,
                    )
                })?;
                if let Term::Known(capture) = capture {
                    self.region_requirement(
                        world,
                        Requirement::StrictOutlives(capture, Lifetime::Input(input_ordinal)),
                        span,
                    )?;
                } else {
                    world.blocked = true;
                }
            }
            ControlEnvelope::Fresh { scope } => {
                let region = world
                    .cpu
                    .regions
                    .get(&scope)
                    .ok_or_else(|| {
                        error(
                            "control retention requirement lost its exact actual scope region",
                            span,
                        )
                    })?
                    .0;
                let (value, projection) =
                    self.cpu_inherited_binding(world, values, origin, span)?;
                let (leaf, projection) = Self::source_leaf_coordinate(&value, &projection, span)?;
                let projection = self.cpu_leaf_projection(world, leaf, projection, span)?;
                world
                    .cursor
                    .actual(span)?
                    .check_symbolic_cpu_retention(
                        leaf.place,
                        leaf.loan,
                        &projection,
                        region,
                        &mut self.budget,
                    )
                    .map_err(|error| cursor_error(error, span))?;
            }
            ControlEnvelope::ScopeFree => {
                return Err(error(
                    "scope-free control cannot authenticate scoped inherited capture storage",
                    span,
                ));
            }
            ControlEnvelope::Conditional(_) => {
                return Err(error(
                    "conditional capture retention requires its original duration and publication proof; an envelope token is not a Region",
                    span,
                ));
            }
        }
        Ok(true)
    }
}

impl Lower<'_> {
    #[allow(clippy::too_many_arguments)]
    fn capture_source_return(
        &mut self,
        world: &mut World,
        value: &Value,
        relation: &crate::ast::ResultLoan,
        relative: &mut Vec<LoanPathStep>,
        ordinary_returns: &mut Vec<(LoanId, Place, LoanKind)>,
        inherited_returns: &mut Vec<(LoanId, Place, LoanKind)>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        match &value.data {
            Data::Record(fields) => {
                for (index, field) in fields.iter().enumerate() {
                    relative.push(LoanPathStep::RecordField(index));
                    self.capture_source_return(
                        world,
                        field,
                        relation,
                        relative,
                        ordinary_returns,
                        inherited_returns,
                        span,
                    )?;
                    relative.pop();
                }
            }
            Data::Leaf(leaf) if leaf.inherited_origin.is_some() => {
                let inherited = leaf.inherited_origin.as_ref().ok_or_else(|| {
                    error("returned inherited storage lost its full origin", span)
                })?;
                if !matches!(inherited.slot, o::CpuInheritedSlot::Result(_)) {
                    return Err(error(
                        "borrowed return requires a real inherited returned-result root",
                        span,
                    ));
                }
                let input = world.inputs.get(relation.input).ok_or_else(|| {
                    error(
                        "inherited returned-root equation names an absent original input",
                        span,
                    )
                })?;
                let mut path = relation.path.clone();
                path.extend_from_slice(relative);
                let (ordinary, projection) = Self::source_leaf_coordinate(input, &path, span)?;
                if !world.cursor.actual(span)?.is_borrowed(ordinary.place) {
                    return Err(error(
                        "inherited returned-root equation names a nonborrowed input",
                        span,
                    ));
                }
                let permission = if relation.mode == ParameterMode::InOut {
                    LoanKind::Exclusive
                } else {
                    LoanKind::Shared
                };
                let access = if permission == LoanKind::Exclusive {
                    AccessKind::Write
                } else {
                    AccessKind::Read
                };
                let anchor = world
                    .cursor
                    .actual(span)?
                    .cpu_inherited_origin(leaf.place, &mut self.budget)
                    .map_err(|error| cursor_error(error, span))?
                    .ok_or_else(|| {
                        error(
                            "inherited returned root lost its actual kernel origin anchor",
                            span,
                        )
                    })?;
                if inherited.control_input != anchor.control_input
                    || inherited.control_path != anchor.control_path
                    || inherited.slot != anchor.slot
                    || !inherited.projection.starts_with(&anchor.projection)
                {
                    return Err(error(
                        "inherited returned root changed its exact tagged origin anchor",
                        span,
                    ));
                }
                let inherited_projection = self.cpu_leaf_projection(world, leaf, &[], span)?;
                let projection = self.cpu_leaf_projection(world, ordinary, projection, span)?;
                let actual = world
                    .cursor
                    .actual(span)?
                    .symbolic_cpu_storage_identity(
                        leaf.place,
                        leaf.loan,
                        &inherited_projection,
                        access,
                        &mut self.budget,
                    )
                    .map_err(|error| cursor_error(error, span))?;
                let declared = world
                    .cursor
                    .actual(span)?
                    .symbolic_cpu_storage_identity(
                        ordinary.place,
                        ordinary.loan,
                        &projection,
                        access,
                        &mut self.budget,
                    )
                    .map_err(|error| cursor_error(error, span))?;
                let proof = world
                    .cursor
                    .actual(span)?
                    .verify_cpu_storage_relation(&actual, &declared, &mut self.budget)
                    .map_err(|error| cursor_error(error, span))?;
                let (units, bytes) = proof
                    .copy_cost()
                    .map_err(|error| cursor_error(error, span))?;
                self.budget
                    .charge_metadata(units, units, bytes)
                    .map_err(|error| cursor_error(error, span))?;
                let equation = SourceRootRelation {
                    inherited: inherited.clone(),
                    input: relation.input,
                    path,
                    permission,
                    proof,
                    units,
                };
                if !world
                    .cpu
                    .source_roots
                    .relations
                    .iter()
                    .any(|existing| existing.as_ref() == &equation)
                {
                    self.bound_cases(
                        world.cpu.source_roots.relations.len().saturating_add(1),
                        span,
                    )?;
                    self.reserve_nodes(&mut world.cpu.source_roots.relations, 1, units, span)?;
                    world
                        .cpu
                        .source_roots
                        .relations
                        .push(std::rc::Rc::new(equation));
                }
                let loan = leaf.loan.ok_or_else(|| {
                    error("inherited borrowed return has no actual kernel loan", span)
                })?;
                inherited_returns.push((loan, leaf.place, permission));
            }
            _ => self.validate_return(value, relation, relative, ordinary_returns, span)?,
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Storage<T = Lifetime> {
    shape: Shape,
    root: T,
    leaves: Vec<(Vec<usize>, T)>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Case {
    entries: Vec<(usize, Shape)>,
    outputs: Vec<(usize, Storage)>,
    mutable: Vec<(usize, Storage)>,
    requirements: Vec<Requirement>,
    roots: SourceRootSummary,
    borrowed: Vec<BorrowedSelection>,
    control: JointControlSummary,
}
impl Case {
    fn count(&self) -> usize {
        let entries = self.entries.iter().fold(0usize, |count, (_, shape)| {
            count.saturating_add(shape.count())
        });
        let storage =
            self.outputs
                .iter()
                .chain(&self.mutable)
                .fold(0usize, |count, (_, storage)| {
                    let leaves = storage.leaves.iter().fold(0usize, |count, (path, _)| {
                        count.saturating_add(path.len()).saturating_add(1)
                    });
                    count
                        .saturating_add(storage.shape.count())
                        .saturating_add(1)
                        .saturating_add(leaves)
                });
        let borrowed = self.borrowed.iter().fold(0usize, |count, selection| {
            count.saturating_add(selection.count())
        });
        1usize
            .saturating_add(entries)
            .saturating_add(storage)
            .saturating_add(self.requirements.len())
            .saturating_add(borrowed)
            .saturating_add(self.roots.count())
            .saturating_add(self.control.source_count())
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Safety {
    entries: Vec<(usize, Shape)>,
    requirements: Vec<Requirement>,
    roots: SourceRootSummary,
}

pub(super) struct Job {
    pub(super) declaration: usize,
    pub(super) parameters: Vec<Ty>,
    pub(super) imports: Option<CpuFrozenJobImports>,
    pub(super) inputs: Vec<Ty>,
    pub(super) outputs: Vec<Ty>,
    pub(super) modes: Vec<ParameterMode>,
    pub(super) relations: Vec<Option<crate::ast::ResultLoan>>,
    pub(super) cases: Vec<Case>,
    pub(super) safety: Vec<Safety>,
    pub(super) complete: bool,
    pub(super) original_blocks: Option<std::rc::Rc<super::CpuOriginalBlockInventory>>,
    pub(super) original_traversal_job: Option<usize>,
}

#[derive(Clone)]
struct CallCase {
    outputs: Vec<(usize, Storage<Term>)>,
    mutable: Vec<(usize, Storage<Term>)>,
    requirements: Vec<Requirement>,
    roots: SourceRootSummary,
    captures: Vec<Term>,
    borrowed: Vec<BorrowedSelection>,
    control: JointControlSummary,
    pending: bool,
}

impl Lower<'_> {
    pub(super) fn region_requirement(
        &mut self,
        world: &mut World,
        requirement: Requirement,
        span: Span,
    ) -> Result<(), Diagnostic> {
        world
            .cursor
            .actual_mut(span)?
            .require_symbolic_lifetime(requirement, &mut self.budget)
            .map_err(|e| cursor_error(e, span))
    }
    pub(super) fn equal_lifetimes(
        &mut self,
        world: &mut World,
        left: Term,
        right: Term,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if let (Term::Known(left), Term::Known(right)) = (left, right) {
            self.region_requirement(world, Requirement::Equal(left, right), span)
        } else {
            world.blocked = true;
            Ok(())
        }
    }
    pub(super) fn set_lifetime(
        &mut self,
        world: &mut World,
        value: &mut Value,
        lifetime: Term,
        span: Span,
    ) -> Result<(), Diagnostic> {
        value.root = if matches!(value.data, Data::Copy) {
            Lifetime::FunctionRoot.into()
        } else {
            lifetime
        };
        match &mut value.data {
            Data::Control(_) => {
                return Err(error(
                    "control regions cannot become data ownership lifetimes",
                    span,
                ));
            }
            Data::Copy => {}
            Data::Leaf(leaf) => {
                leaf.grounded &= lifetime != Term::Pending;
                match lifetime {
                    Term::Known(lifetime) => world.cursor.actual_mut(span)?.seed_symbolic_lifetime(
                        leaf.place,
                        lifetime,
                        &mut self.budget,
                    ),
                    Term::Pending => world
                        .cursor
                        .actual_mut(span)?
                        .seed_symbolic_unresolved_lifetime(leaf.place, &mut self.budget),
                }
                .map_err(|e| cursor_error(e, span))?;
            }
            Data::Record(fields) => {
                for field in fields {
                    self.set_lifetime(world, field, lifetime, span)?;
                }
            }
        }
        Ok(())
    }
    pub(super) fn owner_lifetime(
        &mut self,
        world: &mut World,
        value: &Value,
        span: Span,
    ) -> Result<Term, Diagnostic> {
        if matches!(value.data, Data::Copy) {
            return Ok(Lifetime::FunctionRoot.into());
        }
        if Self::storage_pending(value) {
            world.blocked = true;
            return Ok(Term::Pending);
        }
        let root = match &value.data {
            Data::Leaf(leaf) => world
                .cursor
                .actual(span)?
                .symbolic_lifetime_maybe(leaf.place, &mut self.budget)
                .map_err(|e| cursor_error(e, span))?
                .into(),
            _ => value.root,
        };
        for leaf in self.leaves(value, span)? {
            let term = world
                .cursor
                .actual(span)?
                .symbolic_lifetime_maybe(leaf.place, &mut self.budget)
                .map_err(|e| cursor_error(e, span))?
                .into();
            self.equal_lifetimes(world, root, term, span)?;
        }
        world.blocked |= root == Term::Pending;
        Ok(root)
    }
    fn snapshot_storage(
        &mut self,
        world: &mut World,
        value: &Value,
        span: Span,
    ) -> Result<Option<Storage>, Diagnostic> {
        fn paths(value: &Value, path: &mut Vec<usize>, out: &mut Vec<(Vec<usize>, Place)>) {
            if let Some(shape) = &value.selection {
                fn selected(
                    shape: &Shape,
                    path: &mut Vec<usize>,
                    out: &mut Vec<(Vec<usize>, Place)>,
                    place: Place,
                ) {
                    match shape {
                        Shape::Control { .. } => {}
                        Shape::Copy => {}
                        Shape::Owner => out.push((path.clone(), place)),
                        Shape::Product { fields, .. } => {
                            for (index, field) in fields.iter().enumerate() {
                                path.push(index);
                                selected(field, path, out, place);
                                path.pop();
                            }
                        }
                    }
                }
                if let Data::Leaf(leaf) = &value.data {
                    selected(shape, path, out, leaf.place);
                }
                return;
            }
            match &value.data {
                Data::Control(_) => {}
                Data::Copy => {}
                Data::Leaf(leaf) if !leaf.copy => out.push((path.clone(), leaf.place)),
                Data::Leaf(_) => {}
                Data::Record(fields) => {
                    for (index, field) in fields.iter().enumerate() {
                        path.push(index);
                        paths(field, path, out);
                        path.pop();
                    }
                }
            }
        }
        self.charge(value.count(), span)?;
        let Term::Known(root) = self.owner_lifetime(world, value, span)? else {
            return Ok(None);
        };
        let mut coordinates = Vec::new();
        paths(value, &mut Vec::new(), &mut coordinates);
        let mut leaves = Vec::new();
        for (path, place) in coordinates {
            let Some(lifetime) = world
                .cursor
                .actual(span)?
                .symbolic_lifetime_maybe(place, &mut self.budget)
                .map_err(|e| cursor_error(e, span))?
            else {
                world.blocked = true;
                return Ok(None);
            };
            leaves.push((path, lifetime));
        }
        Ok(Some(Storage {
            shape: Shape::of(value),
            root,
            leaves,
        }))
    }
    fn entry_selections(
        &mut self,
        world: &World,
        span: Span,
    ) -> Result<Vec<(usize, Shape)>, Diagnostic> {
        self.charge(
            world.entries.iter().map(|(_, shape)| shape.count()).sum(),
            span,
        )?;
        Ok(world.entries.clone())
    }
    pub(super) fn layouts(
        &mut self,
        ty: Ty,
        storage: bool,
        depth: usize,
        span: Span,
    ) -> Result<Vec<Value>, Diagnostic> {
        if depth >= self.limits.max_depth.min(128) {
            return Err(error("symbolic ownership layout depth exhausted", span));
        }
        if let Some((head, _)) = self.solver.control_parts(ty, span)? {
            let count = match head {
                SymbolicControlHead::TaskSpawn { .. } => 6,
                SymbolicControlHead::TaskOutcome { .. } => 3,
                SymbolicControlHead::ChannelSend | SymbolicControlHead::ChannelReceive => 5,
                _ => 1,
            };
            let mut values = Vec::new();
            for alternative in 0..count {
                let mut value = self.layout(ty, storage, depth, span)?;
                if let Data::Control(control) = &mut value.data {
                    control.alternative = (count > 1).then_some(alternative);
                }
                values.push(value);
            }
            return Ok(values);
        }
        if self.solver.proves_copy(ty, span)? {
            return Ok(vec![self.layout(ty, storage, depth, span)?]);
        }
        let (selection, alternatives) =
            if let Some(variants) = self.solver.symbolic_variants(ty, span)? {
                (
                    true,
                    variants
                        .into_iter()
                        .map(|payload| payload.into_iter().collect())
                        .collect::<Vec<Vec<Ty>>>(),
                )
            } else if let Some(fields) = self.solver.symbolic_fields(ty, span)? {
                (false, vec![fields])
            } else {
                return Ok(vec![self.layout(ty, storage, depth, span)?]);
            };
        let mut result = Vec::new();
        for (tag, fields) in alternatives.into_iter().enumerate() {
            let mut products: Vec<Vec<Value>> = vec![Vec::new()];
            for field in fields {
                let choices = self.layouts(field, true, depth + 1, span)?;
                let count = products
                    .len()
                    .checked_mul(choices.len())
                    .ok_or_else(|| error("symbolic alternative product overflow", span))?;
                self.bound_cases(count, span)?;
                self.charge(count.saturating_mul(depth.saturating_add(1)), span)?;
                let mut next = Vec::new();
                for product in &products {
                    for choice in &choices {
                        let mut fields = product
                            .iter()
                            .map(|v| self.clone_value(v, span))
                            .collect::<Result<Vec<_>, _>>()?;
                        fields.push(self.clone_value(choice, span)?);
                        next.push(fields);
                    }
                }
                products = next;
            }
            for fields in products {
                self.charge(
                    fields
                        .iter()
                        .map(Value::count)
                        .sum::<usize>()
                        .saturating_add(1),
                    span,
                )?;
                if selection {
                    let shape = Shape::Product {
                        selection: Some(tag),
                        fields: fields.iter().map(Shape::of).collect(),
                    };
                    let mut value = self.layout(ty, storage, depth, span)?;
                    value.selection = Some(Box::new(shape));
                    result.push(value);
                } else {
                    result.push(Value {
                        ty: Some(ty),
                        original_type: None,
                        data: Data::Record(fields),
                        aggregate_root: None,
                        bottom_aggregate_root: None,
                        bottom_metadata: None,
                        named: false,
                        scalar: None,
                        root: Lifetime::FunctionRoot.into(),
                        selection: None,
                    });
                }
                self.bound_cases(result.len(), span)?;
            }
        }
        Ok(result)
    }
    pub(super) fn bound_cases(&self, count: usize, span: Span) -> Result<(), Diagnostic> {
        if count > self.resource_limits.max_live_resources.min(4096) {
            Err(Diagnostic::new(
                "O300",
                "symbolic region relation case limit exceeded",
                span,
            ))
        } else {
            Ok(())
        }
    }
    pub(super) fn selected_layout(
        &mut self,
        ty: Ty,
        shape: &Shape,
        depth: usize,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        self.selected_storage_layout(ty, shape, false, depth, span)
    }
    fn selected_storage_layout(
        &mut self,
        ty: Ty,
        shape: &Shape,
        storage: bool,
        depth: usize,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        if depth >= self.limits.max_depth.min(128) {
            return Err(error("symbolic selected layout depth exhausted", span));
        }
        self.charge(shape.count(), span)?;
        match shape {
            Shape::Control { .. } => Err(error(
                "control results require a joint pending-packet relation, not data storage",
                span,
            )),
            Shape::Copy => {
                if !self.solver.proves_copy(ty, span)? {
                    return Err(error("universal result changed Copy authority", span));
                }
                self.layout(ty, storage, depth, span)
            }
            Shape::Owner => {
                let value = self.layout(ty, storage, depth, span)?;
                if !matches!(&value.data, Data::Leaf(leaf) if !leaf.copy) {
                    return Err(error(
                        "universal result changed opaque storage authority",
                        span,
                    ));
                }
                Ok(value)
            }
            Shape::Product { selection, fields } => {
                let types = if let Some(tag) = selection {
                    self.solver
                        .symbolic_variants(ty, span)?
                        .and_then(|v| v.get(*tag).copied())
                        .ok_or_else(|| error("universal result alternative is absent", span))?
                        .into_iter()
                        .collect::<Vec<_>>()
                } else {
                    self.solver
                        .symbolic_fields(ty, span)?
                        .ok_or_else(|| error("universal result record is absent", span))?
                };
                if types.len() != fields.len() {
                    return Err(error(
                        "universal result selected field arity mismatch",
                        span,
                    ));
                }
                if selection.is_some() {
                    let mut value = self.layout(ty, storage, depth, span)?;
                    value.selection = Some(Box::new(shape.clone()));
                    return Ok(value);
                }
                let mut values = Vec::new();
                for (ty, field) in types.into_iter().zip(fields) {
                    values.push(self.selected_storage_layout(ty, field, true, depth + 1, span)?);
                }
                Ok(Value {
                    ty: Some(ty),
                    original_type: None,
                    data: Data::Record(values),
                    aggregate_root: None,
                    bottom_aggregate_root: None,
                    bottom_metadata: None,
                    named: false,
                    scalar: None,
                    root: Lifetime::FunctionRoot.into(),
                    selection: None,
                })
            }
        }
    }
    fn substitute(
        term: Lifetime,
        arguments: &[Option<Term>],
        captures: &[Term],
        span: Span,
    ) -> Result<Term, Diagnostic> {
        match term {
            Lifetime::FunctionRoot => Ok(Lifetime::FunctionRoot.into()),
            Lifetime::CpuCapture(index) => captures.get(index).copied().ok_or_else(|| {
                error(
                    "universal lifetime names an absent full inherited origin binding",
                    span,
                )
            }),
            Lifetime::Input(ordinal) => {
                arguments.get(ordinal).copied().flatten().ok_or_else(|| {
                    error("universal lifetime names a missing owning argument", span)
                })
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn substitute_requirements(
        &mut self,
        world: &mut World,
        requirements: &[Requirement],
        arguments: &[Option<Term>],
        captures: &[Term],
        roots: &SourceRootSummary,
        values: &[Value],
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.charge(requirements.len(), span)?;
        for requirement in requirements {
            if self.prove_source_control_retention(
                world,
                *requirement,
                roots,
                values,
                captures,
                span,
            )? {
                continue;
            }
            let (left, right, relation) = match *requirement {
                Requirement::Equal(a, b) => (a, b, 0),
                Requirement::Outlives(a, b) => (a, b, 1),
                Requirement::StrictOutlives(a, b) => (a, b, 2),
            };
            match (
                Self::substitute(left, arguments, captures, span)?,
                Self::substitute(right, arguments, captures, span)?,
            ) {
                (Term::Known(left), Term::Known(right)) => {
                    let requirement = match relation {
                        0 => Requirement::Equal(left, right),
                        1 => Requirement::Outlives(left, right),
                        _ => Requirement::StrictOutlives(left, right),
                    };
                    self.region_requirement(world, requirement, span)?;
                }
                _ => world.blocked = true,
            }
        }
        Ok(())
    }
}

impl Lower<'_> {
    pub(super) fn register_job(
        &mut self,
        signature: CallSignature,
        span: Span,
    ) -> Result<usize, Diagnostic> {
        if signature.inputs.len() != signature.modes.len()
            || signature.outputs.len() != signature.relations.len()
        {
            return Err(error(
                "universal template interface has incomplete modes or result relationships",
                span,
            ));
        }
        for (index, job) in self.jobs.iter().enumerate() {
            self.budget
                .charge_metadata(
                    job.parameters
                        .len()
                        .saturating_add(signature.parameters.len())
                        .saturating_add(1),
                    0,
                    0,
                )
                .map_err(|e| cursor_error(e, span))?;
            if job.declaration == signature.declaration && job.parameters == signature.parameters {
                return Ok(index);
            }
        }
        // Import every original interface, including empty generic bodies.
        let imports = self
            .source_facts
            .map(|facts| {
                CpuFrozenJobImports::new(
                    self.source,
                    facts,
                    &signature,
                    &mut self.solver,
                    &mut self.budget,
                    span,
                )
            })
            .transpose()?;
        // Inspect omitted source too: empty cases cannot authenticate semantics.
        let source = self.source;
        let body = match &source.declarations[signature.declaration] {
            Declaration::Function(function) => &function.body,
            Declaration::GenericWord(word) => &word.body,
        };
        let parameters = std::mem::replace(&mut self.parameters, signature.parameters.clone());
        let body_result = self.validate_data_body(body, 0);
        self.parameters = parameters;
        body_result?;
        self.bound_cases(self.jobs.len().saturating_add(1), span)?;
        self.charge(
            signature
                .inputs
                .len()
                .saturating_add(signature.outputs.len())
                .saturating_add(signature.parameters.len())
                .saturating_add(
                    signature
                        .relations
                        .iter()
                        .flatten()
                        .map(|r| r.path.len() + 1)
                        .sum::<usize>(),
                ),
            span,
        )?;
        self.budget
            .charge_metadata(1, 1, std::mem::size_of::<Job>())
            .map_err(|e| cursor_error(e, span))?;
        let index = self.jobs.len();
        self.jobs.push(Job {
            declaration: signature.declaration,
            imports,
            parameters: signature.parameters,
            inputs: signature.inputs,
            outputs: signature.outputs,
            modes: signature.modes,
            relations: signature.relations,
            cases: Vec::new(),
            safety: Vec::new(),
            complete: false,
            original_blocks: None,
            original_traversal_job: None,
        });
        self.cpu_original_register_job_inventory(index, span)?;
        Ok(index)
    }

    pub(super) fn requirements(
        &mut self,
        world: &World,
        span: Span,
    ) -> Result<Vec<Requirement>, Diagnostic> {
        let mut requirements = world
            .cursor
            .actual(span)?
            .symbolic_requirements(&mut self.budget)
            .map_err(|e| cursor_error(e, span))?;
        self.charge(
            requirements
                .len()
                .saturating_mul(requirements.len().saturating_add(1)),
            span,
        )?;
        let normalization = self.source_lifetime_normalization(world, span)?;
        for requirement in &mut requirements {
            let (left, right) = match requirement {
                Requirement::Equal(left, right)
                | Requirement::Outlives(left, right)
                | Requirement::StrictOutlives(left, right) => (left, right),
            };
            *left = Self::normalize_source_lifetime(*left, &normalization, span)?;
            *right = Self::normalize_source_lifetime(*right, &normalization, span)?;
            if let Requirement::Equal(a, b) = requirement
                && *a > *b
            {
                std::mem::swap(a, b);
            }
        }
        requirements.retain(|r| match r {
            Requirement::Equal(a, b) | Requirement::Outlives(a, b) => a != b,
            Requirement::StrictOutlives(_, _) => true,
        });
        requirements.sort();
        requirements.dedup();
        Ok(requirements)
    }

    fn seed_world(
        &mut self,
        mut stack: Vec<Value>,
        modes: &[ParameterMode],
        span: Span,
    ) -> Result<World, Diagnostic> {
        if stack.len() != modes.len() {
            return Err(error(
                "symbolic input modes omit an exact interface ordinal",
                span,
            ));
        }
        let mut inputs = Vec::new();
        for (ordinal, value) in stack.iter_mut().enumerate() {
            let mode = modes[ordinal];
            let mut origins = Vec::new();
            self.input_origins(
                value,
                ordinal,
                if mode == ParameterMode::InOut {
                    LoanKind::Exclusive
                } else {
                    LoanKind::Shared
                },
                &mut Vec::new(),
                &mut origins,
                span,
            )?;
            for (place, _) in origins {
                let kind = match mode {
                    ParameterMode::Take => InputKind::Owned,
                    ParameterMode::In => InputKind::Shared,
                    ParameterMode::InOut => InputKind::Exclusive,
                    ParameterMode::Copy => {
                        return Err(error("affine symbolic input cannot have Copy mode", span));
                    }
                };
                inputs.push(o::Input {
                    place,
                    kind,
                    capabilities: OPAQUE,
                });
            }
        }
        self.charge(inputs.len().saturating_mul(4), span)?;
        let program = o::OwnershipProgram {
            entry: BlockId(0),
            blocks: vec![o::BasicBlock {
                id: BlockId(0),
                operations: inputs
                    .iter()
                    .filter(|i| i.kind == InputKind::Owned)
                    .map(|i| Op::Drop { place: i.place })
                    .collect(),
                terminator: o::Terminator::Return,
            }],
        };
        let (_, mut checkpoints) = o::verify_with_checkpoints(
            &program,
            &inputs,
            &self.resource_limits,
            &BTreeSet::from([(BlockId(0), 0)]),
            &mut self.budget,
        )
        .map_err(|e| Diagnostic::new(e.code, e.message, span))?;
        let cursor = checkpoints
            .remove(&(BlockId(0), 0))
            .ok_or_else(|| error("symbolic input checkpoint is absent", span))?;
        let mut world = World {
            cursor: CpuSourceWorldCursor::Actual(Box::new(cursor)),
            stack: Vec::new(),
            locals: BTreeMap::new(),
            dead: false,
            cpu_exit: None,
            cpu_call_exit: None,
            cpu_retirements: Vec::new(),
            inputs: Vec::new(),
            entries: Vec::new(),
            blocked: false,
            payloads: Vec::new(),
            pending_write: false,
            cpu: ControlRelationState::default(),
            cpu_scopes: BTreeMap::new(),
            cpu_original_walk: None,
            cpu_original_dispatch: None,
            cpu_bottom: None,
        };
        for (ordinal, value) in stack.iter_mut().enumerate() {
            if let Data::Control(control) = &mut value.data {
                let sort = value
                    .ty
                    .ok_or_else(|| error("control input lacks its exact symbolic sort", span))?;
                if self.source_facts.is_some() && value.original_type.is_none() {
                    return Err(error(
                        "original control input lacks its genuine typed occurrence",
                        span,
                    ));
                }
                // One recorded BindInput + Refine pair replaces the unrecorded bind/select.
                control.identity = Some(world.cpu.bind_input_with_original_type(
                    self.source,
                    &mut self.solver,
                    ordinal,
                    sort,
                    modes[ordinal],
                    control.alternative,
                    value.original_type.as_ref(),
                    &mut self.budget,
                    span,
                )?);
                self.bind_symbolic_cpu_input(
                    &mut world,
                    ordinal,
                    &[],
                    sort,
                    control.alternative,
                    0,
                    span,
                )?;
            } else if !matches!(value.data, Data::Copy) {
                self.set_lifetime(&mut world, value, Lifetime::Input(ordinal).into(), span)?;
                for leaf in self.leaves(value, span)? {
                    let origin = leaf.origin.as_ref().ok_or_else(|| {
                        error("symbolic input lacks its exact source coordinates", span)
                    })?;
                    world
                        .cursor
                        .actual_mut(span)?
                        .bind_symbolic_cpu_input(
                            leaf.place,
                            ordinal,
                            &origin.path,
                            &mut self.budget,
                        )
                        .map_err(|error| cursor_error(error, span))?;
                    world.cpu.data_roles.insert(leaf.place, None);
                }
            }
            self.register_slots(&mut world, value, false, span)?;
        }
        self.charge(stack.iter().map(Value::count).sum(), span)?;
        world.entries = stack
            .iter()
            .enumerate()
            .filter(|(_, value)| !matches!(value.data, Data::Copy))
            .map(|(ordinal, value)| (ordinal, Shape::of(value)))
            .collect();
        world.inputs = stack.clone();
        world.stack = stack;
        self.assign_scalars(&mut world, span)?;
        world.inputs = world
            .stack
            .iter()
            .map(|value| self.clone_value(value, span))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(world)
    }

    fn finish_job(
        &mut self,
        mut world: World,
        index: usize,
        span: Span,
    ) -> Result<(Option<Case>, Safety, bool), Diagnostic> {
        let entries = self.entry_selections(&world, span)?;
        self.charge(
            self.jobs[index]
                .outputs
                .len()
                .saturating_add(self.jobs[index].relations.len()),
            span,
        )?;
        let output_types = self.jobs[index].outputs.clone();
        let relations = self.jobs[index].relations.clone();
        let modes = self.jobs[index].modes.clone();
        let normal = !world.dead && world.cpu_exit.is_none();
        if normal {
            self.annotate_original_job_interface(index, &mut world.stack, true, span)?;
        }
        let mut grounded = true;
        let mut outputs = Vec::new();
        let mut mutable = Vec::new();
        let mut returned = Vec::new();
        let mut inherited_returned = Vec::new();
        let mut borrowed = Vec::new();
        let mut control_outputs = Vec::new();
        let mut exported_controls = Vec::new();
        let mut transferred_owners = Vec::new();
        // CPU profile: whole outputs retained with their ordinal and declared
        // relation until the genuine completed-root export, never leaf TransferOut.
        let mut whole_exports: Vec<(usize, Value)> = Vec::new();
        let mut boundary_data = SourceBoundaryData::default();
        let mut boundary_values = Vec::new();
        let mut boundary_keys = self.seeded_boundary_keys(&world, span)?;
        let stack = std::mem::take(&mut world.stack);
        if normal && stack.len() != output_types.len() {
            return Err(error("symbolic output arity mismatch", span));
        }
        for (ordinal, value) in stack.into_iter().enumerate() {
            if !normal {
                self.retire(&mut world, &value, true, span)?;
                continue;
            }
            if let Some(actual) = value.ty {
                self.solver
                    .unify_type(actual, output_types[ordinal], span)?;
            }
            // A CPU source invocation exports its data outputs through the
            // completed original root block, which owns the ordinary move;
            // the root block is already closed here, so no node permit exists.
            let value = if self.source.profile.is_cpu()
                && world.cpu.source_root_frame_present()
                && !matches!(value.data, Data::Control(_))
            {
                value
            } else {
                self.move_value(&mut world, value, span)?
            };
            if self.source.profile.is_cpu() {
                self.reserve_nodes(&mut boundary_values, 1, value.count(), span)?;
                boundary_values.push((ordinal, self.clone_value(&value, span)?));
            }
            if let Data::Control(control) = &value.data {
                let identity = control
                    .identity
                    .ok_or_else(|| error("returned control lacks an affine identity", span))?;
                control_outputs.push(world.cpu.returned_control(
                    identity,
                    ordinal,
                    relations.get(ordinal).and_then(Option::as_ref),
                    span,
                )?);
                self.reserve_nodes(&mut exported_controls, 1, 1, span)?;
                exported_controls.push(identity);
                continue;
            }
            if let Some(relation) = relations.get(ordinal).and_then(Option::as_ref) {
                self.capture_source_return(
                    &mut world,
                    &value,
                    relation,
                    &mut Vec::new(),
                    &mut returned,
                    &mut inherited_returned,
                    span,
                )?;
                if self.leaves(&value, span)?.iter().any(|leaf| !leaf.grounded) {
                    grounded = false;
                    world.blocked = true;
                }
                borrowed.push(self.capture_borrowed(&world, ordinal, &value, relation, span)?);
                if self.source.profile.is_cpu() {
                    self.reserve_nodes(&mut whole_exports, 1, value.count(), span)?;
                    whole_exports.push((ordinal, value));
                }
            } else {
                if !matches!(value.data, Data::Copy) {
                    if let Some(storage) = self.snapshot_storage(&mut world, &value, span)? {
                        outputs.push((ordinal, storage));
                    } else {
                        grounded = false;
                        self.retire(&mut world, &value, false, span)?;
                        continue;
                    }
                }
                for leaf in self.leaves(&value, span)? {
                    if leaf.loan.is_some() || world.cursor.actual(span)?.is_borrowed(leaf.place) {
                        return Err(error(
                            "borrowed symbolic value cannot return as an owner",
                            span,
                        ));
                    }
                    if !self.source.profile.is_cpu() {
                        self.reserve_nodes(&mut transferred_owners, 1, 1, span)?;
                        transferred_owners.push(leaf.place);
                    }
                }
                if self.source.profile.is_cpu() {
                    self.reserve_nodes(&mut whole_exports, 1, value.count(), span)?;
                    whole_exports.push((ordinal, value));
                }
            }
        }
        if normal {
            for (ordinal, mode) in modes.iter().enumerate() {
                if *mode == ParameterMode::InOut {
                    let value = self.clone_value(&world.inputs[ordinal], span)?;
                    if matches!(value.data, Data::Control(_)) {
                        continue;
                    }
                    if let Some(storage) = self.snapshot_storage(&mut world, &value, span)? {
                        mutable.push((ordinal, storage));
                    } else {
                        grounded = false;
                    }
                }
            }
        }
        let publishable = normal
            && grounded
            && !world.pending_write
            && (!self.source.profile.is_cpu() || !world.blocked);
        if self.source.profile.is_cpu() && publishable {
            for (ordinal, value) in &boundary_values {
                let ordinal = *ordinal;
                boundary_keys.freeze_value(self.clone_value(value, span)?)?;
                let data = if let Data::Control(control) = &value.data {
                    if relations.get(ordinal).and_then(Option::as_ref).is_some() {
                        // A whole control loan aliases the original packet. Its
                        // owning captures/results are not new data outputs.
                        SourceBoundaryData::default()
                    } else {
                        self.source_returned_packet_bindings(&world, ordinal, control, span)?
                    }
                } else {
                    self.source_output_bindings(
                        &world,
                        value,
                        o::CpuSymbolicDataCoordinate::Output {
                            ordinal,
                            path: Vec::new(),
                        },
                        relations.get(ordinal).and_then(Option::as_ref),
                        span,
                    )?
                };
                self.append_source_boundary_data(&mut boundary_data, data, span)?;
            }
        }
        let root_boundary = if self.source.profile.is_cpu() && publishable {
            Some(self.snapshot_source_root_boundary_with_keys(
                &world,
                o::CpuSymbolicBoundaryKind::Completed,
                &modes,
                &boundary_data,
                &mut boundary_keys,
                span,
            )?)
        } else {
            None
        };
        for identity in exported_controls {
            self.cpu_export_inherited_data(&mut world, identity, span)?;
        }
        if self.source.profile.is_cpu() && normal {
            // Whole export through the completed original root block only. The
            // wrapper escrows the genuine data group; a borrowed relation stays
            // borrowed and scalar/zero-leaf records export whole.
            let completed = self.cpu_original_completed_invocation(&world, span)?;
            for (ordinal, value) in &whole_exports {
                let coordinate = o::CpuSymbolicDataCoordinate::Output {
                    ordinal: *ordinal,
                    path: Vec::new(),
                };
                let site = completed
                    .export(coordinate.clone())
                    .map_err(|cause| cursor_error(cause, span))?;
                self.cpu_whole_export_at_exit(
                    &mut world,
                    &site,
                    value,
                    coordinate,
                    relations.get(*ordinal).and_then(Option::as_ref),
                    span,
                )?;
            }
        }
        drop(whole_exports);
        for place in transferred_owners {
            self.op(&mut world, Op::TransferOut { place }, span)?;
        }
        world
            .cursor
            .actual(span)?
            .validate_symbolic_returned_loans(&returned, self.region, &mut self.budget)
            .map_err(|e| cursor_error(e, span))?;
        if !inherited_returned.is_empty() {
            world
                .cursor
                .actual(span)?
                .validate_symbolic_inherited_returned_loans(
                    &inherited_returned,
                    self.region,
                    &mut self.budget,
                )
                .map_err(|error| cursor_error(error, span))?;
        }
        returned.extend(inherited_returned);
        returned.sort_by_key(|(loan, _, _)| std::cmp::Reverse(*loan));
        for (loan, _, _) in returned {
            let event = self.event(span)?;
            world
                .cursor
                .actual_mut(span)?
                .end_symbolic_loan_if_live(loan, event, &self.resource_limits, &mut self.budget)
                .map_err(|e| cursor_error(e, span))?;
        }
        self.cleanup_scope(&mut world, &BTreeMap::new(), span)?;
        let control = if self.source.profile.is_cpu() {
            self.charge(
                world
                    .cpu
                    .source_data_inputs
                    .iter()
                    .map(|(_, value)| value.count())
                    .sum(),
                span,
            )?;
            let WorkerBoundaryFreezer {
                control,
                regions,
                logical_bindings,
                logical_loans,
                bottom,
            } = &mut boundary_keys;
            world
                .cpu
                .summary(control_outputs, span)?
                .freeze_data_inputs_with_keys(
                    world.cpu.source_data_inputs.clone(),
                    control,
                    |value, control| {
                        freeze_source_value_with_logical(
                            value,
                            control,
                            logical_bindings,
                            logical_loans,
                            regions,
                            bottom,
                        )
                    },
                )?
        } else {
            world
                .cpu
                .summary(control_outputs, span)?
                .freeze(freeze_source_value)?
        };
        self.op(
            &mut world,
            Op::EndRegion {
                region: self.region,
            },
            span,
        )?;
        if self.source.profile.is_cpu() && world.dead {
            world
                .cursor
                .actual_mut(span)?
                .verify_symbolic_cpu_terminal_exit(BlockId(0), &mut self.budget)
                .map_err(|e| cursor_error(e, span))?;
        } else {
            world
                .cursor
                .actual_mut(span)?
                .verify_exit(BlockId(0), &mut self.budget)
                .map_err(|e| cursor_error(e, span))?;
        }
        let normalization = self.source_lifetime_normalization(&world, span)?;
        for (_, storage) in outputs.iter_mut().chain(&mut mutable) {
            storage.root = Self::normalize_source_lifetime(storage.root, &normalization, span)?;
            for (_, lifetime) in &mut storage.leaves {
                *lifetime = Self::normalize_source_lifetime(*lifetime, &normalization, span)?;
            }
        }
        let roots = if let Some(roots) = root_boundary {
            self.seal_source_root_boundary_with_keys(
                &world,
                roots,
                &boundary_data.logical,
                &mut boundary_keys,
                span,
            )?
        } else {
            self.export_source_roots(&world, span)?
        };
        let requirements = self.requirements(&world, span)?;
        self.charge(
            entries.iter().map(|(_, s)| s.count()).sum::<usize>() + requirements.len(),
            span,
        )?;
        let safety = Safety {
            entries: entries.clone(),
            requirements: requirements.clone(),
            roots: roots.clone(),
        };
        let case = publishable.then_some(Case {
            entries,
            outputs,
            mutable,
            borrowed,
            control,
            requirements,
            roots,
        });
        let resolved = world
            .cursor
            .actual(span)?
            .symbolic_requirements_resolved(&mut self.budget)
            .map_err(|e| cursor_error(e, span))?;
        Ok((case, safety, world.blocked || !resolved))
    }

    fn evaluate_job(
        &mut self,
        index: usize,
        span: Span,
    ) -> Result<(Vec<Case>, Vec<Safety>, bool), Diagnostic> {
        let previous = self.cpu_evaluating.replace(index);
        let result = self.evaluate_job_body(index, span);
        self.cpu_evaluating = previous;
        result
    }

    fn evaluate_job_body(
        &mut self,
        index: usize,
        span: Span,
    ) -> Result<(Vec<Case>, Vec<Safety>, bool), Diagnostic> {
        self.discarded_safety.clear();
        self.discarded_pending = false;
        self.charge(
            self.jobs[index]
                .parameters
                .len()
                .saturating_add(self.jobs[index].inputs.len())
                .saturating_add(self.jobs[index].modes.len()),
            span,
        )?;
        self.parameters = self.jobs[index].parameters.clone();
        self.region = Region(0);
        let types = self.jobs[index].inputs.clone();
        let modes = self.jobs[index].modes.clone();
        let mut products = vec![Vec::new()];
        for ty in types {
            let choices = self.layouts(ty, false, 0, span)?;
            let count = products
                .len()
                .checked_mul(choices.len())
                .ok_or_else(|| error("symbolic input alternative product overflow", span))?;
            self.bound_cases(count, span)?;
            self.charge(
                count.saturating_mul(
                    choices
                        .iter()
                        .map(Value::count)
                        .sum::<usize>()
                        .saturating_add(1),
                ),
                span,
            )?;
            let mut next = Vec::new();
            for product in &products {
                for choice in &choices {
                    let mut stack = product
                        .iter()
                        .map(|v| self.clone_value(v, span))
                        .collect::<Result<Vec<_>, _>>()?;
                    stack.push(self.clone_value(choice, span)?);
                    next.push(stack);
                }
            }
            products = next;
        }
        let source = self.source;
        let body = match &source.declarations[self.jobs[index].declaration] {
            Declaration::Function(function) => &function.body,
            Declaration::GenericWord(word) => &word.body,
        };
        let mut cases = Vec::new();
        let mut safety = Vec::new();
        let mut complete = true;
        for mut stack in products {
            self.annotate_original_job_interface(index, &mut stack, false, span)?;
            let mut world = self.seed_world(stack, &modes, span)?;
            self.region = Region(self.next_region);
            self.next_region = self
                .next_region
                .checked_add(1)
                .ok_or_else(|| error("symbolic invocation scope namespace exhausted", span))?;
            self.op(
                &mut world,
                Op::BeginRegion {
                    region: self.region,
                },
                span,
            )?;
            world.cpu.invocation_region = Some(self.region);
            let mut scope_regions = std::mem::take(&mut world.cpu.scope_regions);
            let entered = scope_regions.entered_invocation(&world, span);
            world.cpu.scope_regions = scope_regions;
            entered?;
            self.begin_source_root_frame(&mut world, &modes, self.jobs[index].declaration, span)?;
            self.cpu_original_begin_world(&mut world, index, span)?;
            self.cpu_begin_external_job_entry(&mut world, span)?;
            if let Declaration::Function(function) =
                &source.declarations[self.jobs[index].declaration]
            {
                if function.kind == crate::ast::FunctionKind::ExternC {
                    if modes.iter().any(|mode| *mode != ParameterMode::Copy)
                        || self.jobs[index].relations.iter().any(Option::is_some)
                    {
                        return Err(error(
                            "foreign calls cannot grant universal owning or borrowed authority",
                            span,
                        ));
                    }
                    world.stack.clear();
                    let outputs = self.jobs[index].outputs.clone();
                    for ty in outputs {
                        if !self.solver.proves_copy(ty, span)? {
                            return Err(error(
                                "foreign result lacks universal Copy authority",
                                span,
                            ));
                        }
                        world.stack.push(Value::scalar(Some(ty)));
                    }
                } else if function.kind == crate::ast::FunctionKind::Fn {
                    let values = std::mem::take(&mut world.stack);
                    if values.len() != function.params.len() {
                        return Err(error(
                            "universal named callee parameter inventory differs",
                            span,
                        ));
                    }
                    for (parameter, mut value) in function.params.iter().zip(values) {
                        self.charge(value.count(), span)?;
                        self.budget
                            .charge_metadata(1, 0, parameter.name.len())
                            .map_err(|e| cursor_error(e, span))?;
                        value.named = true;
                        world.locals.insert(parameter.name.clone(), value);
                    }
                }
            }
            let worlds = self.block(body, vec![world], 0)?;
            for world in worlds {
                let (case, requirements, blocked) = self.finish_job(world, index, span)?;
                complete &= !blocked;
                if let Some(case) = case {
                    self.bound_cases(cases.len().saturating_add(1), span)?;
                    self.charge(case.count(), span)?;
                    cases.push(case);
                }
                self.bound_cases(safety.len().saturating_add(1), span)?;
                self.charge(Self::safety_cost(&requirements), span)?;
                safety.push(requirements);
            }
        }
        complete &= !self.discarded_pending;
        let discarded = std::mem::take(&mut self.discarded_safety);
        let cost = discarded.iter().map(Self::safety_cost).sum();
        self.reserve_nodes(&mut safety, discarded.len(), cost, span)?;
        safety.extend(discarded);
        let safety = self.normalized_safety(safety, span)?;
        Ok((cases, safety, complete))
    }

    pub(super) fn close_regions(&mut self, span: Span) -> Result<(), Diagnostic> {
        // Unknown call results can ground only independent, fully known exports.
        // Candidate equations never become ordinary source-call authority.
        loop {
            let count = self.jobs.len();
            let mut changed = false;
            for index in 0..count {
                let (cases, safety, complete) = self.evaluate_job(index, span)?;
                changed |= self.jobs[index].complete != complete;
                self.jobs[index].complete = complete;
                for mut case in cases {
                    case.requirements.clear();
                    self.charge(
                        case.count()
                            .saturating_mul(self.jobs[index].cases.len().saturating_add(1)),
                        span,
                    )?;
                    if !self.jobs[index].cases.contains(&case) {
                        self.bound_cases(self.jobs[index].cases.len().saturating_add(1), span)?;
                        self.jobs[index].cases.push(case);
                        changed = true;
                    }
                }
                changed |= self.merge_job_safety(index, safety, span)?;
            }
            if !changed && count == self.jobs.len() {
                break;
            }
        }
        self.discovering = false;
        for index in 0..self.jobs.len() {
            self.charge(
                self.jobs[index]
                    .cases
                    .iter()
                    .map(Case::count)
                    .sum::<usize>()
                    .saturating_add(
                        self.jobs[index]
                            .safety
                            .iter()
                            .map(Self::safety_cost)
                            .sum::<usize>(),
                    ),
                span,
            )?;
            self.jobs[index].safety.clear();
            for case in &mut self.jobs[index].cases {
                case.requirements.clear();
            }
        }
        // Remove provisional-only control paths using the closed relational
        // outcomes. Do not retain candidate applicability as executable proof.
        loop {
            let count = self.jobs.len();
            let mut changed = false;
            for index in 0..count {
                let (cases, _, complete) = self.evaluate_job(index, span)?;
                if count != self.jobs.len() {
                    return Err(error(
                        "universal callee inventory changed after equation closure",
                        span,
                    ));
                }
                let cases = self.coordinate_cases(cases, span)?;
                changed |= !self.same_case_coordinates(index, &cases, span)?
                    || self.jobs[index].complete != complete;
                self.jobs[index].cases = cases;
                self.jobs[index].complete = complete;
            }
            if !changed {
                break;
            }
        }
        if self.jobs.iter().any(|job| !job.complete) {
            return Err(error(
                "universal recursive region equations remain ungrounded",
                span,
            ));
        }
        // Applicability is a separate least fixed point over every body path,
        // including traps and calls that never return. Every joint row shares
        // the complete immutable-entry-conditioned safety envelope.
        loop {
            let count = self.jobs.len();
            let mut changed = false;
            for index in 0..count {
                let (cases, safety, complete) = self.evaluate_job(index, span)?;
                let cases = self.coordinate_cases(cases, span)?;
                if !complete
                    || count != self.jobs.len()
                    || !self.same_case_coordinates(index, &cases, span)?
                {
                    return Err(error(
                        "universal body coverage did not resolve against closed outcomes",
                        span,
                    ));
                }
                changed |= self.merge_job_safety(index, safety, span)?;
            }
            if !changed {
                break;
            }
        }
        for index in 0..self.jobs.len() {
            for case_index in 0..self.jobs[index].cases.len() {
                self.charge(
                    self.jobs[index].cases[case_index].count().saturating_add(
                        self.jobs[index]
                            .safety
                            .iter()
                            .map(Self::safety_cost)
                            .sum::<usize>(),
                    ),
                    span,
                )?;
                let requirements = self.jobs[index]
                    .safety
                    .iter()
                    .find(|safety| {
                        safety.entries == self.jobs[index].cases[case_index].entries
                            && safety
                                .roots
                                .same_applicability_case(&self.jobs[index].cases[case_index].roots)
                    })
                    .ok_or_else(|| {
                        error("universal joint case has no complete safety envelope", span)
                    })?
                    .requirements
                    .clone();
                self.jobs[index].cases[case_index].requirements = requirements;
            }
        }
        self.sealed = true;
        let count = self.jobs.len();
        for index in 0..count {
            let (cases, safety, complete) = self.evaluate_job(index, span)?;
            let cases = self.coordinate_cases(cases, span)?;
            if !complete
                || count != self.jobs.len()
                || !self.same_case_coordinates(index, &cases, span)?
            {
                return Err(error(
                    "universal normal-return relation changed after sealing",
                    span,
                ));
            }
            let safety = self.normalized_safety(safety, span)?;
            self.charge(
                safety
                    .iter()
                    .map(Self::safety_cost)
                    .sum::<usize>()
                    .saturating_mul(self.jobs[index].safety.len().saturating_add(1)),
                span,
            )?;
            if safety.len() != self.jobs[index].safety.len()
                || safety
                    .iter()
                    .any(|entry| !self.jobs[index].safety.contains(entry))
            {
                return Err(error(
                    "universal body safety envelope changed after sealing",
                    span,
                ));
            }
        }
        Ok(())
    }
}

impl Lower<'_> {
    fn refresh_selection(
        value: &mut Value,
        place: Place,
        selection: &Option<Box<Shape>>,
        lifetime: Term,
        pin: Option<&PayloadKey>,
        chain: &[PayloadLink],
    ) {
        match &mut value.data {
            Data::Leaf(leaf) if leaf.place == place => {
                value.selection = selection.clone();
                value.root = lifetime;
                leaf.pin = pin.cloned();
                leaf.payload_chain = chain.to_vec();
            }
            Data::Record(fields) => {
                for field in fields {
                    Self::refresh_selection(field, place, selection, lifetime, pin, chain);
                }
            }
            _ => {}
        }
    }
    pub(super) fn refresh_storage_selection(
        &mut self,
        world: &mut World,
        place: Place,
        selection: &Option<Box<Shape>>,
        pending: bool,
        (pin, chain): (Option<&PayloadKey>, &[PayloadLink]),
        span: Span,
    ) -> Result<(), Diagnostic> {
        let count = world
            .stack
            .iter()
            .chain(world.locals.values())
            .chain(&world.inputs)
            .map(Value::count)
            .sum::<usize>();
        self.charge(
            count
                .saturating_add(selection.as_ref().map_or(0, |s| s.count()))
                .saturating_add(pin.map_or(0, PayloadKey::count))
                .saturating_add(chain.iter().map(PayloadLink::count).sum::<usize>()),
            span,
        )?;
        let lifetime = if pending {
            Term::Pending
        } else {
            world
                .cursor
                .actual(span)?
                .symbolic_lifetime_maybe(place, &mut self.budget)
                .map_err(|e| cursor_error(e, span))?
                .into()
        };
        for value in world
            .stack
            .iter_mut()
            .chain(world.locals.values_mut())
            .chain(&mut world.inputs)
        {
            Self::refresh_selection(value, place, selection, lifetime, pin, chain);
        }
        Ok(())
    }
    fn install_mutable_shape(
        &mut self,
        world: &mut World,
        actual: &mut Value,
        shape: &Shape,
        lifetime: Term,
        span: Span,
    ) -> Result<(), Diagnostic> {
        match (&mut actual.data, shape) {
            (Data::Copy, Shape::Copy) => {}
            (
                Data::Record(fields),
                Shape::Product {
                    selection: None,
                    fields: selected,
                },
            ) if fields.len() == selected.len() => {
                for (field, selected) in fields.iter_mut().zip(selected) {
                    self.install_mutable_shape(world, field, selected, lifetime, span)?;
                }
            }
            (Data::Leaf(leaf), selected) => {
                if !leaf.grounded {
                    world.pending_write = true;
                    world.blocked = true;
                }
                let selection = if matches!(
                    selected,
                    Shape::Product {
                        selection: Some(_),
                        ..
                    }
                ) {
                    Some(Box::new(selected.clone()))
                } else if matches!(selected, Shape::Owner)
                    || leaf.copy && matches!(selected, Shape::Copy)
                {
                    None
                } else {
                    return Err(error(
                        "universal mutable opaque storage topology differs",
                        span,
                    ));
                };
                let lifetime = if leaf.copy {
                    world
                        .cursor
                        .actual(span)?
                        .symbolic_lifetime_maybe(leaf.place, &mut self.budget)
                        .map_err(|e| cursor_error(e, span))?
                        .into()
                } else {
                    lifetime
                };
                let event = self.event(span)?;
                let pin = PayloadKey {
                    root: leaf.place,
                    birth: self.next_event,
                    path: Vec::new(),
                };
                match lifetime {
                    Term::Known(lifetime) => world.cursor.actual_mut(span)?.symbolic_call_inout(
                        (leaf.place, leaf.loan),
                        lifetime,
                        event,
                        &self.resource_limits,
                        &mut self.budget,
                    ),
                    Term::Pending => world
                        .cursor
                        .actual_mut(span)?
                        .symbolic_call_inout_unresolved(
                            (leaf.place, leaf.loan),
                            event,
                            &self.resource_limits,
                            &mut self.budget,
                        ),
                }
                .map_err(|e| cursor_error(e, span))?;
                leaf.pin = Some(pin.clone());
                actual.selection = selection;
                actual.root = lifetime;
                self.refresh_storage_selection(
                    world,
                    leaf.place,
                    &actual.selection,
                    lifetime == Term::Pending,
                    (Some(&pin), &leaf.payload_chain),
                    span,
                )?;
            }
            _ => return Err(error("universal mutable structural topology differs", span)),
        }
        Ok(())
    }

    pub(super) fn call(
        &mut self,
        world: World,
        name: &str,
        type_arguments: Option<&[TypeExpr]>,
        span: Span,
    ) -> Result<Vec<World>, Diagnostic> {
        if world.dead {
            return Ok(vec![world]);
        }
        let signature = self.signature(name, type_arguments, span)?;
        self.call_resolved(world, name, signature, span)
    }

    fn call_resolved(
        &mut self,
        mut world: World,
        name: &str,
        signature: CallSignature,
        span: Span,
    ) -> Result<Vec<World>, Diagnostic> {
        let index = self.register_job(signature, span)?;
        self.charge(
            self.jobs[index]
                .inputs
                .len()
                .saturating_add(self.jobs[index].outputs.len())
                .saturating_add(
                    self.jobs[index]
                        .relations
                        .iter()
                        .flatten()
                        .map(|r| r.path.len() + 1)
                        .sum::<usize>(),
                ),
            span,
        )?;
        let inputs = self.jobs[index].inputs.clone();
        let outputs = self.jobs[index].outputs.clone();
        let modes = self.jobs[index].modes.clone();
        let relations = self.jobs[index].relations.clone();
        let mut arguments = Vec::new();
        for _ in &inputs {
            arguments.push(self.pop(&mut world, span)?);
        }
        arguments.reverse();
        let mut refine = false;
        for argument in &arguments {
            refine |= self.needs_refinement(argument, span)?;
        }
        if refine {
            let refinements = self.refine_arguments(&arguments, span)?;
            let mut results = Vec::new();
            for selected in refinements {
                let mut branch = self.fork(&world, span)?;
                branch.stack.extend(selected);
                let signature = CallSignature {
                    declaration: self.jobs[index].declaration,
                    parameters: self.jobs[index].parameters.clone(),
                    inputs: self.jobs[index].inputs.clone(),
                    outputs: self.jobs[index].outputs.clone(),
                    modes: self.jobs[index].modes.clone(),
                    relations: self.jobs[index].relations.clone(),
                };
                let produced = self.call_resolved(branch, name, signature, span)?;
                self.append_worlds(&mut results, produced, span)?;
            }
            return Ok(results);
        }
        let mut substitutions = Vec::new();
        let mut entries = Vec::new();
        for (ordinal, (value, ty)) in arguments.iter().zip(&inputs).enumerate() {
            if let Some(actual) = value.ty {
                self.solver.unify_type(actual, *ty, span)?;
            }
            self.live(&mut world, value, span)?;
            if matches!(value.data, Data::Control(_)) {
                entries.push((ordinal, Shape::of(value)));
                substitutions.push(None);
                continue;
            }
            if matches!(value.data, Data::Copy) {
                substitutions.push(None);
            } else {
                entries.push((ordinal, Shape::of(value)));
                substitutions.push(Some(self.owner_lifetime(&mut world, value, span)?));
            }
        }
        // Every path contributes applicability, even paths with no normal row.
        self.charge(
            self.jobs[index]
                .safety
                .iter()
                .map(|s| {
                    s.requirements.len() + s.entries.iter().map(|(_, s)| s.count()).sum::<usize>()
                })
                .sum(),
            span,
        )?;
        let safety = self.jobs[index].safety.clone();
        for envelope in safety.iter().filter(|s| s.entries == entries) {
            self.verify_source_root_applicability(
                &mut world,
                &envelope.roots,
                &arguments,
                &modes,
                span,
            )?;
            let captures =
                self.source_capture_substitutions(&world, &envelope.roots, &arguments, span)?;
            self.substitute_requirements(
                &mut world,
                &envelope.requirements,
                &substitutions,
                &captures,
                &envelope.roots,
                &arguments,
                span,
            )?;
        }
        self.charge(self.jobs[index].cases.iter().map(Case::count).sum(), span)?;
        let mut cases = Vec::new();
        cases
            .try_reserve_exact(self.jobs[index].cases.len())
            .map_err(|_| {
                Diagnostic::new(
                    "O300",
                    "universal joint call staging allocation failed",
                    span,
                )
            })?;
        let source_cases = self.jobs[index].cases.clone();
        for case in source_cases.iter().filter(|case| case.entries == entries) {
            let captures =
                self.source_capture_substitutions(&world, &case.roots, &arguments, span)?;
            cases.push(CallCase {
                outputs: case
                    .outputs
                    .iter()
                    .map(|(ordinal, storage)| {
                        Ok((
                            *ordinal,
                            Self::substitute_storage(storage, &substitutions, &captures, span)?,
                        ))
                    })
                    .collect::<Result<Vec<_>, Diagnostic>>()?,
                mutable: case
                    .mutable
                    .iter()
                    .map(|(ordinal, storage)| {
                        Ok((
                            *ordinal,
                            Self::substitute_storage(storage, &substitutions, &captures, span)?,
                        ))
                    })
                    .collect::<Result<Vec<_>, Diagnostic>>()?,
                requirements: case.requirements.clone(),
                roots: case.roots.clone(),
                captures,
                pending: false,
                borrowed: case.borrowed.clone(),
                control: case.control.clone(),
            });
        }
        self.bound_cases(cases.len(), span)?;
        if cases.is_empty() || self.discovering {
            if self.sealed
                && (!self.jobs[index].complete || !safety.iter().any(|s| s.entries == entries))
            {
                return Err(error("universal callee has no closed entry coverage", span));
            }
            if cases.is_empty() && self.jobs[index].complete {
                let (takes, locks) =
                    self.prepare_call_arguments(&mut world, &arguments, &modes, span)?;
                self.op(
                    &mut world,
                    Op::CallBoundary {
                        callee: name.to_owned(),
                        takes,
                        results: Vec::new(),
                    },
                    span,
                )?;
                for value in locks.iter().rev().flatten() {
                    self.retire(&mut world, value, true, span)?;
                }
                for (argument, mode) in arguments.iter().zip(&modes) {
                    if *mode == ParameterMode::Take && matches!(argument.data, Data::Control(_)) {
                        self.retire(&mut world, argument, false, span)?;
                    }
                }
                for (argument, mode) in arguments.iter().zip(&modes) {
                    if *mode != ParameterMode::Take {
                        self.temporary(&mut world, argument, span)?;
                    }
                }
                world.dead = true;
                return Ok(vec![world]);
            }
            if self.sealed {
                return Err(error(
                    "universal call attempted to consume provisional equations",
                    span,
                ));
            }
            let pending = self.pending_call_cases(index, span)?;
            self.bound_cases(cases.len().saturating_add(pending.len()), span)?;
            cases.extend(pending);
        }
        if cases.is_empty() {
            self.discarded_pending = true;
            let requirements = self.requirements(&world, span)?;
            let roots = self.export_source_roots(&world, span)?;
            self.discarded_safety.push(Safety {
                entries,
                requirements,
                roots,
            });
            return Ok(Vec::new());
        }
        let mut results = Vec::new();
        for case in cases {
            let mut branch = self.fork(&world, span)?;
            branch.blocked |= case.pending;
            self.verify_source_root_applicability(
                &mut branch,
                &case.roots,
                &arguments,
                &modes,
                span,
            )?;
            self.substitute_requirements(
                &mut branch,
                &case.requirements,
                &substitutions,
                &case.captures,
                &case.roots,
                &arguments,
                span,
            )?;
            // Check every retained destination before consuming or locking inputs.
            for (ordinal, poststate) in &case.mutable {
                if modes.get(*ordinal) != Some(&ParameterMode::InOut) {
                    return Err(error(
                        "universal mutable poststate names a nonmutable input",
                        span,
                    ));
                }
                let retained = substitutions
                    .get(*ordinal)
                    .copied()
                    .flatten()
                    .ok_or_else(|| {
                        error("universal mutable destination has no owning root", span)
                    })?;
                self.equal_lifetimes(&mut branch, retained, poststate.root, span)?;
                for (_, lifetime) in &poststate.leaves {
                    self.equal_lifetimes(&mut branch, retained, *lifetime, span)?;
                }
            }
            let (takes, mut call_loans) =
                self.prepare_call_arguments(&mut branch, &arguments, &modes, span)?;
            let mut control_values =
                self.replay_control_case(&mut branch, &case.control, &arguments, &modes, span)?;
            let mut owned = Vec::new();
            let mut output_values = Vec::new();
            for (ordinal, ty) in outputs.iter().enumerate() {
                if self.solver.control_parts(*ty, span)?.is_some() {
                    let value = control_values.remove(&ordinal).ok_or_else(|| {
                        error("joint control case omits an exact result envelope", span)
                    })?;
                    output_values.push(Some(value));
                    continue;
                }
                if relations.get(ordinal).and_then(Option::as_ref).is_some() {
                    output_values.push(None);
                } else if let Some((_, storage)) = case.outputs.iter().find(|(i, _)| *i == ordinal)
                {
                    let value = self.selected_layout(*ty, &storage.shape, 0, span)?;
                    owned.extend(self.leaves(&value, span)?.into_iter().map(|l| l.place));
                    output_values.push(Some(value));
                } else if self.solver.proves_copy(*ty, span)? {
                    output_values.push(Some(Value::scalar(Some(*ty))));
                } else {
                    return Err(error(
                        "universal joint case omits an owning result root",
                        span,
                    ));
                }
            }
            self.op(
                &mut branch,
                Op::CallBoundary {
                    callee: name.to_owned(),
                    takes,
                    results: owned,
                },
                span,
            )?;
            for (ordinal, storage) in &case.outputs {
                let value = output_values
                    .get_mut(*ordinal)
                    .and_then(Option::as_mut)
                    .ok_or_else(|| error("universal owning result ordinal is invalid", span))?;
                let lifetime = storage.root;
                for (_, term) in &storage.leaves {
                    self.equal_lifetimes(&mut branch, lifetime, *term, span)?;
                }
                self.set_lifetime(&mut branch, value, lifetime, span)?;
                self.register_slots(&mut branch, value, false, span)?;
            }
            for (ordinal, storage) in &case.mutable {
                let actual = call_loans
                    .get_mut(*ordinal)
                    .and_then(Option::as_mut)
                    .ok_or_else(|| {
                        error(
                            "universal mutable poststate lacks an exclusive call lock",
                            span,
                        )
                    })?;
                let lifetime = if case.pending {
                    Term::Pending
                } else {
                    substitutions[*ordinal]
                        .ok_or_else(|| error("universal mutable lifetime is absent", span))?
                };
                self.install_mutable_shape(&mut branch, actual, &storage.shape, lifetime, span)?;
            }
            let mut data_relations = Vec::with_capacity(relations.len());
            for (ordinal, relation) in relations.iter().enumerate() {
                data_relations.push(
                    if self.solver.control_parts(outputs[ordinal], span)?.is_some() {
                        None
                    } else {
                        relation.clone()
                    },
                );
            }
            let completed = self.finish_borrowed_call(
                branch,
                call_loans,
                output_values,
                (&data_relations, &modes),
                &case,
                span,
            )?;
            for mut branch in completed {
                for (value, mode) in arguments.iter().zip(&modes) {
                    if *mode != ParameterMode::Take {
                        self.temporary(&mut branch, value, span)?;
                    }
                }
                self.push_world(&mut results, branch, span)?;
            }
        }
        Ok(results)
    }
}

impl Lower<'_> {
    pub(super) fn copy_field_selections(target: &mut Value, fields: &[Value]) {
        fn copy(target: &mut Value, source: &Value) {
            target.selection = source.selection.clone();
            if let (Data::Leaf(target), Data::Leaf(source)) = (&mut target.data, &source.data) {
                target.pin = source.pin.clone();
                target.payload_chain = source.payload_chain.clone();
                target.grounded = source.grounded;
            }
            if let (Data::Record(targets), Data::Record(sources)) = (&mut target.data, &source.data)
            {
                for (target, source) in targets.iter_mut().zip(sources) {
                    copy(target, source);
                }
            }
        }
        if let Data::Record(targets) = &mut target.data {
            for (target, source) in targets.iter_mut().zip(fields) {
                copy(target, source);
            }
        }
    }
    fn metadata_lifetime(value: &mut Value, lifetime: Term) {
        value.root = if matches!(value.data, Data::Copy) {
            Lifetime::FunctionRoot.into()
        } else {
            lifetime
        };
        if let Data::Record(fields) = &mut value.data {
            for field in fields {
                Self::metadata_lifetime(field, lifetime);
            }
        }
    }
    pub(super) fn shared_match(
        &mut self,
        mut world: World,
        (operation, family, payload): (SharedMatchOperation, SharedHandleFamily, Ty),
        (success_body, failure_body): (&Block, &Block),
        depth: usize,
        span: Span,
    ) -> Result<Vec<World>, Diagnostic> {
        let receiver = self.pop(&mut world, span)?;
        let lifetime = self.owner_lifetime(&mut world, &receiver, span)?;
        if operation == SharedMatchOperation::Unwrap {
            self.require_owned(&world, &receiver, span)?;
        }
        let receiver = if operation == SharedMatchOperation::Unwrap {
            self.move_value(&mut world, receiver, span)?
        } else {
            self.read(&mut world, &receiver, AccessKind::Read, span)?;
            receiver
        };
        let mut failure = self.fork(&world, span)?;
        let mut success = Vec::new();
        if operation == SharedMatchOperation::Unwrap {
            // Failed unwrap keeps the identical token and its original provenance.
            failure.stack.push(self.clone_value(&receiver, span)?);
            let Data::Leaf(root) = &receiver.data else {
                return Err(error("shared unwrap lacks its exact scalar handle", span));
            };
            if !failure.dead && failure.cpu.source_root_frame_present() {
                let event = self.event(span)?;
                let node = self.cpu_source_node.as_ref().ok_or_else(|| {
                    error(
                        "shared unwrap failure lost its original constructor node",
                        span,
                    )
                })?;
                let source = failure
                    .cursor
                    .actual_mut(span)?
                    .symbolic_cpu_root_source(
                        node,
                        event,
                        o::CpuRootPrimitive::UnwrapFailure,
                        self.cpu_source_subordinal,
                        &mut self.budget,
                    )
                    .map_err(|cause| cursor_error(cause, span))?;
                self.cpu_source_subordinal =
                    self.cpu_source_subordinal.checked_add(1).ok_or_else(|| {
                        error("shared unwrap constructor port namespace exhausted", span)
                    })?;
                let frame = failure.cpu.source_frame.as_ref().ok_or_else(|| {
                    error("shared unwrap failure lost its original source frame", span)
                })?;
                failure
                    .cursor
                    .actual_mut(span)?
                    .symbolic_cpu_preserve_still_shared(
                        &source,
                        root.place,
                        frame,
                        &mut self.budget,
                    )
                    .map_err(|cause| cursor_error(cause, span))?;
            }
            let key = Self::payload_key(root, family);
            self.charge(world.payloads.iter().map(PayloadFact::count).sum(), span)?;
            let selected = world.payloads.iter().find(|fact| fact.key == key);
            let choices = if let Some(selected) = selected {
                vec![self.selected_layout(payload, &selected.shape, 0, span)?]
            } else {
                self.layouts(payload, false, 0, span)?
            };
            for mut value in choices {
                let mut branch = self.fork(&world, span)?;
                let takes = self
                    .leaves(&receiver, span)?
                    .into_iter()
                    .map(|l| l.place)
                    .collect();
                let results = self
                    .leaves(&value, span)?
                    .into_iter()
                    .map(|l| l.place)
                    .collect();
                let inputs = self.constructor_places(&branch, &receiver, span)?;
                self.op_event_with_constructor(
                    &mut branch,
                    Op::CallBoundary {
                        callee: "shared.unwrap.present".into(),
                        takes,
                        results,
                    },
                    Some((o::CpuRootPrimitive::UnwrapSuccess, &inputs, None)),
                    span,
                )?;
                self.set_lifetime(&mut branch, &mut value, lifetime, span)?;
                self.inherit_unwrapped_payload(&mut value, &receiver, family, span)?;
                self.register_slots(&mut branch, &value, false, span)?;
                branch.stack.push(value);
                self.push_world(&mut success, branch, span)?;
            }
        } else {
            let strong = if family == SharedHandleFamily::LocalWeak {
                Intrinsic::LocalShared
            } else {
                Intrinsic::AtomicShared
            };
            let ty = self.solver.intrinsic_application(strong, payload, span)?;
            let inputs = self.constructor_places(&world, &receiver, span)?;
            let mut value = self.allocate_constructor(
                &mut world,
                ty,
                o::CpuRootPrimitive::UpgradeSuccess,
                &inputs,
                &[&receiver],
                span,
            )?;
            self.set_lifetime(&mut world, &mut value, lifetime, span)?;
            self.inherit_payload_pin(&mut value, &receiver, span)?;
            world.stack.push(value);
            self.temporary(&mut world, &receiver, span)?;
            self.temporary(&mut failure, &receiver, span)?;
            self.push_world(&mut success, world, span)?;
        }
        let mut results = self.block(success_body, success, depth + 1)?;
        let otherwise = self.block(failure_body, vec![failure], depth + 1)?;
        self.append_worlds(&mut results, otherwise, span)?;
        Ok(results)
    }
    pub(super) fn match_variants(
        &mut self,
        mut world: World,
        ty: Ty,
        arms: &[(usize, Block)],
        depth: usize,
        span: Span,
    ) -> Result<Vec<World>, Diagnostic> {
        let variants = self
            .solver
            .symbolic_variants(ty, span)?
            .ok_or_else(|| error("match requires universal nominal variants", span))?;
        let receiver = self.pop(&mut world, span)?;
        let lifetime = self.owner_lifetime(&mut world, &receiver, span)?;
        let borrowed = {
            let cursor = world.cursor.actual(span)?;
            self.leaves(&receiver, span)?
                .iter()
                .any(|leaf| leaf.loan.is_some() || cursor.is_borrowed(leaf.place))
        };
        let receiver = if borrowed {
            receiver
        } else {
            self.move_value(&mut world, receiver, span)?
        };
        let selected = match receiver.selection.as_deref() {
            Some(Shape::Product {
                selection: Some(tag),
                fields,
            }) => Some((*tag, fields.clone())),
            _ => None,
        };
        let mut result = Vec::new();
        for (tag, body) in arms {
            let payload = variants
                .get(*tag)
                .copied()
                .ok_or_else(|| error("invalid symbolic match ordinal", span))?;
            if selected
                .as_ref()
                .is_some_and(|(selected, _)| selected != tag)
            {
                continue;
            }
            let choices = if let Some(payload) = payload {
                if let Some((_, fields)) = &selected {
                    let shape = fields
                        .first()
                        .ok_or_else(|| error("selected variant omitted its payload shape", span))?;
                    vec![Some(self.selected_layout(payload, shape, 0, span)?)]
                } else {
                    self.layouts(payload, false, 0, span)?
                        .into_iter()
                        .map(Some)
                        .collect()
                }
            } else {
                vec![None]
            };
            self.bound_cases(choices.len(), span)?;
            for mut value in choices {
                let mut branch = self.fork(&world, span)?;
                if borrowed {
                    self.read(&mut branch, &receiver, AccessKind::Read, span)?;
                    if let Some(value) = &mut value {
                        Self::metadata_lifetime(value, lifetime);
                        let leaves = self.leaves(&receiver, span)?;
                        if let Some(parent) = leaves.first() {
                            let mut pin = parent.pin.clone();
                            if let Some(pin) = &mut pin {
                                pin.path.push(LoanPathStep::RecordField(0));
                            }
                            let mut inherited = parent.inherited_origin.clone();
                            if let Some(origin) = &mut inherited {
                                origin.projection.push(LoanPathStep::RecordField(0));
                            }
                            self.project_leaves(
                                &mut branch,
                                value,
                                parent,
                                (None, pin, inherited),
                                &parent.payload_chain,
                                span,
                            )?;
                        }
                    }
                    self.temporary(&mut branch, &receiver, span)?;
                } else {
                    let takes = self
                        .leaves(&receiver, span)?
                        .into_iter()
                        .map(|l| l.place)
                        .collect();
                    let results = if let Some(value) = &value {
                        self.leaves(value, span)?
                            .into_iter()
                            .map(|l| l.place)
                            .collect()
                    } else {
                        Vec::new()
                    };
                    self.op(
                        &mut branch,
                        Op::CallBoundary {
                            callee: "variant.match".into(),
                            takes,
                            results,
                        },
                        span,
                    )?;
                    if let Some(value) = &mut value {
                        self.set_lifetime(&mut branch, value, lifetime, span)?;
                        self.register_slots(&mut branch, value, false, span)?;
                    }
                }
                if let Some(value) = value {
                    branch.stack.push(value);
                }
                let produced = self.block(body, vec![branch], depth + 1)?;
                self.append_worlds(&mut result, produced, span)?;
            }
        }
        Ok(result)
    }
}

impl Lower<'_> {
    fn needs_refinement(&mut self, value: &Value, span: Span) -> Result<bool, Diagnostic> {
        self.charge(1, span)?;
        match &value.data {
            Data::Record(fields) => {
                for field in fields {
                    if self.needs_refinement(field, span)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Data::Leaf(_) if value.selection.is_none() => match value.ty {
                Some(ty) => Ok(self.solver.symbolic_variants(ty, span)?.is_some()),
                None => Ok(false),
            },
            _ => Ok(false),
        }
    }
    fn refine_value(&mut self, value: &Value, span: Span) -> Result<Vec<Value>, Diagnostic> {
        if let Data::Record(fields) = &value.data {
            let alternatives = self.refine_arguments(fields, span)?;
            return alternatives
                .into_iter()
                .map(|fields| {
                    let mut result = self.clone_value(value, span)?;
                    result.data = Data::Record(fields);
                    Ok(result)
                })
                .collect();
        }
        if value.selection.is_none()
            && !matches!(value.data, Data::Copy)
            && let Some(ty) = value.ty
            && self.solver.symbolic_variants(ty, span)?.is_some()
        {
            let mut result = Vec::new();
            for selected in self.layouts(ty, false, 0, span)? {
                let mut refined = self.clone_value(value, span)?;
                refined.selection = selected.selection;
                result.push(refined);
            }
            return Ok(result);
        }
        Ok(vec![self.clone_value(value, span)?])
    }
    fn refine_arguments(
        &mut self,
        values: &[Value],
        span: Span,
    ) -> Result<Vec<Vec<Value>>, Diagnostic> {
        let mut products = vec![Vec::new()];
        for value in values {
            let choices = self.refine_value(value, span)?;
            let count = products
                .len()
                .checked_mul(choices.len())
                .ok_or_else(|| error("symbolic call alternative product overflow", span))?;
            self.bound_cases(count, span)?;
            self.charge(count.saturating_mul(value.count().saturating_add(1)), span)?;
            let mut next = Vec::new();
            for product in &products {
                for choice in &choices {
                    let mut selected = product
                        .iter()
                        .map(|v| self.clone_value(v, span))
                        .collect::<Result<Vec<_>, _>>()?;
                    selected.push(self.clone_value(choice, span)?);
                    next.push(selected);
                }
            }
            products = next;
        }
        Ok(products)
    }
    pub(super) fn same_bindings(left: &Value, right: &Value) -> bool {
        if !Self::source_same_logical_binding(left, right) {
            return false;
        }
        match (&left.data, &right.data) {
            (Data::Copy, Data::Copy) => left.ty == right.ty,
            (Data::Leaf(left), Data::Leaf(right)) => {
                left.place == right.place && left.loan == right.loan
            }
            (Data::Record(left), Data::Record(right)) => {
                left.len() == right.len()
                    && left
                        .iter()
                        .zip(right)
                        .all(|(left, right)| Self::same_bindings(left, right))
            }
            _ => false,
        }
    }
    pub(super) fn restore_locals(
        &mut self,
        world: &World,
        inherited: &BTreeMap<String, Value>,
        span: Span,
    ) -> Result<BTreeMap<String, Value>, Diagnostic> {
        let mut result = BTreeMap::new();
        for (name, value) in inherited {
            let current = world
                .locals
                .get(name)
                .filter(|current| Self::same_bindings(value, current))
                .unwrap_or(value);
            self.charge(current.count(), span)?;
            self.budget
                .charge_metadata(1, 0, name.len())
                .map_err(|e| cursor_error(e, span))?;
            result.insert(name.clone(), current.clone());
        }
        Ok(result)
    }
}

impl Lower<'_> {
    fn reserve_worlds(
        &mut self,
        worlds: &mut Vec<World>,
        additional: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let count = worlds.len().checked_add(additional).ok_or_else(|| {
            Diagnostic::new("O300", "symbolic world staging count overflow", span)
        })?;
        self.bound_cases(count, span)?;
        let bytes = additional
            .checked_mul(std::mem::size_of::<World>())
            .ok_or_else(|| Diagnostic::new("O300", "symbolic world staging byte overflow", span))?;
        self.budget
            .charge_metadata(additional.saturating_add(1), additional, bytes)
            .map_err(|e| cursor_error(e, span))?;
        worlds
            .try_reserve(additional)
            .map_err(|_| Diagnostic::new("O300", "symbolic world staging allocation failed", span))
    }
    pub(super) fn append_worlds(
        &mut self,
        worlds: &mut Vec<World>,
        incoming: Vec<World>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.reserve_worlds(worlds, incoming.len(), span)?;
        worlds.extend(incoming);
        Ok(())
    }
    pub(super) fn push_world(
        &mut self,
        worlds: &mut Vec<World>,
        incoming: World,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.reserve_worlds(worlds, 1, span)?;
        worlds.push(incoming);
        Ok(())
    }
}

impl Lower<'_> {
    fn storage_pending(value: &Value) -> bool {
        value.root == Term::Pending
            || match &value.data {
                Data::Record(fields) => fields.iter().any(Self::storage_pending),
                Data::Leaf(leaf) => !leaf.grounded,
                _ => false,
            }
    }
    fn substitute_storage(
        storage: &Storage,
        arguments: &[Option<Term>],
        captures: &[Term],
        span: Span,
    ) -> Result<Storage<Term>, Diagnostic> {
        Ok(Storage {
            shape: storage.shape.clone(),
            root: Self::substitute(storage.root, arguments, captures, span)?,
            leaves: storage
                .leaves
                .iter()
                .map(|(path, lifetime)| {
                    Ok((
                        path.clone(),
                        Self::substitute(*lifetime, arguments, captures, span)?,
                    ))
                })
                .collect::<Result<Vec<_>, Diagnostic>>()?,
        })
    }
    fn pending_storage(shape: Shape) -> Storage<Term> {
        fn paths(shape: &Shape, path: &mut Vec<usize>, output: &mut Vec<(Vec<usize>, Term)>) {
            match shape {
                Shape::Control { .. } => {}
                Shape::Copy => {}
                Shape::Owner => output.push((path.clone(), Term::Pending)),
                Shape::Product { fields, .. } => {
                    for (index, field) in fields.iter().enumerate() {
                        path.push(index);
                        paths(field, path, output);
                        path.pop();
                    }
                }
            }
        }
        let mut leaves = Vec::new();
        paths(&shape, &mut Vec::new(), &mut leaves);
        Storage {
            shape,
            root: Term::Pending,
            leaves,
        }
    }
    fn pending_call_cases(
        &mut self,
        index: usize,
        span: Span,
    ) -> Result<Vec<CallCase>, Diagnostic> {
        let input_count = self.jobs[index].inputs.len();
        let output_count = self.jobs[index].outputs.len();
        for ordinal in 0..input_count.saturating_add(output_count) {
            let ty = if ordinal < input_count {
                self.jobs[index].inputs[ordinal]
            } else {
                self.jobs[index].outputs[ordinal - input_count]
            };
            if self.solver.control_parts(ty, span)?.is_some() {
                // Wait for a real joint envelope equation. A provisional data
                // layout cannot stand in for a control packet or its captures.
                self.discarded_pending = true;
                return Ok(Vec::new());
            }
        }
        // Provisional equations carry unknown terms, never FunctionRoot defaults.
        // Every selected output/poststate alternative remains possible until closure.
        self.charge(
            self.jobs[index]
                .inputs
                .len()
                .saturating_add(self.jobs[index].outputs.len()),
            span,
        )?;
        let mut targets = Vec::new();
        for (ordinal, ty) in self.jobs[index].outputs.iter().copied().enumerate() {
            if self.jobs[index]
                .relations
                .get(ordinal)
                .and_then(Option::as_ref)
                .is_none()
            {
                targets.push((false, ordinal, ty));
            }
        }
        for (ordinal, ty) in self.jobs[index].inputs.iter().copied().enumerate() {
            if self.jobs[index].modes.get(ordinal) == Some(&ParameterMode::InOut) {
                targets.push((true, ordinal, ty));
            }
        }
        let mut cases = vec![CallCase {
            outputs: Vec::new(),
            mutable: Vec::new(),
            requirements: Vec::new(),
            roots: SourceRootSummary::default(),
            captures: Vec::new(),
            borrowed: Vec::new(),
            control: JointControlSummary::default(),
            pending: true,
        }];
        for (mutable, ordinal, ty) in targets {
            if self.solver.proves_copy(ty, span)? {
                continue;
            }
            let choices = self.layouts(ty, false, 0, span)?;
            let count = cases.len().checked_mul(choices.len()).ok_or_else(|| {
                Diagnostic::new("O300", "provisional joint case product overflow", span)
            })?;
            self.bound_cases(count, span)?;
            let cost = cases
                .iter()
                .map(|case| {
                    case.outputs
                        .iter()
                        .chain(&case.mutable)
                        .map(|(_, storage)| {
                            storage.shape.count()
                                + storage
                                    .leaves
                                    .iter()
                                    .map(|(path, _)| path.len() + 1)
                                    .sum::<usize>()
                                + 1
                        })
                        .sum::<usize>()
                        + 1
                })
                .sum::<usize>();
            self.charge(
                count.saturating_mul(
                    cost.saturating_add(choices.iter().map(Value::count).sum::<usize>()),
                ),
                span,
            )?;
            let mut next = Vec::new();
            for case in &cases {
                for choice in &choices {
                    let mut candidate = case.clone();
                    let storage = Self::pending_storage(Shape::of(choice));
                    if mutable {
                        candidate.mutable.push((ordinal, storage));
                    } else {
                        candidate.outputs.push((ordinal, storage));
                    }
                    next.push(candidate);
                }
            }
            cases = next;
        }
        Ok(cases)
    }
}

impl Lower<'_> {
    fn prepare_call_arguments(
        &mut self,
        world: &mut World,
        arguments: &[Value],
        modes: &[ParameterMode],
        span: Span,
    ) -> Result<(Vec<Place>, Vec<Option<Value>>), Diagnostic> {
        self.charge(arguments.iter().map(Value::count).sum(), span)?;
        let mut takes = Vec::new();
        let mut locks = Vec::new();
        for (value, mode) in arguments.iter().zip(modes) {
            if matches!(value.data, Data::Control(_)) {
                locks.push(None);
                continue;
            }
            if *mode == ParameterMode::Take {
                self.require_owned(world, value, span)?;
                let value = self.clone_value(value, span)?;
                let moved = self.move_value(world, value, span)?;
                takes.extend(
                    self.leaves(&moved, span)?
                        .into_iter()
                        .map(|leaf| leaf.place),
                );
                locks.push(None);
            } else if *mode != ParameterMode::Copy {
                locks.push(Some(self.borrow_value(
                    world,
                    value,
                    if *mode == ParameterMode::InOut {
                        LoanKind::Exclusive
                    } else {
                        LoanKind::Shared
                    },
                    self.region,
                    span,
                )?));
            } else {
                locks.push(None);
            }
        }
        Ok((takes, locks))
    }

    fn replay_control_case(
        &mut self,
        world: &mut World,
        summary: &JointControlSummary,
        arguments: &[Value],
        modes: &[ParameterMode],
        span: Span,
    ) -> Result<BTreeMap<usize, Value>, Diagnostic> {
        self.charge(
            summary.equations.len().saturating_add(summary.inputs.len()),
            span,
        )?;
        let mut bindings = BTreeMap::<ControlIdentity, Value>::new();
        let mut loans = Vec::new();
        for (ordinal, formal) in &summary.inputs {
            let argument = arguments
                .get(*ordinal)
                .ok_or_else(|| error("control summary names an absent call argument", span))?;
            let Data::Control(control) = &argument.data else {
                return Err(error(
                    "control summary cannot bind an ordinary data argument",
                    span,
                ));
            };
            let identity = control
                .identity
                .ok_or_else(|| error("control argument has no live affine identity", span))?;
            let value = if modes[*ordinal] == ParameterMode::Take {
                let value = self.clone_value(argument, span)?;
                self.move_value(world, value, span)?
            } else {
                let identity = world.cpu.borrow_control(identity, modes[*ordinal], span)?;
                let mut value = self.clone_value(argument, span)?;
                if let Data::Control(control) = &mut value.data {
                    control.identity = Some(identity);
                }
                value.named = false;
                loans.push(value.clone());
                value
            };
            bindings.insert(*formal, value);
        }
        for equation in &summary.equations {
            match equation {
                control::ControlEquation::Input { .. } => {}
                control::ControlEquation::Move { input, output } => {
                    let value = bindings.get(input).ok_or_else(|| {
                        error("control move summary lost its original whole packet", span)
                    })?;
                    let value = self.clone_value(value, span)?;
                    let value = self.move_value(world, value, span)?;
                    bindings.insert(*output, value);
                }
                control::ControlEquation::Borrow {
                    input,
                    output,
                    mode,
                } => {
                    let value = bindings.get(input).ok_or_else(|| {
                        error("control loan summary lost its original envelope", span)
                    })?;
                    let mut value = self.clone_value(value, span)?;
                    let Data::Control(control) = &mut value.data else {
                        return Err(error("control loan summary contains a data value", span));
                    };
                    let identity = control.identity.ok_or_else(|| {
                        error("control loan summary has no source identity", span)
                    })?;
                    control.identity = Some(world.cpu.borrow_control(identity, *mode, span)?);
                    value.named = false;
                    bindings.insert(*output, value);
                }
                control::ControlEquation::Drop { input, .. } => {
                    let value = bindings.get(input).ok_or_else(|| {
                        error("control cleanup summary lost its original packet", span)
                    })?;
                    let value = self.clone_value(value, span)?;
                    self.retire(world, &value, false, span)?;
                }
                control::ControlEquation::EnvelopeEqual { .. }
                | control::ControlEquation::RetireJob { .. }
                | control::ControlEquation::ScopeEnter { .. }
                | control::ControlEquation::ScopeExit { .. }
                | control::ControlEquation::Spawn { .. }
                | control::ControlEquation::Join { .. }
                | control::ControlEquation::ImportCaptures { .. }
                | control::ControlEquation::Unpack { .. }
                | control::ControlEquation::Channel { .. }
                | control::ControlEquation::TaskPacket { .. } => {
                    return Err(error(
                        "universal CPU callee requires joint pending-pack capture/result replay",
                        span,
                    ));
                }
                #[cfg(test)]
                control::ControlEquation::ImportResults { .. }
                | control::ControlEquation::MaterializeDeclaredControl { .. } => {
                    return Err(error(
                        "universal CPU callee requires joint pending-pack capture/result replay",
                        span,
                    ));
                }
            }
        }
        let mut outputs = BTreeMap::new();
        for output in &summary.outputs {
            let value = bindings.get(&output.identity).ok_or_else(|| {
                error(
                    "joint control result lost its original input envelope",
                    span,
                )
            })?;
            let value = self.clone_value(value, span)?;
            if let Some(sort) = value.ty {
                self.solver.unify_type(sort, output.sort, span)?;
            }
            outputs.insert(output.output_ordinal, value);
        }
        for loan in loans {
            let returned = outputs.values().any(|value| value.data == loan.data);
            if !returned {
                self.retire(world, &loan, true, span)?;
            }
        }
        Ok(outputs)
    }
}

impl Lower<'_> {
    fn safety_cost(safety: &Safety) -> usize {
        1 + safety.requirements.len()
            + safety.roots.count()
            + safety
                .entries
                .iter()
                .map(|(_, shape)| shape.count() + 1)
                .sum::<usize>()
    }
    fn coordinate_cases(&mut self, cases: Vec<Case>, span: Span) -> Result<Vec<Case>, Diagnostic> {
        let mut unique = Vec::new();
        for mut case in cases {
            case.requirements.clear();
            self.charge(
                case.count().saturating_mul(unique.len().saturating_add(1)),
                span,
            )?;
            if !unique.contains(&case) {
                self.bound_cases(unique.len().saturating_add(1), span)?;
                unique.push(case);
            }
        }
        Ok(unique)
    }
    fn same_case_coordinates(
        &mut self,
        index: usize,
        cases: &[Case],
        span: Span,
    ) -> Result<bool, Diagnostic> {
        self.charge(
            cases
                .iter()
                .map(Case::count)
                .sum::<usize>()
                .saturating_mul(self.jobs[index].cases.len().saturating_add(1)),
            span,
        )?;
        Ok(cases.len() == self.jobs[index].cases.len()
            && cases.iter().all(|case| {
                self.jobs[index].cases.iter().any(|other| {
                    case.entries == other.entries
                        && case.outputs == other.outputs
                        && case.mutable == other.mutable
                        && case.borrowed == other.borrowed
                        && case.control == other.control
                        && case.roots == other.roots
                })
            }))
    }
    fn normalized_safety(
        &mut self,
        safety: Vec<Safety>,
        span: Span,
    ) -> Result<Vec<Safety>, Diagnostic> {
        let mut normalized: Vec<Safety> = Vec::new();
        for envelope in safety {
            self.charge(
                Self::safety_cost(&envelope).saturating_mul(normalized.len().saturating_add(1)),
                span,
            )?;
            if let Some(existing) = normalized.iter_mut().find(|existing| {
                existing.entries == envelope.entries
                    && existing.roots.same_applicability_case(&envelope.roots)
            }) {
                let count = existing
                    .requirements
                    .len()
                    .saturating_add(envelope.requirements.len());
                self.charge(count.saturating_mul(count.saturating_add(1)), span)?;
                existing.requirements.extend(envelope.requirements);
                existing.requirements.sort();
                existing.requirements.dedup();
                if existing.roots.kernel.is_none() {
                    for relation in envelope.roots.relations {
                        if !existing.roots.relations.contains(&relation) {
                            self.reserve_nodes(
                                &mut existing.roots.relations,
                                1,
                                relation.units,
                                span,
                            )?;
                            existing.roots.relations.push(relation);
                        }
                    }
                }
            } else {
                self.bound_cases(normalized.len().saturating_add(1), span)?;
                normalized.push(envelope);
            }
        }
        Ok(normalized)
    }
    fn merge_job_safety(
        &mut self,
        index: usize,
        incoming: Vec<Safety>,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        let old = std::mem::take(&mut self.jobs[index].safety);
        self.charge(old.iter().map(Self::safety_cost).sum::<usize>(), span)?;
        let mut combined = old.clone();
        self.charge(incoming.iter().map(Self::safety_cost).sum(), span)?;
        combined.extend(incoming);
        let combined = self.normalized_safety(combined, span)?;
        self.charge(
            combined
                .iter()
                .map(Self::safety_cost)
                .sum::<usize>()
                .saturating_mul(old.len().saturating_add(1)),
            span,
        )?;
        let changed =
            old.len() != combined.len() || combined.iter().any(|entry| !old.contains(entry));
        self.jobs[index].safety = combined;
        Ok(changed)
    }
}

struct BorrowedContinuation {
    world: World,
    locks: Vec<Option<Value>>,
    outputs: Vec<Option<Value>>,
}

impl Lower<'_> {
    pub(super) fn payload_key(leaf: &Leaf, family: SharedHandleFamily) -> PayloadKey {
        let mut key = leaf.pin.clone().unwrap_or_else(|| PayloadKey {
            root: leaf.place,
            birth: 0,
            path: Vec::new(),
        });
        key.path.push(LoanPathStep::SharedPayload { family });
        key
    }

    pub(super) fn reserve_nodes<T>(
        &mut self,
        values: &mut Vec<T>,
        additional: usize,
        units: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.charge(units, span)?;
        let bytes = additional
            .checked_mul(std::mem::size_of::<T>())
            .ok_or_else(|| {
                Diagnostic::new("O300", "symbolic metadata staging byte overflow", span)
            })?;
        self.budget
            .charge_metadata(1, additional, bytes)
            .map_err(|e| cursor_error(e, span))?;
        values.try_reserve(additional).map_err(|_| {
            Diagnostic::new("O300", "symbolic metadata staging allocation failed", span)
        })
    }

    fn capture_borrowed(
        &mut self,
        world: &World,
        ordinal: usize,
        value: &Value,
        relation: &crate::ast::ResultLoan,
        span: Span,
    ) -> Result<BorrowedSelection, Diagnostic> {
        fn leaves<'a>(
            value: &'a Value,
            path: &mut Vec<usize>,
            output: &mut Vec<(Vec<usize>, &'a Leaf)>,
        ) {
            match &value.data {
                Data::Control(_) => {}
                Data::Copy => {}
                Data::Leaf(leaf) => output.push((path.clone(), leaf)),
                Data::Record(fields) => {
                    for (index, field) in fields.iter().enumerate() {
                        path.push(index);
                        leaves(field, path, output);
                        path.pop();
                    }
                }
            }
        }
        self.charge(
            value
                .count()
                .saturating_add(world.payloads.iter().map(PayloadFact::count).sum::<usize>()),
            span,
        )?;
        let input = world
            .inputs
            .get(relation.input)
            .ok_or_else(|| error("borrowed selection names an absent original input", span))?;
        self.charge(input.count(), span)?;
        let mut coordinates = Vec::new();
        self.reserve_nodes(&mut coordinates, value.count(), value.count(), span)?;
        leaves(value, &mut Vec::new(), &mut coordinates);
        let mut selected = BorrowedSelection {
            ordinal,
            input: relation.input,
            path: relation.path.clone(),
            permission: if relation.mode == ParameterMode::InOut {
                LoanKind::Exclusive
            } else {
                LoanKind::Shared
            },
            input_shape: Shape::of(input),
            shape: Shape::of(value),
            leaves: Vec::new(),
            payloads: Vec::new(),
        };
        self.reserve_nodes(&mut selected.leaves, coordinates.len(), value.count(), span)?;
        for (relative, leaf) in coordinates {
            let (input_ordinal, path, permission) = if let Some(origin) = &leaf.origin {
                (origin.input, origin.path.clone(), origin.permission)
            } else if leaf.inherited_origin.is_some() {
                let mut path = relation.path.clone();
                path.extend(relative.iter().copied().map(LoanPathStep::RecordField));
                let (declared, _) = Self::source_leaf_coordinate(input, &path, span)?;
                let permission = declared
                    .origin
                    .as_ref()
                    .ok_or_else(|| {
                        error(
                            "inherited borrowed equation lost its ordinary input permission",
                            span,
                        )
                    })?
                    .permission;
                (relation.input, path, permission)
            } else {
                return Err(error(
                    "borrowed selection lost its exact original input or inherited root equation",
                    span,
                ));
            };
            selected.leaves.push(BorrowedLeaf {
                relative,
                input: input_ordinal,
                path,
                permission,
                inherited_origin: leaf.inherited_origin.clone(),
            });
            for link in &leaf.payload_chain {
                let fact = world
                    .payloads
                    .iter()
                    .find(|fact| fact.key == link.key)
                    .ok_or_else(|| {
                        error("borrowed payload chain has no selected root shape", span)
                    })?;
                self.charge(
                    link.count()
                        .saturating_add(fact.count())
                        .saturating_mul(selected.payloads.len().saturating_add(1)),
                    span,
                )?;
                if let Some((_, shape)) = selected
                    .payloads
                    .iter()
                    .find(|(path, _)| *path == link.path)
                {
                    if *shape != fact.shape {
                        return Err(error(
                            "one borrowed joint case has conflicting payload selections",
                            span,
                        ));
                    }
                } else {
                    self.reserve_nodes(
                        &mut selected.payloads,
                        1,
                        fact.count().saturating_add(link.count()),
                        span,
                    )?;
                    selected
                        .payloads
                        .push((link.path.clone(), fact.shape.clone()));
                }
            }
        }
        Ok(selected)
    }

    fn project_payload_worlds(
        &mut self,
        world: World,
        receiver: &Value,
        ty: Ty,
        family: SharedHandleFamily,
        selected: Option<&Shape>,
        span: Span,
    ) -> Result<Vec<(World, Value)>, Diagnostic> {
        self.solver.prove_payload_access(ty, span)?;
        if self.solver.proves_copy(ty, span)? {
            let mut world = world;
            let value = self.project_payload(&mut world, receiver, ty, family, span)?;
            return Ok(vec![(world, value)]);
        }
        self.charge(receiver.count(), span)?;
        let Data::Leaf(root) = &receiver.data else {
            return Err(error(
                "payload projection requires one actual shared pin",
                span,
            ));
        };
        self.charge(root.pin.as_ref().map_or(1, PayloadKey::count), span)?;
        let key = Self::payload_key(root, family);
        self.charge(world.payloads.iter().map(PayloadFact::count).sum(), span)?;
        let existing = world.payloads.iter().find(|fact| fact.key == key);
        if let (Some(existing), Some(selected)) = (existing, selected)
            && existing.shape != *selected
        {
            self.record_discarded_safety(&world, span)?;
            return Ok(Vec::new());
        }
        let shapes = if let Some(selected) = selected {
            self.charge(selected.count(), span)?;
            vec![selected.clone()]
        } else if let Some(existing) = existing {
            self.charge(existing.shape.count(), span)?;
            vec![existing.shape.clone()]
        } else {
            self.layouts(ty, false, 0, span)?
                .iter()
                .map(Shape::of)
                .collect()
        };
        self.bound_cases(shapes.len(), span)?;
        let mut result = Vec::new();
        self.reserve_nodes(
            &mut result,
            shapes.len(),
            shapes.iter().map(Shape::count).sum(),
            span,
        )?;
        for shape in shapes {
            let mut branch = self.fork(&world, span)?;
            if existing.is_none() {
                self.reserve_nodes(
                    &mut branch.payloads,
                    1,
                    key.count().saturating_add(shape.count()),
                    span,
                )?;
                branch.payloads.push(PayloadFact {
                    key: key.clone(),
                    shape,
                });
            }
            let value = self.project_payload(&mut branch, receiver, ty, family, span)?;
            result.push((branch, value));
        }
        Ok(result)
    }

    pub(super) fn payload_worlds(
        &mut self,
        mut world: World,
        ty: Ty,
        family: SharedHandleFamily,
        span: Span,
    ) -> Result<Vec<World>, Diagnostic> {
        let receiver = self.pop(&mut world, span)?;
        let projections = self.project_payload_worlds(world, &receiver, ty, family, None, span)?;
        let mut result = Vec::new();
        for (mut world, value) in projections {
            self.temporary(&mut world, &receiver, span)?;
            world.stack.push(value);
            self.push_world(&mut result, world, span)?;
        }
        Ok(result)
    }

    fn selected_path_worlds(
        &mut self,
        world: World,
        receiver: Value,
        path: &[LoanPathStep],
        kind: LoanKind,
        selected: Option<&BorrowedSelection>,
        span: Span,
    ) -> Result<Vec<(World, Value)>, Diagnostic> {
        let mut projections = vec![(world, receiver)];
        for (index, step) in path.iter().enumerate() {
            let mut next = Vec::new();
            for (mut world, receiver) in projections {
                let choices = match *step {
                    LoanPathStep::RecordField(field) => {
                        let value = self.field(&receiver, field, span)?;
                        let value =
                            self.borrow_value(&mut world, &value, kind, self.region, span)?;
                        vec![(world, value)]
                    }
                    LoanPathStep::SharedPayload { family } => {
                        let handle = receiver.ty.ok_or_else(|| {
                            error("borrowed path lost its shared type identity", span)
                        })?;
                        let payload = self.solver.shared_payload_type(handle, family, span)?;
                        let shape = selected.and_then(|selected| {
                            selected
                                .payloads
                                .iter()
                                .find(|(prefix, _)| prefix.as_slice() == &path[..=index])
                                .map(|(_, shape)| shape)
                        });
                        if selected.is_some()
                            && shape.is_none()
                            && !self.solver.proves_copy(payload, span)?
                        {
                            return Err(error(
                                "joint borrowed selection omits a payload-chain root",
                                span,
                            ));
                        }
                        self.project_payload_worlds(world, &receiver, payload, family, shape, span)?
                    }
                };
                self.bound_cases(
                    next.len().checked_add(choices.len()).ok_or_else(|| {
                        Diagnostic::new("O300", "borrowed projection case count overflow", span)
                    })?,
                    span,
                )?;
                self.reserve_nodes(&mut next, choices.len(), choices.len(), span)?;
                for (mut world, value) in choices {
                    self.temporary(&mut world, &receiver, span)?;
                    next.push((world, value));
                }
            }
            projections = next;
        }
        Ok(projections)
    }

    fn finish_borrowed_call(
        &mut self,
        world: World,
        locks: Vec<Option<Value>>,
        outputs: Vec<Option<Value>>,
        (relations, modes): (&[Option<crate::ast::ResultLoan>], &[ParameterMode]),
        case: &CallCase,
        span: Span,
    ) -> Result<Vec<World>, Diagnostic> {
        if !case.pending && case.borrowed.len() != relations.iter().flatten().count() {
            return Err(error(
                "joint generic case has an incomplete borrowed-result inventory",
                span,
            ));
        }
        let mut candidates = vec![BorrowedContinuation {
            world,
            locks,
            outputs,
        }];
        for (ordinal, relation) in relations.iter().enumerate() {
            let Some(relation) = relation else {
                continue;
            };
            let selected = case
                .borrowed
                .iter()
                .find(|selected| selected.ordinal == ordinal);
            if !case.pending && selected.is_none() {
                return Err(error(
                    "joint generic case omits a borrowed output ordinal",
                    span,
                ));
            }
            if let Some(selected) = selected {
                self.validate_borrowed_descriptor(selected, modes, span)?;
                let permission = if relation.mode == ParameterMode::InOut {
                    LoanKind::Exclusive
                } else {
                    LoanKind::Shared
                };
                if selected.input != relation.input
                    || selected.path != relation.path
                    || selected.permission != permission
                {
                    return Err(error(
                        "joint borrowed selection differs from its exact result-loan contract",
                        span,
                    ));
                }
            }
            let mut next = Vec::new();
            for candidate in candidates {
                let argument = candidate
                    .locks
                    .get(relation.input)
                    .and_then(Option::as_ref)
                    .ok_or_else(|| {
                        error(
                            "returned symbolic input lacks an actual call-wide lock",
                            span,
                        )
                    })?;
                if selected.is_some_and(|selected| selected.input_shape != Shape::of(argument)) {
                    return Err(error(
                        "joint borrowed root differs from the same selected input poststate",
                        span,
                    ));
                }
                let mut receiver = self.clone_value(argument, span)?;
                receiver.named = true;
                let kind = if relation.mode == ParameterMode::InOut {
                    LoanKind::Exclusive
                } else {
                    LoanKind::Shared
                };
                let mut projections = self
                    .selected_path_worlds(
                        candidate.world,
                        receiver,
                        &relation.path,
                        kind,
                        selected,
                        span,
                    )?
                    .into_iter()
                    .peekable();
                let mut locks = candidate.locks;
                let mut outputs = candidate.outputs;
                while let Some((mut world, projected)) = projections.next() {
                    if selected.is_some_and(|selected| selected.shape != Shape::of(&projected)) {
                        return Err(error(
                            "joint borrowed result differs from its selected payload chain",
                            span,
                        ));
                    }
                    if let Some(selected) = selected {
                        self.validate_borrowed_inventory(selected, &projected, span)?;
                    }
                    let mut value =
                        self.borrow_value(&mut world, &projected, kind, self.region, span)?;
                    if case.pending {
                        Self::unground_borrowed(&mut value);
                    }
                    self.temporary(&mut world, &projected, span)?;
                    let (next_locks, mut next_outputs) = if projections.peek().is_none() {
                        (std::mem::take(&mut locks), std::mem::take(&mut outputs))
                    } else {
                        self.charge(
                            locks
                                .iter()
                                .chain(&outputs)
                                .flatten()
                                .map(Value::count)
                                .sum(),
                            span,
                        )?;
                        (locks.clone(), outputs.clone())
                    };
                    next_outputs[ordinal] = Some(value);
                    self.bound_cases(next.len().saturating_add(1), span)?;
                    self.reserve_nodes(&mut next, 1, 1, span)?;
                    next.push(BorrowedContinuation {
                        world,
                        locks: next_locks,
                        outputs: next_outputs,
                    });
                }
            }
            candidates = next;
        }
        let mut result = Vec::new();
        for mut candidate in candidates {
            for value in candidate.locks.iter().rev().flatten() {
                self.retire(&mut candidate.world, value, true, span)?;
            }
            for value in candidate.outputs {
                candidate.world.stack.push(
                    value.ok_or_else(|| {
                        error("joint generic result inventory is incomplete", span)
                    })?,
                );
            }
            self.push_world(&mut result, candidate.world, span)?;
        }
        Ok(result)
    }
}

impl Lower<'_> {
    fn inherit_unwrapped_payload(
        &mut self,
        target: &mut Value,
        source: &Value,
        family: SharedHandleFamily,
        span: Span,
    ) -> Result<(), Diagnostic> {
        fn assign(value: &mut Value, pin: &mut PayloadKey, grounded: bool) {
            match &mut value.data {
                Data::Control(_) => {}
                Data::Copy => {}
                Data::Leaf(leaf) => {
                    leaf.pin = Some(pin.clone());
                    leaf.grounded &= grounded;
                }
                Data::Record(fields) => {
                    for (index, field) in fields.iter_mut().enumerate() {
                        pin.path.push(LoanPathStep::RecordField(index));
                        assign(field, pin, grounded);
                        pin.path.pop();
                    }
                }
            }
        }
        self.charge(target.count().saturating_add(source.count()), span)?;
        let Data::Leaf(root) = &source.data else {
            return Err(error("shared unwrap lacks its exact scalar handle", span));
        };
        assign(target, &mut Self::payload_key(root, family), root.grounded);
        Ok(())
    }
    pub(super) fn inherit_payload_pin(
        &mut self,
        target: &mut Value,
        source: &Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.charge(source.count(), span)?;
        if let (Data::Leaf(target), Data::Leaf(source)) = (&mut target.data, &source.data) {
            target.pin = source.pin.clone();
            target.grounded &= source.grounded;
            Ok(())
        } else {
            Err(error(
                "shared count transition lacks its exact scalar handle",
                span,
            ))
        }
    }
    pub(super) fn remember_new_payload(
        &mut self,
        world: &mut World,
        target: &Value,
        payload: &Value,
        family: SharedHandleFamily,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let Data::Leaf(root) = &target.data else {
            return Err(error(
                "new shared payload lacks an actual strong token",
                span,
            ));
        };
        self.charge(target.count().saturating_add(payload.count()), span)?;
        let key = Self::payload_key(root, family);
        let shape = Shape::of(payload);
        self.reserve_nodes(
            &mut world.payloads,
            1,
            key.count().saturating_add(shape.count()),
            span,
        )?;
        world.payloads.push(PayloadFact { key, shape });
        Ok(())
    }
    fn unground_borrowed(value: &mut Value) {
        match &mut value.data {
            Data::Control(_) => {}
            Data::Copy => {}
            Data::Leaf(leaf) => leaf.grounded = false,
            Data::Record(fields) => {
                for field in fields {
                    Self::unground_borrowed(field);
                }
            }
        }
    }
    fn validate_borrowed_descriptor(
        &mut self,
        selected: &BorrowedSelection,
        modes: &[ParameterMode],
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.charge(selected.count(), span)?;
        let permission = match modes.get(selected.input) {
            Some(ParameterMode::In) => LoanKind::Shared,
            Some(ParameterMode::InOut) => LoanKind::Exclusive,
            _ => {
                return Err(error(
                    "borrowed selection names a nonborrowed original input",
                    span,
                ));
            }
        };
        for leaf in &selected.leaves {
            let count = selected
                .path
                .len()
                .checked_add(leaf.relative.len())
                .ok_or_else(|| {
                    Diagnostic::new("O300", "borrowed origin path count overflow", span)
                })?;
            if leaf.input != selected.input
                || leaf.permission != permission
                || leaf.path.len() != count
                || !leaf.path.starts_with(&selected.path)
                || leaf.path[selected.path.len()..]
                    .iter()
                    .zip(&leaf.relative)
                    .any(|(step, index)| *step != LoanPathStep::RecordField(*index))
            {
                return Err(error(
                    "joint borrowed leaf differs from its exact original Origin",
                    span,
                ));
            }
        }
        Ok(())
    }
    fn validate_borrowed_inventory(
        &mut self,
        selected: &BorrowedSelection,
        value: &Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        fn matches(
            value: &Value,
            selected: &[BorrowedLeaf],
            path: &mut Vec<usize>,
            count: &mut usize,
        ) -> bool {
            match &value.data {
                Data::Control(_) => false,
                Data::Copy => true,
                Data::Leaf(_) => {
                    *count += 1;
                    selected
                        .iter()
                        .filter(|leaf| leaf.relative == *path)
                        .count()
                        == 1
                }
                Data::Record(fields) => fields.iter().enumerate().all(|(index, field)| {
                    path.push(index);
                    let same = matches(field, selected, path, count);
                    path.pop();
                    same
                }),
            }
        }
        self.charge(
            value
                .count()
                .saturating_mul(selected.count().saturating_add(1)),
            span,
        )?;
        let mut count = 0;
        if !matches(value, &selected.leaves, &mut Vec::new(), &mut count)
            || count != selected.leaves.len()
        {
            return Err(error(
                "joint borrowed selection omits or duplicates an exact permission coordinate",
                span,
            ));
        }
        Ok(())
    }
}

impl Lower<'_> {
    fn record_discarded_safety(&mut self, world: &World, span: Span) -> Result<(), Diagnostic> {
        // A shape-incompatible normal row does not erase operations already
        // reached before the call, nor their trap/nonreturn applicability.
        self.discarded_pending |= world.blocked
            || world.pending_write
            || !world
                .cursor
                .actual(span)?
                .symbolic_requirements_resolved(&mut self.budget)
                .map_err(|e| cursor_error(e, span))?;
        let envelope = Safety {
            entries: self.entry_selections(world, span)?,
            requirements: self.requirements(world, span)?,
            roots: self.export_source_roots(world, span)?,
        };
        self.charge(
            Self::safety_cost(&envelope)
                .saturating_mul(self.discarded_safety.len().saturating_add(1)),
            span,
        )?;
        if let Some(index) = self.discarded_safety.iter().position(|existing| {
            existing.entries == envelope.entries
                && existing.roots.same_applicability_case(&envelope.roots)
        }) {
            let count = self.discarded_safety[index]
                .requirements
                .len()
                .checked_add(envelope.requirements.len())
                .ok_or_else(|| {
                    Diagnostic::new("O300", "discarded-path applicability count overflow", span)
                })?;
            self.charge(count.saturating_mul(count.saturating_add(1)), span)?;
            self.discarded_safety[index]
                .requirements
                .try_reserve(envelope.requirements.len())
                .map_err(|_| {
                    Diagnostic::new(
                        "O300",
                        "discarded-path applicability allocation failed",
                        span,
                    )
                })?;
            self.discarded_safety[index]
                .requirements
                .extend(envelope.requirements);
            self.discarded_safety[index].requirements.sort();
            self.discarded_safety[index].requirements.dedup();
            if self.discarded_safety[index].roots.kernel.is_none() {
                for relation in envelope.roots.relations {
                    if !self.discarded_safety[index]
                        .roots
                        .relations
                        .contains(&relation)
                    {
                        self.charge(relation.units, span)?;
                        self.discarded_safety[index].roots.relations.push(relation);
                    }
                }
            }
        } else {
            self.bound_cases(self.discarded_safety.len().saturating_add(1), span)?;
            self.discarded_safety.try_reserve(1).map_err(|_| {
                Diagnostic::new("O300", "discarded-path safety allocation failed", span)
            })?;
            self.discarded_safety.push(envelope);
        }
        Ok(())
    }
}

impl Lower<'_> {
    pub(super) fn reconcile_loop_payloads(
        &mut self,
        exit: &mut World,
        baseline: &World,
        body: &World,
        renewed: &mut BTreeSet<Place>,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        fn changed(
            left: &Value,
            right: &Value,
            places: &mut BTreeMap<Place, Vec<(PayloadKey, PayloadKey)>>,
        ) {
            match (&left.data, &right.data) {
                (Data::Leaf(left), Data::Leaf(right))
                    if left.place == right.place && left.pin != right.pin =>
                {
                    let pin = |leaf: &Leaf| {
                        leaf.pin.clone().unwrap_or_else(|| PayloadKey {
                            root: leaf.place,
                            birth: 0,
                            path: Vec::new(),
                        })
                    };
                    places
                        .entry(left.place)
                        .or_default()
                        .push((pin(left), pin(right)));
                }
                (Data::Record(left), Data::Record(right)) => {
                    for (left, right) in left.iter().zip(right) {
                        changed(left, right, places);
                    }
                }
                _ => {}
            }
        }
        fn rebind(value: &mut Value, place: Place, pin: &PayloadKey) {
            match &mut value.data {
                Data::Leaf(leaf) if leaf.place == place => leaf.pin = Some(pin.clone()),
                Data::Record(fields) => {
                    for field in fields {
                        rebind(field, place, pin);
                    }
                }
                _ => {}
            }
        }
        fn current_pin(value: &Value, place: Place) -> Option<PayloadKey> {
            match &value.data {
                Data::Leaf(leaf) if leaf.place == place => leaf.pin.clone(),
                Data::Record(fields) => fields.iter().find_map(|field| current_pin(field, place)),
                _ => None,
            }
        }
        fn suffix<'a>(key: &'a PayloadKey, pin: &PayloadKey) -> Option<&'a [LoanPathStep]> {
            (key.root == pin.root && key.birth == pin.birth)
                .then(|| key.path.strip_prefix(pin.path.as_slice()))
                .flatten()
        }
        fn has_fact(world: &World, pin: &PayloadKey, path: &[LoanPathStep], shape: &Shape) -> bool {
            world
                .payloads
                .iter()
                .any(|fact| suffix(&fact.key, pin) == Some(path) && fact.shape == *shape)
        }
        let cost = baseline
            .stack
            .iter()
            .chain(baseline.locals.values())
            .chain(&baseline.inputs)
            .chain(body.stack.iter())
            .chain(body.locals.values())
            .chain(&body.inputs)
            .map(Value::count)
            .fold(0usize, usize::saturating_add);
        self.charge(cost, span)?;
        let mut places = BTreeMap::new();
        for (left, right) in baseline.stack.iter().zip(&body.stack) {
            changed(left, right, &mut places);
        }
        for (name, left) in &baseline.locals {
            if let Some(right) = body.locals.get(name) {
                changed(left, right, &mut places);
            }
        }
        for (left, right) in baseline.inputs.iter().zip(&body.inputs) {
            changed(left, right, &mut places);
        }
        let mut changed = false;
        for (place, pairs) in places {
            let fresh = renewed.insert(place);
            let pin = if fresh {
                changed = true;
                self.event(span)?;
                PayloadKey {
                    root: place,
                    birth: self.next_event,
                    path: Vec::new(),
                }
            } else {
                exit.stack
                    .iter()
                    .chain(exit.locals.values())
                    .chain(&exit.inputs)
                    .find_map(|value| current_pin(value, place))
                    .ok_or_else(|| error("renewed loop owner lost its header pin", span))?
            };
            self.charge(
                baseline
                    .payloads
                    .iter()
                    .chain(&body.payloads)
                    .chain(&exit.payloads)
                    .map(PayloadFact::count)
                    .fold(1usize, usize::saturating_add)
                    .saturating_mul(baseline.payloads.len().saturating_add(1))
                    .saturating_mul(pairs.len().saturating_add(1)),
                span,
            )?;
            // Preserve only facts shared by entry and every replacement at
            // this place. Losing a fact restores the conservative layout union.
            let mut common = Vec::new();
            for fact in &baseline.payloads {
                let Some(path) = suffix(&fact.key, &pairs[0].0) else {
                    continue;
                };
                if !pairs.iter().all(|(left, right)| {
                    has_fact(baseline, left, path, &fact.shape)
                        && has_fact(body, right, path, &fact.shape)
                }) {
                    continue;
                }
                let mut key = pin.clone();
                self.reserve_nodes(&mut key.path, path.len(), path.len(), span)?;
                key.path.extend_from_slice(path);
                self.reserve_nodes(
                    &mut common,
                    1,
                    key.count().saturating_add(fact.shape.count()),
                    span,
                )?;
                common.push(PayloadFact {
                    key,
                    shape: fact.shape.clone(),
                });
            }
            if fresh {
                self.reserve_nodes(
                    &mut exit.payloads,
                    common.len(),
                    common.iter().map(PayloadFact::count).sum(),
                    span,
                )?;
                exit.payloads.extend(common);
            } else {
                let before = exit.payloads.len();
                exit.payloads
                    .retain(|fact| suffix(&fact.key, &pin).is_none() || common.contains(fact));
                changed |= before != exit.payloads.len();
            }
            self.charge(
                exit.stack
                    .iter()
                    .chain(exit.locals.values())
                    .chain(&exit.inputs)
                    .map(Value::count)
                    .fold(1usize, usize::saturating_add),
                span,
            )?;
            for value in exit
                .stack
                .iter_mut()
                .chain(exit.locals.values_mut())
                .chain(&mut exit.inputs)
            {
                rebind(value, place, &pin);
            }
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summarize(text: &str) -> Job {
        try_summarize(text).unwrap()
    }

    fn try_summarize(text: &str) -> Result<Job, Diagnostic> {
        let limits = Limits::default();
        let source = crate::parser::parse_source(
            &crate::lexer::lex(text, &limits).unwrap(),
            &limits,
            crate::check::LanguageProfile::SharedOwnershipExperiment0,
        )
        .unwrap();
        let context = TypeContext::validate(&source.types, &Default::default()).unwrap();
        let mut solver = Solver::with_catalogue(&limits, &context, &source.constructors).unwrap();
        let (declaration, word) = source
            .declarations
            .iter()
            .enumerate()
            .find_map(|(index, declaration)| match declaration {
                Declaration::GenericWord(word) => Some((index, word)),
                Declaration::Function(_) => None,
            })
            .unwrap();
        let mut parameters = Vec::new();
        for (ordinal, binder) in word.binders.iter().enumerate() {
            parameters.push(
                solver
                    .rigid_with_bounds(
                        BinderId {
                            declaration: declaration.try_into().unwrap(),
                            ordinal: ordinal.try_into().unwrap(),
                        },
                        binder.bounds,
                        binder.span,
                    )
                    .unwrap(),
            );
        }
        let mut lower = Lower {
            source: &source,
            cpu_source_owner: None,
            source_facts: None,
            cpu_worker_types: Vec::new(),
            source_imports: BTreeMap::new(),
            limits: &limits,
            solver,
            parameters,
            budget: o::CursorBudget::new(1_000_000, 16_000_000, 64 * 1024 * 1024),
            resource_limits: o::VerificationLimits::default(),
            next_place: 0,
            next_loan: 0,
            next_event: 0,
            next_region: 1,
            next_scalar: 0,
            region: Region(0),
            jobs: Vec::new(),
            sealed: false,
            discovering: true,
            discarded_safety: Vec::new(),
            discarded_pending: false,
            cpu_boundaries: Vec::new(),
            cpu_evaluating: None,
            cpu_recording: true,
            cpu_worker_boundary: false,
            cpu_source_program: None,
            cpu_source_declaration: None,
            cpu_source_node: None,
            cpu_source_subordinal: 0,
            cpu_original_traversals: None,
            cpu_whole_helpers: Default::default(),
            cpu_whole_completed_replay: None,
            cpu_bottom_arena: None,
        };
        let inputs = word
            .inputs
            .iter()
            .map(|expression| lower.ty(data_expression(*expression, word.span)?, word.span))
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let outputs = word
            .outputs
            .iter()
            .map(|expression| lower.ty(data_expression(*expression, word.span)?, word.span))
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let parameters = lower.parameters.clone();
        lower
            .register_job(
                CallSignature {
                    declaration,
                    parameters,
                    inputs,
                    outputs,
                    modes: word.input_modes.clone(),
                    relations: word.result_loans.clone(),
                },
                word.span,
            )
            .unwrap();
        lower.close_regions(word.span)?;
        Ok(lower.jobs.remove(0))
    }

    #[test]
    fn joint_readonly_origins_never_form_independent_output_products() {
        let job = summarize(
            "word pair generic [T] where [] [in LocalShared[T] in LocalShared[T] bool -- LocalShared[T] LocalShared[T]] effects [trap nontermination-possible] {let choose let b let a choose if {a local.shared.retain[T] b local.shared.retain[T]} else {b local.shared.retain[T] a local.shared.retain[T]}} fn main() effects [] {}",
        );
        let pairs = job
            .cases
            .iter()
            .map(|case| (case.outputs[0].1.root, case.outputs[1].1.root))
            .collect::<BTreeSet<_>>();
        assert_eq!(
            pairs,
            BTreeSet::from([
                (Lifetime::Input(0), Lifetime::Input(1)),
                (Lifetime::Input(1), Lifetime::Input(0)),
            ])
        );
    }

    #[test]
    fn loop_carried_scalars_keep_all_correlated_return_origins() {
        let job = summarize(
            "word pair generic [T] where [] [bool in LocalShared[T] in LocalShared[T] -- LocalShared[T] LocalShared[T]] effects [trap nontermination-possible] {let b let a let flag flag if {} else {trap} flag while {dup} {drop false} if {a local.shared.retain[T] b local.shared.retain[T]} else {b local.shared.retain[T] a local.shared.retain[T]}} fn main() effects [] {}",
        );
        let pairs = job
            .cases
            .iter()
            .map(|case| (case.outputs[0].1.root, case.outputs[1].1.root))
            .collect::<BTreeSet<_>>();
        assert_eq!(
            pairs,
            BTreeSet::from([
                (Lifetime::Input(1), Lifetime::Input(2)),
                (Lifetime::Input(2), Lifetime::Input(1)),
            ])
        );
    }

    #[test]
    fn loop_scalar_aliases_exclude_impossible_joint_return_tuples() {
        let job = summarize(
            "word pair generic [T] where [] [bool in LocalShared[T] in LocalShared[T] -- LocalShared[T] LocalShared[T]] effects [trap nontermination-possible] {let b let a dup while {dup} {drop drop false dup} if {if {a local.shared.retain[T] b local.shared.retain[T]} else {a local.shared.retain[T] a local.shared.retain[T]}} else {if {b local.shared.retain[T] b local.shared.retain[T]} else {a local.shared.retain[T] b local.shared.retain[T]}}} fn main() effects [] {}",
        );
        let pairs = job
            .cases
            .iter()
            .map(|case| (case.outputs[0].1.root, case.outputs[1].1.root))
            .collect::<BTreeSet<_>>();
        assert_eq!(
            pairs,
            BTreeSet::from([(Lifetime::Input(1), Lifetime::Input(2))])
        );
    }

    #[test]
    fn actual_callee_substitution_keeps_input_and_output_ordinal_gaps() {
        let job = summarize(
            "word forward generic [T] where [T Copy] [T in LocalShared[Text] in LocalShared[Text] -- T LocalShared[Text]] effects [trap nontermination-possible] {generic.call pick [T]} word pick generic [T] where [T Copy] [T in LocalShared[Text] in LocalShared[Text] -- T LocalShared[Text]] effects [trap nontermination-possible] {let second drop let marker marker second local.shared.retain[Text]} fn main() effects [] {}",
        );
        assert!(job.cases.iter().all(|case| {
            case.entries
                .iter()
                .map(|(ordinal, _)| *ordinal)
                .collect::<Vec<_>>()
                == vec![1, 2]
        }));
        assert!(job.cases.iter().all(|case| case.outputs.len() == 1
            && case.outputs[0].0 == 1
            && case.outputs[0].1.root == Lifetime::Input(2)));
    }

    #[test]
    fn mutable_only_calls_export_the_retained_poststate() {
        let job = summarize(
            "record R generic [T] where [] {anchor Text, data T} word forward generic [T] where [] [inout R[T] --] effects [] {generic.call noop [T]} word noop generic [T] where [] [inout R[T] --] effects [] {drop} fn main() effects [] {}",
        );
        assert!(!job.cases.is_empty());
        for case in job.cases {
            assert!(case.outputs.is_empty());
            assert_eq!(case.mutable.len(), 1);
            assert_eq!(case.mutable[0].0, 0);
            assert_eq!(case.mutable[0].1.root, Lifetime::Input(0));
        }
    }

    #[test]
    fn selected_empty_affine_sum_keeps_input_root_without_a_leaf() {
        let job = summarize(
            "enum U generic [T] where [T Copy] {Empty T, Owned LocalShared[Text]} word identity generic [T] where [T Copy] [take U[T] -- U[T]] effects [] {} fn main() effects [] {}",
        );
        assert_eq!(job.cases.len(), 2);
        let empty = job
            .cases
            .iter()
            .find(|case| {
                matches!(
                    case.outputs[0].1.shape,
                    Shape::Product {
                        selection: Some(0),
                        ..
                    }
                )
            })
            .unwrap();
        assert_eq!(empty.outputs[0].1.root, Lifetime::Input(0));
        assert!(empty.outputs[0].1.leaves.is_empty());
    }

    #[test]
    fn dropped_pack_requirements_survive_a_trapping_terminal() {
        let job = summarize(
            "record Pair generic [T] where [] {first LocalShared[T], second LocalShared[T]} word trap_pair generic [T] where [] [take LocalShared[T] take LocalShared[T] --] effects [trap] {record.new Pair[T] drop trap} fn main() effects [] {}",
        );
        assert!(job.complete);
        assert!(job.cases.is_empty());
        assert!(job.safety.iter().any(|safety| {
            safety
                .requirements
                .contains(&Requirement::Equal(Lifetime::Input(0), Lifetime::Input(1)))
        }));
    }

    #[test]
    fn grounded_recursive_callee_preserves_the_original_input_term() {
        let job = summarize(
            "word recur generic [T] where [] [in LocalShared[T] bool -- LocalShared[T]] effects [trap nontermination-possible] {if {true generic.call recur [T]} else {local.shared.retain[T]}} fn main() effects [] {}",
        );
        assert!(job.complete);
        assert_eq!(job.cases.len(), 1);
        assert_eq!(job.cases[0].outputs[0].1.root, Lifetime::Input(0));
    }

    #[test]
    fn unrelated_recursive_result_does_not_block_a_grounded_readonly_origin() {
        let job = summarize(
            "word recur generic [T] where [] [in LocalShared[T] -- LocalShared[T]] effects [trap nontermination-possible] {let h h generic.call recur [T] local.shared.drop[T] h local.shared.retain[T]} fn main() effects [] {}",
        );
        assert!(job.complete);
        assert!(!job.cases.is_empty());
        assert!(
            job.cases
                .iter()
                .all(|case| case.outputs[0].1.root == Lifetime::Input(0))
        );
    }

    #[test]
    fn ungrounded_recursive_relation_cannot_mint_function_root_authority() {
        let result = try_summarize(
            "word recur generic [T] where [] [in LocalShared[T] -- LocalShared[T]] effects [trap nontermination-possible] {generic.call recur [T]} fn main() effects [] {}",
        );
        let Err(error) = result else {
            panic!("ungrounded universal relation was accepted");
        };
        assert_eq!(error.code, "O107");
        assert!(error.message.contains("ungrounded"), "{error:?}");
    }

    #[test]
    fn two_payload_returns_share_one_complete_selected_payload_case() {
        let job = summarize(
            "enum U generic [T] where [T Copy] {A Text, B T} word two generic [T] where [T Copy] [in LocalShared[U[T]] -- in arg0.payload U[T] in arg0.payload U[T]] effects [] {let h h local.shared.payload[U[T]] h local.shared.payload[U[T]]} fn main() effects [] {}",
        );
        assert_eq!(job.cases.len(), 2);
        for case in job.cases {
            assert_eq!(case.borrowed.len(), 2);
            assert_eq!(case.borrowed[0].ordinal, 0);
            assert_eq!(case.borrowed[1].ordinal, 1);
            assert_eq!(case.borrowed[0].shape, case.borrowed[1].shape);
            assert_eq!(case.borrowed[0].payloads, case.borrowed[1].payloads);
            assert_eq!(case.borrowed[0].payloads.len(), 1);
        }
    }

    #[test]
    fn actual_generic_call_never_recombines_borrowed_payload_selections() {
        let job = summarize(
            "enum U generic [T] where [T Copy] {A Text, B T} word forward generic [T] where [T Copy] [in LocalShared[U[T]] -- in arg0.payload U[T] in arg0.payload U[T]] effects [] {generic.call two [T]} word two generic [T] where [T Copy] [in LocalShared[U[T]] -- in arg0.payload U[T] in arg0.payload U[T]] effects [] {let h h local.shared.payload[U[T]] h local.shared.payload[U[T]]} fn main() effects [] {}",
        );
        assert_eq!(job.cases.len(), 2);
        assert!(job.cases.iter().all(|case| case.borrowed.len() == 2
            && case.borrowed[0].shape == case.borrowed[1].shape
            && case.borrowed[0].payloads == case.borrowed[1].payloads));
    }

    #[test]
    fn signature_only_recursive_borrowed_origin_is_not_grounded_authority() {
        let result = try_summarize(
            "word recur generic [T] where [T Copy] [in LocalShared[Text] -- in arg0 LocalShared[Text]] effects [trap nontermination-possible] {generic.call recur [T]} fn main() effects [] {}",
        );
        let Err(error) = result else {
            panic!("signature-only borrowed cycle was accepted");
        };
        assert_eq!(error.code, "O107");
        assert!(error.message.contains("ungrounded"), "{error:?}");
    }

    #[test]
    fn independent_original_reborrow_can_ground_after_an_unrelated_recursive_call() {
        let job = summarize(
            "word recur generic [T] where [T Copy] [in LocalShared[Text] -- in arg0 LocalShared[Text]] effects [trap nontermination-possible] {let h h generic.call recur [T] drop h} fn main() effects [] {}",
        );
        assert_eq!(job.cases.len(), 1);
        assert_eq!(job.cases[0].borrowed.len(), 1);
        assert_eq!(job.cases[0].borrowed[0].input, 0);
        assert!(job.cases[0].borrowed[0].path.is_empty());
    }

    #[test]
    fn provisional_borrowed_writes_cannot_bootstrap_a_joint_poststate() {
        let result = try_summarize(
            "record R {first Text, second Text} word writer generic [T] where [T Copy] [inout R -- inout arg0 R] effects [allocation trap nontermination-possible] {let original original generic.call borrow_loop [T] let guessed \"a\" guessed field.replace R first \"b\" guessed field.replace R second guessed drop original} word borrow_loop generic [T] where [T Copy] [inout R -- inout arg0 R] effects [allocation trap nontermination-possible] {generic.call writer [T]} fn main() effects [] {}",
        );
        let Err(error) = result else {
            panic!("provisional write cycle was accepted");
        };
        assert_eq!(error.code, "O107");
        assert!(error.message.contains("ungrounded"), "{error:?}");
    }

    #[test]
    fn recursive_inout_base_keeps_root_only_poststate_lifetimes() {
        let job = summarize(
            "enum U generic [T] where [T Copy] {Empty T, Owned Text} word recur generic [T] where [T Copy] [inout U[T] bool --] effects [trap nontermination-possible] {if {true generic.call recur [T]} else {drop}} fn main() effects [] {}",
        );
        assert_eq!(job.cases.len(), 2);
        let empty = job
            .cases
            .iter()
            .find(|case| {
                matches!(
                    case.mutable[0].1.shape,
                    Shape::Product {
                        selection: Some(0),
                        ..
                    }
                )
            })
            .unwrap();
        assert_eq!(empty.mutable[0].1.root, Lifetime::Input(0));
        assert!(empty.mutable[0].1.leaves.is_empty());
    }

    #[test]
    fn root_only_pending_inout_shape_cannot_ground_a_recursive_cycle() {
        let result = try_summarize(
            "enum U generic [T] where [T Copy] {Empty T, Owned Text} word recur generic [T] where [T Copy] [inout U[T] --] effects [trap nontermination-possible] {generic.call recur [T]} fn main() effects [] {}",
        );
        let Err(error) = result else {
            panic!("pending root-only mutable cycle was accepted");
        };
        assert_eq!(error.code, "O107");
        assert!(error.message.contains("ungrounded"), "{error:?}");
    }

    #[test]
    fn payload_shape_pruning_retains_caller_prefix_applicability() {
        let job = summarize(
            "enum U generic [T] where [T Copy] {A Text, B T} record Pair {first Text, second Text} word caller generic [T] where [T Copy] [in LocalShared[U[T]] take Text take Text -- in arg0.payload U[T]] effects [trap] {let b let a let h h local.shared.payload[U[T]] let view view enum.match U[T] {A {drop a b record.new Pair drop h generic.call only_b [T]} B {drop a drop b drop h generic.call only_b [T]}}} word only_b generic [T] where [T Copy] [in LocalShared[U[T]] -- in arg0.payload U[T]] effects [trap] {local.shared.payload[U[T]] let p p enum.match U[T] {A {drop trap} B {drop}} p} fn main() effects [] {}",
        );
        assert!(!job.cases.is_empty());
        assert!(job.safety.iter().any(|entry| {
            entry
                .requirements
                .contains(&Requirement::Equal(Lifetime::Input(1), Lifetime::Input(2)))
        }));
    }
}
