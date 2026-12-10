/// The actual original block row was checked against the actual entire stack.
/// Empty blocks use block_types, never a first/last-node surrogate.
#[derive(Clone)]
pub(crate) struct CpuOriginalBlockRowWitness {
    checked: Rc<CpuFrozenRowCheck>,
    rows: Arc<crate::infer::FrozenRows>,
    block: CpuOriginalBlockId,
    after: bool,
    arity: usize,
}
impl std::fmt::Debug for CpuOriginalBlockRowWitness {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("CpuOriginalBlockRowWitness").field("block", &self.block)
            .field("row", &self.checked.row).field("after", &self.after).finish()
    }
}
impl CpuOriginalBlockRowWitness {
    pub(super) fn retain(checked: CpuFrozenRowCheck, inventory: &CpuOriginalBlockInventory,
        block: CpuOriginalBlockId, after: bool, arity: usize, budget: &mut o::CursorBudget,
    ) -> Result<Self, o::CursorError> {
        let (input, output, _) = inventory.block_rows(block)?;
        if checked.source != inventory.source() as *const SourceProgram as usize
            || checked.declaration != inventory.interface.declaration()
            || checked.row != if after { output } else { input }
            || checked.sorts.len() > arity
            || checked.open_prefix.as_ref().is_some_and(|(_, count, _)|
                count.checked_add(checked.sorts.len()) != Some(arity))
            || checked.open_prefix.is_none() && checked.sorts.len() != arity {
            return Err(cpu_source_sites_fault("block row witness is not its exact actual original checked stack"));
        }
        budget.charge_metadata(1, 1, std::mem::size_of::<CpuFrozenRowCheck>()
            .checked_add(2 * std::mem::size_of::<usize>())
            .ok_or_else(|| cpu_source_sites_limit("block row receipt bytes overflow"))?)?;
        Ok(Self { checked: Rc::new(checked), rows: Arc::clone(inventory.interface.rows()),
            block, after, arity })
    }
    fn sort(&self, ordinal: usize) -> Result<&crate::infer::FrozenSortImport, o::CursorError> {
        let base = self.arity.checked_sub(self.checked.sorts.len())
            .ok_or_else(|| cpu_source_sites_fault("checked block row exceeds its actual stack"))?;
        let index = ordinal.checked_sub(base)
            .ok_or_else(|| cpu_source_sites_fault("named local export has no declared original output row slot"))?;
        self.checked.sorts.get(index)
            .ok_or_else(|| cpu_source_sites_fault("named local export exceeds its checked original output row"))
    }
}
