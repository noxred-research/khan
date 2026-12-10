// Original traversal hooks around the existing source evaluator. Semantic
// captures retain immutable joint facts; no helper re-executes the evaluator.
impl<'source> Lower<'source> {
    pub(in crate::check) fn cpu_original_register_job_inventory(&mut self, index: usize, span: Span)
        -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu() { return Ok(()); }
        let source = self.cpu_source_owner
            .ok_or_else(|| error("original Job inventory lost its canonical source owner", span))?;
        let facts = self.source_facts
            .ok_or_else(|| error("original Job inventory lost its complete frozen rows", span))?;
        let job = self.jobs.get(index)
            .ok_or_else(|| error("original Job inventory has no registered Job", span))?;
        if job.original_blocks.is_some() || job.original_traversal_job.is_some() {
            return Err(error("original Job inventory must be built exactly once at registration", span));
        }
        let interface = Rc::clone(job.imports.as_ref()
            .ok_or_else(|| error("original Job inventory has no genuine original substitution", span))?
            .original_interface());
        let program = self.cpu_source_program.as_ref()
            .ok_or_else(|| error("original Job inventory has no original source session", span))?;
        self.budget.charge_metadata(3, 0, 0).map_err(|cause| cursor_error(cause, span))?;
        let inventory = CpuOriginalBlockInventory::build(Arc::clone(source), program.clone(), interface,
            facts, &mut self.budget).map_err(|cause| cursor_error(cause, span))?;
        let owner = self.cpu_original_traversals.as_mut()
            .ok_or_else(|| error("original Job inventory has no finite traversal owner", span))?;
        let original_traversal_job = owner.register_job(Rc::clone(&inventory), &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let job = self.jobs.get_mut(index)
            .ok_or_else(|| error("original registered Job disappeared during inventory construction", span))?;
        job.original_blocks = Some(inventory);
        job.original_traversal_job = Some(original_traversal_job);
        Ok(())
    }
    fn cpu_original_with_walk<T>(&mut self, world: &mut World, span: Span,
        action: impl FnOnce(&mut Self, &mut World, &mut CpuOriginalWorldWalk,
            &mut CpuOriginalTraversalOwner) -> Result<T, Diagnostic>,
    ) -> Result<T, Diagnostic> {
        let mut owner = self.cpu_original_traversals.take()
            .ok_or_else(|| error("original source traversal has no current finite owner", span))?;
        let Some(mut walk) = world.cpu_original_walk.take() else {
            self.cpu_original_traversals = Some(owner);
            return Err(error("original source traversal lost its actual world recorder", span));
        };
        let result = action(self, world, &mut walk, &mut owner);
        world.cpu_original_walk = Some(walk);
        self.cpu_original_traversals = Some(owner);
        result
    }
    pub(super) fn cpu_original_node_permit(&mut self, world: &World, span: Span)
        -> Result<Rc<CpuSymbolicSourceNodePermit>, Diagnostic> {
        let walk = world.cpu_original_walk.as_ref()
            .ok_or_else(|| error("source helper has no actual original world traversal", span))?;
        let permit = walk.current_permit().map_err(|cause| cursor_error(cause, span))?;
        self.budget.charge_metadata(1, 0, 0).map_err(|cause| cursor_error(cause, span))?;
        Ok(Rc::clone(permit))
    }
    pub(super) fn cpu_original_begin_world(&mut self, world: &mut World, job: usize, span: Span)
        -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu() { return Ok(()); }
        if world.cpu_original_walk.is_some() {
            return Err(error("source invocation already has an original traversal recorder", span));
        }
        let registered = self.jobs.get(job)
            .ok_or_else(|| error("source invocation has no registered original Job", span))?;
        let inventory = Rc::clone(registered.original_blocks.as_ref()
            .ok_or_else(|| error("source invocation has no typed original block inventory", span))?);
        self.budget.charge_metadata(1, 0, 0).map_err(|cause| cursor_error(cause, span))?;
        let frame = Rc::clone(self.source_root_frame_shared(world, span)?);
        let entry = self.cpu_original_joint_boundary_for_job(world, job, &[], &[], &[], None, span)?;
        self.budget.charge_metadata(1, 1, std::mem::size_of::<CpuOriginalJointBoundary>() + 2 * std::mem::size_of::<usize>())
            .map_err(|cause| cursor_error(cause, span))?;
        let product_work = world.entries.iter().try_fold(world.entries.len(), |count, (_, shape)|
            count.checked_add(shape.count())).ok_or_else(|| error("original source input product size overflow", span))?;
        self.budget.charge_metadata(product_work, product_work, product_work.checked_mul(256)
            .ok_or_else(|| error("original source input product bytes overflow", span))?)
            .map_err(|cause| cursor_error(cause, span))?;
        let mut original_inputs = Vec::new();
        self.reserve_nodes(&mut original_inputs, world.inputs.len(), world.inputs.len(), span)?;
        for value in &world.inputs {
            original_inputs.push(self.cpu_capture_native_source_call_value(world, job, value, span)?);
        }
        let context = CpuOriginalInputContext::new(Rc::clone(&inventory), frame, Rc::new(entry),
            world.entries.clone(), original_inputs, job, &mut self.budget).map_err(|cause| cursor_error(cause, span))?;
        self.cpu_original_begin_world_with_context(world, job, context, span)
    }
    pub(super) fn cpu_original_begin_world_with_context(&mut self, world: &mut World,
        job: usize, context: Rc<CpuOriginalInputContext>, span: Span,
    ) -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu() || world.cpu_original_walk.is_some() {
            return Err(error("native original traversal requires a fresh actual CPU invocation", span));
        }
        let registered = self.jobs.get(job)
            .ok_or_else(|| error("native invocation context has no registered original Job", span))?;
        let inventory = Rc::clone(registered.original_blocks.as_ref()
            .ok_or_else(|| error("native invocation context lost its registered inventory", span))?);
        let traversal_job = registered.original_traversal_job
            .ok_or_else(|| error("native invocation context has no declared finite Job", span))?;
        if context.registered_job() != job || !Rc::ptr_eq(context.inventory(), &inventory) {
            return Err(error("native invocation context changed its actual registered Job", span));
        }
        context.validate_frame(self.source_root_frame(world, span)?, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let mut owner = self.cpu_original_traversals.take()
            .ok_or_else(|| error("source invocation has no current finite traversal owner", span))?;
        let result = (|| {
            let context_id = owner.context(traversal_job, &context, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            let mut walk = CpuOriginalWorldWalk { context: Rc::clone(&context), context_id,
                blocks: Vec::new(), bindings: BTreeMap::new(), root_completed: None,
                invocation_completed: None };
            let body = inventory.original_block(inventory.root()).map_err(|cause| cursor_error(cause, span))?;
            let before = context.entry().fork_immutable(&mut self.budget).map_err(|cause| cursor_error(cause, span))?;
            walk.open_block(body, world.cursor.actual(span)?, before, &mut owner, &mut self.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            world.cpu_original_walk = Some(walk);
            Ok(())
        })();
        self.cpu_original_traversals = Some(owner);
        result
    }
    pub(super) fn cpu_original_open_block(&mut self, world: &mut World, body: &Block, span: Span)
        -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu() { return Ok(()); }
        self.cpu_original_with_walk(world, span, |this, world, walk, owner| {
            let block = walk.context.inventory.block_id(body, &mut this.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            if walk.blocks.last().is_some_and(|top| top.open.block == block && top.next == 0
                && top.active.is_none() && top.completed.is_none()) { return Ok(()); }
            if !walk.blocks.is_empty() {
                this.cpu_original_flush_walk_helpers(world, walk, owner, span)?;
            }
            let before = this.cpu_original_joint_boundary(world, span)?;
            walk.open_block(body, world.cursor.actual(span)?, before, owner, &mut this.budget)
                .map_err(|cause| cursor_error(cause, span))
        })
    }
    pub(super) fn cpu_original_block_entry(&mut self, world: &mut World, body: &Block,
        region: Region, span: Span,
    ) -> Result<CpuSymbolicSourceEntrySite, Diagnostic> {
        self.cpu_original_open_block(world, body, span)?;
        self.cpu_original_with_walk(world, span, |_this, _world, walk, _owner|
            walk.block_entry(region).map_err(|cause| cursor_error(cause, span)))
    }
    pub(super) fn cpu_original_seal_block_entry(&mut self, world: &mut World, span: Span)
        -> Result<(), Diagnostic> {
        self.cpu_original_with_walk(world, span, |this, world, walk, _owner|
            this.cpu_original_seal_walk_entry(world, walk, span))
    }
    fn cpu_original_seal_walk_entry(&mut self, world: &World, walk: &mut CpuOriginalWorldWalk,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let top = walk.top().map_err(|cause| cursor_error(cause, span))?;
        if top.entry_events.is_some() { return Ok(()); }
        let (_, events) = self.cpu_original_joint_boundary_after_mark(world, &top.opening_mark, span)?;
        walk.seal_entry(events, &mut self.budget).map_err(|cause| cursor_error(cause, span))
    }
    fn cpu_original_flush_walk_helpers(&mut self, world: &World, walk: &mut CpuOriginalWorldWalk,
        owner: &mut CpuOriginalTraversalOwner, span: Span,
    ) -> Result<(), Diagnostic> {
        let active = walk.top().map_err(|cause| cursor_error(cause, span))?.active.as_ref()
            .ok_or_else(|| error("source helper flush has no actual active node", span))?;
        let (_, events) = self.cpu_original_joint_boundary_after_mark(world, &active.mark, span)?;
        walk.flush_helpers(world.cursor.actual(span)?, events, owner, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))
    }
    pub(super) fn cpu_original_begin_block_rows(&mut self, world: &mut World,
        body: &Block, span: Span,
    ) -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu() { return Ok(()); }
        self.cpu_original_open_block(world, body, span)?;
        self.cpu_original_with_walk(world, span, |this, world, walk, _owner| {
            let top = walk.top().map_err(|cause| cursor_error(cause, span))?;
            if top.input_row.is_some() || top.next != 0 || top.active.is_some() {
                return Err(error("original block input row was already consumed", span));
            }
            let checked = this.annotate_original_job_block(&mut world.stack, body, false, span)?
                .ok_or_else(|| error("original CPU block input has no registered typed row", span))?;
            let input = CpuOriginalBlockRowWitness::retain(checked, &walk.context.inventory,
                top.open.block, false, world.stack.len(), &mut this.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            this.cpu_original_seal_walk_entry(world, walk, span)?;
            walk.top_mut().map_err(|cause| cursor_error(cause, span))?.input_row = Some(input);
            Ok(())
        })
    }
    pub(super) fn cpu_original_completed_invocation(&mut self, world: &World, span: Span)
        -> Result<Rc<CpuOriginalCompletedBlock>, Diagnostic> {
        let walk = world.cpu_original_walk.as_ref()
            .ok_or_else(|| error("source invocation lost its original live traversal", span))?;
        let completed = walk.invocation_completed.as_ref()
            .ok_or_else(|| error("source invocation has no genuine completed original root block", span))?;
        if !walk.blocks.is_empty() || completed.block() != walk.context.inventory.root()
            || completed.open.parent.is_some() || !Rc::ptr_eq(completed.context(), &walk.context) {
            return Err(error("completed invocation receipt is not this actual original root occurrence", span));
        }
        walk.context.validate_frame(self.source_root_frame(world, span)?, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        self.budget.charge_metadata(1, 0, 0).map_err(|cause| cursor_error(cause, span))?;
        Ok(Rc::clone(completed))
    }
    pub(super) fn cpu_original_completed_child(&mut self, world: &World, body: &Block,
        span: Span,
    ) -> Result<Rc<CpuOriginalCompletedBlock>, Diagnostic> {
        let walk = world.cpu_original_walk.as_ref()
            .ok_or_else(|| error("lexical exit lost its actual original traversal", span))?;
        let block = walk.context.inventory.block_id(body, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let edge = walk.context.inventory.record(block).map_err(|cause| cursor_error(cause, span))?.parent
            .ok_or_else(|| error("lexical child exit cannot substitute invocation exit", span))?;
        let owner = self.cpu_original_traversals.as_ref()
            .ok_or_else(|| error("lexical exit lost its finite source owner", span))?;
        let top = walk.top().map_err(|cause| cursor_error(cause, span))?;
        let reference = walk.completed_child_ref(edge.parent_node, edge.role, &top.frontier,
            owner, &mut self.budget).map_err(|cause| cursor_error(cause, span))?;
        let frame = walk.context.native_frame().map_err(|cause| cursor_error(cause, span))?;
        owner.resolve_for_frame(&reference, frame, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))
    }
    pub(super) fn cpu_original_begin_node(&mut self, world: &mut World, node: &Node,
        checked: CpuFrozenRowCheck,
    ) -> Result<(), Diagnostic> {
        self.cpu_original_with_walk(world, node.span, |this, world, walk, owner| {
            this.cpu_original_seal_walk_entry(world, walk, node.span)?;
            let before = this.cpu_original_joint_boundary(world, node.span)?;
            walk.begin_node(node, checked, before, world.cursor.actual(node.span)?, owner, &mut this.budget)
                .map_err(|cause| cursor_error(cause, node.span))?;
            Ok(())
        })
    }
    pub(super) fn cpu_original_finish_node(&mut self, world: &mut World, node: &Node,
        checked: CpuFrozenRowCheck,
    ) -> Result<(), Diagnostic> {
        self.cpu_original_with_walk(world, node.span, |this, world, walk, owner| {
            this.cpu_original_flush_walk_helpers(world, walk, owner, node.span)?;
            let after = this.cpu_original_joint_boundary(world, node.span)?;
            walk.finish_node(node, checked, after, owner, &mut this.budget)
                .map_err(|cause| cursor_error(cause, node.span))
        })
    }
    pub(super) fn cpu_original_complete_block(&mut self, world: &mut World, span: Span)
        -> Result<Rc<CpuOriginalCompletedBlock>, Diagnostic> {
        self.cpu_original_with_walk(world, span, |this, world, walk, owner| {
            let block = walk.top().map_err(|cause| cursor_error(cause, span))?.open.block;
            let body = walk.context.inventory.original_block(block)
                .map_err(|cause| cursor_error(cause, span))?;
            let checked = this.annotate_original_job_block(&mut world.stack, body, true, span)?
                .ok_or_else(|| error("original CPU block output has no registered typed row", span))?;
            let output = CpuOriginalBlockRowWitness::retain(checked, &walk.context.inventory,
                block, true, world.stack.len(), &mut this.budget)
                .map_err(|cause| cursor_error(cause, span))?;
            this.cpu_original_seal_walk_entry(world, walk, span)?;
            let mark = &walk.top().map_err(|cause| cursor_error(cause, span))?.opening_mark;
            let (boundary, events) = this.cpu_original_joint_boundary_after_mark(world, mark, span)?;
            walk.complete_walk(boundary, events, output, owner, &mut this.budget)
                .map_err(|cause| cursor_error(cause, span))
        })
    }
    pub(super) fn cpu_original_finish_block(&mut self, world: &mut World,
        ordinary: Rc<CpuOriginalOrdinaryCleanupReceipt>, span: Span,
    ) -> Result<CpuOriginalTraversalRef, Diagnostic> {
        self.cpu_original_with_walk(world, span, |this, world, walk, owner| {
            walk.finish_block(ordinary, world.cursor.actual(span)?, owner, &mut this.budget)
                .map_err(|cause| cursor_error(cause, span))
        })
    }
    pub(super) fn cpu_original_flush_helpers(&mut self, world: &mut World, span: Span)
        -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu() { return Ok(()); }
        self.cpu_original_with_walk(world, span, |this, world, walk, owner|
            this.cpu_original_flush_walk_helpers(world, walk, owner, span))
    }
    pub(super) fn cpu_original_bind_local(&mut self, world: &mut World, name: &str, span: Span)
        -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu() { return Ok(()); }
        let walk = world.cpu_original_walk.as_mut()
            .ok_or_else(|| error("local binding has no actual original source traversal", span))?;
        let node = walk.current_permit().map_err(|cause| cursor_error(cause, span))?.node;
        if !matches!(&walk.context.inventory.original_node(node).map_err(|cause| cursor_error(cause, span))?.kind,
            NodeKind::Let(original) if original == name) {
            return Err(error("local binding is not its actual original Let occurrence", span));
        }
        self.budget.charge_metadata(1, 1, name.len().saturating_add(128))
            .map_err(|cause| cursor_error(cause, span))?;
        walk.bindings.insert(name.to_owned(), CpuOriginalLexicalBindingRole::Let(node));
        Ok(())
    }
}
