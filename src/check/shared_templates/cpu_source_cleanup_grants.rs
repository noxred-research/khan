pub(crate) struct CpuOriginalBlockLocalExportBinding {
    name: String,
    role: CpuOriginalLexicalBindingRole,
    current: CpuOriginalCleanupValue,
}
/// One genuine named-stack occurrence and ALL its matching original local
/// roles. This is Move authority only, never ordinary owner/export authority.
pub(crate) struct CpuOriginalBlockLocalExportGrant {
    completed: Rc<CpuOriginalCompletedBlock>,
    input: CpuOriginalBlockRowWitness,
    output: CpuOriginalBlockRowWitness,
    stack_ordinal: usize,
    bindings: Vec<CpuOriginalBlockLocalExportBinding>,
    stack: CpuOriginalCleanupValue,
}
impl std::fmt::Debug for CpuOriginalBlockLocalExportGrant {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("CpuOriginalBlockLocalExportGrant")
            .field("block", &self.completed.block()).field("stack_ordinal", &self.stack_ordinal)
            .field("binding_count", &self.bindings.len()).finish()
    }
}
impl CpuOriginalBlockLocalExportGrant {
    pub(crate) fn completed(&self) -> &Rc<CpuOriginalCompletedBlock> { &self.completed }
    pub(super) fn original_roles(&self, budget: &mut o::CursorBudget)
        -> Result<Vec<(String, CpuOriginalLexicalBindingRole)>, o::CursorError> {
        let mut roles = Vec::new();
        cpu_source_sites_reserve(&mut roles, self.bindings.len(), budget)?;
        for binding in &self.bindings {
            budget.charge_metadata(binding.name.len(), 1, binding.name.len())?;
            roles.push((binding.name.clone(), binding.role.clone()));
        }
        Ok(roles)
    }
}

fn cpu_original_cleanup_same_current(left: &CpuOriginalCleanupValue, right: &CpuOriginalCleanupValue,
    budget: &mut o::CursorBudget,
) -> Result<bool, o::CursorError> {
    match (left, right) {
        (CpuOriginalCleanupValue::CurrentData(a), CpuOriginalCleanupValue::CurrentData(b)) =>
            if a.same_binding(b, budget)? { a.same_current(b, budget) } else { Ok(false) },
        (CpuOriginalCleanupValue::CurrentControl(a), CpuOriginalCleanupValue::CurrentControl(b)) =>
            if a.same_binding(b, budget)? { a.same_current(b, budget) } else { Ok(false) },
        (CpuOriginalCleanupValue::InactiveLogical(_), _) | (_, CpuOriginalCleanupValue::InactiveLogical(_)) => Ok(false),
        (CpuOriginalCleanupValue::CurrentData(_), CpuOriginalCleanupValue::CurrentControl(_))
        | (CpuOriginalCleanupValue::CurrentControl(_), CpuOriginalCleanupValue::CurrentData(_)) => Ok(false),
    }
}

impl Lower<'_> {
    pub(super) fn cpu_original_block_local_export_grant(&mut self,
        census: &CpuOriginalScopeCleanupCensus, escape: &CpuOriginalCleanupEscape,
        world: &World, span: Span,
    ) -> Result<Rc<CpuOriginalBlockLocalExportGrant>, Diagnostic> {
        let walk = world.cpu_original_walk.as_ref()
            .ok_or_else(|| error("local export grant has no actual original block walk", span))?;
        let top = walk.top().map_err(|cause| cursor_error(cause, span))?;
        if top.active.is_some() || !top.completed.as_ref().is_some_and(|actual| Rc::ptr_eq(actual, &census.completed))
            || !Rc::ptr_eq(&top.open, census.completed.open())
            || !Rc::ptr_eq(&walk.context, census.completed.context()) {
            return Err(error("local export grant requires this actual completed ORIGINAL block", span));
        }
        let input = &census.completed.input_row;
        let output = &census.completed.output_row;
        if input.block != census.completed.block() || output.block != census.completed.block()
            || input.after || !output.after || !Arc::ptr_eq(&input.rows, &output.rows)
            || !Arc::ptr_eq(&output.rows, census.completed.context().inventory.interface.rows())
            || output.arity != world.stack.len() {
            return Err(error("local export grant lost its exact input/output original FrozenRows", span));
        }
        let value = world.stack.get(escape.stack_ordinal)
            .ok_or_else(|| error("local export grant lost its actual stack occurrence", span))?;
        if !value.named { return Err(error("local export grant requires its actual named stack occurrence", span)); }
        let original = output.sort(escape.stack_ordinal).map_err(|cause| cursor_error(cause, span))?;
        let actual = value.ty.ok_or_else(|| error("local export lacks its actual original output type", span))?;
        if !self.solver.matches_frozen_import(&output.rows, original, actual, span)? {
            return Err(error("local export changed its original declared block output sort", span));
        }
        let current = self.cpu_original_cleanup_value(world, value, false, span)?;
        let recorded = census.retained.iter().find(|entry| entry.stack_ordinal == escape.stack_ordinal)
            .ok_or_else(|| error("local export was not captured before cleanup", span))?;
        if !cpu_original_cleanup_same_current(&recorded.current, &current, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))? {
            return Err(error("local export stack occurrence changed after its original census", span));
        }
        let mut bindings = Vec::new();
        for (index, local) in census.leaving.iter().enumerate() {
            let matches = cpu_original_cleanup_same_current(&local.current, &current, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            if matches != escape.bindings.contains(&index) {
                return Err(error("local export omitted or invented a matching original local alias", span));
            }
            if !matches { continue; }
            census.completed.lexical_role(&local.role).map_err(|cause| cursor_error(cause, span))?;
            if walk.bindings.get(&local.name) != Some(&local.role) {
                return Err(error("local export changed its actual named lexical binding role", span));
            }
            let actual = world.locals.get(&local.name)
                .ok_or_else(|| error("local export lost its actual named source local", span))?;
            let captured = self.cpu_original_cleanup_value(world, actual, false, span)?;
            if !cpu_original_cleanup_same_current(&captured, &current, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))? {
                return Err(error("local export named alias changed its current whole binding", span));
            }
            self.budget.charge_metadata(local.name.len(), 1, local.name.len())
                .map_err(|cause| cursor_error(cause, span))?;
            self.reserve_nodes(&mut bindings, 1, 1, span)?;
            bindings.push(CpuOriginalBlockLocalExportBinding { name: local.name.clone(),
                role: local.role.clone(), current: captured });
        }
        if bindings.is_empty() || bindings.len() != escape.bindings.len() {
            return Err(error("local export grant lacks its complete actual named alias set", span));
        }
        // The recipe already retains actual physical snapshots, source lenses,
        // logical parents and all acquisition ancestors. A borrowed logical
        // output additionally MUST have its genuine lender, even at zero leaves.
        if let CpuOriginalCleanupValue::CurrentData(recipe) = &current {
            recipe.validate_current(world.cursor.actual(span)?, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            if recipe.logical_root().is_some_and(|root|
                root.mode() != InputKind::Owned && (root.parent().is_none() || root.loan().is_none())) {
                return Err(error("borrowed local export lacks its genuine whole lender and acquisition", span));
            }
            if !matches!(value.root, regions::Term::Known(_)) {
                return Err(error("local export cannot claim an unresolved source lifetime", span));
            }
        }
        self.budget.charge_metadata(1, 1, std::mem::size_of::<CpuOriginalBlockLocalExportGrant>()
            + 2 * std::mem::size_of::<usize>()).map_err(|cause| cursor_error(cause, span))?;
        Ok(Rc::new(CpuOriginalBlockLocalExportGrant { completed: Rc::clone(&census.completed),
            input: input.clone(), output: output.clone(), stack_ordinal: escape.stack_ordinal,
            bindings, stack: current }))
    }
}

impl CpuOriginalCompletedBlock {
    pub(super) fn local_export(self: &Rc<Self>, grant: Rc<CpuOriginalBlockLocalExportGrant>,
        budget: &mut o::CursorBudget,
    ) -> Result<CpuSymbolicSourceExitSite, o::CursorError> {
        if !Rc::ptr_eq(self, grant.completed()) {
            return Err(cpu_source_sites_fault("BlockLocalExport grant belongs to another completed ORIGINAL block"));
        }
        let bindings = grant.original_roles(budget)?;
        for (_, role) in &bindings { self.lexical_role(role)?; }
        Ok(self.exit(CpuOriginalImplicitRole::BlockLocalExport {
            bindings, stack_ordinal: grant.stack_ordinal,
        }, CpuOriginalImplicitAction::BlockLocalExport(grant)))
    }
    pub(super) fn whole_cleanup(self: &Rc<Self>) -> CpuSymbolicSourceExitSite {
        self.exit(CpuOriginalImplicitRole::WholeBlockCleanup, CpuOriginalImplicitAction::OrdinaryBlockCleanup)
    }
}

/// Source-private ordinary success receipt. One shared graph interns before,
/// after and the native data proof in the same identity namespace. The complete
/// original helper walk proves the real Moves/control/data actions all finished.
pub(super) struct CpuOriginalOrdinaryCleanupReceipt {
    completed: Rc<CpuOriginalCompletedBlock>,
    walk: o::CpuSymbolicOriginalWalkReceipt,
    graph: Rc<o::CpuAlphaGraph>,
    after: Rc<regions::CpuOriginalJointBoundary>,
}
struct CpuOriginalOrdinaryCleanupView<'a> {
    before: &'a regions::CpuOriginalJointBoundary,
    after: &'a regions::CpuOriginalJointBoundary,
    native: &'a Rc<o::CpuSymbolicOrdinaryBlockCleanup>,
}
impl o::CpuWholeCallAlpha for CpuOriginalOrdinaryCleanupView<'_> {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.record("OriginalOrdinaryWholeBlockCleanup", |io| {
            io.record("before-whole-source-world", |io| self.before.cpu_alpha_into(io))?;
            io.borrowed_field("genuine-operation-custody-loans-masks", self.native)?;
            io.record("after-whole-source-world", |io| self.after.cpu_alpha_into(io))
        })
    }
}
impl CpuOriginalOrdinaryCleanupReceipt {
    pub(super) fn issue(completed: &Rc<CpuOriginalCompletedBlock>,
        before: &regions::CpuOriginalJointBoundary, after: regions::CpuOriginalJointBoundary,
        walk: o::CpuSymbolicOriginalWalkReceipt, native: Rc<o::CpuSymbolicOrdinaryBlockCleanup>,
        budget: &mut o::CursorBudget,
    ) -> Result<Rc<Self>, o::CursorError> {
        completed.context().validate_boundary(before, budget)?;
        completed.context().validate_boundary(&after, budget)?;
        if !walk.frame().same_original_invocation(completed.context().native_frame()?) {
            return Err(cpu_source_sites_fault("ordinary cleanup success crossed its actual source frame"));
        }
        walk.validate_complete_semantic_range(budget)?;
        let mut actual = None;
        for event in walk.events() {
            budget.charge_metadata(1, 0, 0)?;
            if matches!(event.kind(), o::CpuSymbolicSemanticEventKind::OrdinaryBlockCleanup) {
                let o::CpuSymbolicSourceSite::Exit(site) = event.site() else {
                    return Err(cpu_source_sites_fault("ordinary cleanup success has no completed block ExitSite"));
                };
                site.validate_completed_block(completed, budget)?;
                if actual.replace(event).is_some() {
                    return Err(cpu_source_sites_fault("ordinary cleanup success repeats its whole data operation"));
                }
                let observed = event.ordinary_block_cleanup_receipt()
                    .ok_or_else(|| cpu_source_sites_fault("ordinary helper lost its genuine native success evidence"))?;
                if !Rc::ptr_eq(observed, &native) {
                    return Err(cpu_source_sites_fault("ordinary cleanup success substituted another native operation"));
                }
            }
        }
        if actual.is_none() {
            return Err(cpu_source_sites_fault("ordinary cleanup success has no actual whole data operation"));
        }
        let graph = o::CpuAlphaGraph::build(&mut CpuOriginalOrdinaryCleanupView { before, after: &after, native: &native }, budget)?;
        budget.charge_metadata(3, 3, std::mem::size_of::<Self>()
            .checked_add(std::mem::size_of::<o::CpuAlphaGraph>())
            .and_then(|bytes| bytes.checked_add(std::mem::size_of::<regions::CpuOriginalJointBoundary>()))
            .and_then(|bytes| bytes.checked_add(6 * std::mem::size_of::<usize>()))
            .ok_or_else(|| cpu_source_sites_limit("ordinary cleanup proof storage overflow"))?)?;
        Ok(Rc::new(Self { completed: Rc::clone(completed), walk, 
            graph: Rc::new(graph), after: Rc::new(after) }))
    }
    pub(super) fn completed(&self) -> &Rc<CpuOriginalCompletedBlock> { &self.completed }
    pub(super) fn walk(&self) -> &o::CpuSymbolicOriginalWalkReceipt { &self.walk }
    pub(super) fn after(&self) -> &Rc<regions::CpuOriginalJointBoundary> { &self.after }
    pub(super) fn semantic_graph(&self) -> &o::CpuAlphaGraph { &self.graph }
}
