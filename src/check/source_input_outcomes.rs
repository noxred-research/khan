//! Live original Outcome entry provenance. Never emitted into frozen semantic rows.
use super::*;

type SourceOriginalOutcomeEntry =
    crate::check::cpu_control_relations::ControlOriginalInputOutcomeEntry<
        Ty,
        UniversalWorker,
        Value,
        SourceConditionalEnvelope,
    >;
#[derive(Debug)]
pub(crate) struct CpuOriginalInputOutcomeEntryAnchor {
    identity: std::rc::Rc<()>,
}
impl PartialEq for CpuOriginalInputOutcomeEntryAnchor {
    fn eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.identity, &other.identity)
    }
}
impl Eq for CpuOriginalInputOutcomeEntryAnchor {}
impl CpuOriginalInputOutcomeEntryAnchor {
    pub(super) fn from_actual_entry(
        entry: SourceOriginalOutcomeEntry,
        budget: &mut o::CursorBudget,
    ) -> Result<std::rc::Rc<Self>, o::CursorError> {
        let units = entry.count_tokens(|worker| {
            worker
                .parameters
                .len()
                .saturating_add(worker.inputs.len())
                .saturating_add(worker.outputs.len())
                .saturating_add(worker.modes.len())
                .saturating_add(worker.relations.iter().fold(0usize, |n, relation| {
                    n.saturating_add(
                        relation
                            .as_ref()
                            .map_or(1, |r| r.path.len().saturating_add(3)),
                    )
                }))
                .saturating_add(2)
        });
        budget.charge_metadata(
            units.saturating_add(2),
            2,
            std::mem::size_of::<Self>()
                .checked_add(64)
                .ok_or_else(|| o::CursorError {
                    code: "O300",
                    message: "original Outcome entry anchor metadata overflow".into(),
                })?,
        )?;
        Ok(std::rc::Rc::new(Self {
            identity: std::rc::Rc::new(()),
        }))
    }
}
