// Artifact-only insertion as check/shared_templates/cpu_whole_helper_hooks.rs.
// The original evaluator remains the only issuer of PendingHelper. Neither the
// kernel nor a replay caller can construct SuccessfulHelperCompletion.
use super::source_value_recipes::CpuSymbolicSourceValueRecipe;
use super::*;
use std::rc::Rc;

#[path = "cpu_source_helper_phase_engine.rs"]
pub(super) mod helper_phase_engine;
include!("cpu_source_helper_pending_forks.rs");

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CpuWholeHelperOperation {
    Move,
    Borrow {
        kind: LoanKind,
        region: Region,
    },
    Read(AccessKind),
    Retire {
        conditional: bool,
    },
    EndBorrow,
    RegisterSlots {
        empty: bool,
    },
    TakeStorage,
    InitializeStorage {
        replace: bool,
    },
    ProjectPayload {
        family: SharedHandleFamily,
        payload: TypeExpr,
    },
    FieldAction {
        record_type: TypeExpr,
        field: usize,
        action: FieldAction,
    },
    PackFields {
        record_type: TypeExpr,
    },
    VariantNew {
        union_type: TypeExpr,
        variant: usize,
    },
    AssignScalars {
        after_depths: Vec<usize>,
    },
    Allocate {
        storage: bool,
    },
    AllocateConstructor {
        primitive: o::CpuRootPrimitive,
    },
    SharedNew {
        family: SharedHandleFamily,
        payload: TypeExpr,
    },
    SharedRetain {
        family: SharedHandleFamily,
        operation: SharedOperation,
        payload: TypeExpr,
    },
    EnterRegion {
        region: Region,
    },
    ExitRegion {
        region: Region,
    },
    Export {
        coordinate: o::CpuSymbolicDataCoordinate,
        relation: Option<crate::ast::ResultLoan>,
    },
    RetireInactive,
    OrdinaryBlockCleanup,
}

/// Ordered argument occurrences are separate from the unique role registry.
/// In particular, two arguments may refer to the same genuine Copy producer.
#[derive(Clone, Debug)]
pub(crate) struct CpuWholeHelperInvocation {
    operation: CpuWholeHelperOperation,
    operands: Vec<o::CpuSymbolicReplayPort>,
    results: Vec<o::CpuSymbolicReplayPort>,
}
impl CpuWholeHelperInvocation {
    pub(crate) fn operation(&self) -> &CpuWholeHelperOperation {
        &self.operation
    }
    pub(crate) fn operands(&self) -> &[o::CpuSymbolicReplayPort] {
        &self.operands
    }
    pub(crate) fn results(&self) -> &[o::CpuSymbolicReplayPort] {
        &self.results
    }
    pub(crate) fn same_original(
        &self,
        other: &Self,
        budget: &mut o::CursorBudget,
    ) -> Result<bool, o::CursorError> {
        let work = self
            .operands
            .len()
            .checked_add(other.operands.len())
            .and_then(|n| n.checked_add(self.results.len()))
            .and_then(|n| n.checked_add(other.results.len()))
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| limit("whole helper shape size overflow"))?;
        budget.charge_metadata(work, 0, 0)?;
        let operation = match (&self.operation, &other.operation) {
            (
                CpuWholeHelperOperation::Borrow { kind: a, .. },
                CpuWholeHelperOperation::Borrow { kind: b, .. },
            ) => a == b,
            (
                CpuWholeHelperOperation::EnterRegion { .. },
                CpuWholeHelperOperation::EnterRegion { .. },
            )
            | (
                CpuWholeHelperOperation::ExitRegion { .. },
                CpuWholeHelperOperation::ExitRegion { .. },
            ) => true,
            (a, b) => a == b,
        };
        Ok(operation && self.operands == other.operands && self.results == other.results)
    }
}

#[derive(Clone, Debug)]
pub(super) enum CpuWholeHelperEvidence {
    Data,
    Inactive {
        receipt: Rc<o::CpuSymbolicInactiveRetirement>,
        historical: Option<CpuSymbolicSourceValueRecipe>,
    },
    OrdinaryBlockCleanup {
        receipt: Rc<o::CpuSymbolicOrdinaryBlockCleanup>,
    },
}

pub(super) struct SuccessfulHelperCompletion {
    frame: o::CpuSymbolicSourceFrame,
    site: o::CpuSymbolicSourceSite,
    kind: o::CpuSymbolicSemanticEventKind,
    event: o::SourceEvent,
    before: Vec<o::CpuSymbolicReplayValuePort>,
    after: Vec<o::CpuSymbolicReplayValuePort>,
    range: o::CpuSymbolicRootTraceRange,
    evidence: CpuWholeHelperEvidence,
    invocation: CpuWholeHelperInvocation,
    node_permit: Option<Rc<CpuSymbolicSourceNodePermit>>,
    control_events: Vec<Rc<o::CpuSymbolicSourceControlEventReceipt>>,
}
pub(super) type SuccessfulHelperParts = (
    o::CpuSymbolicSourceFrame,
    o::CpuSymbolicSourceSite,
    o::CpuSymbolicSemanticEventKind,
    o::SourceEvent,
    Vec<o::CpuSymbolicReplayValuePort>,
    Vec<o::CpuSymbolicReplayValuePort>,
    o::CpuSymbolicRootTraceRange,
    CpuWholeHelperEvidence,
    CpuWholeHelperInvocation,
    Option<Rc<CpuSymbolicSourceNodePermit>>,
    Vec<Rc<o::CpuSymbolicSourceControlEventReceipt>>,
);

impl SuccessfulHelperCompletion {
    pub(super) fn frame(&self) -> &o::CpuSymbolicSourceFrame {
        &self.frame
    }
    pub(super) fn site(&self) -> &o::CpuSymbolicSourceSite {
        &self.site
    }
    pub(super) fn kind(&self) -> &o::CpuSymbolicSemanticEventKind {
        &self.kind
    }
    pub(super) fn event(&self) -> o::SourceEvent {
        self.event
    }
    pub(super) fn before(&self) -> &[o::CpuSymbolicReplayValuePort] {
        &self.before
    }
    pub(super) fn after(&self) -> &[o::CpuSymbolicReplayValuePort] {
        &self.after
    }
    pub(super) fn range(&self) -> &o::CpuSymbolicRootTraceRange {
        &self.range
    }
    pub(super) fn evidence(&self) -> &CpuWholeHelperEvidence {
        &self.evidence
    }
    pub(super) fn invocation(&self) -> &CpuWholeHelperInvocation {
        &self.invocation
    }
    pub(super) fn node_permit(&self) -> Option<&CpuSymbolicSourceNodePermit> {
        self.node_permit.as_deref()
    }
    pub(super) fn control_events(&self) -> &[Rc<o::CpuSymbolicSourceControlEventReceipt>] {
        &self.control_events
    }
    pub(super) fn into_parts(self) -> SuccessfulHelperParts {
        (
            self.frame,
            self.site,
            self.kind,
            self.event,
            self.before,
            self.after,
            self.range,
            self.evidence,
            self.invocation,
            self.node_permit,
            self.control_events,
        )
    }
}

fn limit(message: &str) -> o::CursorError {
    o::CursorError {
        code: "O300",
        message: message.to_owned(),
    }
}

#[derive(Default)]
pub(super) struct CpuWholeHelperState {
    active: Vec<ActiveHelper>,
    // Outstanding sealed replay context. Consumed exactly once by the outermost
    // whole helper wrapper; absent for ordinary recording.
    replay: Option<CpuWholeReplayContext>,
    // True only while that exact original helper is dispatched in replay.
    replaying: bool,
    replay_type: Option<Ty>,
    replay_permit: Option<Rc<CpuSymbolicSourceNodePermit>>,
    original_queue_frames: Vec<o::CpuSymbolicSourceFrame>,
}
impl CpuWholeHelperState {
    pub(super) fn is_replaying(&self) -> bool {
        self.replaying
    }
}
pub(super) struct CpuWholeReplayContext {
    namespace: CpuWholeHelperNamespace,
    permit: Option<Rc<CpuSymbolicSourceNodePermit>>,
    invocation: CpuWholeHelperInvocation,
    historical: Option<CpuSymbolicSourceValueRecipe>,
    job: Option<usize>,
}
struct ActiveHelper {
    frame: o::CpuSymbolicSourceFrame,
    job: usize,
    transitions: Vec<Rc<o::CpuSymbolicSourceControlEventReceipt>>,
    site: o::CpuSymbolicSourceSite,
    kind: o::CpuSymbolicSemanticEventKind,
    node_permit: Option<Rc<CpuSymbolicSourceNodePermit>>,
    primary_constructor_event: Option<o::SourceEvent>,
}

enum PendingStart {
    Recording(Box<o::CpuSymbolicSemanticEventStart>),
    Replay(Box<CpuWholeHelperNamespace>),
}
pub(in crate::check::shared_templates) struct PendingHelper {
    frame: o::CpuSymbolicSourceFrame,
    site: o::CpuSymbolicSourceSite,
    node_permit: Option<Rc<CpuSymbolicSourceNodePermit>>,
    kind: o::CpuSymbolicSemanticEventKind,
    event: o::SourceEvent,
    before: Vec<o::CpuSymbolicReplayValuePort>,
    invocation: CpuWholeHelperInvocation,
    start: PendingStart,
    depth: usize,
    historical: Option<CpuSymbolicSourceValueRecipe>,
    job: Option<usize>,
}

/// Borrowed queue authorization can only come from a real outstanding kernel
/// replay start. The token stays inside this capsule until successful finish.
pub(super) struct CpuWholeHelperNamespace {
    start: o::CpuSymbolicReplayEventStart,
    frame: o::CpuSymbolicSourceFrame,
    actual_job: usize,
    event: o::SourceEvent,
    site: o::CpuSymbolicSourceSite,
    before: Vec<o::CpuSymbolicReplayValuePort>,
}
impl CpuWholeHelperNamespace {
    pub(super) fn frame(&self) -> &o::CpuSymbolicSourceFrame {
        &self.frame
    }
    pub(super) fn site(&self) -> &o::CpuSymbolicSourceSite {
        &self.site
    }
    pub(super) fn validate_input(
        &self,
        lower: &mut Lower<'_>,
        world: &World,
        value: &Value,
        formal: &o::CpuSymbolicReplayPort,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let bound = self
            .before
            .iter()
            .find(|port| &port.formal == formal)
            .ok_or_else(|| {
                error(
                    "queue helper references an unbound original whole input",
                    span,
                )
            })?;
        let actual =
            lower.cpu_capture_source_value_recipe_for_job(world, self.actual_job, value, span)?;
        bound
            .recipe
            .validate_current(world.cursor.actual(span)?, &mut lower.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        if !bound
            .recipe
            .same_current(&actual, &mut lower.budget)
            .map_err(|cause| cursor_error(cause, span))?
        {
            return Err(error(
                "queue helper changed its exact selected whole input binding",
                span,
            ));
        }
        actual
            .validate_current(world.cursor.actual(span)?, &mut lower.budget)
            .map_err(|cause| cursor_error(cause, span))
    }
}

pub(super) fn whole_role(
    value: &Value,
    span: Span,
) -> Result<o::CpuSymbolicReplayPort, Diagnostic> {
    Ok(match &value.data {
        Data::Copy => o::CpuSymbolicReplayPort::Scalar(value.scalar.ok_or_else(|| {
            error(
                "whole Copy helper input lost its actual defining scalar",
                span,
            )
        })?),
        Data::Leaf(leaf) => match leaf.loan {
            Some(loan) => o::CpuSymbolicReplayPort::Loan(loan),
            None => o::CpuSymbolicReplayPort::Place(leaf.place),
        },
        Data::Record(_) => o::CpuSymbolicReplayPort::Logical(
            value
                .aggregate_root
                .as_ref()
                .ok_or_else(|| error("whole record helper input lost its logical binding", span))?
                .binding()
                .clone(),
        ),
        Data::Control(_) => {
            return Err(error(
                "a whole source control belongs to its original control namespace, not a data recipe port",
                span,
            ));
        }
    })
}

impl Lower<'_> {
    fn cpu_whole_capture_ports(
        &mut self,
        world: &World,
        actual_job: usize,
        values: &[&Value],
        roles: Option<&[o::CpuSymbolicReplayPort]>,
        span: Span,
    ) -> Result<
        (
            Vec<o::CpuSymbolicReplayValuePort>,
            Vec<o::CpuSymbolicReplayPort>,
        ),
        Diagnostic,
    > {
        if roles.is_some_and(|roles| roles.len() != values.len()) {
            return Err(error(
                "replayed whole helper values differ from their original ordered roles",
                span,
            ));
        }
        let mut ports = Vec::new();
        let mut order = Vec::new();
        self.reserve_nodes(&mut ports, values.len(), values.len(), span)?;
        self.reserve_nodes(&mut order, values.len(), values.len(), span)?;
        // One immutable solver-namespace type snapshot serves every whole port.
        let types =
            self.cpu_capture_original_joint_types_for_job(world, actual_job, values, &[], span)?;
        for (ordinal, value) in values.iter().enumerate() {
            let formal = match roles {
                Some(roles) => roles[ordinal].clone(),
                None => whole_role(value, span)?,
            };
            let recipe =
                self.cpu_capture_source_value_recipe_with_types(world, value, &types, span)?;
            if let Some(previous) = ports
                .iter()
                .find(|port: &&o::CpuSymbolicReplayValuePort| port.formal == formal)
            {
                if !previous
                    .recipe
                    .same_current(&recipe, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?
                {
                    return Err(error(
                        "duplicate original whole role has different current values",
                        span,
                    ));
                }
            } else {
                ports.push(o::CpuSymbolicReplayValuePort {
                    formal: formal.clone(),
                    recipe,
                });
            }
            order.push(formal);
        }
        Ok((ports, order))
    }

    fn cpu_whole_is_nested(&self, world: &World, span: Span) -> Result<bool, Diagnostic> {
        let frame = self.source_root_frame(world, span)?;
        Ok(self
            .cpu_whole_helpers
            .active
            .last()
            .is_some_and(|active| &active.frame == frame)
            || self
                .cpu_whole_helpers
                .original_queue_frames
                .last()
                .is_some_and(|active| active == frame))
    }

    #[allow(clippy::too_many_arguments)]
    fn cpu_whole_push(
        &mut self,
        frame: &o::CpuSymbolicSourceFrame,
        site: &o::CpuSymbolicSourceSite,
        kind: &o::CpuSymbolicSemanticEventKind,
        node_permit: Option<&Rc<CpuSymbolicSourceNodePermit>>,
        event: o::SourceEvent,
        job: usize,
        span: Span,
    ) -> Result<usize, Diagnostic> {
        let (entries, bytes) = frame
            .copy_cost()
            .map_err(|cause| cursor_error(cause, span))?;
        self.budget
            .charge_metadata(entries, entries, bytes)
            .map_err(|cause| cursor_error(cause, span))?;
        let depth = self.cpu_whole_helpers.active.len();
        self.cpu_whole_helpers
            .active
            .try_reserve(1)
            .map_err(|_| error("whole helper nesting reservation failed", span))?;
        self.cpu_whole_helpers.active.push(ActiveHelper {
            frame: frame.clone(),
            job,
            transitions: Vec::new(),
            site: site.clone(),
            kind: kind.clone(),
            node_permit: node_permit.cloned(),
            primary_constructor_event: matches!(
                kind,
                o::CpuSymbolicSemanticEventKind::Construct { .. }
            )
            .then_some(event),
        });
        Ok(depth)
    }

    fn cpu_whole_begin_recording(
        &mut self,
        world: &World,
        operation: CpuWholeHelperOperation,
        kind: o::CpuSymbolicSemanticEventKind,
        values: &[&Value],
        span: Span,
    ) -> Result<Option<PendingHelper>, Diagnostic> {
        if let Some(replay) = self.cpu_whole_helpers.replay.take() {
            return self.cpu_whole_begin_replay(world, replay, operation, kind, values, span);
        }
        if !self.source.profile.is_cpu() || !world.cpu.source_root_frame_present() {
            return Ok(None);
        }
        if self.cpu_whole_is_nested(world, span)? {
            return Ok(None);
        }
        let permit = self.cpu_original_node_permit(world, span)?;
        let frame = self.source_root_frame(world, span)?;
        permit
            .matches_original_node(permit.root_node(), frame, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let site = permit
            .source_site(&mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        self.cpu_whole_begin_at(world, operation, kind, values, site, Some(permit), span)
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::check::shared_templates) fn cpu_whole_begin_at(
        &mut self,
        world: &World,
        operation: CpuWholeHelperOperation,
        kind: o::CpuSymbolicSemanticEventKind,
        values: &[&Value],
        site: o::CpuSymbolicSourceSite,
        node_permit: Option<Rc<CpuSymbolicSourceNodePermit>>,
        span: Span,
    ) -> Result<Option<PendingHelper>, Diagnostic> {
        if let Some(replay) = self.cpu_whole_helpers.replay.take() {
            return self.cpu_whole_begin_replay(world, replay, operation, kind, values, span);
        }
        if !self.source.profile.is_cpu() || !world.cpu.source_root_frame_present() {
            return Ok(None);
        }
        if self.cpu_whole_is_nested(world, span)? {
            return Ok(None);
        }
        let job =
            self.cpu_whole_authenticated_job(world, &site, node_permit.as_deref(), &kind, span)?;
        let (before, operands) = self.cpu_whole_capture_ports(world, job, values, None, span)?;
        let event = self.event(span)?;
        let (entries, bytes) = self
            .source_root_frame(world, span)?
            .copy_cost()
            .map_err(|cause| cursor_error(cause, span))?;
        self.budget
            .charge_metadata(entries, entries, bytes)
            .map_err(|cause| cursor_error(cause, span))?;
        let frame = self.source_root_frame(world, span)?.clone();
        let start = world
            .cursor
            .actual(span)?
            .begin_symbolic_cpu_semantic_event(
                &frame,
                frame.source_program(),
                &site,
                kind.clone(),
                event,
                &before,
                &mut self.budget,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        let depth =
            self.cpu_whole_push(&frame, &site, &kind, node_permit.as_ref(), event, job, span)?;
        Ok(Some(PendingHelper {
            frame,
            site,
            node_permit,
            kind,
            event,
            before,
            invocation: CpuWholeHelperInvocation {
                operation,
                operands,
                results: Vec::new(),
            },
            start: PendingStart::Recording(Box::new(start)),
            depth,
            historical: None,
            job: Some(job),
        }))
    }

    fn cpu_whole_pop(
        &mut self,
        pending: &PendingHelper,
        span: Span,
    ) -> Result<ActiveHelper, Diagnostic> {
        if self.cpu_whole_helpers.active.len() != pending.depth.saturating_add(1)
            || self
                .cpu_whole_helpers
                .active
                .last()
                .is_none_or(|active| active.frame != pending.frame)
        {
            return Err(error(
                "whole helper returned across a different active frame",
                span,
            ));
        }
        self.cpu_whole_helpers
            .active
            .pop()
            .ok_or_else(|| error("whole helper lost its pending frame", span))
    }

    pub(in crate::check::shared_templates) fn cpu_whole_finish(
        &mut self,
        world: &mut World,
        pending: Option<PendingHelper>,
        values: &[&Value],
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.cpu_whole_finish_with(world, pending, values, None, span)
    }

    fn cpu_whole_finish_with(
        &mut self,
        world: &mut World,
        pending: Option<PendingHelper>,
        values: &[&Value],
        evidence: Option<CpuWholeHelperEvidence>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let Some(mut pending) = pending else {
            return Ok(());
        };
        let active = self.cpu_whole_pop(&pending, span)?;
        let replay_roles = matches!(pending.start, PendingStart::Replay(_))
            .then(|| pending.invocation.results.clone());
        let range = match &pending.start {
            PendingStart::Recording(start) => world
                .cursor
                .actual(span)?
                .symbolic_cpu_semantic_helper_trace(start, &mut self.budget),
            PendingStart::Replay(namespace) => world
                .cursor
                .actual(span)?
                .symbolic_cpu_replay_helper_trace(&namespace.start, &mut self.budget),
        }
        .map_err(|cause| cursor_error(cause, span))?;
        // Register the genuine SAME-helper logical/native birth links after the
        // original helper succeeded and BEFORE any after-Recipe capture.
        if !matches!(
            pending.invocation.operation(),
            CpuWholeHelperOperation::OrdinaryBlockCleanup
        ) {
            self.cpu_whole_register_storage_links(world, &pending, &range, values, span)?;
        }
        // Replay pairs ordered ACTUAL whole results with the ORIGINAL result
        // roles. It never derives formal roles from actual physical identity.
        let job = pending.job.ok_or_else(|| {
            error(
                "whole helper capture lost its authenticated actual Job",
                span,
            )
        })?;
        let (after, results) =
            self.cpu_whole_capture_ports(world, job, values, replay_roles.as_deref(), span)?;
        if replay_roles.is_none() {
            pending.invocation.results = results;
        }
        let evidence = evidence.unwrap_or(CpuWholeHelperEvidence::Data);
        let completion = SuccessfulHelperCompletion {
            frame: pending.frame,
            site: pending.site,
            kind: pending.kind,
            event: pending.event,
            before: pending.before,
            after,
            range,
            evidence,
            invocation: pending.invocation,
            node_permit: pending.node_permit,
            control_events: active.transitions,
        };
        let executed =
            super::cpu_executed_source_event::CpuSymbolicExecutedSourceEvent::from_success(
                completion,
                &mut self.budget,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        match pending.start {
            PendingStart::Recording(start) => world
                .cursor
                .actual_mut(span)?
                .finish_symbolic_cpu_semantic_event(
                    *start,
                    &executed,
                    executed.after(),
                    &mut self.budget,
                )
                .map(|_| ())
                .map_err(|cause| cursor_error(cause, span)),
            PendingStart::Replay(namespace) => {
                let mapped = namespace.event;
                let receipt = world
                    .cursor
                    .actual(span)?
                    .finish_symbolic_cpu_replay_event(
                        namespace.start,
                        &executed,
                        executed.after(),
                        &mut self.budget,
                    )
                    .map_err(|cause| cursor_error(cause, span))?;
                if receipt.mapped_event() != mapped
                    || receipt.after().len() != executed.after().len()
                {
                    return Err(error(
                        "replayed helper receipt names another event or result list",
                        span,
                    ));
                }
                self.cpu_whole_completed_replay = Some(receipt);
                Ok(())
            }
        }
    }

    pub(in crate::check::shared_templates) fn cpu_whole_abort(
        &mut self,
        pending: Option<PendingHelper>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if let Some(pending) = pending {
            self.cpu_whole_pop(&pending, span)?;
        }
        // The original diagnostic/stop path owns its actual sticky checkpoint.
        // Dropping a pending token never calls from_success or kernel finish.
        Ok(())
    }
}

impl Lower<'_> {
    pub(super) fn move_value(
        &mut self,
        world: &mut World,
        value: Value,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        if matches!(&value.data, Data::Control(_))
            && self.source.profile.is_cpu()
            && world.cpu.source_root_frame_present()
        {
            let scope = self.cpu_whole_begin_control_scope(
                world,
                o::CpuSymbolicSemanticEventKind::Move,
                None,
                span,
            )?;
            let result = self.cpu_whole_move_control_value(world, value, span);
            self.cpu_whole_end_control_scope(world, scope, span)?;
            return result;
        }
        let pending = self.cpu_whole_begin_recording(
            world,
            CpuWholeHelperOperation::Move,
            o::CpuSymbolicSemanticEventKind::Move,
            &[&value],
            span,
        )?;
        match self.cpu_move_value_body(world, value, span) {
            Ok(mut value) => {
                self.cpu_refresh_source_value_lenses(world, &mut value, span)?;
                self.cpu_whole_finish(world, pending, &[&value], span)?;
                Ok(value)
            }
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                Err(cause)
            }
        }
    }

    pub(super) fn cpu_whole_move_at_exit(
        &mut self,
        world: &mut World,
        site: &CpuSymbolicSourceExitSite,
        value: Value,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        world.cursor.actual(span)?;
        if let Some(replay) = self.cpu_whole_helpers.replay.as_ref() {
            let o::CpuSymbolicSourceSite::Exit(actual) = replay.namespace.site() else {
                return Err(error(
                    "replayed lexical Move has no genuine rebound Exit site",
                    span,
                ));
            };
            if !actual
                .same_original(site, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?
            {
                return Err(error(
                    "replayed lexical Move changed its original whole export grant",
                    span,
                ));
            }
            site.authorize_recording(
                replay.namespace.frame(),
                replay.namespace.frame().source_program(),
                &o::CpuSymbolicSemanticEventKind::Move,
                &mut self.budget,
            )
            .map_err(|cause| cursor_error(cause, span))?;
            // cpu_whole_begin_replay validates the operand through its genuine
            // original-to-actual whole namespace, not original recipe equality.
        } else {
            self.cpu_original_validate_local_export_operand(world, site, &value, span)?;
        }
        if matches!(&value.data, Data::Control(_)) {
            if self.cpu_whole_helpers.replay.is_some() {
                return Err(error(
                    "whole control Move must use its genuine control replay transaction",
                    span,
                ));
            }
            let scope = self.cpu_whole_begin_control_scope(
                world,
                o::CpuSymbolicSemanticEventKind::Move,
                Some(o::CpuSymbolicSourceSite::Exit(site.clone())),
                span,
            )?;
            let result = self.cpu_whole_move_control_value(world, value, span);
            self.cpu_whole_end_control_scope(world, scope, span)?;
            return result;
        }
        let pending = self.cpu_whole_begin_at(
            world,
            CpuWholeHelperOperation::Move,
            o::CpuSymbolicSemanticEventKind::Move,
            &[&value],
            o::CpuSymbolicSourceSite::Exit(site.clone()),
            None,
            span,
        )?;
        if pending.is_none() {
            return Err(error(
                "lexical whole Move cannot execute outside its own semantic helper",
                span,
            ));
        }
        let mut pending = pending;
        let result = (|| {
            let mut value = self.cpu_move_value_body(world, value, span)?;
            self.cpu_refresh_source_value_lenses(world, &mut value, span)?;
            self.cpu_whole_finish(world, pending.take(), &[&value], span)?;
            Ok(value)
        })();
        if result.is_err() {
            self.cpu_whole_abort(pending, span)?;
        }
        result
    }

    pub(super) fn cpu_whole_ordinary_cleanup_at_exit(
        &mut self,
        world: &mut World,
        source: &CpuOriginalOrdinaryCleanupSource<'_>,
        span: Span,
    ) -> Result<Rc<o::CpuSymbolicOrdinaryBlockCleanup>, Diagnostic> {
        world.cursor.actual(span)?;
        source
            .site()
            .authorize_recording(
                source.frame(),
                source.program(),
                &o::CpuSymbolicSemanticEventKind::OrdinaryBlockCleanup,
                &mut self.budget,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        if let Some(replay) = self.cpu_whole_helpers.replay.as_ref() {
            let o::CpuSymbolicSourceSite::Exit(actual) = replay.namespace.site() else {
                return Err(error(
                    "ordinary replay has no genuine completed-block Exit site",
                    span,
                ));
            };
            if !actual
                .same_original(source.site(), &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?
            {
                return Err(error(
                    "ordinary replay changed its sealed whole cleanup source",
                    span,
                ));
            }
        }
        let mut values = Vec::new();
        for binding in source.leaving() {
            if let CpuOriginalOrdinaryCleanupValue::CurrentData(recipe) = binding.current() {
                self.reserve_nodes(&mut values, 1, 1, span)?;
                values.push(recipe.metadata());
            }
        }
        for recipe in source.retained() {
            self.reserve_nodes(&mut values, 1, 1, span)?;
            values.push(recipe.metadata());
        }
        for binding in source.retained_locals() {
            if let CpuOriginalOrdinaryCleanupValue::CurrentData(recipe) = binding.current() {
                self.reserve_nodes(&mut values, 1, 1, span)?;
                values.push(recipe.metadata());
            }
        }
        let pending = self.cpu_whole_begin_at(
            world,
            CpuWholeHelperOperation::OrdinaryBlockCleanup,
            o::CpuSymbolicSemanticEventKind::OrdinaryBlockCleanup,
            &values,
            o::CpuSymbolicSourceSite::Exit(source.site().clone()),
            None,
            span,
        )?;
        if pending.is_none() {
            return Err(error(
                "ordinary whole cleanup requires its own genuine semantic helper",
                span,
            ));
        }
        let mut pending = pending;
        let result = (|| {
            let event = self.event(span)?;
            let receipt = world
                .cursor
                .actual_mut(span)?
                .ordinary_symbolic_cpu_block_cleanup(
                    source,
                    event,
                    &self.resource_limits,
                    &mut self.budget,
                )
                .map_err(|cause| cursor_error(cause, span))?;
            receipt
                .validate_current(world.cursor.actual(span)?, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            let mut retained = Vec::new();
            for recipe in receipt.retained().iter().chain(receipt.protected_locals()) {
                self.reserve_nodes(&mut retained, 1, 1, span)?;
                retained.push(recipe.metadata());
            }
            let cost = receipt
                .copy_cost()
                .map_err(|cause| cursor_error(cause, span))?;
            self.budget
                .charge_metadata(cost.0, cost.0, cost.1)
                .map_err(|cause| cursor_error(cause, span))?;
            self.cpu_whole_finish_with(
                world,
                pending.take(),
                &retained,
                Some(CpuWholeHelperEvidence::OrdinaryBlockCleanup {
                    receipt: Rc::clone(&receipt),
                }),
                span,
            )?;
            Ok(receipt)
        })();
        if result.is_err() {
            self.cpu_whole_abort(pending, span)?;
        }
        result
    }

    pub(super) fn borrow_value(
        &mut self,
        world: &mut World,
        value: &Value,
        kind: LoanKind,
        region: Region,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        if matches!(&value.data, Data::Control(_))
            && self.source.profile.is_cpu()
            && world.cpu.source_root_frame_present()
        {
            let mode = if kind == LoanKind::Exclusive {
                InputKind::Exclusive
            } else {
                InputKind::Shared
            };
            let scope = self.cpu_whole_begin_control_scope(
                world,
                o::CpuSymbolicSemanticEventKind::Borrow { mode, region },
                None,
                span,
            )?;
            let result = self.cpu_whole_borrow_control_value(world, value, kind, region, span);
            self.cpu_whole_end_control_scope(world, scope, span)?;
            return result;
        }
        let mode = if kind == LoanKind::Exclusive {
            InputKind::Exclusive
        } else {
            InputKind::Shared
        };
        let pending = self.cpu_whole_begin_recording(
            world,
            CpuWholeHelperOperation::Borrow { kind, region },
            o::CpuSymbolicSemanticEventKind::Borrow { mode, region },
            &[value],
            span,
        )?;
        match self.cpu_borrow_value_body(world, value, kind, region, span) {
            Ok(mut result) => {
                self.cpu_refresh_source_value_lenses(world, &mut result, span)?;
                self.cpu_whole_finish(world, pending, &[value, &result], span)?;
                Ok(result)
            }
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                Err(cause)
            }
        }
    }

    pub(super) fn read(
        &mut self,
        world: &mut World,
        value: &Value,
        kind: AccessKind,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if matches!(&value.data, Data::Control(_))
            && self.source.profile.is_cpu()
            && world.cpu.source_root_frame_present()
        {
            let scope = self.cpu_whole_begin_control_scope(
                world,
                o::CpuSymbolicSemanticEventKind::Access(kind),
                None,
                span,
            )?;
            let result = self.cpu_whole_read_control_value(world, value, kind, span);
            self.cpu_whole_end_control_scope(world, scope, span)?;
            return result;
        }
        let pending = self.cpu_whole_begin_recording(
            world,
            CpuWholeHelperOperation::Read(kind),
            o::CpuSymbolicSemanticEventKind::Access(kind),
            &[value],
            span,
        )?;
        match self.cpu_read_value_body(world, value, kind, span) {
            Ok(()) => self.cpu_whole_finish(world, pending, &[value], span),
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                Err(cause)
            }
        }
    }

    pub(super) fn retire(
        &mut self,
        world: &mut World,
        value: &Value,
        conditional: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if matches!(&value.data, Data::Control(_))
            && self.source.profile.is_cpu()
            && world.cpu.source_root_frame_present()
        {
            let scope = self.cpu_whole_begin_control_scope(
                world,
                o::CpuSymbolicSemanticEventKind::Retire {
                    partial: conditional,
                },
                None,
                span,
            )?;
            let result = self.cpu_whole_retire_control_value(world, value, conditional, span);
            self.cpu_whole_end_control_scope(world, scope, span)?;
            return result;
        }
        if conditional && self.cpu_whole_retire_root_inactive(world, value, span)? {
            let root = value.aggregate_root.clone().ok_or_else(|| {
                error(
                    "inactive whole retirement lost its original logical role",
                    span,
                )
            })?;
            return self.cpu_whole_retire_inactive(world, &root, None, span);
        }
        let pending = self.cpu_whole_begin_recording(
            world,
            CpuWholeHelperOperation::Retire { conditional },
            o::CpuSymbolicSemanticEventKind::Retire {
                partial: conditional,
            },
            &[value],
            span,
        )?;
        match self.cpu_retire_value_body(world, value, conditional, span) {
            Ok(()) => self.cpu_whole_finish(world, pending, &[], span),
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                Err(cause)
            }
        }
    }

    pub(super) fn register_slots(
        &mut self,
        world: &mut World,
        value: &Value,
        empty: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let copy = matches!(
            &value.data,
            Data::Copy | Data::Leaf(Leaf { copy: true, .. })
        );
        let pending = self.cpu_whole_begin_recording(
            world,
            CpuWholeHelperOperation::RegisterSlots { empty },
            o::CpuSymbolicSemanticEventKind::RegisterSlot {
                copy,
                initialized: !empty,
            },
            &[value],
            span,
        )?;
        match self.cpu_register_slots_body(world, value, empty, span) {
            Ok(()) => self.cpu_whole_finish(world, pending, &[value], span),
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                Err(cause)
            }
        }
    }

    pub(super) fn take_storage(
        &mut self,
        world: &mut World,
        storage: &Value,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let pending = self.cpu_whole_begin_recording(
            world,
            CpuWholeHelperOperation::TakeStorage,
            o::CpuSymbolicSemanticEventKind::Take { path: Vec::new() },
            &[storage],
            span,
        )?;
        match self.cpu_take_storage_body(world, storage, span) {
            Ok(mut result) => {
                self.cpu_refresh_source_value_lenses(world, &mut result, span)?;
                self.cpu_whole_finish(world, pending, &[storage, &result], span)?;
                Ok(result)
            }
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                Err(cause)
            }
        }
    }

    pub(super) fn initialize_storage(
        &mut self,
        world: &mut World,
        storage: &Value,
        incoming: Value,
        replace: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let pending = self.cpu_whole_begin_recording(
            world,
            CpuWholeHelperOperation::InitializeStorage { replace },
            o::CpuSymbolicSemanticEventKind::Install {
                path: Vec::new(),
                replace,
            },
            &[storage, &incoming],
            span,
        )?;
        match self.cpu_initialize_storage_body(world, storage, incoming, replace, span) {
            Ok(()) => self.cpu_whole_finish(world, pending, &[storage], span),
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                Err(cause)
            }
        }
    }

    /// Entry is an original lexical block-open permit, never the last AST node.
    pub(super) fn cpu_whole_enter_region(
        &mut self,
        world: &mut World,
        site: &CpuSymbolicSourceEntrySite,
        region: Region,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let pending = self.cpu_whole_begin_at(
            world,
            CpuWholeHelperOperation::EnterRegion { region },
            o::CpuSymbolicSemanticEventKind::EnterRegion { region },
            &[],
            o::CpuSymbolicSourceSite::Entry(site.clone()),
            None,
            span,
        )?;
        match self.cpu_whole_region_body(
            world,
            o::CpuSymbolicSourceSite::Entry(site.clone()),
            Op::BeginRegion { region },
            span,
        ) {
            Ok(()) => self.cpu_whole_finish(world, pending, &[], span),
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                Err(cause)
            }
        }
    }

    pub(super) fn cpu_whole_exit_region(
        &mut self,
        world: &mut World,
        site: &CpuSymbolicSourceExitSite,
        region: Region,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let pending = self.cpu_whole_begin_at(
            world,
            CpuWholeHelperOperation::ExitRegion { region },
            o::CpuSymbolicSemanticEventKind::ExitRegion { region },
            &[],
            o::CpuSymbolicSourceSite::Exit(site.clone()),
            None,
            span,
        )?;
        match self.cpu_whole_region_body(
            world,
            o::CpuSymbolicSourceSite::Exit(site.clone()),
            Op::EndRegion { region },
            span,
        ) {
            Ok(()) => self.cpu_whole_finish(world, pending, &[], span),
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                Err(cause)
            }
        }
    }

    pub(super) fn cpu_whole_retire_at_exit(
        &mut self,
        world: &mut World,
        site: &CpuSymbolicSourceExitSite,
        value: &Value,
        conditional: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if matches!(value.data, Data::Control(_))
            && self.source.profile.is_cpu()
            && world.cpu.source_root_frame_present()
        {
            let scope = self.cpu_whole_begin_control_scope(
                world,
                o::CpuSymbolicSemanticEventKind::Retire {
                    partial: conditional,
                },
                Some(o::CpuSymbolicSourceSite::Exit(site.clone())),
                span,
            )?;
            let result = self.cpu_whole_retire_control_value(world, value, conditional, span);
            self.cpu_whole_end_control_scope(world, scope, span)?;
            return result;
        }
        if conditional && self.cpu_whole_retire_root_inactive(world, value, span)? {
            let root = value.aggregate_root.clone().ok_or_else(|| {
                error(
                    "inactive whole exit retirement lost its original logical role",
                    span,
                )
            })?;
            return self.cpu_whole_retire_inactive(world, &root, Some(site), span);
        }
        let pending = self.cpu_whole_begin_at(
            world,
            CpuWholeHelperOperation::Retire { conditional },
            o::CpuSymbolicSemanticEventKind::Retire {
                partial: conditional,
            },
            &[value],
            o::CpuSymbolicSourceSite::Exit(site.clone()),
            None,
            span,
        )?;
        match self.cpu_retire_value_body(world, value, conditional, span) {
            Ok(()) => self.cpu_whole_finish(world, pending, &[], span),
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                Err(cause)
            }
        }
    }
}

/// Issued only by project_payload, after every original project_leaves borrow
/// succeeded. The operand was captured before the first borrower was created.
pub(crate) struct CpuSymbolicPayloadProjectionSource<'a> {
    permit: Rc<CpuSymbolicSourceNodePermit>,
    node: o::CpuSymbolicRootNode,
    frame: o::CpuSymbolicSourceFrame,
    operand: o::CpuRootOperandReceipt,
    family: SharedHandleFamily,
    event: o::SourceEvent,
    receiver_root: Option<o::CpuSymbolicValueRoot>,
    outputs: Vec<(Vec<usize>, Place, LoanId)>,
    topology: o::CpuSymbolicPayloadProjectionTopology,
    source: std::marker::PhantomData<&'a SourceProgram>,
}
impl CpuSymbolicPayloadProjectionSource<'_> {
    pub(crate) fn permit(&self) -> &CpuSymbolicSourceNodePermit {
        &self.permit
    }
    pub(crate) fn node(&self) -> &o::CpuSymbolicRootNode {
        &self.node
    }
    pub(crate) fn frame(&self) -> &o::CpuSymbolicSourceFrame {
        &self.frame
    }
    pub(crate) fn operand(&self) -> &o::CpuRootOperandReceipt {
        &self.operand
    }
    pub(crate) fn family(&self) -> SharedHandleFamily {
        self.family
    }
    pub(crate) fn event(&self) -> o::SourceEvent {
        self.event
    }
    /// Genuine whole receiver logical root captured BEFORE the helper. Current
    /// issuers require Some even for an external/Input handle; no custody fallback.
    pub(crate) fn receiver_root(&self) -> Option<&o::CpuSymbolicValueRoot> {
        self.receiver_root.as_ref()
    }
    pub(crate) fn outputs(&self) -> &[(Vec<usize>, Place, LoanId)] {
        &self.outputs
    }
    pub(crate) fn topology(&self) -> &o::CpuSymbolicPayloadProjectionTopology {
        &self.topology
    }
}

impl Lower<'_> {
    pub(super) fn cpu_refresh_source_value_lenses(
        &mut self,
        world: &World,
        value: &mut Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        fn refresh(
            lower: &mut Lower<'_>,
            world: &World,
            value: &mut Value,
            tree: Option<&o::CpuDetachedLogicalTree>,
            span: Span,
        ) -> Result<(), Diagnostic> {
            lower.charge(1, span)?;
            if tree.is_some_and(|tree| !tree.live()) {
                return Ok(());
            }
            match &mut value.data {
                Data::Leaf(leaf) => {
                    leaf.source_lens = Some(
                        world
                            .cursor
                            .actual(span)?
                            .symbolic_cpu_source_lens(leaf.place, leaf.loan, &mut lower.budget)
                            .map_err(|cause| cursor_error(cause, span))?,
                    );
                }
                Data::Record(fields) => {
                    for (ordinal, field) in fields.iter_mut().enumerate() {
                        let selected = match tree {
                            Some(tree) if tree.fields().contains(&ordinal) => match tree
                                .field(ordinal, &mut lower.budget)
                                .map_err(|cause| cursor_error(cause, span))?
                            {
                                o::CpuDetachedLogicalField::Missing { .. } => continue,
                                o::CpuDetachedLogicalField::Present(child) => Some(child),
                            },
                            _ => None,
                        };
                        refresh(lower, world, field, selected.as_ref(), span)?;
                    }
                }
                Data::Copy | Data::Control(_) => {}
            }
            Ok(())
        }
        if !self.source.profile.is_cpu() || !world.cpu.source_root_frame_present() {
            return Ok(());
        }
        let cursor = world.cursor.actual(span)?;
        let tree = value
            .aggregate_root
            .as_ref()
            .map(|root| cursor.symbolic_cpu_detached_logical_tree(root, &mut self.budget))
            .transpose()
            .map_err(|cause| cursor_error(cause, span))?;
        refresh(self, world, value, tree.as_ref(), span)
    }

    pub(super) fn project_payload(
        &mut self,
        world: &mut World,
        receiver: &Value,
        ty: Ty,
        family: SharedHandleFamily,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        if !self.source.profile.is_cpu() || !world.cpu.source_root_frame_present() {
            return self.cpu_project_payload_body(world, receiver, ty, family, span);
        }
        let permit = self.cpu_whole_current_permit(world, span)?;
        let payload = match &permit
            .original_node()
            .map_err(|cause| cursor_error(cause, span))?
            .kind
        {
            NodeKind::SharedOperation {
                operation: SharedOperation::Payload,
                family: actual,
                payload,
            } if *actual == family => *payload,
            _ => {
                return Err(error(
                    "payload helper differs from its actual original payload occurrence",
                    span,
                ));
            }
        };
        let Data::Leaf(lender) = &receiver.data else {
            return Err(error(
                "payload helper requires its actual whole handle, not a record's first leaf",
                span,
            ));
        };
        if receiver.aggregate_root.is_none() {
            return Err(error(
                "payload receiver has no genuine logical binding; entry/constructor must bind it once, not the projection",
                span,
            ));
        }
        let operand = world
            .cursor
            .actual(span)?
            .capture_symbolic_cpu_payload_operand(lender.place, lender.loan, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let pending = self.cpu_whole_begin_recording(
            world,
            CpuWholeHelperOperation::ProjectPayload { family, payload },
            o::CpuSymbolicSemanticEventKind::Borrow {
                mode: InputKind::Shared,
                region: self.region,
            },
            &[receiver],
            span,
        )?;
        let mut result = match self.cpu_project_payload_body(world, receiver, ty, family, span) {
            Ok(result) => result,
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                return Err(cause);
            }
        };
        fn outputs(
            lower: &mut Lower<'_>,
            value: &Value,
            path: &mut Vec<usize>,
            result: &mut Vec<(Vec<usize>, Place, LoanId)>,
            span: Span,
        ) -> Result<(), Diagnostic> {
            lower.charge(1, span)?;
            match &value.data {
                Data::Leaf(leaf) => {
                    let loan = leaf.loan.ok_or_else(|| {
                        error(
                            "successful payload result lost its actual newborn loan",
                            span,
                        )
                    })?;
                    lower.reserve_nodes(result, 1, path.len().saturating_add(1), span)?;
                    result.push((path.clone(), leaf.place, loan));
                }
                Data::Record(fields) => {
                    for (ordinal, field) in fields.iter().enumerate() {
                        lower.reserve_nodes(path, 1, 1, span)?;
                        path.push(ordinal);
                        outputs(lower, field, path, result, span)?;
                        path.pop();
                    }
                }
                Data::Copy => {}
                Data::Control(_) => {
                    return Err(error(
                        "successful payload projection contains a control",
                        span,
                    ));
                }
            }
            Ok(())
        }
        let mut actual_outputs = Vec::new();
        outputs(self, &result, &mut Vec::new(), &mut actual_outputs, span)?;
        fn topology(
            lower: &mut Lower<'_>,
            value: &Value,
            span: Span,
        ) -> Result<o::CpuSymbolicPayloadProjectionTopology, Diagnostic> {
            lower.charge(1, span)?;
            Ok(match &value.data {
                Data::Copy => o::CpuSymbolicPayloadProjectionTopology::Copy,
                Data::Leaf(leaf) => o::CpuSymbolicPayloadProjectionTopology::Leaf {
                    place: leaf.place,
                    loan: leaf.loan.ok_or_else(|| {
                        error(
                            "successful payload topology lost its actual newborn loan",
                            span,
                        )
                    })?,
                },
                Data::Record(fields) => {
                    let mut children = Vec::new();
                    lower.reserve_nodes(&mut children, fields.len(), fields.len(), span)?;
                    for field in fields {
                        children.push(topology(lower, field, span)?);
                    }
                    o::CpuSymbolicPayloadProjectionTopology::Record(children)
                }
                Data::Control(_) => {
                    return Err(error(
                        "successful payload topology contains a control",
                        span,
                    ));
                }
            })
        }
        let actual_topology = topology(self, &result, span)?;
        let (entries, bytes) = self
            .source_root_frame(world, span)?
            .copy_cost()
            .map_err(|cause| cursor_error(cause, span))?;
        self.budget
            .charge_metadata(entries, entries, bytes)
            .map_err(|cause| cursor_error(cause, span))?;
        let batch_event = match pending.as_ref() {
            Some(pending) => pending.event,
            None => self.event(span)?,
        };
        let source = CpuSymbolicPayloadProjectionSource {
            node: permit.root_node().clone(),
            frame: self.source_root_frame(world, span)?.clone(),
            permit,
            operand,
            family,
            event: batch_event,
            receiver_root: receiver.aggregate_root.clone(),
            outputs: actual_outputs,
            topology: actual_topology,
            source: std::marker::PhantomData,
        };
        let binding = world
            .cursor
            .actual_mut(span)?
            .record_symbolic_cpu_payload_projection(&source, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        fn install(
            value: &mut Value,
            lenses: &[(LoanId, o::CpuSymbolicSourceLensReceipt)],
            budget: &mut o::CursorBudget,
            span: Span,
        ) -> Result<(), Diagnostic> {
            budget
                .charge_metadata(1, 0, 0)
                .map_err(|cause| cursor_error(cause, span))?;
            match &mut value.data {
                Data::Leaf(leaf) => {
                    let lens = lenses
                        .iter()
                        .find(|(loan, _)| Some(*loan) == leaf.loan)
                        .ok_or_else(|| {
                            error("payload helper lost a returned genuine lens receipt", span)
                        })?;
                    let (entries, bytes) = lens
                        .1
                        .copy_cost()
                        .map_err(|cause| cursor_error(cause, span))?;
                    budget
                        .charge_metadata(entries, entries, bytes)
                        .map_err(|cause| cursor_error(cause, span))?;
                    leaf.source_lens = Some(lens.1.clone());
                }
                Data::Record(fields) => {
                    for field in fields {
                        install(field, lenses, budget, span)?;
                    }
                }
                Data::Copy => {}
                Data::Control(_) => {
                    return Err(error("payload source lens cannot bind a control", span));
                }
            }
            Ok(())
        }
        install(&mut result, binding.lenses(), &mut self.budget, span)?;
        // Compound and zero-leaf projections receive the genuine kernel-issued
        // logical view/loan root from this SAME actual binding+capsule.
        if Self::source_affine(&result) || matches!(result.data, Data::Record(_)) {
            let root = world
                .cursor
                .actual_mut(span)?
                .symbolic_cpu_aggregate_payload_borrow(&binding, &source, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            self.source_sync_value_roots(world, &mut result, root.clone(), span)?;
            self.source_record_aggregate_role(world, &root, self.region, span)?;
        }
        self.cpu_whole_annotate_result(world, pending.as_ref(), &mut result, 0, span)?;
        self.cpu_whole_result_scalars(world, pending.as_ref(), &mut result, span)?;
        self.cpu_whole_finish(world, pending, &[receiver, &result], span)?;
        Ok(result)
    }

    /// This is the real output export, not a caller-ambient escrow round trip.
    pub(super) fn cpu_whole_export_at_exit(
        &mut self,
        world: &mut World,
        site: &CpuSymbolicSourceExitSite,
        value: &Value,
        coordinate: o::CpuSymbolicDataCoordinate,
        relation: Option<&crate::ast::ResultLoan>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let pending = self.cpu_whole_begin_at(
            world,
            CpuWholeHelperOperation::Export {
                coordinate: coordinate.clone(),
                relation: relation.cloned(),
            },
            o::CpuSymbolicSemanticEventKind::Export {
                coordinate: coordinate.clone(),
            },
            &[value],
            o::CpuSymbolicSourceSite::Exit(site.clone()),
            None,
            span,
        )?;
        let recipe = match pending.as_ref().and_then(|pending| pending.before.first()) {
            Some(port) => {
                let (entries, bytes) = port
                    .recipe
                    .copy_cost()
                    .map_err(|cause| cursor_error(cause, span))?;
                self.budget
                    .charge_metadata(entries, entries, bytes)
                    .map_err(|cause| cursor_error(cause, span))?;
                port.recipe.clone()
            }
            None => {
                let job = self.cpu_whole_authenticated_job(
                    world,
                    &o::CpuSymbolicSourceSite::Exit(site.clone()),
                    None,
                    &o::CpuSymbolicSemanticEventKind::Export {
                        coordinate: coordinate.clone(),
                    },
                    span,
                )?;
                self.cpu_capture_source_value_recipe_for_job(world, job, value, span)?
            }
        };
        let result = self.cpu_whole_export_value_body(world, &coordinate, relation, &recipe, span);
        match result {
            Ok(()) => self.cpu_whole_finish(world, pending, &[], span),
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                Err(cause)
            }
        }
    }

    fn cpu_whole_export_value_body(
        &mut self,
        world: &mut World,
        coordinate: &o::CpuSymbolicDataCoordinate,
        relation: Option<&crate::ast::ResultLoan>,
        recipe: &CpuSymbolicSourceValueRecipe,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let (entries, bytes) = self
            .source_root_frame(world, span)?
            .copy_cost()
            .map_err(|cause| cursor_error(cause, span))?;
        self.budget
            .charge_metadata(entries, entries, bytes)
            .map_err(|cause| cursor_error(cause, span))?;
        let frame = self.source_root_frame(world, span)?.clone();
        let event = self.event(span)?;
        world
            .cursor
            .actual_mut(span)?
            .escrow_symbolic_cpu_data_group(
                &frame,
                coordinate,
                relation,
                recipe,
                event,
                &mut self.budget,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        Ok(())
    }
}

impl Lower<'_> {
    /// Shared by the original node pass and whole-helper return boundary.
    /// This is the existing genuine scalar constructor/Copy-slot logic.
    pub(super) fn assign_source_value_scalars(
        &mut self,
        cursor: &mut o::ResourceCursor,
        value: &mut Value,
        inputs: &[u64],
        span: Span,
    ) -> Result<(), Diagnostic> {
        match &mut value.data {
            Data::Copy if value.scalar.is_none() => {
                let scalar = self.scalar_id(span)?;
                let event = self.cpu_whole_constructor_event(span)?;
                let node = self
                    .cpu_source_node
                    .as_ref()
                    .ok_or_else(|| error("scalar producer lost its original source node", span))?;
                cursor
                    .record_symbolic_cpu_scalar_constructor(
                        node,
                        event,
                        scalar,
                        inputs,
                        self.cpu_source_subordinal,
                        &mut self.budget,
                    )
                    .map_err(|cause| cursor_error(cause, span))?;
                self.cpu_source_subordinal = self
                    .cpu_source_subordinal
                    .checked_add(1)
                    .ok_or_else(|| error("scalar constructor port namespace exhausted", span))?;
                value.scalar = Some(scalar);
            }
            Data::Leaf(leaf) if leaf.copy && value.scalar.is_none() => {
                let receipt = cursor
                    .cpu_copy_slot_scalar(leaf.place, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?;
                let scalar = self.scalar_id(span)?;
                cursor
                    .bind_symbolic_cpu_replayed_scalar(scalar, &receipt, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?;
                value.scalar = Some(scalar);
            }
            Data::Record(fields) => {
                for field in fields {
                    self.assign_source_value_scalars(cursor, field, inputs, span)?;
                }
            }
            Data::Copy | Data::Leaf(_) | Data::Control(_) => {}
        }
        Ok(())
    }

    fn cpu_whole_result_scalars(
        &mut self,
        world: &mut World,
        pending: Option<&PendingHelper>,
        value: &mut Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        fn needs_definition(value: &Value) -> bool {
            match &value.data {
                Data::Copy => value.scalar.is_none(),
                Data::Leaf(leaf) => leaf.copy && value.scalar.is_none(),
                Data::Record(fields) => fields.iter().any(needs_definition),
                Data::Control(_) => false,
            }
        }
        if !self.source.profile.is_cpu()
            || !world.cpu.source_root_frame_present()
            || !needs_definition(value)
        {
            return Ok(());
        }
        // Only Present whole Copy VALUE descriptors with captured defining
        // receipts are constructor dependencies. Storage cells and Missing
        // metadata labels never become inputs.
        let mut inputs = Vec::new();
        if let Some(pending) = pending {
            for role in &pending.invocation.operands {
                let recipe = &pending
                    .before
                    .iter()
                    .find(|port| &port.formal == role)
                    .ok_or_else(|| {
                        error("whole helper lost an ordered original scalar operand", span)
                    })?
                    .recipe;
                recipe
                    .visit_scalar_value_definitions(&mut self.budget, |_, label, _, budget| {
                        budget.charge_metadata(1, 1, std::mem::size_of::<u64>())?;
                        inputs.try_reserve(1).map_err(|_| {
                            limit("whole helper scalar dependency reservation failed")
                        })?;
                        inputs.push(label);
                        Ok(())
                    })
                    .map_err(|cause| cursor_error(cause, span))?;
            }
        }
        self.assign_source_value_scalars(world.cursor.actual_mut(span)?, value, &inputs, span)
    }

    fn cpu_whole_construct_kind(
        &mut self,
        world: &World,
        primitive: o::CpuRootPrimitive,
        span: Span,
    ) -> Result<o::CpuSymbolicSemanticEventKind, Diagnostic> {
        let permit = self.cpu_whole_current_permit(world, span)?;
        let source = world
            .cursor
            .actual(span)?
            .symbolic_cpu_root_source(
                permit.root_node(),
                self.cpu_whole_helpers.replay.as_ref().map_or(
                    o::SourceEvent {
                        node: self.next_event,
                        event: 0,
                    },
                    |replay| replay.namespace.event,
                ),
                primitive,
                self.cpu_source_subordinal,
                &mut self.budget,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        Ok(o::CpuSymbolicSemanticEventKind::Construct { source })
    }

    /// Non-CPU profiles and worlds without a source root frame record no whole
    /// helper, so they have no original node permit to consult.
    fn cpu_whole_begin_construct(
        &mut self,
        world: &World,
        operation: CpuWholeHelperOperation,
        primitive: o::CpuRootPrimitive,
        values: &[&Value],
        span: Span,
    ) -> Result<Option<PendingHelper>, Diagnostic> {
        if self.cpu_whole_helpers.replay.is_none()
            && (!self.source.profile.is_cpu() || !world.cpu.source_root_frame_present())
        {
            return Ok(None);
        }
        let kind = self.cpu_whole_construct_kind(world, primitive, span)?;
        self.cpu_whole_begin_recording(world, operation, kind, values, span)
    }

    pub(super) fn pack_fields(
        &mut self,
        world: &mut World,
        ty: Ty,
        fields: Vec<Value>,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        if !self.source.profile.is_cpu()
            || !world.cpu.source_root_frame_present()
            || self.cpu_whole_is_nested(world, span)?
        {
            return self.cpu_pack_fields_body(world, ty, fields, span);
        }
        let permit = self.cpu_whole_current_permit(world, span)?;
        let record_type = match &permit
            .original_node()
            .map_err(|cause| cursor_error(cause, span))?
            .kind
        {
            NodeKind::RecordNewExpr(expression) => *expression,
            NodeKind::RecordNew(ground) => TypeExpr::Ground(*ground),
            _ => {
                return Err(error(
                    "pack_fields lost its actual original record constructor",
                    span,
                ));
            }
        };
        if !self.cpu_whole_helpers.replaying {
            let expected = self.ty(record_type, span)?;
            self.solver.unify_type(ty, expected, span)?;
        }
        let mut values = Vec::new();
        self.reserve_nodes(&mut values, fields.len(), fields.len(), span)?;
        values.extend(fields.iter());
        let kind = self.cpu_whole_construct_kind(world, o::CpuRootPrimitive::Aggregate, span)?;
        let pending = self.cpu_whole_begin_recording(
            world,
            CpuWholeHelperOperation::PackFields { record_type },
            kind,
            &values,
            span,
        )?;
        let mut result = match self.cpu_pack_fields_body(world, ty, fields, span) {
            Ok(result) => result,
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                return Err(cause);
            }
        };
        self.cpu_whole_annotate_result(world, pending.as_ref(), &mut result, 0, span)?;
        self.cpu_whole_result_scalars(world, pending.as_ref(), &mut result, span)?;
        self.cpu_refresh_source_value_lenses(world, &mut result, span)?;
        self.cpu_whole_finish(world, pending, &[&result], span)?;
        Ok(result)
    }

    pub(super) fn field_action(
        &mut self,
        world: &mut World,
        record_type: TypeExpr,
        field: usize,
        action: FieldAction,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu()
            || !world.cpu.source_root_frame_present()
            || self.cpu_whole_is_nested(world, span)?
        {
            return self.cpu_field_action_body(world, record_type, field, action, span);
        }
        let parent = self.clone_value(
            world
                .stack
                .last()
                .ok_or_else(|| error("field action has no original whole receiver", span))?,
            span,
        )?;
        let incoming = if action == FieldAction::Take {
            None
        } else {
            let index = world.stack.len().checked_sub(2).ok_or_else(|| {
                error(
                    "field installation lacks its original whole incoming value",
                    span,
                )
            })?;
            Some(self.clone_value(&world.stack[index], span)?)
        };
        let kind = if action == FieldAction::Take {
            o::CpuSymbolicSemanticEventKind::Take {
                path: vec![LoanPathStep::RecordField(field)],
            }
        } else {
            o::CpuSymbolicSemanticEventKind::Install {
                path: vec![LoanPathStep::RecordField(field)],
                replace: action == FieldAction::Replace,
            }
        };
        let mut operands = Vec::new();
        self.reserve_nodes(&mut operands, 1 + usize::from(incoming.is_some()), 2, span)?;
        operands.push(&parent);
        if let Some(incoming) = &incoming {
            operands.push(incoming);
        }
        let pending = self.cpu_whole_begin_recording(
            world,
            CpuWholeHelperOperation::FieldAction {
                record_type,
                field,
                action,
            },
            kind,
            &operands,
            span,
        )?;
        match self.cpu_field_action_body(world, record_type, field, action, span) {
            Ok(()) => {
                let mut extracted = if action == FieldAction::Take {
                    Some(self.clone_value(
                        world.stack.last().ok_or_else(|| {
                            error("successful whole field take lost its actual result", span)
                        })?,
                        span,
                    )?)
                } else {
                    None
                };
                if let Some(extracted) = extracted.as_mut() {
                    self.cpu_whole_result_scalars(world, pending.as_ref(), extracted, span)?;
                    self.cpu_refresh_source_value_lenses(world, extracted, span)?;
                    if let Some(top) = world.stack.last_mut() {
                        *top = self.clone_value(extracted, span)?;
                    }
                }
                let mut results = Vec::new();
                self.reserve_nodes(&mut results, 2, 2, span)?;
                if parent.named {
                    results.push(&parent);
                }
                if let Some(extracted) = extracted.as_ref() {
                    results.push(extracted);
                }
                self.cpu_whole_finish(world, pending, &results, span)
            }
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                Err(cause)
            }
        }
    }
}

impl Lower<'_> {
    /// Only the real constructor callsites consume this scoped primary event.
    /// Preflight checkpoints and nested Move/Read helpers never consume it.
    pub(super) fn cpu_whole_constructor_event(
        &mut self,
        span: Span,
    ) -> Result<o::SourceEvent, Diagnostic> {
        if let Some(event) = self
            .cpu_whole_helpers
            .active
            .last_mut()
            .and_then(|active| active.primary_constructor_event.take())
        {
            return Ok(event);
        }
        self.event(span)
    }

    pub(super) fn cpu_whole_active_source<'w>(
        &'w self,
        world: &World,
        span: Span,
    ) -> Result<
        (
            &'w o::CpuSymbolicSourceSite,
            &'w o::CpuSymbolicSemanticEventKind,
            Option<&'w CpuSymbolicSourceNodePermit>,
        ),
        Diagnostic,
    > {
        let frame = self.source_root_frame(world, span)?;
        let active = self
            .cpu_whole_helpers
            .active
            .last()
            .filter(|active| &active.frame == frame)
            .ok_or_else(|| {
                error(
                    "source operation has no actual whole-helper site and frame",
                    span,
                )
            })?;
        Ok((&active.site, &active.kind, active.node_permit.as_deref()))
    }
}

impl Lower<'_> {
    fn cpu_whole_original_allocation_type(
        &mut self,
        node: &Node,
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        match &node.kind {
            NodeKind::Word(name) if Primitive::parse(name) == Some(Primitive::BufferNew) => {
                self.solver.concrete(Type::BufferI64, span)
            }
            NodeKind::OctetLiteral { ty, .. } => self.solver.concrete(*ty, span),
            NodeKind::OctetOperation(operation) => self.octet_type(
                operation
                    .output_text()
                    .ok_or_else(|| error("allocation has no original octet result type", span))?,
                span,
            ),
            NodeKind::Cpu(crate::ast::CpuOperation::Atomic { scalar, scope, .. }) => {
                let scalar = self.ty(*scalar, span)?;
                self.solver.intrinsic_application(
                    if *scope == crate::cpu_atomic_contract::Scope::Process {
                        Intrinsic::Atomic
                    } else {
                        Intrinsic::ThreadAtomic
                    },
                    scalar,
                    span,
                )
            }
            _ => Err(error(
                "allocation differs from its authentic original allocating helper",
                span,
            )),
        }
    }

    pub(super) fn allocate(
        &mut self,
        world: &mut World,
        ty: Ty,
        storage: bool,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        if !self.source.profile.is_cpu()
            || !world.cpu.source_root_frame_present()
            || self.cpu_whole_is_nested(world, span)?
        {
            return self.cpu_allocate_value_body(world, ty, storage, span);
        }
        let permit = self.cpu_whole_current_permit(world, span)?;
        if !self.cpu_whole_helpers.replaying {
            let expected = self.cpu_whole_original_allocation_type(
                permit
                    .original_node()
                    .map_err(|cause| cursor_error(cause, span))?,
                span,
            )?;
            self.solver.unify_type(ty, expected, span)?;
        }
        let kind = self.cpu_whole_construct_kind(world, o::CpuRootPrimitive::Allocate, span)?;
        let pending = self.cpu_whole_begin_recording(
            world,
            CpuWholeHelperOperation::Allocate { storage },
            kind,
            &[],
            span,
        )?;
        let mut value = match self.cpu_allocate_value_body(world, ty, storage, span) {
            Ok(value) => value,
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                return Err(cause);
            }
        };
        self.cpu_whole_annotate_result(world, pending.as_ref(), &mut value, 0, span)?;
        self.cpu_whole_result_scalars(world, pending.as_ref(), &mut value, span)?;
        self.cpu_refresh_source_value_lenses(world, &mut value, span)?;
        self.cpu_whole_finish(world, pending, &[&value], span)?;
        Ok(value)
    }

    fn cpu_whole_original_handle_type(
        &mut self,
        node: &Node,
        primitive: o::CpuRootPrimitive,
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        match &node.kind {
            NodeKind::SharedOperation {
                operation,
                family,
                payload,
            } => {
                let payload = self.ty(*payload, span)?;
                let intrinsic = if *operation == SharedOperation::Downgrade {
                    if *family == SharedHandleFamily::LocalStrong {
                        Intrinsic::LocalWeak
                    } else {
                        Intrinsic::AtomicWeak
                    }
                } else {
                    super::super::shared_intrinsic(*family)
                };
                self.solver.intrinsic_application(intrinsic, payload, span)
            }
            NodeKind::SharedMatch {
                operation: SharedMatchOperation::Upgrade,
                family,
                payload,
                ..
            } if primitive == o::CpuRootPrimitive::UpgradeSuccess => {
                let payload = self.ty(*payload, span)?;
                self.solver.intrinsic_application(
                    if *family == SharedHandleFamily::LocalWeak {
                        Intrinsic::LocalShared
                    } else {
                        Intrinsic::AtomicShared
                    },
                    payload,
                    span,
                )
            }
            _ => Err(error(
                "handle constructor differs from its authentic original helper",
                span,
            )),
        }
    }

    pub(super) fn allocate_constructor(
        &mut self,
        world: &mut World,
        ty: Ty,
        primitive: o::CpuRootPrimitive,
        inputs: &[(Vec<usize>, o::CpuRootOperand)],
        whole_inputs: &[&Value],
        span: Span,
    ) -> Result<Value, Diagnostic> {
        if !self.source.profile.is_cpu()
            || !world.cpu.source_root_frame_present()
            || self.cpu_whole_is_nested(world, span)?
        {
            return self.cpu_allocate_constructor_body(world, ty, primitive, inputs, span);
        }
        let permit = self.cpu_whole_current_permit(world, span)?;
        if !self.cpu_whole_helpers.replaying {
            let expected = self.cpu_whole_original_handle_type(
                permit
                    .original_node()
                    .map_err(|cause| cursor_error(cause, span))?,
                primitive,
                span,
            )?;
            self.solver.unify_type(ty, expected, span)?;
        }
        let kind = self.cpu_whole_construct_kind(world, primitive, span)?;
        let pending = self.cpu_whole_begin_recording(
            world,
            CpuWholeHelperOperation::AllocateConstructor { primitive },
            kind,
            whole_inputs,
            span,
        )?;
        let mut value = match self.cpu_allocate_constructor_body(world, ty, primitive, inputs, span)
        {
            Ok(value) => value,
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                return Err(cause);
            }
        };
        self.cpu_whole_annotate_result(world, pending.as_ref(), &mut value, 0, span)?;
        self.cpu_whole_result_scalars(world, pending.as_ref(), &mut value, span)?;
        self.cpu_refresh_source_value_lenses(world, &mut value, span)?;
        self.cpu_whole_finish(world, pending, &[&value], span)?;
        Ok(value)
    }

    pub(super) fn cpu_whole_shared_new(
        &mut self,
        world: &mut World,
        mut input: Value,
        family: SharedHandleFamily,
        payload: TypeExpr,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let handle = if let Some(handle) = self.cpu_whole_helpers.replay_type {
            handle
        } else {
            let ty = self.ty(payload, span)?;
            self.solver
                .intrinsic_application(super::super::shared_intrinsic(family), ty, span)?
        };
        let pending = self.cpu_whole_begin_construct(
            world,
            CpuWholeHelperOperation::SharedNew { family, payload },
            o::CpuRootPrimitive::SharedNew,
            &[&input],
            span,
        )?;
        let result = self.cpu_whole_shared_new_body(world, &mut input, handle, family, span);
        let mut value = match result {
            Ok(value) => value,
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                return Err(cause);
            }
        };
        self.cpu_whole_annotate_result(world, pending.as_ref(), &mut value, 0, span)?;
        self.cpu_refresh_source_value_lenses(world, &mut value, span)?;
        self.cpu_whole_finish(world, pending, &[&value], span)?;
        Ok(value)
    }

    fn cpu_whole_shared_new_body(
        &mut self,
        world: &mut World,
        input: &mut Value,
        handle: Ty,
        family: SharedHandleFamily,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        self.require_owned(world, input, span)?;
        if world.cpu.source_root_frame_present() && !matches!(input.data, Data::Copy) {
            self.source_value_root(world, input, span)?;
        }
        let previous = self.clone_value(input, span)?;
        let input = self.move_value(world, previous, span)?;
        let lifetime = self.owner_lifetime(world, &input, span)?;
        let mut value = self.layout(handle, false, 0, span)?;
        let mut takes = Vec::new();
        for leaf in self.leaves(&input, span)? {
            if leaf.loan.is_some() {
                return Err(error(
                    "shared construction cannot move borrowed payload",
                    span,
                ));
            }
            self.reserve_nodes(&mut takes, 1, 1, span)?;
            takes.push(leaf.place);
        }
        let results = self
            .leaves(&value, span)?
            .into_iter()
            .map(|leaf| leaf.place)
            .collect();
        let inputs = self.constructor_places(world, &input, span)?;
        self.op_event_with_constructor(
            world,
            Op::CallBoundary {
                callee: "shared.new".into(),
                takes,
                results,
            },
            Some((
                o::CpuRootPrimitive::SharedNew,
                &inputs,
                input.aggregate_root.as_ref(),
            )),
            span,
        )?;
        self.remember_new_payload(world, &value, &input, family, span)?;
        self.set_lifetime(world, &mut value, lifetime, span)?;
        if world.cpu.source_root_frame_present() {
            self.source_value_root(world, &mut value, span)?;
        }
        Ok(value)
    }

    pub(super) fn cpu_whole_shared_retain(
        &mut self,
        world: &mut World,
        input: Value,
        family: SharedHandleFamily,
        operation: SharedOperation,
        payload: TypeExpr,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let ty = if let Some(ty) = self.cpu_whole_helpers.replay_type {
            ty
        } else {
            let payload_type = self.ty(payload, span)?;
            let intrinsic = if operation == SharedOperation::Downgrade {
                if family == SharedHandleFamily::LocalStrong {
                    Intrinsic::LocalWeak
                } else {
                    Intrinsic::AtomicWeak
                }
            } else {
                super::super::shared_intrinsic(family)
            };
            self.solver
                .intrinsic_application(intrinsic, payload_type, span)?
        };
        let primitive = if operation == SharedOperation::Downgrade {
            o::CpuRootPrimitive::SharedDowngrade
        } else if matches!(
            family,
            SharedHandleFamily::LocalWeak | SharedHandleFamily::AtomicWeak
        ) {
            o::CpuRootPrimitive::WeakRetain
        } else {
            o::CpuRootPrimitive::SharedRetain
        };
        let pending = self.cpu_whole_begin_construct(
            world,
            CpuWholeHelperOperation::SharedRetain {
                family,
                operation,
                payload,
            },
            primitive,
            &[&input],
            span,
        )?;
        let result = self.cpu_whole_shared_retain_body(world, &input, ty, primitive, span);
        let mut value = match result {
            Ok(value) => value,
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                return Err(cause);
            }
        };
        self.cpu_whole_annotate_result(world, pending.as_ref(), &mut value, 0, span)?;
        self.cpu_refresh_source_value_lenses(world, &mut value, span)?;
        self.cpu_whole_finish(world, pending, &[&value], span)?;
        Ok(value)
    }

    fn cpu_whole_shared_retain_body(
        &mut self,
        world: &mut World,
        input: &Value,
        ty: Ty,
        primitive: o::CpuRootPrimitive,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        self.read(world, input, AccessKind::Read, span)?;
        let lifetime = self.owner_lifetime(world, input, span)?;
        let inputs = self.constructor_places(world, input, span)?;
        let mut value = self.cpu_allocate_constructor_body(world, ty, primitive, &inputs, span)?;
        self.set_lifetime(world, &mut value, lifetime, span)?;
        self.inherit_payload_pin(&mut value, input, span)?;
        self.temporary(world, input, span)?;
        Ok(value)
    }
}

struct CpuWholeControlScope {
    frame: o::CpuSymbolicSourceFrame,
    depth: usize,
}

impl Lower<'_> {
    pub(super) fn cpu_whole_control_source(
        &mut self,
        world: &World,
        span: Span,
    ) -> Result<
        (
            o::CpuSymbolicSourceSite,
            Option<Rc<CpuSymbolicSourceNodePermit>>,
        ),
        Diagnostic,
    > {
        let frame = self.source_root_frame(world, span)?;
        if let Some(active) = self
            .cpu_whole_helpers
            .active
            .last()
            .filter(|active| &active.frame == frame)
        {
            let (entries, bytes) = active
                .site
                .copy_cost()
                .map_err(|cause| cursor_error(cause, span))?;
            self.budget
                .charge_metadata(entries, entries, bytes)
                .map_err(|cause| cursor_error(cause, span))?;
            return Ok((active.site.clone(), active.node_permit.clone()));
        }
        let permit = self.cpu_whole_current_permit(world, span)?;
        let site = permit
            .source_site(&mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        Ok((site, Some(permit)))
    }

    fn cpu_whole_begin_control_scope(
        &mut self,
        world: &World,
        kind: o::CpuSymbolicSemanticEventKind,
        explicit: Option<o::CpuSymbolicSourceSite>,
        span: Span,
    ) -> Result<CpuWholeControlScope, Diagnostic> {
        let (site, permit) = match explicit {
            Some(site) => (site, None),
            None => self.cpu_whole_control_source(world, span)?,
        };
        let event = self.event(span)?;
        let (entries, bytes) = self
            .source_root_frame(world, span)?
            .copy_cost()
            .map_err(|cause| cursor_error(cause, span))?;
        self.budget
            .charge_metadata(entries, entries, bytes)
            .map_err(|cause| cursor_error(cause, span))?;
        let frame = self.source_root_frame(world, span)?.clone();
        let job = self.cpu_whole_authenticated_job(world, &site, permit.as_deref(), &kind, span)?;
        let depth = self.cpu_whole_push(&frame, &site, &kind, permit.as_ref(), event, job, span)?;
        Ok(CpuWholeControlScope { frame, depth })
    }

    fn cpu_whole_end_control_scope(
        &mut self,
        world: &World,
        scope: CpuWholeControlScope,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.source_root_frame(world, span)? != &scope.frame
            || self.cpu_whole_helpers.active.len() != scope.depth.saturating_add(1)
            || self
                .cpu_whole_helpers
                .active
                .last()
                .is_none_or(|active| active.frame != scope.frame)
        {
            return Err(error(
                "whole control helper returned across its actual source frame",
                span,
            ));
        }
        self.cpu_whole_helpers.active.pop();
        Ok(())
    }
}

impl Lower<'_> {
    fn cpu_whole_current_permit(
        &mut self,
        world: &World,
        span: Span,
    ) -> Result<Rc<CpuSymbolicSourceNodePermit>, Diagnostic> {
        if self.cpu_whole_helpers.replaying {
            return self.cpu_whole_helpers.replay_permit.clone().ok_or_else(|| {
                error(
                    "replayed original helper has no rebound source node permit",
                    span,
                )
            });
        }
        self.cpu_original_node_permit(world, span)
    }

    /// A conditional whole retirement is inactive only when the canonical logical
    /// ledger holds an exact Moved/Retired tombstone for this role. Missing,
    /// custody, header, queued, installed and exported roles stay ordinary errors.
    fn cpu_whole_retire_root_inactive(
        &mut self,
        world: &World,
        value: &Value,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        if !self.source.profile.is_cpu() || !world.cpu.source_root_frame_present() {
            return Ok(false);
        }
        let Some(root) = &value.aggregate_root else {
            return Ok(false);
        };
        let status = world
            .cursor
            .actual(span)?
            .symbolic_cpu_value_root_status(root, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        Ok(matches!(
            status.disposition(),
            o::CpuLogicalRootDisposition::Moved { .. } | o::CpuLogicalRootDisposition::Retired
        ))
    }

    /// No live Recipe and no raw DropIfLive: the old whole logical role retires
    /// no owner. The sealed typed receipt is the only evidence.
    pub(super) fn cpu_whole_retire_inactive(
        &mut self,
        world: &mut World,
        root: &o::CpuSymbolicValueRoot,
        exit: Option<&CpuSymbolicSourceExitSite>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let pending = match exit {
            Some(site) => self.cpu_whole_begin_at(
                world,
                CpuWholeHelperOperation::RetireInactive,
                o::CpuSymbolicSemanticEventKind::Retire { partial: true },
                &[],
                o::CpuSymbolicSourceSite::Exit(site.clone()),
                None,
                span,
            )?,
            None => self.cpu_whole_begin_recording(
                world,
                CpuWholeHelperOperation::RetireInactive,
                o::CpuSymbolicSemanticEventKind::Retire { partial: true },
                &[],
                span,
            )?,
        };
        let result = (|| {
            let (site, _) = self.cpu_whole_control_source(world, span)?;
            let proof = world
                .cursor
                .actual(span)?
                .symbolic_cpu_inactive_logical_binding(root, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            let (entries, bytes) = self
                .source_root_frame(world, span)?
                .copy_cost()
                .map_err(|cause| cursor_error(cause, span))?;
            self.budget
                .charge_metadata(entries, entries, bytes)
                .map_err(|cause| cursor_error(cause, span))?;
            let frame = self.source_root_frame(world, span)?.clone();
            let event = self.event(span)?;
            world
                .cursor
                .actual_mut(span)?
                .record_symbolic_cpu_inactive_retirement(
                    proof,
                    &frame,
                    &site,
                    event,
                    &mut self.budget,
                )
                .map_err(|cause| cursor_error(cause, span))
        })();
        match result {
            Ok(receipt) => {
                let mut pending = pending;
                if let Some(pending) = pending
                    .as_mut()
                    .filter(|pending| matches!(pending.start, PendingStart::Recording(_)))
                {
                    // The old role is preserved as an ORIGINAL historical target, never
                    // as a current Data registry entry.
                    self.reserve_nodes(&mut pending.invocation.operands, 1, 1, span)?;
                    pending
                        .invocation
                        .operands
                        .push(o::CpuSymbolicReplayPort::Logical(root.binding().clone()));
                }
                let historical = pending
                    .as_ref()
                    .and_then(|pending| pending.historical.clone());
                self.cpu_whole_finish_with(
                    world,
                    pending,
                    &[],
                    Some(CpuWholeHelperEvidence::Inactive {
                        receipt,
                        historical,
                    }),
                    span,
                )
            }
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                Err(cause)
            }
        }
    }

    fn cpu_whole_begin_replay(
        &mut self,
        world: &World,
        replay: CpuWholeReplayContext,
        operation: CpuWholeHelperOperation,
        kind: o::CpuSymbolicSemanticEventKind,
        values: &[&Value],
        span: Span,
    ) -> Result<Option<PendingHelper>, Diagnostic> {
        let frame = self.source_root_frame(world, span)?;
        if frame != &replay.namespace.frame || self.cpu_whole_is_nested(world, span)? {
            return Err(error(
                "replayed whole helper changed its actual invocation frame or nested its batch",
                span,
            ));
        }
        let actual = CpuWholeHelperInvocation {
            operation,
            operands: replay.invocation.operands.clone(),
            results: replay.invocation.results.clone(),
        };
        let historical = matches!(actual.operation, CpuWholeHelperOperation::RetireInactive);
        if (!historical && values.len() != replay.invocation.operands.len())
            || !replay
                .invocation
                .same_original(&actual, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?
        {
            return Err(error(
                "actual helper wrapper differs from its original whole helper descriptor",
                span,
            ));
        }
        // Each ORIGINAL occurrence retains its own actual whole Value. Equal
        // roles must denote the same exact current captured binding.
        for (role, value) in replay.invocation.operands.iter().zip(values) {
            replay
                .namespace
                .validate_input(self, world, value, role, span)?;
        }
        let frame = replay.namespace.frame.clone();
        let site = replay.namespace.site.clone();
        if let Some(permit) = &replay.permit {
            permit
                .authorize_replay_event(frame.source_program(), &kind, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
        }
        let event = replay.namespace.event;
        let job = replay
            .job
            .ok_or_else(|| error("replayed helper lost its authenticated actual Job", span))?;
        let depth = self.cpu_whole_push(
            &frame,
            &site,
            &kind,
            replay.permit.as_ref(),
            event,
            job,
            span,
        )?;
        Ok(Some(PendingHelper {
            frame,
            site,
            node_permit: replay.permit,
            kind,
            event,
            before: replay.namespace.before.clone(),
            invocation: actual,
            start: PendingStart::Replay(Box::new(replay.namespace)),
            depth,
            historical: replay.historical,
            job: replay.job,
        }))
    }
}

impl Lower<'_> {
    /// Replacement for the existing source_sync_value_roots (the old recursive
    /// symbolic_cpu_aggregate_field version is deleted, not kept as an alias).
    /// It follows the genuine detached current Missing/Present schema. A Missing
    /// field keeps stale Value metadata but receives no logical authority.
    pub(super) fn source_sync_value_roots(
        &mut self,
        world: &World,
        value: &mut Value,
        root: o::CpuSymbolicValueRoot,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.charge(value.count(), span)?;
        let tree = world
            .cursor
            .actual(span)?
            .symbolic_cpu_detached_logical_tree(&root, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        self.source_sync_detached_roots(value, &tree, span)
    }

    fn source_sync_detached_roots(
        &mut self,
        value: &mut Value,
        tree: &o::CpuDetachedLogicalTree,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.charge(1, span)?;
        if let Data::Record(fields) = &mut value.data {
            for (field, child) in fields.iter_mut().enumerate() {
                if !Self::source_affine(child) {
                    child.aggregate_root = None;
                    continue;
                }
                if !tree.fields().contains(&field) {
                    return Err(error(
                        "actual logical schema omits an original affine record field",
                        span,
                    ));
                }
                match tree
                    .field(field, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?
                {
                    o::CpuDetachedLogicalField::Missing { .. } => child.aggregate_root = None,
                    o::CpuDetachedLogicalField::Present(selected) => {
                        self.source_sync_detached_roots(child, &selected, span)?
                    }
                }
            }
        }
        value.aggregate_root = Some(tree.root().clone());
        Ok(())
    }
}

/// Private-issued only after an original whole helper returned Ok. The kernel
/// authenticates its sealed trace and validates every actual binding.
pub(crate) struct CpuSymbolicWholeHelperBindingSource {
    permit: Option<Rc<CpuSymbolicSourceNodePermit>>,
    node: Option<o::CpuSymbolicRootNode>,
    frame: o::CpuSymbolicSourceFrame,
    trace: o::CpuSymbolicRootTraceRange,
    bindings: Vec<(o::CpuSymbolicValueRoot, o::CpuStorageSnapshot)>,
}
impl CpuSymbolicWholeHelperBindingSource {
    pub(crate) fn permit(&self) -> Option<&CpuSymbolicSourceNodePermit> {
        self.permit.as_deref()
    }
    pub(crate) fn node(&self) -> Option<&o::CpuSymbolicRootNode> {
        self.node.as_ref()
    }
    pub(crate) fn frame(&self) -> &o::CpuSymbolicSourceFrame {
        &self.frame
    }
    pub(crate) fn trace(&self) -> &o::CpuSymbolicRootTraceRange {
        &self.trace
    }
    pub(crate) fn bindings(&self) -> &[(o::CpuSymbolicValueRoot, o::CpuStorageSnapshot)] {
        &self.bindings
    }
}

impl Lower<'_> {
    fn cpu_whole_register_storage_links(
        &mut self,
        world: &mut World,
        pending: &PendingHelper,
        range: &o::CpuSymbolicRootTraceRange,
        values: &[&Value],
        span: Span,
    ) -> Result<(), Diagnostic> {
        fn collect(
            lower: &mut Lower<'_>,
            world: &World,
            value: &Value,
            selected: Option<&o::CpuDetachedLogicalTree>,
            output: &mut Vec<(o::CpuSymbolicValueRoot, o::CpuStorageSnapshot)>,
            span: Span,
        ) -> Result<(), Diagnostic> {
            lower.charge(1, span)?;
            if selected.is_some_and(|tree| !tree.live()) {
                return Ok(());
            }
            match &value.data {
                Data::Leaf(leaf) if !leaf.copy => {
                    let root = selected
                        .map(o::CpuDetachedLogicalTree::root)
                        .or(value.aggregate_root.as_ref())
                        .ok_or_else(|| {
                            error("a present result lost its genuine logical binding", span)
                        })?;
                    let projection = lower.cpu_leaf_projection(world, leaf, &[], span)?;
                    let snapshot = world
                        .cursor
                        .actual(span)?
                        .symbolic_cpu_storage_snapshot(
                            leaf.place,
                            leaf.loan,
                            &projection,
                            &mut lower.budget,
                        )
                        .map_err(|cause| cursor_error(cause, span))?;
                    lower.reserve_nodes(output, 1, 1, span)?;
                    output.push((root.clone(), snapshot));
                }
                Data::Record(fields) => {
                    for (ordinal, field) in fields.iter().enumerate() {
                        let child = match selected {
                            Some(tree) if tree.fields().contains(&ordinal) => match tree
                                .field(ordinal, &mut lower.budget)
                                .map_err(|cause| cursor_error(cause, span))?
                            {
                                o::CpuDetachedLogicalField::Missing { .. } => continue,
                                o::CpuDetachedLogicalField::Present(child) => Some(child),
                            },
                            _ => None,
                        };
                        collect(lower, world, field, child.as_ref(), output, span)?;
                    }
                }
                Data::Leaf(_) | Data::Copy | Data::Control(_) => {}
            }
            Ok(())
        }
        if !self.source.profile.is_cpu() || !world.cpu.source_root_frame_present() {
            return Ok(());
        }
        let mut bindings = Vec::new();
        let cursor = world.cursor.actual(span)?;
        for value in values {
            let tree = value
                .aggregate_root
                .as_ref()
                .map(|root| cursor.symbolic_cpu_detached_logical_tree(root, &mut self.budget))
                .transpose()
                .map_err(|cause| cursor_error(cause, span))?;
            collect(self, world, value, tree.as_ref(), &mut bindings, span)?;
        }
        if bindings.is_empty() {
            return Ok(());
        }
        let cost = range
            .copy_cost()
            .map_err(|cause| cursor_error(cause, span))?;
        self.budget
            .charge_metadata(cost.0, cost.0, cost.1)
            .map_err(|cause| cursor_error(cause, span))?;
        let source = CpuSymbolicWholeHelperBindingSource {
            permit: pending.node_permit.clone(),
            node: pending
                .node_permit
                .as_ref()
                .map(|permit| permit.root_node().clone()),
            frame: pending.frame.clone(),
            trace: range.clone(),
            bindings,
        };
        world
            .cursor
            .actual_mut(span)?
            .bind_symbolic_cpu_whole_helper_storage_links(&source, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))
    }
}

pub(crate) struct CpuSymbolicEntryStorageBindingsSource<'a> {
    permit: &'a CpuSymbolicSourceEntryPermit,
    frame: &'a o::CpuSymbolicSourceFrame,
    bindings: Vec<(
        o::CpuSymbolicEntryCoordinate,
        o::CpuSymbolicValueRoot,
        o::CpuStorageSnapshot,
    )>,
}
impl CpuSymbolicEntryStorageBindingsSource<'_> {
    pub(crate) fn permit(&self) -> &CpuSymbolicSourceEntryPermit {
        self.permit
    }
    pub(crate) fn frame(&self) -> &o::CpuSymbolicSourceFrame {
        self.frame
    }
    pub(crate) fn bindings(
        &self,
    ) -> &[(
        o::CpuSymbolicEntryCoordinate,
        o::CpuSymbolicValueRoot,
        o::CpuStorageSnapshot,
    )] {
        &self.bindings
    }
}

impl Lower<'_> {
    /// Call after actual ordinary and inherited root binding and scalar input
    /// definitions, before the first Recipe or original body helper is recorded.
    /// The permit comes from the genuine original inventory and source frame;
    /// it is not a lexical EnterRegion permit or a source-label assertion.
    pub(super) fn cpu_bind_source_entry_storage_links(
        &mut self,
        world: &mut World,
        permit: &CpuSymbolicSourceEntryPermit,
        span: Span,
    ) -> Result<(), Diagnostic> {
        #[allow(clippy::too_many_arguments)]
        fn append<'a>(
            lower: &mut Lower<'_>,
            world: &World,
            permit: &'a CpuSymbolicSourceEntryPermit,
            frame: &'a o::CpuSymbolicSourceFrame,
            value: &Value,
            tree: Option<o::CpuDetachedLogicalTree>,
            bindings: &mut Vec<(
                o::CpuSymbolicEntryCoordinate,
                o::CpuSymbolicValueRoot,
                o::CpuStorageSnapshot,
            )>,
            typed_headers: &mut Vec<CpuSymbolicTypedEntryHeaderSource<'a>>,
            depth: usize,
            span: Span,
        ) -> Result<(), Diagnostic> {
            if depth > 256 {
                return Err(error(
                    "original entry storage topology depth exhausted",
                    span,
                ));
            }
            lower
                .budget
                .charge_metadata(1, 0, 0)
                .map_err(|cause| cursor_error(cause, span))?;
            match &value.data {
                Data::Copy => {}
                Data::Control(_) => {
                    return Err(error(
                        "control packet reached ordinary data entry binding adapter",
                        span,
                    ));
                }
                Data::Leaf(leaf) if leaf.copy => {
                    if tree.is_some() {
                        return Err(error(
                            "Copy storage cannot acquire an affine logical entry root",
                            span,
                        ));
                    }
                }
                Data::Leaf(leaf) => {
                    let tree = tree.ok_or_else(|| {
                        error("affine entry leaf lost its genuine logical root", span)
                    })?;
                    if matches!(
                        tree.disposition(),
                        o::CpuLogicalRootDisposition::Moved { .. }
                            | o::CpuLogicalRootDisposition::Retired
                    ) {
                        return Err(error(
                            "inactive token cannot acquire a fresh entry storage link",
                            span,
                        ));
                    }
                    let root = tree.root();
                    let lens = world
                        .cursor
                        .actual(span)?
                        .symbolic_cpu_source_lens(leaf.place, leaf.loan, &mut lower.budget)
                        .map_err(|cause| cursor_error(cause, span))?;
                    let snapshot = world
                        .cursor
                        .actual(span)?
                        .symbolic_cpu_storage_snapshot(
                            leaf.place,
                            leaf.loan,
                            lens.projection(),
                            &mut lower.budget,
                        )
                        .map_err(|cause| cursor_error(cause, span))?;
                    let coordinate = frame
                        .entry_coordinate_for(root.input(), &snapshot, &mut lower.budget)
                        .map_err(|cause| cursor_error(cause, span))?;
                    permit
                        .matches_data_input(&coordinate, frame, &snapshot, &mut lower.budget)
                        .map_err(|cause| cursor_error(cause, span))?;
                    let cost = root
                        .copy_cost()
                        .map_err(|cause| cursor_error(cause, span))?;
                    lower
                        .budget
                        .charge_metadata(cost.0, cost.0, cost.1)
                        .map_err(|cause| cursor_error(cause, span))?;
                    let coordinate_cost = o::CpuWholeCallAlpha::cpu_alpha_copy_cost(&coordinate)
                        .map_err(|cause| cursor_error(cause, span))?;
                    lower
                        .budget
                        .charge_metadata(coordinate_cost.0, coordinate_cost.0, coordinate_cost.1)
                        .map_err(|cause| cursor_error(cause, span))?;
                    // Distinct actual logical binding roles may alias the SAME
                    // immutable input. Never deduplicate by Place or first leaf.
                    lower
                        .budget
                        .charge_metadata(bindings.len().saturating_add(1), 0, 0)
                        .map_err(|cause| cursor_error(cause, span))?;
                    if let Some((_, previous, previous_snapshot)) = bindings
                        .iter()
                        .find(|(_, previous, _)| previous.binding() == root.binding())
                    {
                        if !previous
                            .same_binding(root, &mut lower.budget)
                            .map_err(|cause| cursor_error(cause, span))?
                            || !previous_snapshot
                                .same_binding(&snapshot, &mut lower.budget)
                                .map_err(|cause| cursor_error(cause, span))?
                            || !previous_snapshot
                                .same_current(&snapshot, &mut lower.budget)
                                .map_err(|cause| cursor_error(cause, span))?
                        {
                            return Err(error(
                                "one original entry role has conflicting actual storage equations",
                                span,
                            ));
                        }
                    } else {
                        if let Some(header) = lower.cpu_typed_entry_header_source(
                            permit,
                            frame,
                            &coordinate,
                            root,
                            &snapshot,
                            value,
                            span,
                        )? {
                            lower.reserve_nodes(typed_headers, 1, 1, span)?;
                            typed_headers.push(header);
                        }
                        lower.reserve_nodes(bindings, 1, 1, span)?;
                        bindings.push((coordinate, root.clone(), snapshot));
                    }
                }
                Data::Record(fields) => {
                    let tree = tree.ok_or_else(|| {
                        error("whole entry record lost its genuine logical root", span)
                    })?;
                    for (field, value) in fields.iter().enumerate() {
                        lower
                            .budget
                            .charge_metadata(tree.fields().len().saturating_add(1), 0, 0)
                            .map_err(|cause| cursor_error(cause, span))?;
                        let child = if tree.fields().contains(&field) {
                            match tree
                                .field(field, &mut lower.budget)
                                .map_err(|cause| cursor_error(cause, span))?
                            {
                                o::CpuDetachedLogicalField::Missing { .. } => continue,
                                o::CpuDetachedLogicalField::Present(child) => Some(child),
                            }
                        } else if Lower::source_affine(value) {
                            return Err(error(
                                "affine entry field is outside its actual logical schema",
                                span,
                            ));
                        } else {
                            None
                        };
                        append(
                            lower,
                            world,
                            permit,
                            frame,
                            value,
                            child,
                            bindings,
                            typed_headers,
                            depth + 1,
                            span,
                        )?;
                    }
                }
            }
            Ok(())
        }
        let frame_cost = self
            .source_root_frame(world, span)?
            .copy_cost()
            .map_err(|cause| cursor_error(cause, span))?;
        self.budget
            .charge_metadata(frame_cost.0, frame_cost.0, frame_cost.1)
            .map_err(|cause| cursor_error(cause, span))?;
        let frame = self.source_root_frame(world, span)?.clone();
        if !permit.frame().same_original_invocation(&frame) {
            return Err(error(
                "entry storage capsule changed its actual original invocation",
                span,
            ));
        }
        let mut bindings = Vec::new();
        let mut typed_headers = Vec::new();
        let cursor = world.cursor.actual(span)?;
        for value in &world.inputs {
            if matches!(value.data, Data::Control(_)) {
                continue;
            }
            let tree = value
                .aggregate_root
                .as_ref()
                .map(|root| cursor.symbolic_cpu_detached_logical_tree(root, &mut self.budget))
                .transpose()
                .map_err(|cause| cursor_error(cause, span))?;
            append(
                self,
                world,
                permit,
                &frame,
                value,
                tree,
                &mut bindings,
                &mut typed_headers,
                0,
                span,
            )?;
        }
        // This is the SAME inherited source population already bound by
        // bind_source_inherited_aggregate_inputs, not a guessed packet census.
        for value in world.cpu.latent_values().values() {
            let tree = value
                .aggregate_root
                .as_ref()
                .map(|root| cursor.symbolic_cpu_detached_logical_tree(root, &mut self.budget))
                .transpose()
                .map_err(|cause| cursor_error(cause, span))?;
            append(
                self,
                world,
                permit,
                &frame,
                value,
                tree,
                &mut bindings,
                &mut typed_headers,
                0,
                span,
            )?;
        }
        let source = CpuSymbolicEntryStorageBindingsSource {
            permit,
            frame: &frame,
            bindings,
        };
        world
            .cursor
            .actual_mut(span)?
            .bind_symbolic_cpu_entry_storage_links(&source, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        for header in typed_headers {
            let proof = world
                .cursor
                .actual(span)?
                .symbolic_cpu_typed_entry_header(&header, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            let key = header.provenance();
            world
                .cursor
                .actual_mut(span)?
                .record_symbolic_cpu_entry_header_birth(
                    header.permit(),
                    header.frame(),
                    header.coordinate(),
                    header.snapshot(),
                    &proof,
                    (key.root, key.birth, &key.path),
                    &mut self.budget,
                )
                .map_err(|cause| cursor_error(cause, span))?;
        }
        Ok(())
    }
}

pub(crate) struct CpuSymbolicTypedEntryHeaderSource<'a> {
    permit: &'a CpuSymbolicSourceEntryPermit,
    frame: &'a o::CpuSymbolicSourceFrame,
    coordinate: o::CpuSymbolicEntryCoordinate,
    root: o::CpuSymbolicValueRoot,
    snapshot: o::CpuStorageSnapshot,
    binding: Rc<crate::infer::CpuSymbolicBottomTypeBinding>,
    interface: Rc<CpuOriginalJobInterface>,
    projection: Vec<crate::infer::CpuFrozenTypeProjection>,
    checked_family: SharedHandleFamily,
    provenance: regions::PayloadKey,
}
impl CpuSymbolicTypedEntryHeaderSource<'_> {
    pub(crate) fn permit(&self) -> &CpuSymbolicSourceEntryPermit {
        self.permit
    }
    pub(crate) fn frame(&self) -> &o::CpuSymbolicSourceFrame {
        self.frame
    }
    pub(crate) fn coordinate(&self) -> &o::CpuSymbolicEntryCoordinate {
        &self.coordinate
    }
    pub(crate) fn root(&self) -> &o::CpuSymbolicValueRoot {
        &self.root
    }
    pub(crate) fn snapshot(&self) -> &o::CpuStorageSnapshot {
        &self.snapshot
    }
    pub(crate) fn family(&self) -> SharedHandleFamily {
        self.checked_family
    }
    pub(super) fn provenance(&self) -> &regions::PayloadKey {
        &self.provenance
    }
    pub(crate) fn matches_original_shared_type(
        &self,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        self.permit
            .matches_data_input(&self.coordinate, self.frame, &self.snapshot, budget)?;
        use crate::infer::CpuFrozenTypeProjection as P;
        let ordinal = match &self.coordinate {
            o::CpuSymbolicEntryCoordinate::Input { ordinal, .. } => *ordinal,
            o::CpuSymbolicEntryCoordinate::Inherited(origin) => origin.control_input,
            o::CpuSymbolicEntryCoordinate::QueueMember { .. } => {
                return Err(o::CursorError {
                    code: "O107",
                    message:
                        "queue member header requires its actual payload type occurrence witness"
                            .into(),
                });
            }
        };
        let imported =
            self.interface
                .input_imports()
                .get(ordinal)
                .ok_or_else(|| o::CursorError {
                    code: "O107",
                    message: "typed header exceeds its original input interface".into(),
                })?;
        budget.charge_metadata(self.projection.len().saturating_add(1), 0, 0)?;
        let exact_projection = match &self.coordinate {
            o::CpuSymbolicEntryCoordinate::Input { path, .. } => {
                path.len() == self.projection.len()
                    && path
                        .iter()
                        .zip(&self.projection)
                        .all(|((tag, field), selected)| {
                            *tag == 0 && *selected == P::RecordField(*field)
                        })
            }
            o::CpuSymbolicEntryCoordinate::Inherited(origin) => {
                let prefix_len = origin.control_path.len();
                let slot = match &origin.slot {
                    o::CpuInheritedSlot::Capture(ordinal) => P::WorkerInput(*ordinal),
                    o::CpuInheritedSlot::Result(ordinal) => P::WorkerOutput(*ordinal),
                    o::CpuInheritedSlot::Message | o::CpuInheritedSlot::Received => {
                        P::ControlArgument(0)
                    }
                };
                self.projection.len()
                    == prefix_len
                        .saturating_add(1)
                        .saturating_add(origin.projection.len())
                    && origin
                        .control_path
                        .iter()
                        .enumerate()
                        .all(|(index, ordinal)| {
                            self.projection.get(index) == Some(&P::WorkerInput(*ordinal))
                        })
                    && self.projection.get(prefix_len) == Some(&slot)
                    && origin.projection.iter().enumerate().all(|(index, step)| {
                        let expected = match *step {
                            LoanPathStep::RecordField(field) => P::RecordField(field),
                            LoanPathStep::SharedPayload { family } => P::SharedPayload(family),
                        };
                        self.projection.get(prefix_len + 1 + index) == Some(&expected)
                    })
            }
            o::CpuSymbolicEntryCoordinate::QueueMember { .. } => false,
        };
        if !std::sync::Arc::ptr_eq(self.binding.rows(), self.interface.rows())
            || self.binding.original().source_index() != imported.source_index()
            || !self.binding.original().same_source_sort(imported)
            || self.binding.projection() != self.projection
            || !exact_projection
        {
            return Err(o::CursorError { code: "O107", message:
                "typed header changed its exact original import, substitution, or selected input/control-slot occurrence".into() });
        }
        // checked_family is issued only by the source-private constructor below,
        // after the actual solver validates this original binding and derives its
        // immutable constructor head. No API accepts a caller-supplied family.
        Ok(())
    }
}
impl Lower<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn cpu_typed_entry_header_source<'a>(
        &mut self,
        permit: &'a CpuSymbolicSourceEntryPermit,
        frame: &'a o::CpuSymbolicSourceFrame,
        coordinate: &o::CpuSymbolicEntryCoordinate,
        root: &o::CpuSymbolicValueRoot,
        snapshot: &o::CpuStorageSnapshot,
        value: &Value,
        span: Span,
    ) -> Result<Option<CpuSymbolicTypedEntryHeaderSource<'a>>, Diagnostic> {
        let actual = value
            .ty
            .ok_or_else(|| error("entry data lacks its genuine inferred type", span))?;
        let head = self.solver.intrinsic_parts(actual, span)?;
        let family = match head {
            Some((Intrinsic::LocalShared, _)) => SharedHandleFamily::LocalStrong,
            Some((Intrinsic::LocalWeak, _)) => SharedHandleFamily::LocalWeak,
            Some((Intrinsic::AtomicShared, _)) => SharedHandleFamily::AtomicStrong,
            Some((Intrinsic::AtomicWeak, _)) => SharedHandleFamily::AtomicWeak,
            // Ordinary opaque storage has no header role. This classification
            // is a real type query, never a failed header lookup fallback.
            _ => return Ok(None),
        };
        let binding = value.original_type.as_ref().ok_or_else(|| {
            error(
                "shared entry lacks its checked original imported type occurrence",
                span,
            )
        })?;
        self.solver.validate_frozen_bottom_binding(binding, span)?;
        let derived = self.solver.frozen_bottom_type_binding(
            std::sync::Arc::clone(binding.rows()),
            *binding.original(),
            binding.projection(),
            actual,
            &mut self.budget,
            span,
        )?;
        self.solver
            .require_same_frozen_bottom_type(binding, &derived, span)?;
        let derived_family = match self.solver.intrinsic_parts(binding.sort(), span)? {
            Some((Intrinsic::LocalShared, _)) => SharedHandleFamily::LocalStrong,
            Some((Intrinsic::LocalWeak, _)) => SharedHandleFamily::LocalWeak,
            Some((Intrinsic::AtomicShared, _)) => SharedHandleFamily::AtomicStrong,
            Some((Intrinsic::AtomicWeak, _)) => SharedHandleFamily::AtomicWeak,
            _ => {
                return Err(error(
                    "opaque original source type cannot authorize shared header birth",
                    span,
                ));
            }
        };
        if family != derived_family {
            return Err(error(
                "shared entry changed original Strong/Weak family",
                span,
            ));
        }
        let interface = permit.inventory().interface();
        let Data::Leaf(leaf) = &value.data else {
            return Err(error(
                "shared input header requires its actual selected leaf descriptor",
                span,
            ));
        };
        let provenance = leaf.pin.as_ref().ok_or_else(|| {
            error(
                "typed shared entry lost its actual header provenance metadata",
                span,
            )
        })?;
        self.charge(provenance.count(), span)?;
        let mut projection = Vec::new();
        self.reserve_nodes(
            &mut projection,
            binding.projection().len(),
            binding.projection().len(),
            span,
        )?;
        projection.extend_from_slice(binding.projection());
        let coordinate_cost = o::CpuWholeCallAlpha::cpu_alpha_copy_cost(coordinate)
            .map_err(|cause| cursor_error(cause, span))?;
        let root_cost = root
            .copy_cost()
            .map_err(|cause| cursor_error(cause, span))?;
        let snapshot_cost = snapshot
            .source_copy_cost()
            .map_err(|cause| cursor_error(cause, span))?;
        for cost in [coordinate_cost, root_cost, snapshot_cost] {
            self.budget
                .charge_metadata(cost.0, cost.0, cost.1)
                .map_err(|cause| cursor_error(cause, span))?;
        }
        self.budget
            .charge_metadata(
                3,
                3,
                std::mem::size_of::<CpuSymbolicTypedEntryHeaderSource<'_>>(),
            )
            .map_err(|cause| cursor_error(cause, span))?;
        let source = CpuSymbolicTypedEntryHeaderSource {
            permit,
            frame,
            coordinate: coordinate.clone(),
            root: root.clone(),
            snapshot: snapshot.clone(),
            binding: Rc::clone(binding),
            interface: Rc::clone(interface),
            projection,
            checked_family: derived_family,
            provenance: provenance.clone(),
        };
        source
            .matches_original_shared_type(&mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        Ok(Some(source))
    }
}

impl Lower<'_> {
    pub(in crate::check::shared_templates) fn cpu_whole_region_body(
        &mut self,
        world: &mut World,
        site: o::CpuSymbolicSourceSite,
        operation: Op,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let (entries, bytes) = self
            .source_root_frame(world, span)?
            .copy_cost()
            .map_err(|cause| cursor_error(cause, span))?;
        self.budget
            .charge_metadata(entries, entries, bytes)
            .map_err(|cause| cursor_error(cause, span))?;
        let frame = self.source_root_frame(world, span)?.clone();
        let event = self.event(span)?;
        world
            .cursor
            .actual_mut(span)?
            .apply_symbolic_cpu_plain_operation(
                &frame,
                &site,
                &operation,
                event,
                &self.resource_limits,
                &mut self.budget,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        match operation {
            Op::BeginRegion { region } => {
                self.cpu_record_retirement(world, regions::WorkerRetirement::Region(region), span)?
            }
            Op::EndRegion { region } => world.cpu_retirements.retain(|role| match role {
                regions::WorkerRetirement::Owner { region: actual, .. }
                | regions::WorkerRetirement::Loan { region: actual, .. }
                | regions::WorkerRetirement::Aggregate { region: actual, .. }
                | regions::WorkerRetirement::Control { region: actual, .. }
                | regions::WorkerRetirement::Region(actual) => *actual != region,
                regions::WorkerRetirement::Scope(_) => true,
            }),
            _ => {
                return Err(error(
                    "region helper cannot execute a non-region operation",
                    span,
                ));
            }
        }
        Ok(())
    }
}

impl Lower<'_> {
    fn cpu_whole_annotate_result(
        &mut self,
        world: &World,
        pending: Option<&PendingHelper>,
        value: &mut Value,
        ordinal: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let Some(pending) = pending else {
            return Ok(());
        };
        let permit = pending
            .node_permit
            .as_ref()
            .ok_or_else(|| error("original helper result has no genuine node permit", span))?;
        let grant = self.cpu_original_helper_result_type_permit(
            world,
            permit,
            &pending.invocation.operation,
            ordinal,
            span,
        )?;
        match pending.job {
            None => self.annotate_original_helper_result(&grant, value, span),
            Some(job) => {
                let facts = self
                    .source_facts
                    .ok_or_else(|| error("replay result lacks original source facts", span))?;
                let imports = self
                    .jobs
                    .get_mut(job)
                    .and_then(|job| job.imports.as_mut())
                    .ok_or_else(|| error("replay result lacks genuine callee Job imports", span))?;
                if !Rc::ptr_eq(permit.inventory().interface(), imports.original_interface()) {
                    return Err(error(
                        "replayed helper result crosses its actual Job/interface",
                        span,
                    ));
                }
                imports.annotate_helper_result(
                    self.source,
                    facts,
                    &grant,
                    value,
                    &mut self.solver,
                    &mut self.budget,
                    span,
                )
            }
        }
    }
}

impl Lower<'_> {
    pub(super) fn variant_new(
        &mut self,
        world: &mut World,
        ty: Ty,
        variant: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu()
            || !world.cpu.source_root_frame_present()
            || self.cpu_whole_is_nested(world, span)?
        {
            return self.cpu_variant_new_body(world, ty, variant, span);
        }
        let permit = self.cpu_whole_current_permit(world, span)?;
        let union_type = match &permit
            .original_node()
            .map_err(|cause| cursor_error(cause, span))?
            .kind
        {
            NodeKind::VariantNewExpr {
                union_type,
                variant: original,
            } if *original == variant => *union_type,
            NodeKind::VariantNew {
                union_type,
                variant: original,
            } if *original == variant => TypeExpr::Ground(*union_type),
            _ => {
                return Err(error(
                    "variant helper differs from its actual original constructor",
                    span,
                ));
            }
        };
        if !self.cpu_whole_helpers.replaying {
            let expected = self.ty(union_type, span)?;
            self.solver.unify_type(ty, expected, span)?;
        }
        let variants = self
            .solver
            .symbolic_variants(ty, span)?
            .ok_or_else(|| error("variant constructor lacks universal alternatives", span))?;
        let payload = variants
            .get(variant)
            .ok_or_else(|| error("invalid variant ordinal", span))?;
        let before = if payload.is_some() {
            Some(
                self.clone_value(
                    world
                        .stack
                        .last()
                        .ok_or_else(|| error("variant payload is missing", span))?,
                    span,
                )?,
            )
        } else {
            None
        };
        let mut operands = Vec::new();
        self.reserve_nodes(&mut operands, usize::from(before.is_some()), 1, span)?;
        if let Some(before) = &before {
            operands.push(before);
        }
        let kind = self.cpu_whole_construct_kind(world, o::CpuRootPrimitive::Aggregate, span)?;
        let pending = self.cpu_whole_begin_recording(
            world,
            CpuWholeHelperOperation::VariantNew {
                union_type,
                variant,
            },
            kind,
            &operands,
            span,
        )?;
        if let Err(cause) = self.cpu_variant_new_body(world, ty, variant, span) {
            self.cpu_whole_abort(pending, span)?;
            return Err(cause);
        }
        let mut result = world
            .stack
            .pop()
            .ok_or_else(|| error("variant helper returned no actual result", span))?;
        let completed = (|| {
            self.cpu_whole_annotate_result(world, pending.as_ref(), &mut result, 0, span)?;
            self.cpu_whole_result_scalars(world, pending.as_ref(), &mut result, span)?;
            self.cpu_refresh_source_value_lenses(world, &mut result, span)
        })();
        if let Err(cause) = completed {
            self.cpu_whole_abort(pending, span)?;
            return Err(cause);
        }
        self.cpu_whole_finish(world, pending, &[&result], span)?;
        world.stack.push(result);
        Ok(())
    }

    /// The original node's final SSA-definition pass. Its inputs retain genuine
    /// immutable Copy VALUE receipts before the leaf opcode consumes metadata.
    pub(super) fn assign_source_scalars(
        &mut self,
        world: &mut World,
        inputs: &[Value],
        span: Span,
    ) -> Result<(), Diagnostic> {
        if world.dead || !world.cpu.source_root_frame_present() {
            return Ok(());
        }
        let mut positions = Vec::new();
        let mut after_depths = Vec::new();
        for (index, value) in world.stack.iter().enumerate() {
            if matches!(value.data, Data::Copy) && value.scalar.is_none() {
                self.reserve_nodes(&mut positions, 1, 1, span)?;
                self.reserve_nodes(&mut after_depths, 1, 1, span)?;
                positions.push(index);
                after_depths.push(world.stack.len() - index - 1);
            }
        }
        if positions.is_empty() {
            return Ok(());
        }
        let mut outputs = Vec::new();
        self.reserve_nodes(&mut outputs, positions.len(), positions.len(), span)?;
        for index in &positions {
            outputs.push(self.clone_value(&world.stack[*index], span)?);
        }
        let results =
            self.cpu_whole_define_scalar_results(world, inputs, outputs, after_depths, span)?;
        for (index, value) in positions.into_iter().zip(results) {
            world.stack[index] = value;
        }
        Ok(())
    }

    fn cpu_whole_define_scalar_results(
        &mut self,
        world: &mut World,
        inputs: &[Value],
        mut outputs: Vec<Value>,
        after_depths: Vec<usize>,
        span: Span,
    ) -> Result<Vec<Value>, Diagnostic> {
        let mut operands = Vec::new();
        self.reserve_nodes(&mut operands, inputs.len(), inputs.len(), span)?;
        operands.extend(inputs.iter());
        let pending = self.cpu_whole_begin_construct(
            world,
            CpuWholeHelperOperation::AssignScalars { after_depths },
            o::CpuRootPrimitive::Scalar,
            &operands,
            span,
        )?;
        let completed = (|| {
            for (ordinal, output) in outputs.iter_mut().enumerate() {
                self.cpu_whole_annotate_result(world, pending.as_ref(), output, ordinal, span)?;
                self.cpu_whole_result_scalars(world, pending.as_ref(), output, span)?;
            }
            Ok(())
        })();
        if let Err(cause) = completed {
            self.cpu_whole_abort(pending, span)?;
            return Err(cause);
        }
        let mut results = Vec::new();
        self.reserve_nodes(&mut results, outputs.len(), outputs.len(), span)?;
        results.extend(outputs.iter());
        self.cpu_whole_finish(world, pending, &results, span)?;
        Ok(outputs)
    }
}

impl Lower<'_> {
    pub(super) fn cpu_whole_end_borrow_at_exit(
        &mut self,
        world: &mut World,
        site: &CpuSymbolicSourceExitSite,
        value: &Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if matches!(value.data, Data::Control(_))
            && self.source.profile.is_cpu()
            && world.cpu.source_root_frame_present()
        {
            let scope = self.cpu_whole_begin_control_scope(
                world,
                o::CpuSymbolicSemanticEventKind::EndBorrow,
                Some(o::CpuSymbolicSourceSite::Exit(site.clone())),
                span,
            )?;
            let result = self.cpu_whole_retire_control_value(world, value, false, span);
            self.cpu_whole_end_control_scope(world, scope, span)?;
            return result;
        }
        let pending = self.cpu_whole_begin_at(
            world,
            CpuWholeHelperOperation::EndBorrow,
            o::CpuSymbolicSemanticEventKind::EndBorrow,
            &[value],
            o::CpuSymbolicSourceSite::Exit(site.clone()),
            None,
            span,
        )?;
        match self.cpu_retire_value_body(world, value, false, span) {
            Ok(()) => self.cpu_whole_finish(world, pending, &[], span),
            Err(cause) => {
                self.cpu_whole_abort(pending, span)?;
                Err(cause)
            }
        }
    }
}

impl Lower<'_> {
    pub(super) fn cpu_whole_locate_job(
        &mut self,
        world: &World,
        site: &o::CpuSymbolicSourceSite,
        permit: Option<&CpuSymbolicSourceNodePermit>,
        span: Span,
    ) -> Result<usize, Diagnostic> {
        let frame = self.source_root_frame(world, span)?;
        let job = if let Some(active) = self
            .cpu_whole_helpers
            .active
            .last()
            .filter(|active| &active.frame == frame)
        {
            active.job
        } else {
            self.cpu_evaluating
                .ok_or_else(|| error("original helper has no actual evaluate_job locator", span))?
        };
        let inventory = match site {
            o::CpuSymbolicSourceSite::Node(node) => {
                let permit = permit.ok_or_else(|| {
                    error("original helper has no authentic typed Node permit", span)
                })?;
                permit
                    .matches_original_node(node, frame, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?;
                permit.inventory()
            }
            o::CpuSymbolicSourceSite::Entry(entry) => entry.inventory(),
            o::CpuSymbolicSourceSite::Exit(exit) => exit.context().inventory(),
        };
        let actual = self
            .jobs
            .get(job)
            .ok_or_else(|| error("actual helper Job locator is outside registered Jobs", span))?;
        let registered = actual
            .original_blocks
            .as_ref()
            .ok_or_else(|| error("actual helper Job has no original inventory", span))?;
        let imports = actual
            .imports
            .as_ref()
            .ok_or_else(|| error("actual helper Job has no frozen imports", span))?;
        if !Rc::ptr_eq(inventory, registered)
            || !Rc::ptr_eq(inventory.interface(), imports.original_interface())
            || !site.matches_source(frame.source_program())
        {
            return Err(error(
                "original helper locator does not match its actual inventory/interface/frame",
                span,
            ));
        }
        Ok(job)
    }

    pub(super) fn cpu_whole_authenticated_job(
        &mut self,
        world: &World,
        site: &o::CpuSymbolicSourceSite,
        permit: Option<&CpuSymbolicSourceNodePermit>,
        kind: &o::CpuSymbolicSemanticEventKind,
        span: Span,
    ) -> Result<usize, Diagnostic> {
        let job = self.cpu_whole_locate_job(world, site, permit, span)?;
        let frame = self.source_root_frame(world, span)?;
        site.authorize_recording(frame, frame.source_program(), kind, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        Ok(job)
    }
}
