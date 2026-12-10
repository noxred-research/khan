//! CPU-MM1 bounded atomic event checker and exhaustive candidate explorer.
//!
//! This component consumes a **trusted typed program**, not Khan source or KIR.
//! Its straight-line threads start after initialization and finish before result
//! collection. It does not model allocation reuse, runtime publication, fences,
//! cancellation, dynamic addresses, ordinary shared memory, or arbitrary control
//! flow. Those semantics must not be encoded as extra ordering edges here.
//! Cells have fixed identities, scalar kinds and nominal scopes. Data dependencies
//! come from `Operand::Read`; execution-control dependencies come from `Condition`.
//! There are no dynamic address dependencies in this domain. A producer of this
//! input must preserve all real source dependencies; this library cannot certify
//! a dishonest translation that replaces a dependent expression with a constant.
//!
//! Supported values are canonical bool, signed i32 and signed i64. Integer
//! arithmetic wraps except division/remainder errors and invalid shifts. Boolean
//! fetches support and/or/xor/not only. Exchange and CAS support all three kinds.
//! Fetch operations expose initial loads, bounded weak-CAS failures, successful
//! RMWs and terminal arithmetic observations. Argument-only traps have no event.
//! A trap stops its thread. Failed attempts neither extend nor break release
//! sequences. Orders and scopes use the common CPU atomic contract.
//!
//! The fixed ceiling is four threads, four cells, six source operations per
//! thread and two failed internal fetch attempts. Tighter limits are supported.
//! `Complete` means every candidate in this declared finite domain was checked,
//! not unbounded progress, compiler correspondence, hardware qualification or
//! original-source admission. Allowed outcomes need not occur on real hardware.
//!
//! [`source_operation`] maps one *already parsed* source atomic form (its static
//! operation, scalar, scope and orders) to a model [`Operation`], validating the
//! CPU-A2 order table first so an illegal pair is a typed error before any model
//! or runtime effect. The mapping does not parse, type check or execute source and
//! certifies no program; the caller supplies the cell and operand dependencies.

use crate::ast::{CpuAtomicOperation, Type};
use crate::cpu_atomic_contract::{AtomicError, Order, Scope};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Version of the checked event rules.
pub const MODEL_VERSION: &str = "CPU-MM1";

/// Identity of one complete trusted input program.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ProgramId(pub u64);
/// Dense cell index, local to a program.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct CellId(pub usize);
/// Dense thread index, local to a program.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ThreadId(pub usize);
/// Source operation identity, before internal attempt expansion.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct OpId {
    /// Owning thread.
    pub thread: ThreadId,
    /// Index within that thread.
    pub index: usize,
}
/// Event identity; steps are dense within each executed source operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct EventId {
    /// Source operation.
    pub op: OpId,
    /// Internal observation or commit index.
    pub step: usize,
}
/// Exact source of a read, never inferred from value equality.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum WriteId {
    /// Distinguished initialization write.
    Init(CellId),
    /// An actual modifying event.
    Event(EventId),
}
/// Supported scalar kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum ScalarKind {
    /// Canonical boolean.
    Bool,
    /// Signed 32-bit integer.
    I32,
    /// Signed 64-bit integer.
    I64,
}
/// Canonical typed scalar; no arbitrary bit-pattern input exists.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Scalar {
    /// Boolean value.
    Bool(bool),
    /// Signed 32-bit value.
    I32(i32),
    /// Signed 64-bit value.
    I64(i64),
}
impl Scalar {
    /// Return the exact nominal scalar kind.
    pub const fn kind(self) -> ScalarKind {
        match self {
            Self::Bool(_) => ScalarKind::Bool,
            Self::I32(_) => ScalarKind::I32,
            Self::I64(_) => ScalarKind::I64,
        }
    }
}
/// An initialized allocation, live for the entire modeled execution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cell {
    /// Immutable initial value and scalar kind.
    pub initial: Scalar,
    /// Immutable nominal atomic scope.
    pub scope: Scope,
    /// Required owner for thread scope; must be absent for process scope.
    pub owner: Option<ThreadId>,
}
/// A value expression with an explicit, preserved data dependency.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operand {
    /// Independent constant root.
    Constant(Scalar),
    /// Old/loaded value returned by an earlier operation in the same thread.
    Read(OpId),
}
/// Execute this operation iff an earlier result equals the given constant.
/// This is an actual execution-control dependency, not an asserted proof edge.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Condition {
    /// Earlier operation in the same thread.
    pub source: OpId,
    /// Required scalar value.
    pub equals: Scalar,
}
/// Frozen scalar fetch computation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FetchOp {
    /// Wrapping integer addition.
    Add,
    /// Wrapping integer subtraction.
    Sub,
    /// Wrapping integer multiplication.
    Mul,
    /// Truncating signed division.
    Div,
    /// Signed remainder.
    Rem,
    /// Fixed-width bitwise or boolean and.
    And,
    /// Fixed-width bitwise or boolean or.
    Or,
    /// Fixed-width bitwise or boolean xor.
    Xor,
    /// Fixed-width bitwise or boolean not; operand must be absent.
    Not,
    /// Wrapping integer negation; operand must be absent.
    Neg,
    /// Left shift; operand has the same integer kind.
    Shl,
    /// Sign-extending right shift; operand has the same integer kind.
    Shr,
}
/// Supported atomic source operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    /// Atomic read.
    Load,
    /// Atomic plain store, including stores of an unchanged value.
    Store(Operand),
    /// Atomic exchange, always an RMW even for an unchanged value.
    Exchange(Operand),
    /// One strong or weak source compare/exchange.
    CompareExchange {
        /// Expected old scalar.
        expected: Operand,
        /// Desired new scalar.
        desired: Operand,
        /// Load order on failure.
        failure: Order,
        /// Whether equal-valued spurious failure is permitted.
        weak: bool,
    },
    /// Synthesized weak-CAS loop with visible observations.
    Fetch {
        /// Scalar computation.
        op: FetchOp,
        /// Immutable argument; unary operations require `None`.
        argument: Option<Operand>,
    },
}
/// Typed source operation. Vector position establishes sequenced-before.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Operation {
    /// Exact allocation.
    pub cell: CellId,
    /// Must match the cell's nominal scope.
    pub scope: Scope,
    /// Load, store, or successful RMW order.
    pub order: Order,
    /// Optional execution condition.
    pub condition: Option<Condition>,
    /// Operation semantics.
    pub action: Action,
}
/// Trusted finite program; vector positions supply dense identities.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Program {
    /// Identity checked on every candidate.
    pub id: ProgramId,
    /// Initialized live cells.
    pub cells: Vec<Cell>,
    /// Source operations grouped by thread.
    pub threads: Vec<Vec<Operation>>,
}
/// Event role proposed by a candidate and checked against its source operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventRole {
    /// Source load.
    Load,
    /// Plain source store.
    Store,
    /// Successful exchange, CAS, or fetch commit.
    Rmw,
    /// Failed source CAS.
    CasFailure,
    /// Initial synthesized fetch observation.
    FetchInitial,
    /// Failed internal weak CAS observation.
    FetchFailure,
}
/// Candidate event. Values, dependencies, HB and synchronization are not inputs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EventChoice {
    /// Exact source/attempt identity.
    pub id: EventId,
    /// Proposed structural role.
    pub role: EventRole,
    /// Required for reads, forbidden for plain stores.
    pub reads_from: Option<WriteId>,
}
/// Complete finite execution candidate; all ordering lists must be permutations.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Candidate {
    /// Exact program identity.
    pub program: ProgramId,
    /// Events in lexicographic source/attempt order, with no duplicates.
    pub events: Vec<EventChoice>,
    /// Per-cell modification orders, each beginning with its initialization.
    pub modification_order: Vec<Vec<WriteId>>,
    /// One total order containing exactly process-scope SC events.
    pub sequentially_consistent: Vec<EventId>,
}
/// Frozen scalar arithmetic terminal error.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum ArithmeticError {
    /// Argument-only R001, no atomic access.
    DivisionByZero,
    /// Observed MIN/-1 R002, terminal load observation.
    DivisionOverflow,
    /// Argument-only R003, no atomic access.
    ShiftOutOfRange,
}
/// Source operation observation, derived from actual reads and writes.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Observation {
    /// Scalar returned by a load or successful RMW.
    Value(Scalar),
    /// CAS old value and success status.
    CompareExchange { old: Scalar, success: bool },
    /// Terminal scalar error; earlier effects remain present.
    Trap(ArithmeticError),
    /// Plain store completed.
    Stored,
    /// Condition false, or operation follows a terminal trap.
    NotExecuted,
}
/// Complete post-join observations in thread/source order.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Outcome(pub Vec<Vec<Observation>>);
/// Resource constrained by the explorer or checker.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Limit {
    /// Number of source threads.
    Threads,
    /// Number of atomic cells.
    Cells,
    /// Source operations per thread.
    Operations,
    /// Internal failed attempts per fetch.
    Attempts,
    /// Expanded atomic events.
    Events,
    /// Candidate combinations or retained outcomes.
    States,
    /// Conservatively charged finite semantic work.
    Work,
}
/// Configurable limits; structural limits may only tighten the fixed domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// At most four.
    pub threads: usize,
    /// At most four.
    pub cells: usize,
    /// At most six per thread.
    pub operations_per_thread: usize,
    /// At most two per synthesized fetch.
    pub failed_attempts: usize,
    /// Maximum expanded events, at most 96.
    pub events: usize,
    /// Upper bound on enumerated combinations and distinct outcomes.
    pub states: u64,
    /// Upper bound on conservatively estimated/charged work units.
    pub work: u64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            threads: 4,
            cells: 4,
            operations_per_thread: 6,
            failed_attempts: 2,
            events: 96,
            states: 2_000_000,
            work: 2_000_000_000,
        }
    }
}
/// Malformed input or a violated semantic rule, never a successful partial proof.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ModelError {
    /// Typed program is invalid or uses an unsupported operation combination.
    InvalidProgram(&'static str),
    /// Candidate identities, lists, roles, or indices are malformed.
    MalformedCandidate(&'static str),
    /// Candidate violates CPU-MM1.
    Forbidden(&'static str),
    /// Configured or observed resource bound.
    Limit(Limit),
}
impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for ModelError {}
/// Explicit completeness classification for the declared finite domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Completeness {
    /// All combinations inside the declared limits were visited.
    Complete,
    /// Enumeration did not establish a complete finite outcome set.
    Incomplete(Limit),
}
/// Preflight upper bounds computed before materializing candidate combinations.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Estimate {
    /// Maximum events in any expansion.
    pub events: usize,
    /// Conservative number of candidate combinations.
    pub candidates: u64,
    /// Conservative work units, including graph closure and value evaluation.
    pub work: u64,
}
/// Outcome set plus one concrete witness for each allowed outcome.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Exploration {
    /// Never infer completeness from an empty outcome set.
    pub completeness: Completeness,
    /// Preflight state-space declaration.
    pub estimate: Estimate,
    /// Number of full candidates checked, including rejected candidates.
    pub checked_candidates: u64,
    /// Allowed outcomes paired with actual checked witnesses.
    pub outcomes: BTreeMap<Outcome, Candidate>,
}

fn malformed(message: &'static str) -> ModelError {
    ModelError::MalformedCandidate(message)
}
fn forbidden(message: &'static str) -> ModelError {
    ModelError::Forbidden(message)
}
fn failure_order(order: Order) -> Order {
    match order {
        Order::Relaxed | Order::Release => Order::Relaxed,
        Order::Acquire | Order::AcqRel => Order::Acquire,
        Order::SeqCst => Order::SeqCst,
    }
}
fn acquire(order: Order) -> bool {
    matches!(order, Order::Acquire | Order::AcqRel | Order::SeqCst)
}
fn release(order: Order) -> bool {
    matches!(order, Order::Release | Order::AcqRel | Order::SeqCst)
}
fn unary(op: FetchOp) -> bool {
    matches!(op, FetchOp::Not | FetchOp::Neg)
}
fn reads(action: &Action) -> bool {
    !matches!(action, Action::Store(_))
}
fn modifying(role: EventRole) -> bool {
    matches!(role, EventRole::Store | EventRole::Rmw)
}
fn reading(role: EventRole) -> bool {
    role != EventRole::Store
}
fn operation(program: &Program, id: OpId) -> Result<&Operation, ModelError> {
    program
        .threads
        .get(id.thread.0)
        .and_then(|t| t.get(id.index))
        .ok_or_else(|| malformed("source operation identity out of range"))
}
fn operand_kind(program: &Program, at: OpId, value: Operand) -> Result<ScalarKind, ModelError> {
    match value {
        Operand::Constant(value) => Ok(value.kind()),
        Operand::Read(source) => {
            if source.thread != at.thread || source.index >= at.index {
                return Err(ModelError::InvalidProgram(
                    "dependency must name an earlier same-thread operation",
                ));
            }
            let op = operation(program, source)
                .map_err(|_| ModelError::InvalidProgram("dependency index out of range"))?;
            if !reads(&op.action) {
                return Err(ModelError::InvalidProgram("dependency names a store"));
            }
            Ok(program.cells[op.cell.0].initial.kind())
        }
    }
}
fn validate_program(program: &Program, limits: Limits) -> Result<(), ModelError> {
    if limits.threads > 4
        || limits.cells > 4
        || limits.operations_per_thread > 6
        || limits.failed_attempts > 2
        || limits.events > 96
    {
        return Err(ModelError::InvalidProgram(
            "limits cannot widen the fixed supported domain",
        ));
    }
    if program.threads.len() > limits.threads {
        return Err(ModelError::Limit(Limit::Threads));
    }
    if program.cells.len() > limits.cells {
        return Err(ModelError::Limit(Limit::Cells));
    }
    for cell in &program.cells {
        match (cell.scope, cell.owner) {
            (Scope::Process, None) => {}
            (Scope::Thread, Some(owner)) if owner.0 < program.threads.len() => {}
            _ => {
                return Err(ModelError::InvalidProgram(
                    "invalid nominal cell scope/owner",
                ));
            }
        }
    }
    // Check all target indices before dependencies may inspect those targets.
    for thread in &program.threads {
        if thread.len() > limits.operations_per_thread {
            return Err(ModelError::Limit(Limit::Operations));
        }
        if thread.iter().any(|op| op.cell.0 >= program.cells.len()) {
            return Err(ModelError::InvalidProgram("cell index out of range"));
        }
    }
    for (thread, operations) in program.threads.iter().enumerate() {
        for (index, op) in operations.iter().enumerate() {
            let at = OpId {
                thread: ThreadId(thread),
                index,
            };
            let cell = &program.cells[op.cell.0];
            if op.scope != cell.scope
                || (cell.scope == Scope::Thread && cell.owner != Some(at.thread))
            {
                return Err(ModelError::InvalidProgram(
                    "scope mismatch or cross-thread confined cell access",
                ));
            }
            let kind = cell.initial.kind();
            let check = |value| -> Result<(), ModelError> {
                if operand_kind(program, at, value)? != kind {
                    return Err(ModelError::InvalidProgram("scalar kind mismatch"));
                }
                Ok(())
            };
            if let Some(condition) = op.condition
                && operand_kind(program, at, Operand::Read(condition.source))?
                    != condition.equals.kind()
            {
                return Err(ModelError::InvalidProgram("condition scalar kind mismatch"));
            }
            match op.action {
                Action::Load if !op.order.permits_load() => {
                    return Err(ModelError::InvalidProgram("illegal load order"));
                }
                Action::Store(value) => {
                    if !op.order.permits_store() {
                        return Err(ModelError::InvalidProgram("illegal store order"));
                    }
                    check(value)?;
                }
                Action::Exchange(value) => check(value)?,
                Action::CompareExchange {
                    expected,
                    desired,
                    failure,
                    ..
                } => {
                    if !op.order.permits_failure(failure) {
                        return Err(ModelError::InvalidProgram("illegal CAS order pair"));
                    }
                    check(expected)?;
                    check(desired)?;
                }
                Action::Fetch {
                    op: fetch,
                    argument,
                } => {
                    if unary(fetch) != argument.is_none() {
                        return Err(ModelError::InvalidProgram("wrong fetch arity"));
                    }
                    if let Some(value) = argument {
                        check(value)?;
                    }
                    if kind == ScalarKind::Bool
                        && !matches!(
                            fetch,
                            FetchOp::And | FetchOp::Or | FetchOp::Xor | FetchOp::Not
                        )
                    {
                        return Err(ModelError::InvalidProgram("unsupported boolean arithmetic"));
                    }
                }
                Action::Load => {}
            }
        }
    }
    Ok(())
}

fn argument_error(op: FetchOp, argument: Option<Scalar>) -> Option<ArithmeticError> {
    match (op, argument) {
        (FetchOp::Div | FetchOp::Rem, Some(Scalar::I32(0) | Scalar::I64(0))) => {
            Some(ArithmeticError::DivisionByZero)
        }
        (FetchOp::Shl | FetchOp::Shr, Some(Scalar::I32(n))) if !(0..32).contains(&n) => {
            Some(ArithmeticError::ShiftOutOfRange)
        }
        (FetchOp::Shl | FetchOp::Shr, Some(Scalar::I64(n))) if !(0..64).contains(&n) => {
            Some(ArithmeticError::ShiftOutOfRange)
        }
        _ => None,
    }
}
fn compute(op: FetchOp, old: Scalar, argument: Option<Scalar>) -> Result<Scalar, ArithmeticError> {
    if let Some(error) = argument_error(op, argument) {
        return Err(error);
    }
    macro_rules! integer {
        ($old:expr, $arg:expr, $ty:ty, $variant:ident) => {{
            let old = $old;
            let arg = $arg;
            if matches!(op, FetchOp::Div | FetchOp::Rem) && old == <$ty>::MIN && arg == -1 {
                return Err(ArithmeticError::DivisionOverflow);
            }
            Scalar::$variant(match op {
                FetchOp::Add => old.wrapping_add(arg),
                FetchOp::Sub => old.wrapping_sub(arg),
                FetchOp::Mul => old.wrapping_mul(arg),
                FetchOp::Div => old / arg,
                FetchOp::Rem => old % arg,
                FetchOp::And => old & arg,
                FetchOp::Or => old | arg,
                FetchOp::Xor => old ^ arg,
                FetchOp::Not => !old,
                FetchOp::Neg => old.wrapping_neg(),
                FetchOp::Shl => old.wrapping_shl(arg as u32),
                FetchOp::Shr => old.wrapping_shr(arg as u32),
            })
        }};
    }
    Ok(match (old, argument) {
        (Scalar::I32(old), Some(Scalar::I32(arg))) => integer!(old, arg, i32, I32),
        (Scalar::I32(old), None) => integer!(old, 1, i32, I32),
        (Scalar::I64(old), Some(Scalar::I64(arg))) => integer!(old, arg, i64, I64),
        (Scalar::I64(old), None) => integer!(old, 1, i64, I64),
        (Scalar::Bool(old), argument) => {
            let arg = matches!(argument, Some(Scalar::Bool(true)));
            Scalar::Bool(match op {
                FetchOp::And => old & arg,
                FetchOp::Or => old | arg,
                FetchOp::Xor => old ^ arg,
                FetchOp::Not => !old,
                _ => unreachable!("validated boolean operation"),
            })
        }
        _ => unreachable!("validated operand scalar kind"),
    })
}

struct Evaluation<'a> {
    program: &'a Program,
    candidate: &'a Candidate,
    // Each event has separate read and write nodes. RF/value/control edges
    // are evaluated recursively; recursion into an active node rejects cycles.
    values: Vec<Option<Scalar>>,
    active: Vec<bool>,
}
impl Evaluation<'_> {
    fn event_index(&self, id: EventId) -> Result<usize, ModelError> {
        self.candidate
            .events
            .binary_search_by_key(&id, |event| event.id)
            .map_err(|_| malformed("reads-from names a nonexistent event"))
    }
    fn result_index(&self, id: OpId) -> Result<usize, ModelError> {
        self.candidate
            .events
            .iter()
            .rposition(|event| event.id.op == id && reading(event.role))
            .ok_or_else(|| forbidden("dependency names an unexecuted operation"))
    }
    fn operand(&mut self, value: Operand) -> Result<Scalar, ModelError> {
        match value {
            Operand::Constant(value) => Ok(value),
            Operand::Read(id) => {
                let index = self.result_index(id)?;
                self.node(index * 2)
            }
        }
    }
    fn node(&mut self, node: usize) -> Result<Scalar, ModelError> {
        if let Some(value) = self.values[node] {
            return Ok(value);
        }
        if self.active[node] {
            return Err(forbidden("rooted no-thin-air dependency cycle"));
        }
        self.active[node] = true;
        let index = node / 2;
        let event = self.candidate.events[index];
        let op = *operation(self.program, event.id.op)?;
        // Both reads and writes require their controlling operation to execute.
        // Checking only writes can root a value in a cyclically enabled read.
        if let Some(condition) = op.condition {
            self.operand(Operand::Read(condition.source))?;
        }
        let value = if node.is_multiple_of(2) {
            match event
                .reads_from
                .ok_or_else(|| malformed("read without reads-from"))?
            {
                WriteId::Init(cell) => {
                    self.program
                        .cells
                        .get(cell.0)
                        .ok_or_else(|| malformed("initialization index out of range"))?
                        .initial
                }
                WriteId::Event(id) => {
                    let source = self.event_index(id)?;
                    self.node(source * 2 + 1)?
                }
            }
        } else {
            if !modifying(event.role) {
                return Err(malformed("reads-from names a nonmodifying event"));
            }
            if event.role == EventRole::Rmw {
                self.node(index * 2)?;
            }
            match op.action {
                Action::Store(value) | Action::Exchange(value) => self.operand(value)?,
                Action::CompareExchange {
                    expected, desired, ..
                } => {
                    self.operand(expected)?;
                    self.operand(desired)?
                }
                Action::Fetch {
                    op: fetch,
                    argument,
                } => {
                    // Reaching this commit depends on every earlier observation
                    // in this source retry loop, not only equal scalar bits.
                    for earlier in 0..index {
                        let prior = &self.candidate.events[earlier];
                        if prior.id.op == event.id.op && reading(prior.role) {
                            self.node(earlier * 2)?;
                        }
                    }
                    let argument = argument.map(|value| self.operand(value)).transpose()?;
                    let old = self.node(index * 2)?;
                    compute(fetch, old, argument)
                        .map_err(|_| forbidden("arithmetic trap cannot modify a cell"))?
                }
                Action::Load => return Err(malformed("load proposed as modification")),
            }
        };
        if value.kind() != self.program.cells[op.cell.0].initial.kind() {
            return Err(malformed("read/write scalar kind mismatch"));
        }
        self.active[node] = false;
        self.values[node] = Some(value);
        Ok(value)
    }
}

/// Validate one complete candidate and derive its outcome.
///
/// No author-supplied value, dependency list, HB edge or synchronization assertion
/// is accepted. Errors distinguish malformed inputs, forbidden executions and limits.
/// The caller must not interpret a limit error as a forbidden semantic outcome.
pub fn check(
    program: &Program,
    candidate: &Candidate,
    limits: Limits,
) -> Result<Outcome, ModelError> {
    validate_program(program, limits)?;
    if candidate.program != program.id {
        return Err(malformed("program identity mismatch"));
    }
    if limits.states == 0 {
        return Err(ModelError::Limit(Limit::States));
    }
    if candidate.events.len() > limits.events {
        return Err(ModelError::Limit(Limit::Events));
    }
    let n = candidate.events.len();
    let charge = work_per_candidate(n);
    if charge > limits.work {
        return Err(ModelError::Limit(Limit::Work));
    }
    if candidate.modification_order.len() != program.cells.len()
        || candidate.sequentially_consistent.len() > n
    {
        return Err(malformed("ordering list length mismatch"));
    }
    let max_writes = n + 1;
    if candidate
        .modification_order
        .iter()
        .any(|order| order.len() > max_writes)
    {
        return Err(malformed("oversized modification order"));
    }
    let mut previous = None;
    let mut effective = Vec::with_capacity(n);
    for event in &candidate.events {
        if previous.is_some_and(|id| id >= event.id) {
            return Err(malformed(
                "event identities must be unique and source ordered",
            ));
        }
        previous = Some(event.id);
        let op = operation(program, event.id.op)?;
        if event.id.step > limits.failed_attempts + 1 {
            return Err(ModelError::Limit(Limit::Attempts));
        }
        if reading(event.role) != event.reads_from.is_some() {
            return Err(malformed("reads-from presence disagrees with event role"));
        }
        let order = match event.role {
            EventRole::CasFailure => match op.action {
                Action::CompareExchange { failure, .. } => failure,
                _ => return Err(malformed("CAS failure on non-CAS operation")),
            },
            EventRole::FetchInitial | EventRole::FetchFailure => failure_order(op.order),
            _ => op.order,
        };
        effective.push(order);
    }
    let event_index = |id| {
        candidate
            .events
            .binary_search_by_key(&id, |event| event.id)
            .map_err(|_| malformed("ordering or reads-from event identity missing"))
    };
    let mut positions = vec![0usize; n];
    for (cell_index, order) in candidate.modification_order.iter().enumerate() {
        if order.first() != Some(&WriteId::Init(CellId(cell_index))) {
            return Err(malformed(
                "modification order must begin with exact initialization",
            ));
        }
        let mut seen = BTreeSet::new();
        for (position, write) in order.iter().copied().enumerate() {
            if !seen.insert(write) {
                return Err(malformed("duplicate modification"));
            }
            if position == 0 {
                continue;
            }
            let WriteId::Event(id) = write else {
                return Err(malformed("extra initialization in modification order"));
            };
            let index = event_index(id)?;
            if !modifying(candidate.events[index].role)
                || operation(program, id.op)?.cell != CellId(cell_index)
            {
                return Err(malformed(
                    "modification order contains wrong cell or nonwrite",
                ));
            }
            positions[index] = position;
        }
    }
    let mut rf_position = vec![0usize; n];
    for (index, event) in candidate.events.iter().enumerate() {
        let op = operation(program, event.id.op)?;
        if modifying(event.role) && positions[index] == 0 {
            return Err(malformed("modification missing from modification order"));
        }
        if let Some(source) = event.reads_from {
            let source_cell = match source {
                WriteId::Init(cell) => cell,
                WriteId::Event(id) => {
                    let source_index = event_index(id)?;
                    if !modifying(candidate.events[source_index].role) {
                        return Err(malformed("read source is not a modification"));
                    }
                    rf_position[index] = positions[source_index];
                    operation(program, id.op)?.cell
                }
            };
            if source_cell != op.cell {
                return Err(malformed("reads-from allocation mismatch"));
            }
            if event.role == EventRole::Rmw && rf_position[index] + 1 != positions[index] {
                return Err(forbidden(
                    "RMW must read immediate modification-order predecessor",
                ));
            }
        }
    }
    let mut evaluation = Evaluation {
        program,
        candidate,
        values: vec![None; n * 2],
        active: vec![false; n * 2],
    };
    for (index, event) in candidate.events.iter().enumerate() {
        if reading(event.role) {
            evaluation.node(index * 2)?;
        }
        if modifying(event.role) {
            evaluation.node(index * 2 + 1)?;
        }
    }
    let mut outcome = Outcome(
        program
            .threads
            .iter()
            .map(|thread| vec![Observation::NotExecuted; thread.len()])
            .collect(),
    );
    let mut cursor = 0;
    for (thread_index, thread) in program.threads.iter().enumerate() {
        let mut stopped = false;
        for (op_index, op) in thread.iter().enumerate() {
            let id = OpId {
                thread: ThreadId(thread_index),
                index: op_index,
            };
            let start = cursor;
            while cursor < n && candidate.events[cursor].id.op == id {
                cursor += 1;
            }
            let events = &candidate.events[start..cursor];
            if events
                .iter()
                .enumerate()
                .any(|(step, event)| event.id.step != step)
            {
                return Err(malformed("internal event steps are not dense"));
            }
            let enabled = if stopped {
                false
            } else if let Some(condition) = op.condition {
                evaluation.operand(Operand::Read(condition.source))? == condition.equals
            } else {
                true
            };
            if !enabled {
                if !events.is_empty() {
                    return Err(forbidden("event exists for unexecuted source operation"));
                }
                continue;
            }
            let old =
                |evaluation: &mut Evaluation<'_>, offset| evaluation.node((start + offset) * 2);
            let observation = match op.action {
                Action::Load => {
                    if events.len() != 1 || events[0].role != EventRole::Load {
                        return Err(malformed("load event expansion mismatch"));
                    }
                    Observation::Value(old(&mut evaluation, 0)?)
                }
                Action::Store(_) => {
                    if events.len() != 1 || events[0].role != EventRole::Store {
                        return Err(malformed("store event expansion mismatch"));
                    }
                    Observation::Stored
                }
                Action::Exchange(_) => {
                    if events.len() != 1 || events[0].role != EventRole::Rmw {
                        return Err(malformed("exchange event expansion mismatch"));
                    }
                    Observation::Value(old(&mut evaluation, 0)?)
                }
                Action::CompareExchange {
                    expected,
                    desired,
                    weak,
                    ..
                } => {
                    if events.len() != 1
                        || !matches!(events[0].role, EventRole::Rmw | EventRole::CasFailure)
                    {
                        return Err(malformed("CAS event expansion mismatch"));
                    }
                    let expected = evaluation.operand(expected)?;
                    evaluation.operand(desired)?;
                    let value = old(&mut evaluation, 0)?;
                    let equal = value == expected;
                    let success = events[0].role == EventRole::Rmw;
                    if (success && !equal) || (!success && equal && !weak) {
                        return Err(forbidden(
                            "CAS success/failure does not match observed expected value",
                        ));
                    }
                    Observation::CompareExchange {
                        old: value,
                        success,
                    }
                }
                Action::Fetch {
                    op: fetch,
                    argument,
                } => {
                    let argument = argument
                        .map(|value| evaluation.operand(value))
                        .transpose()?;
                    if let Some(error) = argument_error(fetch, argument) {
                        if !events.is_empty() {
                            return Err(forbidden(
                                "argument-only trap must not access atomic storage",
                            ));
                        }
                        stopped = true;
                        Observation::Trap(error)
                    } else {
                        if events.is_empty() || events[0].role != EventRole::FetchInitial {
                            return Err(malformed("fetch requires initial observation"));
                        }
                        let commits = events
                            .last()
                            .is_some_and(|event| event.role == EventRole::Rmw);
                        let failures = events.len() - 1 - usize::from(commits);
                        if failures > limits.failed_attempts {
                            return Err(ModelError::Limit(Limit::Attempts));
                        }
                        if events[1..1 + failures]
                            .iter()
                            .any(|event| event.role != EventRole::FetchFailure)
                        {
                            return Err(malformed("fetch internal role mismatch"));
                        }
                        let mut last = old(&mut evaluation, 0)?;
                        let mut terminal = None;
                        for offset in 0..=failures {
                            last = old(&mut evaluation, offset)?;
                            if let Err(error) = compute(fetch, last, argument) {
                                if offset != events.len() - 1 || commits {
                                    return Err(forbidden(
                                        "arithmetic trap must stop at most recent observation",
                                    ));
                                }
                                terminal = Some(error);
                            }
                        }
                        if let Some(error) = terminal {
                            stopped = true;
                            Observation::Trap(error)
                        } else {
                            if !commits {
                                return Err(forbidden(
                                    "fetch ended without success or arithmetic trap",
                                ));
                            }
                            if old(&mut evaluation, events.len() - 1)? != last {
                                return Err(forbidden(
                                    "fetch CAS success must compare most recent observation",
                                ));
                            }
                            Observation::Value(last)
                        }
                    }
                }
            };
            outcome.0[thread_index][op_index] = observation;
        }
    }
    if cursor != n {
        return Err(malformed("unconsumed events"));
    }
    // Derive SB and SW. Initialization is implicitly before every event.
    let mut hb = vec![vec![false; n]; n];
    for (a, first) in candidate.events.iter().enumerate() {
        for (b, second) in candidate.events.iter().enumerate() {
            if first.id.op.thread == second.id.op.thread && first.id < second.id {
                hb[a][b] = true;
            }
        }
    }
    for (read, event) in candidate.events.iter().enumerate() {
        if !reading(event.role) || !acquire(effective[read]) {
            continue;
        }
        let cell = operation(program, event.id.op)?.cell;
        if program.cells[cell.0].scope != Scope::Process {
            continue;
        }
        let order = &candidate.modification_order[cell.0];
        let mut position = rf_position[read];
        while position > 0 {
            let WriteId::Event(head) = order[position] else {
                return Err(malformed("noninitial init"));
            };
            let head = event_index(head)?;
            if release(effective[head]) {
                hb[head][read] = true;
            }
            if candidate.events[head].role != EventRole::Rmw {
                break;
            }
            position -= 1;
        }
    }
    for k in 0..n {
        let (before, remaining) = hb.split_at_mut(k);
        let (through, after) = remaining.split_at_mut(1);
        let through = &through[0];
        // The through row is unchanged by OR-ing it with itself.
        for row in before.iter_mut().chain(after.iter_mut()) {
            if row[k] {
                for (entry, reachable) in row.iter_mut().zip(through.iter()) {
                    *entry |= *reachable;
                }
            }
        }
    }
    if (0..n).any(|index| hb[index][index]) {
        return Err(forbidden("happens-before cycle"));
    }
    for (a, first) in candidate.events.iter().enumerate() {
        for (b, second) in candidate.events.iter().enumerate() {
            if !hb[a][b]
                || operation(program, first.id.op)?.cell != operation(program, second.id.op)?.cell
            {
                continue;
            }
            if modifying(first.role) && modifying(second.role) && positions[a] >= positions[b] {
                return Err(forbidden("write-write coherence"));
            }
            if modifying(first.role) && reading(second.role) && positions[a] > rf_position[b] {
                return Err(forbidden("write-read coherence"));
            }
            if reading(first.role) && modifying(second.role) && rf_position[a] >= positions[b] {
                return Err(forbidden("read-write coherence"));
            }
            if reading(first.role) && reading(second.role) && rf_position[a] > rf_position[b] {
                return Err(forbidden("read-read coherence"));
            }
        }
    }
    let mut sc_positions = vec![None; n];
    for (position, id) in candidate
        .sequentially_consistent
        .iter()
        .copied()
        .enumerate()
    {
        let index = event_index(id)?;
        if effective[index] != Order::SeqCst
            || operation(program, id.op)?.scope != Scope::Process
            || sc_positions[index].is_some()
        {
            return Err(malformed("SC list is not exact process-SC permutation"));
        }
        sc_positions[index] = Some(position);
    }
    for (index, event) in candidate.events.iter().enumerate() {
        if (effective[index] == Order::SeqCst
            && operation(program, event.id.op)?.scope == Scope::Process)
            != sc_positions[index].is_some()
        {
            return Err(malformed("SC event missing from total order"));
        }
    }
    for a in 0..n {
        let Some(sa) = sc_positions[a] else {
            continue;
        };
        for b in 0..n {
            let Some(sb) = sc_positions[b] else {
                continue;
            };
            if a == b {
                continue;
            }
            if hb[a][b] && sa >= sb {
                return Err(forbidden("SC order violates happens-before"));
            }
            if operation(program, candidate.events[a].id.op)?.cell
                != operation(program, candidate.events[b].id.op)?.cell
            {
                continue;
            }
            let wa = modifying(candidate.events[a].role);
            let wb = modifying(candidate.events[b].role);
            let ra = reading(candidate.events[a].role);
            let rb = reading(candidate.events[b].role);
            let co_before = (wa && wb && positions[a] < positions[b])
                || (wa && rb && positions[a] <= rf_position[b])
                || (ra && wb && rf_position[a] < positions[b])
                || (ra && rb && rf_position[a] < rf_position[b]);
            if co_before && sa >= sb {
                return Err(forbidden("SC order violates per-cell coherence order"));
            }
            if wa && rb && sa < sb && positions[a] > rf_position[b] {
                return Err(forbidden(
                    "SC read sees older than preceding SC modification",
                ));
            }
        }
    }
    Ok(outcome)
}

fn sat_mul(a: u64, b: u64) -> u64 {
    a.saturating_mul(b)
}
fn factorial(n: usize) -> u64 {
    (2..=n).fold(1, |acc, n| sat_mul(acc, n as u64))
}
fn work_per_candidate(events: usize) -> u64 {
    let nodes = (events as u64).saturating_mul(2).saturating_add(1);
    // Include the fixed-domain program validation/source traversal even when
    // argument traps or false conditions leave no expanded atomic events.
    nodes
        .saturating_pow(3)
        .saturating_mul(8)
        .saturating_add(1024)
}
/// Compute conservative bounds before constructing expansions or permutations.
/// Arithmetic overflow saturates and therefore fails a finite configured budget.
pub fn estimate(program: &Program, limits: Limits) -> Result<Estimate, ModelError> {
    validate_program(program, limits)?;
    let mut result = Estimate {
        events: 0,
        candidates: 1,
        work: 0,
    };
    let mut writes = vec![0usize; program.cells.len()];
    let mut observations = vec![0usize; program.cells.len()];
    let mut sc = 0usize;
    for thread in &program.threads {
        for op in thread {
            let count = if matches!(op.action, Action::Fetch { .. }) {
                limits.failed_attempts + 2
            } else {
                1
            };
            result.events += count;
            if op.order == Order::SeqCst && op.scope == Scope::Process {
                sc += count;
            }
            if !matches!(op.action, Action::Load) {
                writes[op.cell.0] += 1;
            }
            if reads(&op.action) {
                observations[op.cell.0] += count;
            }
            let choices = match op.action {
                Action::CompareExchange { .. } => 2,
                // Initial + k failures + success, or terminal observation.
                // Argument-only trap contributes a no-event path.
                Action::Fetch { .. } => 2 * (limits.failed_attempts + 1) + 1,
                _ => 1,
            } + usize::from(op.condition.is_some());
            result.candidates = sat_mul(result.candidates, choices as u64);
        }
    }
    for (cell, &count) in writes.iter().enumerate() {
        result.candidates = sat_mul(result.candidates, factorial(count));
        for _ in 0..observations[cell] {
            result.candidates = sat_mul(result.candidates, (count + 1) as u64);
        }
    }
    result.candidates = sat_mul(result.candidates, factorial(sc));
    result.work = sat_mul(result.candidates, work_per_candidate(result.events));
    Ok(result)
}

fn role_options(op: &Operation, limits: Limits) -> Vec<Vec<EventRole>> {
    let mut options = match op.action {
        Action::Load => vec![vec![EventRole::Load]],
        Action::Store(_) => vec![vec![EventRole::Store]],
        Action::Exchange(_) => vec![vec![EventRole::Rmw]],
        Action::CompareExchange { .. } => vec![vec![EventRole::Rmw], vec![EventRole::CasFailure]],
        Action::Fetch { .. } => {
            let mut options = vec![Vec::new()];
            for failures in 0..=limits.failed_attempts {
                let mut roles = vec![EventRole::FetchInitial];
                roles.extend(std::iter::repeat_n(EventRole::FetchFailure, failures));
                options.push(roles.clone());
                roles.push(EventRole::Rmw);
                options.push(roles);
            }
            options
        }
    };
    if op.condition.is_some() && !options.iter().any(Vec::is_empty) {
        options.push(Vec::new());
    }
    options
}
fn visit_permutations<T: Copy>(items: &mut [T], start: usize, visitor: &mut impl FnMut(&[T])) {
    if start == items.len() {
        visitor(items);
        return;
    }
    for index in start..items.len() {
        items.swap(start, index);
        visit_permutations(items, start + 1, visitor);
        items.swap(start, index);
    }
}
struct Search<'a> {
    program: &'a Program,
    limits: Limits,
    report: Exploration,
    work: u64,
    stopped: bool,
}
impl Search<'_> {
    fn stop(&mut self, limit: Limit) {
        self.report.completeness = Completeness::Incomplete(limit);
        self.stopped = true;
    }
    fn shapes(
        &mut self,
        op_number: usize,
        candidate: &mut Candidate,
        stopped_threads: &mut [bool],
    ) {
        if self.stopped {
            return;
        }
        let operations: usize = self.program.threads.iter().map(Vec::len).sum();
        if op_number == operations {
            self.mo(0, candidate);
            return;
        }
        let mut remaining = op_number;
        let mut thread = 0;
        while remaining >= self.program.threads[thread].len() {
            remaining -= self.program.threads[thread].len();
            thread += 1;
        }
        let id = OpId {
            thread: ThreadId(thread),
            index: remaining,
        };
        let op = self.program.threads[thread][remaining];
        if stopped_threads[thread] {
            self.shapes(op_number + 1, candidate, stopped_threads);
            return;
        }
        for roles in role_options(&op, self.limits) {
            let start = candidate.events.len();
            for (step, role) in roles.iter().copied().enumerate() {
                candidate.events.push(EventChoice {
                    id: EventId { op: id, step },
                    role,
                    reads_from: None,
                });
            }
            // A fetch expansion without its final commit is a terminal path.
            let terminal = matches!(op.action, Action::Fetch { .. })
                && (roles.is_empty() || roles.last() != Some(&EventRole::Rmw));
            stopped_threads[thread] = terminal;
            self.shapes(op_number + 1, candidate, stopped_threads);
            if roles.is_empty()
                && op.condition.is_some()
                && matches!(op.action, Action::Fetch { .. })
            {
                // The same no-event shape can mean a false condition rather
                // than a terminal argument trap. Only the former continues.
                stopped_threads[thread] = false;
                self.shapes(op_number + 1, candidate, stopped_threads);
            }
            stopped_threads[thread] = false;
            candidate.events.truncate(start);
            if self.stopped {
                return;
            }
        }
    }
    fn mo(&mut self, cell: usize, candidate: &mut Candidate) {
        if self.stopped {
            return;
        }
        if cell == self.program.cells.len() {
            self.rf(0, candidate);
            return;
        }
        let mut writes: Vec<_> = candidate
            .events
            .iter()
            .filter(|event| {
                modifying(event.role)
                    && self.program.threads[event.id.op.thread.0][event.id.op.index].cell
                        == CellId(cell)
            })
            .map(|event| WriteId::Event(event.id))
            .collect();
        visit_permutations(&mut writes, 0, &mut |order| {
            if self.stopped {
                return;
            }
            candidate.modification_order[cell].clear();
            candidate.modification_order[cell].push(WriteId::Init(CellId(cell)));
            candidate.modification_order[cell].extend_from_slice(order);
            self.mo(cell + 1, candidate);
        });
    }
    fn rf(&mut self, index: usize, candidate: &mut Candidate) {
        if self.stopped {
            return;
        }
        if index == candidate.events.len() {
            let mut sc: Vec<_> = candidate
                .events
                .iter()
                .filter(|event| {
                    let op = &self.program.threads[event.id.op.thread.0][event.id.op.index];
                    let order = match event.role {
                        EventRole::CasFailure => match op.action {
                            Action::CompareExchange { failure, .. } => failure,
                            _ => op.order,
                        },
                        EventRole::FetchInitial | EventRole::FetchFailure => {
                            failure_order(op.order)
                        }
                        _ => op.order,
                    };
                    op.scope == Scope::Process && order == Order::SeqCst
                })
                .map(|event| event.id)
                .collect();
            visit_permutations(&mut sc, 0, &mut |order| {
                if self.stopped {
                    return;
                }
                candidate.sequentially_consistent.clear();
                candidate.sequentially_consistent.extend_from_slice(order);
                self.complete(candidate);
            });
            return;
        }
        let event = &candidate.events[index];
        if !reading(event.role) {
            self.rf(index + 1, candidate);
            return;
        }
        let cell = self.program.threads[event.id.op.thread.0][event.id.op.index]
            .cell
            .0;
        // RMW predecessor is fixed by MO; all non-RMW reads enumerate every write.
        if event.role == EventRole::Rmw {
            let order = &candidate.modification_order[cell];
            let Some(position) = order
                .iter()
                .position(|write| *write == WriteId::Event(event.id))
            else {
                return;
            };
            candidate.events[index].reads_from = Some(order[position - 1]);
            self.rf(index + 1, candidate);
        } else {
            let count = candidate.modification_order[cell].len();
            for source in 0..count {
                candidate.events[index].reads_from =
                    Some(candidate.modification_order[cell][source]);
                self.rf(index + 1, candidate);
                if self.stopped {
                    return;
                }
            }
        }
    }
    fn complete(&mut self, candidate: &Candidate) {
        if self.report.checked_candidates >= self.limits.states {
            self.stop(Limit::States);
            return;
        }
        let charge = work_per_candidate(candidate.events.len());
        let Some(next_work) = self.work.checked_add(charge) else {
            self.stop(Limit::Work);
            return;
        };
        if next_work > self.limits.work {
            self.stop(Limit::Work);
            return;
        }
        self.work = next_work;
        self.report.checked_candidates += 1;
        match check(self.program, candidate, self.limits) {
            Ok(outcome) => {
                if self.report.outcomes.len() as u64 >= self.limits.states
                    && !self.report.outcomes.contains_key(&outcome)
                {
                    self.stop(Limit::States);
                    return;
                }
                self.report
                    .outcomes
                    .entry(outcome)
                    .or_insert_with(|| candidate.clone());
            }
            Err(ModelError::Limit(limit)) => self.stop(limit),
            Err(ModelError::Forbidden(_) | ModelError::MalformedCandidate(_)) => {}
            Err(ModelError::InvalidProgram(_)) => unreachable!("prevalidated trusted program"),
        }
    }
}
/// Enumerate all MO, RF, process-SC and weak-failure choices within the declared
/// finite domain, or return an explicit incomplete result before excessive work.
///
/// Preflight bounds are deliberately conservative; an incomplete result can have
/// no visited candidates. It is not a claim that any particular outcome is
/// forbidden. Malformed/unsupported typed programs return an error instead.
pub fn explore(program: &Program, limits: Limits) -> Result<Exploration, ModelError> {
    let estimate = match estimate(program, limits) {
        Ok(estimate) => estimate,
        Err(ModelError::Limit(limit)) => {
            return Ok(Exploration {
                completeness: Completeness::Incomplete(limit),
                estimate: Estimate::default(),
                checked_candidates: 0,
                outcomes: BTreeMap::new(),
            });
        }
        Err(error) => return Err(error),
    };
    let exceeded = if estimate.events > limits.events {
        Some(Limit::Events)
    } else if estimate.candidates == u64::MAX || estimate.candidates > limits.states {
        Some(Limit::States)
    } else if estimate.work == u64::MAX || estimate.work > limits.work {
        Some(Limit::Work)
    } else {
        None
    };
    let report = Exploration {
        completeness: exceeded.map_or(Completeness::Complete, Completeness::Incomplete),
        estimate,
        checked_candidates: 0,
        outcomes: BTreeMap::new(),
    };
    if exceeded.is_some() {
        return Ok(report);
    }
    let mut search = Search {
        program,
        limits,
        report,
        work: 0,
        stopped: false,
    };
    let mut candidate = Candidate {
        program: program.id,
        events: Vec::with_capacity(estimate.events),
        modification_order: vec![Vec::new(); program.cells.len()],
        sequentially_consistent: Vec::new(),
    };
    search.shapes(0, &mut candidate, &mut vec![false; program.threads.len()]);
    Ok(search.report)
}

/// Why a parsed source atomic form cannot become a model operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceMapError {
    /// `atomic.new` initializes a cell; it is not an access event.
    NotAnAccess,
    /// The scalar is not i32, i64 or bool, or the operation does not support it.
    UnsupportedScalar,
    /// An accessing operation carries no static order.
    MissingOrder,
    /// A static failure order on a non-CAS operation.
    UnexpectedOrder,
    /// The static order or CAS pair is outside the CPU-A2 table.
    InvalidOrder(AtomicError),
    /// Wrong number of stack operands for this operation.
    Operands {
        /// Operands the operation consumes.
        expected: usize,
        /// Operands supplied.
        found: usize,
    },
    /// A constant operand does not have the operation's scalar kind.
    OperandKind,
}

/// Map one parsed `atomic.*` source form to its CPU-MM1 operation.
///
/// `operands` are the value operands in source stack order: store/exchange/fetch
/// take one (none for `fetch_neg` and `fetch_not`), compare/exchange takes the
/// expected then the desired scalar, load takes none. Static order legality is
/// checked first, from the same contract the parser and runtime use, so the
/// result for an illegal pair is `InvalidOrder` and nothing else is inspected.
pub fn source_operation(
    operation: CpuAtomicOperation,
    scalar: Type,
    scope: Scope,
    order: Option<Order>,
    failure: Option<Order>,
    cell: CellId,
    operands: &[Operand],
) -> Result<Operation, SourceMapError> {
    use CpuAtomicOperation as S;
    let kind = match scalar {
        Type::Bool => ScalarKind::Bool,
        Type::I32 => ScalarKind::I32,
        Type::I64 => ScalarKind::I64,
        _ => return Err(SourceMapError::UnsupportedScalar),
    };
    if operation == S::New {
        return Err(SourceMapError::NotAnAccess);
    }
    let order = order.ok_or(SourceMapError::MissingOrder)?;
    let is_cas = matches!(operation, S::CompareExchange | S::CompareExchangeWeak);
    if !is_cas && failure.is_some() {
        return Err(SourceMapError::UnexpectedOrder);
    }
    match operation {
        S::Load if !order.permits_load() => {
            return Err(SourceMapError::InvalidOrder(AtomicError::InvalidLoadOrder));
        }
        S::Store if !order.permits_store() => {
            return Err(SourceMapError::InvalidOrder(AtomicError::InvalidStoreOrder));
        }
        _ => {}
    }
    let failure = if is_cas {
        let failure = failure.ok_or(SourceMapError::MissingOrder)?;
        if !order.permits_failure(failure) {
            return Err(SourceMapError::InvalidOrder(
                AtomicError::InvalidCompareExchangeOrder,
            ));
        }
        Some(failure)
    } else {
        None
    };
    let integer_only = matches!(
        operation,
        S::FetchAdd
            | S::FetchSub
            | S::FetchMul
            | S::FetchDiv
            | S::FetchRem
            | S::FetchShl
            | S::FetchShr
            | S::FetchNeg
    );
    if integer_only && kind == ScalarKind::Bool
        || operation == S::FetchNot && kind != ScalarKind::Bool
    {
        return Err(SourceMapError::UnsupportedScalar);
    }
    let arity = match operation {
        S::Load | S::FetchNeg | S::FetchNot => 0,
        S::CompareExchange | S::CompareExchangeWeak => 2,
        _ => 1,
    };
    if operands.len() != arity {
        return Err(SourceMapError::Operands {
            expected: arity,
            found: operands.len(),
        });
    }
    if operands
        .iter()
        .any(|operand| matches!(operand, Operand::Constant(value) if value.kind() != kind))
    {
        return Err(SourceMapError::OperandKind);
    }
    let fetch = |op: FetchOp| Action::Fetch {
        op,
        argument: operands.first().copied(),
    };
    let action = match operation {
        S::New => unreachable!("handled above"),
        S::Load => Action::Load,
        S::Store => Action::Store(operands[0]),
        S::Exchange => Action::Exchange(operands[0]),
        S::CompareExchange | S::CompareExchangeWeak => Action::CompareExchange {
            expected: operands[0],
            desired: operands[1],
            failure: failure.expect("compare/exchange has a failure order"),
            weak: operation == S::CompareExchangeWeak,
        },
        S::FetchAdd => fetch(FetchOp::Add),
        S::FetchSub => fetch(FetchOp::Sub),
        S::FetchMul => fetch(FetchOp::Mul),
        S::FetchDiv => fetch(FetchOp::Div),
        S::FetchRem => fetch(FetchOp::Rem),
        S::FetchShl => fetch(FetchOp::Shl),
        S::FetchShr => fetch(FetchOp::Shr),
        S::FetchAnd => fetch(FetchOp::And),
        S::FetchOr => fetch(FetchOp::Or),
        S::FetchXor => fetch(FetchOp::Xor),
        S::FetchNeg => fetch(FetchOp::Neg),
        S::FetchNot => fetch(FetchOp::Not),
    };
    Ok(Operation {
        cell,
        scope,
        order,
        condition: None,
        action,
    })
}
