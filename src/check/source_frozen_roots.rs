//! Pure, budgeted semantic projections; authentic live receipts remain in World.
use super::*;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FrozenSourceRootRelation {
    pub(super) inherited: o::CpuInheritedOrigin,
    pub(super) input: usize,
    pub(super) path: Vec<LoanPathStep>,
    pub(super) permission: LoanKind,
    pub(super) equation: o::CpuStorageEquationKey,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FrozenSourceRootSummary {
    pub(super) origins: Vec<o::CpuInheritedOrigin>,
    pub(super) relations: Vec<FrozenSourceRootRelation>,
    pub(super) kernel: Option<o::CpuSymbolicRootKey>,
    pub(super) units: usize,
}
impl FrozenSourceRootSummary {
    pub(super) fn freeze(
        source: &SourceRootSummary,
        budget: &mut o::CursorBudget,
    ) -> Result<Self, o::CursorError> {
        let mut relations = Vec::new();
        let mut units = source.count();
        budget.charge_metadata(
            units,
            units,
            units.checked_mul(256).ok_or_else(|| o::CursorError {
                code: "O300",
                message: "pure source root projection metadata overflow".into(),
            })?,
        )?;
        relations
            .try_reserve_exact(source.relations.len())
            .map_err(|_| o::CursorError {
                code: "O300",
                message: "pure source root relation reservation failed".into(),
            })?;
        for relation in &source.relations {
            let equation = relation.proof.equation_key(budget)?;
            units = units
                .checked_add(equation.comparison_work()?)
                .ok_or_else(|| o::CursorError {
                    code: "O300",
                    message: "pure source root equation comparison work overflow".into(),
                })?;
            relations.push(FrozenSourceRootRelation {
                inherited: relation.inherited.clone(),
                input: relation.input,
                path: relation.path.clone(),
                permission: relation.permission,
                equation,
            });
        }
        let kernel = source
            .kernel
            .as_ref()
            .map(|kernel| kernel.stable_key().clone());
        if let Some(kernel) = &kernel {
            units = units
                .checked_add(kernel.comparison_work()?)
                .ok_or_else(|| o::CursorError {
                    code: "O300",
                    message: "pure source root graph comparison work overflow".into(),
                })?;
        }
        Ok(Self {
            origins: source.origins.clone(),
            relations,
            kernel,
            units,
        })
    }
    pub(super) fn count(&self) -> usize {
        self.units
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::check::shared_templates) struct FrozenWorkerCallExit {
    pub(super) kind: Option<WorkerExitKind>,
    pub(super) origin: Option<WorkerFailureOrigin>,
    pub(super) roots: FrozenSourceRootSummary,
}
impl FrozenWorkerCallExit {
    pub(super) fn freeze(
        exit: &WorkerCallExit,
        budget: &mut o::CursorBudget,
    ) -> Result<Self, o::CursorError> {
        Ok(Self {
            kind: exit.kind,
            origin: exit.origin.clone(),
            roots: FrozenSourceRootSummary::freeze(&exit.roots, budget)?,
        })
    }
}
impl FrozenWorkerJobExit {
    pub(super) fn freeze(
        exit: &WorkerJobExit,
        budget: &mut o::CursorBudget,
    ) -> Result<Self, o::CursorError> {
        fn visit(
            exit: &WorkerJobExit,
            depth: usize,
            budget: &mut o::CursorBudget,
        ) -> Result<FrozenWorkerJobExit, o::CursorError> {
            if depth >= 128 {
                return Err(o::CursorError {
                    code: "O300",
                    message: "source stopped child projection depth exhausted".into(),
                });
            }
            budget.charge_metadata(1, 1, std::mem::size_of::<FrozenWorkerJobExit>())?;
            Ok(match exit {
                WorkerJobExit::PrestartCancelled => FrozenWorkerJobExit::PrestartCancelled,
                WorkerJobExit::Running(exit) => {
                    FrozenWorkerJobExit::Running(FrozenWorkerCallExit::freeze(exit, budget)?)
                }
            })
        }
        visit(exit, 0, budget)
    }
}
