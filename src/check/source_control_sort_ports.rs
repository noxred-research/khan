//! Child of shared_templates::regions; no operation is replayed here.
//! Canonical paths mirror cpu_control_relations::ControlGraphMap. Only the input
//! adapter executes operations: the existing BindInput and Refine, once each.
use super::super::source_control_bindings::{
    CpuSourceControlPayload, CpuSourceControlSuccessfulStep,
};
use super::*;
use std::rc::Rc;

// Private evidence DATA issued from the SAME registered original Job imports.
// It proves type provenance, not closure, native execution or ownership.
#[derive(Clone)]
pub(in crate::check::shared_templates) struct CpuPortableWorkerTypeEvidence {
    original: UniversalWorker,
    parameters: Vec<std::rc::Rc<o::CpuSymbolicBottomTypeBinding>>,
    inputs: Vec<std::rc::Rc<o::CpuSymbolicBottomTypeBinding>>,
    outputs: Vec<std::rc::Rc<o::CpuSymbolicBottomTypeBinding>>,
}
impl std::fmt::Debug for CpuPortableWorkerTypeEvidence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CpuPortableWorkerTypeEvidence")
            .field("declaration", &self.original.declaration)
            .field("parameters", &self.parameters.len())
            .field("inputs", &self.inputs.len())
            .field("outputs", &self.outputs.len())
            .finish_non_exhaustive()
    }
}

type ActualReceipt =
    control::ControlTransitionReceipt<Ty, UniversalWorker, Value, SourceConditionalEnvelope>;
type ActualResult = control::JointControlResult<Ty, SourceConditionalEnvelope>;

fn debit(budget: &mut o::CursorBudget, work: usize, span: Span) -> Result<(), Diagnostic> {
    budget
        .charge_metadata(work, 0, 0)
        .map_err(|cause| cursor_error(cause, span))
}

/// Issued only by the real typed input transaction below, never from a boundary
/// snapshot or a reconstructed successful source step. All fields are private.
#[derive(Debug)]
pub(in crate::check::shared_templates) struct CpuSourceControlInputSortSeed {
    input_ordinal: usize,
    identity: ControlIdentity,
    current: control::ControlCurrentSeal,
    original: Rc<o::CpuSymbolicBottomTypeBinding>,
    receipt: ActualReceipt,
    refinement: ActualReceipt,
}
impl CpuSourceControlInputSortSeed {
    pub(super) fn input_ordinal(&self) -> usize {
        self.input_ordinal
    }
    pub(super) fn identity(&self) -> ControlIdentity {
        self.identity
    }
    pub(super) fn current(&self) -> &control::ControlCurrentSeal {
        &self.current
    }
    pub(super) fn original_type(&self) -> &Rc<o::CpuSymbolicBottomTypeBinding> {
        &self.original
    }
    pub(super) fn receipt(&self) -> &ActualReceipt {
        &self.receipt
    }
    pub(super) fn refinement(&self) -> &ActualReceipt {
        &self.refinement
    }
}
impl ControlRelationState {
    /// Replaces the old bind_input + select_alternative pair at seed_world.
    /// Do not call the old operations before or after this method.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn bind_input_with_original_type(
        &mut self,
        source: &SourceProgram,
        solver: &mut Solver,
        input_ordinal: usize,
        sort: Ty,
        mode: ParameterMode,
        alternative: Option<usize>,
        original: Option<&Rc<o::CpuSymbolicBottomTypeBinding>>,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<ControlIdentity, Diagnostic> {
        // Original source lowering supplies the genuine typed occurrence; the
        // sort registry exists only for it. The caller rejects a missing original
        // type whenever original source facts are active.
        if let Some(original) = original {
            solver.validate_frozen_bottom_binding(original, span)?;
            solver.frozen_bottom_type_binding(
                std::sync::Arc::clone(original.rows()),
                *original.original(),
                original.projection(),
                sort,
                budget,
                span,
            )?;
        }
        let receipt = self.core.execute_recorded(
            control::ControlTransition::BindInput {
                input_ordinal,
                sort,
                mode,
            },
            &mut SourceControlSemantics {
                source,
                solver: &mut *solver,
            },
            span,
        )?;
        let control::ControlTransitionResult::Identity(identity) = receipt.result() else {
            return Err(error(
                "actual input bind did not return its control identity",
                span,
            ));
        };
        let identity = *identity;
        budget
            .charge_metadata(16, 16, 4096)
            .map_err(|cause| cursor_error(cause, span))?;
        if matches!(
            solver.control_parts(sort, span)?,
            Some((SymbolicControlHead::TaskOutcome { .. }, _))
        ) && mode == ParameterMode::Take
        {
            // Capture occurs immediately after BindInput and BEFORE its refinement
            // or any other input: the non-Clone core entry is sealed at its genuine head.
            let units = self
                .source_state_count()
                .checked_mul(2)
                .and_then(|n| n.checked_add(64))
                .ok_or_else(|| error("original Outcome entry capture accounting overflow", span))?;
            budget
                .charge_metadata(
                    units,
                    units,
                    units.checked_mul(256).ok_or_else(|| {
                        error("original Outcome entry capture metadata overflow", span)
                    })?,
                )
                .map_err(|cause| cursor_error(cause, span))?;
            let entry = self.core.capture_original_input_outcome_entry(
                &mut SourceControlSemantics {
                    source,
                    solver: &mut *solver,
                },
                identity,
                &receipt,
                span,
            )?;
            let anchor = CpuOriginalInputOutcomeEntryAnchor::from_actual_entry(entry, budget)
                .map_err(|cause| cursor_error(cause, span))?;
            budget
                .charge_metadata(self.entered_input_outcomes.len().saturating_add(1), 1, 128)
                .map_err(|cause| cursor_error(cause, span))?;
            if self.entered_input_outcomes.contains_key(&input_ordinal) {
                return Err(error(
                    "original Outcome input already has an entered control root anchor",
                    span,
                ));
            }
            self.entered_input_outcomes.insert(input_ordinal, anchor);
        }
        let refinement = self.core.execute_recorded(
            control::ControlTransition::Refine {
                input: identity,
                alternative,
            },
            &mut SourceControlSemantics {
                source,
                solver: &mut *solver,
            },
            span,
        )?;
        self.core.authenticates_recorded(&receipt, span)?;
        self.core.authenticates_recorded(&refinement, span)?;
        if !refinement.action().follows(Some(receipt.action()))
            || !self.core.namespace(span)?.after(&refinement)
            || self
                .core
                .control_action_head()
                .is_none_or(|head| !head.same_action(refinement.action()))
        {
            return Err(error(
                "actual input seed lost its bind/refine chronology",
                span,
            ));
        }
        if let Some(original) = original {
            budget
                .charge_metadata(1, 1, std::mem::size_of::<CpuSourceControlInputSortSeed>())
                .map_err(|cause| cursor_error(cause, span))?;
            let seed = Rc::new(CpuSourceControlInputSortSeed {
                input_ordinal,
                identity,
                current: self.core.current_control_binding(identity, span)?.clone(),
                original: Rc::clone(original),
                receipt,
                refinement,
            });
            self.source_type_history
                .stamped
                .record_input_seed(&seed, solver, budget, span)?;
            self.source_type_history.stamped.bind_current_control_port(
                CpuPortableControlLane::ControlStep(seed.receipt().action().ordinal()),
                &[
                    control::ControlMapSite::Operation,
                    control::ControlMapSite::DataInput(input_ordinal),
                ],
                identity,
                seed.current(),
                &[],
                sort,
                solver,
                budget,
                span,
            )?;
        }
        self.control_roles.insert(identity, None);
        Ok(identity)
    }
}

impl Lower<'_> {
    pub(in crate::check::shared_templates) fn cpu_bind_source_control_step_ports(
        &mut self,
        world: &mut World,
        step: &Rc<CpuSourceControlSuccessfulStep>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        step.operation().authenticates(&world.cpu, span)?;
        world
            .cpu
            .source_type_history
            .stamped
            .bind_successful_step_ports(
                step,
                &self.cpu_worker_types,
                &mut self.solver,
                &mut self.budget,
                span,
            )?;
        world.cpu.source_type_history.stamped.bind_transition_ports(
            step,
            &self.cpu_worker_types,
            &mut self.solver,
            &mut self.budget,
            span,
        )
    }
}
fn worker_work_for_port(worker: &UniversalWorker) -> Result<usize, Diagnostic> {
    let mut work = worker
        .parameters
        .len()
        .checked_add(worker.inputs.len())
        .and_then(|n| n.checked_add(worker.outputs.len()))
        .and_then(|n| n.checked_add(worker.modes.len()))
        .and_then(|n| n.checked_add(1))
        .ok_or_else(|| {
            error(
                "worker type catalog comparison work overflow",
                Span::default(),
            )
        })?;
    for relation in worker.relations.iter().flatten() {
        work = work
            .checked_add(relation.path.len())
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| {
                error(
                    "worker type catalog relation work overflow",
                    Span::default(),
                )
            })?;
    }
    Ok(work)
}

#[derive(Clone, Copy)]
enum CurrentSource<'a> {
    Step(
        &'a Rc<CpuSourceControlSuccessfulStep>,
        CpuSourceControlSelectedPhase,
    ),
}
impl<'a> CurrentSource<'a> {
    fn current(
        self,
        identity: ControlIdentity,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<&'a control::ControlCurrentSeal, Diagnostic> {
        let (step, phase) = match self {
            Self::Step(step, phase) => (step, phase),
        };
        let mut selected: Option<&control::ControlCurrentSeal> = None;
        let values = match phase {
            CpuSourceControlSelectedPhase::Operand => step.operands(),
            CpuSourceControlSelectedPhase::Result | CpuSourceControlSelectedPhase::PostState => {
                step.results()
            }
        };
        for value in values {
            for role in value.roles() {
                debit(budget, 1, span)?;
                if role.identity() == identity {
                    same_current_candidate(&mut selected, role.current(), span)?;
                }
                for fact in role.payloads() {
                    debit(budget, 1, span)?;
                    match fact.value() {
                        CpuSourceControlPayload::Control { value, current, .. }
                            if value.identity == Some(identity) =>
                        {
                            same_current_candidate(&mut selected, current, span)?
                        }
                        CpuSourceControlPayload::SavedControl {
                            identity: actual,
                            current,
                            ..
                        } if *actual == identity => {
                            same_current_candidate(&mut selected, current, span)?
                        }
                        CpuSourceControlPayload::MixedRecord(value) => {
                            whole_current(value, identity, &mut selected, 0, budget, span)?
                        }
                        CpuSourceControlPayload::Control { .. }
                        | CpuSourceControlPayload::SavedControl { .. }
                        | CpuSourceControlPayload::Data(_) => {}
                    }
                }
            }
        }
        if let Some(ports) = step.operation().whole_ports() {
            let records = match phase {
                CpuSourceControlSelectedPhase::Operand => ports.before_records(),
                CpuSourceControlSelectedPhase::Result
                | CpuSourceControlSelectedPhase::PostState => ports.after_records(),
            };
            for record in records {
                whole_current(record, identity, &mut selected, 0, budget, span)?;
            }
        }
        if phase != CpuSourceControlSelectedPhase::Operand {
            for post in step.post_states() {
                debit(budget, 1, span)?;
                if post.identity() == identity {
                    same_current_candidate(&mut selected, post.current(), span)?;
                }
            }
        }
        selected.ok_or_else(|| {
            error(
                "implicit control sort lost its genuine selected current-binding seal",
                span,
            )
        })
    }
}
fn same_current_candidate<'a>(
    selected: &mut Option<&'a control::ControlCurrentSeal>,
    candidate: &'a control::ControlCurrentSeal,
    span: Span,
) -> Result<(), Diagnostic> {
    if selected.is_some_and(|prior| !prior.same_current(candidate)) {
        return Err(error(
            "one source operation captured conflicting current control bindings",
            span,
        ));
    }
    *selected = Some(candidate);
    Ok(())
}
fn whole_current<'a>(
    value: &'a CpuSymbolicNativeSourceCallValue,
    identity: ControlIdentity,
    selected: &mut Option<&'a control::ControlCurrentSeal>,
    depth: usize,
    budget: &mut o::CursorBudget,
    span: Span,
) -> Result<(), Diagnostic> {
    fn visit<'a>(
        value: &'a CpuSymbolicNativeSourceCallValue,
        identity: ControlIdentity,
        selected: &mut Option<&'a control::ControlCurrentSeal>,
        depth: usize,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        if depth >= 128 {
            return Err(o::CursorError {
                code: "O300",
                message: "whole selected-control observation nesting exhausted".into(),
            });
        }
        fn candidate<'a>(
            selected: &mut Option<&'a control::ControlCurrentSeal>,
            current: &'a control::ControlCurrentSeal,
        ) -> Result<(), o::CursorError> {
            if selected.is_some_and(|old| !old.same_current(current)) {
                return Err(o::CursorError {
                    code: "O107",
                    message: "one whole observation has conflicting control acquisitions".into(),
                });
            }
            *selected = Some(current);
            Ok(())
        }
        value.visit_observations(budget, |_, kind, budget| {
            let Some(CpuSymbolicNativeSourceCallValueKind::Control(value)) = kind else {
                return Ok(());
            };
            for role in value.roles() {
                budget.charge_metadata(1, 0, 0)?;
                if role.identity() == identity {
                    candidate(selected, role.current())?;
                }
                for fact in role.payloads() {
                    budget.charge_metadata(1, 0, 0)?;
                    match fact.value() {
                        CpuSourceControlPayload::Control { value, current, .. }
                            if value.identity == Some(identity) =>
                        {
                            candidate(selected, current)?
                        }
                        CpuSourceControlPayload::SavedControl {
                            identity: actual,
                            current,
                            ..
                        } if *actual == identity => candidate(selected, current)?,
                        CpuSourceControlPayload::MixedRecord(value) => {
                            visit(value, identity, selected, depth + 1, budget)?
                        }
                        CpuSourceControlPayload::Control { .. }
                        | CpuSourceControlPayload::SavedControl { .. }
                        | CpuSourceControlPayload::Data(_) => {}
                    }
                }
            }
            Ok(())
        })
    }
    visit(value, identity, selected, depth, budget).map_err(|cause| cursor_error(cause, span))
}

#[derive(Clone, Copy)]
enum WorkerPort {
    Input(usize),
    Output(usize),
}
struct SortPortProducer<'a> {
    registry: &'a mut CpuStampedControlTypes,
    workers: &'a [Rc<CpuPortableWorkerTypeEvidence>],
    solver: &'a mut Solver,
    budget: &'a mut o::CursorBudget,
    lane: CpuPortableControlLane,
    source: CurrentSource<'a>,
    path: Vec<control::ControlMapSite>,
    span: Span,
}
impl SortPortProducer<'_> {
    // This closure is private inert traversal, not an operation/success issuer.
    fn at<T>(
        &mut self,
        site: control::ControlMapSite,
        visit: impl FnOnce(&mut Self) -> Result<T, Diagnostic>,
    ) -> Result<T, Diagnostic> {
        if self.path.len() >= 256 {
            return Err(error(
                "implicit control sort path depth exhausted",
                self.span,
            ));
        }
        self.budget
            .charge_metadata(1, 1, std::mem::size_of::<control::ControlMapSite>())
            .map_err(|cause| cursor_error(cause, self.span))?;
        self.path
            .try_reserve(1)
            .map_err(|_| error("implicit control sort path reservation failed", self.span))?;
        self.path.push(site);
        let result = visit(self);
        self.path.pop();
        result
    }
    fn control_sort(
        &mut self,
        identity: ControlIdentity,
        actual: Ty,
        projection: &[crate::infer::CpuFrozenTypeProjection],
    ) -> Result<(), Diagnostic> {
        let current = self.source.current(identity, self.budget, self.span)?;
        self.registry.bind_current_control_port(
            self.lane,
            &self.path,
            identity,
            current,
            projection,
            actual,
            self.solver,
            self.budget,
            self.span,
        )
    }
    fn worker(&mut self, worker: &UniversalWorker) -> Result<usize, Diagnostic> {
        let mut selected = None;
        for (index, candidate) in self.workers.iter().enumerate() {
            debit(self.budget, worker_work_for_port(worker)?, self.span)?;
            if candidate.original == *worker && selected.replace(index).is_some() {
                return Err(error(
                    "actual worker has duplicate registered original type evidence",
                    self.span,
                ));
            }
        }
        selected.ok_or_else(|| {
            error(
                "actual worker lacks its registered original Job type evidence",
                self.span,
            )
        })
    }
    fn worker_sort(
        &mut self,
        identity: ControlIdentity,
        index: usize,
        port: WorkerPort,
        actual: Ty,
    ) -> Result<(), Diagnostic> {
        let current = self.source.current(identity, self.budget, self.span)?;
        self.registry.bind_worker_sort_port(
            self.lane,
            &self.path,
            identity,
            current,
            &self.workers[index],
            port,
            actual,
            self.solver,
            self.budget,
            self.span,
        )
    }
    fn entry<D>(
        &mut self,
        identity: ControlIdentity,
        entry: &control::ControlEntry<Ty, UniversalWorker, D, SourceConditionalEnvelope>,
        depth: usize,
    ) -> Result<(), Diagnostic> {
        if depth >= 128 {
            return Err(error(
                "implicit control packet nesting exhausted",
                self.span,
            ));
        }
        self.at(control::ControlMapSite::Entry, |this| {
            this.control_sort(identity, entry.sort, &[])
        })?;
        self.packet(identity, &entry.packet, depth)
    }
    fn packet<D>(
        &mut self,
        identity: ControlIdentity,
        packet: &control::ControlPacket<Ty, UniversalWorker, D, SourceConditionalEnvelope>,
        depth: usize,
    ) -> Result<(), Diagnostic> {
        debit(self.budget, 1, self.span)?;
        match packet {
            control::ControlPacket::Task(pack) => self.pack(identity, pack, depth),
            control::ControlPacket::Endpoint { payload, .. }
            | control::ControlPacket::Send { payload, .. }
            | control::ControlPacket::Receive { payload, .. } => {
                self.at(control::ControlMapSite::Payload, |this| {
                    this.control_sort(
                        identity,
                        *payload,
                        &[crate::infer::CpuFrozenTypeProjection::ControlArgument(0)],
                    )
                })
            }
            control::ControlPacket::Error => Ok(()),
        }
    }
    fn pack<D>(
        &mut self,
        _identity: ControlIdentity,
        pack: &control::PendingControlPack<Ty, UniversalWorker, D, SourceConditionalEnvelope>,
        depth: usize,
    ) -> Result<(), Diagnostic> {
        if depth >= 128 {
            return Err(error("implicit task packet nesting exhausted", self.span));
        }
        self.worker(pack.worker())?;
        match pack {
            control::PendingControlPack::Input { .. }
            | control::PendingControlPack::Retired { .. } => Ok(()),
            #[cfg(test)]
            control::PendingControlPack::Conditional { .. } => Ok(()),
            control::PendingControlPack::Captured {
                slots, controls, ..
            } => {
                // Slot sorts use canonical sort_from_data, whose real Value
                // original_type is already retained by the core data exporter.
                // They are not implicit sort() calls and are not re-invented here.
                debit(self.budget, slots.len(), self.span)?;
                for (identity, entry) in controls {
                    self.at(control::ControlMapSite::Saved(*identity), |this| {
                        this.entry(*identity, entry, depth + 1)
                    })?;
                }
                Ok(())
            }
            control::PendingControlPack::Completed { controls, .. } => {
                for (_, identity, entry) in controls {
                    self.at(control::ControlMapSite::Saved(*identity), |this| {
                        this.entry(*identity, entry, depth + 1)
                    })?;
                }
                Ok(())
            }
        }
    }
    fn slot_result_sort(
        &mut self,
        identity: ControlIdentity,
        worker: Option<usize>,
        input_ordinal: usize,
        sort: Ty,
    ) -> Result<(), Diagnostic> {
        self.at(
            control::ControlMapSite::Slot(input_ordinal),
            |this| match worker {
                Some(index) => {
                    this.worker_sort(identity, index, WorkerPort::Input(input_ordinal), sort)
                }
                None => this.control_sort(
                    identity,
                    sort,
                    &[crate::infer::CpuFrozenTypeProjection::ControlArgument(0)],
                ),
            },
        )
    }
    fn results(
        &mut self,
        identity: ControlIdentity,
        worker: Option<&UniversalWorker>,
        results: &[ActualResult],
    ) -> Result<(), Diagnostic> {
        let worker = worker.map(|worker| self.worker(worker)).transpose()?;
        for result in results {
            debit(self.budget, 1, self.span)?;
            match result {
                control::JointControlResult::Data {
                    output_ordinal,
                    sort,
                }
                | control::JointControlResult::Borrowed {
                    output_ordinal,
                    sort,
                    ..
                } => {
                    self.at(
                        control::ControlMapSite::Result(*output_ordinal),
                        |this| match worker {
                            Some(index) => this.worker_sort(
                                identity,
                                index,
                                WorkerPort::Output(*output_ordinal),
                                *sort,
                            ),
                            None => this.control_sort(
                                identity,
                                *sort,
                                &[crate::infer::CpuFrozenTypeProjection::ControlArgument(0)],
                            ),
                        },
                    )?;
                }
                control::JointControlResult::Recovered {
                    input_ordinal,
                    sort,
                    ..
                } => self.slot_result_sort(identity, worker, *input_ordinal, *sort)?,
                #[cfg(test)]
                control::JointControlResult::DeclaredControl {
                    input_ordinal,
                    sort,
                    ..
                } => self.slot_result_sort(identity, worker, *input_ordinal, *sort)?,
                control::JointControlResult::Control { .. } => {}
            }
        }
        Ok(())
    }
}
fn owner_identity(owner: control::InputCaptureOwner) -> ControlIdentity {
    match owner {
        control::InputCaptureOwner::Live(identity) => identity,
        control::InputCaptureOwner::Pending { job, .. } => job,
    }
}
fn input_worker<'a>(
    step: &'a CpuSourceControlSuccessfulStep,
    identity: ControlIdentity,
    budget: &mut o::CursorBudget,
    span: Span,
) -> Result<Option<&'a UniversalWorker>, Diagnostic> {
    for value in step.operands() {
        for role in value.roles() {
            debit(budget, 1, span)?;
            if role.identity() != identity {
                continue;
            }
            if let Some(entry) = role.entry() {
                return match &entry.packet {
                    control::ControlPacket::Task(pack) => Ok(Some(pack.worker())),
                    control::ControlPacket::Send { .. }
                    | control::ControlPacket::Receive { .. }
                    | control::ControlPacket::Endpoint { .. } => Ok(None),
                    control::ControlPacket::Error => {
                        Err(error("TaskError has no implicit unpack data sort", span))
                    }
                };
            }
            if let Some(pack) = role.retained() {
                return Ok(Some(pack.worker()));
            }
        }
    }
    Err(error(
        "actual unpack lost its selected original input packet",
        span,
    ))
}

impl CpuStampedControlTypes {
    pub(super) fn bind_successful_step_ports(
        &mut self,
        step: &Rc<CpuSourceControlSuccessfulStep>,
        workers: &[Rc<CpuPortableWorkerTypeEvidence>],
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let raw = step.operation();
        let mut producer = SortPortProducer {
            registry: self,
            workers,
            solver,
            budget,
            lane: CpuPortableControlLane::Relation,
            source: CurrentSource::Step(step, CpuSourceControlSelectedPhase::Operand),
            path: Vec::new(),
            span,
        };
        for (offset, equation) in raw.equations().iter().enumerate() {
            let ordinal = raw
                .first_equation()
                .checked_add(offset)
                .ok_or_else(|| error("actual control equation ordinal overflow", span))?;
            producer.at(control::ControlMapSite::Equation(ordinal), |producer| {
                debit(producer.budget, 1, span)?;
                match equation {
                    control::ControlEquation::ScopeEnter { .. }
                    | control::ControlEquation::ScopeExit { .. }
                    | control::ControlEquation::EnvelopeEqual { .. }
                    | control::ControlEquation::RetireJob { .. }
                    | control::ControlEquation::Input { .. }
                    | control::ControlEquation::Move { .. }
                    | control::ControlEquation::Borrow { .. } => Ok(()),
                    control::ControlEquation::Spawn { output, pack, .. } => {
                        producer.pack(*output, pack, 0)
                    }
                    control::ControlEquation::Join { input, pack, .. } => {
                        producer.pack(*input, pack, 0)
                    }
                    control::ControlEquation::ImportCaptures {
                        owner,
                        worker,
                        results,
                        ..
                    } => producer.results(owner_identity(*owner), Some(worker), results),
                    control::ControlEquation::TaskPacket {
                        owner,
                        before,
                        after,
                    } => {
                        producer.at(control::ControlMapSite::PacketBefore, |producer| {
                            producer.pack(owner_identity(*owner), before, 0)
                        })?;
                        producer.source =
                            CurrentSource::Step(step, CpuSourceControlSelectedPhase::Result);
                        let result = producer
                            .at(control::ControlMapSite::PacketAfter, |producer| {
                                producer.pack(owner_identity(*owner), after, 0)
                            });
                        producer.source =
                            CurrentSource::Step(step, CpuSourceControlSelectedPhase::Operand);
                        result
                    }
                    control::ControlEquation::Unpack { input, results, .. } => {
                        debit(producer.budget, results.len(), span)?;
                        if results.iter().all(|result| {
                            matches!(result, control::JointControlResult::Control { .. })
                        }) {
                            return Ok(());
                        }
                        let worker = input_worker(step, *input, producer.budget, span)?;
                        producer.results(*input, worker, results)
                    }
                    control::ControlEquation::Drop { input, packet, .. } => {
                        producer.packet(*input, packet, 0)
                    }
                    control::ControlEquation::Channel { outputs, .. } => {
                        producer.source =
                            CurrentSource::Step(step, CpuSourceControlSelectedPhase::Result);
                        let result = (|| {
                            for (identity, entry) in outputs {
                                producer
                                    .at(control::ControlMapSite::Live(*identity), |producer| {
                                        producer.entry(*identity, entry, 0)
                                    })?;
                            }
                            Ok(())
                        })();
                        producer.source =
                            CurrentSource::Step(step, CpuSourceControlSelectedPhase::Operand);
                        result
                    }
                    #[cfg(test)]
                    control::ControlEquation::ImportResults {
                        input,
                        worker,
                        ports,
                        ..
                    } => {
                        let worker = producer.worker(worker)?;
                        for port in ports.iter() {
                            producer.at(
                                control::ControlMapSite::Result(port.output_ordinal),
                                |producer| {
                                    producer.worker_sort(
                                        *input,
                                        worker,
                                        WorkerPort::Output(port.output_ordinal),
                                        port.sort,
                                    )
                                },
                            )?;
                        }
                        Ok(())
                    }
                    #[cfg(test)]
                    control::ControlEquation::MaterializeDeclaredControl {
                        output, entry, ..
                    } => {
                        producer.source =
                            CurrentSource::Step(step, CpuSourceControlSelectedPhase::Result);
                        let result = producer
                            .at(control::ControlMapSite::Live(*output), |producer| {
                                producer.entry(*output, entry, 0)
                            });
                        producer.source =
                            CurrentSource::Step(step, CpuSourceControlSelectedPhase::Operand);
                        result
                    }
                }
            })?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn bind_worker_sort_port(
        &mut self,
        lane: CpuPortableControlLane,
        path: &[control::ControlMapSite],
        identity: ControlIdentity,
        current: &control::ControlCurrentSeal,
        evidence: &CpuPortableWorkerTypeEvidence,
        port: WorkerPort,
        actual: Ty,
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<(), Diagnostic> {
        debit(budget, self.observations.len(), span)?;
        let observation = self
            .observations
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, observation)| {
                (observation.kind == CpuStampedControlTypeKind::Control
                    && observation.identity == identity
                    && observation.current.same_current(current))
                .then_some(index)
            })
            .ok_or_else(|| {
                error(
                    "worker result sort lacks the actual selected control acquisition",
                    span,
                )
            })?;
        let original = match port {
            WorkerPort::Input(ordinal) => evidence.inputs.get(ordinal),
            WorkerPort::Output(ordinal) => evidence.outputs.get(ordinal),
        }
        .ok_or_else(|| {
            error(
                "worker sort exceeds its original ordered Job interface",
                span,
            )
        })?;
        solver.validate_frozen_bottom_binding(original, span)?;
        let checked = solver.frozen_bottom_type_binding(
            std::sync::Arc::clone(original.rows()),
            *original.original(),
            original.projection(),
            actual,
            budget,
            span,
        )?;
        solver.require_same_frozen_bottom_type(original, &checked, span)?;
        for prior in &self.ports {
            debit(
                budget,
                prior
                    .path
                    .len()
                    .checked_add(path.len())
                    .and_then(|n| n.checked_add(1))
                    .ok_or_else(|| error("worker sort port comparison overflow", span))?,
                span,
            )?;
            if prior.lane == lane && prior.path == path {
                solver.require_same_frozen_bottom_type(&prior.original, &checked, span)?;
                return Ok(());
            }
        }
        budget
            .charge_metadata(
                path.len().saturating_add(1),
                path.len().saturating_add(1),
                path.len()
                    .checked_mul(std::mem::size_of::<control::ControlMapSite>())
                    .and_then(|n| n.checked_add(std::mem::size_of::<CpuStampedControlTypePort>()))
                    .ok_or_else(|| error("worker sort port bytes overflow", span))?,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        let mut stored = Vec::new();
        stored
            .try_reserve_exact(path.len())
            .map_err(|_| error("worker sort port path reservation failed", span))?;
        stored.extend_from_slice(path);
        self.ports
            .try_reserve(1)
            .map_err(|_| error("worker sort port reservation failed", span))?;
        self.ports.push(CpuStampedControlTypePort {
            lane,
            path: stored,
            observation,
            original: Rc::new(checked),
        });
        Ok(())
    }
}

impl CpuStampedControlTypes {
    pub(super) fn bind_transition_ports(
        &mut self,
        step: &Rc<CpuSourceControlSuccessfulStep>,
        workers: &[Rc<CpuPortableWorkerTypeEvidence>],
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<(), Diagnostic> {
        use control::ControlTransition as T;
        let operation = step.operation();
        let mut producer = SortPortProducer {
            registry: self,
            workers,
            solver,
            budget,
            lane: CpuPortableControlLane::ControlStep(operation.action().ordinal()),
            source: CurrentSource::Step(step, CpuSourceControlSelectedPhase::Operand),
            path: Vec::new(),
            span,
        };
        // Dedicated origins have no ordinary command sort payload. Their full
        // equation ports were bound above from the same opaque receipt.
        let Some(raw) = operation.transition() else {
            return Ok(());
        };
        producer.at(control::ControlMapSite::Operation, |producer| {
            debit(producer.budget, 1, span)?;
            match raw.operation() {
                T::BindInput {
                    input_ordinal,
                    sort,
                    ..
                } => {
                    let control::ControlTransitionResult::Identity(identity) = raw.result() else {
                        return Err(error(
                            "actual recorded BindInput lost its result identity",
                            span,
                        ));
                    };
                    producer.source =
                        CurrentSource::Step(step, CpuSourceControlSelectedPhase::Result);
                    let result = producer.at(
                        control::ControlMapSite::DataInput(*input_ordinal),
                        |producer| producer.control_sort(*identity, *sort, &[]),
                    );
                    producer.source =
                        CurrentSource::Step(step, CpuSourceControlSelectedPhase::Operand);
                    result
                }
                T::ChannelNew { payload, .. } => {
                    let control::ControlTransitionResult::Identities(identities) = raw.result()
                    else {
                        return Err(error(
                            "actual channel creation lost its returned endpoints",
                            span,
                        ));
                    };
                    let identity = identities.first().ok_or_else(|| {
                        error("actual channel creation returned no endpoint", span)
                    })?;
                    producer.source =
                        CurrentSource::Step(step, CpuSourceControlSelectedPhase::Result);
                    let result = producer.at(control::ControlMapSite::Payload, |producer| {
                        producer.control_sort(
                            *identity,
                            *payload,
                            &[crate::infer::CpuFrozenTypeProjection::ControlArgument(0)],
                        )
                    });
                    producer.source =
                        CurrentSource::Step(step, CpuSourceControlSelectedPhase::Operand);
                    result
                }
                T::Channel { input, payload, .. } => {
                    producer.at(control::ControlMapSite::Payload, |producer| {
                        producer.control_sort(
                            *input,
                            *payload,
                            &[crate::infer::CpuFrozenTypeProjection::ControlArgument(0)],
                        )
                    })
                }
                T::Spawn { worker, slots, .. } => {
                    producer.worker(worker)?;
                    // Their canonical mapper calls sort_from_data, never an
                    // unannotated implicit sort. Original Values stay in raw.
                    debit(producer.budget, slots.len(), span)
                }
                T::Access { .. }
                | T::Refine { .. }
                | T::Move { .. }
                | T::Borrow { .. }
                | T::Discard { .. }
                | T::ScopeEnter
                | T::ScopeExit { .. }
                | T::RetireJob { .. }
                | T::EnvelopeEqual { .. }
                | T::Join { .. }
                | T::Unpack { .. }
                | T::PrepareTaskPacket { .. }
                | T::InstallTaskPacket { .. }
                | T::RetainJoinedTaskPacket { .. }
                | T::ImportResults { .. }
                | T::MaterializeDeclaredControl { .. } => Ok(()),
            }
        })?;
        producer.at(
            control::ControlMapSite::TransitionResult,
            |producer| match raw.result() {
                control::ControlTransitionResult::Unpacked(results) => {
                    let T::Unpack { input, .. } = raw.operation() else {
                        return Err(error(
                            "actual unpacked result belongs to a different recorded command",
                            span,
                        ));
                    };
                    debit(producer.budget, results.len(), span)?;
                    if results
                        .iter()
                        .all(|result| matches!(result, control::JointControlResult::Control { .. }))
                    {
                        return Ok(());
                    }
                    let worker = input_worker(step, *input, producer.budget, span)?;
                    producer.results(*input, worker, results)
                }
                control::ControlTransitionResult::Unit
                | control::ControlTransitionResult::Scope(_)
                | control::ControlTransitionResult::Identity(_)
                | control::ControlTransitionResult::Identities(_) => Ok(()),
            },
        )
    }
}
