//! Same-id live selected child exit; semantic facts stay separate from replay evidence.
use super::*;

#[derive(Clone, Debug)]
pub(crate) struct CpuSourceKnownControlExit {
    metadata: FrozenWorkerJobExit,
    replay: Option<o::CpuSymbolicRootReplay>,
}
impl CpuSourceKnownControlExit {
    pub(in crate::check::shared_templates) fn metadata(&self) -> &FrozenWorkerJobExit {
        &self.metadata
    }
    pub(crate) fn same_metadata(
        &self,
        other: &Self,
        budget: &mut o::CursorBudget,
    ) -> Result<bool, o::CursorError> {
        budget.charge_metadata(
            self.metadata.count().saturating_add(other.metadata.count()),
            0,
            0,
        )?;
        Ok(self.metadata == other.metadata)
    }
    pub(crate) fn same_retained_replay(&self, other: &Self) -> bool {
        match (&self.replay, &other.replay) {
            (Some(left), Some(right)) => std::ptr::eq(left.terminal(), right.terminal()),
            (None, None) => true,
            _ => false,
        }
    }
}
impl ControlRelationState {
    pub(in crate::check::shared_templates) fn snapshot_known_control_exit(
        &self,
        identity: ControlIdentity,
        budget: &mut o::CursorBudget,
    ) -> Result<Option<CpuSourceKnownControlExit>, o::CursorError> {
        budget.charge_metadata(self.pending_exits.len().saturating_add(1), 0, 0)?;
        let Some(exit) = self.pending_exits.get(&identity) else {
            return Ok(None);
        };
        let metadata = FrozenWorkerJobExit::freeze(exit, budget)?;
        let mut replay = None;
        budget.charge_metadata(1, 0, 0)?;
        match exit {
            WorkerJobExit::PrestartCancelled => {}
            WorkerJobExit::Running(running) => {
                let (entries, bytes) = running.replay.copy_cost()?;
                budget.charge_metadata(entries, entries, bytes)?;
                replay = Some(running.replay.clone());
            }
        }
        budget.charge_metadata(1, 1, std::mem::size_of::<CpuSourceKnownControlExit>())?;
        Ok(Some(CpuSourceKnownControlExit { metadata, replay }))
    }
}
