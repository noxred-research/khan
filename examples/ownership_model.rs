//! Exhaustive finite heap-owner/loan model compared with the production verifier.
//! This is bounded correspondence evidence, not an unbounded soundness proof.
//! Three owner places, two loan IDs, heap region zero, and 39 actions per state.
//! Breadth-first search checks one shortest witness prefix per abstract state.
//! Cleanup progress means an existing finite EndLoan/Drop path, not all-path termination.
//! Embedded source hashes identify build inputs, not an authenticated compiler/linker.
use khan::ast::Type;
use khan::ownership::{
    AccessKind, BasicBlock, BlockId, Capabilities, LoanId, LoanKind, Op, OwnershipProgram, Place,
    Region, Terminator, VerificationLimits, verify,
};
use khan::type_context::{OwnershipShape, RawTypeTable, TypeContext, TypeDefinition};
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// Negative controls: each removes one guard of one construct and must be rejected by production.
static CANARY: AtomicU8 = AtomicU8::new(0);
const CANARY_RENAMED_JOIN_LOANS: u8 = 1;
const CANARY_LOOP_REPLACEMENT: u8 = 2;
const CANARY_RETAIN_THROUGH_EXCLUSIVE: u8 = 3;
const CANARY_WRITE_THROUGH_SHARED_VIEW: u8 = 4;
const CANARY_CROSS_ROOT_JOIN: u8 = 5;
fn canary(kind: u8) -> bool {
    CANARY.load(Ordering::Relaxed) == kind
}

const PLACES: usize = 3;
const LOANS: usize = 2;
const STATE_LIMIT: usize = 10_000;

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Model {
    owners: [Option<u8>; PLACES],
    loans: [Option<(u8, bool)>; LOANS],
}

impl Model {
    fn compatible(&self, allocation: u8, exclusive: bool) -> bool {
        self.loans
            .iter()
            .flatten()
            .all(|&(root, writer)| root != allocation || (!exclusive && !writer))
    }

    fn transition(&self, op: &Op, canary: bool) -> Option<Self> {
        let mut next = self.clone();
        match *op {
            Op::Allocate { place, .. } => {
                let slot = next.owners.get_mut(place.0 as usize)?;
                if slot.is_some() {
                    return None;
                }
                let allocation = (0..PLACES as u8).find(|id| !self.owners.contains(&Some(*id)))?;
                *slot = Some(allocation);
            }
            Op::Move { from, to } => {
                let allocation = self.owners[from.0 as usize]?;
                if self.owners[to.0 as usize].is_some()
                    || self.loans.iter().flatten().any(|&(id, _)| id == allocation)
                {
                    return None;
                }
                next.owners[from.0 as usize] = None;
                next.owners[to.0 as usize] = Some(allocation);
            }
            Op::Access { place, kind } => {
                let allocation = self.owners[place.0 as usize]?;
                if !self.compatible(allocation, kind == AccessKind::Write) {
                    return None;
                }
            }
            Op::Drop { place } => {
                let allocation = self.owners[place.0 as usize]?;
                if self.loans.iter().flatten().any(|&(id, _)| id == allocation) {
                    return None;
                }
                next.owners[place.0 as usize] = None;
            }
            Op::Borrow {
                loan, place, kind, ..
            } => {
                let allocation = self.owners[place.0 as usize]?;
                let exclusive = kind == LoanKind::Exclusive;
                if self.loans[loan.0 as usize].is_some()
                    || (!canary && !self.compatible(allocation, exclusive))
                {
                    return None;
                }
                next.loans[loan.0 as usize] = Some((allocation, exclusive));
            }
            Op::AccessLoan { loan, kind } => {
                let (_, exclusive) = self.loans[loan.0 as usize]?;
                if kind == AccessKind::Write && !exclusive {
                    return None;
                }
            }
            Op::EndLoan { loan } => {
                self.loans[loan.0 as usize]?;
                next.loans[loan.0 as usize] = None;
            }
            _ => unreachable!("operation is outside the declared finite model"),
        }
        Some(next)
    }

    fn invariant(&self) -> bool {
        self.owners
            .iter()
            .enumerate()
            .all(|(slot, owner)| owner.is_none() || !self.owners[..slot].contains(owner))
            && self
                .loans
                .iter()
                .flatten()
                .all(|&(root, _)| self.owners.contains(&Some(root)))
            && self.loans.iter().flatten().all(|&(root, exclusive)| {
                !exclusive
                    || self
                        .loans
                        .iter()
                        .flatten()
                        .filter(|&&(id, _)| id == root)
                        .count()
                        == 1
            })
    }

    fn cleanup(&self) -> Vec<Op> {
        let mut operations = Vec::with_capacity(PLACES + LOANS);
        for (id, loan) in self.loans.iter().enumerate() {
            if loan.is_some() {
                operations.push(Op::EndLoan {
                    loan: LoanId(id as u32),
                });
            }
        }
        for (id, owner) in self.owners.iter().enumerate() {
            if owner.is_some() {
                operations.push(Op::Drop {
                    place: Place(id as u32),
                });
            }
        }
        operations
    }

    fn check_progress(&self) -> Result<(), String> {
        let mut state = self.clone();
        for action in self.cleanup() {
            state = state
                .transition(&action, false)
                .ok_or_else(|| format!("MODEL_PROGRESS: blocked cleanup {action:?}"))?;
        }
        if state != Self::default() {
            return Err("MODEL_PROGRESS: cleanup did not reach empty terminal state".into());
        }
        Ok(())
    }
}

fn alphabet() -> Vec<Op> {
    let mut actions = Vec::new();
    for p in 0..PLACES as u32 {
        let place = Place(p);
        actions.push(Op::Allocate {
            place,
            region: Region(0),
            capabilities: Capabilities {
                transfer: true,
                share: true,
            },
        });
        actions.push(Op::Drop { place });
        for to in 0..PLACES as u32 {
            actions.push(Op::Move {
                from: place,
                to: Place(to),
            });
        }
        for kind in [AccessKind::Read, AccessKind::Write] {
            actions.push(Op::Access { place, kind });
        }
        for l in 0..LOANS as u32 {
            for kind in [LoanKind::Shared, LoanKind::Exclusive] {
                actions.push(Op::Borrow {
                    loan: LoanId(l),
                    place,
                    kind,
                    region: Region(0),
                });
            }
        }
    }
    for l in 0..LOANS as u32 {
        let loan = LoanId(l);
        actions.push(Op::EndLoan { loan });
        for kind in [AccessKind::Read, AccessKind::Write] {
            actions.push(Op::AccessLoan { loan, kind });
        }
    }
    actions
}

fn compare(
    prefix: &[Op],
    action: &Op,
    state: &Model,
    candidate: Option<&Model>,
) -> Result<(), String> {
    let mut operations = prefix.to_vec();
    operations.push(action.clone());
    operations.extend(candidate.unwrap_or(state).cleanup());
    let program = OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![BasicBlock {
            id: BlockId(0),
            operations,
            terminator: Terminator::Return,
        }],
    };
    match (candidate, verify(&program, &VerificationLimits::default())) {
        (Some(_), Ok(certificate)) => {
            let exits = certificate.exit_summaries();
            if exits.len() != 1
                || exits[0].block != BlockId(0)
                || exits[0].retained_allocations != 0
                || exits[0].returned_allocations != 0
                || exits[0].pending_jobs != 0
                || exits[0].quarantined_jobs != 0
                || !exits[0].returned_borrows.is_empty()
            {
                return Err(
                    "MODEL_CLEANUP: cleanup did not certify one empty terminal exit".into(),
                );
            }
            Ok(())
        }
        (None, Err(error)) if error.operation == Some(prefix.len()) => Ok(()),
        (expected, actual) => Err(format!(
            "MODEL_MISMATCH: action {action:?}, expected accepted={}, actual={actual:?}, prefix={prefix:?}",
            expected.is_some()
        )),
    }
}

struct Straight {
    prefixes: BTreeMap<Model, Vec<Op>>,
    actions: usize,
    accepted: usize,
    rejected: usize,
    deepest: usize,
}

fn straight_line(canary: bool) -> Result<Straight, String> {
    let actions = alphabet();
    let initial = Model::default();
    let mut prefixes = BTreeMap::from([(initial.clone(), Vec::<Op>::new())]);
    let mut queue = VecDeque::from([initial]);
    let mut accepted = 0usize;
    let mut rejected = 0usize;
    let mut deepest = 0usize;
    while let Some(state) = queue.pop_front() {
        let prefix = prefixes[&state].clone();
        deepest = deepest.max(prefix.len());
        if !state.invariant() {
            return Err(format!("MODEL_INVARIANT: {state:?}"));
        }
        state.check_progress()?;
        for action in &actions {
            let candidate = state.transition(action, canary);
            compare(&prefix, action, &state, candidate.as_ref())?;
            match candidate {
                Some(next) => {
                    accepted += 1;
                    if !next.invariant() {
                        return Err(format!("MODEL_PRESERVATION: {action:?}"));
                    }
                    if !prefixes.contains_key(&next) {
                        if prefixes.len() >= STATE_LIMIT {
                            return Err("MODEL_BUDGET: state ceiling reached before closure".into());
                        }
                        let mut witness = prefix.clone();
                        witness.push(action.clone());
                        prefixes.insert(next.clone(), witness);
                        queue.push_back(next);
                    }
                }
                None => rejected += 1,
            }
        }
    }
    Ok(Straight {
        prefixes,
        actions: actions.len(),
        accepted,
        rejected,
        deepest,
    })
}

// ---------------------------------------------------------------------------------------------
// Control flow: branch/join diamonds and loop backedges over the same heap-owner/loan rules.
//
// Allocation identity matters at joins, so this part of the model tracks the origin of every
// owner: the (block, operation) of the Allocate that created it. Moves keep the origin; loans name
// the origin. The straight-line closure above is unchanged; control programs hang off its states.

type Origin = (u8, u8);

/// Owner origin, loan target origin, exclusivity and the origin of the Borrow that created the loan.
type LoanFact = (Origin, bool, Origin);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Tracked {
    owners: [Option<Origin>; PLACES],
    loans: [Option<LoanFact>; LOANS],
}

impl Tracked {
    fn named(&self, origin: Origin) -> bool {
        self.loans.iter().flatten().any(|&(id, _, _)| id == origin)
    }

    fn compatible(&self, origin: Origin, exclusive: bool) -> bool {
        self.loans
            .iter()
            .flatten()
            .all(|&(id, writer, _)| id != origin || (!exclusive && !writer))
    }

    /// Same rules M01-M10 as `Model::transition`, with origins instead of reusable labels.
    fn step(&self, op: &Op, at: Origin) -> Option<Self> {
        let mut next = self.clone();
        match *op {
            Op::Allocate { place, .. } => {
                let slot = next.owners.get_mut(place.0 as usize)?;
                if slot.is_some() {
                    return None;
                }
                *slot = Some(at);
            }
            Op::Move { from, to } => {
                let origin = self.owners[from.0 as usize]?;
                if self.owners[to.0 as usize].is_some() || self.named(origin) {
                    return None;
                }
                next.owners[from.0 as usize] = None;
                next.owners[to.0 as usize] = Some(origin);
            }
            Op::Access { place, kind } => {
                let origin = self.owners[place.0 as usize]?;
                if !self.compatible(origin, kind == AccessKind::Write) {
                    return None;
                }
            }
            Op::Drop { place } => {
                let origin = self.owners[place.0 as usize]?;
                if self.named(origin) {
                    return None;
                }
                next.owners[place.0 as usize] = None;
            }
            Op::Borrow {
                loan, place, kind, ..
            } => {
                let origin = self.owners[place.0 as usize]?;
                let exclusive = kind == LoanKind::Exclusive;
                if self.loans[loan.0 as usize].is_some() || !self.compatible(origin, exclusive) {
                    return None;
                }
                next.loans[loan.0 as usize] = Some((origin, exclusive, at));
            }
            Op::AccessLoan { loan, kind } => {
                let (_, exclusive, _) = self.loans[loan.0 as usize]?;
                if kind == AccessKind::Write && !exclusive {
                    return None;
                }
            }
            Op::EndLoan { loan } => {
                self.loans[loan.0 as usize]?;
                next.loans[loan.0 as usize] = None;
            }
            _ => unreachable!("operation is outside the declared finite model"),
        }
        Some(next)
    }

    fn run(&self, operations: &[Op], block: u8) -> Option<Self> {
        let mut state = self.clone();
        for (index, op) in operations.iter().enumerate() {
            state = state.step(op, (block, index as u8))?;
        }
        Some(state)
    }

    /// Acyclic join of the two diamond arms (blocks 1 and 2). Loans, including the operation that
    /// created each, and surviving pre-branch owner identities must agree exactly. Owners created
    /// separately inside the two arms are fresh alternatives and reconcile when no loan names them.
    fn join(&self, other: &Self) -> Option<Self> {
        let provenance = |loans: &[Option<LoanFact>; LOANS]| {
            loans.map(|loan| {
                loan.map(|(target, exclusive, at)| {
                    (
                        target,
                        exclusive,
                        if canary(CANARY_RENAMED_JOIN_LOANS) {
                            (0, 0)
                        } else {
                            at
                        },
                    )
                })
            })
        };
        if provenance(&self.loans) != provenance(&other.loans) {
            return None;
        }
        let mut merged = self.clone();
        for place in 0..PLACES {
            match (self.owners[place], other.owners[place]) {
                (None, None) => {}
                (Some(x), Some(y)) if x == y => {}
                (Some(x), Some(y)) if x.0 == 1 && y.0 == 2 && !self.named(x) && !other.named(y) => {
                    merged.owners[place] = Some((u8::MAX, place as u8));
                }
                _ => return None,
            }
        }
        Some(merged)
    }

    fn cleanup(&self) -> Vec<Op> {
        let mut operations = Vec::new();
        for (id, loan) in self.loans.iter().enumerate() {
            if loan.is_some() {
                operations.push(Op::EndLoan {
                    loan: LoanId(id as u32),
                });
            }
        }
        for (id, owner) in self.owners.iter().enumerate() {
            if owner.is_some() {
                operations.push(Op::Drop {
                    place: Place(id as u32),
                });
            }
        }
        operations
    }
}

/// Equality that forgets owner and loan provenance: the straight-line model's notion of state.
fn abstract_equal(left: &Tracked, right: &Tracked) -> bool {
    let owners = |state: &Tracked| state.owners.map(|owner| owner.is_some());
    let loans = |state: &Tracked| {
        state.loans.map(|loan| {
            loan.map(|(target, exclusive, _)| {
                (
                    state.owners.iter().position(|owner| *owner == Some(target)),
                    exclusive,
                )
            })
        })
    };
    owners(left) == owners(right) && loans(left) == loans(right)
}

fn block(id: u32, operations: Vec<Op>, terminator: Terminator) -> BasicBlock {
    BasicBlock {
        id: BlockId(id),
        operations,
        terminator,
    }
}

fn diamond(prefix: &[Op], yes: &[Op], no: &[Op], join: Vec<Op>) -> OwnershipProgram {
    OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            block(
                0,
                prefix.to_vec(),
                Terminator::Branch {
                    then_block: BlockId(1),
                    else_block: BlockId(2),
                },
            ),
            block(1, yes.to_vec(), Terminator::Goto(BlockId(3))),
            block(2, no.to_vec(), Terminator::Goto(BlockId(3))),
            block(3, join, Terminator::Return),
        ],
    }
}

fn natural_loop(prefix: &[Op], body: &[Op], exit: Vec<Op>) -> OwnershipProgram {
    OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            block(0, prefix.to_vec(), Terminator::Goto(BlockId(1))),
            block(
                1,
                vec![],
                Terminator::Branch {
                    then_block: BlockId(2),
                    else_block: BlockId(3),
                },
            ),
            block(2, body.to_vec(), Terminator::Goto(BlockId(1))),
            block(3, exit, Terminator::Return),
        ],
    }
}

/// Outcome signature that ignores which operation created a fresh owner or loan in `block_id`, but
/// keeps the identities of everything that existed before the branch.
type Signature = (
    Vec<Option<(bool, u8)>>,
    Vec<Option<(Option<usize>, bool, bool, u8)>>,
);

fn canonical(state: &Tracked, block_id: u8) -> Signature {
    let fresh = |origin: Origin| origin.0 == block_id;
    let owners = state
        .owners
        .iter()
        .map(|owner| owner.map(|origin| (fresh(origin), if fresh(origin) { 0 } else { origin.1 })))
        .collect();
    let loans = state
        .loans
        .iter()
        .map(|loan| {
            loan.map(|(origin, exclusive, at)| {
                let place = state.owners.iter().position(|owner| *owner == Some(origin));
                (
                    place,
                    exclusive,
                    fresh(at),
                    if fresh(at) { 0 } else { at.1 },
                )
            })
        })
        .collect();
    (owners, loans)
}

/// Distinct arm outcomes reachable from `start` in at most `length` accepted actions, one shortest
/// sequence per canonical outcome.
fn arm_outcomes(
    start: &Tracked,
    actions: &[Op],
    block_id: u8,
    length: usize,
) -> Vec<(Vec<Op>, Tracked)> {
    let mut seen = BTreeMap::new();
    let mut frontier = vec![(Vec::<Op>::new(), start.clone())];
    for _ in 0..=length {
        let mut next_frontier = Vec::new();
        for (sequence, state) in frontier {
            let key = canonical(&state, block_id);
            if seen.contains_key(&key) {
                continue;
            }
            seen.insert(key, (sequence.clone(), state.clone()));
            if sequence.len() < length {
                for action in actions {
                    if let Some(after) = state.step(action, (block_id, sequence.len() as u8)) {
                        let mut longer = sequence.clone();
                        longer.push(action.clone());
                        next_frontier.push((longer, after));
                    }
                }
            }
        }
        frontier = next_frontier;
    }
    seen.into_values().collect()
}

/// Rule family of an action, used to thin the repeated per-block rejection checks.
fn rule_key(op: &Op) -> (u8, bool) {
    match *op {
        Op::Allocate { .. } => (1, false),
        Op::Move { .. } => (2, false),
        Op::Access { kind, .. } => (3, kind == AccessKind::Write),
        Op::Drop { .. } => (4, false),
        Op::Borrow { kind, .. } => (5, kind == LoanKind::Exclusive),
        Op::AccessLoan { kind, .. } => (6, kind == AccessKind::Write),
        Op::EndLoan { .. } => (7, false),
        _ => unreachable!("operation is outside the declared finite model"),
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
struct ControlCounts {
    prefix_states: usize,
    diamond_joins_accepted: usize,
    diamond_joins_rejected: usize,
    reconciled_fresh_owner_joins: usize,
    diamond_arm_rejections: usize,
    loop_backedges_accepted: usize,
    loop_backedges_rejected: usize,
    loop_body_rejections: usize,
}

impl ControlCounts {
    fn add(&mut self, other: &Self) {
        self.prefix_states += other.prefix_states;
        self.diamond_joins_accepted += other.diamond_joins_accepted;
        self.diamond_joins_rejected += other.diamond_joins_rejected;
        self.reconciled_fresh_owner_joins += other.reconciled_fresh_owner_joins;
        self.diamond_arm_rejections += other.diamond_arm_rejections;
        self.loop_backedges_accepted += other.loop_backedges_accepted;
        self.loop_backedges_rejected += other.loop_backedges_rejected;
        self.loop_body_rejections += other.loop_body_rejections;
    }
}

enum Expect {
    Accept,
    Reject {
        code: Option<&'static str>,
        block: Option<u32>,
        operation: Option<usize>,
    },
}

fn check_exit(
    result: Result<khan::ownership::ValidatedOwnershipProgram, khan::ownership::OwnershipError>,
    expected: Expect,
    category: &str,
    context: impl FnOnce() -> String,
) -> Result<(), String> {
    match (&result, &expected) {
        (Ok(certificate), Expect::Accept) => {
            let exits = certificate.exit_summaries();
            if exits.len() != 1
                || exits[0].retained_allocations != 0
                || exits[0].returned_allocations != 0
                || exits[0].pending_jobs != 0
                || exits[0].quarantined_jobs != 0
            {
                return Err(format!("MODEL_CONTROL_CLEANUP: {category}: {}", context()));
            }
            Ok(())
        }
        (
            Err(error),
            Expect::Reject {
                code,
                block,
                operation,
            },
        ) if code.is_none_or(|code| error.code == code)
            && block.is_none_or(|block| error.block.0 == block)
            && operation.is_none_or(|operation| error.operation == Some(operation)) =>
        {
            Ok(())
        }
        _ => Err(format!(
            "MODEL_CONTROL_MISMATCH: {category}: expected_accept={}, actual={:?}: {}",
            matches!(expected, Expect::Accept),
            result
                .map(|_| ())
                .map_err(|error| (error.code, error.block.0, error.operation)),
            context()
        )),
    }
}

/// Control programs for one prefix state. Diamond joins pair every arm outcome of at most
/// `PAIR_ARM_LENGTH` actions with every other such outcome, and pair longer outcomes (at most
/// `ARM_LENGTH` actions) with the empty arm and with themselves. Loop bodies run every outcome of
/// at most `ARM_LENGTH` actions. Rejected actions are checked once per rule family.
fn control_for_state(prefix: &[Op], actions: &[Op]) -> Result<ControlCounts, String> {
    let limits = VerificationLimits::default();
    let mut counts = ControlCounts {
        prefix_states: 1,
        ..Default::default()
    };
    let start = Tracked::default()
        .run(prefix, 0)
        .ok_or("MODEL_CONTROL: witness prefix rejected by the tracked model")?;
    let mut families = std::collections::BTreeSet::new();
    for action in actions {
        if start.step(action, (1, 0)).is_some() || !families.insert(rule_key(action)) {
            continue;
        }
        for arm in [1u32, 2u32] {
            let body = vec![action.clone()];
            let program = if arm == 1 {
                diamond(prefix, &body, &[], vec![])
            } else {
                diamond(prefix, &[], &body, vec![])
            };
            check_exit(
                verify(&program, &limits),
                Expect::Reject {
                    code: None,
                    block: Some(arm),
                    operation: Some(0),
                },
                "diamond-arm-rejection",
                || format!("{action:?} prefix={prefix:?}"),
            )?;
            counts.diamond_arm_rejections += 1;
        }
        let program = natural_loop(prefix, std::slice::from_ref(action), vec![]);
        check_exit(
            verify(&program, &limits),
            Expect::Reject {
                code: None,
                block: Some(2),
                operation: Some(0),
            },
            "loop-body-rejection",
            || format!("{action:?} prefix={prefix:?}"),
        )?;
        counts.loop_body_rejections += 1;
    }
    let yes_arms = arm_outcomes(&start, actions, 1, ARM_LENGTH);
    let no_arms = arm_outcomes(&start, actions, 2, ARM_LENGTH);
    let mut pair =
        |yes: &[Op], yes_end: &Tracked, no: &[Op], no_end: &Tracked| -> Result<(), String> {
            let merged = yes_end.join(no_end);
            let join = merged.as_ref().map(Tracked::cleanup).unwrap_or_default();
            let expected = match &merged {
                Some(_) => Expect::Accept,
                None => Expect::Reject {
                    code: Some("O200"),
                    block: None,
                    operation: None,
                },
            };
            check_exit(
                verify(&diamond(prefix, yes, no, join), &limits),
                expected,
                if merged.is_some() {
                    "diamond-join-accepted"
                } else {
                    "diamond-join-rejected"
                },
                || format!("prefix={prefix:?} yes={yes:?} no={no:?}"),
            )?;
            if merged.is_some() {
                counts.diamond_joins_accepted += 1;
                if yes_end.owners != no_end.owners {
                    counts.reconciled_fresh_owner_joins += 1;
                }
            } else {
                counts.diamond_joins_rejected += 1;
            }
            Ok(())
        };
    for (yes, yes_end) in &yes_arms {
        for (no, no_end) in &no_arms {
            let short = yes.len() <= PAIR_ARM_LENGTH && no.len() <= PAIR_ARM_LENGTH;
            let long_with_peer = (yes.is_empty() || no.is_empty())
                || yes.iter().zip(no).all(|(a, b)| a == b) && yes.len() == no.len();
            if short || long_with_peer {
                pair(yes, yes_end, no, no_end)?;
            }
        }
    }
    for (body, end) in &no_arms {
        let accepted =
            *end == start || (canary(CANARY_LOOP_REPLACEMENT) && abstract_equal(end, &start));
        let program = natural_loop(
            prefix,
            body,
            if accepted { start.cleanup() } else { vec![] },
        );
        let expected = if accepted {
            Expect::Accept
        } else {
            Expect::Reject {
                code: Some("O200"),
                block: None,
                operation: None,
            }
        };
        check_exit(
            verify(&program, &limits),
            expected,
            if accepted {
                "loop-backedge-accepted"
            } else {
                "loop-backedge-rejected"
            },
            || format!("prefix={prefix:?} body={body:?}"),
        )?;
        if accepted {
            counts.loop_backedges_accepted += 1;
        } else {
            counts.loop_backedges_rejected += 1;
        }
    }
    Ok(counts)
}

const ARM_LENGTH: usize = 2;
const PAIR_ARM_LENGTH: usize = 1;

fn run_control(
    states: &BTreeMap<Model, Vec<Op>>,
    actions: &[Op],
    probe: bool,
) -> Result<ControlCounts, String> {
    // `Op` is not `Send`, so workers receive prefixes as alphabet positions and rebuild their own.
    let encoded: Vec<Vec<usize>> = states
        .values()
        .map(|prefix| {
            prefix
                .iter()
                .map(|op| {
                    actions
                        .iter()
                        .position(|action| action == op)
                        .expect("prefix action is in the alphabet")
                })
                .collect()
        })
        .collect();
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(16);
    let chunk = encoded.len().div_ceil(workers);
    let abort = AtomicBool::new(false);
    let abort = &abort;
    let results: Vec<Result<ControlCounts, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = encoded
            .chunks(chunk)
            .map(|slice| {
                scope.spawn(move || {
                    let actions = alphabet();
                    let mut total = ControlCounts::default();
                    let mut failures = Vec::new();
                    for indices in slice {
                        if abort.load(Ordering::Relaxed) {
                            break;
                        }
                        let prefix: Vec<Op> = indices
                            .iter()
                            .map(|&index| actions[index].clone())
                            .collect();
                        match control_for_state(&prefix, &actions) {
                            Ok(counts) => total.add(&counts),
                            Err(message) if probe => failures.push(message),
                            Err(message) => {
                                abort.store(true, Ordering::Relaxed);
                                return Err(message);
                            }
                        }
                    }
                    if failures.is_empty() {
                        Ok(total)
                    } else {
                        Err(failures.join("\n"))
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("control worker"))
            .collect()
    });
    let mut total = ControlCounts::default();
    let mut categories: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for result in results {
        match result {
            Ok(counts) => total.add(&counts),
            Err(messages) => {
                if !probe {
                    return Err(messages);
                }
                for message in messages.lines() {
                    let key = message.chars().take(110).collect::<String>();
                    let entry = categories
                        .entry(key)
                        .or_insert((0, message.chars().take(700).collect()));
                    entry.0 += 1;
                }
            }
        }
    }
    if probe {
        for (key, (count, example)) in &categories {
            eprintln!("[{count}] {key}\n    e.g. {example}");
        }
        eprintln!("PROBE totals (successful chunks only): {total:?}");
    }
    Ok(total)
}

// ---------------------------------------------------------------------------------------------
// Typed owners, shared/weak handle tokens and returned-loan views.
//
// Owners are typed Buffer allocations (`AllocateTyped`). Handle tokens are the strong/weak affine
// bindings of the Local sharing family; views are the borrowed-result controls of a returned loan:
// a child of one owner that carries its own loan and is moved, accessed and ended through its
// place. Tokens and views live in the same places as owners, so all three share one closure.
// Reborrows (a view or loan taken from a view) and the Atomic family are outside this closure;
// reborrows are skipped actions, the Atomic family appears only as always-rejected foreign shapes
// and in the explicit family-symmetry programs below.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Kind {
    Heap,
    Strong,
    Weak,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Cell {
    #[default]
    Empty,
    Owner(Kind, u8),
    View(u8),
}

/// target label, exclusive, backed by a view place
type LoanSlot = (u8, bool, bool);

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Typed {
    cells: [Cell; PLACES],
    loans: [Option<LoanSlot>; LOANS],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Handle {
    Retain,
    Downgrade,
    WeakRetain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Act {
    Allocate(u8),
    Drop(u8),
    Move(u8, u8),
    Access(u8, bool),
    Borrow(u8, u8, bool),
    EndLoan(u8),
    AccessLoan(u8, bool),
    New(u8, u8),
    WeakEmpty(u8),
    Count(Handle, u8, u8),
    ForeignCount(Handle, u8, u8),
    SharedDrop(u8),
    ViewBorrow(u8, u8, u8, bool),
    ViewMove(u8, u8, bool),
    EndView(u8),
}

enum Outcome {
    Accept(Typed),
    Reject,
    /// A borrow taken from a view place: a reborrow, outside this closure.
    Skip,
}

impl Typed {
    fn owner(&self, place: u8) -> Option<(Kind, u8)> {
        match self.cells[place as usize] {
            Cell::Owner(kind, label) => Some((kind, label)),
            _ => None,
        }
    }

    fn named(&self, label: u8) -> bool {
        self.loans
            .iter()
            .flatten()
            .any(|&(target, _, _)| target == label)
    }

    fn compatible(&self, label: u8, exclusive: bool) -> bool {
        self.loans
            .iter()
            .flatten()
            .all(|&(target, writer, _)| target != label || (!exclusive && !writer))
    }

    fn fresh_label(&self) -> Option<u8> {
        (0..PLACES as u8).find(|id| {
            !self
                .cells
                .iter()
                .any(|cell| matches!(cell, Cell::Owner(_, label) if label == id))
        })
    }

    /// The token a count operation reads: an owned binding or a shared view of one.
    fn readable_token(&self, place: u8) -> Option<(Kind, u8)> {
        match self.cells[place as usize] {
            Cell::Owner(kind, label)
                if self.compatible(label, false) || canary(CANARY_RETAIN_THROUGH_EXCLUSIVE) =>
            {
                Some((kind, label))
            }
            Cell::View(loan) => {
                let (target, exclusive, _) = self.loans[loan as usize]?;
                if exclusive {
                    return None;
                }
                self.cells.iter().find_map(|cell| match cell {
                    Cell::Owner(kind, label) if *label == target => Some((*kind, *label)),
                    _ => None,
                })
            }
            _ => None,
        }
    }

    fn step(&self, act: Act) -> Outcome {
        use Outcome::{Accept, Reject, Skip};
        let mut next = self.clone();
        let empty = |state: &Self, place: u8| state.cells[place as usize] == Cell::Empty;
        match act {
            Act::Allocate(place) => {
                let Some(label) = self.fresh_label().filter(|_| empty(self, place)) else {
                    return Reject;
                };
                next.cells[place as usize] = Cell::Owner(Kind::Heap, label);
            }
            Act::Move(from, to) => {
                let Some((kind, label)) = self.owner(from) else {
                    return Reject;
                };
                if !empty(self, to) || self.named(label) {
                    return Reject;
                }
                next.cells[from as usize] = Cell::Empty;
                next.cells[to as usize] = Cell::Owner(kind, label);
            }
            Act::Access(place, write) => match self.cells[place as usize] {
                Cell::Owner(_, label) if self.compatible(label, write) => {}
                Cell::View(loan)
                    if !write
                        || canary(CANARY_WRITE_THROUGH_SHARED_VIEW)
                        || self.loans[loan as usize].is_some_and(|(_, ex, _)| ex) => {}
                _ => return Reject,
            },
            Act::Drop(place) => {
                let Some((_, label)) = self.owner(place) else {
                    return Reject;
                };
                if self.named(label) {
                    return Reject;
                }
                next.cells[place as usize] = Cell::Empty;
            }
            Act::Borrow(loan, place, exclusive) => {
                if matches!(self.cells[place as usize], Cell::View(_)) {
                    return Skip;
                }
                let Some((_, label)) = self.owner(place) else {
                    return Reject;
                };
                if self.loans[loan as usize].is_some() || !self.compatible(label, exclusive) {
                    return Reject;
                }
                next.loans[loan as usize] = Some((label, exclusive, false));
            }
            Act::AccessLoan(loan, write) => {
                let Some((_, exclusive, _)) = self.loans[loan as usize] else {
                    return Reject;
                };
                if write && !exclusive {
                    return Reject;
                }
            }
            Act::EndLoan(loan) => match self.loans[loan as usize] {
                Some((_, _, false)) => next.loans[loan as usize] = None,
                _ => return Reject,
            },
            Act::New(from, to) => {
                let Some((Kind::Heap, label)) = self.owner(from) else {
                    return Reject;
                };
                if !empty(self, to) || self.named(label) {
                    return Reject;
                }
                next.cells[from as usize] = Cell::Empty;
                let Some(fresh) = next.fresh_label() else {
                    return Reject;
                };
                next.cells[to as usize] = Cell::Owner(Kind::Strong, fresh);
            }
            Act::WeakEmpty(place) => {
                let Some(label) = self.fresh_label().filter(|_| empty(self, place)) else {
                    return Reject;
                };
                next.cells[place as usize] = Cell::Owner(Kind::Weak, label);
            }
            Act::Count(handle, from, to) => {
                let wanted = if handle == Handle::WeakRetain {
                    Kind::Weak
                } else {
                    Kind::Strong
                };
                let Some((kind, _)) = self.readable_token(from) else {
                    return Reject;
                };
                if kind != wanted || !empty(self, to) {
                    return Reject;
                }
                let Some(fresh) = self.fresh_label() else {
                    return Reject;
                };
                let result = if handle == Handle::Retain {
                    Kind::Strong
                } else {
                    Kind::Weak
                };
                next.cells[to as usize] = Cell::Owner(result, fresh);
            }
            Act::ForeignCount(..) => return Reject,
            Act::SharedDrop(place) => {
                let Some((kind, label)) = self.owner(place) else {
                    return Reject;
                };
                if kind == Kind::Heap || self.named(label) {
                    return Reject;
                }
                next.cells[place as usize] = Cell::Empty;
            }
            Act::ViewBorrow(loan, from, to, exclusive) => {
                if matches!(self.cells[from as usize], Cell::View(_)) {
                    return Skip;
                }
                let Some((_, label)) = self.owner(from) else {
                    return Reject;
                };
                if self.loans[loan as usize].is_some()
                    || !empty(self, to)
                    || !self.compatible(label, exclusive)
                {
                    return Reject;
                }
                next.loans[loan as usize] = Some((label, exclusive, true));
                next.cells[to as usize] = Cell::View(loan);
            }
            Act::ViewMove(from, to, exclusive) => {
                let Cell::View(loan) = self.cells[from as usize] else {
                    return Reject;
                };
                let (target, held, _) = self.loans[loan as usize].expect("view cell has a loan");
                if !empty(self, to) || (exclusive && !held) {
                    return Reject;
                }
                next.cells[from as usize] = Cell::Empty;
                next.cells[to as usize] = Cell::View(loan);
                next.loans[loan as usize] = Some((target, exclusive, true));
            }
            Act::EndView(place) => {
                let Cell::View(loan) = self.cells[place as usize] else {
                    return Reject;
                };
                next.cells[place as usize] = Cell::Empty;
                next.loans[loan as usize] = None;
            }
        }
        Accept(next)
    }

    fn invariant(&self) -> bool {
        let owners: Vec<u8> = self
            .cells
            .iter()
            .filter_map(|cell| match cell {
                Cell::Owner(_, label) => Some(*label),
                _ => None,
            })
            .collect();
        let held: Vec<LoanSlot> = self.loans.iter().flatten().copied().collect();
        let views_agree = (0..LOANS).all(|loan| {
            let views = self
                .cells
                .iter()
                .filter(|cell| **cell == Cell::View(loan as u8))
                .count();
            match self.loans[loan] {
                Some((_, _, true)) => views == 1,
                _ => views == 0,
            }
        });
        let unique = owners
            .iter()
            .enumerate()
            .all(|(index, label)| !owners[..index].contains(label));
        unique
            && views_agree
            && held.iter().all(|&(target, _, _)| owners.contains(&target))
            && held.iter().all(|&(target, exclusive, _)| {
                !exclusive
                    || held
                        .iter()
                        .filter(|&&(other, _, _)| other == target)
                        .count()
                        == 1
            })
    }

    /// End every view and plain loan, then drop every owner.
    fn cleanup(&self) -> Vec<Act> {
        let mut acts = Vec::new();
        for (place, cell) in self.cells.iter().enumerate() {
            if matches!(cell, Cell::View(_)) {
                acts.push(Act::EndView(place as u8));
            }
        }
        for (loan, slot) in self.loans.iter().enumerate() {
            if matches!(slot, Some((_, _, false))) {
                acts.push(Act::EndLoan(loan as u8));
            }
        }
        for (place, cell) in self.cells.iter().enumerate() {
            if matches!(cell, Cell::Owner(..)) {
                acts.push(Act::Drop(place as u8));
            }
        }
        acts
    }

    fn check_progress(&self) -> Result<(), String> {
        let mut state = self.clone();
        for act in self.cleanup() {
            state = match state.step(act) {
                Outcome::Accept(next) => next,
                _ => return Err(format!("TYPED_PROGRESS: blocked cleanup {act:?}")),
            };
        }
        if state != Self::default() {
            return Err("TYPED_PROGRESS: cleanup did not reach empty terminal state".into());
        }
        Ok(())
    }
}

fn typed_alphabet() -> Vec<Act> {
    let places = || 0..PLACES as u8;
    let loans = || 0..LOANS as u8;
    let mut acts = Vec::new();
    for p in places() {
        acts.push(Act::Allocate(p));
        acts.push(Act::Drop(p));
        acts.push(Act::WeakEmpty(p));
        acts.push(Act::SharedDrop(p));
        acts.push(Act::EndView(p));
        for write in [false, true] {
            acts.push(Act::Access(p, write));
        }
        for q in places() {
            acts.push(Act::Move(p, q));
            acts.push(Act::New(p, q));
            for handle in [Handle::Retain, Handle::Downgrade, Handle::WeakRetain] {
                acts.push(Act::Count(handle, p, q));
            }
            for exclusive in [false, true] {
                acts.push(Act::ViewMove(p, q, exclusive));
            }
        }
        for handle in [Handle::Retain, Handle::Downgrade, Handle::WeakRetain] {
            acts.push(Act::ForeignCount(handle, p, (p + 1) % PLACES as u8));
        }
        for l in loans() {
            for exclusive in [false, true] {
                acts.push(Act::Borrow(l, p, exclusive));
                for q in places() {
                    acts.push(Act::ViewBorrow(l, p, q, exclusive));
                }
            }
        }
    }
    for l in loans() {
        acts.push(Act::EndLoan(l));
        for write in [false, true] {
            acts.push(Act::AccessLoan(l, write));
        }
    }
    acts
}

/// Context and the production operations of one worker. `Op` holds `Rc`s, so each worker owns one.
struct Production {
    buffer: OwnershipShape,
    strong: OwnershipShape,
    weak: OwnershipShape,
    foreign_strong: OwnershipShape,
    foreign_weak: OwnershipShape,
}

impl Production {
    fn new() -> Self {
        Self::with_family(false)
    }

    /// `atomic` swaps which family supplies the model's own strong/weak shapes.
    fn with_family(atomic: bool) -> Self {
        let mut raw = RawTypeTable::legacy();
        raw.types.extend([
            TypeDefinition::LocalShared { payload: 5 },  // 6
            TypeDefinition::LocalWeak { payload: 5 },    // 7
            TypeDefinition::AtomicShared { payload: 5 }, // 8
            TypeDefinition::AtomicWeak { payload: 5 },   // 9
        ]);
        let context =
            TypeContext::validate(&raw, &Default::default()).expect("fixed handle table is valid");
        let handle = |index: usize| {
            context
                .affine_handle_shape(
                    context.ground_type(index).expect("type"),
                    Default::default(),
                )
                .expect("handle shape")
        };
        Self {
            buffer: context
                .ownership_shape(Type::BufferI64, Default::default())
                .expect("buffer shape"),
            strong: handle(if atomic { 8 } else { 6 }),
            weak: handle(if atomic { 9 } else { 7 }),
            foreign_strong: handle(if atomic { 6 } else { 8 }),
            foreign_weak: handle(if atomic { 7 } else { 9 }),
        }
    }

    fn op(&self, act: Act) -> Op {
        let place = |p: u8| Place(u32::from(p));
        let kind = |exclusive: bool| {
            if exclusive {
                LoanKind::Exclusive
            } else {
                LoanKind::Shared
            }
        };
        let access = |write: bool| {
            if write {
                AccessKind::Write
            } else {
                AccessKind::Read
            }
        };
        match act {
            Act::Allocate(p) => Op::AllocateTyped {
                place: place(p),
                region: Region(0),
                shape: self.buffer.clone(),
            },
            Act::Drop(p) => Op::Drop { place: place(p) },
            Act::Move(from, to) => Op::Move {
                from: place(from),
                to: place(to),
            },
            Act::Access(p, write) => Op::Access {
                place: place(p),
                kind: access(write),
            },
            Act::Borrow(l, p, exclusive) => Op::Borrow {
                loan: LoanId(u32::from(l)),
                place: place(p),
                kind: kind(exclusive),
                region: Region(0),
            },
            Act::EndLoan(l) => Op::EndLoan {
                loan: LoanId(u32::from(l)),
            },
            Act::AccessLoan(l, write) => Op::AccessLoan {
                loan: LoanId(u32::from(l)),
                kind: access(write),
            },
            Act::New(from, to) => Op::SharedNew {
                from: Some(place(from)),
                to: place(to),
                region: Region(0),
                shape: self.strong.clone(),
                payload: self.buffer_handle().into(),
            },
            Act::WeakEmpty(p) => Op::WeakEmpty {
                place: place(p),
                region: Region(0),
                shape: self.weak.clone(),
            },
            Act::Count(handle, from, to) => {
                let (from, to) = (place(from), place(to));
                match handle {
                    Handle::Retain => Op::SharedRetain {
                        from,
                        to,
                        shape: self.strong.clone(),
                    },
                    Handle::Downgrade => Op::SharedDowngrade {
                        from,
                        to,
                        shape: self.weak.clone(),
                    },
                    Handle::WeakRetain => Op::WeakRetain {
                        from,
                        to,
                        shape: self.weak.clone(),
                    },
                }
            }
            Act::ForeignCount(handle, from, to) => {
                let (from, to) = (place(from), place(to));
                match handle {
                    Handle::Retain => Op::SharedRetain {
                        from,
                        to,
                        shape: self.foreign_strong.clone(),
                    },
                    Handle::Downgrade => Op::SharedDowngrade {
                        from,
                        to,
                        shape: self.foreign_weak.clone(),
                    },
                    Handle::WeakRetain => Op::WeakRetain {
                        from,
                        to,
                        shape: self.foreign_weak.clone(),
                    },
                }
            }
            Act::SharedDrop(p) => Op::SharedDrop { place: place(p) },
            Act::ViewBorrow(l, from, to, exclusive) => Op::ViewBorrow {
                from: place(from),
                to: place(to),
                path: vec![],
                loan: LoanId(u32::from(l)),
                kind: kind(exclusive),
                region: Region(0),
            },
            Act::ViewMove(from, to, exclusive) => Op::ViewMove {
                from: place(from),
                to: place(to),
                kind: kind(exclusive),
            },
            Act::EndView(p) => Op::EndView {
                place: place(p),
                conditional: false,
            },
        }
    }

    /// The payload alternatives of a strong creation: the typed Buffer owner being consumed.
    fn buffer_handle(&self) -> OwnershipShape {
        self.buffer.clone()
    }

    fn program(&self, acts: &[Act]) -> OwnershipProgram {
        OwnershipProgram {
            entry: BlockId(0),
            blocks: vec![block(
                0,
                acts.iter().map(|act| self.op(*act)).collect(),
                Terminator::Return,
            )],
        }
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
struct TypedCounts {
    states: usize,
    actions_per_state: usize,
    accepted: usize,
    rejected: usize,
    skipped_reborrows: usize,
    maximum_witness_length: usize,
    cleanup_progress_checked_states: usize,
    mismatches: usize,
}

/// Breadth-first closure of the typed model; every non-skipped transition is checked against the
/// production verifier in parallel, one retained shortest witness per state.
fn run_typed(probe: bool) -> Result<(TypedCounts, BTreeMap<String, usize>), String> {
    let alphabet = typed_alphabet();
    let initial = Typed::default();
    let mut witnesses: BTreeMap<Typed, Vec<Act>> = BTreeMap::from([(initial.clone(), Vec::new())]);
    let mut queue = VecDeque::from([initial]);
    let mut counts = TypedCounts {
        actions_per_state: alphabet.len(),
        ..Default::default()
    };
    let mut checks: Vec<(Vec<Act>, Act, Option<Typed>)> = Vec::new();
    while let Some(state) = queue.pop_front() {
        let witness = witnesses[&state].clone();
        counts.maximum_witness_length = counts.maximum_witness_length.max(witness.len());
        if !state.invariant() {
            return Err(format!("TYPED_INVARIANT: {state:?}"));
        }
        state.check_progress()?;
        counts.cleanup_progress_checked_states += 1;
        for act in &alphabet {
            match state.step(*act) {
                Outcome::Skip => counts.skipped_reborrows += 1,
                Outcome::Reject => {
                    counts.rejected += 1;
                    checks.push((witness.clone(), *act, None));
                }
                Outcome::Accept(next) => {
                    counts.accepted += 1;
                    if !next.invariant() {
                        return Err(format!("TYPED_PRESERVATION: {act:?} from {state:?}"));
                    }
                    if !witnesses.contains_key(&next) {
                        if witnesses.len() >= TYPED_STATE_LIMIT {
                            return Err("TYPED_BUDGET: state ceiling reached before closure".into());
                        }
                        let mut longer = witness.clone();
                        longer.push(*act);
                        witnesses.insert(next.clone(), longer);
                        queue.push_back(next.clone());
                    }
                    checks.push((witness.clone(), *act, Some(next)));
                }
            }
        }
    }
    counts.states = witnesses.len();
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(24);
    let abort = AtomicBool::new(false);
    let abort = &abort;
    let chunk = checks.len().div_ceil(workers).max(1);
    let failures: Vec<Vec<String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = checks
            .chunks(chunk)
            .map(|slice| {
                scope.spawn(move || {
                    let production = Production::new();
                    let limits = VerificationLimits::default();
                    let mut failures = Vec::new();
                    for (witness, act, expected) in slice {
                        if abort.load(Ordering::Relaxed) {
                            break;
                        }
                        let after = expected.as_ref().map_or_else(
                            || witness_state(witness),
                            |next| next.clone(),
                        );
                        let mut acts = witness.clone();
                        acts.push(*act);
                        if expected.is_some() {
                            acts.extend(after.cleanup());
                        }
                        let result = verify(&production.program(&acts), &limits);
                        let verdict = match (&result, expected) {
                            (Ok(certificate), Some(_)) => {
                                let exits = certificate.exit_summaries();
                                exits.len() == 1
                                    && exits[0].retained_allocations == 0
                                    && exits[0].returned_allocations == 0
                                    && exits[0].pending_jobs == 0
                                    && exits[0].quarantined_jobs == 0
                            }
                            (Err(error), None) => error.operation == Some(witness.len()),
                            _ => false,
                        };
                        if !verdict {
                            if !probe {
                                abort.store(true, Ordering::Relaxed);
                            }
                            failures.push(format!(
                                "TYPED_MISMATCH: {act:?} expected_accept={} actual={:?} witness={witness:?}",
                                expected.is_some(),
                                result.map(|_| ()).map_err(|e| (e.code, e.block.0, e.operation))
                            ));
                        }
                    }
                    failures
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("typed worker"))
            .collect()
    });
    let mut categories: BTreeMap<String, usize> = BTreeMap::new();
    let mut first = None;
    for message in failures.into_iter().flatten() {
        counts.mismatches += 1;
        let key: String = message.chars().take(160).collect();
        let key = key.split(" witness=").next().unwrap_or("").to_owned();
        *categories.entry(key).or_default() += 1;
        first.get_or_insert(message);
    }
    if let Some(message) = first
        && !probe
    {
        return Err(message);
    }
    Ok((counts, categories))
}

fn witness_state(witness: &[Act]) -> Typed {
    let mut state = Typed::default();
    for act in witness {
        state = match state.step(*act) {
            Outcome::Accept(next) => next,
            _ => unreachable!("retained witnesses are accepted sequences"),
        };
    }
    state
}

const TYPED_STATE_LIMIT: usize = 200_000;

// ---------------------------------------------------------------------------------------------
// Returned-loan join normalization (returned-loans.md RL013), compared with the source pipeline.
//
// The compiler-minted call contracts (`CallReturnedLoans`, `BindReturnedEdges`) cannot be built
// outside the crate, so this system compares at the source level: a function whose two branches
// each return a borrow of a parameter must be accepted or rejected by
// `compile_with_profile(ReturnedLoansExperiment0)` exactly as the normalization rule predicts.
// Branch-local loans created by different calls normalize to one result control when both name
// the same root with the same permission; a root or permission disagreement rejects.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Param {
    In,
    InOut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Accessor {
    View,
    ReadOnly,
    Edit,
}

#[derive(Clone, Copy, Debug)]
struct JoinCase {
    modes: [Param; 2],
    declared_root: usize,
    declared_exclusive: bool,
    arms: [(usize, Accessor); 2],
}

const ACCESSORS: &str = "fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b } fn edit(inout b Buffer<i64>) -> inout b Buffer<i64> effects [] { b } fn read_only(inout b Buffer<i64>) -> in b Buffer<i64> effects [] { b }";

impl JoinCase {
    fn source(&self) -> String {
        let name = |root: usize| if root == 0 { "a" } else { "b" };
        let mode = |param: Param| if param == Param::In { "in" } else { "inout" };
        let accessor = |accessor: Accessor| match accessor {
            Accessor::View => "view",
            Accessor::ReadOnly => "read_only",
            Accessor::Edit => "edit",
        };
        format!(
            "{ACCESSORS} fn choose({} a Buffer<i64>, {} b Buffer<i64>, c bool) -> {} {} Buffer<i64> effects [] {{ c if {{ {} {} }} else {{ {} {} }} }} fn main() effects [] {{}}",
            mode(self.modes[0]),
            mode(self.modes[1]),
            if self.declared_exclusive {
                "inout"
            } else {
                "in"
            },
            name(self.declared_root),
            name(self.arms[0].0),
            accessor(self.arms[0].1),
            name(self.arms[1].0),
            accessor(self.arms[1].1),
        )
    }

    /// An arm needs a writable parameter for `edit` and `read_only`; its result is exclusive only for `edit`.
    fn arm_valid(&self, (root, accessor): (usize, Accessor)) -> bool {
        accessor == Accessor::View || self.modes[root] == Param::InOut
    }

    fn arm_exclusive((_, accessor): (usize, Accessor)) -> bool {
        accessor == Accessor::Edit
    }

    /// Normalization: both arms valid, same root and permission, no weaker than the declared relationship.
    fn accepted(&self) -> bool {
        let [then, other] = self.arms;
        if !self.arm_valid(then) || !self.arm_valid(other) {
            return false;
        }
        // An exclusive pair of arms may be returned as a shared result (weakening); a shared pair
        // cannot be returned as exclusive, and a mixed pair never joins.
        let permission = Self::arm_exclusive(then) == Self::arm_exclusive(other)
            && (!self.declared_exclusive || Self::arm_exclusive(then));
        if canary(CANARY_CROSS_ROOT_JOIN) {
            return permission;
        }
        then.0 == other.0 && then.0 == self.declared_root && permission
    }
}

fn join_cases() -> Vec<JoinCase> {
    let params = [Param::In, Param::InOut];
    let accessors = [Accessor::View, Accessor::ReadOnly, Accessor::Edit];
    let mut cases = Vec::new();
    for ma in params {
        for mb in params {
            for declared_root in 0..2 {
                for declared_exclusive in [false, true] {
                    for root_then in 0..2 {
                        for acc_then in accessors {
                            for root_else in 0..2 {
                                for acc_else in accessors {
                                    cases.push(JoinCase {
                                        modes: [ma, mb],
                                        declared_root,
                                        declared_exclusive,
                                        arms: [(root_then, acc_then), (root_else, acc_else)],
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    cases
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
struct SourceJoinCounts {
    cases: usize,
    accepted: usize,
    rejected: usize,
    accepted_with_distinct_creators: usize,
}

fn run_source_joins(probe: bool) -> Result<SourceJoinCounts, String> {
    let cases = join_cases();
    let mut counts = SourceJoinCounts::default();
    let mut categories: BTreeMap<String, usize> = BTreeMap::new();
    let mut first = None;
    for case in &cases {
        counts.cases += 1;
        let expected = case.accepted();
        let source = case.source();
        let actual = khan::compile_with_profile(
            &source,
            &khan::Limits::default(),
            khan::check::LanguageProfile::ReturnedLoansExperiment0,
        );
        if expected != actual.is_ok() {
            let key = format!(
                "expected_accept={expected} modes={:?} declared=({},{}) arms={:?}: {}",
                case.modes,
                case.declared_root,
                case.declared_exclusive,
                case.arms,
                actual
                    .as_ref()
                    .err()
                    .map(|e| e.code.to_string())
                    .unwrap_or_default()
            );
            *categories.entry(key.clone()).or_default() += 1;
            first.get_or_insert(format!("MODEL_SOURCE_MISMATCH: {key}\n{source}"));
            continue;
        }
        if expected {
            counts.accepted += 1;
            if case.arms[0].1 != case.arms[1].1 {
                counts.accepted_with_distinct_creators += 1;
            }
        } else {
            counts.rejected += 1;
        }
    }
    if probe {
        for (key, count) in &categories {
            eprintln!("[{count}] {key}");
        }
        eprintln!("{counts:?} mismatching categories: {}", categories.len());
    } else if let Some(message) = first {
        return Err(message);
    }
    Ok(counts)
}

const EXCLUDED: [&str; 12] = [
    "input modes",
    "regions other than heap",
    "jobs and leases",
    "record paths",
    "reborrows",
    "returned-loan call contracts",
    "shared payload borrows and upgrade/unwrap outcomes",
    "nested and irreducible control flow",
    "runtime allocation",
    "concurrency",
    "Atomic-family tokens beyond the symmetry sequences",
    "unbounded proof",
];

fn report(
    straight: &Straight,
    control: &ControlCounts,
    typed: &TypedCounts,
    symmetry: &Symmetry,
    source: &SourceJoinCounts,
) -> serde_json::Value {
    serde_json::json!({
        "schema_version": 1,
        "kind": "khan-finite-ownership-correspondence",
        "model_revision": "heap-owner-loans-2",
        "claim_class": "tested",
        "qualification": "not-qualified",
        "publication_authorized": false,
        "bounds": {"places": PLACES, "loan_ids": LOANS, "state_ceiling": STATE_LIMIT},
        "states": straight.prefixes.len(),
        "actions_per_state": straight.actions,
        "accepted_transitions": straight.accepted,
        "rejected_transitions": straight.rejected,
        "maximum_witness_length": straight.deepest,
        "closed_reachable_state_graph": true,
        "cleanup_progress_checked_states": straight.prefixes.len(),
        "production_entrypoint": "khan::ownership::verify",
        "control_flow": {
            "claim_class": "tested",
            "bounds": {
                "diamond_blocks": 4,
                "loop_blocks": 4,
                "arm_length": ARM_LENGTH,
                "pair_arm_length": PAIR_ARM_LENGTH,
            },
            "prefix_states": control.prefix_states,
            "diamond_joins_accepted": control.diamond_joins_accepted,
            "diamond_joins_rejected": control.diamond_joins_rejected,
            "reconciled_fresh_owner_joins": control.reconciled_fresh_owner_joins,
            "diamond_arm_rejections": control.diamond_arm_rejections,
            "loop_backedges_accepted": control.loop_backedges_accepted,
            "loop_backedges_rejected": control.loop_backedges_rejected,
            "loop_body_rejections": control.loop_body_rejections,
        },
        "typed_model": {
            "claim_class": "tested",
            "model_revision": "typed-handles-views-1",
            "bounds": {"places": PLACES, "loan_ids": LOANS, "state_ceiling": TYPED_STATE_LIMIT},
            "states": typed.states,
            "actions_per_state": typed.actions_per_state,
            "accepted_transitions": typed.accepted,
            "rejected_transitions": typed.rejected,
            "skipped_reborrow_actions": typed.skipped_reborrows,
            "maximum_witness_length": typed.maximum_witness_length,
            "cleanup_progress_checked_states": typed.cleanup_progress_checked_states,
            "family_symmetry": {
                "atomic_sequences_accepted": symmetry.accepted,
                "foreign_family_rejections": symmetry.rejected,
            },
        },
        "returned_loan_joins": {
            "claim_class": "tested",
            "comparison": "khan::compile_with_profile(ReturnedLoansExperiment0)",
            "cases": source.cases,
            "accepted": source.accepted,
            "rejected": source.rejected,
            "accepted_with_distinct_creators": source.accepted_with_distinct_creators,
        },
        "compiled_source_sha256": {
            "model": khan::digest::sha256_hex(include_bytes!("ownership_model.rs")),
            "verifier": khan::digest::sha256_hex(include_bytes!("../src/ownership.rs"))
        },
        "excluded": EXCLUDED,
    })
}

enum Mode {
    Normal,
    ConflictingLoans,
    Canary(u8),
    ProbeControl,
    ProbeTyped,
    ProbeSource,
}

fn run(mode: Mode) -> Result<serde_json::Value, String> {
    match mode {
        Mode::ProbeTyped => {
            let (counts, categories) = run_typed(true)?;
            eprintln!("{counts:?}");
            for (key, count) in categories {
                eprintln!("[{count}] {key}");
            }
            Ok(serde_json::Value::Null)
        }
        Mode::ProbeSource => {
            run_source_joins(true)?;
            Ok(serde_json::Value::Null)
        }
        Mode::ConflictingLoans => straight_line(true).map(|_| serde_json::Value::Null),
        Mode::Canary(kind) => {
            let straight = straight_line(false)?;
            CANARY.store(kind, Ordering::Relaxed);
            if kind <= CANARY_LOOP_REPLACEMENT {
                run_control(&straight.prefixes, &alphabet(), false)?;
            } else if kind == CANARY_CROSS_ROOT_JOIN {
                run_source_joins(false)?;
            } else {
                run_typed(false)?;
            }
            Err(format!(
                "MODEL_CANARY_SURVIVED: canary {kind} was not rejected by production"
            ))
        }
        Mode::ProbeControl => {
            let straight = straight_line(false)?;
            run_control(&straight.prefixes, &alphabet(), true)?;
            Ok(serde_json::Value::Null)
        }
        Mode::Normal => {
            let straight = straight_line(false)?;
            let control = run_control(&straight.prefixes, &alphabet(), false)?;
            let (typed, _) = run_typed(false)?;
            let symmetry = family_symmetry()?;
            let source = run_source_joins(false)?;
            Ok(report(&straight, &control, &typed, &symmetry, &source))
        }
    }
}

struct Symmetry {
    accepted: usize,
    rejected: usize,
}

/// The Atomic family obeys the same transition rules as the Local family: one sequence covering
/// creation, retain, downgrade, weak retain and drop is accepted under either family, and every
/// count operation applied to a token of the other family's shape is rejected at its own index.
fn family_symmetry() -> Result<Symmetry, String> {
    let sequence = [
        Act::Allocate(0),
        Act::New(0, 1),
        Act::Count(Handle::Retain, 1, 2),
        Act::SharedDrop(2),
        Act::Count(Handle::Downgrade, 1, 2),
        Act::Count(Handle::WeakRetain, 2, 0),
        Act::SharedDrop(0),
        Act::SharedDrop(1),
        Act::SharedDrop(2),
    ];
    let mut state = Typed::default();
    for act in sequence {
        state = match state.step(act) {
            Outcome::Accept(next) => next,
            _ => return Err(format!("MODEL_SYMMETRY: model rejects {act:?}")),
        };
    }
    if state != Typed::default() {
        return Err("MODEL_SYMMETRY: sequence does not end empty".into());
    }
    let mut result = Symmetry {
        accepted: 0,
        rejected: 0,
    };
    for atomic in [false, true] {
        let production = Production::with_family(atomic);
        let program = production.program(&sequence);
        let certificate = verify(&program, &VerificationLimits::default())
            .map_err(|error| format!("MODEL_SYMMETRY: family atomic={atomic} rejected: {error}"))?;
        if certificate.exit_summaries().len() != 1 {
            return Err("MODEL_SYMMETRY: missing exit".into());
        }
        result.accepted += 1;
        // The same sequence with the foreign family's shape in place of each count operation.
        for (index, act) in sequence.iter().enumerate() {
            let Act::Count(handle, from, to) = *act else {
                continue;
            };
            let mut acts = sequence[..index].to_vec();
            acts.push(Act::ForeignCount(handle, from, to));
            let error = verify(&production.program(&acts), &VerificationLimits::default())
                .err()
                .ok_or("MODEL_SYMMETRY: foreign family accepted")?;
            if error.operation != Some(index) {
                return Err(format!(
                    "MODEL_SYMMETRY: foreign rejection at {:?}, wanted {index}",
                    error.operation
                ));
            }
            result.rejected += 1;
        }
    }
    Ok(result)
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let mode = match args.as_slice() {
        [] => Mode::Normal,
        [flag] if flag == "--probe-typed" => Mode::ProbeTyped,
        [flag] if flag == "--probe-control" => Mode::ProbeControl,
        [flag] if flag == "--probe-source" => Mode::ProbeSource,
        [flag] if flag == "--canary-allow-conflicting-loans" => Mode::ConflictingLoans,
        [flag] if flag == "--canary-allow-renamed-join-loans" => {
            Mode::Canary(CANARY_RENAMED_JOIN_LOANS)
        }
        [flag] if flag == "--canary-allow-loop-carried-replacement" => {
            Mode::Canary(CANARY_LOOP_REPLACEMENT)
        }
        [flag] if flag == "--canary-allow-retain-through-exclusive-loan" => {
            Mode::Canary(CANARY_RETAIN_THROUGH_EXCLUSIVE)
        }
        [flag] if flag == "--canary-allow-write-through-shared-view" => {
            Mode::Canary(CANARY_WRITE_THROUGH_SHARED_VIEW)
        }
        [flag] if flag == "--canary-allow-cross-root-join" => Mode::Canary(CANARY_CROSS_ROOT_JOIN),
        _ => {
            eprintln!(
                "usage: ownership_model [--canary-allow-conflicting-loans | --canary-allow-renamed-join-loans | --canary-allow-loop-carried-replacement | --canary-allow-retain-through-exclusive-loan | --canary-allow-write-through-shared-view | --canary-allow-cross-root-join]"
            );
            std::process::exit(2);
        }
    };
    match run(mode) {
        Ok(serde_json::Value::Null) => {}
        Ok(report) => println!(
            "{}",
            serde_json::to_string_pretty(&report).expect("serializable report")
        ),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}
