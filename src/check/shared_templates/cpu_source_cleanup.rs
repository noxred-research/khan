// Included inside cpu_source_sites so cleanup reads the actual private binding
// map and completed block. This census is descriptive, not retirement authority.

pub(super) enum CpuOriginalCleanupValue {
    CurrentData(CpuSymbolicSourceValueRecipe),
    CurrentControl(CpuSourceControlSelectedValue),
    InactiveLogical(Box<o::CpuSymbolicInactiveLogicalBinding>),
}

pub(super) struct CpuOriginalCleanupBinding {
    pub(super) name: String,
    pub(super) role: CpuOriginalLexicalBindingRole,
    pub(super) value: Value,
    pub(super) current: CpuOriginalCleanupValue,
}

pub(super) struct CpuOriginalCleanupRetained {
    pub(super) stack_ordinal: usize,
    pub(super) current: CpuOriginalCleanupValue,
}

// A named stack alias can match several local names, particularly Copy aliases.
// Keep every exact original role; do not turn the first match into an issuer.
pub(super) struct CpuOriginalCleanupEscape {
    pub(super) stack_ordinal: usize,
    pub(super) bindings: Vec<usize>,
}

pub(super) struct CpuOriginalScopeCleanupCensus {
    pub(super) completed: Rc<CpuOriginalCompletedBlock>,
    pub(super) leaving: Vec<CpuOriginalCleanupBinding>,
    pub(super) retained: Vec<CpuOriginalCleanupRetained>,
    pub(super) retained_locals: Vec<CpuOriginalCleanupBinding>,
    pub(super) escapes: Vec<CpuOriginalCleanupEscape>,
}

impl Lower<'_> {
    fn cpu_original_cleanup_value(&mut self, world: &World, value: &Value,
        allow_inactive: bool, span: Span,
    ) -> Result<CpuOriginalCleanupValue, Diagnostic> {
        let cursor = world.cursor.actual(span)?;
        if let Some(root) = &value.aggregate_root {
            let status = cursor.symbolic_cpu_value_root_status(root, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            if matches!(status.disposition(),
                o::CpuLogicalRootDisposition::Moved { .. } | o::CpuLogicalRootDisposition::Retired)
            {
                if !allow_inactive {
                    return Err(error("retained stack value has an inactive original logical binding", span));
                }
                let proof = cursor.symbolic_cpu_inactive_logical_binding(root, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?;
                return Ok(CpuOriginalCleanupValue::InactiveLogical(Box::new(proof)));
            }
        }
        match &value.data {
            Data::Control(_) => {
                let job = self.cpu_evaluating
                    .ok_or_else(|| error("whole lexical cleanup lacks its actual source Job", span))?;
                self.cpu_capture_selected_source_control_for_job(world, job, value, span)
                    .map(CpuOriginalCleanupValue::CurrentControl)
            }
            Data::Copy | Data::Leaf(_) | Data::Record(_) =>
                self.cpu_capture_source_value_recipe(world, value, span)
                    .map(CpuOriginalCleanupValue::CurrentData),
        }
    }

    /// Collect whole bindings before any implicit move, retirement or local-map
    /// mutation. Current recipes preserve missing fields, installed children,
    /// aliases and complete loan ancestry. Inactive roles retain only the real
    /// typed tombstone proof. Neither a Type nor an absent leaf creates a role.
    pub(super) fn cpu_original_cleanup_census(&mut self, world: &World,
        inherited: &BTreeMap<String, Value>, completed: &Rc<CpuOriginalCompletedBlock>,
        span: Span,
    ) -> Result<CpuOriginalScopeCleanupCensus, Diagnostic> {
        world.cursor.actual(span)?;
        let walk = world.cpu_original_walk.as_ref()
            .ok_or_else(|| error("whole lexical cleanup has no actual original world walk", span))?;
        let block = walk.top().map_err(|cause| cursor_error(cause, span))?;
        if !block.completed.as_ref().is_some_and(|actual| Rc::ptr_eq(actual, completed))
            || !Rc::ptr_eq(&block.open, completed.open())
            || !Rc::ptr_eq(&walk.context, completed.context())
            || block.active.is_some()
        {
            return Err(error("whole lexical cleanup does not name this actually completed original block", span));
        }

        let mut leaving = Vec::new();
        for (name, role) in &walk.bindings {
            self.charge(name.len().saturating_add(1), span)?;
            if block.inherited_bindings.get(name) == Some(role) { continue; }
            completed.lexical_role(role).map_err(|cause| cursor_error(cause, span))?;
            if let CpuOriginalLexicalBindingRole::Let(node) = role
                && !matches!(&walk.context.inventory.original_node(*node)
                    .map_err(|cause| cursor_error(cause, span))?.kind,
                    NodeKind::Let(original) if original == name)
                {
                    return Err(error("whole lexical cleanup changed its original local name", span));
                }
            let value = world.locals.get(name)
                .ok_or_else(|| error("whole lexical cleanup lost an actual leaving named binding", span))?;
            self.budget.charge_metadata(1, 1, name.len())
                .map_err(|cause| cursor_error(cause, span))?;
            let name = name.clone();
            let value = self.clone_value(value, span)?;
            let current = self.cpu_original_cleanup_value(world, &value, true, span)?;
            self.reserve_nodes(&mut leaving, 1, 1, span)?;
            leaving.push(CpuOriginalCleanupBinding { name, role: role.clone(), value, current });
        }
        let mut retained_locals = Vec::new();
        for (name, value) in &world.locals {
            self.charge(name.len().saturating_add(1), span)?;
            let Some(role) = walk.bindings.get(name) else {
                // A job parameter is an entry input, not a lexical binding: it is
                // already in scope when the root block opens and never has a Let role.
                if inherited.contains_key(name) { continue; }
                return Err(error("whole lexical cleanup found a local without its original binding role", span));
            };
            if block.inherited_bindings.get(name) != Some(role) { continue; }
            if !inherited.contains_key(name) {
                return Err(error("retained local is absent from its actual inherited lexical map", span));
            }
            self.budget.charge_metadata(1, 1, name.len())
                .map_err(|cause| cursor_error(cause, span))?;
            let value = self.clone_value(value, span)?;
            let current = self.cpu_original_cleanup_value(world, &value, true, span)?;
            self.reserve_nodes(&mut retained_locals, 1, 1, span)?;
            retained_locals.push(CpuOriginalCleanupBinding {
                name: name.clone(), role: role.clone(), value, current,
            });
        }

        let mut retained = Vec::new();
        let mut escapes = Vec::new();
        self.reserve_nodes(&mut retained, world.stack.len(), world.stack.len(), span)?;
        for (stack_ordinal, value) in world.stack.iter().enumerate() {
            let current = self.cpu_original_cleanup_value(world, value, false, span)?;
            let mut bindings = Vec::new();
            if value.named {
                for (index, local) in leaving.iter().enumerate() {
                    let same = cpu_original_cleanup_same_current(&local.current, &current, &mut self.budget)
                        .map_err(|cause| cursor_error(cause, span))?;
                    if same {
                        self.reserve_nodes(&mut bindings, 1, 1, span)?;
                        bindings.push(index);
                    }
                }
            }
            if !bindings.is_empty() {
                self.reserve_nodes(&mut escapes, 1, 1, span)?;
                escapes.push(CpuOriginalCleanupEscape { stack_ordinal, bindings });
            }
            let _value = self.clone_value(value, span)?;
            retained.push(CpuOriginalCleanupRetained { stack_ordinal,  current });
        }
        self.budget.charge_metadata(1, 1, std::mem::size_of::<Rc<CpuOriginalCompletedBlock>>())
            .map_err(|cause| cursor_error(cause, span))?;
        Ok(CpuOriginalScopeCleanupCensus {
            completed: Rc::clone(completed), leaving, retained, retained_locals, escapes,
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) enum CpuOriginalOrdinaryCleanupValue<'a> {
    CurrentData(&'a CpuSymbolicSourceValueRecipe),
    InactiveLogical(&'a o::CpuSymbolicInactiveLogicalBinding),
}

pub(crate) struct CpuOriginalOrdinaryCleanupBinding<'a> {
    name: &'a str,
    role: &'a CpuOriginalLexicalBindingRole,
    current: CpuOriginalOrdinaryCleanupValue<'a>,
}

impl CpuOriginalOrdinaryCleanupBinding<'_> {
    pub(crate) fn name(&self) -> &str { self.name }
    pub(crate) fn role(&self) -> &CpuOriginalLexicalBindingRole { self.role }
    pub(crate) fn current(&self) -> CpuOriginalOrdinaryCleanupValue<'_> { self.current }
}

/// Only the original completed-block collector below can seal this descriptor.
/// Borrowed whole recipes and tombstones grant no independent storage authority.
pub(crate) struct CpuOriginalOrdinaryCleanupSource<'a> {
    completed: &'a Rc<CpuOriginalCompletedBlock>,
    site: &'a CpuSymbolicSourceExitSite,
    frame: &'a o::CpuSymbolicSourceFrame,
    leaving: Vec<CpuOriginalOrdinaryCleanupBinding<'a>>,
    retained: Vec<&'a CpuSymbolicSourceValueRecipe>,
    retained_ordinals: Vec<usize>,
    retained_locals: Vec<CpuOriginalOrdinaryCleanupBinding<'a>>,
}

impl CpuOriginalOrdinaryCleanupSource<'_> {
    pub(crate) fn completed(&self) -> &Rc<CpuOriginalCompletedBlock> { self.completed }
    pub(crate) fn site(&self) -> &CpuSymbolicSourceExitSite { self.site }
    pub(crate) fn frame(&self) -> &o::CpuSymbolicSourceFrame { self.frame }
    pub(crate) fn program(&self) -> &o::CpuSymbolicSourceProgram { self.site.context().program() }
    pub(crate) fn leaving(&self) -> &[CpuOriginalOrdinaryCleanupBinding<'_>] { &self.leaving }
    pub(crate) fn retained(&self) -> &[&CpuSymbolicSourceValueRecipe] { &self.retained }
    pub(crate) fn retained_ordinals(&self) -> &[usize] { &self.retained_ordinals }
    pub(crate) fn retained_locals(&self) -> &[CpuOriginalOrdinaryCleanupBinding<'_>] { &self.retained_locals }
}

impl Lower<'_> {
    /// Seal only after escaped named moves and actual whole control cleanup.
    /// The caller must keep this fresh census alive through the native operation.
    fn cpu_original_seal_ordinary_cleanup<'a>(&mut self,
        census: &'a CpuOriginalScopeCleanupCensus, site: &'a CpuSymbolicSourceExitSite,
        span: Span,
    ) -> Result<CpuOriginalOrdinaryCleanupSource<'a>, Diagnostic> {
        let frame = site.context().native_frame().map_err(|cause| cursor_error(cause, span))?;
        site.validate_completed_block(&census.completed, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        if !matches!(site.role(), CpuOriginalImplicitRole::WholeBlockCleanup) {
            return Err(error("ordinary whole cleanup lacks its exact completed block cleanup role", span));
        }
        let mut leaving = Vec::new();
        for local in &census.leaving {
            let current = match &local.current {
                CpuOriginalCleanupValue::CurrentData(recipe) =>
                    CpuOriginalOrdinaryCleanupValue::CurrentData(recipe),
                CpuOriginalCleanupValue::InactiveLogical(proof) =>
                    CpuOriginalOrdinaryCleanupValue::InactiveLogical(proof),
                CpuOriginalCleanupValue::CurrentControl(control) => {
                    let mut retained = false;
                    for current in census.retained.iter().map(|stack| &stack.current)
                        .chain(census.retained_locals.iter().map(|local| &local.current))
                    {
                        if let CpuOriginalCleanupValue::CurrentControl(actual) = current
                            && control.same_binding(actual, &mut self.budget)
                                .and_then(|same| if same {
                                    control.same_current(actual, &mut self.budget)
                                } else { Ok(false) })
                                .map_err(|cause| cursor_error(cause, span))?
                            { retained = true; break; }
                    }
                    if !retained {
                        let root = control.value().identity.ok_or_else(||
                            error("ordinary whole cleanup lacks its exact control binding identity", span))?;
                        let current = control.roles().iter().find(|role| role.identity() == root)
                            .ok_or_else(|| error("ordinary whole cleanup lost its genuine current control seal", span))?;
                        if current.current().live() || current.entry().is_some() {
                            return Err(error("ordinary data cleanup precedes its actual whole control cleanup", span));
                        }
                    }
                    continue;
                }
            };
            self.reserve_nodes(&mut leaving, 1, 1, span)?;
            leaving.push(CpuOriginalOrdinaryCleanupBinding {
                name: &local.name, role: &local.role, current,
            });
        }
        let mut retained = Vec::new();
        let mut retained_ordinals = Vec::new();
        for stack in &census.retained {
            match &stack.current {
                CpuOriginalCleanupValue::CurrentData(recipe) => {
                    self.reserve_nodes(&mut retained, 1, 1, span)?;
                    retained.push(recipe);
                    self.reserve_nodes(&mut retained_ordinals, 1, 1, span)?;
                    retained_ordinals.push(stack.stack_ordinal);
                }
                CpuOriginalCleanupValue::CurrentControl(_) => {}
                CpuOriginalCleanupValue::InactiveLogical(_) =>
                    return Err(error("ordinary whole cleanup retained an inactive stack role", span)),
            }
        }
        let mut retained_locals = Vec::new();
        for local in &census.retained_locals {
            let current = match &local.current {
                CpuOriginalCleanupValue::CurrentData(recipe) =>
                    CpuOriginalOrdinaryCleanupValue::CurrentData(recipe),
                CpuOriginalCleanupValue::InactiveLogical(proof) =>
                    CpuOriginalOrdinaryCleanupValue::InactiveLogical(proof),
                CpuOriginalCleanupValue::CurrentControl(_) => continue,
            };
            self.reserve_nodes(&mut retained_locals, 1, 1, span)?;
            retained_locals.push(CpuOriginalOrdinaryCleanupBinding {
                name: &local.name, role: &local.role, current,
            });
        }
        Ok(CpuOriginalOrdinaryCleanupSource {
            completed: &census.completed, site, frame, leaving, retained, retained_ordinals, retained_locals,
        })
    }
}

impl Lower<'_> {
    /// Execute the one original block cleanup protocol. The ordinary data helper
    /// receives a fresh post-move/post-control census, never pre-move recipes.
    pub(super) fn cpu_original_cleanup_scope(&mut self, world: &mut World,
        inherited: &BTreeMap<String, Value>, completed: &Rc<CpuOriginalCompletedBlock>,
        span: Span,
    ) -> Result<Rc<CpuOriginalOrdinaryCleanupReceipt>, Diagnostic> {
        let before = self.cpu_original_joint_boundary(world, span)?;
        let mark = world.cursor.actual(span)?.begin_original_walk_mark(
            completed.context().native_frame_shared().map_err(|cause| cursor_error(cause, span))?,
            &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let original = self.cpu_original_cleanup_census(world, inherited, completed, span)?;
        for escape in &original.escapes {
            let value = world.stack.get(escape.stack_ordinal)
                .ok_or_else(|| error("whole lexical export lost its actual stack ordinal", span))?;
            if matches!(value.data, Data::Copy) && value.aggregate_root.is_none() {
                // The canonical Copy Move changes only this descriptive flag.
                // It must not mint an arbitrary local ownership-export grant.
                world.stack[escape.stack_ordinal].named = false;
                continue;
            }
            let grant = self.cpu_original_block_local_export_grant(&original, escape, world, span)?;
            let site = completed.local_export(grant, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            let previous = self.clone_value(value, span)?;
            let moved = self.cpu_whole_move_at_exit(world, &site, previous, span)?;
            world.stack[escape.stack_ordinal] = moved;
        }

        let after_moves = self.cpu_original_cleanup_census(world, inherited, completed, span)?;
        let mut controls = Vec::new();
        for (index, local) in after_moves.leaving.iter().enumerate() {
            if matches!(local.current, CpuOriginalCleanupValue::CurrentControl(_)) {
                self.reserve_nodes(&mut controls, 1, 1, span)?;
                controls.push(index);
            }
        }
        while !controls.is_empty() {
            let mut next = None;
            for (position, index) in controls.iter().enumerate() {
                let CpuOriginalCleanupValue::CurrentControl(selected) = &after_moves.leaving[*index].current else {
                    return Err(error("whole control cleanup changed its original census kind", span));
                };
                let root = selected.value().identity
                    .ok_or_else(|| error("whole control cleanup lacks its actual original identity", span))?;
                let mut descendant = false;
                for other in &controls {
                    if other == index { continue; }
                    self.charge(1, span)?;
                    let CpuOriginalCleanupValue::CurrentControl(other) = &after_moves.leaving[*other].current else {
                        return Err(error("whole control cleanup changed its original dependent kind", span));
                    };
                    for role in other.roles() {
                        self.charge(1, span)?;
                        if role.parent().is_some_and(|(parent, _)| parent == root) {
                            descendant = true;
                            break;
                        }
                    }
                    if descendant { break; }
                }
                if !descendant { next = Some(position); break; }
            }
            let position = next.ok_or_else(||
                error("whole control cleanup has no child-before-parent original retirement order", span))?;
            let index = controls.remove(position);
            let local = &after_moves.leaving[index];
            let job = self.cpu_evaluating
                .ok_or_else(|| error("whole control cleanup lost its actual source Job", span))?;
            // Earlier whole retirement can also end an exact alias. Ask the real
            // current ledger; never repair a saved control seal or old Value.
            let selected = self.cpu_capture_selected_source_control_for_job(world, job, &local.value, span)?;
            let mut retained = false;
            for stack in world.stack.iter()
                .chain(after_moves.retained_locals.iter().map(|local| &local.value))
            {
                if !matches!(stack.data, Data::Control(_)) { continue; }
                let actual = self.cpu_capture_selected_source_control_for_job(world, job, stack, span)?;
                if selected.same_binding(&actual, &mut self.budget)
                    .and_then(|same| if same {
                        selected.same_current(&actual, &mut self.budget)
                    } else { Ok(false) })
                    .map_err(|cause| cursor_error(cause, span))?
                { retained = true; break; }
            }
            if retained { continue; }
            let root = selected.value().identity
                .ok_or_else(|| error("whole control cleanup lost its selected binding identity", span))?;
            let current = selected.roles().iter().find(|role| role.identity() == root)
                .ok_or_else(|| error("whole control cleanup lost its genuine current seal", span))?;
            if !current.current().live() {
                if current.entry().is_some() {
                    return Err(error("inactive control seal still carries a live whole entry", span));
                }
                continue;
            }
            let mode = current.entry()
                .ok_or_else(|| error("live control cleanup has no actual whole entry", span))?.mode;
            match mode {
                ParameterMode::In | ParameterMode::InOut => {
                    let site = completed.local_end_borrow(local.role.clone())
                        .map_err(|cause| cursor_error(cause, span))?;
                    self.cpu_whole_end_borrow_at_exit(world, &site, &local.value, span)?;
                }
                ParameterMode::Take => {
                    let site = completed.local_retirement(local.role.clone(), true)
                        .map_err(|cause| cursor_error(cause, span))?;
                    self.cpu_whole_retire_at_exit(world, &site, &local.value, true, span)?;
                }
                ParameterMode::Copy =>
                    return Err(error("affine control cleanup cannot use a Copy parameter mode", span)),
            }
        }

        let fresh = self.cpu_original_cleanup_census(world, inherited, completed, span)?;
        let site = completed.whole_cleanup();
        let source = self.cpu_original_seal_ordinary_cleanup(&fresh, &site, span)?;
        let native = self.cpu_whole_ordinary_cleanup_at_exit(world, &source, span)?;
        for local in original.leaving {
            world.locals.remove(&local.name)
                .ok_or_else(|| error("whole lexical cleanup lost its final original named binding", span))?;
        }
        let (after, walk) = self.cpu_original_joint_boundary_after_mark(world, &mark, span)?;
        CpuOriginalOrdinaryCleanupReceipt::issue(completed, &before, after, walk, native, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))
    }
}




