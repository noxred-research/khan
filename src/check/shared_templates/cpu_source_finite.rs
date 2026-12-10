// Insert in check/shared_templates.rs, beside the original recorder.
// This is live proof storage plus a separate PURE semantic inventory. It is not
// OriginalBody, OriginalOmitted, a resources replay seal, or native authority.
// The companion integration artifact specifies all recorder field changes.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct CpuOriginalContextId(usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CpuOriginalLocalId(usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CpuOriginalPathId(usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CpuOriginalFrontierId(usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CpuOriginalTraversalId(usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CpuOriginalBackedgeId(usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CpuOriginalActiveId(usize);

// This lease is NEVER stored in a semantic row or semantic snapshot. Insertion
// changes generation, not lease validity: worlds must retain their build refs.
// Replacing/revoking the owner invalidates every old live reference together.
#[derive(Debug)]
struct CpuOriginalTraversalLease {
    current: std::cell::Cell<bool>,
    epoch: std::cell::Cell<u64>,
    identity: Rc<()>,
}
#[derive(Clone, Debug)]
pub(crate) struct CpuOriginalTraversalRef {
    lease: std::rc::Rc<CpuOriginalTraversalLease>,
    id: CpuOriginalTraversalId,
    occurrence: std::rc::Rc<CpuOriginalOccurrenceLease>,
}
#[derive(Clone, Debug)]
pub(crate) struct CpuOriginalFrontierRef {
    lease: std::rc::Rc<CpuOriginalTraversalLease>,
    id: CpuOriginalFrontierId,
    // Current authentic tuples are live custody, never semantic row contents.
    current: Rc<Vec<CpuOriginalCurrentPath>>,
}
#[derive(Clone, Debug)]
struct CpuOriginalBackedgeRef {
    lease: std::rc::Rc<CpuOriginalTraversalLease>,
    id: CpuOriginalBackedgeId,
    receipt: Rc<CpuOriginalWhileBackedgeReceipt>,
}

#[derive(Clone)]
struct CpuOriginalCurrentLocal {
    semantic: CpuOriginalLocalId,
    receipt: Rc<CpuOriginalCheckedLocal>,
    stopped_prefix: Option<Rc<CpuOriginalLiveActive>>,
    correspondence: Option<Rc<CpuOriginalCurrentMergeCorrespondence>>,
}
#[derive(Clone)]
struct CpuOriginalCurrentPath {
    semantic: CpuOriginalPathId,
    context: Rc<CpuOriginalInputContext>,
    nodes: Vec<CpuOriginalCurrentLocal>,
    active: Option<Rc<CpuOriginalLiveActive>>,
    correspondence: Option<Rc<CpuOriginalCurrentMergeCorrespondence>>,
}
impl std::fmt::Debug for CpuOriginalCurrentPath {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("CpuOriginalCurrentPath").field("semantic", &self.semantic)
            .field("length", &self.nodes.len()).field("active", &self.active.is_some()).finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CpuOriginalContextKey {
    job: usize,
    interface: std::rc::Rc<CpuOriginalJobInterface>,
    product: Vec<(usize, regions::Shape)>,
    // One ordered entry/entry graph. The original typed interface is separate
    // because alpha graph equality cannot erase original type occurrences.
    entry: CpuOriginalJointPairKey,
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum CpuOriginalDependencyKey {
    Child { role: CpuOriginalChildRole, traversal: CpuOriginalTraversalId },
    Loop { backedge: CpuOriginalBackedgeId },
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum CpuOriginalSegmentKey {
    // Ordered original helper kind/site and complete detached recipe semantics.
    // This is NOT the before/after root graph or an action/ordinal counter.
    Helpers(o::CpuAlphaCanonicalKey),
    Dependency(CpuOriginalDependencyKey),
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct CpuOriginalActiveKey {
    context: CpuOriginalContextId,
    node: CpuOriginalNodeId,
    entry: CpuOriginalJointPairKey,
    segments: Vec<CpuOriginalSegmentKey>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct CpuOriginalLocalKey {
    context: CpuOriginalContextId,
    node: CpuOriginalNodeId,
    path: CpuOriginalBlockPath,
    before_row: usize,
    after_row: usize,
    joint: CpuOriginalJointPairKey,
    // Ordered helper/dependency tuple, never independent sets of child ports.
    segments: Vec<CpuOriginalSegmentKey>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct CpuOriginalPathKey {
    context: CpuOriginalContextId,
    block: CpuOriginalBlockId,
    // Exactly one local alternative for each original node, in original order.
    // Length is at most the original block's length, including zero.
    nodes: Vec<CpuOriginalLocalId>,
    // Correlated with this exact completed-node prefix. Active alternatives
    // are NEVER merged independently from prefixes.
    active: Option<CpuOriginalActiveId>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct CpuOriginalFrontierKey {
    context: CpuOriginalContextId,
    block: CpuOriginalBlockId,
    next: usize,
    // Canonical sorted union of WHOLE correlated tuples. No Cartesian product.
    paths: Vec<CpuOriginalPathId>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct CpuOriginalTraversalKey {
    context: CpuOriginalContextId,
    block: CpuOriginalBlockId,
    path: CpuOriginalBlockPath,
    frontier: CpuOriginalFrontierId,
    joint: CpuOriginalJointPairKey,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct CpuOriginalMergeKey {
    context: CpuOriginalContextId,
    block: CpuOriginalBlockId,
    next: usize,
    left: Vec<CpuOriginalPathId>,
    right: Vec<CpuOriginalPathId>,
    // Ordered left/right/joined source AND kernel graphs in ONE namespace.
    joint: CpuOriginalJointPairKey,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct CpuOriginalBackedgeKey {
    context: CpuOriginalContextId,
    node: CpuOriginalNodeId,
    iterations: Vec<CpuOriginalIterationKey>,
    // Actual expected/returning boundary, not a claimed equality witness.
    joint: CpuOriginalJointPairKey,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct CpuOriginalIterationKey {
    condition: CpuOriginalTraversalId,
    body: CpuOriginalTraversalId,
    segments: Vec<CpuOriginalSegmentKey>,
}



struct CpuOriginalLiveContext {
    key: CpuOriginalContextKey,
    // Authentic actual occurrence. Receipts retained below also name their own
    // occurrence; equal semantic contexts may share a genuine local alternative.
    context: std::rc::Rc<CpuOriginalInputContext>,
}
enum CpuOriginalCheckedLocal {
    Actual(CpuOriginalNodeStep),
}
struct CpuOriginalLiveLocal { key: CpuOriginalLocalKey,  }
struct CpuOriginalLiveActive {
    key: CpuOriginalActiveKey,
    permit: std::rc::Rc<CpuSymbolicSourceNodePermit>,
    segments: Vec<CpuOriginalNodeSegment>,
}
struct CpuOriginalLiveCompleted {
    key: CpuOriginalTraversalKey,
}
struct CpuOriginalLiveTraversal {
    key: CpuOriginalTraversalKey,
}
struct CpuOriginalLiveMerge {
    key: CpuOriginalMergeKey,
}
struct CpuOriginalLiveBackedge {
    key: CpuOriginalBackedgeKey,
}

// Private, concrete receipt. Its only issuer below wraps the EXISTING canonical
// While returning-state check once, after all original stack/slot checks.
#[derive(Debug)]
pub(in crate::check::shared_templates) struct CpuOriginalWhileBackedgeReceipt {
    context: std::rc::Rc<CpuOriginalInputContext>,
    node: CpuOriginalNodeId,
    iterations: Vec<CpuOriginalLiveIteration>,
    expected: CpuOriginalJointBoundary,
    returned: CpuOriginalJointBoundary,
}
#[derive(Debug)]
struct CpuOriginalLiveIteration {
    condition: CpuOriginalTraversalRef,
    body: CpuOriginalTraversalRef,
    segments: Vec<CpuOriginalNodeSegment>,
}
struct CpuOriginalTraversalOccurrenceProof {
    completed: Rc<CpuOriginalCompletedBlock>,
    ordinary: Rc<CpuOriginalOrdinaryCleanupReceipt>,
}
impl std::fmt::Debug for CpuOriginalTraversalOccurrenceProof {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("CpuOriginalTraversalOccurrenceProof").field("block", &self.completed.block()).finish()
    }
}

pub(crate) struct CpuOriginalTraversalOwner {
    lease: std::rc::Rc<CpuOriginalTraversalLease>,
    generation: u64,
    case_limit: usize,
    gate: Option<crate::resources::CpuEquationReplayGate>,
    jobs: Vec<std::rc::Rc<CpuOriginalBlockInventory>>,
    contexts: Vec<CpuOriginalLiveContext>,
    locals: Vec<CpuOriginalLiveLocal>,
    active: Vec<Rc<CpuOriginalLiveActive>>,
    paths: Vec<CpuOriginalPathKey>,
    frontiers: Vec<CpuOriginalFrontierKey>,
    completed: Vec<CpuOriginalLiveCompleted>,
    traversals: Vec<CpuOriginalLiveTraversal>,
    occurrences: std::rc::Rc<std::cell::RefCell<CpuOriginalOccurrenceSlots>>,
    merges: Vec<CpuOriginalLiveMerge>,
    backedges: Vec<CpuOriginalLiveBackedge>,
    control_dependencies: Vec<CpuOriginalControlDependencyDefinition>,
    dispatches: Vec<Rc<CpuOriginalDispatchScope>>,
}
impl Drop for CpuOriginalTraversalOwner {
    fn drop(&mut self) {
        self.lease.current.set(false);
        if let Some(gate) = &self.gate { gate.revoke(); }
    }
}
fn cpu_original_charge_key(key: &o::CpuAlphaCanonicalKey, budget: &mut o::CursorBudget)
    -> Result<(), o::CursorError>
{
    budget.charge_metadata(key.comparison_work()?, 0, 0)
}
fn cpu_original_key_copy(key: &o::CpuAlphaCanonicalKey, budget: &mut o::CursorBudget)
    -> Result<o::CpuAlphaCanonicalKey, o::CursorError>
{
    let (n, bytes) = key.copy_cost()?;
    budget.charge_metadata(n, n, bytes)?;
    Ok(key.clone())
}
fn cpu_original_vec_copy<T: Clone>(values: &[T], budget: &mut o::CursorBudget)
    -> Result<Vec<T>, o::CursorError>
{
    let mut result = Vec::new();
    cpu_source_sites_reserve(&mut result, values.len(), budget)?;
    result.extend_from_slice(values);
    Ok(result)
}
impl CpuOriginalTraversalOwner {
    pub(super) fn new(case_limit: usize, budget: &mut o::CursorBudget) -> Result<Self, o::CursorError> {
        if case_limit == 0 { return Err(cpu_source_sites_limit("original traversal case limit is zero")); }
        budget.charge_metadata(3, 3, std::mem::size_of::<CpuOriginalTraversalLease>()
            + std::mem::size_of::<CpuOriginalOccurrenceSlots>() + 6 * std::mem::size_of::<usize>())?;
        Ok(Self { lease: Rc::new(CpuOriginalTraversalLease {
            current: std::cell::Cell::new(true), epoch: std::cell::Cell::new(0), identity: Rc::new(()),
        }),
            occurrences: std::rc::Rc::new(std::cell::RefCell::new(CpuOriginalOccurrenceSlots { values: Vec::new() })),
            generation: 0, case_limit, gate: None, jobs: Vec::new(), contexts: Vec::new(),
            locals: Vec::new(), active: Vec::new(), paths: Vec::new(), frontiers: Vec::new(), completed: Vec::new(), traversals: Vec::new(),
            merges: Vec::new(), backedges: Vec::new(),  
            control_dependencies: Vec::new(),  dispatches: Vec::new() })
    }
    fn grow(&mut self) -> Result<(), o::CursorError> {
        // Revoke BEFORE publishing any new key or alternative. Existing build
        // refs still resolve, but any exported immutable closure is now stale.
        if let Some(gate) = self.gate.take() { gate.revoke(); }
        self.generation = self.generation.checked_add(1)
            .ok_or_else(|| cpu_source_sites_limit("original traversal generation overflow"))?;
        self.lease.epoch.set(self.generation);
        Ok(())
    }
    fn check_lease(&self, lease: &std::rc::Rc<CpuOriginalTraversalLease>, budget: &mut o::CursorBudget)
        -> Result<(), o::CursorError>
    {
        budget.charge_metadata(1, 0, 0)?;
        if !lease.current.get() || !std::rc::Rc::ptr_eq(lease, &self.lease) {
            return Err(cpu_source_sites_fault("original traversal reference belongs to a revoked or different owner"));
        }
        Ok(())
    }
    pub(super) fn register_job(&mut self, inventory: std::rc::Rc<CpuOriginalBlockInventory>, budget: &mut o::CursorBudget)
        -> Result<usize, o::CursorError>
    {
        for (index, existing) in self.jobs.iter().enumerate() {
            budget.charge_metadata(existing.interface().comparison_work().saturating_add(inventory.interface().comparison_work()), 0, 0)?;
            if existing.interface() == inventory.interface() {
                if !std::rc::Rc::ptr_eq(existing, &inventory) {
                    return Err(cpu_source_sites_fault("one typed original Job has two block inventories"));
                }
                return Ok(index);
            }
        }
        cpu_source_sites_reserve(&mut self.jobs, 1, budget)?;
        self.grow()?;
        let id = self.jobs.len(); self.jobs.push(inventory); Ok(id)
    }
    fn context(&mut self, job: usize, actual: &std::rc::Rc<CpuOriginalInputContext>,
        budget: &mut o::CursorBudget) -> Result<CpuOriginalContextId, o::CursorError>
    {
        let inventory = self.jobs.get(job).ok_or_else(|| cpu_source_sites_fault("original context has no declared Job"))?;
        actual.validate_inventory(inventory, budget)?;
        for (index, existing) in self.contexts.iter().enumerate() {
            if existing.key.job != job { continue; }
            budget.charge_metadata(actual.product.iter().try_fold(actual.product.len(), |n, (_, shape)| n.checked_add(shape.count()))
                .ok_or_else(|| cpu_source_sites_limit("original context product comparison overflow"))?, 0, 0)?;
            cpu_original_charge_key(actual.entry.key(), budget)?;
            cpu_original_charge_key(existing.context.entry.key(), budget)?;
            if existing.key.product == actual.product && existing.context.entry.key() == actual.entry.key() {
                return Ok(CpuOriginalContextId(index));
            }
        }
        let count = self.contexts.iter().filter(|context| context.key.job == job).count();
        if count >= self.case_limit { return Err(cpu_source_sites_limit("original Job input-context alternatives exhausted")); }
        let work = actual.product.iter().try_fold(actual.product.len(), |n, (_, shape)| n.checked_add(shape.count()))
            .ok_or_else(|| cpu_source_sites_limit("original context product copy overflow"))?;
        budget.charge_metadata(work, work, work.checked_mul(256)
            .ok_or_else(|| cpu_source_sites_limit("original context product bytes overflow"))?)?;
        let product = cpu_original_vec_copy(&actual.product, budget)?;
        let entry = actual.entry.pair_key(&actual.entry, budget)?;
        let key = CpuOriginalContextKey { job, interface: std::rc::Rc::clone(inventory.interface()), product, entry };
        cpu_source_sites_reserve(&mut self.contexts, 1, budget)?;
        self.grow()?;
        let id = CpuOriginalContextId(self.contexts.len());
        self.contexts.push(CpuOriginalLiveContext { key, context: std::rc::Rc::clone(actual) }); Ok(id)
    }
    fn actual_context(&self, id: CpuOriginalContextId) -> Result<&CpuOriginalLiveContext, o::CursorError> {
        self.contexts.get(id.0).ok_or_else(|| cpu_source_sites_fault("original normalized input context is absent"))
    }
    fn context_for(&self, actual: &CpuOriginalInputContext, id: CpuOriginalContextId, budget: &mut o::CursorBudget)
        -> Result<(), o::CursorError>
    {
        let known = self.actual_context(id)?;
        budget.charge_metadata(1, 0, 0)?;
        if std::ptr::eq(actual, known.context.as_ref()) { return Ok(()); }
        actual.validate_inventory(&known.context.inventory, budget)?;
        cpu_original_charge_key(actual.entry.key(), budget)?;
        cpu_original_charge_key(known.context.entry.key(), budget)?;
        let work = actual.product.iter().try_fold(actual.product.len(), |count, (_, shape)|
            count.checked_add(shape.count())).ok_or_else(|| cpu_source_sites_limit("original context comparison work overflow"))?;
        budget.charge_metadata(work, 0, 0)?;
        if actual.product != known.key.product || actual.entry.key() != known.context.entry.key() {
            return Err(cpu_source_sites_fault("local receipt changed its complete original input context"));
        }
        Ok(())
    }
    fn path(&self, id: CpuOriginalPathId) -> Result<&CpuOriginalPathKey, o::CursorError> {
        self.paths.get(id.0).ok_or_else(|| cpu_source_sites_fault("original ordered path is absent"))
    }
    fn frontier(&self, reference: &CpuOriginalFrontierRef, budget: &mut o::CursorBudget)
        -> Result<&CpuOriginalFrontierKey, o::CursorError>
    {
        self.check_lease(&reference.lease, budget)?;
        self.frontiers.get(reference.id.0).ok_or_else(|| cpu_source_sites_fault("original correlated frontier is absent"))
    }
    fn intern_path(&mut self, key: CpuOriginalPathKey, budget: &mut o::CursorBudget)
        -> Result<CpuOriginalPathId, o::CursorError>
    {
        let context = self.actual_context(key.context)?;
        let length = context.context.inventory.original_block(key.block)?.len();
        if key.nodes.len() > length { return Err(cpu_source_sites_fault("ordered source path exceeds its original AST length")); }
        for (ordinal, node) in key.nodes.iter().enumerate() {
            let local = self.locals.get(node.0).ok_or_else(|| cpu_source_sites_fault("ordered path lost its genuine local receipt"))?;
            if local.key.context != key.context || local.key.node != context.context.inventory.node_id(key.block, ordinal)? {
                return Err(cpu_source_sites_fault("ordered source path skips, duplicates, or reorders an original node"));
            }
        }
        if let Some(active) = key.active {
            let active = self.active.get(active.0)
                .ok_or_else(|| cpu_source_sites_fault("correlated path lost its active local alternative"))?;
            if active.key.context != key.context
                || active.key.node != context.context.inventory.node_id(key.block, key.nodes.len())? {
                return Err(cpu_source_sites_fault("active original alternative changed its ordered node position"));
            }
        }
        for (index, existing) in self.paths.iter().enumerate() {
            budget.charge_metadata(existing.nodes.len().saturating_add(key.nodes.len()).saturating_add(1), 0, 0)?;
            if existing == &key { return Ok(CpuOriginalPathId(index)); }
        }
        cpu_source_sites_reserve(&mut self.paths, 1, budget)?; self.grow()?;
        let id = CpuOriginalPathId(self.paths.len()); self.paths.push(key); Ok(id)
    }
    fn intern_frontier(&mut self, mut key: CpuOriginalFrontierKey, current: Vec<CpuOriginalCurrentPath>,
        budget: &mut o::CursorBudget) -> Result<CpuOriginalFrontierRef, o::CursorError>
    {
        budget.charge_metadata(key.paths.len().checked_mul(key.paths.len().max(1))
            .ok_or_else(|| cpu_source_sites_limit("original frontier ordering work overflow"))?, 0, 0)?;
        key.paths.sort_unstable(); key.paths.dedup();
        if key.paths.is_empty() || key.paths.len() > self.case_limit
            || current.is_empty() || current.len() > self.case_limit {
            return Err(cpu_source_sites_limit("original correlated path alternatives exhausted"));
        }
        for actual in &current {
            self.context_for(&actual.context, key.context, budget)?;
            let path = self.path(actual.semantic)?;
            if path.context != key.context || path.block != key.block || path.nodes.len() != key.next
                || actual.nodes.len() != key.next || !key.paths.contains(&actual.semantic) {
                return Err(cpu_source_sites_fault("original frontier changed its current correlated ordered occurrence"));
            }
            for (expected, observed) in path.nodes.iter().zip(&actual.nodes) {
                budget.charge_metadata(1, 0, 0)?;
                if *expected != observed.semantic {
                    return Err(cpu_source_sites_fault("original frontier substituted another actual node prefix"));
                }
            }
            match (path.active, actual.active.as_ref()) {
                (Some(id), Some(active)) if self.active.get(id.0).is_some_and(|row|
                    row.key.context == active.key.context && row.key.node == active.key.node) => {
                    active.permit.require_walk_context()?.validate_frame(actual.context.native_frame()?, budget)?;
                }
                (None, None) => {},
                _ => return Err(cpu_source_sites_fault("original frontier lost its actual active occurrence")),
            }
        }
        for path in &key.paths {
            budget.charge_metadata(current.len(), 0, 0)?;
            if !current.iter().any(|actual| actual.semantic == *path) {
                return Err(cpu_source_sites_fault("semantic original path has no current genuine predecessor"));
            }
        }
        budget.charge_metadata(1, 1, std::mem::size_of::<Vec<CpuOriginalCurrentPath>>() + 2 * std::mem::size_of::<usize>())?;
        let current = Rc::new(current);
        for (index, existing) in self.frontiers.iter().enumerate() {
            budget.charge_metadata(existing.paths.len().saturating_add(key.paths.len()).saturating_add(1), 0, 0)?;
            if existing == &key {
                return Ok(CpuOriginalFrontierRef { lease: Rc::clone(&self.lease), id: CpuOriginalFrontierId(index), current });
            }
        }
        cpu_source_sites_reserve(&mut self.frontiers, 1, budget)?; self.grow()?;
        let id = CpuOriginalFrontierId(self.frontiers.len()); self.frontiers.push(key);
        Ok(CpuOriginalFrontierRef { lease: Rc::clone(&self.lease), id, current })
    }
    fn begin_block(&mut self, context: CpuOriginalContextId, actual: &Rc<CpuOriginalInputContext>,
        block: CpuOriginalBlockId, budget: &mut o::CursorBudget) -> Result<CpuOriginalFrontierRef, o::CursorError>
    {
        self.context_for(actual, context, budget)?;
        actual.inventory.original_block(block)?;
        let path = self.intern_path(CpuOriginalPathKey { context, block, nodes: Vec::new(), active: None }, budget)?;
        let mut paths = Vec::new(); cpu_source_sites_reserve(&mut paths, 1, budget)?; paths.push(path);
        let mut current = Vec::new(); cpu_source_sites_reserve(&mut current, 1, budget)?;
        current.push(CpuOriginalCurrentPath { semantic: path, context: Rc::clone(actual), nodes: Vec::new(),
            active: None, correspondence: None });
        self.intern_frontier(CpuOriginalFrontierKey { context, block, next: 0, paths }, current, budget)
    }
    fn segment_key(&self, segment: &CpuOriginalNodeSegment, budget: &mut o::CursorBudget)
        -> Result<CpuOriginalSegmentKey, o::CursorError>
    {
        Ok(match segment {
            CpuOriginalNodeSegment::Helpers(events) =>
                CpuOriginalSegmentKey::Helpers(cpu_original_key_copy(events.semantic_key(), budget)?),
            CpuOriginalNodeSegment::Child { role, traversal } => {
                self.resolve(traversal, budget)?;
                CpuOriginalSegmentKey::Dependency(CpuOriginalDependencyKey::Child { role: *role, traversal: traversal.id })
            }
            CpuOriginalNodeSegment::Loop { backedge } => {
                self.check_lease(&backedge.lease, budget)?;
                if self.backedges.get(backedge.id.0).is_none() { return Err(cpu_source_sites_fault("loop dependency lost its actual canonical receipt")); }
                CpuOriginalSegmentKey::Dependency(CpuOriginalDependencyKey::Loop { backedge: backedge.id })
            }
        })
    }
    fn same_local(left: &CpuOriginalLocalKey, right: &CpuOriginalLocalKey, budget: &mut o::CursorBudget)
        -> Result<bool, o::CursorError>
    {
        if left.context != right.context || left.node != right.node || left.before_row != right.before_row
            || left.after_row != right.after_row || left.segments.len() != right.segments.len() { return Ok(false); }
        if !left.joint.same(&right.joint, budget)? { return Ok(false); }
        for (a, b) in left.segments.iter().zip(&right.segments) {
            if let CpuOriginalSegmentKey::Helpers(key) = a { cpu_original_charge_key(key, budget)?; }
            if let CpuOriginalSegmentKey::Helpers(key) = b { cpu_original_charge_key(key, budget)?; }
            if a != b { return Ok(false); }
        }
        Ok(true)
    }
    fn append_node(&mut self, current: &CpuOriginalFrontierRef, _checked: CpuOriginalRowWitness,
        after: Rc<CpuOriginalJointBoundary>, budget: &mut o::CursorBudget)
        -> Result<CpuOriginalFrontierRef, o::CursorError>
    {
        let frontier = self.frontier(current, budget)?;
        let context = frontier.context; let block = frontier.block; let next = frontier.next;
        let node = self.actual_context(context)?.context.inventory.node_id(block, next)?;
        let (before_row, after_row, _) = self.actual_context(context)?.context.inventory.node_rows(node)?;
        let original_path = self.actual_context(context)?.context.inventory.block_path(block)?.clone();
        let previous = Rc::clone(&current.current);
        let mut paths = Vec::new(); cpu_source_sites_reserve(&mut paths, previous.len(), budget)?;
        let mut observed = Vec::new(); cpu_source_sites_reserve(&mut observed, previous.len(), budget)?;
        for actual in previous.iter() {
            let active = actual.active.as_ref()
                .ok_or_else(|| cpu_source_sites_fault("ordered completion lost its current actual node proof"))?;
            active.permit.require_walk_context()?.validate_frame(actual.context.native_frame()?, budget)?;
            if active.key.node != node {
                return Err(cpu_source_sites_fault("local alternative is not the next original ordered node"));
            }
            let joint = self.local_joint_key_with_correspondence(active.permit.require_walk_before()?, &after,
                &active.segments, actual.correspondence.as_deref(), budget)?;
            let segments = Self::copy_segment_keys(&active.key.segments, budget)?;
            let key = CpuOriginalLocalKey { context, node, path: original_path.clone(), before_row, after_row, joint, segments };
            let _retained = Self::copy_segments(&active.segments, budget)?;
            budget.charge_metadata(1, 1, std::mem::size_of::<CpuOriginalCheckedLocal>() + 2 * std::mem::size_of::<usize>())?;
            let receipt = Rc::new(CpuOriginalCheckedLocal::Actual(CpuOriginalNodeStep {
                permit: Rc::clone(&active.permit),   
            }));
            let mut found = None;
            for (index, existing) in self.locals.iter().enumerate() {
                if Self::same_local(&existing.key, &key, budget)? { found = Some(CpuOriginalLocalId(index)); break; }
            }
            let local = if let Some(id) = found { id } else {
                let alternatives = self.locals.iter().filter(|row| row.key.context == context && row.key.node == node).count();
                if alternatives >= self.case_limit { return Err(cpu_source_sites_limit("original local receipt alternatives exhausted")); }
                cpu_source_sites_reserve(&mut self.locals, 1, budget)?; self.grow()?;
                let id = CpuOriginalLocalId(self.locals.len());
                self.locals.push(CpuOriginalLiveLocal { key,  }); id
            };
            let mut nodes = cpu_original_vec_copy(&self.path(actual.semantic)?.nodes, budget)?;
            cpu_source_sites_reserve(&mut nodes, 1, budget)?; nodes.push(local);
            let semantic = self.intern_path(CpuOriginalPathKey { context, block, nodes, active: None }, budget)?;
            paths.push(semantic);
            let mut nodes = cpu_original_vec_copy(&actual.nodes, budget)?;
            cpu_source_sites_reserve(&mut nodes, 1, budget)?;
            nodes.push(CpuOriginalCurrentLocal { semantic: local, receipt, stopped_prefix: None,
                correspondence: actual.correspondence.as_ref().map(Rc::clone) });
            observed.push(CpuOriginalCurrentPath { semantic, context: Rc::clone(&actual.context),
                nodes, active: None, correspondence: None });
        }
        let next = next.checked_add(1).ok_or_else(|| cpu_source_sites_limit("original node ordinal overflow"))?;
        self.intern_frontier(CpuOriginalFrontierKey { context, block, next, paths }, observed, budget)
    }
    fn complete_block(&mut self, frontier: &CpuOriginalFrontierRef,
        ordinary: Rc<CpuOriginalOrdinaryCleanupReceipt>, budget: &mut o::CursorBudget)
        -> Result<CpuOriginalTraversalRef, o::CursorError>
    {
        let completed = Rc::clone(ordinary.completed());
        let frontier_key = self.frontier(frontier, budget)?;
        let context = frontier_key.context; let block = frontier_key.block;
        self.context_for(completed.context().as_ref(), context, budget)?;
        let inventory = &self.actual_context(context)?.context.inventory;
        if completed.block() != block || frontier_key.next != inventory.original_block(block)?.len()
            || completed.frontier.id != frontier.id || !Rc::ptr_eq(&completed.frontier.current, &frontier.current) {
            return Err(cpu_source_sites_fault("traversal completion lacks its actual complete ordered original block"));
        }
        for path in &frontier_key.paths {
            if self.path(*path)?.active.is_some() {
                return Err(cpu_source_sites_fault("completed original block still has an active node alternative"));
            }
        }
        for actual in frontier.current.iter() { actual.context.validate_frame(completed.context().native_frame()?, budget)?; }
        ordinary.walk().authorize_completed_block(&completed, budget)?;
        let joint = CpuOriginalJointBoundary::canonical_sequence_with_graphs(
            &[&completed.open.before, &completed.boundary, ordinary.after()], &[ordinary.semantic_graph()], budget)?;
        let key = CpuOriginalTraversalKey { context, block, path: inventory.block_path(block)?.clone(),
            frontier: frontier.id, joint };
        budget.charge_metadata(1, 1, std::mem::size_of::<CpuOriginalTraversalOccurrenceProof>() + 2 * std::mem::size_of::<usize>())?;
        let proof = Rc::new(CpuOriginalTraversalOccurrenceProof { completed, ordinary });
        for (index, existing) in self.traversals.iter().enumerate() {
            if existing.key.context == context && existing.key.block == block && existing.key.frontier == frontier.id
                && existing.key.joint.same(&key.joint, budget)? {
                return self.retain_occurrence(CpuOriginalTraversalId(index), proof, budget);
            }
        }
        let count = self.traversals.iter().filter(|row| row.key.context == context && row.key.block == block).count();
        if count >= self.case_limit { return Err(cpu_source_sites_limit("original completed traversal alternatives exhausted")); }
        cpu_source_sites_reserve(&mut self.traversals, 1, budget)?; self.grow()?;
        let id = CpuOriginalTraversalId(self.traversals.len());
        self.traversals.push(CpuOriginalLiveTraversal { key,  });
        self.retain_occurrence(id, proof, budget)
    }
    fn resolve(&self, reference: &CpuOriginalTraversalRef, budget: &mut o::CursorBudget)
        -> Result<std::rc::Rc<CpuOriginalCompletedBlock>, o::CursorError>
    {
        Ok(Rc::clone(&self.resolve_proof(reference, budget)?.completed))
    }
    fn resolve_proof(&self, reference: &CpuOriginalTraversalRef, budget: &mut o::CursorBudget)
        -> Result<Rc<CpuOriginalTraversalOccurrenceProof>, o::CursorError>
    {
        self.check_lease(&reference.lease, budget)?;
        if reference.occurrence.owner.upgrade().is_none() {
            return Err(cpu_source_sites_fault("finite child occurrence outlived its actual source owner"));
        }
        let slots = self.occurrences.borrow();
        let actual = slots.values.get(reference.occurrence.slot).and_then(Option::as_ref)
            .ok_or_else(|| cpu_source_sites_fault("finite child reference has no live original occurrence"))?;
        if actual.semantic != reference.id || !std::rc::Weak::ptr_eq(&reference.occurrence.owner,
            &Rc::downgrade(&self.occurrences)) {
            return Err(cpu_source_sites_fault("finite child reference changed its original occurrence owner"));
        }
        Ok(Rc::clone(&actual.proof))
    }
    #[allow(clippy::too_many_arguments)]
    fn merge(&mut self, left: &CpuOriginalFrontierRef, right: &CpuOriginalFrontierRef,
        before_left: &CpuOriginalJointBoundary, before_right: &CpuOriginalJointBoundary,
        joined: &CpuOriginalJointBoundary, receipt: o::CpuOriginalWalkMergeReceipt,
        selected: Option<Rc<CpuSymbolicSourceNodePermit>>, budget: &mut o::CursorBudget) -> Result<CpuOriginalFrontierRef, o::CursorError>
    {
        let a = self.frontier(left, budget)?; let b = self.frontier(right, budget)?;
        if a.context != b.context || a.block != b.block || a.next != b.next {
            return Err(cpu_source_sites_fault("normalization combines different original contexts, paths, or node positions"));
        }
        let context = a.context; let block = a.block; let next = a.next;
        let original = self.actual_context(context)?.context.program();
        if receipt.frame().source_program() != original
            || receipt.frame().declaration() != self.actual_context(context)?.key.interface.declaration() {
            return Err(cpu_source_sites_fault("normalization receipt has another original typed invocation"));
        }
        receipt.validate_original_cuts(receipt.frame(), before_left.immutable_roots(), before_right.immutable_roots(),
            joined.immutable_roots(), budget)?;
        budget.charge_metadata(1, 1, std::mem::size_of::<o::CpuOriginalWalkMergeReceipt>() + 2 * std::mem::size_of::<usize>())?;
        let receipt = Rc::new(receipt);
        let correspondence = match selected {
            Some(selected) => Some(self.current_merge_correspondence(left, right, selected,
                Rc::clone(&receipt), before_left, before_right, joined, budget)?),
            None => None,
        };
        let left_paths = cpu_original_vec_copy(&a.paths, budget)?;
        let right_paths = cpu_original_vec_copy(&b.paths, budget)?;
        let joint = CpuOriginalJointBoundary::canonical_sequence_key(&[before_left, before_right, joined], budget)?;
        let key = CpuOriginalMergeKey { context, block, next, left: left_paths, right: right_paths, joint };
        let mut found = false;
        for existing in &self.merges {
            budget.charge_metadata(existing.key.left.len().saturating_add(existing.key.right.len())
                .saturating_add(key.left.len()).saturating_add(key.right.len()), 0, 0)?;
            if existing.key.context == context && existing.key.block == block && existing.key.next == next
                && existing.key.left == key.left && existing.key.right == key.right
                && existing.key.joint.same(&key.joint, budget)? { found = true; break; }
        }
        let mut paths = cpu_original_vec_copy(&key.left, budget)?;
        let mut observed = Vec::new();
        for actual in left.current.iter().chain(right.current.iter()) {
            actual.context.validate_frame(receipt.frame(), budget)?;
            self.push_current_path(&mut observed, actual, budget)?;
        }
        for actual in &mut observed {
            if actual.active.is_some() { actual.correspondence = correspondence.as_ref().map(Rc::clone); }
        }
        cpu_source_sites_reserve(&mut paths, key.right.len(), budget)?; paths.extend_from_slice(&key.right);
        // Crucial: a new merge NEVER points to an earlier merge node. It stores
        // flat correlated tuple IDs and one genuine canonical reduction. Repeating
        // the same normalization cannot retain a chain of obsolete prefixes.
        if !found {
            cpu_source_sites_reserve(&mut self.merges, 1, budget)?; self.grow()?;
            self.merges.push(CpuOriginalLiveMerge { key,  });
        }
        self.intern_frontier(CpuOriginalFrontierKey { context, block, next, paths }, observed, budget)
    }
    fn backedge(&mut self, receipt: CpuOriginalWhileBackedgeReceipt, budget: &mut o::CursorBudget)
        -> Result<CpuOriginalBackedgeRef, o::CursorError>
    {
        let first = receipt.iterations.first()
            .ok_or_else(|| cpu_source_sites_fault("canonical backedge has no actual correlated original iteration"))?;
        self.resolve(&first.body, budget)?;
        let context = self.traversals[first.body.id.0].key.context;
        self.context_for(&receipt.context, context, budget)?;
        let mut iterations = Vec::new(); cpu_source_sites_reserve(&mut iterations, receipt.iterations.len(), budget)?;
        let mut graphs = Vec::new();
        for iteration in &receipt.iterations {
            let condition = self.resolve_for_frame(&iteration.condition, receipt.context.native_frame()?, budget)?;
            let body = self.resolve_for_frame(&iteration.body, receipt.context.native_frame()?, budget)?;
            if condition.block() != receipt.context.inventory.child(receipt.node, CpuOriginalChildRole::WhileCondition)?
                || body.block() != receipt.context.inventory.child(receipt.node, CpuOriginalChildRole::WhileBody)?
                || self.traversals[iteration.condition.id.0].key.context != context
                || self.traversals[iteration.body.id.0].key.context != context {
                return Err(cpu_source_sites_fault("canonical backedge changed its correlated original condition/body context"));
            }
            let mut segments = Vec::new(); cpu_source_sites_reserve(&mut segments, iteration.segments.len(), budget)?;
            for segment in &iteration.segments {
                if matches!(segment, CpuOriginalNodeSegment::Loop { .. }) {
                    return Err(cpu_source_sites_fault("local iteration retained an earlier backedge history"));
                }
                if let CpuOriginalNodeSegment::Helpers(events) = segment {
                    cpu_source_sites_reserve(&mut graphs, 1, budget)?; graphs.push(events.semantic_graph());
                }
                segments.push(self.segment_key(segment, budget)?);
            }
            iterations.push(CpuOriginalIterationKey { condition: iteration.condition.id, body: iteration.body.id, segments });
        }
        let joint = CpuOriginalJointBoundary::canonical_sequence_with_graphs(
            &[&receipt.expected, &receipt.returned], &graphs, budget)?;
        let key = CpuOriginalBackedgeKey { context, node: receipt.node, iterations, joint };
        budget.charge_metadata(1, 1, std::mem::size_of::<CpuOriginalWhileBackedgeReceipt>() + 2 * std::mem::size_of::<usize>())?;
        let receipt = Rc::new(receipt);
        for (index, existing) in self.backedges.iter().enumerate() {
            if Self::same_backedge(&existing.key, &key, budget)? {
                return Ok(CpuOriginalBackedgeRef { lease: Rc::clone(&self.lease), id: CpuOriginalBackedgeId(index), receipt });
            }
        }
        let count = self.backedges.iter().filter(|row| row.key.context == context && row.key.node == key.node).count();
        if count >= self.case_limit { return Err(cpu_source_sites_limit("original loop alternatives exhausted")); }
        cpu_source_sites_reserve(&mut self.backedges, 1, budget)?; self.grow()?;
        let id = CpuOriginalBackedgeId(self.backedges.len());
        self.backedges.push(CpuOriginalLiveBackedge { key,  });
        Ok(CpuOriginalBackedgeRef { lease: Rc::clone(&self.lease), id, receipt })
    }
}

impl CpuOriginalWorldWalk {
    // worldpath is the actual world's current lexical frontier, not a covered
    // node set or a new caller-supplied row identity.
    fn completed_child_ref(&self, node: CpuOriginalNodeId, role: CpuOriginalChildRole,
        worldpath: &CpuOriginalFrontierRef, owner: &CpuOriginalTraversalOwner, budget: &mut o::CursorBudget)
        -> Result<CpuOriginalTraversalRef, o::CursorError>
    {
        let top = self.top()?;
        owner.frontier(worldpath, budget)?;
        if top.frontier.id != worldpath.id || !std::rc::Rc::ptr_eq(&top.frontier.lease, &worldpath.lease) {
            return Err(cpu_source_sites_fault("lexical child lookup changed its actual world path"));
        }
        let active = top.active.as_ref().ok_or_else(|| cpu_source_sites_fault("lexical child lookup has no original parent node"))?;
        if active.permit.node != node { return Err(cpu_source_sites_fault("lexical child lookup changed its original parent node")); }
        let block = self.context.inventory.child(node, role)?;
        let traversal = active.children.iter().find_map(|(actual, traversal)|
            (*actual == role).then_some(traversal))
            .ok_or_else(|| cpu_source_sites_fault("actual parent occurrence has no completed child for this exact role"))?;
        let completed = owner.resolve_for_frame(traversal, self.context.native_frame()?, budget)?;
        if completed.block() != block || !completed.context().native_frame()?.same_original_invocation(self.context.native_frame()?)
            || !completed.open.parent.as_ref().is_some_and(|parent| std::rc::Rc::ptr_eq(parent, &active.permit)) {
            return Err(cpu_source_sites_fault("lexical child site belongs to another actual original occurrence"));
        }
        Ok(traversal.clone())
    }
}

impl Lower<'_> {
    // Replace while_loop's whole existing stack/slot/returning predicate with
    // this helper. It calls compare_returning_state EXACTLY ONCE, unchanged.
    pub(super) fn cpu_original_check_while_backedge(&mut self, expected: &World, body: &World, span: Span)
        -> Result<Option<CpuOriginalWhileBackedgeReceipt>, Diagnostic>
    {
        if body.stack.len() != expected.stack.len()
            || !body.stack.iter().zip(&expected.stack).all(|(left, right)| Self::same_slots(left, right))
            || !body.locals.keys().eq(expected.locals.keys())
            || !body.locals.values().zip(expected.locals.values()).all(|(left, right)| Self::same_slots(left, right))
            || body.inputs.len() != expected.inputs.len()
            || !body.inputs.iter().zip(&expected.inputs).all(|(left, right)| Self::same_slots(left, right))
            || !expected.cursor.actual(span)?.compare_returning_state(body.cursor.actual(span)?, &mut self.budget).map_err(|cause| cursor_error(cause, span))? {
            return Err(Diagnostic::new("O200", "symbolic ownership state disagrees at backedge", span));
        }
        if !self.source.profile.is_cpu() { return Ok(None); }
        let walk = body.cpu_original_walk.as_ref().ok_or_else(|| error("canonical While backedge lacks its actual original traversal", span))?;
        let permit = walk.current_permit().map_err(|cause| cursor_error(cause, span))?;
        if !matches!(&walk.context.inventory.original_node(permit.node).map_err(|cause| cursor_error(cause, span))?.kind,
            NodeKind::While { .. }) { return Err(error("canonical backedge is not the actual original While", span)); }
        let owner = self.cpu_original_traversals.as_ref().ok_or_else(|| error("canonical While backedge lost its live traversal owner", span))?;
        let frontier = &walk.top().map_err(|cause| cursor_error(cause, span))?.frontier;
        let iterations = owner.capture_iterations(frontier, permit.node, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let context = std::rc::Rc::clone(&walk.context); let node = permit.node;
        let expected = self.cpu_original_joint_boundary(expected, span)?;
        let returned = self.cpu_original_joint_boundary(body, span)?;
        Ok(Some(CpuOriginalWhileBackedgeReceipt { context, node, iterations, expected, returned }))
    }
}

// Insert beside cpu-original-finite-traversal.rs in check/shared_templates.rs.
// All active tuples are arena entries. Worlds carry one frontier handle, an
// actual helper mark, and the current permit, never recursive prefix trees.

impl CpuOriginalNodeSegment {
    fn copy_cost(&self) -> Result<(usize, usize), o::CursorError> {
        match self {
            Self::Helpers(events) => events.copy_cost(),
            Self::Child { .. } | Self::Loop { .. } =>
                Ok((1, std::mem::size_of::<Self>())),
        }
    }
}
impl CpuOriginalTraversalOwner {
    fn copy_segment_keys(keys: &[CpuOriginalSegmentKey], budget: &mut o::CursorBudget)
        -> Result<Vec<CpuOriginalSegmentKey>, o::CursorError>
    {
        let mut copied = Vec::new(); cpu_source_sites_reserve(&mut copied, keys.len(), budget)?;
        for key in keys {
            copied.push(match key {
                CpuOriginalSegmentKey::Helpers(key) => CpuOriginalSegmentKey::Helpers(cpu_original_key_copy(key, budget)?),
                CpuOriginalSegmentKey::Dependency(key) => CpuOriginalSegmentKey::Dependency(key.clone()),
            });
        }
        Ok(copied)
    }
    fn copy_segments(values: &[CpuOriginalNodeSegment], budget: &mut o::CursorBudget)
        -> Result<Vec<CpuOriginalNodeSegment>, o::CursorError>
    {
        let mut copied = Vec::new(); cpu_source_sites_reserve(&mut copied, values.len(), budget)?;
        for value in values {
            let (n, bytes) = value.copy_cost()?; budget.charge_metadata(n, n, bytes)?;
            copied.push(value.clone());
        }
        Ok(copied)
    }
    fn intern_active(&mut self, value: Rc<CpuOriginalLiveActive>, budget: &mut o::CursorBudget)
        -> Result<CpuOriginalActiveId, o::CursorError>
    {
        for (index, existing) in self.active.iter().enumerate() {
            if existing.key.context != value.key.context || existing.key.node != value.key.node
                || existing.key.segments.len() != value.key.segments.len() { continue; }
            if !existing.key.entry.same(&value.key.entry, budget)? { continue; }
            let mut equal = true;
            for (a, b) in existing.key.segments.iter().zip(&value.key.segments) {
                if let CpuOriginalSegmentKey::Helpers(key) = a { cpu_original_charge_key(key, budget)?; }
                if let CpuOriginalSegmentKey::Helpers(key) = b { cpu_original_charge_key(key, budget)?; }
                if a != b { equal = false; break; }
            }
            if equal { return Ok(CpuOriginalActiveId(index)); }
        }
        // All historical partial tuples count against CursorBudget. The
        // frontier case limit bounds concurrent correlated alternatives; no
        // per-node cap truncates a long but finite original helper sequence.
        cpu_source_sites_reserve(&mut self.active, 1, budget)?; self.grow()?;
        let id = CpuOriginalActiveId(self.active.len()); self.active.push(value); Ok(id)
    }
    fn begin_node(&mut self, current: &CpuOriginalFrontierRef,
        permit: Rc<CpuSymbolicSourceNodePermit>, budget: &mut o::CursorBudget)
        -> Result<CpuOriginalFrontierRef, o::CursorError>
    {
        let frontier = self.frontier(current, budget)?;
        let context = frontier.context; let block = frontier.block; let next = frontier.next;
        self.context_for(permit.require_walk_context()?, context, budget)?;
        if permit.node != self.actual_context(context)?.context.inventory.node_id(block, next)? {
            return Err(cpu_source_sites_fault("active source node is not the next original ordered node"));
        }
        let previous = Rc::clone(&current.current);
        let entry = permit.require_walk_context()?.entry.pair_key(permit.require_walk_before()?, budget)?;
        budget.charge_metadata(1, 1, std::mem::size_of::<CpuOriginalLiveActive>() + 2 * std::mem::size_of::<usize>())?;
        let actual_active = Rc::new(CpuOriginalLiveActive {
            key: CpuOriginalActiveKey { context, node: permit.node, entry, segments: Vec::new() },
            permit, segments: Vec::new(),
        });
        let active = self.intern_active(Rc::clone(&actual_active), budget)?;
        let mut paths = Vec::new(); cpu_source_sites_reserve(&mut paths, previous.len(), budget)?;
        let mut observed = Vec::new(); cpu_source_sites_reserve(&mut observed, previous.len(), budget)?;
        for actual in previous.iter() {
            actual.context.validate_frame(actual_active.permit.frame(), budget)?;
            if actual.active.is_some() { return Err(cpu_source_sites_fault("original current path already has an active node")); }
            let nodes = cpu_original_vec_copy(&self.path(actual.semantic)?.nodes, budget)?;
            let semantic = self.intern_path(CpuOriginalPathKey { context, block, nodes, active: Some(active) }, budget)?;
            paths.push(semantic);
            observed.push(CpuOriginalCurrentPath { semantic, context: Rc::clone(&actual.context),
                nodes: cpu_original_vec_copy(&actual.nodes, budget)?, active: Some(Rc::clone(&actual_active)), correspondence: None });
        }
        self.intern_frontier(CpuOriginalFrontierKey { context, block, next, paths }, observed, budget)
    }
    fn append_segment(&mut self, current: &CpuOriginalFrontierRef, segment: CpuOriginalNodeSegment,
        budget: &mut o::CursorBudget) -> Result<CpuOriginalFrontierRef, o::CursorError>
    {
        let frontier = self.frontier(current, budget)?;
        let context = frontier.context; let block = frontier.block; let next = frontier.next;
        let previous = Rc::clone(&current.current);
        let key = self.segment_key(&segment, budget)?;
        let mut paths = Vec::new(); cpu_source_sites_reserve(&mut paths, previous.len(), budget)?;
        let mut observed = Vec::new(); cpu_source_sites_reserve(&mut observed, previous.len(), budget)?;
        for actual in previous.iter() {
            let active = actual.active.as_ref()
                .ok_or_else(|| cpu_source_sites_fault("source segment is outside its current actual original node"))?;
            active.permit.require_walk_context()?.validate_frame(actual.context.native_frame()?, budget)?;
            let mut segments = Self::copy_segments(&active.segments, budget)?;
            let mut keys = Self::copy_segment_keys(&active.key.segments, budget)?;
            let mut replace_loop = None;
            match &segment {
                CpuOriginalNodeSegment::Child { role, traversal } => {
                    self.resolve_for_frame(traversal, actual.context.native_frame()?, budget)?;
                    if matches!(role, CpuOriginalChildRole::WhileCondition | CpuOriginalChildRole::WhileBody) {
                        let mut index = 0usize;
                        while index < segments.len() {
                            if matches!(&segments[index], CpuOriginalNodeSegment::Child { role: old, .. } if old == role) {
                                segments.remove(index); keys.remove(index);
                            } else { index += 1; }
                        }
                    }
                }
                CpuOriginalNodeSegment::Loop { backedge } => {
                    actual.context.validate_frame(backedge.receipt.context.native_frame()?, budget)?;
                    replace_loop = keys.iter().position(|existing| existing == &key);
                }
                CpuOriginalNodeSegment::Helpers(events) => actual.context.validate_frame(events.frame(), budget)?,
            }
            let (n, bytes) = segment.copy_cost()?; budget.charge_metadata(n, n, bytes)?;
            if let Some(index) = replace_loop {
                // Keep the finite semantic edge but use THIS checked iteration's
                // actual identities, not the first canonical representative.
                segments[index] = segment.clone();
            } else {
                cpu_source_sites_reserve(&mut segments, 1, budget)?; segments.push(segment.clone());
                cpu_source_sites_reserve(&mut keys, 1, budget)?;
                keys.push(match &key {
                    CpuOriginalSegmentKey::Helpers(key) => CpuOriginalSegmentKey::Helpers(cpu_original_key_copy(key, budget)?),
                    CpuOriginalSegmentKey::Dependency(key) => CpuOriginalSegmentKey::Dependency(key.clone()),
                });
            }
            let entry = self.local_joint_key_with_correspondence(&actual.context.entry, active.permit.require_walk_before()?,
                &segments, actual.correspondence.as_deref(), budget)?;
            budget.charge_metadata(1, 1, std::mem::size_of::<CpuOriginalLiveActive>() + 2 * std::mem::size_of::<usize>())?;
            let actual_active = Rc::new(CpuOriginalLiveActive {
                key: CpuOriginalActiveKey { context, node: active.key.node, entry, segments: keys },
                permit: Rc::clone(&active.permit), segments,
            });
            let id = self.intern_active(Rc::clone(&actual_active), budget)?;
            let nodes = cpu_original_vec_copy(&self.path(actual.semantic)?.nodes, budget)?;
            let semantic = self.intern_path(CpuOriginalPathKey { context, block, nodes, active: Some(id) }, budget)?;
            paths.push(semantic);
            observed.push(CpuOriginalCurrentPath { semantic, context: Rc::clone(&actual.context),
                nodes: cpu_original_vec_copy(&actual.nodes, budget)?, active: Some(actual_active),
                correspondence: actual.correspondence.as_ref().map(Rc::clone) });
        }
        self.intern_frontier(CpuOriginalFrontierKey { context, block, next, paths }, observed, budget)
    }
    fn reset_loop_iteration(&mut self, current: &CpuOriginalFrontierRef, budget: &mut o::CursorBudget)
        -> Result<CpuOriginalFrontierRef, o::CursorError>
    {
        let frontier = self.frontier(current, budget)?;
        let context = frontier.context; let block = frontier.block; let next = frontier.next;
        let previous = Rc::clone(&current.current);
        let mut paths = Vec::new(); cpu_source_sites_reserve(&mut paths, previous.len(), budget)?;
        let mut observed = Vec::new(); cpu_source_sites_reserve(&mut observed, previous.len(), budget)?;
        for actual in previous.iter() {
            let active = actual.active.as_ref().ok_or_else(|| cpu_source_sites_fault("While iteration lost its current actual node"))?;
            actual.context.validate_frame(active.permit.frame(), budget)?;
            if !matches!(&active.permit.original_node()?.kind, NodeKind::While { .. }) {
                return Err(cpu_source_sites_fault("loop normalization is not inside its actual original While"));
            }
            let mut keys = Vec::new(); let mut segments = Vec::new();
            for (key, segment) in active.key.segments.iter().zip(&active.segments) {
                if matches!(segment, CpuOriginalNodeSegment::Loop { .. }) {
                    cpu_source_sites_reserve(&mut keys, 1, budget)?; keys.push(key.clone());
                    cpu_source_sites_reserve(&mut segments, 1, budget)?; segments.push(segment.clone());
                }
            }
            let entry = self.local_joint_key_with_correspondence(&actual.context.entry, active.permit.require_walk_before()?,
                &segments, actual.correspondence.as_deref(), budget)?;
            budget.charge_metadata(1, 1, std::mem::size_of::<CpuOriginalLiveActive>() + 2 * std::mem::size_of::<usize>())?;
            let actual_active = Rc::new(CpuOriginalLiveActive {
                key: CpuOriginalActiveKey { context, node: active.key.node, entry, segments: keys },
                permit: Rc::clone(&active.permit), segments,
            });
            let id = self.intern_active(Rc::clone(&actual_active), budget)?;
            let nodes = cpu_original_vec_copy(&self.path(actual.semantic)?.nodes, budget)?;
            let semantic = self.intern_path(CpuOriginalPathKey { context, block, nodes, active: Some(id) }, budget)?;
            paths.push(semantic);
            observed.push(CpuOriginalCurrentPath { semantic, context: Rc::clone(&actual.context),
                nodes: cpu_original_vec_copy(&actual.nodes, budget)?, active: Some(actual_active),
                correspondence: actual.correspondence.as_ref().map(Rc::clone) });
        }
        self.intern_frontier(CpuOriginalFrontierKey { context, block, next, paths }, observed, budget)
    }
}

// Insert beside the finite traversal arena in check/shared_templates.rs.
// This produces an honest immutable inventory, NOT a closed source certificate.
// Generation and gate live in this separate envelope, never semantic rows.

impl CpuOriginalTraversalOwner {
    // Called by complete_walk immediately AFTER the actual last original node,
    // and BEFORE cleanup_scope/restore_locals/any lexical wrapper can fail.
    fn collect_completed(&mut self, completed: &std::rc::Rc<CpuOriginalCompletedBlock>,
        budget: &mut o::CursorBudget) -> Result<(), o::CursorError>
    {
        let frontier = self.frontier(&completed.frontier, budget)?;
        let context = frontier.context; let block = frontier.block;
        self.context_for(completed.context(), context, budget)?;
        let inventory = &self.actual_context(context)?.context.inventory;
        if completed.block() != block || frontier.next != inventory.original_block(block)?.len() {
            return Err(cpu_source_sites_fault("body candidate is not its actual completed ordered original block"));
        }
        for path in &frontier.paths {
            if self.path(*path)?.active.is_some() {
                return Err(cpu_source_sites_fault("body candidate still has an unfinished original node"));
            }
        }
        completed.events().validate_complete_semantic_range(budget)?;
        let key = CpuOriginalTraversalKey { context, block, path: inventory.block_path(block)?.clone(),
            frontier: completed.frontier.id, joint: completed.open.before.pair_key(&completed.boundary, budget)? };
        for old in &self.completed {
            if old.key.context == context && old.key.block == block && old.key.frontier == key.frontier
                && old.key.joint.same(&key.joint, budget)? { return Ok(()); }
        }
        cpu_source_sites_reserve(&mut self.completed, 1, budget)?; self.grow()?;
        self.completed.push(CpuOriginalLiveCompleted { key,  });
        Ok(())
    }
}


// Insert beside the finite traversal arena in check/shared_templates.rs.
impl CpuOriginalTraversalOwner {
    fn local_joint_key_with_correspondence(&self, before: &CpuOriginalJointBoundary, after: &CpuOriginalJointBoundary,
        segments: &[CpuOriginalNodeSegment], correspondence: Option<&CpuOriginalCurrentMergeCorrespondence>,
        budget: &mut o::CursorBudget) -> Result<CpuOriginalJointPairKey, o::CursorError>
    {
        // Hold current occurrence proofs while borrowing their immutable cuts.
        // Looking through semantic traversal IDs here would substitute aliases
        // from another invocation with the same normalized key.
        let mut children = Vec::new();
        for segment in segments {
            match segment {
                CpuOriginalNodeSegment::Child { traversal, .. } => {
                    cpu_source_sites_reserve(&mut children, 1, budget)?;
                    children.push(self.resolve_proof(traversal, budget)?);
                }
                CpuOriginalNodeSegment::Loop { backedge } => {
                    self.check_lease(&backedge.lease, budget)?;
                    for iteration in &backedge.receipt.iterations {
                        for step in &iteration.segments {
                            if let CpuOriginalNodeSegment::Child { traversal, .. } = step {
                                cpu_source_sites_reserve(&mut children, 1, budget)?;
                                children.push(self.resolve_proof(traversal, budget)?);
                            }
                        }
                    }
                }
                _ => {},
            }
        }
        let mut boundaries = Vec::new(); cpu_source_sites_reserve(&mut boundaries, 2, budget)?;
        boundaries.push(before); boundaries.push(after);
        let mut graphs = Vec::new(); let mut child_index = 0usize;
        for segment in segments {
            match segment {
                CpuOriginalNodeSegment::Helpers(events) => {
                    cpu_source_sites_reserve(&mut graphs, 1, budget)?; graphs.push(events.semantic_graph());
                }
                CpuOriginalNodeSegment::Child { .. } => {
                    Self::append_child_cuts(&children[child_index], &mut boundaries, &mut graphs, budget)?;
                    child_index += 1;
                }
                CpuOriginalNodeSegment::Loop { backedge } => {
                    self.check_lease(&backedge.lease, budget)?;
                    if self.backedges.get(backedge.id.0).is_none() { return Err(cpu_source_sites_fault("node lost its canonical While dependency")); }
                    let actual = &backedge.receipt;
                    cpu_source_sites_reserve(&mut boundaries, 2, budget)?;
                    boundaries.push(&actual.expected); boundaries.push(&actual.returned);
                    for iteration in &actual.iterations {
                        for step in &iteration.segments {
                            match step {
                                CpuOriginalNodeSegment::Helpers(events) => {
                                    cpu_source_sites_reserve(&mut graphs, 1, budget)?; graphs.push(events.semantic_graph());
                                }
                                CpuOriginalNodeSegment::Child { .. } => {
                                    Self::append_child_cuts(&children[child_index], &mut boundaries, &mut graphs, budget)?;
                                    child_index += 1;
                                }
                                CpuOriginalNodeSegment::Loop { .. } =>
                                    return Err(cpu_source_sites_fault("checked local iteration retained earlier backedge history")),
                            }
                        }
                    }
                }
            }
        }
        if let Some(correspondence) = correspondence {
            self.check_lease(&correspondence.lease, budget)?;
            cpu_source_sites_reserve(&mut graphs, 1, budget)?; graphs.push(&correspondence.graph);
        }
        CpuOriginalJointBoundary::canonical_sequence_with_graphs(&boundaries, &graphs, budget)
    }
    fn append_child_cuts<'a>(child: &'a CpuOriginalTraversalOccurrenceProof,
        boundaries: &mut Vec<&'a CpuOriginalJointBoundary>, graphs: &mut Vec<&'a o::CpuAlphaGraph>,
        budget: &mut o::CursorBudget) -> Result<(), o::CursorError>
    {
        cpu_source_sites_reserve(boundaries, 3, budget)?;
        boundaries.push(child.completed.open.before.as_ref());
        boundaries.push(child.completed.boundary.as_ref()); boundaries.push(child.ordinary.after().as_ref());
        cpu_source_sites_reserve(graphs, 1, budget)?;
        // Original body semantics are the finite ordered child frontier DAG.
        // Flattening its entire walk here would retain loop recheck histories.
        graphs.push(child.ordinary.semantic_graph()); Ok(())
    }
    fn capture_iterations(&self, current: &CpuOriginalFrontierRef, node: CpuOriginalNodeId,
        budget: &mut o::CursorBudget) -> Result<Vec<CpuOriginalLiveIteration>, o::CursorError>
    {
        self.frontier(current, budget)?;
        let mut result = Vec::new(); cpu_source_sites_reserve(&mut result, current.current.len(), budget)?;
        for actual in current.current.iter() {
            let active = actual.active.as_ref().ok_or_else(|| cpu_source_sites_fault("While path lost its current actual iteration"))?;
            actual.context.validate_frame(active.permit.frame(), budget)?;
            if active.key.node != node { return Err(cpu_source_sites_fault("While iteration changed its original parent node")); }
            let mut condition = None; let mut body = None; let mut segments = Vec::new();
            let count = active.segments.iter().filter(|segment| !matches!(segment, CpuOriginalNodeSegment::Loop { .. })).count();
            cpu_source_sites_reserve(&mut segments, count, budget)?;
            for segment in &active.segments {
                match segment {
                    CpuOriginalNodeSegment::Child { role: CpuOriginalChildRole::WhileCondition, traversal } => condition = Some(traversal.clone()),
                    CpuOriginalNodeSegment::Child { role: CpuOriginalChildRole::WhileBody, traversal } => body = Some(traversal.clone()),
                    CpuOriginalNodeSegment::Loop { .. } => continue,
                    CpuOriginalNodeSegment::Helpers(_) | CpuOriginalNodeSegment::Child { .. } => {},
                }
                let (n, bytes) = segment.copy_cost()?; budget.charge_metadata(n, n, bytes)?;
                segments.push(segment.clone());
            }
            let condition = condition.ok_or_else(|| cpu_source_sites_fault("canonical While iteration has no completed original condition"))?;
            let body = body.ok_or_else(|| cpu_source_sites_fault("canonical While iteration has no completed original body"))?;
            self.resolve_for_frame(&condition, actual.context.native_frame()?, budget)?;
            self.resolve_for_frame(&body, actual.context.native_frame()?, budget)?;
            result.push(CpuOriginalLiveIteration { condition, body, segments });
        }
        Ok(result)
    }
    fn same_backedge(left: &CpuOriginalBackedgeKey, right: &CpuOriginalBackedgeKey, budget: &mut o::CursorBudget)
        -> Result<bool, o::CursorError>
    {
        if left.context != right.context || left.node != right.node || left.iterations.len() != right.iterations.len()
            || !left.joint.same(&right.joint, budget)? { return Ok(false); }
        for (a, b) in left.iterations.iter().zip(&right.iterations) {
            if a.condition != b.condition || a.body != b.body || a.segments.len() != b.segments.len() { return Ok(false); }
            for (a, b) in a.segments.iter().zip(&b.segments) {
                if let CpuOriginalSegmentKey::Helpers(key) = a { cpu_original_charge_key(key, budget)?; }
                if let CpuOriginalSegmentKey::Helpers(key) = b { cpu_original_charge_key(key, budget)?; }
                if a != b { return Ok(false); }
            }
        }
        Ok(true)
    }
}
impl Lower<'_> {
    // Retain a checked iteration's finite dependency in BOTH the rechecked
    // baseline and its real condition exit. No body final state becomes exit.
    pub(super) fn cpu_original_record_while_backedge(&mut self, baseline: &mut World, condition: &mut World,
        receipt: CpuOriginalWhileBackedgeReceipt, span: Span) -> Result<(), Diagnostic>
    {
        let mut owner = self.cpu_original_traversals.take().ok_or_else(|| error("While backedge lost its live original receipt owner", span))?;
        let result = (|| {
            let reference = owner.backedge(receipt, &mut self.budget).map_err(|cause| cursor_error(cause, span))?;
            for world in [baseline, condition] {
                let walk = world.cpu_original_walk.as_mut().ok_or_else(|| error("While backedge target lost its original traversal", span))?;
                let top = walk.top_mut().map_err(|cause| cursor_error(cause, span))?;
                top.frontier = owner.append_segment(&top.frontier,
                    CpuOriginalNodeSegment::Loop { backedge: reference.clone() }, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?;
            }
            Ok(())
        })();
        self.cpu_original_traversals = Some(owner); result
    }
    // At the TOP of each real analysis iteration, before cpu_checkpoint/fork.
    // Old iteration helper/child histories are now in actual backedge receipts.
    pub(super) fn cpu_original_next_while_iteration(&mut self, baseline: &mut World, span: Span) -> Result<(), Diagnostic> {
        if !self.source.profile.is_cpu() { return Ok(()); }
        let owner = self.cpu_original_traversals.as_mut().ok_or_else(|| error("While header lost its original receipt owner", span))?;
        let walk = baseline.cpu_original_walk.as_mut().ok_or_else(|| error("While header lost its original traversal", span))?;
        let frame = std::rc::Rc::clone(walk.context.native_frame_shared().map_err(|cause| cursor_error(cause, span))?);
        let top = walk.top_mut().map_err(|cause| cursor_error(cause, span))?;
        top.frontier = owner.reset_loop_iteration(&top.frontier, &mut self.budget).map_err(|cause| cursor_error(cause, span))?;
        let active = top.active.as_mut().ok_or_else(|| error("While header has no actual original active node", span))?;
        active.children.clear();
        active.mark = baseline.cursor.actual(span)?.begin_original_walk_mark(&frame, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        Ok(())
    }
}

// Insert beside the finite traversal arena. An occurrence lease owns ONLY a
// slot index plus a Weak owner. CompletedBlock has finite frontier IDs, not an
// Rc child/body tree. Semantic snapshots contain none of these leases/slots.
#[derive(Debug)]
struct CpuOriginalOccurrence {
    semantic: CpuOriginalTraversalId,
    proof: Rc<CpuOriginalTraversalOccurrenceProof>,
}
#[derive(Debug)]
struct CpuOriginalOccurrenceSlots { values: Vec<Option<CpuOriginalOccurrence>> }
#[derive(Debug)]
struct CpuOriginalOccurrenceLease {
    owner: std::rc::Weak<std::cell::RefCell<CpuOriginalOccurrenceSlots>>,
    slot: usize,
}
impl Drop for CpuOriginalOccurrenceLease {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.upgrade() {
            // Release the table borrow before destroying a proof: its finite
            // child occurrence leases may themselves release slots in this table.
            let removed = owner.borrow_mut().values.get_mut(self.slot).and_then(Option::take);
            drop(removed);
        }
    }
}
impl CpuOriginalTraversalOwner {
    fn retain_occurrence(&self, semantic: CpuOriginalTraversalId,
        proof: Rc<CpuOriginalTraversalOccurrenceProof>, budget: &mut o::CursorBudget)
        -> Result<CpuOriginalTraversalRef, o::CursorError>
    {
        if self.traversals.get(semantic.0).is_none() {
            return Err(cpu_source_sites_fault("actual completed occurrence has no finite semantic traversal"));
        }
        let mut slots = self.occurrences.borrow_mut();
        budget.charge_metadata(slots.values.len(), 0, 0)?;
        let slot = if let Some(index) = slots.values.iter().position(Option::is_none) { index } else {
            cpu_source_sites_reserve(&mut slots.values, 1, budget)?;
            let index = slots.values.len(); slots.values.push(None); index
        };
        budget.charge_metadata(1, 1, std::mem::size_of::<CpuOriginalOccurrenceLease>() + 2 * std::mem::size_of::<usize>())?;
        let occurrence = std::rc::Rc::new(CpuOriginalOccurrenceLease { owner: std::rc::Rc::downgrade(&self.occurrences), slot });
        slots.values[slot] = Some(CpuOriginalOccurrence { semantic, proof });
        drop(slots);
        Ok(CpuOriginalTraversalRef { lease: std::rc::Rc::clone(&self.lease), id: semantic, occurrence })
    }
    // Native recorder occurrences require a genuinely entered native frame.
    // Descriptor origins must use their own entry proof, never the target's
    // static original_native_frame provenance as actual invocation custody.
    fn resolve_for_frame(&self, reference: &CpuOriginalTraversalRef, frame: &o::CpuSymbolicSourceFrame,
        budget: &mut o::CursorBudget) -> Result<std::rc::Rc<CpuOriginalCompletedBlock>, o::CursorError>
    {
        if reference.occurrence.owner.upgrade().is_none() {
            return Err(cpu_source_sites_fault("original child occurrence outlived its live issuer"));
        }
        let completed = self.resolve(reference, budget)?;
        if !completed.context().native_frame()?.same_original_invocation(frame) {
            return Err(cpu_source_sites_fault("original child occurrence belongs to another actual source frame"));
        }
        Ok(completed)
    }
}

// Insert INSIDE cpu_source_sites.rs after the installed sealed site types.
// Replaces the parent recorder schema, not the installed site/permit types.
#[derive(Clone, Debug)]
enum CpuOriginalNodeSegment {
    Helpers(o::CpuSymbolicOriginalWalkReceipt),
    Child { role: CpuOriginalChildRole, traversal: CpuOriginalTraversalRef },
    Loop { backedge: CpuOriginalBackedgeRef },
}
#[derive(Clone, Debug)]
struct CpuOriginalNodeStep {
    permit: Rc<CpuSymbolicSourceNodePermit>,
}
#[derive(Clone, Debug)]
struct CpuOriginalActiveNode {
    permit: Rc<CpuSymbolicSourceNodePermit>,
    mark: o::CpuSymbolicOriginalWalkMark,
    children: Vec<(CpuOriginalChildRole, CpuOriginalTraversalRef)>,
}
#[derive(Clone, Debug)]
struct CpuOriginalBlockCursor {
    open: Rc<CpuOriginalBlockOpen>,
    opening_mark: o::CpuSymbolicOriginalWalkMark,
    entry_site: Option<CpuSymbolicSourceEntrySite>,
    entry_events: Option<o::CpuSymbolicOriginalWalkReceipt>,
    completed: Option<Rc<CpuOriginalCompletedBlock>>,
    input_row: Option<CpuOriginalBlockRowWitness>,
    frontier: CpuOriginalFrontierRef,
    next: usize,
    active: Option<CpuOriginalActiveNode>,
    inherited_bindings: BTreeMap<String, CpuOriginalLexicalBindingRole>,
}
#[derive(Clone)]
pub(super) struct CpuOriginalWorldWalk {
    context: Rc<CpuOriginalInputContext>,
    context_id: CpuOriginalContextId,
    blocks: Vec<CpuOriginalBlockCursor>,
    bindings: BTreeMap<String, CpuOriginalLexicalBindingRole>,
    root_completed: Option<CpuOriginalTraversalRef>,
    invocation_completed: Option<Rc<CpuOriginalCompletedBlock>>,
}
impl CpuOriginalWorldWalk {
    fn top(&self) -> Result<&CpuOriginalBlockCursor, o::CursorError> {
        self.blocks.last().ok_or_else(|| cpu_source_sites_fault("original traversal has no opened lexical block"))
    }
    fn top_mut(&mut self) -> Result<&mut CpuOriginalBlockCursor, o::CursorError> {
        self.blocks.last_mut().ok_or_else(|| cpu_source_sites_fault("original traversal has no opened lexical block"))
    }
    fn current_permit(&self) -> Result<&Rc<CpuSymbolicSourceNodePermit>, o::CursorError> {
        let top = self.top()?;
        top.active.as_ref().map(|node| &node.permit)
            .or_else(|| if top.input_row.is_none() && top.next == 0 && top.completed.is_none() {
                top.open.parent.as_ref()
            } else { None })
            .ok_or_else(|| cpu_source_sites_fault("source helper is outside its actual original node or typed child bootstrap"))
    }
    fn block_entry(&mut self, region: Region) -> Result<CpuSymbolicSourceEntrySite, o::CursorError> {
        let top = self.top_mut()?;
        if top.next != 0 || top.input_row.is_some() || top.active.is_some()
            || top.entry_site.is_some() || top.entry_events.is_some() || top.completed.is_some() {
            return Err(cpu_source_sites_fault("lexical EnterRegion requires its actual fresh block-open token"));
        }
        let site = CpuSymbolicSourceEntrySite::recorded(&top.open, region)?;
        top.entry_site = Some(site.clone()); Ok(site)
    }
    fn seal_entry(&mut self, events: o::CpuSymbolicOriginalWalkReceipt, budget: &mut o::CursorBudget) -> Result<(), o::CursorError> {
        let top = self.top_mut()?;
        if top.entry_events.is_some() { return Err(cpu_source_sites_fault("original entry receipt was already sealed")); }
        if let Some(site) = &top.entry_site {
            events.authorize_site(&o::CpuSymbolicSourceSite::Entry(site.clone()), budget)?;
        } else { events.authorize_empty(budget)?; }
        top.entry_events = Some(events); Ok(())
    }
    pub(super) fn fork(&self, budget: &mut o::CursorBudget) -> Result<Self, o::CursorError> {
        let mut entries = self.blocks.len().checked_add(self.bindings.len())
            .ok_or_else(|| cpu_source_sites_limit("original recorder fork metadata overflow"))?;
        let mut bytes = self.blocks.len().checked_mul(std::mem::size_of::<CpuOriginalBlockCursor>())
            .ok_or_else(|| cpu_source_sites_limit("original recorder block stack bytes overflow"))?;
        for block in &self.blocks {
            entries = entries.checked_add(block.inherited_bindings.len())
                .ok_or_else(|| cpu_source_sites_limit("original lexical binding fork work overflow"))?;
            for name in block.inherited_bindings.keys() {
                bytes = bytes.checked_add(name.len()).and_then(|n| n.checked_add(128))
                    .ok_or_else(|| cpu_source_sites_limit("original inherited binding fork bytes overflow"))?;
            }
            if let Some(events) = &block.entry_events {
                let (n, b) = events.copy_cost()?;
                entries = entries.checked_add(n).ok_or_else(|| cpu_source_sites_limit("original recorder receipt work overflow"))?;
                bytes = bytes.checked_add(b).ok_or_else(|| cpu_source_sites_limit("original recorder receipt bytes overflow"))?;
            }
            if let Some(active) = &block.active {
                entries = entries.checked_add(active.children.len()).ok_or_else(|| cpu_source_sites_limit("original child refs work overflow"))?;
                bytes = bytes.checked_add(active.children.len().checked_mul(std::mem::size_of::<(CpuOriginalChildRole, CpuOriginalTraversalRef)>())
                    .ok_or_else(|| cpu_source_sites_limit("original child refs bytes overflow"))?)
                    .ok_or_else(|| cpu_source_sites_limit("original recorder fork bytes overflow"))?;
            }
        }
        for name in self.bindings.keys() {
            bytes = bytes.checked_add(name.len()).and_then(|n| n.checked_add(128))
                .ok_or_else(|| cpu_source_sites_limit("original lexical binding fork bytes overflow"))?;
        }
        if self.invocation_completed.is_some() {
            entries = entries.checked_add(1)
                .ok_or_else(|| cpu_source_sites_limit("completed invocation fork work overflow"))?;
            bytes = bytes.checked_add(std::mem::size_of::<Rc<CpuOriginalCompletedBlock>>())
                .ok_or_else(|| cpu_source_sites_limit("completed invocation fork bytes overflow"))?;
        }
        budget.charge_metadata(entries, entries, bytes)?;
        Ok(self.clone())
    }
}

// Replace ONLY the named methods in cpu-original-body-recorder.rs.
// Keep parent's implicit retirement/export/lexical projection producers.
// Required struct deltas are in cpu-original-finite-integration.txt.
impl CpuOriginalWorldWalk {
    fn open_block(&mut self, body: &Block, cursor: &o::ResourceCursor,
        before: CpuOriginalJointBoundary, owner: &mut CpuOriginalTraversalOwner, budget: &mut o::CursorBudget)
        -> Result<(), o::CursorError>
    {
        let block = self.context.inventory.block_id(body, budget)?;
        let parent = if self.blocks.is_empty() {
            if block != self.context.inventory.root() { return Err(cpu_source_sites_fault("source invocation did not open its exact original root block")); }
            None
        } else {
            let permit = std::rc::Rc::clone(self.current_permit()?);
            let edge = self.context.inventory.record(block)?.parent
                .ok_or_else(|| cpu_source_sites_fault("nested original block has no typed original parent role"))?;
            if edge.parent_node != permit.node || self.context.inventory.child(permit.node, edge.role)? != block {
                return Err(cpu_source_sites_fault("opened original block does not belong to its actual parent node"));
            }
            if self.top()?.active.is_none() {
                return Err(cpu_source_sites_fault("nested original block lost its actual active parent"));
            }
            Some(permit)
        };
        budget.charge_metadata(1, 1, std::mem::size_of::<CpuOriginalJointBoundary>() + 2 * std::mem::size_of::<usize>())?;
        let open = CpuOriginalBlockOpen::new(std::rc::Rc::clone(&self.context), block,
            parent, std::rc::Rc::new(before), budget)?;
        let opening_mark = cursor.begin_original_walk_mark(self.context.native_frame_shared()?, budget)?;
        let frontier = owner.begin_block(self.context_id, &self.context, block, budget)?;
        cpu_source_sites_reserve(&mut self.blocks, 1, budget)?;
        let binding_bytes = self.bindings.keys().try_fold(0usize, |bytes, name|
            bytes.checked_add(name.len()).and_then(|n| n.checked_add(128)))
            .ok_or_else(|| cpu_source_sites_limit("original block binding snapshot size overflow"))?;
        budget.charge_metadata(self.bindings.len(), self.bindings.len(), binding_bytes)?;
        let inherited_bindings = self.bindings.clone();
        self.blocks.push(CpuOriginalBlockCursor { open, opening_mark, entry_site: None, entry_events: None,
            completed: None, input_row: None, frontier, next: 0, active: None, inherited_bindings });
        Ok(())
    }
    fn begin_node(&mut self, node: &Node,
        checked: CpuFrozenRowCheck, before: CpuOriginalJointBoundary, cursor: &o::ResourceCursor,
        owner: &mut CpuOriginalTraversalOwner, budget: &mut o::CursorBudget)
        -> Result<std::rc::Rc<CpuSymbolicSourceNodePermit>, o::CursorError>
    {
        let top = self.top()?;
        if top.active.is_some() || top.completed.is_some() {
            return Err(cpu_source_sites_fault("original node walk already has an active or completed block"));
        }
        let id = self.context.inventory.node_id(top.open.block, top.next)?;
        if !std::ptr::eq(self.context.inventory.original_node(id)?, node) {
            return Err(cpu_source_sites_fault("actual original nodes were not walked in lexical order"));
        }
        budget.charge_metadata(1, 1, std::mem::size_of::<CpuOriginalJointBoundary>() + 2 * std::mem::size_of::<usize>())?;
        let permit = CpuSymbolicSourceNodePermit::walk(&top.open, id, checked, std::rc::Rc::new(before), budget)?;
        let frontier = owner.begin_node(&top.frontier, std::rc::Rc::clone(&permit), budget)?;
        let mark = cursor.begin_original_walk_mark(self.context.native_frame_shared()?, budget)?;
        let top = self.top_mut()?;
        top.frontier = frontier;
        top.active = Some(CpuOriginalActiveNode { permit: std::rc::Rc::clone(&permit), mark, children: Vec::new() });
        Ok(permit)
    }
    fn finish_node(&mut self, node: &Node, checked: CpuFrozenRowCheck,
        after: CpuOriginalJointBoundary,
        owner: &mut CpuOriginalTraversalOwner, budget: &mut o::CursorBudget) -> Result<(), o::CursorError>
    {
        let permit = std::rc::Rc::clone(self.current_permit()?);
        if !std::ptr::eq(permit.original_node()?, node) {
            return Err(cpu_source_sites_fault("node completion is not the actual opened original node"));
        }
        let checked = CpuOriginalRowWitness::retain(checked, &self.context.inventory, permit.node, true, budget)?;
        budget.charge_metadata(1, 1, std::mem::size_of::<CpuOriginalJointBoundary>() + 2 * std::mem::size_of::<usize>())?;
        let after = std::rc::Rc::new(after);
        let top = self.top_mut()?;
        let frontier = owner.append_node(&top.frontier, checked, after, budget)?;
        if top.active.take().is_none() { return Err(cpu_source_sites_fault("original node completion lost its actual active walk")); }
        top.frontier = frontier;
        top.next = top.next.checked_add(1).ok_or_else(|| cpu_source_sites_limit("original node count overflow"))?;
        Ok(())
    }
    fn complete_walk(&mut self, boundary: CpuOriginalJointBoundary,
        walk: o::CpuSymbolicOriginalWalkReceipt, output_row: CpuOriginalBlockRowWitness,
        owner: &mut CpuOriginalTraversalOwner, budget: &mut o::CursorBudget)
        -> Result<std::rc::Rc<CpuOriginalCompletedBlock>, o::CursorError>
    {
        let top = self.top()?;
        let length = self.context.inventory.original_block(top.open.block)?.len();
        let frontier = owner.frontier(&top.frontier, budget)?;
        if top.completed.is_some() || top.active.is_some() || top.next != length || frontier.next != length {
            return Err(cpu_source_sites_fault("original block cannot complete before every actual ordered node and child alternative"));
        }
        for path in &frontier.paths {
            if owner.path(*path)?.active.is_some() { return Err(cpu_source_sites_fault("original block still has an incomplete correlated node")); }
        }
        walk.validate_complete_semantic_range(budget)?;
        let entry_events = top.entry_events.as_ref().ok_or_else(|| cpu_source_sites_fault("original block entry was not actually closed"))?;
        entry_events.validate_complete_semantic_range(budget)?;
        budget.charge_metadata(1, 1, std::mem::size_of::<CpuOriginalJointBoundary>() + 2 * std::mem::size_of::<usize>())?;
        let input_row = top.input_row.as_ref()
            .ok_or_else(|| cpu_source_sites_fault("original block has no genuine typed whole input row"))?.clone();
        let completed = CpuOriginalCompletedBlock::issue(std::rc::Rc::clone(&top.open), std::rc::Rc::new(boundary),
            walk, top.frontier.clone(), input_row, output_row, owner, budget)?;
        self.top_mut()?.completed = Some(std::rc::Rc::clone(&completed));
        // REQUIRED before cleanup_scope or any enclosing FieldWith/Scope exit.
        // An actual cleanup Diagnostic cannot erase this completed local walk.
        Ok(completed)
    }
    fn finish_block(&mut self, ordinary: Rc<CpuOriginalOrdinaryCleanupReceipt>,
        cursor: &o::ResourceCursor, owner: &mut CpuOriginalTraversalOwner, budget: &mut o::CursorBudget)
        -> Result<CpuOriginalTraversalRef, o::CursorError>
    {
        let completed = Rc::clone(ordinary.completed());
        let top = self.top()?;
        if !top.completed.as_ref().is_some_and(|current| std::rc::Rc::ptr_eq(current, &completed)) {
            return Err(cpu_source_sites_fault("implicit cleanup result belongs to another actual original block-open"));
        }
        let traversal = owner.complete_block(&top.frontier, ordinary, budget)?;
        let closed = self.blocks.pop()
            .ok_or_else(|| cpu_source_sites_fault("original lexical block disappeared during its completion"))?;
        self.bindings = closed.inherited_bindings;
        if let Some(parent) = self.blocks.last_mut() {
            let active = parent.active.as_mut().ok_or_else(|| cpu_source_sites_fault("completed lexical child lost its actual original parent"))?;
            if !completed.open.parent.as_ref().is_some_and(|permit| std::rc::Rc::ptr_eq(permit, &active.permit)) {
                return Err(cpu_source_sites_fault("lexical child completion changed its original active parent occurrence"));
            }
            let edge = self.context.inventory.record(completed.block())?.parent
                .ok_or_else(|| cpu_source_sites_fault("completed child lost its typed original lexical role"))?;
            parent.frontier = owner.append_segment(&parent.frontier,
                CpuOriginalNodeSegment::Child { role: edge.role, traversal: traversal.clone() }, budget)?;
            if let Some((_, old)) = active.children.iter_mut().find(|(role, _)| *role == edge.role) {
                *old = traversal.clone();
            } else {
                cpu_source_sites_reserve(&mut active.children, 1, budget)?;
                active.children.push((edge.role, traversal.clone()));
            }
            active.mark = cursor.begin_original_walk_mark(active.permit.frame_shared(), budget)?;
        } else {
            self.root_completed = Some(traversal.clone());
            self.invocation_completed = Some(Rc::clone(&completed));
        }
        Ok(traversal)
    }
}

// Insert in check/shared_templates.rs. This collector runs BEFORE compact_worlds
// reaches continue 'next and drops the incoming original traversal.
pub(super) struct CpuOriginalCompactionCapture {
    pub(super) frame: std::rc::Rc<o::CpuSymbolicSourceFrame>,
    left: CpuOriginalJointBoundary,
    right: CpuOriginalJointBoundary,
}
impl CpuOriginalWorldWalk {
    fn finite_merge_compatible(&self, incoming: &Self, owner: &CpuOriginalTraversalOwner,
        budget: &mut o::CursorBudget) -> Result<bool, o::CursorError>
    {
        budget.charge_metadata(self.blocks.len().saturating_add(incoming.blocks.len())
            .saturating_add(self.bindings.len()).saturating_add(incoming.bindings.len()), 0, 0)?;
        if !std::rc::Rc::ptr_eq(&self.context, &incoming.context) || self.bindings != incoming.bindings
            || self.blocks.is_empty() || self.blocks.len() != incoming.blocks.len() { return Ok(false); }
        let top = self.blocks.len() - 1;
        for (index, (left, right)) in self.blocks.iter().zip(&incoming.blocks).enumerate() {
            owner.frontier(&left.frontier, budget)?; owner.frontier(&right.frontier, budget)?;
            if !std::rc::Rc::ptr_eq(&left.open, &right.open) || left.next != right.next
                || left.completed.is_some() || right.completed.is_some() { return Ok(false); }
            // A child opened from different parent prefixes MUST finish first.
            // This is a proof compatibility restriction on an optimization, not
            // an ownership exception. Neither world is discarded on mismatch.
            // Equal ancestor frontiers keep exact stack correlations; no merge
            // ever independently unions ancestor prefixes and child choices.
            if index < top && (left.frontier.id != right.frontier.id
                || !Rc::ptr_eq(&left.frontier.current, &right.frontier.current)) { return Ok(false); }
            match (&left.active, &right.active) {
                (Some(a), Some(b)) if a.permit.node == b.permit.node => {},
                (None, None) => {},
                _ => return Ok(false),
            }
        }
        Ok(true)
    }
    fn flush_helpers(&mut self, cursor: &o::ResourceCursor, events: o::CpuSymbolicOriginalWalkReceipt,
        owner: &mut CpuOriginalTraversalOwner, budget: &mut o::CursorBudget) -> Result<(), o::CursorError>
    {
        let top = self.top_mut()?;
        let active = top.active.as_mut().ok_or_else(|| cpu_source_sites_fault("source helper segment has no active original node"))?;
        events.validate_complete_semantic_range(budget)?;
        let site = active.permit.source_site(budget)?;
        for event in events.events() {
            if event.site().same_original(&site, budget)? { continue; }
            let o::CpuSymbolicSourceSite::Exit(exit) = event.site() else {
                return Err(cpu_source_sites_fault("original parent helper used an unrelated source site"));
            };
            if !matches!(exit.role(), CpuOriginalImplicitRole::LexicalExit { .. })
                || !matches!(event.kind(), o::CpuSymbolicSemanticEventKind::ExitRegion { .. })
                || !exit.completed().open.parent.as_ref().is_some_and(|parent| Rc::ptr_eq(parent, &active.permit)) {
                return Err(cpu_source_sites_fault("original parent suffix is not its completed child's sealed lexical exit"));
            }
            let mut matched = false;
            for (role, traversal) in &active.children {
                let completed = owner.resolve_for_frame(traversal, active.permit.frame(), budget)?;
                if Rc::ptr_eq(&completed, exit.completed()) {
                    if active.permit.inventory().child(active.permit.node, *role)? != completed.block() {
                        return Err(cpu_source_sites_fault("lexical wrapper exit changed its exact original child role"));
                    }
                    matched = true; break;
                }
            }
            if !matched { return Err(cpu_source_sites_fault("lexical wrapper exit lost its current completed child occurrence")); }
            exit.authorize_recording(active.permit.frame(), active.permit.program(), event.kind(), budget)?;
        }
        // Empty ranges are authenticated but need no additional local tuple.
        if !events.events().is_empty() {
            top.frontier = owner.append_segment(&top.frontier, CpuOriginalNodeSegment::Helpers(events), budget)?;
        }
        active.mark = cursor.begin_original_walk_mark(active.permit.frame_shared(), budget)?;
        Ok(())
    }
}
impl Lower<'_> {
    pub(super) fn cpu_original_prepare_compaction(&mut self, candidate: &mut World, incoming: &mut World, span: Span)
        -> Result<Option<CpuOriginalCompactionCapture>, Diagnostic>
    {
        if !self.source.profile.is_cpu() { return Ok(None); }
        let owner = self.cpu_original_traversals.as_ref().ok_or_else(|| error("CPU compaction has no live original traversal owner", span))?;
        let left = candidate.cpu_original_walk.as_ref().ok_or_else(|| error("CPU compaction lost its retained original predecessor", span))?;
        let right = incoming.cpu_original_walk.as_ref().ok_or_else(|| error("CPU compaction lost its incoming original predecessor", span))?;
        if !left.finite_merge_compatible(right, owner, &mut self.budget).map_err(|cause| cursor_error(cause, span))? { return Ok(None); }
        for world in [&mut *candidate, &mut *incoming] {
            if world.cpu_original_walk.as_ref()
                .ok_or_else(|| error("CPU compaction lost an original world recorder", span))?
                .top().map_err(|cause| cursor_error(cause, span))?.active.is_some() {
                self.cpu_original_flush_helpers(world, span)?;
            }
        }
        let frame = std::rc::Rc::clone(candidate.cpu_original_walk.as_ref()
            .ok_or_else(|| error("retained original traversal disappeared during compaction", span))?.context
            .native_frame_shared().map_err(|cause| cursor_error(cause, span))?);
        let left = self.cpu_original_joint_boundary(candidate, span)?;
        let right = self.cpu_original_joint_boundary(incoming, span)?;
        Ok(Some(CpuOriginalCompactionCapture { frame, left, right }))
    }
    pub(super) fn cpu_original_collect_compaction(&mut self, candidate: &mut World, mut incoming: World,
        capture: CpuOriginalCompactionCapture, receipt: o::CpuOriginalWalkMergeReceipt, span: Span)
        -> Result<(), Diagnostic>
    {
        if !receipt.frame().same_original_invocation(&capture.frame) {
            return Err(error("canonical compaction receipt changed its actual source invocation", span));
        }
        // scalar_phi has already run. This captures the complete REAL resulting
        // source metadata plus canonical kernel graph, not only reducer roots.
        let joined = self.cpu_original_joint_boundary(candidate, span)?;
        let mut left = candidate.cpu_original_walk.take().ok_or_else(|| error("compaction lost its retained original world", span))?;
        let right = incoming.cpu_original_walk.as_ref().ok_or_else(|| error("compaction discarded its incoming original world too early", span))?;
        let mut owner = self.cpu_original_traversals.take().ok_or_else(|| error("compaction lost its live original receipt owner", span))?;
        let result = (|| {
            if !left.finite_merge_compatible(right, &owner, &mut self.budget).map_err(|cause| cursor_error(cause, span))? {
                return Err(error("canonical reduction attempted to erase incompatible original predecessor correlations", span));
            }
            let incoming_frontier = &right.top().map_err(|cause| cursor_error(cause, span))?.frontier;
            let top = left.top_mut().map_err(|cause| cursor_error(cause, span))?;
            let selected = top.active.as_ref().map(|active| Rc::clone(&active.permit));
            top.frontier = owner.merge(&top.frontier, incoming_frontier, &capture.left, &capture.right, &joined,
                receipt, selected, &mut self.budget).map_err(|cause| cursor_error(cause, span))?;
            if let Some(active) = top.active.as_mut() {
                active.mark = candidate.cursor.actual(span)?.begin_original_walk_mark(active.permit.frame_shared(), &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?;
            }
            match (&mut candidate.cpu_original_dispatch, incoming.cpu_original_dispatch.take()) {
                (Some(left), Some(right)) => owner.merge_dispatch(left, right, &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?,
                (None, None) => {}
                _ => return Err(error("canonical compaction lost one dispatcher lineage", span)),
            }
            Ok(())
        })();
        self.cpu_original_traversals = Some(owner); candidate.cpu_original_walk = Some(left);
        // incoming still lives until every actual correlated tuple and genuine
        // canonical reduction receipt has been interned successfully above.
        result
    }
}

// Insert INSIDE existing check/shared_templates/cpu_source_sites.rs, not beside
// private fields in shared_templates. These are read-only accessors for genuine
// Walk permits; a Replay ticket can never enter the original body recorder.
use super::regions::{CpuOriginalJointBoundary, CpuOriginalJointPairKey};
impl CpuSymbolicSourceNodePermit {
    fn require_walk_context(&self) -> Result<&Rc<CpuOriginalInputContext>, o::CursorError> {
        self.walk_context().ok_or_else(|| cpu_source_sites_fault("rebound helper permit is not an actual original body traversal"))
    }
    fn require_walk_before(&self) -> Result<&Rc<CpuOriginalJointBoundary>, o::CursorError> {
        self.walk_before().ok_or_else(|| cpu_source_sites_fault("rebound helper permit has no original walk entry boundary"))
    }
}
impl CpuOriginalInputContext {
    pub(crate) fn validate_inventory(&self, inventory: &Rc<CpuOriginalBlockInventory>, budget: &mut o::CursorBudget)
        -> Result<(), o::CursorError>
    {
        budget.charge_metadata(1, 0, 0)?;
        if !Rc::ptr_eq(&self.inventory, inventory) || self.program() != inventory.program()
            || self.original_native_frame()?.declaration() != inventory.interface().declaration() {
            return Err(cpu_source_sites_fault("original input context changed its authentic typed Job inventory"));
        }
        Ok(())
    }
}


impl CpuOriginalTraversalOwner {
    fn push_current_path(&self, observed: &mut Vec<CpuOriginalCurrentPath>, actual: &CpuOriginalCurrentPath,
        budget: &mut o::CursorBudget) -> Result<(), o::CursorError>
    {
        for known in observed.iter() {
            budget.charge_metadata(known.nodes.len().saturating_add(1), 0, 0)?;
            let same_active = match (&known.active, &actual.active) {
                (None, None) => true,
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                _ => false,
            };
            let same_correspondence = match (&known.correspondence, &actual.correspondence) {
                (None, None) => true,
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                _ => false,
            };
            if known.semantic == actual.semantic && Rc::ptr_eq(&known.context, &actual.context) && same_active
                && same_correspondence && known.nodes.len() == actual.nodes.len()
                && known.nodes.iter().zip(&actual.nodes).all(|(a, b)|
                    a.semantic == b.semantic && Rc::ptr_eq(&a.receipt, &b.receipt)
                        && match (&a.stopped_prefix, &b.stopped_prefix) {
                            (None, None) => true,
                            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                            _ => false,
                        } && match (&a.correspondence, &b.correspondence) {
                            (None, None) => true,
                            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                            _ => false,
                        }) { return Ok(()); }
        }
        if observed.len() >= self.case_limit {
            return Err(cpu_source_sites_limit("current original receipt alternatives exhausted"));
        }
        cpu_source_sites_reserve(observed, 1, budget)?;
        observed.push(CpuOriginalCurrentPath { semantic: actual.semantic, context: Rc::clone(&actual.context),
            nodes: cpu_original_vec_copy(&actual.nodes, budget)?, active: actual.active.as_ref().map(Rc::clone),
            correspondence: actual.correspondence.as_ref().map(Rc::clone) });
        Ok(())
    }
}


// A bounded CURRENT source-node scope correspondence. It retains the real
// latest normalization and flat authenticated origins, never parent receipts
// or a chain of recheck histories. This grants no data transport/body/absence.
struct CpuOriginalCurrentMergeCorrespondence {
    lease: Rc<CpuOriginalTraversalLease>,
    context: Rc<CpuOriginalInputContext>,
    selected: Rc<CpuSymbolicSourceNodePermit>,
    origins: Vec<Rc<CpuSymbolicSourceNodePermit>>,
    reduction: Rc<o::CpuOriginalWalkMergeReceipt>,
    left: Rc<CpuOriginalJointBoundary>,
    right: Rc<CpuOriginalJointBoundary>,
    joined: Rc<CpuOriginalJointBoundary>,
    graph: Rc<o::CpuAlphaGraph>,
}
struct CpuOriginalCurrentMergeView<'a> {
    reduction: &'a o::CpuOriginalWalkMergeReceipt,
    left: &'a CpuOriginalJointBoundary,
    right: &'a CpuOriginalJointBoundary,
    joined: &'a CpuOriginalJointBoundary,
}
impl o::CpuWholeCallAlpha for CpuOriginalCurrentMergeView<'_> {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        io.record("CurrentOriginalTypedJoinCorrespondence", |io| {
            self.left.cpu_alpha_into(io)?; self.right.cpu_alpha_into(io)?; self.joined.cpu_alpha_into(io)?;
            self.reduction.cpu_alpha_original_join_into(io)
        })
    }
}
impl CpuOriginalTraversalOwner {
    fn same_original_permit_scope(&self, origin: &Rc<CpuSymbolicSourceNodePermit>,
        selected: &Rc<CpuSymbolicSourceNodePermit>, budget: &mut o::CursorBudget) -> Result<(), o::CursorError>
    {
        let context = origin.require_walk_context()?;
        context.validate_frame(selected.frame(), budget)?;
        if !Rc::ptr_eq(context, selected.require_walk_context()?)
            || !Rc::ptr_eq(origin.inventory(), selected.inventory())
            || origin.node_id() != selected.node_id() || origin.before_type().row() != selected.before_type().row()
            || !Rc::ptr_eq(origin.block_open().ok_or_else(|| cpu_source_sites_fault("transport origin has no original block-open"))?,
                selected.block_open().ok_or_else(|| cpu_source_sites_fault("transport target has no original block-open"))?) {
            return Err(cpu_source_sites_fault("source join changed the exact typed original node scope"));
        }
        origin.matches_original_node(selected.root_node(), selected.frame(), budget)
    }
    #[allow(clippy::too_many_arguments)]
    fn current_merge_correspondence(&self, left: &CpuOriginalFrontierRef, right: &CpuOriginalFrontierRef,
        selected: Rc<CpuSymbolicSourceNodePermit>, reduction: Rc<o::CpuOriginalWalkMergeReceipt>,
        before_left: &CpuOriginalJointBoundary, before_right: &CpuOriginalJointBoundary, joined: &CpuOriginalJointBoundary,
        budget: &mut o::CursorBudget) -> Result<Rc<CpuOriginalCurrentMergeCorrespondence>, o::CursorError>
    {
        let context = Rc::clone(selected.require_walk_context()?);
        context.validate_boundary(before_left, budget)?; context.validate_boundary(before_right, budget)?;
        context.validate_boundary(joined, budget)?;
        reduction.validate_original_cuts(context.native_frame()?, before_left.immutable_roots(), before_right.immutable_roots(),
            joined.immutable_roots(), budget)?;
        let mut origins = Vec::new(); cpu_source_sites_reserve(&mut origins, 1, budget)?; origins.push(Rc::clone(&selected));
        for (frontier, side) in [(left, before_left), (right, before_right)] {
            self.frontier(frontier, budget)?;
            for actual in frontier.current.iter() {
                actual.context.validate_frame(context.native_frame()?, budget)?;
                let active = actual.active.as_ref().ok_or_else(|| cpu_source_sites_fault("current source join lost an active original predecessor"))?;
                self.same_original_permit_scope(&active.permit, &selected, budget)?;
                if let Some(previous) = &actual.correspondence {
                    self.validate_current_permit(frontier, actual, &previous.selected, budget)?;
                }
                if !Rc::ptr_eq(&actual.context, &context) || side.interface() != context.inventory().interface() {
                    return Err(cpu_source_sites_fault("current source join changed its authentic invocation context"));
                }
                budget.charge_metadata(origins.len(), 0, 0)?;
                if !origins.iter().any(|known| Rc::ptr_eq(known, &active.permit)) {
                    if origins.len() > self.case_limit { return Err(cpu_source_sites_limit("current source join origin alternatives exhausted")); }
                    cpu_source_sites_reserve(&mut origins, 1, budget)?; origins.push(Rc::clone(&active.permit));
                }
            }
        }
        let graph = o::CpuAlphaGraph::build(&mut CpuOriginalCurrentMergeView {
            reduction: &reduction, left: before_left, right: before_right, joined }, budget)?;
        budget.charge_metadata(5, 5, std::mem::size_of::<CpuOriginalCurrentMergeCorrespondence>()
            .checked_add(3 * std::mem::size_of::<CpuOriginalJointBoundary>())
            .and_then(|bytes| bytes.checked_add(std::mem::size_of::<o::CpuAlphaGraph>()))
            .and_then(|bytes| bytes.checked_add(10 * std::mem::size_of::<usize>()))
            .ok_or_else(|| cpu_source_sites_limit("current merge correspondence metadata overflow"))?)?;
        Ok(Rc::new(CpuOriginalCurrentMergeCorrespondence { lease: Rc::clone(&self.lease), context, selected, origins,
            reduction, left: Rc::new(before_left.fork_immutable(budget)?), right: Rc::new(before_right.fork_immutable(budget)?),
            joined: Rc::new(joined.fork_immutable(budget)?), graph: Rc::new(graph) }))
    }
    fn validate_current_permit(&self, frontier: &CpuOriginalFrontierRef, actual: &CpuOriginalCurrentPath,
        selected: &Rc<CpuSymbolicSourceNodePermit>, budget: &mut o::CursorBudget) -> Result<(), o::CursorError>
    {
        self.frontier(frontier, budget)?;
        budget.charge_metadata(frontier.current.len(), 0, 0)?;
        if !frontier.current.iter().any(|known| std::ptr::eq(known, actual)) {
            return Err(cpu_source_sites_fault("source permit transport is outside its current correlated frontier"));
        }
        let active = actual.active.as_ref().ok_or_else(|| cpu_source_sites_fault("source permit transport has no current active node"))?;
        self.same_original_permit_scope(&active.permit, selected, budget)?;
        if Rc::ptr_eq(&active.permit, selected) { return Ok(()); }
        let correspondence = actual.correspondence.as_ref()
            .ok_or_else(|| cpu_source_sites_fault("different actual source permits have no genuine current join correspondence"))?;
        self.check_lease(&correspondence.lease, budget)?;
        if !Rc::ptr_eq(&correspondence.context, &actual.context) || !Rc::ptr_eq(&correspondence.selected, selected) {
            return Err(cpu_source_sites_fault("source permit transport changed its selected actual invocation"));
        }
        budget.charge_metadata(correspondence.origins.len(), 0, 0)?;
        if !correspondence.origins.iter().any(|origin| Rc::ptr_eq(origin, &active.permit)) {
            return Err(cpu_source_sites_fault("source permit was never a genuine predecessor of this current join"));
        }
        correspondence.reduction.validate_original_cuts(actual.context.native_frame()?, correspondence.left.immutable_roots(),
            correspondence.right.immutable_roots(), correspondence.joined.immutable_roots(), budget)
    }
}

