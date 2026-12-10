//! Private, invocation-bound relational source lifetime facts.
//!
//! These are not a serialization format or a source authority constructor.
//! Resource lowering owns source authentication; ownership transitions derive
//! the facts. Candidate equations never stand in for a sealed body proof.
use crate::type_context::OwnershipShape;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Lifetime {
    FunctionRoot,
    Input(usize),
    /// Invocation-local index into the exact inherited CPU envelope/path table.
    CpuCapture(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Requirement {
    Equal(Lifetime, Lifetime),
    Outlives(Lifetime, Lifetime),
    StrictOutlives(Lifetime, Lifetime),
}

impl Requirement {
    pub(crate) fn normalized(self) -> Option<Self> {
        match self {
            Self::Equal(a, b) if a == b => None,
            Self::Outlives(a, b) if a == b || a == Lifetime::FunctionRoot => None,
            Self::Equal(a, b) if b < a => Some(Self::Equal(b, a)),
            other => Some(other),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Target {
    OwnedResult(usize),
    MutablePoststate(usize),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Storage {
    pub(crate) target: Target,
    pub(crate) shape: OwnershipShape,
    pub(crate) root: Lifetime,
    pub(crate) leaves: Vec<(Vec<usize>, Lifetime)>,
}

impl Storage {
    pub(crate) fn copy_cost(&self) -> Option<(usize, usize)> {
        self.leaves.iter().try_fold(
            (
                self.shape.selection_work().checked_add(1)?,
                std::mem::size_of::<Self>(),
            ),
            |(entries, bytes), (path, _)| {
                Some((
                    entries.checked_add(path.len().checked_add(1)?)?,
                    bytes
                        .checked_add(std::mem::size_of::<(Vec<usize>, Lifetime)>())?
                        .checked_add(path.len().checked_mul(std::mem::size_of::<usize>())?)?,
                ))
            },
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PayloadSelection {
    pub(crate) handle: OwnershipShape,
    pub(crate) shape: OwnershipShape,
    pub(crate) path: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct BorrowedSelection {
    pub(crate) result_ordinal: usize,
    pub(crate) input_ordinal: usize,
    pub(crate) kind: crate::ownership::LoanKind,
    pub(crate) shape: OwnershipShape,
    pub(crate) path: Vec<usize>,
    pub(crate) payload: Vec<PayloadSelection>,
}
impl BorrowedSelection {
    pub(crate) fn copy_cost(&self) -> Option<(usize, usize)> {
        self.payload.iter().try_fold(
            (
                self.path
                    .len()
                    .checked_add(self.shape.selection_work())?
                    .checked_add(1)?,
                std::mem::size_of::<Self>()
                    .checked_add(self.path.len().checked_mul(std::mem::size_of::<usize>())?)?,
            ),
            |(entries, bytes), payload| {
                Some((
                    entries
                        .checked_add(payload.path.len())?
                        .checked_add(payload.handle.selection_work())?
                        .checked_add(payload.shape.selection_work())?
                        .checked_add(1)?,
                    bytes
                        .checked_add(std::mem::size_of::<PayloadSelection>())?
                        .checked_add(
                            payload
                                .path
                                .len()
                                .checked_mul(std::mem::size_of::<usize>())?,
                        )?,
                ))
            },
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Case {
    pub(crate) entries: Vec<(usize, OwnershipShape)>,
    pub(crate) targets: Vec<Storage>,
    pub(crate) requirements: Vec<Requirement>,
    pub(crate) borrowed: Vec<BorrowedSelection>,
}

impl Case {
    pub(crate) fn copy_cost(&self) -> Option<(usize, usize)> {
        let entries = self
            .entries
            .iter()
            .try_fold(self.requirements.len(), |n, (_, shape)| {
                n.checked_add(shape.selection_work())?.checked_add(1)
            })?;
        let bytes = std::mem::size_of::<Self>()
            .checked_add(
                self.entries
                    .len()
                    .checked_mul(std::mem::size_of::<(usize, OwnershipShape)>())?,
            )?
            .checked_add(
                self.requirements
                    .len()
                    .checked_mul(std::mem::size_of::<Requirement>())?,
            )?;
        let (entries, bytes) =
            self.targets
                .iter()
                .try_fold((entries, bytes), |(entries, bytes), target| {
                    let (more_entries, more_bytes) = target.copy_cost()?;
                    Some((
                        entries.checked_add(more_entries)?,
                        bytes.checked_add(more_bytes)?,
                    ))
                })?;
        self.borrowed
            .iter()
            .try_fold((entries, bytes), |(entries, bytes), borrowed| {
                let (more_entries, more_bytes) = borrowed.copy_cost()?;
                Some((
                    entries.checked_add(more_entries)?,
                    bytes.checked_add(more_bytes)?,
                ))
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Status {
    Unresolved,
    NoNormalReturn,
    Checked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Phase {
    Equations,
    Sealed,
}

pub(crate) type SafetyEnvelope = (Vec<(usize, OwnershipShape)>, Vec<Requirement>);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FunctionSummary {
    /// Every stored tuple has grounded owner and borrowed coordinates.
    pub(crate) cases: Vec<Case>,
    pub(crate) safety: Vec<SafetyEnvelope>,
    pub(crate) status: Status,
}

impl Default for FunctionSummary {
    fn default() -> Self {
        Self {
            cases: Vec::new(),
            safety: Vec::new(),
            status: Status::Unresolved,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Table {
    pub(crate) functions: Vec<FunctionSummary>,
    pub(crate) phase: Phase,
}
