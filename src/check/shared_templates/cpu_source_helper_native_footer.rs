// Include inside cpu_whole_helper_hooks, after PendingHelper. Native lane only.
// This owns successful-body metadata; it never executes or retries the body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CpuNativeFooterPhase { Pop, Trace, Links, Capture, Completion, Executed, Finish, Done }

pub(super) struct CpuNativeHelperFooter {
    phase: CpuNativeFooterPhase,
    pending: Option<PendingHelper>,
    active: Option<ActiveHelper>,
    range: Option<o::CpuSymbolicRootTraceRange>,
    after: Option<Vec<o::CpuSymbolicReplayValuePort>>,
    evidence: Option<CpuWholeHelperEvidence>,
    completion: Option<SuccessfulHelperCompletion>,
    executed: Option<super::cpu_executed_source_event::CpuSymbolicExecutedSourceEvent>,
    start: Option<PendingStart>,
    // Actual body returns and retained storage/parent outputs in exact port order.
    // The wrapper transfers these values, rather than reconstructing from labels.
    values: Vec<Value>,
}
impl CpuNativeHelperFooter {
    pub(super) fn new(pending: PendingHelper, values: Vec<Value>, evidence: CpuWholeHelperEvidence) -> Self {
        Self { phase: CpuNativeFooterPhase::Pop, pending: Some(pending), active: None,
            range: None, after: None, evidence: Some(evidence), completion: None,
            executed: None, start: None, values }
    }
    pub(super) fn phase(&self) -> CpuNativeFooterPhase { self.phase }
    pub(super) fn values(&self) -> &[Value] { &self.values }
    pub(super) fn into_values(self, span: Span) -> Result<Vec<Value>, (Diagnostic, Self)> {
        if self.phase != CpuNativeFooterPhase::Done {
            return Err((error("native helper footer returned before completion", span), self));
        }
        Ok(self.values)
    }
    pub(super) fn pending(&self) -> Option<&PendingHelper> { self.pending.as_ref() }
    pub(super) fn completion(&self) -> Option<&SuccessfulHelperCompletion> { self.completion.as_ref() }
    pub(super) fn executed(&self) -> Option<&super::cpu_executed_source_event::CpuSymbolicExecutedSourceEvent> {
        self.executed.as_ref()
    }
}

impl Lower<'_> {
    // One explicit PC per commit. Any Err leaves the exact current PC and owned
    // authority in `footer`; callers must retain it, not call abort or reissue.
    pub(super) fn cpu_step_native_helper_footer(&mut self, world: &mut World,
        footer: &mut CpuNativeHelperFooter, span: Span,
    ) -> Result<bool, Diagnostic> {
        match footer.phase {
            CpuNativeFooterPhase::Pop => {
                let pending = footer.pending.as_ref().ok_or_else(|| error("native footer lost pending helper", span))?;
                footer.active = Some(self.cpu_whole_pop(pending, span)?);
                footer.phase = CpuNativeFooterPhase::Trace;
            }
            CpuNativeFooterPhase::Trace => {
                let pending = footer.pending.as_ref().ok_or_else(|| error("native footer lost trace start", span))?;
                let cursor = world.cursor.actual(span)?;
                let range = match &pending.start {
                    PendingStart::Recording(start) => cursor.symbolic_cpu_semantic_helper_trace(start, &mut self.budget),
                    PendingStart::Replay(namespace) => cursor.symbolic_cpu_replay_helper_trace(&namespace.start, &mut self.budget),
                }.map_err(|cause| cursor_error(cause, span))?;
                footer.range = Some(range);
                footer.phase = CpuNativeFooterPhase::Links;
            }
            CpuNativeFooterPhase::Links => {
                let pending = footer.pending.as_ref().ok_or_else(|| error("native footer lost link authority", span))?;
                let range = footer.range.as_ref().ok_or_else(|| error("native footer lost body trace", span))?;
                if !matches!(pending.invocation.operation(), CpuWholeHelperOperation::OrdinaryBlockCleanup) {
                    let mut values = Vec::new();
                    self.reserve_nodes(&mut values, footer.values.len(), footer.values.len(), span)?;
                    values.extend(footer.values.iter());
                    self.cpu_whole_register_storage_links(world, pending, range, &values, span)?;
                }
                // This PC advances only after the single canonical link commit.
                footer.phase = CpuNativeFooterPhase::Capture;
            }
            CpuNativeFooterPhase::Capture => {
                let pending = footer.pending.as_ref().ok_or_else(|| error("native footer lost capture authority", span))?;
                let job = pending.job.ok_or_else(|| error("native footer lost authenticated actual Job", span))?;
                let roles = matches!(&pending.start, PendingStart::Replay(_)).then_some(pending.invocation.results.as_slice());
                let (after, results) = if let Some(CpuWholeHelperEvidence::OrdinaryBlockCleanup { receipt }) = footer.evidence.as_ref() {
                    // The body returned this exact typed receipt, with immutable
                    // current retained/protected recipes. No metadata Value copy
                    // or second graph capture is needed at this boundary.
                    receipt.validate_current(world.cursor.actual(span)?, &mut self.budget)
                        .map_err(|cause| cursor_error(cause, span))?;
                    let count = receipt.retained().len().checked_add(receipt.protected_locals().len())
                        .ok_or_else(|| error("ordinary cleanup result count overflow", span))?;
                    if roles.is_some_and(|roles| roles.len() != count) {
                        return Err(error("ordinary cleanup changed its original result roles", span));
                    }
                    let mut after: Vec<o::CpuSymbolicReplayValuePort> = Vec::new();
                    let mut results = Vec::new();
                    self.reserve_nodes(&mut after, count, count, span)?;
                    self.reserve_nodes(&mut results, count, count, span)?;
                    for (ordinal, recipe) in receipt.retained().iter().chain(receipt.protected_locals()).enumerate() {
                        let formal = match roles {
                            Some(roles) => roles[ordinal].clone(),
                            None => whole_role(recipe.metadata(), span)?,
                        };
                        let cost = recipe.copy_cost().map_err(|cause| cursor_error(cause, span))?;
                        self.budget.charge_metadata(cost.0, cost.0, cost.1).map_err(|cause| cursor_error(cause, span))?;
                        if let Some(previous) = after.iter().find(|port| port.formal == formal) {
                            if !previous.recipe.same_current(recipe, &mut self.budget).map_err(|cause| cursor_error(cause, span))? {
                                return Err(error("ordinary cleanup duplicate role changed current binding", span));
                            }
                        } else {
                            after.push(o::CpuSymbolicReplayValuePort { formal: formal.clone(), recipe: recipe.clone() });
                        }
                        results.push(formal);
                    }
                    (after, results)
                } else {
                    let mut values = Vec::new();
                    self.reserve_nodes(&mut values, footer.values.len(), footer.values.len(), span)?;
                    values.extend(footer.values.iter());
                    self.cpu_whole_capture_ports(world, job, &values, roles, span)?
                };
                if roles.is_none() {
                    footer.pending.as_mut().ok_or_else(|| error("native footer lost recording descriptor", span))?.invocation.results = results;
                }
                footer.after = Some(after);
                footer.phase = CpuNativeFooterPhase::Completion;
            }
            CpuNativeFooterPhase::Completion => {
                // Validate all Options before taking any owned field. No charge,
                // allocation or validation remains between these takes and store.
                if footer.pending.is_none() || footer.active.is_none() || footer.after.is_none()
                    || footer.range.is_none() || footer.evidence.is_none() {
                    return Err(error("native footer completion state is incomplete", span));
                }
                let pending = footer.pending.take().expect("checked pending");
                let active = footer.active.take().expect("checked active");
                footer.start = Some(pending.start);
                footer.completion = Some(SuccessfulHelperCompletion {
                    frame: pending.frame, site: pending.site, kind: pending.kind, event: pending.event,
                    before: pending.before, after: footer.after.take().expect("checked after"),
                    range: footer.range.take().expect("checked trace"),
                    evidence: footer.evidence.take().expect("checked evidence"),
                    invocation: pending.invocation, node_permit: pending.node_permit,
                    control_events: active.transitions,
                });
                footer.phase = CpuNativeFooterPhase::Executed;
            }
            CpuNativeFooterPhase::Executed => {
                let completion = footer.completion.take().ok_or_else(|| error("native footer lost successful body facts", span))?;
                match super::cpu_executed_source_event::CpuSymbolicExecutedSourceEvent::from_success_owned(completion, &mut self.budget) {
                    Ok(executed) => {
                        footer.executed = Some(executed);
                        footer.phase = CpuNativeFooterPhase::Finish;
                    }
                    Err(failure) => {
                        let (cause, completion) = *failure;
                        footer.completion = Some(completion);
                        return Err(cursor_error(cause, span));
                    }
                }
            }
            CpuNativeFooterPhase::Finish => {
                let executed = footer.executed.as_ref().ok_or_else(|| error("native footer lost executed proof", span))?;
                // Obtain the fallible backend BEFORE taking the non-Clone start.
                let cursor = world.cursor.actual_mut(span)?;
                let start = footer.start.take().ok_or_else(|| error("native footer lost original start", span))?;
                match start {
                    PendingStart::Recording(start) => match cursor.finish_symbolic_cpu_semantic_event_owned(
                        *start, executed, executed.after(), &mut self.budget,
                    ) {
                        Ok(_receipt) => footer.phase = CpuNativeFooterPhase::Done,
                        Err((cause, start)) => {
                            footer.start = Some(PendingStart::Recording(start));
                            return Err(cursor_error(cause, span));
                        }
                    },
                    PendingStart::Replay(mut namespace) => match cursor.finish_symbolic_cpu_replay_event_owned(
                        namespace.start, executed, executed.after(), &mut self.budget,
                    ) {
                        Ok(receipt) => {
                            self.cpu_whole_completed_replay = Some(receipt);
                            footer.phase = CpuNativeFooterPhase::Done;
                        }
                        Err((cause, start)) => {
                            namespace.start = *start;
                            footer.start = Some(PendingStart::Replay(namespace));
                            return Err(cursor_error(cause, span));
                        }
                    },
                }
            }
            CpuNativeFooterPhase::Done => return Ok(true),
        }
        Ok(footer.phase == CpuNativeFooterPhase::Done)
    }
}
