//! Canonical same-envelope source control operations and custody phases.
use super::*;
impl ControlRelationState {
    pub(in crate::check::shared_templates) fn execute_source_recorded(
        &mut self,
        operation: control::ControlTransition<
            Ty,
            UniversalWorker,
            Value,
            SourceConditionalEnvelope,
        >,
        semantics: &mut SourceControlSemantics<'_>,
        span: Span,
    ) -> Result<
        control::ControlTransitionReceipt<Ty, UniversalWorker, Value, SourceConditionalEnvelope>,
        Diagnostic,
    > {
        if matches!(operation, control::ControlTransition::ScopeEnter) {
            return Err(error(
                "ScopeEnter requires its typed source Region transaction",
                span,
            ));
        }
        self.core.execute_recorded(operation, semantics, span)
    }
}

impl ControlRelationState {
    pub(in crate::check::shared_templates) fn execute_source_scope_enter_recorded(
        &mut self,
        semantics: &mut SourceControlSemantics<'_>,
        region: Region,
        parent: Region,
        span: Span,
    ) -> Result<
        control::ControlTransitionReceipt<Ty, UniversalWorker, Value, SourceConditionalEnvelope>,
        Diagnostic,
    > {
        // Native entry and the checked Session transaction precharge the complete current source
        // census plus the new map entry before this helper. No checkpoint may split this mutation.
        let expected = match self.current_scope() {
            Some(scope) => self
                .regions
                .get(&scope)
                .map(|(region, _)| *region)
                .ok_or_else(|| {
                    error(
                        "typed ScopeEnter lost its existing parent source Region",
                        span,
                    )
                })?,
            None => self.invocation_region.ok_or_else(|| {
                error(
                    "typed ScopeEnter lacks its original invocation Region",
                    span,
                )
            })?,
        };
        if expected != parent
            || region == parent
            || self.regions.values().any(|(old, _)| *old == region)
        {
            return Err(error(
                "typed ScopeEnter changes its exact source Region parent or repeats a Region",
                span,
            ));
        }
        let receipt =
            self.core
                .execute_recorded(control::ControlTransition::ScopeEnter, semantics, span)?;
        let control::ControlTransitionResult::Scope(scope) = *receipt.result() else {
            return Err(error(
                "canonical ScopeEnter lost its exact scope result",
                span,
            ));
        };
        if self.regions.insert(scope, (region, parent)).is_some() {
            return Err(error(
                "canonical ScopeEnter repeated an issued source scope",
                span,
            ));
        }
        Ok(receipt)
    }
}

// ARTIFACT ONLY: insert in template_regions.rs after the EF6D source facade.
// Requires aliases90FA and cpu-source-call-capture-import-receipt.rs.
// These methods execute canonical operations on the current original C only.
// Returned receipts are execution evidence, not callee-entry or source admission.
// The caller must retain each receipt in its actual checked source-node tape.
// Existing whole-current Session swap remains mandatory in descriptor execution.

pub(in crate::check::shared_templates) type SourceCaptureImportReceipt =
    control::ControlCaptureImportReceipt<Ty, UniversalWorker, Value, SourceConditionalEnvelope>;
pub(in crate::check::shared_templates) type SourceTaskPacketReceipt =
    control::TaskPacketReceipt<Ty, UniversalWorker, Value, SourceConditionalEnvelope>;
pub(in crate::check::shared_templates) type SourceRecordedControlReceipt =
    control::ControlTransitionReceipt<Ty, UniversalWorker, Value, SourceConditionalEnvelope>;
pub(in crate::check::shared_templates) type SourceDeclaredControlReceipt =
    control::ControlDeclaredControlReceipt<Ty, UniversalWorker, Value, SourceConditionalEnvelope>;

impl ControlRelationState {
    // Existing canonical custody operations scan exact packet histories and may
    // compare saved controls pairwise. Reserve their entire state-dependent work
    // before mutation. No worklist, cloned shadow core or fresh input state exists.
    fn source_charge_call_custody(
        &self,
        additional: usize,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<(), Diagnostic> {
        budget
            .charge_metadata(1, 0, 0)
            .map_err(|cause| cursor_error(cause, span))?;
        let units = self
            .source_state_count()
            .checked_add(additional)
            .and_then(|count| count.checked_add(1))
            .ok_or_else(|| error("source call custody accounting overflow", span))?;
        let work = units
            .checked_mul(units)
            .and_then(|count| count.checked_mul(16))
            .ok_or_else(|| error("source call custody comparison work overflow", span))?;
        let cell = std::mem::size_of::<Value>()
            .max(std::mem::size_of::<ControlEntry>())
            .max(std::mem::size_of::<SourceTaskPacketReceipt>())
            .max(std::mem::size_of::<SourceCaptureImportReceipt>());
        let bytes = units
            .checked_mul(cell)
            .and_then(|count| count.checked_mul(16))
            .ok_or_else(|| error("source call custody allocation bytes overflow", span))?;
        budget
            .charge_metadata(work, units, bytes)
            .map_err(|cause| cursor_error(cause, span))
    }

    pub(in crate::check::shared_templates) fn source_take_original_captures_recorded(
        &mut self,
        semantics: &mut SourceControlSemantics<'_>,
        owner: control::InputCaptureOwner,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<SourceCaptureImportReceipt, Diagnostic> {
        self.source_charge_call_custody(1, budget, span)?;
        let custody = match owner {
            control::InputCaptureOwner::Live(input) => {
                control::OriginalInputCaptureCustody::Live(input)
            }
            control::InputCaptureOwner::Pending { job, scope } => {
                let (actual_scope, pack) = self.pending.get_mut(&job).ok_or_else(|| {
                    error(
                        "source call capture import lost its actual retained job packet",
                        span,
                    )
                })?;
                if *actual_scope != scope {
                    return Err(error(
                        "source call capture import changes its retained scope",
                        span,
                    ));
                }
                control::OriginalInputCaptureCustody::Pending { job, scope, pack }
            }
        };
        let receipt = self
            .core
            .take_original_input_captures_recorded(semantics, custody, span)?;
        self.core.authenticates_capture_import(&receipt, span)?;
        for result in receipt.results() {
            match result {
                JointControlResult::Recovered {
                    origin: CaptureOrigin::Control { identity },
                    ..
                }
                | JointControlResult::Control { identity, .. } => {
                    self.record_control_role(*identity)
                }
                _ => {}
            }
        }
        Ok(receipt)
    }

    pub(in crate::check::shared_templates) fn source_prepare_task_completion(
        &mut self,
        semantics: &mut SourceControlSemantics<'_>,
        owner: control::InputCaptureOwner,
        results: Vec<Value>,
        controls: Vec<(usize, ControlIdentity)>,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<SourceTaskPacketReceipt, Diagnostic> {
        let mut additional = controls.len();
        for result in &results {
            budget
                .charge_metadata(1, 0, 0)
                .map_err(|cause| cursor_error(cause, span))?;
            additional = additional
                .checked_add(result.count())
                .ok_or_else(|| error("source call completed result accounting overflow", span))?;
        }
        self.source_charge_call_custody(additional, budget, span)?;
        let retained = match owner {
            control::InputCaptureOwner::Live(_) => None,
            control::InputCaptureOwner::Pending { job, scope } => {
                let (actual_scope, pack) = self.pending.get(&job).ok_or_else(|| {
                    error(
                        "source call completion lost its actual retained job packet",
                        span,
                    )
                })?;
                if *actual_scope != scope {
                    return Err(error(
                        "source call completion changes its actual retained scope",
                        span,
                    ));
                }
                Some(pack)
            }
        };
        // Canonical preparation consumes each actual live TaskError result once.
        // The caller must not pre-consume or reconstruct its saved packet entry.
        let receipt = self
            .core
            .prepare_task_completion(semantics, owner, retained, results, controls, span)?;
        self.core.authenticates_recorded(receipt.prepared(), span)?;
        if let control::ControlTransition::PrepareTaskPacket { controls, .. } =
            receipt.prepared().operation()
        {
            for (_, identity) in controls {
                self.control_roles.remove(identity);
            }
        }
        Ok(receipt)
    }

    pub(in crate::check::shared_templates) fn source_prepare_task_retirement(
        &mut self,
        semantics: &mut SourceControlSemantics<'_>,
        owner: control::InputCaptureOwner,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<SourceTaskPacketReceipt, Diagnostic> {
        self.source_charge_call_custody(1, budget, span)?;
        let retained = match owner {
            control::InputCaptureOwner::Live(_) => None,
            control::InputCaptureOwner::Pending { job, scope } => {
                let (actual_scope, pack) = self.pending.get(&job).ok_or_else(|| {
                    error(
                        "source call retirement lost its actual retained job packet",
                        span,
                    )
                })?;
                if *actual_scope != scope {
                    return Err(error(
                        "source call retirement changes its actual retained scope",
                        span,
                    ));
                }
                Some(pack)
            }
        };
        let receipt = self
            .core
            .prepare_task_retirement(semantics, owner, retained, span)?;
        self.core.authenticates_recorded(receipt.prepared(), span)?;
        Ok(receipt)
    }

    pub(in crate::check::shared_templates) fn source_install_task_packet(
        &mut self,
        receipt: SourceTaskPacketReceipt,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<SourceRecordedControlReceipt, Diagnostic> {
        self.source_charge_call_custody(1, budget, span)?;
        let installed = match receipt.owner() {
            control::InputCaptureOwner::Live(_) => {
                self.core.install_live_task_packet(receipt, span)?
            }
            control::InputCaptureOwner::Pending { job, scope } => {
                let (actual_scope, pack) = self.pending.get_mut(&job).ok_or_else(|| {
                    error(
                        "source call packet installation lost its actual retained job",
                        span,
                    )
                })?;
                if *actual_scope != scope {
                    return Err(error(
                        "source call packet installation changes its actual retained scope",
                        span,
                    ));
                }
                self.core.install_pending_task_packet(receipt, pack, span)?
            }
        };
        self.core.authenticates_recorded(&installed, span)?;
        Ok(installed)
    }

    pub(in crate::check::shared_templates) fn source_retain_joined_task_packet(
        &mut self,
        job: ControlIdentity,
        scope: ControlScope,
        joined_output: ControlIdentity,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<SourceRecordedControlReceipt, Diagnostic> {
        self.source_charge_call_custody(1, budget, span)?;
        let (actual_scope, pack) = self.pending.get_mut(&job).ok_or_else(|| {
            error(
                "source call joined result lost its actual retained job packet",
                span,
            )
        })?;
        if *actual_scope != scope {
            return Err(error(
                "source call joined result changes its actual retained scope",
                span,
            ));
        }
        // The core proves admitted-task lineage from the actual Join history.
        // Neither a worker signature nor a caller-supplied completed pack suffices.
        let receipt = self
            .core
            .retain_joined_task_packet(job, scope, joined_output, pack, span)?;
        self.core.authenticates_recorded(&receipt, span)?;
        Ok(receipt)
    }
}
