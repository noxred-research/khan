// ARTIFACT ONLY. Include INSIDE cpu_source_sites.rs beside cpu_source_finite.rs.
// The owner retains bounded PURE semantic definitions, never operation history.
#[derive(Clone, Debug)]
struct CpuOriginalControlDependencyNominal { owner: Rc<()>, member: usize }
impl PartialEq for CpuOriginalControlDependencyNominal {
    fn eq(&self, other: &Self) -> bool { Rc::ptr_eq(&self.owner, &other.owner) && self.member == other.member }
}
impl Eq for CpuOriginalControlDependencyNominal {}
impl o::CpuWholeCallAlpha for CpuOriginalControlDependencyNominal {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.symbol("original-source-registered-control-dependency", self)
    }
    fn cpu_alpha_copy_cost(&self) -> Result<(usize, usize), o::CursorError> { Ok((1, std::mem::size_of::<Self>())) }
    fn cpu_alpha_comparison_work(&self) -> Result<usize, o::CursorError> { Ok(2) }
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum CpuOriginalControlRegistrySite {
    Node(CpuOriginalNodeId), Entry(CpuOriginalBlockId), Exit(CpuOriginalBlockId),
}
struct CpuOriginalControlDependencyDefinition {
    context: CpuOriginalContextId,
    site: CpuOriginalControlRegistrySite,
    key: CpuOriginalJointPairKey,
    nominal: Rc<CpuOriginalControlDependencyNominal>,
    issued_epoch: u64,
}
struct CpuOriginalControlDependencyOccurrence {
    nominal: Rc<CpuOriginalControlDependencyNominal>,
    lease: Rc<CpuOriginalTraversalLease>,
    definition_epoch: u64,
    published: std::cell::Cell<bool>,
}
impl std::fmt::Debug for CpuOriginalControlDependencyOccurrence {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("CpuOriginalControlDependencyOccurrence").field("member", &self.nominal.member).finish()
    }
}
/// Sealed read-only registration reference. No context, boundary, State,
/// summary, operation history, action ordinal or raw pointer enters this key.
#[derive(Clone, Debug)]
pub(crate) struct CpuOriginalControlDependencyRef(Rc<CpuOriginalControlDependencyOccurrence>);
impl CpuOriginalControlDependencyRef {
    pub(crate) fn copy_cost(&self) -> (usize, usize) { (1, std::mem::size_of::<Self>()) }
    fn same_reference(&self, other: &Self) -> bool { Rc::ptr_eq(&self.0, &other.0) }
}
/// Non-Clone, transient bridge token. The source producer consumes it directly
/// after actual core finish. It is never retained by the registry or a graph.
pub(crate) struct CpuOriginalControlDependencyRegistration {
    reference: CpuOriginalControlDependencyRef,
    context: Rc<CpuOriginalInputContext>,
    frontier: CpuOriginalFrontierRef,
    site: o::CpuSymbolicSourceSite,
    action: crate::check::cpu_control_relations::ControlActionSeal,
    event: o::SourceEvent,
}
impl CpuOriginalControlDependencyRegistration {
    pub(crate) fn reference(&self) -> &CpuOriginalControlDependencyRef { &self.reference }
}
impl CpuOriginalTraversalOwner {
    #[allow(clippy::too_many_arguments)]
    fn prepare_control_dependency(
        &mut self, walk: &CpuOriginalWorldWalk, registered_job: usize,
        frame: &o::CpuSymbolicSourceFrame, site: &o::CpuSymbolicSourceSite,
        event: o::SourceEvent, operation: &source_control_bindings::CpuSourceControlExecutedOperation,
        key: CpuOriginalJointPairKey, budget: &mut o::CursorBudget,
    ) -> Result<CpuOriginalControlDependencyRegistration, o::CursorError> {
        self.check_lease(&self.lease, budget)?;
        walk.context.validate_frame(frame, budget)?;
        self.context_for(&walk.context, walk.context_id, budget)?;
        if self.actual_context(walk.context_id)?.key.job != registered_job {
            return Err(cpu_source_sites_fault("registered source control changed its actual original Job"));
        }
        let (frontier, site_key) = match site {
            o::CpuSymbolicSourceSite::Node(node) => {
                let permit = walk.current_permit()?;
                permit.matches_original_node(node, frame, budget)?;
                (&walk.top()?.frontier, CpuOriginalControlRegistrySite::Node(permit.node_id()))
            }
            o::CpuSymbolicSourceSite::Entry(entry) => {
                entry.context().validate_frame(frame, budget)?;
                let top = walk.top()?;
                budget.charge_metadata(1, 0, 0)?;
                if !Rc::ptr_eq(&entry.open, &top.open) || entry.rebound.is_some() {
                    return Err(cpu_source_sites_fault("native registered control is not its actual original block entry"));
                }
                (&top.frontier, CpuOriginalControlRegistrySite::Entry(entry.original_block()))
            }
            o::CpuSymbolicSourceSite::Exit(exit) => {
                if exit.rebound.is_some() { return Err(cpu_source_sites_fault("native registration cannot borrow a rebound cleanup occurrence")); }
                exit.context().validate_frame(frame, budget)?;
                let completed = exit.completed();
                completed.context().validate_frame(frame, budget)?;
                (&completed.frontier, CpuOriginalControlRegistrySite::Exit(exit.original_block()))
            }
        };
        let state = self.frontier(frontier, budget)?;
        self.context_for(&walk.context, state.context, budget)?;
        let mut alternatives = 0usize;
        let mut found = None;
        for (member, definition) in self.control_dependencies.iter().enumerate() {
            budget.charge_metadata(2, 0, 0)?;
            if definition.context != walk.context_id || definition.site != site_key { continue; }
            alternatives = alternatives.checked_add(1).ok_or_else(|| cpu_source_sites_limit("control definition alternatives overflow"))?;
            if definition.key.same(&key, budget)? { found = Some(member); break; }
        }
        let member = match found {
            Some(member) => member,
            None => {
                if alternatives >= self.case_limit { return Err(cpu_source_sites_limit("original control site semantic alternatives exhausted")); }
                budget.charge_metadata(2, 2, std::mem::size_of::<CpuOriginalControlDependencyDefinition>()
                    + std::mem::size_of::<CpuOriginalControlDependencyNominal>() + 2 * std::mem::size_of::<usize>())?;
                self.control_dependencies.try_reserve(1)
                    .map_err(|_| cpu_source_sites_limit("control definition reservation failed"))?;
                self.grow()?;
                let member = self.control_dependencies.len();
                let nominal = Rc::new(CpuOriginalControlDependencyNominal { owner: Rc::clone(&self.lease.identity), member });
                self.control_dependencies.push(CpuOriginalControlDependencyDefinition {
                    context: walk.context_id, site: site_key, key, nominal, issued_epoch: self.generation,
                });
                member
            }
        };
        let definition = &self.control_dependencies[member];
        let (site_entries, site_bytes) = site.copy_cost()?;
        budget.charge_metadata(site_entries.checked_add(2).ok_or_else(|| cpu_source_sites_limit("control occurrence count overflow"))?,
            site_entries.checked_add(2).ok_or_else(|| cpu_source_sites_limit("control occurrence count overflow"))?,
            site_bytes.checked_add(std::mem::size_of::<CpuOriginalControlDependencyOccurrence>())
                .and_then(|n| n.checked_add(std::mem::size_of::<CpuOriginalControlDependencyRegistration>()))
                .ok_or_else(|| cpu_source_sites_limit("control occurrence bytes overflow"))?)?;
        let reference = CpuOriginalControlDependencyRef(Rc::new(CpuOriginalControlDependencyOccurrence {
            nominal: Rc::clone(&definition.nominal), lease: Rc::clone(&self.lease),
            definition_epoch: definition.issued_epoch, published: std::cell::Cell::new(false),
        }));
        Ok(CpuOriginalControlDependencyRegistration { reference, context: Rc::clone(&walk.context),
            frontier: frontier.clone(), site: site.clone(), action: operation.action().clone(), event })
    }
    fn publish_control_dependency(
        &self, registration: CpuOriginalControlDependencyRegistration,
        receipt: &Rc<o::CpuSymbolicSourceControlEventReceipt>, budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        let reference = &registration.reference;
        self.check_lease(&reference.0.lease, budget)?;
        let definition = self.control_dependencies.get(reference.0.nominal.member)
            .ok_or_else(|| cpu_source_sites_fault("control registration lost its genuine source definition"))?;
        budget.charge_metadata(4, 0, 0)?;
        if !Rc::ptr_eq(&definition.nominal, &reference.0.nominal) || reference.0.published.get()
            || definition.issued_epoch != reference.0.definition_epoch
            || !reference.same_reference(receipt.source().registered_dependency())
            || !registration.action.same_action(receipt.action()) || registration.event != receipt.event() {
            return Err(cpu_source_sites_fault("source control publication changed its exact prepared occurrence"));
        }
        registration.context.validate_frame(receipt.source_frame(), budget)?;
        self.frontier(&registration.frontier, budget)?;
        if !registration.site.same_original(receipt.site(), budget)? {
            return Err(cpu_source_sites_fault("source control publication changed its original site"));
        }
        reference.0.published.set(true);
        Ok(())
    }
}
impl Lower<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn cpu_prepare_registered_control_dependency(
        &mut self, world: &World, actual_job: usize, frame: &o::CpuSymbolicSourceFrame,
        site: &o::CpuSymbolicSourceSite, event: o::SourceEvent,
        operation: &source_control_bindings::CpuSourceControlExecutedOperation,
        operands: &[source_control_bindings::CpuSourceControlSelectedValue],
        results: &[source_control_bindings::CpuSourceControlSelectedValue],
        post_states: &[source_control_bindings::CpuSourceControlPostState],
        span: Span,
    ) -> Result<CpuOriginalControlDependencyRegistration, Diagnostic> {
        operation.authenticates(&world.cpu, span)?;
        let walk = world.cpu_original_walk.as_ref().ok_or_else(|| error("native control has no original source frontier", span))?;
        let mut observation = source_control_bindings::CpuOriginalControlDependencyObservation {
            frame, site, operation, operands, results, post_states, types: operation.semantic_types(),
        };
        // Bind pure selected facts to the actual immutable original input
        // context in ONE namespace. Do not retain/rekey the growing full
        // control equation history as a semantic registration identity.
        let key = CpuOriginalJointBoundary::canonical_sequence_with_observation(
            &[walk.context.entry().as_ref()], &mut observation, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let job = self.jobs.get(actual_job).ok_or_else(|| error("native control has no registered actual Job", span))?;
        let registered = job.original_traversal_job.ok_or_else(|| error("native control has no finite original Job registration", span))?;
        let inventory = job.original_blocks.as_ref().ok_or_else(|| error("native control has no original typed inventory", span))?;
        walk.context.validate_inventory(inventory, &mut self.budget).map_err(|cause| cursor_error(cause, span))?;
        self.cpu_original_traversals.as_mut().ok_or_else(|| error("native control lost its original source owner", span))?
            .prepare_control_dependency(walk, registered, frame, site, event, operation, key, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))
    }
    pub(super) fn cpu_publish_registered_control_dependency(
        &mut self, registration: CpuOriginalControlDependencyRegistration,
        receipt: &Rc<o::CpuSymbolicSourceControlEventReceipt>, span: Span,
    ) -> Result<(), Diagnostic> {
        self.cpu_original_traversals.as_ref().ok_or_else(|| error("successful control lost its original source owner", span))?
            .publish_control_dependency(registration, receipt, &mut self.budget).map_err(|cause| cursor_error(cause, span))
    }
}
