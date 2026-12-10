//! Typed source-to-descriptor identity positions in one whole-boundary freezer.
use super::*;
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SourceBottomKeys {
    pub(super) metadata: BTreeMap<o::CpuSymbolicBottomMetadata, usize>,
    // Seeded from the actual descriptor Session/LogicalLedger BEFORE freezing. A raw ledger index is
    // session-relative (forks copy it and then append NEW bindings under the same index), so it is
    // never a key: only the opaque per-binding reference it resolves to is.
    pub(super) resolved:
        BTreeMap<o::CpuSymbolicBottomLogicalRoot, o::CpuSymbolicBottomLogicalReference>,
    pub(super) references: BTreeMap<o::CpuSymbolicBottomLogicalReference, usize>,
}
fn source_bottom_position<K: Ord + Clone>(
    map: &mut BTreeMap<K, usize>,
    key: &K,
    what: &'static str,
) -> Result<usize, Diagnostic> {
    if let Some(index) = map.get(key) {
        return Ok(*index);
    }
    // Same bound as the sibling logical capture registry.
    if map.len() >= 4096 {
        return Err(error(what, Span::default()));
    }
    let index = map.len();
    map.insert(key.clone(), index);
    Ok(index)
}
pub(super) fn source_bottom_metadata(
    keys: &mut SourceBottomKeys,
    token: Option<&o::CpuSymbolicBottomMetadata>,
) -> Result<Option<usize>, Diagnostic> {
    token
        .map(|token| {
            source_bottom_position(
                &mut keys.metadata,
                token,
                "descriptor metadata alpha registry exhausted",
            )
        })
        .transpose()
}
pub(super) fn source_bottom_root(
    keys: &mut SourceBottomKeys,
    root: Option<o::CpuSymbolicBottomLogicalRoot>,
) -> Result<Option<usize>, Diagnostic> {
    let Some(root) = root else {
        return Ok(None);
    };
    let reference = keys.resolved.get(&root).cloned().ok_or_else(|| {
        error(
            "descriptor logical root was not resolved by its actual ledger",
            Span::default(),
        )
    })?;
    source_bottom_position(
        &mut keys.references,
        &reference,
        "descriptor logical reference alpha registry exhausted",
    )
    .map(Some)
}
impl WorkerBoundaryFreezer {
    // Called once per freezer from Lower::seeded_boundary_keys. `resolved` comes from
    // Lower::cpu_bottom_logical_references(world, span): every (root, reference) of the world's
    // descriptor ledger, or an empty Vec when the world has no descriptor session.
    pub(super) fn seed_bottom_logical(
        &mut self,
        resolved: Vec<(
            o::CpuSymbolicBottomLogicalRoot,
            o::CpuSymbolicBottomLogicalReference,
        )>,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<(), Diagnostic> {
        // This is the CURRENT world's raw-index lookup, not the persistent nominal table. A sibling
        // world can append a different binding at the same copied raw index; replacing this lookup
        // preserves that distinction because `references` below remains keyed by the genuine nonce.
        // Earlier boundary snapshots own their earlier lookup. Never relabel their frozen positions.
        let mut current = BTreeMap::new();
        for (root, reference) in resolved {
            budget
                .charge_metadata(current.len().saturating_add(1), 0, 0)
                .map_err(|cause| cursor_error(cause, span))?;
            if let Some(previous) = current.get(&root) {
                if *previous != reference {
                    return Err(error(
                        "one descriptor ledger index resolves to two references",
                        span,
                    ));
                }
                continue;
            }
            if current.len() >= 4096 {
                return Err(error("descriptor logical resolver bound exhausted", span));
            }
            budget
                .charge_metadata(
                    1,
                    1,
                    std::mem::size_of::<(
                        o::CpuSymbolicBottomLogicalRoot,
                        o::CpuSymbolicBottomLogicalReference,
                    )>(),
                )
                .map_err(|cause| cursor_error(cause, span))?;
            current.insert(root, reference);
        }
        self.bottom.resolved = current;
        Ok(())
    }
    // Entry count and byte estimate of cloning this whole table, charged BEFORE any clone.
    pub(super) fn copy_cost(&self) -> (usize, usize) {
        let c = &self.control;
        let units = [
            c.data_keys().len(),
            c.loan_keys().len(),
            c.scalar_keys().len(),
            c.storage_keys().len(),
            c.identity_keys().len(),
            c.scope_keys().len(),
            c.channel_keys().len(),
            c.capture_keys().len(),
            c.local_keys().len(),
            c.logical_keys().len(),
            self.regions.len(),
            self.logical_bindings.len(),
            self.logical_loans.len(),
            self.bottom.metadata.len(),
            self.bottom.resolved.len(),
            self.bottom.references.len(),
        ]
        .into_iter()
        .fold(1usize, |n, len| n.saturating_add(len));
        (
            units,
            units
                .saturating_mul(64)
                .saturating_add(std::mem::size_of::<Self>()),
        )
    }
}
impl Lower<'_> {
    // Replaces EVERY `WorkerBoundaryFreezer::seeded_for_world(world, &mut self.budget, span)` call
    // (template_regions.rs ~802, ~945, ~966, ~5265, and cpu_capture_original_joint_parts) and the
    // `keys.seed_logical_captures(...)` in cpu_freeze_control_boundary stays (idempotent).
    pub(super) fn seeded_boundary_keys(
        &mut self,
        world: &World,
        span: Span,
    ) -> Result<WorkerBoundaryFreezer, Diagnostic> {
        let mut keys = WorkerBoundaryFreezer::default();
        self.seed_boundary_keys(&mut keys, world, span)?;
        Ok(keys)
    }
    // Idempotent: also seeds a caller's ONGOING table with this world's crosswalk.
    pub(super) fn seed_boundary_keys(
        &mut self,
        keys: &mut WorkerBoundaryFreezer,
        world: &World,
        span: Span,
    ) -> Result<(), Diagnostic> {
        keys.seed_logical_captures(world, &mut self.budget, span)?;
        let resolved = self.cpu_bottom_logical_references(world, span)?;
        keys.seed_bottom_logical(resolved, &mut self.budget, span)
    }
}
