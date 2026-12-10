use super::*;

#[path = "cpu_source_bottom_alpha.rs"]
mod alpha;
#[path = "cpu_source_bottom_custody.rs"]
mod custody;
#[path = "cpu_source_bottom_obligations.rs"]
mod obligations;
#[path = "cpu_source_bottom_selected_custody.rs"]
mod selected_custody;
#[path = "cpu_source_bottom_universal_k.rs"]
mod universal_k;
#[path = "cpu_source_bottom_unknown_k.rs"]
mod unknown_k;

pub(crate) use selected_custody::CpuSourceOutputControlCustody;
use universal_k::SourceDeclaredControlProjection;
pub(crate) use universal_k::{
    CpuSourceUniversalKBorrowEnd, CpuSourceUniversalKCarry, CpuSourceUniversalKDomain,
    CpuSourceUniversalKOwnedExport,
};
pub(super) use unknown_k::SourceConditionalTypeRoot;
use unknown_k::{SourceBottomPopulated, SourceDeclaredEnvelope};
pub(crate) use unknown_k::{SourceConditionalEnvelope, SourceConditionalOrigins};

// Artifact only: shared_templates.rs additions beside World.
// SourceBottomControl is the C sidecar of CpuSymbolicBottomSession. The original
// Lower dispatcher owns World.cpu. Every sidecar operation and observation runs
// under cpu_with_original_bottom_control; parked `current` is not authority.
fn source_bottom_error(code: &'static str, message: &str) -> o::CursorError {
    o::CursorError {
        code,
        message: message.to_owned(),
    }
}

#[derive(Clone)]
struct SourceBottomClaim {
    mode: ParameterMode,
    physical: Vec<o::CpuSymbolicBottomStorageSnapshot>,
    logical: Vec<o::CpuSymbolicBottomLogicalSnapshot>,
    current_physical: Vec<o::CpuSymbolicBottomStorageSnapshot>,
    current_logical: Vec<o::CpuSymbolicBottomLogicalSnapshot>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SourceBottomBirth {
    scope: Option<regions::ControlScope>,
    source: Region,
    envelope: Option<SourceConditionalEnvelope>,
}

#[derive(Clone)]
pub(crate) struct SourceBottomControl {
    pub(crate) current: regions::ControlRelationState,
    lifetimes: std::rc::Rc<o::CpuSymbolicBottomSourceLifetimes>,
    births: BTreeMap<o::CpuSymbolicBottomTerm, SourceBottomBirth>,
    loan_births: BTreeMap<o::CpuSymbolicBottomLoan, SourceBottomBirth>,
    logical_births: BTreeMap<o::CpuSymbolicBottomLogicalRoot, SourceBottomBirth>,
    logical_loan_births: BTreeMap<o::CpuSymbolicBottomLogicalLoan, SourceBottomBirth>,
    scope_parents: BTreeMap<regions::ControlScope, Option<regions::ControlScope>>,
    seeded: bool,
    exported_control_custody: BTreeMap<usize, std::rc::Rc<CpuSourceOutputControlCustody>>,
    declared: BTreeMap<usize, std::rc::Rc<SourceDeclaredEnvelope>>,
    unknown_namespace: usize,
    declared_nested: BTreeMap<(usize, Vec<usize>), UniversalWorker>,
    populated: BTreeMap<o::CpuSymbolicBottomDeclaredSlotKey, SourceBottomPopulated>,
    universal_k: Vec<std::rc::Rc<CpuSourceUniversalKDomain>>,
    carried_universal_k: Vec<std::rc::Rc<CpuSourceUniversalKCarry>>,
    owned_universal_k: Vec<std::rc::Rc<CpuSourceUniversalKOwnedExport>>,
    outside_universal_k: Vec<std::rc::Rc<CpuSourceUniversalKBorrowEnd>>,
    universal_lexical_births: Vec<std::rc::Rc<o::CpuSourceUniversalLexicalBirth>>,
    declared_control_projections: Vec<std::rc::Rc<SourceDeclaredControlProjection>>,
}

impl SourceBottomControl {
    pub(crate) fn copy_cost(&self) -> Result<(usize, usize), o::CursorError> {
        let mut units = self.current.source_state_count();
        for count in [
            self.births.len(),
            self.loan_births.len(),
            self.logical_births.len(),
            self.logical_loan_births.len(),
            self.scope_parents.len(),
        ] {
            units = units
                .checked_add(count)
                .ok_or_else(|| source_bottom_error("O300", "source birth copy count overflow"))?;
        }
        for count in [
            self.unknown_copy_cost(),
            self.universal_k.len(),
            self.carried_universal_k.len(),
            self.outside_universal_k.len(),
            self.universal_lexical_births.len(),
        ] {
            units = units.checked_add(count).ok_or_else(|| {
                source_bottom_error("O300", "source conditional custody copy count overflow")
            })?;
        }
        for ((_, path), worker) in &self.declared_nested {
            for count in [
                path.len(),
                worker.parameters.len(),
                worker.inputs.len(),
                worker.outputs.len(),
                worker.modes.len(),
            ] {
                units = units.checked_add(count).ok_or_else(|| {
                    source_bottom_error("O300", "source nested worker copy count overflow")
                })?;
            }
            for relation in &worker.relations {
                units = units
                    .checked_add(
                        relation
                            .as_ref()
                            .map_or(1, |relation| relation.path.len().saturating_add(4)),
                    )
                    .ok_or_else(|| {
                        source_bottom_error("O300", "source nested result-loan copy count overflow")
                    })?;
            }
        }
        for key in self.populated.keys() {
            units = units.checked_add(key.control_path().len()).ok_or_else(|| {
                source_bottom_error("O300", "source populated slot copy count overflow")
            })?;
        }
        let mut extra_work = self.owned_universal_k.len();
        let mut extra_bytes = self
            .owned_universal_k
            .len()
            .checked_mul(std::mem::size_of::<
                std::rc::Rc<CpuSourceUniversalKOwnedExport>,
            >())
            .ok_or_else(|| source_bottom_error("O300", "owning universal K copy bytes overflow"))?;
        for (work, bytes) in [
            self.exported_control_copy_cost()?,
            self.declared_control_projection_copy_cost()?,
        ] {
            extra_work = extra_work
                .checked_add(work)
                .ok_or_else(|| source_bottom_error("O300", "packet custody copy work overflow"))?;
            extra_bytes = extra_bytes
                .checked_add(bytes)
                .ok_or_else(|| source_bottom_error("O300", "packet custody copy bytes overflow"))?;
        }
        let work = units
            .checked_add(extra_work)
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| source_bottom_error("O300", "source custody copy work overflow"))?;
        let unit_bytes = std::mem::size_of::<Value>().max(192);
        let bytes = units
            .checked_mul(unit_bytes)
            .and_then(|n| n.checked_add(std::mem::size_of::<Self>()))
            .and_then(|n| n.checked_add(extra_bytes))
            .ok_or_else(|| source_bottom_error("O300", "source custody copy bytes overflow"))?;
        Ok((work, bytes))
    }
}

// ARTIFACT ONLY. check/shared_templates.rs. This checkpoint compares one local
// SAME-session pure control state; it grants no STEP, coverage, or exit authority.
// Both methods run only INSIDE cpu_bottom_operation while World.cpu is swapped
// into SourceBottomControl.current. Immutable census/alpha callbacks differ.
pub(crate) struct SourceBottomCurrentCheckpoint {}
// check.rs re-export SourceBottomCurrentCheckpoint with SourceBottomControl.

pub(crate) type CpuSymbolicBottomSourceControlOperation =
    crate::check::cpu_control_relations::ControlTransition<
        Ty,
        UniversalWorker,
        Value,
        SourceConditionalEnvelope,
    >;
type CpuBottomActualSourceControlReceipt =
    crate::check::cpu_control_relations::ControlTransitionReceipt<
        Ty,
        UniversalWorker,
        Value,
        SourceConditionalEnvelope,
    >;
pub(crate) struct CpuSymbolicBottomSourceControlCommit {
    actual_receipt: CpuBottomActualSourceControlReceipt,
}
impl CpuSymbolicBottomSourceControlCommit {
    pub(crate) fn operation(&self) -> &CpuSymbolicBottomSourceControlOperation {
        self.actual_receipt.operation()
    }
    pub(crate) fn entered_scope(&self) -> Option<regions::ControlScope> {
        use crate::check::cpu_control_relations::{
            ControlTransition as T, ControlTransitionResult as R,
        };
        match (self.operation(), self.result()) {
            (T::ScopeEnter, R::Scope(scope)) => Some(*scope),
            _ => None,
        }
    }
    pub(crate) fn result(
        &self,
    ) -> &crate::check::cpu_control_relations::ControlTransitionResult<Ty, SourceConditionalEnvelope>
    {
        self.actual_receipt.result()
    }
}

#[path = "cpu_source_bottom_return_k.rs"]
mod return_k;
