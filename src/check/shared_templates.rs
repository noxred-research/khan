//! Universal source ownership lowering. Symbolic types never become executable
//! descriptors. The existing ownership cursor alone decides resource liveness,
//! aliasing, permissions, lifetime, and backedge agreement.
//! Field operations preserve the source receiver-on-top, consuming stack
//! contract; only named bindings retain parent storage across field edits.
use crate::ast::{
    Block, CapabilitySet, ControlExpr, ControlType, Declaration, FieldAction, InterfaceExpr,
    InterfaceSort, LoanPathStep, Node, NodeKind, ParameterMode, SharedMatchOperation,
    SharedOperation, SourceProgram, Type, TypeConstraint, TypeExpr, WorkerReferenceExpr,
};
use crate::constructors::Intrinsic;
use crate::infer::{BinderId, Solver, SymbolicControlHead, Ty};
use crate::ownership::{
    self as o, AccessKind, BlockId, InputKind, LoanId, LoanKind, Op, Place, Region,
};
use crate::primitive::{Output, Primitive};
use crate::source::{Diagnostic, Limits, Span};
use crate::type_context::{SharedHandleFamily, TypeContext, TypeDefinition};
use std::collections::{BTreeMap, BTreeSet};

#[path = "template_regions.rs"]
mod regions;
#[path = "template_types.rs"]
mod template_types;
use template_types::CpuFrozenJobImports;
pub(crate) use template_types::CpuOriginalJobInterface;
#[path = "shared_templates/cpu_source_sites.rs"]
mod cpu_source_sites;
pub(crate) use cpu_source_sites::CpuOriginalSharedValueLayout;
use cpu_source_sites::cpu_source_sites_reserve;
pub(crate) use cpu_source_sites::{
    CpuOriginalBlockInventory, CpuOriginalChildRole, CpuOriginalCompletedBlock,
    CpuOriginalInputContext, CpuOriginalLexicalBindingRole, CpuOriginalNodeAdmission,
    CpuOriginalNodeId, CpuSymbolicSourceEntryPermit, CpuSymbolicSourceEntrySite,
    CpuSymbolicSourceExitSite, CpuSymbolicSourceNodePermit,
};
pub(crate) use cpu_source_sites::{
    CpuOriginalControlDependencyRef, CpuOriginalOrdinaryCleanupSource,
    CpuOriginalOrdinaryCleanupValue,
};
use cpu_source_sites::{CpuOriginalDispatchToken, CpuOriginalTraversalOwner, CpuOriginalWorldWalk};
#[path = "shared_templates/cpu_source_helper_types.rs"]
mod cpu_source_helper_types;
pub(crate) use cpu_source_helper_types::CpuOriginalHelperResultTypePermit;
#[path = "shared_templates/cpu_source_executed_event.rs"]
mod cpu_executed_source_event;
#[path = "shared_templates/cpu_source_whole_helpers.rs"]
mod cpu_whole_helper_hooks;
#[path = "shared_templates/cpu_source_control_bindings.rs"]
mod source_control_bindings;
#[path = "shared_templates/cpu_source_value_recipes.rs"]
mod source_value_recipes;
pub(crate) use cpu_executed_source_event::CpuSymbolicExecutedSourceEvent;
pub(crate) use cpu_whole_helper_hooks::{
    CpuSymbolicEntryStorageBindingsSource, CpuSymbolicPayloadProjectionSource,
    CpuSymbolicTypedEntryHeaderSource, CpuSymbolicWholeHelperBindingSource,
    CpuWholeHelperInvocation,
};
pub(crate) use source_control_bindings::{
    CpuSourceControlExecutedOperation, CpuSourceControlSelectedValue,
    CpuSourceControlSuccessfulStep, CpuSymbolicSourceScopeRegionBindings,
};
pub(crate) use source_value_recipes::CpuSymbolicSourceValueRecipe;
#[path = "shared_templates/cpu_source_bottom_control.rs"]
mod cpu_source_bottom_control;
use cpu_source_bottom_control::SourceConditionalTypeRoot;
pub(crate) use cpu_source_bottom_control::{
    CpuSourceOutputControlCustody, CpuSourceUniversalKDomain, CpuSymbolicBottomSourceControlCommit,
    SourceBottomControl, SourceBottomCurrentCheckpoint, SourceConditionalEnvelope,
    SourceConditionalOrigins,
};
#[path = "shared_templates/cpu_source_bottom_arena.rs"]
mod cpu_source_bottom_arena;
use cpu_source_bottom_arena::CpuSourceWorldCursor;
#[path = "shared_templates/cpu_source_root_replay_plan.rs"]
mod cpu_source_root_replay_plan;
use crate::source_regions::{Lifetime, Requirement};
pub(crate) use regions::CpuSourceReturnPacket;
pub(crate) use regions::CpuSymbolicDescriptorSourceCallTransport;
pub(crate) use regions::CpuSymbolicExternalJobContract;
pub(crate) use regions::{CpuOriginalJointBoundary, CpuOriginalJointTypes};
pub(crate) use regions::{CpuSymbolicBottomSourceCallArguments, CpuSymbolicQueueValue};

pub(crate) struct CpuSymbolicInheritedAggregateInputSource<'a> {
    source: &'a SourceProgram,
    declaration: usize,
    origin: o::CpuInheritedOrigin,
    mode: InputKind,
    fields: Vec<usize>,
    frame: o::CpuSymbolicSourceFrame,
    _selection: regions::Shape,
}

impl CpuSymbolicInheritedAggregateInputSource<'_> {
    pub(crate) fn source(&self) -> &SourceProgram {
        self.source
    }
    pub(crate) fn declaration(&self) -> usize {
        self.declaration
    }
    pub(crate) fn origin(&self) -> &o::CpuInheritedOrigin {
        &self.origin
    }
    pub(crate) fn mode(&self) -> InputKind {
        self.mode
    }
    pub(crate) fn fields(&self) -> &[usize] {
        &self.fields
    }
    pub(crate) fn frame(&self) -> &o::CpuSymbolicSourceFrame {
        &self.frame
    }
}

const OPAQUE: o::Capabilities = o::Capabilities {
    transfer: false,
    share: false,
};

fn error(message: impl Into<String>, span: Span) -> Diagnostic {
    Diagnostic::new("O107", message, span)
}
fn cursor_error(error: o::CursorError, span: Span) -> Diagnostic {
    Diagnostic::new(error.code, error.message, span)
}

#[cfg(test)]
fn data_expression(expression: InterfaceExpr, span: Span) -> Result<TypeExpr, Diagnostic> {
    match expression {
        InterfaceExpr::Data(ty) => Ok(ty),
        InterfaceExpr::Control(_) => Err(error(
            "control interfaces require universal CPU region and cleanup proof, not data ownership shapes",
            span,
        )),
    }
}

fn cpu_template_error(span: Span) -> Diagnostic {
    error(
        "universal CPU ownership proof requires exact control regions, complete capture/result carriers, and native borrowed-loan handoff",
        span,
    )
}

/// Source-only universal interface facts. This is not an executable worker key
/// or a capture permit; concrete source/KIR/resource proof remains independent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UniversalWorker {
    pub(super) declaration: usize,
    pub(super) parameters: Vec<Ty>,
    pub(super) inputs: Vec<Ty>,
    pub(super) outputs: Vec<Ty>,
    pub(super) modes: Vec<ParameterMode>,
    pub(super) relations: Vec<Option<crate::ast::ResultLoan>>,
    pub(super) effects: crate::effects::EffectSet,
}

struct InterfaceNormalizer<'a> {
    source: &'a SourceProgram,
    solver: &'a mut Solver,
    workers: Vec<usize>,
}

impl InterfaceNormalizer<'_> {
    fn expression(
        &mut self,
        expression: InterfaceExpr,
        parameters: &[Ty],
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        match expression {
            InterfaceExpr::Data(expression) => self.solver.expression(expression, parameters, span),
            InterfaceExpr::Control(reference) => {
                if !self.source.profile.is_cpu() {
                    return Err(error(
                        "control interfaces require the CPU profile and exact region proof",
                        span,
                    ));
                }
                let source = self.source;
                let expression = source.control_expressions.get(reference.0).ok_or_else(|| {
                    error(
                        "symbolic control expression reference is outside its source table",
                        span,
                    )
                })?;
                self.control(expression, parameters, span)
            }
        }
    }

    fn concrete(&mut self, sort: InterfaceSort, span: Span) -> Result<Ty, Diagnostic> {
        let InterfaceSort::Control(reference) = sort else {
            return self.solver.concrete(super::data_sort(sort, span)?, span);
        };
        if !self.source.profile.is_cpu() {
            return Err(error(
                "control interfaces require the CPU profile and exact region proof",
                span,
            ));
        }
        let source = self.source;
        let control = source
            .controls
            .get(reference.0)
            .ok_or_else(|| error("control reference is outside its source table", span))?;
        let (head, arguments) = match control {
            ControlType::Task(worker)
            | ControlType::TaskSpawn(worker)
            | ControlType::TaskOutcome(worker) => {
                let arguments = worker
                    .type_arguments
                    .iter()
                    .map(|ty| self.solver.concrete(*ty, span))
                    .collect::<Result<Vec<_>, _>>()?;
                let worker = self.worker(&worker.callee, arguments, span)?;
                let declaration = u32::try_from(worker.declaration)
                    .map_err(|_| error("worker declaration ordinal overflow", span))?;
                let head = match control {
                    ControlType::Task(_) => SymbolicControlHead::Task { declaration },
                    ControlType::TaskSpawn(_) => SymbolicControlHead::TaskSpawn { declaration },
                    ControlType::TaskOutcome(_) => SymbolicControlHead::TaskOutcome { declaration },
                    _ => {
                        return Err(error(
                            "worker control constructor changed during normalization",
                            span,
                        ));
                    }
                };
                (head, worker.parameters)
            }
            ControlType::Sender(payload)
            | ControlType::Receiver(payload)
            | ControlType::ChannelSend(payload)
            | ControlType::ChannelReceive(payload) => {
                let payload = self.solver.concrete(*payload, span)?;
                self.solver.require_bounds(
                    payload,
                    CapabilitySet::single(TypeConstraint::Transfer),
                    span,
                )?;
                let head = match control {
                    ControlType::Sender(_) => SymbolicControlHead::Sender,
                    ControlType::Receiver(_) => SymbolicControlHead::Receiver,
                    ControlType::ChannelSend(_) => SymbolicControlHead::ChannelSend,
                    ControlType::ChannelReceive(_) => SymbolicControlHead::ChannelReceive,
                    _ => {
                        return Err(error(
                            "channel control constructor changed during normalization",
                            span,
                        ));
                    }
                };
                (head, vec![payload])
            }
            ControlType::TaskError => (SymbolicControlHead::TaskError, Vec::new()),
        };
        self.solver.bind_control(reference, head, &arguments, span)
    }

    fn control(
        &mut self,
        control: &ControlExpr,
        parameters: &[Ty],
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        let (head, arguments) = match control {
            ControlExpr::Task(worker)
            | ControlExpr::TaskSpawn(worker)
            | ControlExpr::TaskOutcome(worker) => {
                let arguments = worker
                    .type_arguments
                    .iter()
                    .map(|expression| self.solver.expression(*expression, parameters, span))
                    .collect::<Result<Vec<_>, _>>()?;
                let worker = self.worker(&worker.callee, arguments, span)?;
                let declaration = u32::try_from(worker.declaration)
                    .map_err(|_| error("worker declaration ordinal overflow", span))?;
                let head = match control {
                    ControlExpr::Task(_) => SymbolicControlHead::Task { declaration },
                    ControlExpr::TaskSpawn(_) => SymbolicControlHead::TaskSpawn { declaration },
                    ControlExpr::TaskOutcome(_) => SymbolicControlHead::TaskOutcome { declaration },
                    _ => {
                        return Err(error(
                            "worker control constructor changed during normalization",
                            span,
                        ));
                    }
                };
                (head, worker.parameters)
            }
            ControlExpr::Sender(payload)
            | ControlExpr::Receiver(payload)
            | ControlExpr::ChannelSend(payload)
            | ControlExpr::ChannelReceive(payload) => {
                let payload = self.solver.expression(*payload, parameters, span)?;
                self.solver.require_bounds(
                    payload,
                    CapabilitySet::single(TypeConstraint::Transfer),
                    span,
                )?;
                let head = match control {
                    ControlExpr::Sender(_) => SymbolicControlHead::Sender,
                    ControlExpr::Receiver(_) => SymbolicControlHead::Receiver,
                    ControlExpr::ChannelSend(_) => SymbolicControlHead::ChannelSend,
                    ControlExpr::ChannelReceive(_) => SymbolicControlHead::ChannelReceive,
                    _ => {
                        return Err(error(
                            "channel control constructor changed during normalization",
                            span,
                        ));
                    }
                };
                (head, vec![payload])
            }
            ControlExpr::TaskError => (SymbolicControlHead::TaskError, Vec::new()),
        };
        self.solver.symbolic_control(head, &arguments, span)
    }

    fn worker(
        &mut self,
        name: &str,
        parameters: Vec<Ty>,
        span: Span,
    ) -> Result<UniversalWorker, Diagnostic> {
        self.solver.charge(span)?;
        let source = self.source;
        let (declaration, item) = source
            .declarations
            .iter()
            .enumerate()
            .find(|(_, item)| match item {
                Declaration::Function(function) => function.name == name,
                Declaration::GenericWord(word) => word.name == name,
            })
            .ok_or_else(|| error("CPU worker is not an exact source declaration", span))?;
        if self.workers.contains(&declaration) {
            return Err(error("CPU worker interface-key dependency cycle", span));
        }
        if self.workers.len() >= 128 {
            return Err(error(
                "CPU worker interface-key dependency depth exhausted",
                span,
            ));
        }
        self.workers.push(declaration);
        let worker = match item {
            Declaration::Function(function) => {
                if !parameters.is_empty()
                    || function.signature_origin != crate::ast::SignatureOrigin::Explicit
                    || function.kind == crate::ast::FunctionKind::ExternC
                {
                    return Err(error(
                        "CPU worker requires an explicit non-foreign source interface and exact generic arity",
                        span,
                    ));
                }
                let effects = function
                    .declared_effects
                    .ok_or_else(|| error("CPU worker requires explicit declared effects", span))?;
                UniversalWorker {
                    declaration,
                    parameters,
                    inputs: function
                        .inputs
                        .iter()
                        .map(|sort| self.concrete(*sort, span))
                        .collect::<Result<_, _>>()?,
                    outputs: function
                        .outputs
                        .iter()
                        .map(|sort| self.concrete(*sort, span))
                        .collect::<Result<_, _>>()?,
                    modes: function.input_modes.clone(),
                    relations: function.result_loans.clone(),
                    effects,
                }
            }
            Declaration::GenericWord(word) => {
                if parameters.len() != word.binders.len() {
                    return Err(error(
                        "CPU worker requires exact ordered data generic arguments",
                        span,
                    ));
                }
                for (parameter, binder) in parameters.iter().zip(&word.binders) {
                    self.solver
                        .require_bounds(*parameter, binder.bounds, span)?;
                }
                UniversalWorker {
                    declaration,
                    inputs: word
                        .inputs
                        .iter()
                        .map(|expression| self.expression(*expression, &parameters, span))
                        .collect::<Result<_, _>>()?,
                    outputs: word
                        .outputs
                        .iter()
                        .map(|expression| self.expression(*expression, &parameters, span))
                        .collect::<Result<_, _>>()?,
                    parameters,
                    modes: word.input_modes.clone(),
                    relations: word.result_loans.clone(),
                    effects: word.declared_effects,
                }
            }
        };
        self.carriers(&worker, span)?;
        let declaration = u32::try_from(declaration).map_err(|_| {
            error(
                "CPU worker declaration exceeds its typed interface namespace",
                span,
            )
        })?;
        self.solver.record_worker_interface(
            declaration,
            &worker.parameters,
            &worker.inputs,
            &worker.outputs,
            span,
        )?;
        self.workers.pop();
        Ok(worker)
    }

    fn carriers(&mut self, worker: &UniversalWorker, span: Span) -> Result<(), Diagnostic> {
        if worker.inputs.len() != worker.modes.len()
            || worker.outputs.len() != worker.relations.len()
        {
            return Err(error(
                "CPU worker mode/result-loan inventory is incomplete",
                span,
            ));
        }
        for (ty, mode) in worker.inputs.iter().zip(&worker.modes) {
            if self.solver.control_parts(*ty, span)?.is_some() {
                if *mode != ParameterMode::Take {
                    return Err(error(
                        "CPU control captures must move; borrowed or Copy controls are excluded",
                        span,
                    ));
                }
                continue;
            }
            let copy = self.solver.proves_copy(*ty, span)?;
            let bound = if *mode == ParameterMode::In && !copy {
                TypeConstraint::Share
            } else {
                TypeConstraint::Transfer
            };
            self.solver
                .require_bounds(*ty, CapabilitySet::single(bound), span)?;
            match mode {
                ParameterMode::Copy => self.solver.require_copy(
                    *ty,
                    "CPU value capture requires universal Copy",
                    span,
                )?,
                ParameterMode::In if !copy => self.solver.require_loan_type(*ty, *mode, span)?,
                ParameterMode::InOut => self.solver.require_loan_type(*ty, *mode, span)?,
                ParameterMode::In | ParameterMode::Take => {}
            }
        }
        for (ordinal, ty) in worker.outputs.iter().enumerate() {
            if let Some((head, _)) = self.solver.control_parts(*ty, span)? {
                if head != SymbolicControlHead::TaskError || worker.relations[ordinal].is_some() {
                    return Err(error(
                        "CPU task results cannot carry a destination-scope control or control loan",
                        span,
                    ));
                }
                continue;
            }
            let Some(relation) = &worker.relations[ordinal] else {
                self.solver.require_bounds(
                    *ty,
                    CapabilitySet::single(TypeConstraint::Transfer),
                    span,
                )?;
                continue;
            };
            let input =
                worker.inputs.get(relation.input).copied().ok_or_else(|| {
                    error("CPU borrowed result names an absent input ordinal", span)
                })?;
            let mode = worker.modes[relation.input];
            if !matches!(mode, ParameterMode::In | ParameterMode::InOut)
                || relation.mode == ParameterMode::InOut && mode != ParameterMode::InOut
                || !matches!(relation.mode, ParameterMode::In | ParameterMode::InOut)
                || self.solver.control_parts(input, span)?.is_some()
            {
                return Err(error(
                    "CPU borrowed result requires an explicit compatible data capture",
                    span,
                ));
            }
            self.solver
                .require_result_loan_type(*ty, relation.mode, span)?;
            let mut projected = input;
            for step in &relation.path {
                projected = match *step {
                    LoanPathStep::RecordField(field) => {
                        self.solver.loan_field_type(projected, field, span)?
                    }
                    LoanPathStep::SharedPayload { family } => {
                        if relation.mode == ParameterMode::InOut {
                            return Err(error(
                                "CPU exclusive returned loan cannot cross shared payload storage",
                                span,
                            ));
                        }
                        self.solver.shared_payload_type(projected, family, span)?
                    }
                };
            }
            self.solver.unify_type(projected, *ty, span)?;
        }
        Ok(())
    }
}

pub(super) fn interface_expression(
    source: &SourceProgram,
    solver: &mut Solver,
    expression: InterfaceExpr,
    parameters: &[Ty],
    span: Span,
) -> Result<Ty, Diagnostic> {
    InterfaceNormalizer {
        source,
        solver,
        workers: Vec::new(),
    }
    .expression(expression, parameters, span)
}

pub(super) fn concrete_interface(
    source: &SourceProgram,
    solver: &mut Solver,
    sort: InterfaceSort,
    span: Span,
) -> Result<Ty, Diagnostic> {
    InterfaceNormalizer {
        source,
        solver,
        workers: Vec::new(),
    }
    .concrete(sort, span)
}

pub(super) fn universal_worker(
    source: &SourceProgram,
    solver: &mut Solver,
    worker: &WorkerReferenceExpr,
    parameters: &[Ty],
    span: Span,
) -> Result<UniversalWorker, Diagnostic> {
    let arguments = worker
        .type_arguments
        .iter()
        .map(|expression| solver.expression(*expression, parameters, span))
        .collect::<Result<Vec<_>, _>>()?;
    InterfaceNormalizer {
        source,
        solver,
        workers: Vec::new(),
    }
    .worker(&worker.callee, arguments, span)
}

pub(super) fn universal_worker_arguments(
    source: &SourceProgram,
    solver: &mut Solver,
    declaration: u32,
    arguments: &[Ty],
    span: Span,
) -> Result<UniversalWorker, Diagnostic> {
    let item = source
        .declarations
        .get(declaration as usize)
        .ok_or_else(|| error("CPU control indexes an absent worker declaration", span))?;
    let name = match item {
        Declaration::Function(function) => &function.name,
        Declaration::GenericWord(word) => &word.name,
    };
    InterfaceNormalizer {
        source,
        solver,
        workers: Vec::new(),
    }
    .worker(name, arguments.to_vec(), span)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Origin {
    input: usize,
    root: Place,
    path: Vec<LoanPathStep>,
    permission: LoanKind,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Leaf {
    place: Place,
    loan: Option<LoanId>,
    origin: Option<Origin>,
    inherited_origin: Option<o::CpuInheritedOrigin>,
    source_lens: Option<o::CpuSymbolicSourceLensReceipt>,
    slot: bool,
    copy: bool,
    pin: Option<regions::PayloadKey>,
    payload_chain: Vec<regions::PayloadLink>,
    grounded: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum Data {
    Copy,
    Leaf(Leaf),
    Record(Vec<Value>),
    Control(regions::ControlValue),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Value {
    ty: Option<Ty>,
    original_type: Option<std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>>,
    data: Data,
    aggregate_root: Option<o::CpuSymbolicValueRoot>,
    bottom_metadata: Option<o::CpuSymbolicBottomMetadata>,
    bottom_aggregate_root: Option<o::CpuSymbolicBottomLogicalRoot>,
    named: bool,
    scalar: Option<u64>,
    root: regions::Term,
    selection: Option<Box<regions::Shape>>,
}
impl Value {
    fn scalar(ty: Option<Ty>) -> Self {
        Self {
            ty,
            original_type: None,
            data: Data::Copy,
            aggregate_root: None,
            bottom_metadata: None,
            bottom_aggregate_root: None,
            named: false,
            scalar: None,
            root: Lifetime::FunctionRoot.into(),
            selection: None,
        }
    }
    fn leaves(&self, output: &mut Vec<Leaf>) {
        match &self.data {
            Data::Copy => {}
            Data::Control(_) => {}
            Data::Leaf(leaf) => output.push(leaf.clone()),
            Data::Record(fields) => {
                for field in fields {
                    field.leaves(output);
                }
            }
        }
    }
    fn count(&self) -> usize {
        self.selection
            .as_ref()
            .map_or(0, |shape| shape.count())
            .saturating_add(self.aggregate_root.as_ref().map_or(0, |root| {
                std::iter::successors(Some(root), |root| root.parent())
                    .take(257)
                    .count()
                    .saturating_mul(4)
            }))
            .saturating_add(
                self.original_type
                    .as_ref()
                    .map_or(0, |binding| binding.projection().len().saturating_add(1)),
            )
            .saturating_add(self.bottom_metadata.as_ref().map_or(0, |_| 2))
            .saturating_add(self.bottom_aggregate_root.as_ref().map_or(0, |_| 2))
            + match &self.data {
                Data::Record(fields) => 1 + fields.iter().map(Value::count).sum::<usize>(),
                Data::Leaf(leaf) => {
                    1 + leaf.origin.as_ref().map_or(0, |origin| origin.path.len())
                        + leaf.inherited_origin.as_ref().map_or(0, |origin| {
                            1usize
                                .saturating_add(origin.control_path.len())
                                .saturating_add(origin.projection.len())
                        })
                        + leaf.pin.as_ref().map_or(0, regions::PayloadKey::count)
                        + usize::from(leaf.source_lens.is_some())
                        + leaf
                            .payload_chain
                            .iter()
                            .map(regions::PayloadLink::count)
                            .sum::<usize>()
                }
                Data::Copy => 1,
                Data::Control(_) => 1,
            }
    }
}

pub(crate) struct CpuSymbolicAggregateInputSource<'a> {
    source: &'a SourceProgram,
    declaration: usize,
    ordinal: usize,
    path: Vec<LoanPathStep>,
    mode: InputKind,
    fields: Vec<usize>,
    frame: o::CpuSymbolicSourceFrame,
    _selection: regions::Shape,
}

impl CpuSymbolicAggregateInputSource<'_> {
    pub(crate) fn source(&self) -> &SourceProgram {
        self.source
    }
    pub(crate) fn declaration(&self) -> usize {
        self.declaration
    }
    pub(crate) fn ordinal(&self) -> usize {
        self.ordinal
    }
    pub(crate) fn path(&self) -> &[LoanPathStep] {
        &self.path
    }
    pub(crate) fn mode(&self) -> InputKind {
        self.mode
    }
    pub(crate) fn fields(&self) -> &[usize] {
        &self.fields
    }
    pub(crate) fn frame(&self) -> &o::CpuSymbolicSourceFrame {
        &self.frame
    }
}

impl Lower<'_> {
    fn source_affine(value: &Value) -> bool {
        matches!(
            &value.data,
            Data::Record(_) | Data::Leaf(Leaf { copy: false, .. })
        )
    }

    // Call only inside begin_source_root_frame, after the actual frame exists,
    // before copying input Values into source_data_inputs or evaluating a node.
    fn bind_source_aggregate_inputs(
        &mut self,
        world: &mut World,
        modes: &[ParameterMode],
        declaration: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        #[allow(clippy::too_many_arguments)]
        fn bind(
            lower: &mut Lower<'_>,
            world: &mut World,
            value: &mut Value,
            ordinal: usize,
            mode: InputKind,
            declaration: usize,
            path: &mut Vec<LoanPathStep>,
            span: Span,
        ) -> Result<(), Diagnostic> {
            match &mut value.data {
                Data::Record(values) => {
                    let mut fields = Vec::new();
                    lower.reserve_nodes(&mut fields, values.len(), values.len(), span)?;
                    for (field, value) in values.iter_mut().enumerate() {
                        path.push(LoanPathStep::RecordField(field));
                        bind(lower, world, value, ordinal, mode, declaration, path, span)?;
                        path.pop();
                        if Lower::source_affine(value) {
                            fields.push((
                                field,
                                value
                                    .aggregate_root
                                    .as_ref()
                                    .ok_or_else(|| {
                                        error(
                                            "original affine input child lost its actual root",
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
                        path.len()
                            .saturating_add(fields.len())
                            .saturating_add(value.count()),
                        span,
                    )?;
                    let receipt = CpuSymbolicAggregateInputSource {
                        source: lower.source,
                        declaration,
                        ordinal,
                        path: path.clone(),
                        mode,
                        fields: fields.iter().map(|(field, _)| *field).collect(),
                        frame: lower.source_root_frame(world, span)?.clone(),
                        _selection: regions::Shape::of(value),
                    };
                    let root = world
                        .cursor
                        .actual_mut(span)?
                        .symbolic_cpu_aggregate_input_at(&receipt, &fields, &mut lower.budget)
                        .map_err(|cause| cursor_error(cause, span))?;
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
                Data::Copy | Data::Leaf(_) | Data::Control(_) => {}
            }
            Ok(())
        }
        let mut inputs = std::mem::take(&mut world.inputs);
        for (ordinal, (value, mode)) in inputs.iter_mut().zip(modes).enumerate() {
            if !Self::source_affine(value) {
                continue;
            }
            let kind = match mode {
                ParameterMode::Take => InputKind::Owned,
                ParameterMode::In => InputKind::Shared,
                ParameterMode::InOut => InputKind::Exclusive,
                ParameterMode::Copy => {
                    return Err(error(
                        "affine original input cannot acquire Copy authority",
                        span,
                    ));
                }
            };
            bind(
                self,
                world,
                value,
                ordinal,
                kind,
                declaration,
                &mut Vec::new(),
                span,
            )?;
        }
        // Entry stack aliases exactly these same bindings. Do not rebind twice.
        let stack = inputs
            .iter()
            .map(|value| self.clone_value(value, span))
            .collect::<Result<Vec<_>, _>>()?;
        world.inputs = inputs;
        world.stack = stack;
        Ok(())
    }
}
type SourceOpConstructor<'a> = (
    o::CpuRootPrimitive,
    &'a [(Vec<usize>, o::CpuRootOperand)],
    Option<&'a o::CpuSymbolicValueRoot>,
);
struct World {
    cursor: CpuSourceWorldCursor,
    stack: Vec<Value>,
    locals: BTreeMap<String, Value>,
    dead: bool,
    cpu_exit: Option<regions::WorkerExitKind>,
    cpu_call_exit: Option<regions::WorkerCallExit>,
    cpu_retirements: Vec<regions::WorkerRetirement>,
    inputs: Vec<Value>,
    entries: Vec<(usize, regions::Shape)>,
    blocked: bool,
    payloads: Vec<regions::PayloadFact>,
    pending_write: bool,
    cpu: regions::ControlRelationState,
    cpu_scopes: BTreeMap<String, regions::ControlScope>,
    cpu_original_walk: Option<CpuOriginalWorldWalk>,
    cpu_original_dispatch: Option<CpuOriginalDispatchToken>,
    cpu_bottom: Option<o::CpuSymbolicBottomWorldKey>,
}
struct CallSignature {
    inputs: Vec<Ty>,
    outputs: Vec<Ty>,
    modes: Vec<ParameterMode>,
    relations: Vec<Option<crate::ast::ResultLoan>>,
    declaration: usize,
    parameters: Vec<Ty>,
}
struct Lower<'a> {
    source: &'a SourceProgram,
    source_facts: Option<&'a super::CpuTemplateSourceFacts<'a>>,
    cpu_source_owner: Option<&'a std::sync::Arc<SourceProgram>>,
    source_imports: BTreeMap<usize, Ty>,
    limits: &'a Limits,
    solver: Solver,
    parameters: Vec<Ty>,
    budget: o::CursorBudget,
    resource_limits: o::VerificationLimits,
    next_place: u32,
    next_loan: u32,
    next_event: u64,
    next_region: u32,
    next_scalar: u64,
    region: Region,
    jobs: Vec<regions::Job>,
    sealed: bool,
    discovering: bool,
    discarded_safety: Vec<regions::Safety>,
    discarded_pending: bool,
    cpu_boundaries: Vec<regions::WorkerBoundary>,
    cpu_evaluating: Option<usize>,
    cpu_recording: bool,
    cpu_worker_boundary: bool,
    cpu_source_program: Option<o::CpuSymbolicSourceProgram>,
    cpu_source_declaration: Option<usize>,
    cpu_source_node: Option<o::CpuSymbolicRootNode>,
    cpu_source_subordinal: usize,
    cpu_worker_types: Vec<std::rc::Rc<regions::CpuPortableWorkerTypeEvidence>>,
    cpu_whole_helpers: cpu_whole_helper_hooks::CpuWholeHelperState,
    cpu_whole_completed_replay: Option<o::CpuSymbolicReplayEventReceipt>,
    cpu_original_traversals: Option<CpuOriginalTraversalOwner>,
    cpu_bottom_arena: Option<o::CpuSymbolicBottomArena<SourceBottomControl>>,
}
impl Lower<'_> {
    fn bind_source_root_program(
        &mut self,
        world: &mut World,
        declaration: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.cpu_source_program.is_none() {
            self.cpu_source_program = Some(
                o::CpuSymbolicSourceProgram::new(self.source, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?,
            );
        }
        let program = self.cpu_source_program.as_ref().ok_or_else(|| {
            error(
                "source root program lost its original checking session",
                span,
            )
        })?;
        world
            .cursor
            .actual_mut(span)?
            .bind_symbolic_cpu_original_source(program, self.source, declaration, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        self.cpu_source_declaration = Some(declaration);
        Ok(())
    }

    fn charge(&mut self, count: usize, span: Span) -> Result<(), Diagnostic> {
        self.budget
            .charge_metadata(
                count.saturating_add(1),
                count,
                count.saturating_mul(std::mem::size_of::<Value>().max(128)),
            )
            .map_err(|e| cursor_error(e, span))
    }
    fn event(&mut self, span: Span) -> Result<o::SourceEvent, Diagnostic> {
        let node = self.next_event;
        self.next_event = node
            .checked_add(1)
            .ok_or_else(|| error("symbolic event namespace exhausted", span))?;
        Ok(o::SourceEvent { node, event: 0 })
    }
    fn place(&mut self, span: Span) -> Result<Place, Diagnostic> {
        self.charge(1, span)?;
        let place = Place(self.next_place);
        self.next_place = self
            .next_place
            .checked_add(1)
            .ok_or_else(|| error("symbolic place namespace exhausted", span))?;
        Ok(place)
    }
    fn loan(&mut self, span: Span) -> Result<LoanId, Diagnostic> {
        self.charge(1, span)?;
        let loan = LoanId(self.next_loan);
        self.next_loan = self
            .next_loan
            .checked_add(1)
            .ok_or_else(|| error("symbolic loan namespace exhausted", span))?;
        Ok(loan)
    }
    // One actual slot write. Source CPU worlds route through the genuine source
    // action receipt, which also authorizes the Copy scalar binding that follows.
    #[allow(clippy::too_many_arguments)]
    fn cpu_install_slot_content(
        &mut self,
        world: &mut World,
        slot: Place,
        loan: Option<LoanId>,
        copy: bool,
        incoming: Option<Place>,
        replace: bool,
        scalar: Option<u64>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if world.dead || !world.cpu.source_root_frame_present() {
            let event = self.event(span)?;
            return world
                .cursor
                .actual_mut(span)?
                .symbolic_slot_init(
                    (slot, loan),
                    incoming,
                    replace,
                    event,
                    &self.resource_limits,
                    &mut self.budget,
                )
                .map_err(|cause| cursor_error(cause, span));
        }
        let event = self.cpu_whole_constructor_event(span)?;
        let node = self
            .cpu_source_node
            .as_ref()
            .ok_or_else(|| error("source slot installation lost its original AST node", span))?;
        let source = world
            .cursor
            .actual(span)?
            .symbolic_cpu_root_source(
                node,
                event,
                o::CpuRootPrimitive::Slot,
                self.cpu_source_subordinal,
                &mut self.budget,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        self.cpu_source_subordinal = self
            .cpu_source_subordinal
            .checked_add(1)
            .ok_or_else(|| error("source slot port namespace exhausted", span))?;
        let cursor = world.cursor.actual_mut(span)?;
        cursor
            .install_cpu_symbolic_slot(
                &source,
                slot,
                loan,
                incoming,
                replace,
                &self.resource_limits,
                &mut self.budget,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        if copy {
            let scalar = scalar.ok_or_else(|| {
                error(
                    "Copy slot installation lost its actual scalar producer",
                    span,
                )
            })?;
            cursor
                .bind_cpu_copy_slot_scalar(&source, slot, scalar, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
        }
        Ok(())
    }
    fn op(&mut self, world: &mut World, op: Op, span: Span) -> Result<(), Diagnostic> {
        self.op_event(world, op, span).map(|_| ())
    }
    fn op_event(
        &mut self,
        world: &mut World,
        op: Op,
        span: Span,
    ) -> Result<o::SourceEvent, Diagnostic> {
        self.op_event_with_constructor(world, op, None, span)
    }
    fn op_event_with_constructor(
        &mut self,
        world: &mut World,
        op: Op,
        constructor: Option<SourceOpConstructor<'_>>,
        span: Span,
    ) -> Result<o::SourceEvent, Diagnostic> {
        if matches!(op, Op::Allocate { .. }) {
            self.cpu_checkpoint(
                world,
                regions::WorkerExitKind::Failed,
                regions::WorkerBoundaryPhase::Preflight,
                span,
            )?;
            self.cpu_checkpoint(
                world,
                regions::WorkerExitKind::Domain,
                regions::WorkerBoundaryPhase::Preflight,
                span,
            )?;
        }
        if matches!(op, Op::DropIfLive { .. }) {
            self.cpu_checkpoint(
                world,
                regions::WorkerExitKind::Domain,
                regions::WorkerBoundaryPhase::Cleanup,
                span,
            )?;
        }
        self.cpu_op_event_without_checkpoint(world, &op, constructor, span)
    }
    // The execution half of an actual Op. Callers own its Failed/Domain/Cleanup
    // checkpoints (the owned helper Op PC emits them as separate phases).
    pub(super) fn cpu_op_event_without_checkpoint(
        &mut self,
        world: &mut World,
        op: &Op,
        constructor: Option<SourceOpConstructor<'_>>,
        span: Span,
    ) -> Result<o::SourceEvent, Diagnostic> {
        let constructor = constructor.or_else(|| {
            matches!(op, Op::Allocate { .. }).then_some((
                o::CpuRootPrimitive::Allocate,
                &[][..],
                None,
            ))
        });
        let event = if constructor.is_some() {
            self.cpu_whole_constructor_event(span)?
        } else {
            self.event(span)?
        };
        if !world.dead
            && world.cpu.source_root_frame_present()
            && let Some((primitive, inputs, payload_root)) = constructor
        {
            let node = self.cpu_source_node.as_ref().ok_or_else(|| {
                error(
                    "source allocation lacks its original constructor node",
                    span,
                )
            })?;
            let source = world
                .cursor
                .actual(span)?
                .symbolic_cpu_root_source(
                    node,
                    event,
                    primitive,
                    self.cpu_source_subordinal,
                    &mut self.budget,
                )
                .map_err(|cause| cursor_error(cause, span))?;
            self.cpu_source_subordinal = self
                .cpu_source_subordinal
                .checked_add(1)
                .ok_or_else(|| error("source constructor port namespace exhausted", span))?;
            let results = match &op {
                Op::Allocate { place, .. } => vec![(Vec::new(), *place)],
                Op::CallBoundary { results, .. } => results
                    .iter()
                    .enumerate()
                    .map(|(port, place)| (vec![port], *place))
                    .collect(),
                _ => {
                    return Err(error(
                        "source constructor requires its actual owning opcode",
                        span,
                    ));
                }
            };
            let (entries, bytes) = self
                .source_root_frame(world, span)?
                .copy_cost()
                .map_err(|cause| cursor_error(cause, span))?;
            self.budget
                .charge_metadata(entries, entries, bytes)
                .map_err(|cause| cursor_error(cause, span))?;
            let frame = self.source_root_frame(world, span)?.clone();
            world
                .cursor
                .actual_mut(span)?
                .execute_symbolic_cpu_owner_constructor_pack(
                    &source,
                    op,
                    &results,
                    inputs,
                    payload_root,
                    &frame,
                    &self.resource_limits,
                    &mut self.budget,
                )
                .map_err(|cause| cursor_error(cause, span))?;
        } else {
            world
                .cursor
                .actual_mut(span)?
                .apply_source(op, event, &self.resource_limits, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
        }
        if self.source.profile.is_cpu() {
            match &op {
                Op::Allocate { place, .. } | Op::Move { to: place, .. } => {
                    self.cpu_record_retirement(
                        world,
                        regions::WorkerRetirement::Owner {
                            place: *place,
                            region: self.region,
                        },
                        span,
                    )?;
                }
                Op::Borrow { loan, region, .. } => {
                    self.cpu_record_retirement(
                        world,
                        regions::WorkerRetirement::Loan {
                            loan: *loan,
                            region: *region,
                        },
                        span,
                    )?;
                }
                Op::CallBoundary { results, .. } => {
                    for place in results {
                        self.cpu_record_retirement(
                            world,
                            regions::WorkerRetirement::Owner {
                                place: *place,
                                region: self.region,
                            },
                            span,
                        )?;
                    }
                }
                Op::BeginRegion { region } => {
                    self.cpu_record_retirement(
                        world,
                        regions::WorkerRetirement::Region(*region),
                        span,
                    )?;
                }
                Op::EndRegion { region } => {
                    world.cpu_retirements.retain(|role| match role {
                        regions::WorkerRetirement::Owner { region: actual, .. }
                        | regions::WorkerRetirement::Loan { region: actual, .. }
                        | regions::WorkerRetirement::Aggregate { region: actual, .. }
                        | regions::WorkerRetirement::Control { region: actual, .. }
                        | regions::WorkerRetirement::Region(actual) => actual != region,
                        regions::WorkerRetirement::Scope(_) => true,
                    });
                }
                _ => {}
            }
        }
        if self.source.profile.is_cpu() {
            match *op {
                Op::Allocate { place, .. } => world.cpu.record_data_birth(place),
                Op::Move { from, to } => world.cpu.record_data_move(from, to),
                Op::Borrow { loan, region, .. } => world.cpu.record_loan_birth(loan, region),
                Op::CallBoundary { ref results, .. } => {
                    for place in results {
                        world.cpu.record_data_birth(*place);
                    }
                }
                _ => {}
            }
        }
        Ok(event)
    }
    fn constructor_places(
        &mut self,
        world: &World,
        value: &Value,
        span: Span,
    ) -> Result<Vec<(Vec<usize>, o::CpuRootOperand)>, Diagnostic> {
        if !self.source.profile.is_cpu() {
            return Ok(Vec::new());
        }
        fn append(
            lower: &mut Lower<'_>,
            world: &World,
            value: &Value,
            path: &mut Vec<usize>,
            output: &mut Vec<(Vec<usize>, o::CpuRootOperand)>,
            span: Span,
        ) -> Result<(), Diagnostic> {
            match &value.data {
                Data::Leaf(leaf) => {
                    let lens = world
                        .cursor
                        .actual(span)?
                        .symbolic_cpu_source_lens(leaf.place, leaf.loan, &mut lower.budget)
                        .map_err(|cause| cursor_error(cause, span))?;
                    let mut projection = Vec::new();
                    lower.reserve_nodes(
                        &mut projection,
                        lens.projection().len(),
                        lens.projection().len(),
                        span,
                    )?;
                    projection.extend_from_slice(lens.projection());
                    lower.reserve_nodes(output, 1, path.len().saturating_add(1), span)?;
                    output.push((
                        path.clone(),
                        o::CpuRootOperand {
                            place: leaf.place,
                            loan: leaf.loan,
                            projection,
                        },
                    ));
                }
                Data::Record(fields) => {
                    for (field, value) in fields.iter().enumerate() {
                        path.push(field);
                        append(lower, world, value, path, output, span)?;
                        path.pop();
                    }
                }
                Data::Copy | Data::Control(_) => {}
            }
            Ok(())
        }
        self.charge(value.count(), span)?;
        let mut output = Vec::new();
        append(self, world, value, &mut Vec::new(), &mut output, span)?;
        Ok(output)
    }
    fn ty(&mut self, expression: TypeExpr, span: Span) -> Result<Ty, Diagnostic> {
        self.solver.expression(expression, &self.parameters, span)
    }
    fn validate_data_body(&mut self, body: &Block, depth: usize) -> Result<(), Diagnostic> {
        if depth >= self.limits.max_depth.min(128) {
            return Err(error(
                "symbolic ownership body depth exhausted",
                body.first().map_or(Span::default(), |node| node.span),
            ));
        }
        for node in body {
            self.charge(1, node.span)?;
            match &node.kind {
                NodeKind::Cpu(operation) => {
                    if !self.source.profile.is_cpu() {
                        return Err(cpu_template_error(node.span));
                    }
                    match operation {
                        crate::ast::CpuOperation::Scope { body, .. } => {
                            self.validate_data_body(body, depth + 1)?
                        }
                        crate::ast::CpuOperation::Match { arms, .. } => {
                            for body in arms {
                                self.validate_data_body(body, depth + 1)?;
                            }
                        }
                        crate::ast::CpuOperation::Spawn { worker, .. } => {
                            universal_worker(
                                self.source,
                                &mut self.solver,
                                worker,
                                &self.parameters,
                                node.span,
                            )?;
                        }
                        crate::ast::CpuOperation::ChannelNew { payload, .. }
                        | crate::ast::CpuOperation::Channel { payload, .. } => {
                            let payload = self.ty(*payload, node.span)?;
                            self.solver.require_bounds(
                                payload,
                                CapabilitySet::single(TypeConstraint::Transfer),
                                node.span,
                            )?;
                        }
                        crate::ast::CpuOperation::Atomic { scalar, .. } => {
                            self.ty(*scalar, node.span)?;
                        }
                        crate::ast::CpuOperation::Join
                        | crate::ast::CpuOperation::Cancel { .. }
                        | crate::ast::CpuOperation::CancelCurrent
                        | crate::ast::CpuOperation::Cancelled
                        | crate::ast::CpuOperation::WaitCancelled
                        | crate::ast::CpuOperation::ErrorPropagate => {}
                    }
                }
                NodeKind::If {
                    then_body,
                    else_body,
                } => {
                    self.validate_data_body(then_body, depth + 1)?;
                    self.validate_data_body(else_body, depth + 1)?;
                }
                NodeKind::While { condition, body } => {
                    self.validate_data_body(condition, depth + 1)?;
                    self.validate_data_body(body, depth + 1)?;
                }
                NodeKind::SharedMatch {
                    success_body,
                    failure_body,
                    ..
                } => {
                    self.validate_data_body(success_body, depth + 1)?;
                    self.validate_data_body(failure_body, depth + 1)?;
                }
                NodeKind::VariantMatch { arms, .. } | NodeKind::VariantMatchExpr { arms, .. } => {
                    for (_, body) in arms {
                        self.validate_data_body(body, depth + 1)?;
                    }
                }
                NodeKind::FieldWith { body, .. }
                | NodeKind::FieldWithExpr { body, .. }
                | NodeKind::OctetWith { body, .. } => {
                    self.validate_data_body(body, depth + 1)?;
                }
                NodeKind::SharedOperation { .. }
                | NodeKind::VariantNewExpr { .. }
                | NodeKind::VariantNew { .. }
                | NodeKind::VariantTest { .. }
                | NodeKind::VariantPayload { .. }
                | NodeKind::OctetLiteral { .. }
                | NodeKind::OctetOperation(_)
                | NodeKind::FieldAction { .. }
                | NodeKind::FieldActionExpr { .. }
                | NodeKind::FieldBorrow { .. }
                | NodeKind::FieldBorrowExpr { .. }
                | NodeKind::RecordNewExpr(_)
                | NodeKind::RecordGetExpr { .. }
                | NodeKind::RecordNew(_)
                | NodeKind::RecordGet { .. }
                | NodeKind::GenericCall { .. }
                | NodeKind::Trap
                | NodeKind::Push(_)
                | NodeKind::Word(_)
                | NodeKind::ForeignCall(_)
                | NodeKind::Let(_) => {}
            }
        }
        Ok(())
    }
    fn scalar_id(&mut self, span: Span) -> Result<u64, Diagnostic> {
        self.charge(1, span)?;
        let id = self.next_scalar;
        self.next_scalar = id
            .checked_add(1)
            .ok_or_else(|| error("symbolic scalar provenance exhausted", span))?;
        Ok(id)
    }
    fn assign_scalars(&mut self, world: &mut World, span: Span) -> Result<(), Diagnostic> {
        fn assign(lower: &mut Lower<'_>, value: &mut Value, span: Span) -> Result<(), Diagnostic> {
            match &mut value.data {
                Data::Copy if value.scalar.is_none() => value.scalar = Some(lower.scalar_id(span)?),
                Data::Leaf(leaf) if leaf.copy && value.scalar.is_none() => {
                    value.scalar = Some(lower.scalar_id(span)?)
                }
                Data::Record(fields) => {
                    for field in fields {
                        assign(lower, field, span)?;
                    }
                }
                Data::Copy | Data::Leaf(_) | Data::Control(_) => {}
            }
            Ok(())
        }
        for value in &mut world.stack {
            assign(self, value, span)?;
        }
        Ok(())
    }
    fn read_copy_slot(
        &mut self,
        world: &mut World,
        storage: &Value,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let mut value = Value::scalar(storage.ty);
        value.original_type = storage.original_type.clone();
        if !self.source.profile.is_cpu() || world.dead || !world.cpu.source_root_frame_present() {
            value.scalar = storage.scalar;
            return Ok(value);
        }
        let Data::Leaf(leaf) = &storage.data else {
            return self.clone_value(storage, span);
        };
        if !leaf.copy || !leaf.slot {
            return Err(error(
                "Copy storage read requires its actual scalar field slot",
                span,
            ));
        }
        let receipt = world
            .cursor
            .actual(span)?
            .cpu_copy_slot_scalar(leaf.place, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let scalar = self.scalar_id(span)?;
        world
            .cursor
            .actual_mut(span)?
            .bind_symbolic_cpu_replayed_scalar(scalar, &receipt, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        value.scalar = Some(scalar);
        Ok(value)
    }
    fn join_pairs(left: &Value, right: &Value, pairs: &mut BTreeSet<(Place, Place)>) -> bool {
        match (&left.data, &right.data) {
            (Data::Copy, Data::Copy) => true,
            (Data::Leaf(left_leaf), Data::Leaf(right_leaf)) => {
                if left.root != right.root
                    || left.selection != right.selection
                    || left.ty != right.ty
                    || left.named != right.named
                    || left_leaf.slot != right_leaf.slot
                    || left_leaf.copy != right_leaf.copy
                    || left_leaf.origin != right_leaf.origin
                    || left_leaf.pin != right_leaf.pin
                    || left_leaf.payload_chain != right_leaf.payload_chain
                    || left_leaf.grounded != right_leaf.grounded
                {
                    return false;
                }
                match (left_leaf.loan, right_leaf.loan) {
                    (None, None) => {
                        if left_leaf.place != right_leaf.place {
                            pairs.insert((right_leaf.place, left_leaf.place));
                        }
                        true
                    }
                    _ => left_leaf == right_leaf,
                }
            }
            (Data::Record(left_fields), Data::Record(right_fields)) => {
                left.root == right.root
                    && left.selection == right.selection
                    && left.ty == right.ty
                    && left.named == right.named
                    && left_fields.len() == right_fields.len()
                    && left_fields
                        .iter()
                        .zip(right_fields)
                        .all(|(left, right)| Self::join_pairs(left, right, pairs))
            }
            _ => false,
        }
    }
    fn scalar_phi(
        &mut self,
        left: &mut Value,
        right: &Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        match (&mut left.data, &right.data) {
            (Data::Copy, Data::Copy) if left.scalar != right.scalar => {
                left.scalar = Some(self.scalar_id(span)?)
            }
            (Data::Record(left), Data::Record(right)) => {
                for (left, right) in left.iter_mut().zip(right) {
                    self.scalar_phi(left, right, span)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn cpu_world_count(world: &World) -> usize {
        world
            .cpu
            .source_state_count()
            .saturating_add(world.cpu_retirements.len())
            .saturating_add(world.cpu_scopes.keys().fold(0usize, |count, name| {
                count.saturating_add(1).saturating_add(name.len())
            }))
    }

    fn compact_worlds(&mut self, worlds: Vec<World>, span: Span) -> Result<Vec<World>, Diagnostic> {
        fn same_scalar_roots(left: &Value, right: &Value) -> bool {
            left.scalar == right.scalar
                && left.aggregate_root == right.aggregate_root
                && match (&left.data, &right.data) {
                    (Data::Record(left), Data::Record(right)) => {
                        left.len() == right.len()
                            && left
                                .iter()
                                .zip(right)
                                .all(|(left, right)| same_scalar_roots(left, right))
                    }
                    _ => true,
                }
        }
        let mut merged: Vec<World> = Vec::new();
        'next: for mut world in worlds {
            let cpu_count = if self.source.profile.is_cpu() {
                Self::cpu_world_count(&world)
            } else {
                0
            };
            for candidate in &mut merged {
                if self.source.profile.is_cpu() {
                    self.charge(
                        cpu_count.saturating_add(Self::cpu_world_count(candidate)),
                        span,
                    )?;
                }
                self.charge(
                    world
                        .stack
                        .iter()
                        .map(Value::count)
                        .sum::<usize>()
                        .saturating_add(world.locals.values().map(Value::count).sum::<usize>())
                        .saturating_add(world.inputs.iter().map(Value::count).sum::<usize>())
                        .saturating_add(
                            world
                                .entries
                                .iter()
                                .map(|(_, shape)| shape.count())
                                .sum::<usize>(),
                        )
                        .saturating_add(
                            world
                                .payloads
                                .iter()
                                .map(regions::PayloadFact::count)
                                .sum::<usize>(),
                        ),
                    span,
                )?;
                if candidate.dead != world.dead
                    || candidate.cpu_exit != world.cpu_exit
                    || candidate.cpu_call_exit != world.cpu_call_exit
                    || candidate.cpu_retirements != world.cpu_retirements
                    || self.source.profile.is_cpu()
                        && (candidate.cpu != world.cpu || candidate.cpu_scopes != world.cpu_scopes)
                    || self.source.profile.is_cpu()
                        && (!candidate
                            .stack
                            .iter()
                            .zip(&world.stack)
                            .all(|(left, right)| same_scalar_roots(left, right))
                            || !candidate
                                .locals
                                .values()
                                .zip(world.locals.values())
                                .all(|(left, right)| same_scalar_roots(left, right)))
                    || candidate.blocked != world.blocked
                    || candidate.pending_write != world.pending_write
                    || candidate.inputs != world.inputs
                    || candidate.entries != world.entries
                    || candidate.payloads != world.payloads
                    || candidate.stack.len() != world.stack.len()
                    || !candidate.locals.keys().eq(world.locals.keys())
                {
                    continue;
                }
                let mut pairs = BTreeSet::new();
                if !candidate
                    .stack
                    .iter()
                    .zip(&world.stack)
                    .all(|(left, right)| Self::join_pairs(left, right, &mut pairs))
                    || !candidate
                        .locals
                        .values()
                        .zip(world.locals.values())
                        .all(|(left, right)| Self::join_pairs(left, right, &mut pairs))
                {
                    continue;
                }
                let pairs = pairs.into_iter().collect::<Vec<_>>();
                if self.source.profile.is_cpu() {
                    let Some(capture) =
                        self.cpu_original_prepare_compaction(candidate, &mut world, span)?
                    else {
                        continue;
                    };
                    if let Some(receipt) = candidate
                        .cursor
                        .actual_mut(span)?
                        .join_original_walk_from(
                            world.cursor.actual(span)?,
                            &capture.frame,
                            &pairs,
                            &mut self.budget,
                        )
                        .map_err(|cause| cursor_error(cause, span))?
                    {
                        for (left, right) in candidate.stack.iter_mut().zip(&world.stack) {
                            self.scalar_phi(left, right, span)?;
                        }
                        for (left, right) in
                            candidate.locals.values_mut().zip(world.locals.values())
                        {
                            self.scalar_phi(left, right, span)?;
                        }
                        self.cpu_original_collect_compaction(
                            candidate, world, capture, receipt, span,
                        )?;
                        continue 'next;
                    }
                    continue;
                }
                if candidate
                    .cursor
                    .actual_mut(span)?
                    .join_from(world.cursor.actual(span)?, &pairs, &mut self.budget)
                    .map_err(|e| cursor_error(e, span))?
                {
                    for (left, right) in candidate.stack.iter_mut().zip(&world.stack) {
                        self.scalar_phi(left, right, span)?;
                    }
                    for (left, right) in candidate.locals.values_mut().zip(world.locals.values()) {
                        self.scalar_phi(left, right, span)?;
                    }
                    continue 'next;
                }
            }
            self.push_world(&mut merged, world, span)?;
        }
        Ok(merged)
    }
    fn clone_value(&mut self, value: &Value, span: Span) -> Result<Value, Diagnostic> {
        fn charge_roots(
            lower: &mut Lower<'_>,
            value: &Value,
            span: Span,
        ) -> Result<(), Diagnostic> {
            if let Some(root) = &value.aggregate_root {
                let (entries, bytes) = root
                    .copy_cost()
                    .map_err(|cause| cursor_error(cause, span))?;
                lower
                    .budget
                    .charge_metadata(entries, entries, bytes)
                    .map_err(|cause| cursor_error(cause, span))?;
            }
            if let Data::Record(fields) = &value.data {
                for field in fields {
                    charge_roots(lower, field, span)?;
                }
            }
            Ok(())
        }
        charge_roots(self, value, span)?;
        self.charge(value.count(), span)?;
        Ok(value.clone())
    }
    fn leaves(&mut self, value: &Value, span: Span) -> Result<Vec<Leaf>, Diagnostic> {
        self.charge(value.count(), span)?;
        let mut output = Vec::new();
        value.leaves(&mut output);
        Ok(output)
    }
    fn clone_locals(
        &mut self,
        locals: &BTreeMap<String, Value>,
        span: Span,
    ) -> Result<BTreeMap<String, Value>, Diagnostic> {
        self.charge(locals.values().map(Value::count).sum(), span)?;
        self.budget
            .charge_metadata(0, 0, locals.keys().map(String::len).sum())
            .map_err(|e| cursor_error(e, span))?;
        Ok(locals.clone())
    }
    fn fork(&mut self, world: &World, span: Span) -> Result<World, Diagnostic> {
        if self.source.profile.is_cpu() {
            self.charge(Self::cpu_world_count(world), span)?;
        }
        self.charge(
            world
                .stack
                .iter()
                .chain(&world.inputs)
                .map(Value::count)
                .sum::<usize>()
                .saturating_add(
                    world
                        .entries
                        .iter()
                        .map(|(_, shape)| shape.count())
                        .sum::<usize>(),
                )
                .saturating_add(
                    world
                        .payloads
                        .iter()
                        .map(regions::PayloadFact::count)
                        .sum::<usize>(),
                ),
            span,
        )?;
        let locals = self.clone_locals(&world.locals, span)?;
        let cpu_bottom = self.cpu_bottom_fork_key(world, span)?;
        let mut child = World {
            cursor: world
                .cursor
                .fork(&mut self.budget)
                .map_err(|e| cursor_error(e, span))?,
            stack: world.stack.clone(),
            locals,
            dead: world.dead,
            cpu_exit: world.cpu_exit,
            cpu_call_exit: world.cpu_call_exit.clone(),
            cpu_retirements: world.cpu_retirements.clone(),
            inputs: world.inputs.clone(),
            blocked: world.blocked,
            pending_write: world.pending_write,
            entries: world.entries.clone(),
            payloads: world.payloads.clone(),
            cpu: world.cpu.clone(),
            cpu_scopes: world.cpu_scopes.clone(),
            cpu_original_walk: world
                .cpu_original_walk
                .as_ref()
                .map(|walk| walk.fork(&mut self.budget))
                .transpose()
                .map_err(|cause| cursor_error(cause, span))?,
            cpu_original_dispatch: None,
            cpu_bottom,
        };
        self.cpu_original_fork_dispatch(world, &mut child, span)?;
        Ok(child)
    }
    fn pop(&mut self, world: &mut World, span: Span) -> Result<Value, Diagnostic> {
        world
            .stack
            .pop()
            .or_else(|| world.dead.then(|| Value::scalar(None)))
            .ok_or_else(|| error("symbolic ownership stack underflow", span))
    }
    // Copy fields inside affine records still require storage-permission tokens.
    // Those tokens are not guest owners or concrete type representatives.
    fn layout(
        &mut self,
        ty: Ty,
        storage: bool,
        depth: usize,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        self.charge(1, span)?;
        if depth >= self.limits.max_depth.min(128) {
            return Err(error("symbolic ownership layout depth exhausted", span));
        }
        if self.solver.control_parts(ty, span)?.is_some() {
            if storage {
                return Err(error(
                    "a control cannot inhabit ordinary data storage",
                    span,
                ));
            }
            return Ok(Value {
                ty: Some(ty),
                original_type: None,
                data: Data::Control(regions::ControlValue {
                    identity: None,
                    alternative: None,
                    pending: None,
                }),
                aggregate_root: None,
                bottom_metadata: None,
                bottom_aggregate_root: None,
                named: false,
                scalar: None,
                root: regions::Term::Pending,
                selection: None,
            });
        }
        let copy = self.solver.proves_copy(ty, span)?;
        if copy {
            if !storage {
                return Ok(Value::scalar(Some(ty)));
            }
        } else if let Some(fields) = self.solver.symbolic_fields(ty, span)? {
            let mut values = Vec::new();
            for field in fields {
                values.push(self.layout(field, true, depth + 1, span)?);
            }
            return Ok(Value {
                ty: Some(ty),
                original_type: None,
                data: Data::Record(values),
                aggregate_root: None,
                bottom_metadata: None,
                bottom_aggregate_root: None,
                named: false,
                scalar: None,
                root: Lifetime::FunctionRoot.into(),
                selection: None,
            });
        }
        let place = self.place(span)?;
        Ok(Value {
            ty: Some(ty),
            original_type: None,
            data: Data::Leaf(Leaf {
                place,
                loan: None,
                origin: None,
                inherited_origin: None,
                source_lens: None,
                slot: storage,
                copy,
                pin: Some(regions::PayloadKey {
                    root: place,
                    birth: 0,
                    path: Vec::new(),
                }),
                payload_chain: Vec::new(),
                grounded: true,
            }),
            aggregate_root: None,
            bottom_metadata: None,
            bottom_aggregate_root: None,
            named: false,
            scalar: None,
            root: Lifetime::FunctionRoot.into(),
            selection: None,
        })
    }
    fn cpu_allocate_value_body(
        &mut self,
        world: &mut World,
        ty: Ty,
        storage: bool,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let mut value = self.layout(ty, storage, 0, span)?;
        for leaf in self.leaves(&value, span)? {
            self.op(
                world,
                Op::Allocate {
                    place: leaf.place,
                    region: Region(0),
                    capabilities: OPAQUE,
                },
                span,
            )?;
        }
        self.register_slots(world, &value, false, span)?;
        if !world.dead
            && world.cpu.source_root_frame_present()
            && matches!(&value.data, Data::Leaf(Leaf { copy: false, .. }))
        {
            self.source_value_root(world, &mut value, span)?;
        }
        Ok(value)
    }
    fn cpu_allocate_constructor_body(
        &mut self,
        world: &mut World,
        ty: Ty,
        primitive: o::CpuRootPrimitive,
        inputs: &[(Vec<usize>, o::CpuRootOperand)],
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let mut value = self.layout(ty, false, 0, span)?;
        for leaf in self.leaves(&value, span)? {
            self.op_event_with_constructor(
                world,
                Op::Allocate {
                    place: leaf.place,
                    region: Region(0),
                    capabilities: OPAQUE,
                },
                Some((primitive, inputs, None)),
                span,
            )?;
        }
        self.register_slots(world, &value, false, span)?;
        if !world.dead
            && world.cpu.source_root_frame_present()
            && matches!(&value.data, Data::Leaf(Leaf { copy: false, .. }))
        {
            self.source_value_root(world, &mut value, span)?;
        }
        Ok(value)
    }
    fn cpu_register_slots_body(
        &mut self,
        world: &mut World,
        value: &Value,
        empty: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        for leaf in self.leaves(value, span)? {
            if leaf.slot {
                let event = self.event(span)?;
                let result = if empty {
                    world.cursor.actual_mut(span)?.register_empty_symbolic_slot(
                        leaf.place,
                        leaf.copy,
                        event,
                        &self.resource_limits,
                        &mut self.budget,
                    )
                } else {
                    world.cursor.actual_mut(span)?.register_symbolic_slot(
                        leaf.place,
                        leaf.copy,
                        event,
                        &self.resource_limits,
                        &mut self.budget,
                    )
                };
                result.map_err(|e| cursor_error(e, span))?;
            }
        }
        Ok(())
    }
    fn empty_storage(
        &mut self,
        world: &mut World,
        ty: Ty,
        fields: &[Value],
        lifetime: regions::Term,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let mut value = self.layout(ty, true, 0, span)?;
        Self::copy_field_selections(&mut value, fields);
        for leaf in self.leaves(&value, span)? {
            self.op_event_with_constructor(
                world,
                Op::Allocate {
                    place: leaf.place,
                    region: Region(0),
                    capabilities: OPAQUE,
                },
                Some((o::CpuRootPrimitive::Aggregate, &[], None)),
                span,
            )?;
        }
        self.set_lifetime(world, &mut value, lifetime, span)?;
        self.register_slots(world, &value, true, span)?;
        Ok(value)
    }
    fn cpu_take_storage_body(
        &mut self,
        world: &mut World,
        storage: &Value,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        match &storage.data {
            Data::Control(_) => Err(error("control cannot be extracted from a data field", span)),
            Data::Copy => self.clone_value(storage, span),
            Data::Record(fields) => self.take_record_storage_physical(world, storage, fields, span),
            Data::Leaf(leaf) => {
                if !leaf.grounded
                    && (leaf.loan.is_some() || world.cursor.actual(span)?.is_borrowed(leaf.place))
                {
                    world.pending_write = true;
                    world.blocked = true;
                }
                if !leaf.slot {
                    return Err(error(
                        "field extraction requires a genuine mutable storage slot",
                        span,
                    ));
                }
                let output = if leaf.copy {
                    None
                } else {
                    Some(self.place(span)?)
                };
                let copy_value = if leaf.copy {
                    Some(self.read_copy_slot(world, storage, span)?)
                } else {
                    None
                };
                self.cpu_checkpoint(
                    world,
                    regions::WorkerExitKind::Failed,
                    regions::WorkerBoundaryPhase::Preflight,
                    span,
                )?;
                self.cpu_checkpoint(
                    world,
                    regions::WorkerExitKind::Domain,
                    regions::WorkerBoundaryPhase::Preflight,
                    span,
                )?;
                let event = self.event(span)?;
                world
                    .cursor
                    .actual_mut(span)?
                    .symbolic_slot_take(
                        leaf.place,
                        leaf.loan,
                        output,
                        event,
                        &self.resource_limits,
                        &mut self.budget,
                    )
                    .map_err(|e| cursor_error(e, span))?;
                if let Some(place) = output {
                    self.cpu_record_retirement(
                        world,
                        regions::WorkerRetirement::Owner {
                            place,
                            region: self.region,
                        },
                        span,
                    )?;
                }
                self.cpu_checkpoint(
                    world,
                    regions::WorkerExitKind::Domain,
                    regions::WorkerBoundaryPhase::Committed,
                    span,
                )?;
                let source_lens = if !world.dead && world.cpu.source_root_frame_present() {
                    output
                        .map(|place| {
                            world
                                .cursor
                                .actual(span)?
                                .symbolic_cpu_source_lens(place, None, &mut self.budget)
                                .map_err(|cause| cursor_error(cause, span))
                        })
                        .transpose()?
                } else {
                    None
                };
                Ok(if let Some(place) = output {
                    Value {
                        ty: storage.ty,
                        original_type: storage.original_type.clone(),
                        data: Data::Leaf(Leaf {
                            place,
                            loan: None,
                            origin: None,
                            inherited_origin: leaf.inherited_origin.clone(),
                            source_lens,
                            slot: false,
                            copy: false,
                            pin: leaf.pin.clone(),
                            payload_chain: leaf.payload_chain.clone(),
                            grounded: leaf.grounded,
                        }),
                        aggregate_root: storage.aggregate_root.clone(),
                        bottom_metadata: None,
                        bottom_aggregate_root: None,
                        named: false,
                        scalar: None,
                        root: storage.root,
                        selection: storage.selection.clone(),
                    }
                } else {
                    copy_value.ok_or_else(|| {
                        error("Copy slot take lost its actual scalar receipt", span)
                    })?
                })
            }
        }
    }
    fn cpu_initialize_storage_body(
        &mut self,
        world: &mut World,
        storage: &Value,
        incoming: Value,
        replace: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if let (Some(expected), Some(actual)) = (storage.ty, incoming.ty) {
            self.solver.unify_type(actual, expected, span)?;
        }
        let mut pending = false;
        if !matches!(incoming.data, Data::Copy) {
            let retained = self.owner_lifetime(world, storage, span)?;
            let term = self.owner_lifetime(world, &incoming, span)?;
            pending = term == regions::Term::Pending;
            self.equal_lifetimes(world, retained, term, span)?;
        }
        match (&storage.data, incoming.data) {
            (Data::Copy, Data::Copy) => Ok(()),
            (Data::Record(slots), Data::Record(values)) if slots.len() == values.len() => {
                for (slot, incoming) in slots.iter().zip(values) {
                    self.initialize_storage(world, slot, incoming, replace, span)?;
                }
                Ok(())
            }
            (Data::Leaf(slot), data) if slot.slot => {
                if !slot.grounded
                    && (slot.loan.is_some() || world.cursor.actual(span)?.is_borrowed(slot.place))
                {
                    world.pending_write = true;
                    world.blocked = true;
                }
                let incoming = Value {
                    ty: incoming.ty,
                    original_type: incoming.original_type,
                    data,
                    aggregate_root: incoming.aggregate_root,
                    bottom_metadata: incoming.bottom_metadata,
                    bottom_aggregate_root: incoming.bottom_aggregate_root,
                    named: false,
                    scalar: incoming.scalar,
                    root: incoming.root,
                    selection: incoming.selection,
                };
                let selection = incoming.selection.clone();
                let (pin, chain) = match &incoming.data {
                    Data::Leaf(leaf) => (leaf.pin.clone(), leaf.payload_chain.clone()),
                    _ => (None, Vec::new()),
                };
                let scalar = incoming.scalar;
                let place = if slot.copy {
                    None
                } else {
                    let value = match &incoming.data {
                        Data::Leaf(leaf) if leaf.loan.is_some() => {
                            return Err(error(
                                "slot initialization cannot own a borrowed value",
                                span,
                            ));
                        }
                        Data::Leaf(leaf) if leaf.slot => {
                            let value = self.take_storage(world, &incoming, span)?;
                            self.retire_physical(world, &incoming, false, span)?;
                            value
                        }
                        Data::Leaf(_) => incoming,
                        _ => {
                            return Err(error(
                                "affine slot initialization requires one exact content owner",
                                span,
                            ));
                        }
                    };
                    let Data::Leaf(owner) = value.data else {
                        return Err(error("slot content owner is absent", span));
                    };
                    Some(owner.place)
                };
                self.cpu_checkpoint(
                    world,
                    regions::WorkerExitKind::Failed,
                    regions::WorkerBoundaryPhase::Preflight,
                    span,
                )?;
                self.cpu_checkpoint(
                    world,
                    regions::WorkerExitKind::Domain,
                    regions::WorkerBoundaryPhase::Preflight,
                    span,
                )?;
                self.cpu_install_slot_content(
                    world, slot.place, slot.loan, slot.copy, place, replace, scalar, span,
                )?;
                self.refresh_storage_selection(
                    world,
                    slot.place,
                    &selection,
                    pending,
                    (pin.as_ref(), &chain),
                    span,
                )?;
                self.cpu_checkpoint(
                    world,
                    regions::WorkerExitKind::Domain,
                    regions::WorkerBoundaryPhase::Committed,
                    span,
                )
            }
            _ => Err(error(
                "symbolic slot initialization structure mismatch",
                span,
            )),
        }
    }
    fn cpu_read_value_body(
        &mut self,
        world: &mut World,
        value: &Value,
        kind: AccessKind,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if let Data::Control(control) = &value.data {
            let identity = control
                .identity
                .ok_or_else(|| error("control has no bound affine identity", span))?;
            world
                .cpu
                .access(identity, kind == AccessKind::Write, span)?;
            return Ok(());
        }
        self.source_check_value_root(world, value, kind == AccessKind::Write, span)?;
        for leaf in self.leaves(value, span)? {
            if kind == AccessKind::Write
                && !leaf.grounded
                && (leaf.loan.is_some() || world.cursor.actual(span)?.is_borrowed(leaf.place))
            {
                world.pending_write = true;
                world.blocked = true;
            }
            self.op(
                world,
                if let Some(loan) = leaf.loan {
                    Op::AccessLoan { loan, kind }
                } else {
                    Op::Access {
                        place: leaf.place,
                        kind,
                    }
                },
                span,
            )?;
        }
        Ok(())
    }
    fn live(&mut self, world: &mut World, value: &Value, span: Span) -> Result<(), Diagnostic> {
        if let Data::Control(control) = &value.data {
            world.cpu.entry(
                control
                    .identity
                    .ok_or_else(|| error("control has no bound affine identity", span))?,
                span,
            )?;
            return Ok(());
        }
        if world.cpu.source_root_frame_present() {
            if let Some(root) = &value.aggregate_root {
                world
                    .cursor
                    .actual(span)?
                    .check_symbolic_cpu_logical_binding(root, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?;
            } else if matches!(value.data, Data::Record(_)) {
                return Err(error(
                    "record liveness lost its authentic logical binding",
                    span,
                ));
            }
        }
        for leaf in self.leaves(value, span)? {
            if let Some(loan) = leaf.loan {
                world
                    .cursor
                    .actual(span)?
                    .check_symbolic_loan_live(loan, &mut self.budget)
                    .map_err(|e| cursor_error(e, span))?;
            } else {
                self.op(world, Op::CheckLive { place: leaf.place }, span)?;
            }
        }
        Ok(())
    }
    fn require_owned(
        &mut self,
        world: &World,
        value: &Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if let Data::Control(control) = &value.data {
            let identity = control
                .identity
                .ok_or_else(|| error("control has no bound affine identity", span))?;
            if world.cpu.entry(identity, span)?.mode != ParameterMode::Take {
                return Err(error(
                    "consuming a control requires its exact owning obligation",
                    span,
                ));
            }
            return Ok(());
        }
        if let Some(root) = &value.aggregate_root
            && root.mode() != InputKind::Owned
        {
            return Err(error(
                "consuming a logical aggregate requires its actual owner",
                span,
            ));
        }
        for leaf in self.leaves(value, span)? {
            if leaf.loan.is_some() || world.cursor.actual(span)?.is_borrowed(leaf.place) {
                return Err(error(
                    "consuming shared operation requires an actual owned obligation",
                    span,
                ));
            }
        }
        Ok(())
    }
    fn move_value_physical(
        &mut self,
        world: &mut World,
        mut value: Value,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        match &mut value.data {
            Data::Control(control) => {
                let identity = control
                    .identity
                    .ok_or_else(|| error("control has no bound affine identity", span))?;
                control.identity = Some(world.cpu.move_control(identity, span)?);
            }
            Data::Copy => {}
            Data::Record(fields) => {
                for field in fields {
                    let previous = self.clone_value(field, span)?;
                    *field = self.move_value_physical(world, previous, span)?;
                }
            }
            Data::Leaf(leaf) => {
                if let Some(from) = leaf.loan {
                    let to = self.loan(span)?;
                    let event = self.event(span)?;
                    world
                        .cursor
                        .actual_mut(span)?
                        .move_symbolic_loan(
                            from,
                            to,
                            event,
                            &self.resource_limits,
                            &mut self.budget,
                        )
                        .map_err(|e| cursor_error(e, span))?;
                    self.cpu_record_moved_loan_retirement(world, from, to, span)?;
                    if let Some(birth) = world.cpu.loan_births.get(&from).copied() {
                        world.cpu.loan_births.insert(to, birth);
                    }
                    leaf.loan = Some(to);
                    if !world.dead && world.cpu.source_root_frame_present() {
                        leaf.source_lens = Some(
                            world
                                .cursor
                                .actual(span)?
                                .symbolic_cpu_source_lens(leaf.place, Some(to), &mut self.budget)
                                .map_err(|cause| cursor_error(cause, span))?,
                        );
                    }
                } else if world.cursor.actual(span)?.is_borrowed(leaf.place) {
                    let loan = self.loan(span)?;
                    let kind = leaf
                        .origin
                        .as_ref()
                        .map_or(LoanKind::Shared, |origin| origin.permission);
                    self.op(
                        world,
                        Op::Borrow {
                            loan,
                            place: leaf.place,
                            kind,
                            region: self.region,
                        },
                        span,
                    )?;
                    leaf.loan = Some(loan);
                } else {
                    let to = self.place(span)?;
                    self.op(
                        world,
                        Op::Move {
                            from: leaf.place,
                            to,
                        },
                        span,
                    )?;
                    leaf.place = to;
                }
            }
        }
        value.named = false;
        Ok(value)
    }
    fn retire_physical(
        &mut self,
        world: &mut World,
        value: &Value,
        conditional: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if let Data::Control(control) = &value.data {
            let identity = control
                .identity
                .ok_or_else(|| error("control has no bound affine identity", span))?;
            if conditional && world.cpu.entry(identity, span).is_err() {
                return Ok(());
            }
            return self.cpu_retire_control(world, control, conditional, span);
        }
        let mut leaves = self.leaves(value, span)?;
        leaves.sort_by_key(|leaf| std::cmp::Reverse(leaf.loan));
        for leaf in leaves {
            if let Some(loan) = leaf.loan {
                let event = self.event(span)?;
                world
                    .cursor
                    .actual_mut(span)?
                    .end_symbolic_loan_if_live(loan, event, &self.resource_limits, &mut self.budget)
                    .map_err(|e| cursor_error(e, span))?;
            } else if !world.cursor.actual(span)?.is_borrowed(leaf.place) {
                self.op(
                    world,
                    if conditional {
                        Op::DropIfLive { place: leaf.place }
                    } else {
                        Op::Drop { place: leaf.place }
                    },
                    span,
                )?;
            }
        }
        Ok(())
    }
    fn temporary(
        &mut self,
        world: &mut World,
        value: &Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !value.named {
            self.retire(world, value, true, span)?;
        }
        Ok(())
    }
    fn borrow_leaf(
        &mut self,
        world: &mut World,
        source: &Leaf,
        kind: LoanKind,
        region: Region,
        span: Span,
    ) -> Result<Leaf, Diagnostic> {
        self.charge(
            source
                .origin
                .as_ref()
                .map_or(1, |origin| origin.path.len().saturating_add(1)),
            span,
        )?;
        let loan = self.loan(span)?;
        if let Some(parent) = source.loan {
            let event = self.event(span)?;
            world
                .cursor
                .actual_mut(span)?
                .borrow_symbolic_child(
                    parent,
                    (loan, kind),
                    region,
                    event,
                    &self.resource_limits,
                    &mut self.budget,
                )
                .map_err(|e| cursor_error(e, span))?;
        } else {
            self.op(
                world,
                Op::Borrow {
                    loan,
                    place: source.place,
                    kind,
                    region,
                },
                span,
            )?;
        }
        if self.source.profile.is_cpu() {
            world.cpu.record_loan_birth(loan, region);
            self.cpu_record_retirement(
                world,
                regions::WorkerRetirement::Loan { loan, region },
                span,
            )?;
        }
        let source_lens = if !world.dead && world.cpu.source_root_frame_present() {
            Some(
                world
                    .cursor
                    .actual(span)?
                    .symbolic_cpu_source_lens(source.place, Some(loan), &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?,
            )
        } else {
            None
        };
        Ok(Leaf {
            place: source.place,
            loan: Some(loan),
            origin: source.origin.clone(),
            inherited_origin: source.inherited_origin.clone(),
            source_lens,
            slot: source.slot,
            copy: source.copy,
            pin: source.pin.clone(),
            payload_chain: source.payload_chain.clone(),
            grounded: source.grounded,
        })
    }
    fn borrow_value_physical(
        &mut self,
        world: &mut World,
        source: &Value,
        kind: LoanKind,
        region: Region,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        if matches!(&source.data, Data::Leaf(Leaf { copy: true, .. })) {
            return self.read_copy_slot(world, source, span);
        }
        let data = match &source.data {
            Data::Control(control) => {
                let identity = control
                    .identity
                    .ok_or_else(|| error("control has no bound affine identity", span))?;
                let mode = if kind == LoanKind::Exclusive {
                    ParameterMode::InOut
                } else {
                    ParameterMode::In
                };
                let identity = world.cpu.borrow_control(identity, mode, span)?;
                let mut control = control.clone();
                control.identity = Some(identity);
                Data::Control(control)
            }
            Data::Copy => Data::Copy,
            Data::Leaf(leaf) => Data::Leaf(self.borrow_leaf(world, leaf, kind, region, span)?),
            Data::Record(fields) => {
                let mut result = Vec::new();
                for field in fields {
                    result.push(self.borrow_value_physical(world, field, kind, region, span)?);
                }
                Data::Record(result)
            }
        };
        Ok(Value {
            ty: source.ty,
            original_type: source.original_type.clone(),
            data,
            aggregate_root: None,
            bottom_metadata: None,
            bottom_aggregate_root: None,
            named: false,
            scalar: source.scalar,
            root: source.root,
            selection: source.selection.clone(),
        })
    }
    fn cpu_project_payload_body(
        &mut self,
        world: &mut World,
        receiver: &Value,
        ty: Ty,
        family: SharedHandleFamily,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        self.solver.prove_payload_access(ty, span)?;
        self.read(world, receiver, AccessKind::Read, span)?;
        if self.solver.proves_copy(ty, span)? {
            return Ok(Value::scalar(Some(ty)));
        }
        let leaves = self.leaves(receiver, span)?;
        let root = leaves
            .first()
            .filter(|_| leaves.len() == 1)
            .ok_or_else(|| error("shared payload requires one exact symbolic handle", span))?;
        let key = Self::payload_key(root, family);
        let shape = world
            .payloads
            .iter()
            .find(|fact| fact.key == key)
            .ok_or_else(|| error("payload projection has no joint selected alternative", span))?;
        self.charge(shape.count(), span)?;
        let shape = shape.shape.clone();
        let mut value = self.selected_layout(ty, &shape, 0, span)?;
        self.charge(
            root.origin
                .as_ref()
                .map_or(1, |origin| origin.path.len().saturating_add(1)),
            span,
        )?;
        let mut origin = root.origin.clone();
        if let Some(origin) = &mut origin {
            origin.path.push(LoanPathStep::SharedPayload { family });
        }
        let mut inherited_origin = root.inherited_origin.clone();
        if inherited_origin.is_none() {
            inherited_origin = world
                .cursor
                .actual(span)?
                .cpu_inherited_origin(root.place, &mut self.budget)
                .map_err(|error| cursor_error(error, span))?;
        }
        if let Some(origin) = &mut inherited_origin {
            origin
                .projection
                .push(LoanPathStep::SharedPayload { family });
        }
        let mut chain = root.payload_chain.clone();
        if let Some(origin) = &origin {
            chain.push(regions::PayloadLink {
                path: origin.path.clone(),
                key: key.clone(),
            });
        }
        self.project_leaves(
            world,
            &mut value,
            root,
            (origin, Some(key), inherited_origin),
            &chain,
            span,
        )?;
        Ok(value)
    }
    fn project_leaves(
        &mut self,
        world: &mut World,
        target: &mut Value,
        parent: &Leaf,
        (origin, pin, inherited_origin): (
            Option<Origin>,
            Option<regions::PayloadKey>,
            Option<o::CpuInheritedOrigin>,
        ),
        chain: &[regions::PayloadLink],
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.charge(
            pin.as_ref()
                .map_or(0, regions::PayloadKey::count)
                .saturating_add(chain.iter().map(regions::PayloadLink::count).sum::<usize>()),
            span,
        )?;
        target.root = world
            .cursor
            .actual(span)?
            .symbolic_lifetime_maybe(parent.place, &mut self.budget)
            .map_err(|e| cursor_error(e, span))?
            .into();
        match &mut target.data {
            Data::Copy => {}
            Data::Control(_) => {
                return Err(error("control cannot become shared payload data", span));
            }
            Data::Leaf(leaf) => {
                let copy = leaf.copy;
                *leaf = self.borrow_leaf(world, parent, LoanKind::Shared, self.region, span)?;
                leaf.origin = origin;
                leaf.inherited_origin = inherited_origin;
                leaf.slot = false;
                leaf.copy = copy;
                leaf.pin = pin;
                leaf.payload_chain = chain.to_vec();
            }
            Data::Record(fields) => {
                for (index, field) in fields.iter_mut().enumerate() {
                    self.charge(
                        origin
                            .as_ref()
                            .map_or(1, |origin| origin.path.len().saturating_add(1)),
                        span,
                    )?;
                    let mut child_origin = origin.clone();
                    if let Some(origin) = &mut child_origin {
                        origin.path.push(LoanPathStep::RecordField(index));
                    }
                    let mut child_inherited = inherited_origin.clone();
                    if let Some(origin) = &mut child_inherited {
                        origin.projection.push(LoanPathStep::RecordField(index));
                    }
                    let mut child_pin = pin.clone();
                    if let Some(pin) = &mut child_pin {
                        pin.path.push(LoanPathStep::RecordField(index));
                    }
                    self.project_leaves(
                        world,
                        field,
                        parent,
                        (child_origin, child_pin, child_inherited),
                        chain,
                        span,
                    )?;
                }
            }
        }
        Ok(())
    }
    fn field(&mut self, value: &Value, index: usize, span: Span) -> Result<Value, Diagnostic> {
        match &value.data {
            Data::Control(_) => Err(error("controls have no ordinary data fields", span)),
            Data::Record(fields) => self.clone_value(
                fields
                    .get(index)
                    .ok_or_else(|| error("symbolic record field ordinal is invalid", span))?,
                span,
            ),
            Data::Copy | Data::Leaf(Leaf { copy: true, .. }) => {
                let ty = value
                    .ty
                    .ok_or_else(|| error("record type identity is absent", span))?;
                let fields = self
                    .solver
                    .symbolic_fields(ty, span)?
                    .ok_or_else(|| error("expected symbolic record", span))?;
                Ok(Value::scalar(Some(*fields.get(index).ok_or_else(
                    || error("invalid symbolic field ordinal", span),
                )?)))
            }
            Data::Leaf(_) => Err(error(
                "opaque generic payload has no universally known record fields",
                span,
            )),
        }
    }
    fn signature(
        &mut self,
        name: &str,
        arguments: Option<&[TypeExpr]>,
        span: Span,
    ) -> Result<CallSignature, Diagnostic> {
        let source = self.source;
        self.budget
            .charge_metadata(
                source
                    .declarations
                    .len()
                    .saturating_mul(name.len().saturating_add(1)),
                0,
                0,
            )
            .map_err(|e| cursor_error(e, span))?;
        let (declaration_ordinal, declaration) = source
            .declarations
            .iter()
            .enumerate()
            .find(|(_, declaration)| match declaration {
                Declaration::Function(function) => function.name == name,
                Declaration::GenericWord(word) => word.name == name,
            })
            .ok_or_else(|| error("symbolic callee is absent", span))?;
        match declaration {
            Declaration::Function(function) => {
                if let Some(source_facts) = self.source_facts {
                    let interface = source_facts.function_types(source, declaration_ordinal)?;
                    self.charge(
                        interface
                            .inputs()
                            .len()
                            .saturating_add(interface.outputs().len()),
                        span,
                    )?;
                    let inputs = interface
                        .inputs()
                        .iter()
                        .map(|sort| {
                            self.solver.import_frozen_sort_instantiated(
                                source_facts.rows(),
                                *sort,
                                &mut self.source_imports,
                                &[],
                                span,
                            )
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    let outputs = interface
                        .outputs()
                        .iter()
                        .map(|sort| {
                            self.solver.import_frozen_sort_instantiated(
                                source_facts.rows(),
                                *sort,
                                &mut self.source_imports,
                                &[],
                                span,
                            )
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    let modes = (0..inputs.len())
                        .map(|ordinal| {
                            interface.input_mode(ordinal).ok_or_else(|| {
                                error("original solved helper interface lost its input mode", span)
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    let relations = (0..outputs.len())
                        .map(|ordinal| interface.result_loan(ordinal).cloned())
                        .collect();
                    return Ok(CallSignature {
                        inputs,
                        outputs,
                        modes,
                        relations,
                        declaration: declaration_ordinal,
                        parameters: Vec::new(),
                    });
                }
                self.charge(
                    function
                        .inputs
                        .len()
                        .saturating_add(function.outputs.len())
                        .saturating_add(
                            function
                                .result_loans
                                .iter()
                                .flatten()
                                .map(|loan| loan.path.len())
                                .sum::<usize>(),
                        ),
                    span,
                )?;
                let inputs = function
                    .inputs
                    .iter()
                    .map(|sort| concrete_interface(source, &mut self.solver, *sort, span))
                    .collect::<Result<Vec<_>, _>>()?;
                let outputs = function
                    .outputs
                    .iter()
                    .map(|sort| concrete_interface(source, &mut self.solver, *sort, span))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(CallSignature {
                    inputs,
                    outputs,
                    modes: function.input_modes.clone(),
                    relations: function.result_loans.clone(),
                    declaration: declaration_ordinal,
                    parameters: Vec::new(),
                })
            }
            Declaration::GenericWord(word) => {
                self.charge(
                    word.inputs
                        .len()
                        .saturating_add(word.outputs.len())
                        .saturating_add(
                            word.result_loans
                                .iter()
                                .flatten()
                                .map(|loan| loan.path.len())
                                .sum::<usize>(),
                        ),
                    span,
                )?;
                let expressions = arguments.ok_or_else(|| {
                    error("generic ownership call requires explicit arguments", span)
                })?;
                let parameters = expressions
                    .iter()
                    .map(|expression| self.ty(*expression, span))
                    .collect::<Result<Vec<_>, _>>()?;
                if parameters.len() != word.binders.len() {
                    return Err(error("symbolic generic arity mismatch", span));
                }
                for (parameter, binder) in parameters.iter().zip(&word.binders) {
                    self.solver
                        .require_bounds(*parameter, binder.bounds, span)?;
                }
                let inputs = word
                    .inputs
                    .iter()
                    .map(|expression| {
                        interface_expression(
                            source,
                            &mut self.solver,
                            *expression,
                            &parameters,
                            span,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let outputs = word
                    .outputs
                    .iter()
                    .map(|expression| {
                        interface_expression(
                            source,
                            &mut self.solver,
                            *expression,
                            &parameters,
                            span,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(CallSignature {
                    inputs,
                    outputs,
                    modes: word.input_modes.clone(),
                    relations: word.result_loans.clone(),
                    declaration: declaration_ordinal,
                    parameters,
                })
            }
        }
    }
    fn primitive(
        &mut self,
        world: &mut World,
        primitive: Primitive,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let transfer = primitive.transfer();
        let mut arguments = Vec::new();
        for _ in 0..transfer.inputs {
            arguments.push(self.pop(world, span)?);
        }
        arguments.reverse();
        if arguments
            .iter()
            .any(|value| matches!(value.data, Data::Control(_)))
            && !matches!(
                primitive,
                Primitive::Drop
                    | Primitive::Swap
                    | Primitive::Rot
                    | Primitive::Dup
                    | Primitive::Over
            )
        {
            return Err(error("control reached an ordinary data primitive", span));
        }
        if matches!(primitive, Primitive::Drop | Primitive::BufferDrop) {
            self.live(world, &arguments[0], span)?;
            self.retire(world, &arguments[0], false, span)?;
        } else if matches!(
            primitive,
            Primitive::BufferGet | Primitive::BufferLen | Primitive::BufferSet
        ) {
            self.read(
                world,
                &arguments[0],
                if primitive == Primitive::BufferSet {
                    AccessKind::Write
                } else {
                    AccessKind::Read
                },
                span,
            )?;
            self.temporary(world, &arguments[0], span)?;
        } else if !matches!(
            primitive,
            Primitive::Swap
                | Primitive::Rot
                | Primitive::Dup
                | Primitive::Over
                | Primitive::BufferNew
        ) {
            for value in &arguments {
                if !self.leaves(value, span)?.is_empty() {
                    return Err(error(
                        "affine symbolic value reached a scalar primitive",
                        span,
                    ));
                }
            }
        }
        if matches!(primitive, Primitive::Dup | Primitive::Over) {
            let copy = arguments[0]
                .ty
                .map(|ty| self.solver.proves_copy(ty, span))
                .transpose()?
                .unwrap_or(matches!(arguments[0].data, Data::Copy));
            if !copy || !self.leaves(&arguments[0], span)?.is_empty() {
                return Err(error("symbolic duplication requires universal Copy", span));
            }
        }
        for output in transfer.outputs {
            let value = match output {
                Output::Input(index) => self.clone_value(&arguments[*index as usize], span)?,
                Output::Scalar => Value::scalar(None),
                Output::BufferOwner => {
                    let ty = self.solver.concrete(Type::BufferI64, span)?;
                    self.allocate(world, ty, false, span)?
                }
            };
            world.stack.push(value);
        }
        Ok(())
    }
    fn record_new(&mut self, world: &mut World, ty: Ty, span: Span) -> Result<(), Diagnostic> {
        let fields = self
            .solver
            .symbolic_fields(ty, span)?
            .ok_or_else(|| error("record constructor lacks universal fields", span))?;
        let mut values = Vec::new();
        for _ in &fields {
            values.push(self.pop(world, span)?);
        }
        values.reverse();
        let value = self.pack_fields(world, ty, values, span)?;
        world.stack.push(value);
        Ok(())
    }
    fn leaf(&mut self, world: &mut World, node: &Node) -> Result<(), Diagnostic> {
        let span = node.span;
        match &node.kind {
            NodeKind::Push(literal) => {
                let ty = self.solver.concrete(literal.ty(), span)?;
                world.stack.push(Value::scalar(Some(ty)));
            }
            NodeKind::OctetLiteral { ty, .. } => {
                let ty = self.solver.concrete(*ty, span)?;
                let value = self.allocate(world, ty, false, span)?;
                world.stack.push(value);
            }
            NodeKind::Let(name) => {
                let value = self.pop(world, span)?;
                let mut value = self.move_value(world, value, span)?;
                value.named = true;
                world.locals.insert(name.clone(), value);
            }
            NodeKind::GenericCall { .. } | NodeKind::ForeignCall(_) => {
                return Err(error("generic call bypassed relational dispatch", span));
            }
            NodeKind::Word(name) => {
                if let Some(value) = world.locals.get(name) {
                    let value = self.clone_value(value, span)?;
                    self.live(world, &value, span)?;
                    world.stack.push(value);
                } else if let Some(primitive) = Primitive::parse(name) {
                    self.primitive(world, primitive, span)?;
                } else {
                    return Err(error("source call bypassed relational dispatch", span));
                }
            }
            NodeKind::RecordNewExpr(expression) => {
                let ty = self.ty(*expression, span)?;
                self.record_new(world, ty, span)?;
            }
            NodeKind::RecordNew(ty) => {
                let ty = self.solver.concrete(*ty, span)?;
                self.record_new(world, ty, span)?;
            }
            NodeKind::RecordGetExpr { field, .. } | NodeKind::RecordGet { field, .. } => {
                let receiver = self.pop(world, span)?;
                let projected = self.field(&receiver, *field, span)?;
                let field = self.source_current_field(world, &receiver, *field, projected, span)?;
                if self.leaves(&field, span)?.is_empty() {
                    self.read(world, &receiver, AccessKind::Read, span)?;
                } else {
                    self.read(world, &field, AccessKind::Read, span)?;
                }
                let result = self.read_copy_slot(world, &field, span)?;
                self.temporary(world, &receiver, span)?;
                world.stack.push(result);
            }
            NodeKind::FieldActionExpr {
                record_type,
                field,
                action,
            } => self.field_action(world, *record_type, *field, *action, span)?,
            NodeKind::FieldAction {
                record_type,
                field,
                action,
            } => self.field_action(world, TypeExpr::Ground(*record_type), *field, *action, span)?,
            NodeKind::FieldBorrowExpr { field, mode, .. }
            | NodeKind::FieldBorrow { field, mode, .. } => {
                let receiver = self.pop(world, span)?;
                let projected = self.field(&receiver, *field, span)?;
                let field = self.source_current_field(world, &receiver, *field, projected, span)?;
                let result = self.borrow_value(
                    world,
                    &field,
                    if *mode == ParameterMode::InOut {
                        LoanKind::Exclusive
                    } else {
                        LoanKind::Shared
                    },
                    self.region,
                    span,
                )?;
                self.temporary(world, &receiver, span)?;
                world.stack.push(result);
            }
            NodeKind::SharedOperation {
                operation,
                family,
                payload,
            } => match operation {
                SharedOperation::New => {
                    let input = self.pop(world, span)?;
                    let value = self.cpu_whole_shared_new(world, input, *family, *payload, span)?;
                    world.stack.push(value);
                }
                SharedOperation::Empty => {
                    let payload_type = self.ty(*payload, span)?;
                    let handle = self.solver.intrinsic_application(
                        super::shared_intrinsic(*family),
                        payload_type,
                        span,
                    )?;
                    let value = self.allocate_constructor(
                        world,
                        handle,
                        o::CpuRootPrimitive::WeakEmpty,
                        &[],
                        &[],
                        span,
                    )?;
                    world.stack.push(value);
                }
                SharedOperation::Drop => {
                    let input = self.pop(world, span)?;
                    self.require_owned(world, &input, span)?;
                    self.live(world, &input, span)?;
                    self.retire(world, &input, false, span)?;
                }
                SharedOperation::Payload => {
                    return Err(error(
                        "payload projection bypassed joint region dispatch",
                        span,
                    ));
                }
                SharedOperation::Retain | SharedOperation::Downgrade => {
                    let input = self.pop(world, span)?;
                    let result = self.cpu_whole_shared_retain(
                        world, input, *family, *operation, *payload, span,
                    )?;
                    world.stack.push(result);
                }
            },
            NodeKind::OctetOperation(operation) => {
                for _ in 0..operation.indices() {
                    self.pop(world, span)?;
                }
                let input = self.pop(world, span)?;
                self.read(world, &input, AccessKind::Read, span)?;
                if operation.consumes() {
                    self.retire(world, &input, false, span)?;
                } else {
                    self.temporary(world, &input, span)?;
                }
                if let Some(text) = operation.output_text() {
                    let ty = self.octet_type(text, span)?;
                    let value = self.allocate(world, ty, false, span)?;
                    world.stack.push(value);
                } else if *operation != crate::octets::Operation::TextPrint {
                    world.stack.push(Value::scalar(None));
                }
            }
            NodeKind::VariantNewExpr {
                union_type,
                variant,
            } => {
                let ty = self.ty(*union_type, span)?;
                self.variant_new(world, ty, *variant, span)?;
            }
            NodeKind::VariantNew {
                union_type,
                variant,
            } => {
                let ty = self.solver.concrete(*union_type, span)?;
                self.variant_new(world, ty, *variant, span)?;
            }
            NodeKind::VariantTest { .. } | NodeKind::VariantPayload { .. } => {
                let input = self.pop(world, span)?;
                self.read(world, &input, AccessKind::Read, span)?;
                self.temporary(world, &input, span)?;
                world.stack.push(Value::scalar(None));
            }
            NodeKind::Trap => world.dead = true,
            _ => {
                return Err(error(
                    "structured ownership node reached leaf lowering",
                    span,
                ));
            }
        }
        Ok(())
    }
    fn octet_type(&mut self, text: bool, span: Span) -> Result<Ty, Diagnostic> {
        let ty = self
            .source
            .types
            .types
            .iter()
            .enumerate()
            .find_map(|(index, definition)| match (definition, text) {
                (TypeDefinition::OwnedText, true) | (TypeDefinition::OwnedBytes, false) => {
                    Some(Type::Defined(index))
                }
                _ => None,
            })
            .ok_or_else(|| error("source octet descriptor is absent", span))?;
        self.solver.concrete(ty, span)
    }
    fn cpu_variant_new_body(
        &mut self,
        world: &mut World,
        ty: Ty,
        variant: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let variants = self
            .solver
            .symbolic_variants(ty, span)?
            .ok_or_else(|| error("variant constructor lacks universal alternatives", span))?;
        let payload = variants
            .get(variant)
            .ok_or_else(|| error("invalid variant ordinal", span))?;
        let mut takes = Vec::new();
        let mut inputs = Vec::new();
        let mut lifetime = Lifetime::FunctionRoot.into();
        let mut fields = Vec::new();
        let mut logical_fields = Vec::new();
        if payload.is_some() {
            let value = self.pop(world, span)?;
            let mut value = self.move_value(world, value, span)?;
            lifetime = self.owner_lifetime(world, &value, span)?;
            fields.push(regions::Shape::of(&value));
            if world.cpu.source_root_frame_present() && Self::source_affine(&value) {
                self.reserve_nodes(&mut logical_fields, 1, value.count(), span)?;
                logical_fields.push((0, self.source_value_root(world, &mut value, span)?));
            }
            inputs = self.constructor_places(world, &value, span)?;
            for (path, _) in &mut inputs {
                self.charge(path.len().saturating_add(1), span)?;
                path.try_reserve(1)
                    .map_err(|_| error("variant payload coordinate reservation failed", span))?;
                path.insert(0, 0);
            }
            for leaf in self.leaves(&value, span)? {
                if leaf.loan.is_some() {
                    return Err(error("variant cannot own borrowed payload", span));
                }
                takes.push(leaf.place);
            }
        }
        let mut value = self.layout(ty, false, 0, span)?;
        if !matches!(value.data, Data::Copy) {
            value.selection = Some(Box::new(regions::Shape::Product {
                selection: Some(variant),
                fields,
            }));
        }
        let results = self
            .leaves(&value, span)?
            .into_iter()
            .map(|leaf| leaf.place)
            .collect();
        self.op_event_with_constructor(
            world,
            Op::CallBoundary {
                callee: "variant.new".into(),
                takes,
                results,
            },
            Some((o::CpuRootPrimitive::Aggregate, &inputs, None)),
            span,
        )?;
        if !world.dead && world.cpu.source_root_frame_present() && Self::source_affine(&value) {
            let event = self.cpu_whole_constructor_event(span)?;
            let node = self.cpu_source_node.as_ref().ok_or_else(|| {
                error(
                    "variant logical constructor lost its original AST node",
                    span,
                )
            })?;
            let source = world
                .cursor
                .actual(span)?
                .symbolic_cpu_root_source(
                    node,
                    event,
                    o::CpuRootPrimitive::Aggregate,
                    self.cpu_source_subordinal,
                    &mut self.budget,
                )
                .map_err(|cause| cursor_error(cause, span))?;
            self.cpu_source_subordinal = self
                .cpu_source_subordinal
                .checked_add(1)
                .ok_or_else(|| error("variant constructor port namespace exhausted", span))?;
            let root = world
                .cursor
                .actual_mut(span)?
                .symbolic_cpu_aggregate_constructor(&source, &logical_fields, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            self.source_sync_value_roots(world, &mut value, root.clone(), span)?;
            self.source_record_aggregate_role(world, &root, self.region, span)?;
        }
        self.set_lifetime(world, &mut value, lifetime, span)?;
        world.stack.push(value);
        Ok(())
    }
    fn block(
        &mut self,
        body: &Block,
        worlds: Vec<World>,
        depth: usize,
    ) -> Result<Vec<World>, Diagnostic> {
        if depth >= self.limits.max_depth.min(128) {
            return Err(error(
                "symbolic ownership body depth exhausted",
                body.first().map_or(Span::default(), |node| node.span),
            ));
        }
        let mut result = Vec::new();
        for mut world in worlds {
            if !world.dead {
                self.cpu_original_begin_block_rows(
                    &mut world,
                    body,
                    body.first().map_or(Span::default(), |node| node.span),
                )?;
            }
            let inherited = self.clone_locals(
                &world.locals,
                body.first().map_or(Span::default(), |node| node.span),
            )?;
            let mut current = vec![world];
            for node in body {
                let mut next = Vec::new();
                for world in current {
                    self.charge(1, node.span)?;
                    let produced = self.node(world, node, depth)?;
                    self.append_worlds(&mut next, produced, node.span)?;
                }
                for world in &mut next {
                    self.cpu_sync_retirements(world, node.span)?;
                    self.assign_scalars(world, node.span)?;
                }
                current = self.compact_worlds(next, node.span)?;
            }
            for mut world in current {
                let span = body.last().map_or(Span::default(), |node| node.span);
                if self.source.profile.is_cpu() && !world.dead {
                    let completed = self.cpu_original_complete_block(&mut world, span)?;
                    let ordinary =
                        self.cpu_original_cleanup_scope(&mut world, &inherited, &completed, span)?;
                    self.cpu_original_finish_block(&mut world, ordinary, span)?;
                } else {
                    self.cleanup_scope(&mut world, &inherited, span)?;
                }
                world.locals = self.restore_locals(&world, &inherited, span)?;
                self.push_world(&mut result, world, span)?;
            }
        }
        self.compact_worlds(
            result,
            body.last().map_or(Span::default(), |node| node.span),
        )
    }
    fn loop_scalar_phi(
        &mut self,
        left: &mut Value,
        right: &Value,
        widened: &mut BTreeSet<u64>,
        phis: &mut BTreeMap<(u64, u64), u64>,
        retained: &mut BTreeSet<u64>,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        self.charge(1, span)?;
        match (&mut left.data, &right.data) {
            (Data::Copy, Data::Copy) if left.scalar != right.scalar => {
                let incoming = left.scalar;
                let pair = incoming.zip(right.scalar);
                let scalar = if let Some(scalar) = pair.and_then(|pair| phis.get(&pair)) {
                    *scalar
                } else {
                    // An existing phi can keep one backedge identity. A second,
                    // different identity must split that alias class.
                    let scalar = if let Some(scalar) = incoming
                        .filter(|scalar| widened.contains(scalar) && retained.insert(*scalar))
                    {
                        scalar
                    } else {
                        self.scalar_id(span)?
                    };
                    if let Some(pair) = pair {
                        phis.insert(pair, scalar);
                    }
                    widened.insert(scalar);
                    scalar
                };
                left.scalar = Some(scalar);
                Ok(left.scalar != incoming)
            }
            (Data::Record(left), Data::Record(right)) => {
                let mut changed = false;
                for (left, right) in left.iter_mut().zip(right) {
                    changed |= self.loop_scalar_phi(left, right, widened, phis, retained, span)?;
                }
                Ok(changed)
            }
            _ => Ok(false),
        }
    }
    fn loop_world_phi(
        &mut self,
        left: &mut World,
        right: &World,
        widened: &mut BTreeSet<u64>,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        fn unchanged(left: &Value, right: &Value, retained: &mut BTreeSet<u64>) {
            match (&left.data, &right.data) {
                (Data::Copy, Data::Copy) if left.scalar == right.scalar => {
                    if let Some(scalar) = left.scalar {
                        retained.insert(scalar);
                    }
                }
                (Data::Record(left), Data::Record(right)) => {
                    for (left, right) in left.iter().zip(right) {
                        unchanged(left, right, retained);
                    }
                }
                _ => {}
            }
        }
        let mut retained = BTreeSet::new();
        for (left, right) in left
            .stack
            .iter()
            .zip(&right.stack)
            .chain(left.locals.values().zip(right.locals.values()))
            .chain(left.inputs.iter().zip(&right.inputs))
        {
            self.charge(left.count(), span)?;
            unchanged(left, right, &mut retained);
        }
        let mut phis = BTreeMap::new();
        let mut changed = false;
        for (left, right) in left
            .stack
            .iter_mut()
            .zip(&right.stack)
            .chain(left.locals.values_mut().zip(right.locals.values()))
            .chain(left.inputs.iter_mut().zip(&right.inputs))
        {
            changed |=
                self.loop_scalar_phi(left, right, widened, &mut phis, &mut retained, span)?;
        }
        Ok(changed)
    }
    fn while_loop(
        &mut self,
        mut baseline: World,
        condition: &Block,
        body: &Block,
        depth: usize,
        span: Span,
    ) -> Result<Vec<World>, Diagnostic> {
        let mut widened_scalars = BTreeSet::new();
        let mut renewed_payloads = BTreeSet::new();
        loop {
            self.charge(1, span)?;
            self.cpu_original_next_while_iteration(&mut baseline, span)?;
            self.cpu_checkpoint(
                &baseline,
                regions::WorkerExitKind::Domain,
                regions::WorkerBoundaryPhase::LoopFuel,
                span,
            )?;
            let entry = self.fork(&baseline, span)?;
            let conditions = self.block(condition, vec![entry], depth + 1)?;
            let mut exits = Vec::new();
            let mut changed = false;
            for mut condition in conditions {
                if condition.dead {
                    self.push_world(&mut exits, condition, span)?;
                    continue;
                }
                self.pop(&mut condition, span)?;
                let continuing = self.fork(&condition, span)?;
                let bodies = self.block(body, vec![continuing], depth + 1)?;
                for body in bodies {
                    let requirements = self.requirements(&body, span)?;
                    for requirement in requirements {
                        self.region_requirement(&mut condition, requirement, span)?;
                        self.region_requirement(&mut baseline, requirement, span)?;
                    }
                    condition.blocked |= body.blocked;
                    if body.dead {
                        self.push_world(&mut exits, body, span)?;
                        continue;
                    }
                    if body.blocked
                        || !body
                            .cursor
                            .actual(span)?
                            .symbolic_requirements_resolved(&mut self.budget)
                            .map_err(|e| cursor_error(e, span))?
                    {
                        condition.blocked = true;
                        continue;
                    }
                    let expected = self.fork(&baseline, span)?;
                    if let Some(receipt) =
                        self.cpu_original_check_while_backedge(&expected, &body, span)?
                    {
                        self.cpu_original_record_while_backedge(
                            &mut baseline,
                            &mut condition,
                            receipt,
                            span,
                        )?;
                    }
                    changed |=
                        self.loop_world_phi(&mut baseline, &body, &mut widened_scalars, span)?;
                    changed |= self.reconcile_loop_payloads(
                        &mut baseline,
                        &expected,
                        &body,
                        &mut renewed_payloads,
                        span,
                    )?;
                    self.cpu_checkpoint(
                        &body,
                        regions::WorkerExitKind::Domain,
                        regions::WorkerBoundaryPhase::LoopFuel,
                        span,
                    )?;
                }
                // A loop exits with the actual condition state, not the body
                // backedge. Header widening already rechecks the condition.
                self.push_world(&mut exits, condition, span)?;
            }
            if !changed {
                return Ok(exits);
            }
            // Scalar alias classes only split, and each owner renews once.
            // Payload facts only weaken to facts shared by every backedge.
            // Recheck the entire iteration after either invariant changes.
        }
    }
    fn node(
        &mut self,
        mut world: World,
        node: &Node,
        depth: usize,
    ) -> Result<Vec<World>, Diagnostic> {
        let span = node.span;
        let dispatch = if !world.dead {
            if let Some(checked) = self.annotate_original_job_node(&mut world, node, false)? {
                self.cpu_original_begin_node(&mut world, node, checked)?;
                Some(self.cpu_original_begin_dispatch(&mut world, span)?)
            } else {
                None
            }
        } else {
            None
        };
        let previous_node = self.cpu_source_node.take();
        let previous_subordinal = self.cpu_source_subordinal;
        self.cpu_source_subordinal = 0;
        if world.cpu.source_root_frame_present() && !world.dead {
            let permit = self.cpu_original_node_permit(&world, span)?;
            let original = permit.root_node();
            let (entries, bytes) = original
                .source_inventory_copy_cost()
                .map_err(|cause| cursor_error(cause, span))?;
            self.budget
                .charge_metadata(entries, entries, bytes)
                .map_err(|cause| cursor_error(cause, span))?;
            self.cpu_source_node = Some(original.clone());
        }
        let scalar_arity = match &node.kind {
            NodeKind::Word(name) if !world.locals.contains_key(name) => {
                Primitive::parse(name).map_or(0, |primitive| primitive.transfer().inputs as usize)
            }
            NodeKind::Cpu(crate::ast::CpuOperation::Atomic { operation, .. }) => {
                use crate::ast::CpuAtomicOperation as A;
                match operation {
                    A::New
                    | A::Store
                    | A::Exchange
                    | A::FetchAdd
                    | A::FetchSub
                    | A::FetchMul
                    | A::FetchDiv
                    | A::FetchRem
                    | A::FetchShl
                    | A::FetchShr
                    | A::FetchAnd
                    | A::FetchOr
                    | A::FetchXor => 1,
                    A::CompareExchange | A::CompareExchangeWeak => 2,
                    _ => 0,
                }
            }
            NodeKind::OctetOperation(operation) => operation.indices(),
            _ => 0,
        };
        self.charge(scalar_arity, span)?;
        let mut scalar_inputs = Vec::new();
        for value in &world.stack[world.stack.len().saturating_sub(scalar_arity)..] {
            if matches!(value.data, Data::Copy) {
                self.reserve_nodes(&mut scalar_inputs, 1, value.count(), span)?;
                scalar_inputs.push(self.clone_value(value, span)?);
            }
        }
        self.cpu_node_checkpoints(&world, node)?;
        let mut produced = match &node.kind {
            NodeKind::Cpu(operation) => self.cpu_node(world, operation, depth, span),
            NodeKind::SharedOperation {
                operation: SharedOperation::Payload,
                family,
                payload,
            } => {
                let payload = self.ty(*payload, span)?;
                self.payload_worlds(world, payload, *family, span)
            }
            NodeKind::GenericCall {
                callee,
                type_arguments,
            } => self.call(world, callee, Some(type_arguments), span),
            NodeKind::ForeignCall(callee) => self.call(world, callee, None, span),
            NodeKind::Word(name)
                if !world.locals.contains_key(name) && Primitive::parse(name).is_none() =>
            {
                self.call(world, name, None, span)
            }
            NodeKind::If {
                then_body,
                else_body,
            } => {
                let condition = self.pop(&mut world, span)?;
                self.read(&mut world, &condition, AccessKind::Read, span)?;
                let mut other = self.fork(&world, span)?;
                let site = u64::try_from(span.start)
                    .map_err(|_| error("symbolic branch site overflow", span))?;
                world.dead |= !world
                    .cursor
                    .actual_mut(span)?
                    .template_branch(
                        condition.scalar,
                        site,
                        true,
                        &self.resource_limits,
                        &mut self.budget,
                    )
                    .map_err(|e| cursor_error(e, span))?;
                other.dead |= !other
                    .cursor
                    .actual_mut(span)?
                    .template_branch(
                        condition.scalar,
                        site,
                        false,
                        &self.resource_limits,
                        &mut self.budget,
                    )
                    .map_err(|e| cursor_error(e, span))?;
                let mut results = self.block(then_body, vec![world], depth + 1)?;
                let otherwise = self.block(else_body, vec![other], depth + 1)?;
                self.append_worlds(&mut results, otherwise, span)?;
                Ok(results)
            }
            NodeKind::While { condition, body } => {
                self.while_loop(world, condition, body, depth, span)
            }
            NodeKind::SharedMatch {
                operation,
                family,
                payload,
                success_body,
                failure_body,
            } => {
                let payload = self.ty(*payload, span)?;
                self.shared_match(
                    world,
                    (*operation, *family, payload),
                    (success_body, failure_body),
                    depth,
                    span,
                )
            }
            NodeKind::VariantMatchExpr { union_type, arms } => {
                let ty = self.ty(*union_type, span)?;
                self.variant_match(world, ty, arms, depth, span)
            }
            NodeKind::VariantMatch { union_type, arms } => {
                let ty = self.solver.concrete(*union_type, span)?;
                self.variant_match(world, ty, arms, depth, span)
            }
            NodeKind::FieldWithExpr {
                field, mode, body, ..
            }
            | NodeKind::FieldWith {
                field, mode, body, ..
            } => {
                let receiver = self.pop(&mut world, span)?;
                let projected = self.field(&receiver, *field, span)?;
                let field =
                    self.source_current_field(&world, &receiver, *field, projected, span)?;
                self.lexical_projection(world, (receiver, field), *mode, body, depth, span)
            }
            NodeKind::OctetWith { body, .. } => {
                self.pop(&mut world, span)?;
                self.pop(&mut world, span)?;
                let receiver = self.pop(&mut world, span)?;
                let field = self.clone_value(&receiver, span)?;
                self.lexical_projection(
                    world,
                    (receiver, field),
                    ParameterMode::In,
                    body,
                    depth,
                    span,
                )
            }
            _ => {
                self.leaf(&mut world, node)?;
                Ok(vec![world])
            }
        }?;
        for world in &mut produced {
            let checked = if !world.dead {
                if let NodeKind::Let(name) = &node.kind {
                    self.cpu_original_bind_local(world, name, span)?;
                }
                self.annotate_original_job_node(world, node, true)?
            } else {
                None
            };
            self.assign_source_scalars(world, &scalar_inputs, span)?;
            self.cpu_collect_call_boundaries(std::slice::from_mut(world), span)?;
            if !world.dead
                && let Some(checked) = checked
            {
                self.cpu_original_finish_node(world, node, checked)?;
            }
        }
        self.cpu_source_node = previous_node;
        self.cpu_source_subordinal = previous_subordinal;
        match dispatch {
            Some(ticket) => self.cpu_original_finish_dispatch(ticket, produced, span),
            None => Ok(produced),
        }
    }
    fn lexical_projection(
        &mut self,
        mut world: World,
        (receiver, field): (Value, Value),
        mode: ParameterMode,
        body: &Block,
        depth: usize,
        span: Span,
    ) -> Result<Vec<World>, Diagnostic> {
        let region = Region(self.next_region);
        self.next_region = self
            .next_region
            .checked_add(1)
            .ok_or_else(|| error("symbolic region namespace exhausted", span))?;
        if self.source.profile.is_cpu() && !world.dead {
            let entry = self.cpu_original_block_entry(&mut world, body, region, span)?;
            self.cpu_whole_enter_region(&mut world, &entry, region, span)?;
            self.cpu_original_seal_block_entry(&mut world, span)?;
        } else {
            self.op(&mut world, Op::BeginRegion { region }, span)?;
        }
        let outer = self.region;
        self.region = region;
        let value = self.borrow_value(
            &mut world,
            &field,
            if mode == ParameterMode::InOut {
                LoanKind::Exclusive
            } else {
                LoanKind::Shared
            },
            region,
            span,
        )?;
        world.stack.push(value);
        let mut worlds = self.block(body, vec![world], depth + 1)?;
        self.region = outer;
        for world in &mut worlds {
            if self.source.profile.is_cpu() && !world.dead {
                let completed = self.cpu_original_completed_child(world, body, span)?;
                let parent = completed.open().parent().ok_or_else(|| {
                    error("lexical projection lost its genuine original parent", span)
                })?;
                let role = match &parent
                    .original_node()
                    .map_err(|cause| cursor_error(cause, span))?
                    .kind
                {
                    NodeKind::FieldWith { .. } | NodeKind::FieldWithExpr { .. } => {
                        CpuOriginalLexicalBindingRole::FieldProjection {
                            parent: parent.node_id(),
                        }
                    }
                    NodeKind::OctetWith { .. } => CpuOriginalLexicalBindingRole::OctetProjection {
                        parent: parent.node_id(),
                    },
                    _ => {
                        return Err(error(
                            "lexical projection exit changed its typed original parent role",
                            span,
                        ));
                    }
                };
                let exit = completed
                    .lexical_exit(role, region, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?;
                self.cpu_whole_exit_region(world, &exit, region, span)?;
            } else {
                self.op(world, Op::EndRegion { region }, span)?;
            }
            self.temporary(world, &receiver, span)?;
        }
        Ok(worlds)
    }
    fn variant_match(
        &mut self,
        world: World,
        ty: Ty,
        arms: &[(usize, Block)],
        depth: usize,
        span: Span,
    ) -> Result<Vec<World>, Diagnostic> {
        self.match_variants(world, ty, arms, depth, span)
    }
    fn same_slots(left: &Value, right: &Value) -> bool {
        if !Self::source_same_logical_binding(left, right) {
            return false;
        }
        if left.root != right.root || left.selection != right.selection {
            return false;
        }
        match (&left.data, &right.data) {
            (Data::Copy, Data::Copy) => true,
            (Data::Control(left), Data::Control(right)) => left == right,
            (Data::Leaf(left), Data::Leaf(right)) => {
                left.place == right.place
                    && left.loan == right.loan
                    && left.origin == right.origin
                    && left.slot == right.slot
                    && left.copy == right.copy
                    && left.grounded == right.grounded
            }
            (Data::Record(left), Data::Record(right)) => {
                left.len() == right.len()
                    && left
                        .iter()
                        .zip(right)
                        .all(|(left, right)| Self::same_slots(left, right))
            }
            _ => false,
        }
    }
    fn input_origins(
        &mut self,
        value: &mut Value,
        input: usize,
        permission: LoanKind,
        path: &mut Vec<LoanPathStep>,
        output: &mut Vec<(Place, Vec<LoanPathStep>)>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        match &mut value.data {
            Data::Control(_) => {}
            Data::Copy => {}
            Data::Leaf(leaf) => {
                self.charge(path.len().saturating_mul(2).saturating_add(1), span)?;
                leaf.origin = Some(Origin {
                    input,
                    root: leaf.place,
                    path: path.clone(),
                    permission,
                });
                output.push((leaf.place, path.clone()));
            }
            Data::Record(fields) => {
                for (index, field) in fields.iter_mut().enumerate() {
                    path.push(LoanPathStep::RecordField(index));
                    self.input_origins(field, input, permission, path, output, span)?;
                    path.pop();
                }
            }
        }
        Ok(())
    }
    fn validate_return(
        &mut self,
        value: &Value,
        relation: &crate::ast::ResultLoan,
        relative: &mut Vec<LoanPathStep>,
        returned: &mut Vec<(LoanId, Place, LoanKind)>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        match &value.data {
            Data::Control(_) => {
                return Err(error(
                    "control result loans require exact whole-control input relations",
                    span,
                ));
            }
            Data::Copy => {
                return Err(error(
                    "borrowed result requires universally non-Copy storage",
                    span,
                ));
            }
            Data::Leaf(leaf) => {
                self.charge(
                    relation
                        .path
                        .len()
                        .saturating_add(relative.len())
                        .saturating_add(1),
                    span,
                )?;
                let origin = leaf
                    .origin
                    .as_ref()
                    .ok_or_else(|| error("borrowed result has no original input origin", span))?;
                let mut expected = relation.path.clone();
                expected.extend_from_slice(relative);
                if origin.input != relation.input || origin.path != expected {
                    return Err(error(
                        "borrowed result has wrong symbolic input or tagged path",
                        span,
                    ));
                }
                let loan = leaf.loan.ok_or_else(|| {
                    error("borrowed result must retain an actual kernel loan", span)
                })?;
                returned.push((
                    loan,
                    origin.root,
                    if relation.mode == ParameterMode::InOut {
                        LoanKind::Exclusive
                    } else {
                        LoanKind::Shared
                    },
                ));
            }
            Data::Record(fields) => {
                for (index, field) in fields.iter().enumerate() {
                    relative.push(LoanPathStep::RecordField(index));
                    self.validate_return(field, relation, relative, returned, span)?;
                    relative.pop();
                }
            }
        }
        Ok(())
    }
}

impl Lower<'_> {
    fn source_value_root(
        &mut self,
        world: &mut World,
        value: &mut Value,
        span: Span,
    ) -> Result<o::CpuSymbolicValueRoot, Diagnostic> {
        if let Some(root) = &value.aggregate_root {
            return Ok(root.clone());
        }
        let Data::Leaf(leaf) = &value.data else {
            return Err(error(
                "affine aggregate lost its original entry or constructor root",
                span,
            ));
        };
        if leaf.copy {
            return Err(error(
                "Copy storage cannot acquire a logical owning obligation",
                span,
            ));
        }
        let (entries, bytes) = self
            .source_root_frame(world, span)?
            .copy_cost()
            .map_err(|cause| cursor_error(cause, span))?;
        self.budget
            .charge_metadata(entries, entries, bytes)
            .map_err(|cause| cursor_error(cause, span))?;
        let frame = self.source_root_frame(world, span)?.clone();
        let event = self.event(span)?;
        let root = world
            .cursor
            .actual_mut(span)?
            .symbolic_cpu_aggregate_leaf_at(&frame, leaf.place, event, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        value.aggregate_root = Some(root.clone());
        self.source_record_aggregate_role(world, &root, self.region, span)?;
        Ok(root)
    }

    fn source_current_field(
        &mut self,
        world: &World,
        parent: &Value,
        field: usize,
        mut value: Value,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        if world.cpu.source_root_frame_present() && Self::source_affine(&value) {
            let parent = parent
                .aggregate_root
                .as_ref()
                .ok_or_else(|| error("record field lost its exact logical parent", span))?;
            let root = world
                .cursor
                .actual(span)?
                .symbolic_cpu_aggregate_field(parent, field, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            self.source_sync_value_roots(world, &mut value, root, span)?;
        }
        Ok(value)
    }

    fn source_record_aggregate_role(
        &mut self,
        world: &mut World,
        root: &o::CpuSymbolicValueRoot,
        region: Region,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if world.cpu.source_root_frame_present() {
            self.cpu_record_retirement(
                world,
                regions::WorkerRetirement::Aggregate {
                    root: root.clone(),
                    region,
                },
                span,
            )?;
        }
        Ok(())
    }

    fn source_check_value_root(
        &mut self,
        world: &World,
        value: &Value,
        write: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !world.cpu.source_root_frame_present() {
            return Ok(());
        }
        if let Some(root) = &value.aggregate_root {
            world
                .cursor
                .actual(span)?
                .check_symbolic_cpu_value_root(root, write, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
        } else if matches!(value.data, Data::Record(_)) {
            return Err(error(
                "affine record has no authentic logical owner or loan",
                span,
            ));
        }
        Ok(())
    }

    fn cpu_move_value_body(
        &mut self,
        world: &mut World,
        value: Value,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let root = value.aggregate_root.clone();
        let record = matches!(value.data, Data::Record(_));
        let mut value = self.move_value_physical(world, value, span)?;
        if world.cpu.source_root_frame_present() {
            if let Some(root) = root {
                let event = self.event(span)?;
                let root = if root.mode() != InputKind::Owned && root.loan().is_none() {
                    world
                        .cursor
                        .actual_mut(span)?
                        .symbolic_cpu_aggregate_borrow_at(
                            &root,
                            root.mode(),
                            self.region,
                            event,
                            &mut self.budget,
                        )
                } else {
                    world
                        .cursor
                        .actual_mut(span)?
                        .move_symbolic_cpu_value_root_at(&root, event, &mut self.budget)
                }
                .map_err(|cause| cursor_error(cause, span))?;
                self.source_sync_value_roots(world, &mut value, root.clone(), span)?;
                self.source_record_aggregate_role(world, &root, self.region, span)?;
            } else if record {
                return Err(error("record move lost its original logical root", span));
            }
        }
        Ok(value)
    }

    fn cpu_borrow_value_body(
        &mut self,
        world: &mut World,
        source: &Value,
        kind: LoanKind,
        region: Region,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let mut value = self.borrow_value_physical(world, source, kind, region, span)?;
        if world.cpu.source_root_frame_present() {
            if let Some(root) = &source.aggregate_root {
                let mode = if kind == LoanKind::Exclusive {
                    InputKind::Exclusive
                } else {
                    InputKind::Shared
                };
                let event = self.event(span)?;
                let root = world
                    .cursor
                    .actual_mut(span)?
                    .symbolic_cpu_aggregate_borrow_at(root, mode, region, event, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?;
                self.source_sync_value_roots(world, &mut value, root.clone(), span)?;
                self.source_record_aggregate_role(world, &root, region, span)?;
            } else if matches!(source.data, Data::Record(_)) {
                return Err(error("record borrow lost its genuine logical parent", span));
            }
        }
        Ok(value)
    }

    fn source_retire_aggregate_root(
        &mut self,
        world: &mut World,
        root: &o::CpuSymbolicValueRoot,
        conditional: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let status = world
            .cursor
            .actual(span)?
            .symbolic_cpu_value_root_status(root, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        if conditional && !matches!(status.disposition(), o::CpuLogicalRootDisposition::Live) {
            return Ok(());
        }
        let event = self.event(span)?;
        world
            .cursor
            .actual_mut(span)?
            .retire_symbolic_cpu_value_root_at(root, conditional, event, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))
    }

    fn cpu_retire_value_body(
        &mut self,
        world: &mut World,
        value: &Value,
        conditional: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.retire_physical(world, value, conditional, span)?;
        if world.cpu.source_root_frame_present() {
            if let Some(root) = &value.aggregate_root {
                self.source_retire_aggregate_root(world, root, conditional, span)?;
            } else if matches!(value.data, Data::Record(_)) {
                return Err(error(
                    "record retirement lost its real logical obligation",
                    span,
                ));
            }
        }
        Ok(())
    }

    fn cpu_pack_fields_body(
        &mut self,
        world: &mut World,
        ty: Ty,
        fields: Vec<Value>,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        if self.solver.proves_copy(ty, span)? {
            return Ok(Value::scalar(Some(ty)));
        }
        let mut lifetime = None;
        for field in &fields {
            if !matches!(field.data, Data::Copy) {
                let term = self.owner_lifetime(world, field, span)?;
                if let Some(root) = lifetime {
                    self.equal_lifetimes(world, root, term, span)?;
                } else {
                    lifetime = Some(term);
                }
            }
        }
        let mut target = self.empty_storage(
            world,
            ty,
            &fields,
            lifetime.unwrap_or(Lifetime::FunctionRoot.into()),
            span,
        )?;
        let Data::Record(slots) = &target.data else {
            return Err(error(
                "record packing requires universal structural fields",
                span,
            ));
        };
        if slots.len() != fields.len() {
            return Err(error("record packing field arity mismatch", span));
        }
        let mut roots = Vec::new();
        self.reserve_nodes(&mut roots, fields.len(), fields.len(), span)?;
        for (field, (slot, incoming)) in slots.iter().zip(fields).enumerate() {
            let mut incoming = self.move_value(world, incoming, span)?;
            if world.cpu.source_root_frame_present() && Self::source_affine(&incoming) {
                roots.push((field, self.source_value_root(world, &mut incoming, span)?));
            }
            // Physical storage installation deliberately does not rebind the
            // independent logical tree. Its old incoming root remains exact.
            self.initialize_storage(world, slot, incoming, false, span)?;
        }
        if world.cpu.source_root_frame_present() {
            let event = self.cpu_whole_constructor_event(span)?;
            let node = self.cpu_source_node.as_ref().ok_or_else(|| {
                error(
                    "logical record constructor lost its original AST node",
                    span,
                )
            })?;
            let source = world
                .cursor
                .actual(span)?
                .symbolic_cpu_root_source(
                    node,
                    event,
                    o::CpuRootPrimitive::Aggregate,
                    self.cpu_source_subordinal,
                    &mut self.budget,
                )
                .map_err(|cause| cursor_error(cause, span))?;
            self.cpu_source_subordinal = self
                .cpu_source_subordinal
                .checked_add(1)
                .ok_or_else(|| error("source constructor port namespace exhausted", span))?;
            let root = world
                .cursor
                .actual_mut(span)?
                .symbolic_cpu_aggregate_constructor(&source, &roots, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            self.source_sync_value_roots(world, &mut target, root.clone(), span)?;
            self.source_record_aggregate_role(world, &root, self.region, span)?;
        }
        Ok(target)
    }

    fn cpu_field_action_body(
        &mut self,
        world: &mut World,
        record_type: TypeExpr,
        field: usize,
        action: FieldAction,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let expected = if !self.cpu_whole_helpers.is_replaying() {
            Some(self.ty(record_type, span)?)
        } else {
            None
        };
        let parent = self.pop(world, span)?;
        let actual = parent
            .ty
            .ok_or_else(|| error("field receiver lacks exact record type identity", span))?;
        if let Some(expected) = expected {
            self.solver.unify_type(actual, expected, span)?;
        }
        let storage = self.field(&parent, field, span)?;
        let affine = Self::source_affine(&storage);
        if action == FieldAction::Take {
            let mut extracted = self.take_storage(world, &storage, span)?;
            if world.cpu.source_root_frame_present() && affine {
                let root = parent
                    .aggregate_root
                    .as_ref()
                    .ok_or_else(|| error("field take lost its actual logical parent", span))?;
                let event = self.event(span)?;
                let root = world
                    .cursor
                    .actual_mut(span)?
                    .take_symbolic_cpu_aggregate_field_at(root, field, event, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?;
                self.source_sync_value_roots(world, &mut extracted, root.clone(), span)?;
                self.source_record_aggregate_role(world, &root, self.region, span)?;
            }
            self.temporary(world, &parent, span)?;
            world.stack.push(extracted);
        } else {
            if !parent.named {
                return Err(error("field installation requires a named owner", span));
            }
            let incoming = self.pop(world, span)?;
            let mut incoming = self.move_value(world, incoming, span)?;
            let root = if world.cpu.source_root_frame_present() && affine {
                Some(self.source_value_root(world, &mut incoming, span)?)
            } else {
                None
            };
            self.initialize_storage(
                world,
                &storage,
                incoming,
                action == FieldAction::Replace,
                span,
            )?;
            if let Some(incoming) = root {
                let parent = parent.aggregate_root.as_ref().ok_or_else(|| {
                    error(
                        "field installation lost its stable logical slot parent",
                        span,
                    )
                })?;
                let event = self.event(span)?;
                world
                    .cursor
                    .actual_mut(span)?
                    .install_symbolic_cpu_aggregate_field_at(
                        parent,
                        field,
                        &incoming,
                        action == FieldAction::Replace,
                        event,
                        &mut self.budget,
                    )
                    .map_err(|cause| cursor_error(cause, span))?;
            }
        }
        Ok(())
    }
}

impl Lower<'_> {
    fn cleanup_scope(
        &mut self,
        world: &mut World,
        inherited: &BTreeMap<String, Value>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let leaving = world
            .locals
            .iter()
            .filter(|(name, value)| {
                inherited
                    .get(*name)
                    .is_none_or(|original| !Self::same_bindings(original, value))
            })
            .map(|(_, value)| self.clone_value(value, span))
            .collect::<Result<Vec<_>, _>>()?;
        let mut stack = std::mem::take(&mut world.stack);
        for value in &mut stack {
            if value.named && leaving.iter().any(|local| Self::same_slots(local, value)) {
                let previous = self.clone_value(value, span)?;
                *value = self.move_value(world, previous, span)?;
            }
        }
        world.stack = stack;
        let mut retained = BTreeSet::new();
        let mut retained_loans = BTreeSet::new();
        let mut retained_logical = Vec::new();
        self.reserve_nodes(
            &mut retained_logical,
            world.stack.len(),
            world.stack.len(),
            span,
        )?;
        for value in &world.stack {
            if let Some(root) = &value.aggregate_root {
                retained_logical.push(root.binding().clone());
            }
            for leaf in self.leaves(value, span)? {
                retained.insert(leaf.place);
                if let Some(loan) = leaf.loan {
                    retained_loans.insert(loan);
                }
            }
        }
        self.budget
            .charge_metadata(
                world.locals.len().saturating_add(1),
                world.locals.len(),
                world.locals.keys().map(String::len).sum(),
            )
            .map_err(|cause| cursor_error(cause, span))?;
        let names = world
            .locals
            .iter()
            .filter(|(name, value)| {
                inherited
                    .get(*name)
                    .is_none_or(|original| !Self::same_bindings(original, value))
            })
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        let mut values = Vec::new();
        self.reserve_nodes(&mut values, names.len(), names.len(), span)?;
        let mut leaves = Vec::new();
        for name in names {
            let value = world
                .locals
                .remove(&name)
                .ok_or_else(|| error("lexical cleanup lost its original local binding", span))?;
            leaves.extend(self.leaves(&value, span)?);
            values.push(value);
        }
        leaves.sort_by_key(|leaf| std::cmp::Reverse(leaf.loan));
        for leaf in leaves {
            if leaf.loan.is_some_and(|loan| retained_loans.contains(&loan))
                || leaf.loan.is_none() && retained.contains(&leaf.place)
            {
                continue;
            }
            let value = Value {
                ty: None,
                original_type: None,
                data: Data::Leaf(leaf),
                aggregate_root: None,
                bottom_metadata: None,
                bottom_aggregate_root: None,
                named: false,
                scalar: None,
                root: Lifetime::FunctionRoot.into(),
                selection: None,
            };
            self.retire_physical(world, &value, true, span)?;
        }
        for value in values {
            if let Some(root) = &value.aggregate_root {
                if !retained_logical.contains(root.binding()) {
                    self.source_retire_aggregate_root(world, root, true, span)?;
                }
            } else if world.cpu.source_root_frame_present() && matches!(value.data, Data::Record(_))
            {
                return Err(error(
                    "lexical cleanup lost an original affine aggregate obligation",
                    span,
                ));
            }
        }
        Ok(())
    }

    fn source_same_logical_binding(left: &Value, right: &Value) -> bool {
        match (&left.aggregate_root, &right.aggregate_root) {
            (None, None) => true,
            (Some(left), Some(right)) => left.binding() == right.binding(),
            _ => false,
        }
    }
}

impl Lower<'_> {
    fn take_record_storage_physical(
        &mut self,
        world: &mut World,
        storage: &Value,
        fields: &[Value],
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let mut values = Vec::new();
        self.reserve_nodes(&mut values, fields.len(), storage.count(), span)?;
        for field in fields {
            values.push(self.take_storage(world, field, span)?);
        }
        Ok(Value {
            ty: storage.ty,
            original_type: storage.original_type.clone(),
            data: Data::Record(values),
            aggregate_root: None,
            bottom_metadata: None,
            bottom_aggregate_root: None,
            named: false,
            scalar: storage.scalar,
            root: storage.root,
            selection: storage.selection.clone(),
        })
    }
}

pub(super) fn validate_shared_templates<'a>(
    source: &'a SourceProgram,
    source_owner: Option<&'a std::sync::Arc<SourceProgram>>,
    limits: &'a Limits,
    source_facts: Option<&'a super::CpuTemplateSourceFacts<'a>>,
) -> Result<(), Diagnostic> {
    if source.profile.is_cpu() && source_facts.is_none() {
        return Err(error(
            "CPU template proof requires original frozen source node facts",
            Span::default(),
        ));
    }
    if source.profile.is_cpu()
        && !source_owner.is_some_and(|owner| std::ptr::eq(owner.as_ref(), source))
    {
        return Err(error(
            "CPU template proof requires its retained canonical source owner",
            Span::default(),
        ));
    }
    let context = TypeContext::validate(
        &source.types,
        &crate::type_context::TypeContextLimits::default(),
    )
    .map_err(|e| super::type_context_error(e, Span::default()))?;
    let mut budget = o::CursorBudget::new(
        limits.max_steps.min(1_000_000),
        16_000_000,
        64 * 1024 * 1024,
    );
    for (declaration, source_declaration) in source.declarations.iter().enumerate() {
        let Declaration::GenericWord(word) = source_declaration else {
            continue;
        };
        let inference_limits = Limits {
            max_steps: budget
                .remaining_actions()
                .map_err(|e| cursor_error(e, word.span))?
                .min(limits.max_steps),
            ..limits.clone()
        };
        let mut solver = Solver::with_catalogue(&inference_limits, &context, &source.constructors)?;
        let mut parameters = Vec::new();
        for (ordinal, binder) in word.binders.iter().enumerate() {
            parameters.push(
                solver.rigid_with_bounds(
                    BinderId {
                        declaration: u32::try_from(declaration)
                            .map_err(|_| error("declaration ordinal overflow", word.span))?,
                        ordinal: u8::try_from(ordinal)
                            .map_err(|_| error("binder ordinal overflow", binder.span))?,
                    },
                    binder.bounds,
                    binder.span,
                )?,
            );
        }
        let resource_limits = o::VerificationLimits::default();
        let cpu_original_traversals = if source.profile.is_cpu() {
            Some(
                CpuOriginalTraversalOwner::new(
                    resource_limits.max_live_resources.min(4096),
                    &mut budget,
                )
                .map_err(|cause| cursor_error(cause, word.span))?,
            )
        } else {
            None
        };
        let cpu_source_program = if source.profile.is_cpu() {
            Some(
                o::CpuSymbolicSourceProgram::new(source, &mut budget)
                    .map_err(|cause| cursor_error(cause, word.span))?,
            )
        } else {
            None
        };
        let mut lower = Lower {
            source,
            source_facts,
            cpu_source_owner: source_owner,
            source_imports: BTreeMap::new(),
            limits,
            solver,
            parameters,
            budget,
            resource_limits,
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
            cpu_source_program,
            cpu_source_declaration: None,
            cpu_source_node: None,
            cpu_source_subordinal: 0,
            cpu_worker_types: Vec::new(),
            cpu_whole_helpers: Default::default(),
            cpu_whole_completed_replay: None,
            cpu_original_traversals,
            cpu_bottom_arena: None,
        };
        let inputs = word
            .inputs
            .iter()
            .map(|expression| {
                interface_expression(
                    source,
                    &mut lower.solver,
                    *expression,
                    &lower.parameters,
                    word.span,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        let outputs = word
            .outputs
            .iter()
            .map(|expression| {
                interface_expression(
                    source,
                    &mut lower.solver,
                    *expression,
                    &lower.parameters,
                    word.span,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        lower.charge(word.binders.len(), word.span)?;
        let parameters = lower.parameters.clone();
        lower.register_job(
            CallSignature {
                declaration,
                parameters,
                inputs,
                outputs,
                modes: word.input_modes.clone(),
                relations: word.result_loans.clone(),
            },
            word.span,
        )?;
        lower.close_regions(word.span)?;
        lower
            .budget
            .charge_metadata(lower.solver.work_used(), 0, 0)
            .map_err(|e| cursor_error(e, word.span))?;
        budget = lower.budget;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compile(source: &str) -> Result<super::super::CheckedProgram, Diagnostic> {
        crate::generics::compile_with_profile(
            source,
            &Limits::default(),
            &crate::generics::GenericLimits::default(),
            super::super::LanguageProfile::SharedOwnershipExperiment0,
        )
    }

    fn template_source() -> SourceProgram {
        let limits = Limits::default();
        crate::parser::parse_source(
            &crate::lexer::lex(
                "word idle generic [T] where [] [--] effects [] {} fn main() effects [] {}",
                &limits,
            )
            .unwrap(),
            &limits,
            super::super::LanguageProfile::SharedOwnershipExperiment0,
        )
        .unwrap()
    }

    #[test]
    fn universal_data_expression_keeps_data_and_refuses_raw_controls() {
        let expression = TypeExpr::Ground(Type::BufferI64);
        assert_eq!(
            data_expression(InterfaceExpr::Data(expression), Span::default()).unwrap(),
            expression,
        );
        let diagnostic = data_expression(
            InterfaceExpr::Control(crate::ast::ControlExprRef(usize::MAX)),
            Span::default(),
        )
        .unwrap_err();
        assert_eq!(diagnostic.code, "O107");
    }

    #[test]
    fn unused_control_interfaces_never_enter_universal_data_shapes() {
        for output in [false, true] {
            let mut source = template_source();
            let Declaration::GenericWord(word) = &mut source.declarations[0] else {
                panic!("expected generic template");
            };
            let control = InterfaceExpr::Control(crate::ast::ControlExprRef(usize::MAX));
            if output {
                word.outputs.push(control);
                word.result_loans.push(None);
            } else {
                word.inputs.push(control);
                word.input_modes.push(ParameterMode::Take);
            }
            let diagnostic =
                validate_shared_templates(&source, None, &Limits::default(), None).unwrap_err();
            assert_eq!(diagnostic.code, "O107");
        }
    }

    #[test]
    fn omitted_nested_cpu_source_requires_universal_cpu_proof() {
        let mut source = template_source();
        let Declaration::GenericWord(word) = &mut source.declarations[0] else {
            panic!("expected generic template");
        };
        word.body.push(Node {
            kind: NodeKind::Trap,
            span: Span::default(),
        });
        word.body.push(Node {
            kind: NodeKind::While {
                condition: Vec::new(),
                body: vec![Node {
                    kind: NodeKind::Cpu(crate::ast::CpuOperation::CancelCurrent),
                    span: Span::default(),
                }],
            },
            span: Span::default(),
        });
        let diagnostic =
            validate_shared_templates(&source, None, &Limits::default(), None).unwrap_err();
        assert_eq!(diagnostic.code, "O107");
    }

    #[test]
    fn unused_retain_templates_preserve_unconstrained_payload_identity() {
        for (family, handle) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
            let source = format!(
                "word keep generic [T] where [] [in {handle}[T] -- {handle}[T]] effects [trap nontermination-possible] {{ {family}.shared.retain[T] }} fn main() effects [] {{}}"
            );
            let checked = compile(&source).unwrap();
            assert_eq!(
                checked.generics().unwrap().templates()[0].parameters()[0].1,
                crate::ast::CapabilitySet::EMPTY
            );
            assert!(checked.generics().unwrap().instances().is_empty());
        }
    }

    #[test]
    fn unused_templates_cannot_reuse_moved_handles_even_after_trap() {
        for (family, handle) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
            for trap in ["", "trap"] {
                let source = format!(
                    "word bad generic [T] where [] [take {handle}[T] --] effects [trap nontermination-possible] {{ let h h {family}.shared.drop[T] {trap} h {family}.shared.drop[T] }} fn main() effects [] {{}}"
                );
                assert!(compile(&source).is_err(), "{source}");
            }
        }
    }

    #[test]
    fn unused_templates_cannot_switch_payload_view_input_ordinal() {
        for (family, handle) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
            let source = format!(
                "word wrong generic [T] where [T Copy] [in {handle}[Text] in {handle}[Text] -- in arg0.payload Text] effects [] {{ swap drop {family}.shared.payload[Text] }} fn main() effects [] {{}}"
            );
            assert!(compile(&source).is_err(), "{source}");
        }
    }

    #[test]
    fn moving_a_view_invalidates_its_old_binding() {
        let source = "word bad generic [T] where [T Copy] [in LocalShared[Text] --] effects [trap] { local.shared.payload[Text] let view view let moved view text.len drop moved drop } fn main() effects [] {}";
        assert!(compile(source).is_err());
    }

    #[test]
    fn ending_parent_binding_preserves_returned_child_control() {
        for (family, handle) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
            let source = format!(
                "record Box {{ value Text }} word child generic [T] where [T Copy] [in {handle}[Box] -- in arg0.payload.value Text] effects [] {{ {family}.shared.payload[Box] let parent parent field.borrow Box value in let result parent drop result }} fn main() effects [] {{}}"
            );
            compile(&source).unwrap();
        }
    }

    #[test]
    fn universal_copy_facts_do_not_follow_transfer_or_share() {
        for bounds in ["", "T Transfer", "T Share", "T Transfer T Share"] {
            let source = format!(
                "word bad generic [T] where [{bounds}] [in AtomicShared[T] -- T] effects [] {{ atomic.shared.payload[T] }} fn main() effects [] {{}}"
            );
            assert!(compile(&source).is_err(), "{source}");
        }
    }
}

#[cfg(test)]
mod slot_tests {
    use super::*;

    fn compile_body(
        body: &str,
        extra_input: &str,
    ) -> Result<super::super::CheckedProgram, Diagnostic> {
        let source = format!(
            "record R generic [T] where [] {{ anchor Text, data T }} word edit generic [T] where [] [inout R[T] {extra_input} --] effects [] {{ {body} }} fn main() effects [] {{}}"
        );
        crate::generics::compile_with_profile(
            &source,
            &Limits::default(),
            &crate::generics::GenericLimits::default(),
            super::super::LanguageProfile::SharedOwnershipExperiment0,
        )
    }

    #[test]
    fn borrowed_generic_field_take_then_init_restores_exact_content() {
        compile_body(
            "let p p field.take R[T] data p field.init R[T] data p drop",
            "",
        )
        .unwrap();
    }

    #[test]
    fn borrowed_generic_field_replace_consumes_new_owner_and_drops_old_content() {
        compile_body(
            "let incoming let p incoming p field.replace R[T] data p drop",
            "take T",
        )
        .unwrap();
    }

    #[test]
    fn borrowed_generic_record_cannot_exit_with_an_uninitialized_field() {
        assert!(compile_body("let p p field.take R[T] data drop p drop", "").is_err());
    }

    #[test]
    fn field_initialization_rejects_a_concrete_value_for_a_rigid_parameter() {
        let error = compile_body(
            "let incoming let p p field.take R[T] data drop incoming p field.init R[T] data p drop",
            "take Text",
        )
        .unwrap_err();
        assert_eq!(error.code, "G002", "{error:?}");
    }

    #[test]
    fn field_replacement_does_not_leave_a_live_incoming_alias() {
        let error = compile_body(
            "let incoming let p incoming p field.replace R[T] data incoming drop p drop",
            "take T",
        )
        .unwrap_err();
        assert!(error.code.starts_with('O'), "{error:?}");
    }

    #[test]
    fn field_restoration_does_not_leave_a_live_extracted_alias() {
        let error = compile_body("let p p field.take R[T] data let extracted extracted p field.init R[T] data extracted drop p drop", "").unwrap_err();
        assert!(error.code.starts_with('O'), "{error:?}");
    }

    #[test]
    fn nested_record_fields_keep_exact_substituted_parameter_order() {
        let declarations = "record Inner generic [A B] where [] { anchor Text, first B, second A } record Outer generic [A B] where [] { anchor Text, child Inner[B A] }";
        for (replacement, accepted) in [("A", true), ("B", false)] {
            let source = format!(
                "{declarations} word edit generic [A B] where [] [inout Outer[A B] take {replacement} --] effects [] {{ let incoming let p p field.borrow Outer[A B] child inout let child incoming child field.replace Inner[B A] first child drop p drop }} fn main() effects [] {{}}"
            );
            let result = crate::generics::compile_with_profile(
                &source,
                &Limits::default(),
                &crate::generics::GenericLimits::default(),
                super::super::LanguageProfile::SharedOwnershipExperiment0,
            );
            if accepted {
                let checked = result.unwrap();
                assert!(checked.generics().unwrap().instances().is_empty());
            } else {
                let error = result.unwrap_err();
                assert_eq!(error.code, "G002", "{error:?}");
            }
        }
    }
}
