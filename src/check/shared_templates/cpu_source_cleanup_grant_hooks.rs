impl PartialEq for CpuOriginalBlockLocalExportGrant {
    fn eq(&self, other: &Self) -> bool { std::ptr::eq(self, other) }
}
impl Eq for CpuOriginalBlockLocalExportGrant {}
impl Lower<'_> {
    /// Mandatory first step of cpu_whole_move_at_exit, before semantic begin.
    /// This binds Move authority to the actual granted stack operand and all
    /// current named aliases. It cannot authorize another Value at the same site.
    pub(super) fn cpu_original_validate_local_export_operand(&mut self, world: &World,
        site: &CpuSymbolicSourceExitSite, value: &Value, span: Span,
    ) -> Result<(), Diagnostic> {
        let CpuOriginalImplicitAction::BlockLocalExport(grant) = &site.action else {
            return Err(error("implicit whole Move lacks its genuine BlockLocalExport grant", span));
        };
        site.validate_completed_block(grant.completed(), &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let actual = world.stack.get(grant.stack_ordinal)
            .ok_or_else(|| error("BlockLocalExport lost its granted actual stack occurrence", span))?;
        let stack = self.cpu_original_cleanup_value(world, actual, false, span)?;
        let operand = self.cpu_original_cleanup_value(world, value, false, span)?;
        if !cpu_original_cleanup_same_current(&grant.stack, &stack, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?
            || !cpu_original_cleanup_same_current(&grant.stack, &operand, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))? {
            return Err(error("BlockLocalExport Move substituted another whole source operand", span));
        }
        for binding in &grant.bindings {
            let local = world.locals.get(&binding.name)
                .ok_or_else(|| error("BlockLocalExport lost a granted actual named local", span))?;
            let current = self.cpu_original_cleanup_value(world, local, false, span)?;
            if !cpu_original_cleanup_same_current(&binding.current, &current, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))? {
                return Err(error("BlockLocalExport changed a granted current named alias", span));
            }
        }
        Ok(())
    }
}

impl CpuOriginalBlockLocalExportGrant {
    pub(super) fn cpu_alpha_site(&self, io: &mut o::CpuWholeCallAlphaIo<'_>)
        -> Result<(), o::CursorError> {
        io.record("GenuineCompletedBlockLocalExportGrant", |io| {
            io.borrowed_field("stack-ordinal", &self.stack_ordinal)?;
            io.borrowed_field("original-input-row", &self.input.checked.row)?;
            io.borrowed_field("original-output-row", &self.output.checked.row)?;
            io.borrowed_field("actual-input-arity", &self.input.arity)?;
            io.borrowed_field("actual-output-arity", &self.output.arity)?;
            for binding in &self.bindings {
                io.record("complete-matching-named-alias", |io| {
                    io.borrowed_field("name", &binding.name)?;
                    io.borrowed_field("original-lexical-role", &binding.role)
                })?;
            }
            Ok(())
        })
    }
    pub(super) fn role_copy_cost(&self) -> Result<(usize, usize), o::CursorError> {
        let mut entries = 1usize;
        let mut bytes = std::mem::size_of::<CpuOriginalImplicitRole>();
        for binding in &self.bindings {
            entries = entries.checked_add(binding.name.len()).and_then(|n| n.checked_add(1))
                .ok_or_else(|| cpu_source_sites_limit("BlockLocalExport role metadata count overflow"))?;
            bytes = bytes.checked_add(binding.name.len())
                .and_then(|n| n.checked_add(std::mem::size_of::<(String, CpuOriginalLexicalBindingRole)>()))
                .ok_or_else(|| cpu_source_sites_limit("BlockLocalExport role metadata bytes overflow"))?;
        }
        Ok((entries, bytes))
    }
}
