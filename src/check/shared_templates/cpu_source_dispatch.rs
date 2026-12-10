// Exhaustive causal enumeration of the EXISTING Lower.node dispatcher outputs.
// It executes no AST/KIR operation and is not whole-source epoch authority.
use std::cell::RefCell;

pub(super) struct CpuOriginalDispatchToken {
    frames: Vec<CpuOriginalDispatchFrame>,
}
struct CpuOriginalDispatchFrame {
    scope: Rc<CpuOriginalDispatchScope>,
    paths: Vec<usize>,
}
pub(super) struct CpuOriginalDispatchTicket {
    scope: Rc<CpuOriginalDispatchScope>,
}
struct CpuOriginalDispatchScope {
    lease: Rc<CpuOriginalTraversalLease>,
    context: Rc<CpuOriginalInputContext>,
    context_id: CpuOriginalContextId,
    permit: Rc<CpuSymbolicSourceNodePermit>,
    state: RefCell<CpuOriginalDispatchState>,
}
struct CpuOriginalDispatchState {
    enumerated: bool,
    frozen: Option<Rc<CpuOriginalDispatchFrozen>>,
    paths: Vec<CpuOriginalDispatchPath>,
}
struct CpuOriginalDispatchPath {
    end: Option<CpuOriginalDispatchEnd>,
}
enum CpuOriginalDispatchEnd {
    Returned {   },
}

pub(crate) struct CpuOriginalDispatchFrozen {
}

fn cpu_dispatch_reserve<T>(out: &mut Vec<T>, count: usize, budget: &mut o::CursorBudget)
    -> Result<(), o::CursorError> {
    budget.charge_metadata(count.saturating_add(1), count,
        count.checked_mul(std::mem::size_of::<T>())
            .ok_or_else(|| cpu_source_sites_limit("dispatcher metadata byte overflow"))?)?;
    out.try_reserve(count).map_err(|_| cpu_source_sites_limit("dispatcher metadata reservation failed"))
}
fn cpu_dispatch_scope_open(scope: &CpuOriginalDispatchScope, owner: &CpuOriginalTraversalOwner,
    budget: &mut o::CursorBudget) -> Result<(), o::CursorError> {
    owner.check_lease(&scope.lease, budget)?;
    if scope.state.borrow().frozen.is_some() {
        return Err(cpu_source_sites_fault("original dispatcher enumeration is already frozen"));
    }
    owner.context_for(&scope.context, scope.context_id, budget)
}

impl CpuOriginalTraversalOwner {
    pub(super) fn begin_dispatch(&mut self, walk: &CpuOriginalWorldWalk,
        token: &mut Option<CpuOriginalDispatchToken>, budget: &mut o::CursorBudget)
        -> Result<CpuOriginalDispatchTicket, o::CursorError> {
        let permit = Rc::clone(walk.current_permit()?);
        if !Rc::ptr_eq(permit.require_walk_context()?, &walk.context) {
            return Err(cpu_source_sites_fault("dispatcher entry changed its exact entered original context"));
        }
        self.context_for(&walk.context, walk.context_id, budget)?;
        let _before = Rc::clone(permit.require_walk_before()?);
        let mut paths = Vec::new(); cpu_dispatch_reserve(&mut paths, 1, budget)?;
        paths.push(CpuOriginalDispatchPath {  end: None });
        let token = token.get_or_insert_with(|| CpuOriginalDispatchToken { frames: Vec::new() });
        cpu_dispatch_reserve(&mut token.frames, 1, budget)?;
        let mut frame_paths = Vec::new(); cpu_dispatch_reserve(&mut frame_paths, 1, budget)?;
        frame_paths.push(0);
        cpu_dispatch_reserve(&mut self.dispatches, 1, budget)?;
        budget.charge_metadata(2, 2, std::mem::size_of::<CpuOriginalDispatchScope>()
            + 2 * std::mem::size_of::<usize>())?;
        self.grow()?;
        let scope = Rc::new(CpuOriginalDispatchScope { lease: Rc::clone(&self.lease),
            context: Rc::clone(&walk.context), context_id: walk.context_id, permit, 
            state: RefCell::new(CpuOriginalDispatchState { enumerated: false, frozen: None, paths }) });
        token.frames.push(CpuOriginalDispatchFrame { scope: Rc::clone(&scope), paths: frame_paths });
        self.dispatches.push(Rc::clone(&scope));
        Ok(CpuOriginalDispatchTicket { scope })
    }

    // Invoke ONLY after the canonical whole World fork has succeeded, before
    // publishing that child. No Clone implementation exists for the token.
    pub(super) fn fork_dispatch(&mut self, original: &CpuOriginalDispatchToken,
        at: Rc<CpuOriginalJointBoundary>, budget: &mut o::CursorBudget)
        -> Result<CpuOriginalDispatchToken, o::CursorError> {
        let mut frames = Vec::new(); cpu_dispatch_reserve(&mut frames, original.frames.len(), budget)?;
        // Reserve every destination before publishing ANY causal fork record.
        for frame in &original.frames {
            cpu_dispatch_scope_open(&frame.scope, self, budget)?;
            frame.scope.context.validate_boundary(&at, budget)?;
            let mut state = frame.scope.state.borrow_mut();
            for path in &frame.paths {
                budget.charge_metadata(1, 0, 0)?;
                if state.paths.get(*path).is_none_or(|path| path.end.is_some()) {
                    return Err(cpu_source_sites_fault("dispatcher fork attempted to reopen a completed source path"));
                }
            }
            if state.paths.len().checked_add(frame.paths.len()).is_none_or(|n| n > self.case_limit) {
                return Err(cpu_source_sites_limit("dispatcher branch alternatives exhausted"));
            }
            cpu_dispatch_reserve(&mut state.paths, frame.paths.len(), budget)?;
            let mut paths = Vec::new(); cpu_dispatch_reserve(&mut paths, frame.paths.len(), budget)?;
            let first = state.paths.len();
            for ordinal in 0..frame.paths.len() { paths.push(first + ordinal); }
            frames.push(CpuOriginalDispatchFrame { scope: Rc::clone(&frame.scope), paths });
        }
        self.grow()?;
        for (parent, child) in original.frames.iter().zip(&frames) {
            let mut state = child.scope.state.borrow_mut();
            for _parent_path in &parent.paths {
                state.paths.push(CpuOriginalDispatchPath {  end: None });
            }
        }
        Ok(CpuOriginalDispatchToken { frames })
    }

    // Called only AFTER the genuine canonical source/data compaction and
    // owner.merge retained BOTH current correlated frontier tuples. It unions
    // causal paths; it never accepts a caller equality flag or drops a branch.
    pub(super) fn merge_dispatch(&mut self, retained: &mut CpuOriginalDispatchToken,
        incoming: CpuOriginalDispatchToken, budget: &mut o::CursorBudget)
        -> Result<(), o::CursorError> {
        if retained.frames.len() != incoming.frames.len() {
            return Err(cpu_source_sites_fault("source normalization changes active dispatcher stack"));
        }
        for (left, right) in retained.frames.iter_mut().zip(&incoming.frames) {
            if !Rc::ptr_eq(&left.scope, &right.scope) {
                return Err(cpu_source_sites_fault("source normalization mixes independent dispatcher invocations"));
            }
            cpu_dispatch_scope_open(&left.scope, self, budget)?;
            cpu_dispatch_reserve(&mut left.paths, right.paths.len(), budget)?;
            let state = left.scope.state.borrow();
            for path in left.paths.iter().chain(&right.paths) {
                budget.charge_metadata(1, 0, 0)?;
                if state.paths.get(*path).is_none_or(|path| path.end.is_some()) {
                    return Err(cpu_source_sites_fault("source normalization reopens a completed causal path"));
                }
            }
        }
        self.grow()?;
        for (left, right) in retained.frames.iter_mut().zip(incoming.frames) {
            for path in right.paths { if !left.paths.contains(&path) { left.paths.push(path); } }
        }
        Ok(())
    }

    fn dispatch_return_frontier(&self, scope: &CpuOriginalDispatchScope,
        walk: &CpuOriginalWorldWalk, budget: &mut o::CursorBudget)
        -> Result<CpuOriginalFrontierRef, o::CursorError> {
        if !Rc::ptr_eq(&walk.context, &scope.context) {
            return Err(cpu_source_sites_fault("dispatcher returned a different original input occurrence"));
        }
        let frontier = &walk.top()?.frontier;
        let key = self.frontier(frontier, budget)?;
        let node = scope.permit.node_id();
        if key.block != node.block() || key.next != node.ordinal().checked_add(1)
            .ok_or_else(|| cpu_source_sites_limit("dispatcher source ordinal overflow"))? {
            return Err(cpu_source_sites_fault("dispatcher returned before its exact original node was checked"));
        }
        for path in frontier.current.iter() {
            budget.charge_metadata(1, 0, 0)?;
            if !Rc::ptr_eq(&path.context, &scope.context) || path.active.is_some() {
                return Err(cpu_source_sites_fault("dispatcher returned an unfinished or foreign correlated source path"));
            }
            let local = path.nodes.last().ok_or_else(|| cpu_source_sites_fault("dispatcher return has no checked local node"))?;
            match local.receipt.as_ref() {
                CpuOriginalCheckedLocal::Actual(actual) => {
                    if !Rc::ptr_eq(&actual.permit, &scope.permit) {
                        return Err(cpu_source_sites_fault("dispatcher substituted another actual node occurrence"));
                    }
                }
            }
        }
        Ok(frontier.clone())
    }

    // This owns the COMPLETE Vec returned by the existing semantic dispatcher.
    // Call after original row/STEP closure, before exposing its outputs to block.
    pub(super) fn finish_dispatch(&mut self, ticket: CpuOriginalDispatchTicket,
        worlds: &mut [World], boundaries: Vec<Rc<CpuOriginalJointBoundary>>,
        budget: &mut o::CursorBudget) -> Result<(), o::CursorError> {
        cpu_dispatch_scope_open(&ticket.scope, self, budget)?;
        if ticket.scope.state.borrow().enumerated || worlds.len() != boundaries.len() {
            return Err(cpu_source_sites_fault("source dispatcher output enumeration repeated or changed its actual output tuple"));
        }
        let mut staged = Vec::new();
        for (world, after) in worlds.iter().zip(boundaries) {
            ticket.scope.context.validate_boundary(&after, budget)?;
            let token = world.cpu_original_dispatch.as_ref()
                .ok_or_else(|| cpu_source_sites_fault("source dispatcher dropped a causal output token"))?;
            let frame = token.frames.last().ok_or_else(|| cpu_source_sites_fault("source dispatcher output lost its active scope"))?;
            if !Rc::ptr_eq(&frame.scope, &ticket.scope) {
                return Err(cpu_source_sites_fault("source dispatcher returned before a nested original node finished"));
            }
            let state = ticket.scope.state.borrow();
            let needs_frontier = frame.paths.iter().any(|id| state.paths.get(*id).is_some_and(|path| path.end.is_none()));
            drop(state);
            let frontier = if needs_frontier {
                Some(self.dispatch_return_frontier(&ticket.scope, world.cpu_original_walk.as_ref()
                    .ok_or_else(|| cpu_source_sites_fault("source dispatcher output lost its actual original recorder"))?, budget)?)
            } else { None };
            for path in &frame.paths {
                budget.charge_metadata(staged.len().saturating_add(1), 0, 0)?;
                if staged.iter().any(|(old, _, _)| old == path) {
                    return Err(cpu_source_sites_fault("source dispatcher duplicated an affine causal output token"));
                }
                let state = ticket.scope.state.borrow();
                let record = state.paths.get(*path).ok_or_else(|| cpu_source_sites_fault("source dispatcher output has a foreign causal index"))?;
                if matches!(record.end, Some(CpuOriginalDispatchEnd::Returned { .. })) {
                    return Err(cpu_source_sites_fault("source dispatcher returned the same causal path twice"));
                }
                drop(state);
                cpu_dispatch_reserve(&mut staged, 1, budget)?;
                staged.push((*path, frontier.clone(), Rc::clone(&after)));
            }
        }
        self.grow()?;
        {
            let mut state = ticket.scope.state.borrow_mut();
            for (path, _frontier, _after) in staged {
                let record = &mut state.paths[path];
                if record.end.is_none() {
                    record.end = Some(CpuOriginalDispatchEnd::Returned {
                          });
                }
            }
            state.enumerated = true;
        }
        for world in worlds {
            let token = world.cpu_original_dispatch.as_mut().expect("validated actual returned dispatcher token");
            token.frames.pop();
            if token.frames.is_empty() { world.cpu_original_dispatch = None; }
        }
        Ok(())
    }


}


impl Lower<'_> {
    pub(super) fn cpu_original_begin_dispatch(&mut self, world: &mut World, span: Span)
        -> Result<CpuOriginalDispatchTicket, Diagnostic> {
        let walk = world.cpu_original_walk.as_ref()
            .ok_or_else(|| error("original dispatcher has no genuine entered world recorder", span))?;
        let mut owner = self.cpu_original_traversals.take()
            .ok_or_else(|| error("original dispatcher lost its finite owner", span))?;
        let result = owner.begin_dispatch(walk, &mut world.cpu_original_dispatch, &mut self.budget);
        self.cpu_original_traversals = Some(owner);
        result.map_err(|cause| cursor_error(cause, span))
    }

    pub(in crate::check::shared_templates) fn cpu_original_fork_dispatch(&mut self, original: &World,
        child: &mut World, span: Span) -> Result<(), Diagnostic> {
        if child.cpu_original_dispatch.is_some() {
            return Err(error("new canonical World fork already carries an unrelated dispatcher token", span));
        }
        let Some(token) = original.cpu_original_dispatch.as_ref() else { return Ok(()); };
        let bindings = self.cpu_bottom_type_bindings(original, span)?;
        let at = Rc::new(self.cpu_original_joint_boundary_with_descriptors(original, &bindings, span)?);
        self.budget.charge_metadata(1, 1, std::mem::size_of::<CpuOriginalJointBoundary>()
            + 2 * std::mem::size_of::<usize>()).map_err(|cause| cursor_error(cause, span))?;
        let mut owner = self.cpu_original_traversals.take()
            .ok_or_else(|| error("canonical source fork lost its finite owner", span))?;
        let result = owner.fork_dispatch(token, at, &mut self.budget);
        self.cpu_original_traversals = Some(owner);
        child.cpu_original_dispatch = Some(result.map_err(|cause| cursor_error(cause, span))?);
        Ok(())
    }

    // Owns precisely the complete actual Vec returned by the existing dispatcher.
    // No caller-supplied node set, success flag or selected branch list appears.
    pub(super) fn cpu_original_finish_dispatch(&mut self, ticket: CpuOriginalDispatchTicket,
        mut worlds: Vec<World>, span: Span) -> Result<Vec<World>, Diagnostic> {
        let mut boundaries = Vec::new();
        cpu_dispatch_reserve(&mut boundaries, worlds.len(), &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        for world in &worlds {
            let bindings = self.cpu_bottom_type_bindings(world, span)?;
            let after = self.cpu_original_joint_boundary_with_descriptors(world, &bindings, span)?;
            self.budget.charge_metadata(1, 1, std::mem::size_of::<CpuOriginalJointBoundary>()
                + 2 * std::mem::size_of::<usize>()).map_err(|cause| cursor_error(cause, span))?;
            boundaries.push(Rc::new(after));
        }
        let mut owner = self.cpu_original_traversals.take()
            .ok_or_else(|| error("source dispatcher output lost its finite owner", span))?;
        let result = owner.finish_dispatch(ticket, &mut worlds, boundaries, &mut self.budget);
        self.cpu_original_traversals = Some(owner);
        result.map_err(|cause| cursor_error(cause, span))?;
        Ok(worlds)
    }

}
