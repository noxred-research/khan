// Insert in private cpu_whole_helper_hooks (same module as PendingHelper).
// The only new starts accepted here come from the kernel's atomic REAL
// cursor+start fork/case APIs 0E68, never Clone or a source-made start.
// Requires start-origin85F7, event-copy-cost2EF1 and dependency-cost0A2A.


fn cpu_helper_add_copy_cost(cost: &mut (usize, usize), extra: (usize, usize)) -> Result<(), o::CursorError> {
    cost.0 = cost.0.checked_add(extra.0).ok_or_else(|| limit("helper fork metadata count overflow"))?;
    cost.1 = cost.1.checked_add(extra.1).ok_or_else(|| limit("helper fork metadata bytes overflow"))?;
    Ok(())
}
fn cpu_helper_vector_copy_cost<T>(count: usize) -> Result<(usize, usize), o::CursorError> {
    Ok((count, count.checked_mul(std::mem::size_of::<T>())
        .ok_or_else(|| limit("helper fork vector bytes overflow"))?))
}
impl CpuWholeHelperInvocation {
    pub(crate) fn copy_cost(&self) -> Result<(usize, usize), o::CursorError> {
        let mut cost = (1, std::mem::size_of::<Self>());
        cpu_helper_add_copy_cost(&mut cost,
            cpu_helper_vector_copy_cost::<o::CpuSymbolicReplayPort>(self.operands.len())?)?;
        cpu_helper_add_copy_cost(&mut cost,
            cpu_helper_vector_copy_cost::<o::CpuSymbolicReplayPort>(self.results.len())?)?;
        match &self.operation {
            CpuWholeHelperOperation::AssignScalars { after_depths } =>
                cpu_helper_add_copy_cost(&mut cost, cpu_helper_vector_copy_cost::<usize>(after_depths.len())?)?,
            CpuWholeHelperOperation::Export { coordinate, relation } => {
                cpu_helper_add_copy_cost(&mut cost, coordinate.copy_cost()?)?;
                if let Some(relation) = relation {
                    cpu_helper_add_copy_cost(&mut cost,
                        cpu_helper_vector_copy_cost::<LoanPathStep>(relation.path.len())?)?;
                }
            }
            CpuWholeHelperOperation::Move | CpuWholeHelperOperation::Borrow { .. }
            | CpuWholeHelperOperation::Read(_) | CpuWholeHelperOperation::Retire { .. }
            | CpuWholeHelperOperation::EndBorrow | CpuWholeHelperOperation::RegisterSlots { .. }
            | CpuWholeHelperOperation::TakeStorage | CpuWholeHelperOperation::InitializeStorage { .. }
            | CpuWholeHelperOperation::ProjectPayload { .. } | CpuWholeHelperOperation::FieldAction { .. }
            | CpuWholeHelperOperation::PackFields { .. } | CpuWholeHelperOperation::VariantNew { .. }
            | CpuWholeHelperOperation::Allocate { .. } | CpuWholeHelperOperation::AllocateConstructor { .. }
            | CpuWholeHelperOperation::SharedNew { .. } | CpuWholeHelperOperation::SharedRetain { .. }
            | CpuWholeHelperOperation::EnterRegion { .. } | CpuWholeHelperOperation::ExitRegion { .. }
            | CpuWholeHelperOperation::RetireInactive | CpuWholeHelperOperation::OrdinaryBlockCleanup => {}
        }
        Ok(cost)
    }
}




