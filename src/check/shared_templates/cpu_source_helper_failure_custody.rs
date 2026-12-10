// Include in cpu_whole_helper_hooks. Add `failure: Option<CpuHelperFailureCustody>`
// to CpuWholeHelperState. Its derived Default initializes this field to None.
// These values retain failed native authority only. They are NOT Stop receipts,
// descriptor grants, continuations, or permission to retry the source body.
pub(super) enum CpuHelperFailureCustody {
    ReplayContext(CpuWholeReplayContext),
    Pending(PendingHelper),
    Footer(CpuNativeHelperFooter),
    Machine(helper_phase_engine::CpuHelperMachine),
}
impl Lower<'_> {
    pub(super) fn cpu_require_empty_helper_failure(&self, span: Span) -> Result<(), Diagnostic> {
        if self.cpu_whole_helpers.failure.is_some() {
            return Err(error("a failed whole helper still owns its original authority", span));
        }
        Ok(())
    }
    // Caller checked the slot BEFORE issuing a new start or consuming replay
    // context. Returning ownership on collision forbids an overwrite/drop path.
    pub(super) fn cpu_retain_helper_failure(&mut self, custody: CpuHelperFailureCustody,
        span: Span,
    ) -> Result<(), (Diagnostic, CpuHelperFailureCustody)> {
        if self.cpu_whole_helpers.failure.is_some() {
            return Err((error("whole helper failure custody is already occupied", span), custody));
        }
        self.cpu_whole_helpers.failure = Some(custody);
        Ok(())
    }
    pub(super) fn cpu_helper_failure(&self) -> Option<&CpuHelperFailureCustody> {
        self.cpu_whole_helpers.failure.as_ref()
    }

    pub(super) fn cpu_whole_finish_owned_with(&mut self, world: &mut World,
        pending: Option<PendingHelper>, values: Vec<Value>,
        evidence: Option<CpuWholeHelperEvidence>, span: Span,
    ) -> Result<Vec<Value>, Diagnostic> {
        let Some(pending) = pending else { return Ok(values); };
        let mut footer = CpuNativeHelperFooter::new(pending, values,
            evidence.unwrap_or(CpuWholeHelperEvidence::Data));
        loop {
            match self.cpu_step_native_helper_footer(world, &mut footer, span) {
                Ok(true) => return Ok(footer.values),
                Ok(false) => {}
                Err(cause) => {
                    // begin authenticated the empty slot, and no successful
                    // footer step creates another failed execution.
                    debug_assert!(self.cpu_whole_helpers.failure.is_none());
                    self.cpu_whole_helpers.failure = Some(CpuHelperFailureCustody::Footer(footer));
                    return Err(cause);
                }
            }
        }
    }

    // Replace old cpu_whole_finish_with386-430. The owned phase engine passes
    // actual result Values to CpuNativeHelperFooter::new directly. This legacy
    // borrowed facade copies metadata once because its caller still owns values;
    // it does not reexecute a helper or mint an independent success token.
    fn cpu_whole_finish_with(&mut self, world: &mut World, pending: Option<PendingHelper>,
        values: &[&Value], evidence: Option<CpuWholeHelperEvidence>, span: Span,
    ) -> Result<(), Diagnostic> {
        let Some(pending) = pending else { return Ok(()); };
        // The empty-slot precondition was authenticated before the begin call.
        // Keep pending in an Option until all fallible metadata copying ends.
        let mut pending = Some(pending);
        let copied = (|| {
            let mut owned = Vec::new();
            self.reserve_nodes(&mut owned, values.len(), values.len(), span)?;
            for value in values { owned.push(self.clone_value(value, span)?); }
            Ok::<_, Diagnostic>(owned)
        })();
        let owned = match copied {
            Ok(owned) => owned,
            Err(cause) => {
                let custody = CpuHelperFailureCustody::Pending(pending.take().expect("pending retained before copy"));
                // This assignment is the unique failure commit for a start whose
                // begin checked the empty slot. No operation may begin afterward.
                debug_assert!(self.cpu_whole_helpers.failure.is_none());
                self.cpu_whole_helpers.failure = Some(custody);
                return Err(cause);
            }
        };
        let mut footer = CpuNativeHelperFooter::new(pending.take().expect("pending retained after copy"), owned,
            evidence.unwrap_or(CpuWholeHelperEvidence::Data));
        loop {
            match self.cpu_step_native_helper_footer(world, &mut footer, span) {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(cause) => {
                    debug_assert!(self.cpu_whole_helpers.failure.is_none());
                    self.cpu_whole_helpers.failure = Some(CpuHelperFailureCustody::Footer(footer));
                    return Err(cause);
                }
            }
        }
    }
}
