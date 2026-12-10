//! P003-T04: source atomic forms -> CPU-MM1 allowed outcomes -> real runtime stress.
//!
//! Every form is first parsed by the real `cpu-concurrency-experiment-0` parser (the
//! same front end `khan check` uses), mapped to a CPU-MM1 `Operation` by
//! `cpu_memory_model::source_operation`, explored exhaustively for its allowed outcome
//! set, then executed on the real `cpu_atomic` runtime by contending threads. Every
//! observed outcome must be allowed. Allowed outcomes that are never observed are
//! reported, never failed: hardware need not exhibit every allowed weak behavior.
//!
//! Expected values for arithmetic and race tests come from an independent serial
//! oracle written here from CPU-A3 (`serial`), not from the model or the runtime.
//! This does not execute Khan source (source CPU execution is closed), qualify a
//! target, or prove the model equals the hardware.
#![cfg(all(
    not(target_family = "wasm"),
    target_has_atomic = "8",
    target_has_atomic = "32",
    target_has_atomic = "64",
    target_has_atomic = "ptr"
))]

use khan::{
    Limits,
    ast::{CpuAtomicOperation as S, CpuOperation, Declaration, NodeKind, Type, TypeExpr},
    check::LanguageProfile,
    cpu_atomic::{Atomic, ThreadAtomic},
    cpu_atomic_contract::{AtomicError, Order, Scope},
    cpu_memory_model::{
        ArithmeticError, Cell, CellId, Completeness, Limits as ModelLimits, ModelError,
        Observation, Operand, Operation, Outcome, Program, ProgramId, Scalar, SourceMapError,
        ThreadId, explore, source_operation,
    },
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const ORDERS: [(&str, Order); 5] = [
    ("relaxed", Order::Relaxed),
    ("acquire", Order::Acquire),
    ("release", Order::Release),
    ("acq_rel", Order::AcqRel),
    ("seq_cst", Order::SeqCst),
];

fn iterations(default: usize) -> usize {
    std::env::var("KHAN_ATOMIC_STRESS_ITERS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

// ---- Source front end ---------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct Form {
    operation: S,
    scalar: Type,
    scope: Scope,
    order: Option<Order>,
    failure: Option<Order>,
}

fn parse_form(text: &str) -> Result<Form, khan::Diagnostic> {
    let program = format!("fn main() effects []{{{text}}}");
    let limits = Limits::default();
    let tokens = khan::lexer::lex(&program, &limits)?;
    let source = khan::parser::parse_source_with_identity(
        &tokens,
        &limits,
        LanguageProfile::CpuConcurrencyExperiment0,
        khan::digest::sha256_bytes(program.as_bytes()),
    )?;
    let Declaration::Function(main) = &source.declarations[0] else {
        panic!("main")
    };
    let NodeKind::Cpu(CpuOperation::Atomic {
        operation,
        scalar: TypeExpr::Ground(scalar),
        scope,
        order,
        failure_order,
    }) = main.body[0].kind.clone()
    else {
        panic!("not an atomic form: {text}")
    };
    Ok(Form {
        operation,
        scalar,
        scope,
        order,
        failure: failure_order,
    })
}

fn text(name: &str, ty: &str, orders: &[&str], scope: &str) -> String {
    let orders: String = orders.iter().map(|o| format!(" order.{o}")).collect();
    format!("atomic.{name} [{ty}]{orders} scope.{scope}")
}

#[derive(Clone, Debug)]
struct Step {
    cell: usize,
    form: Form,
    args: Vec<Scalar>,
}

fn step(cell: usize, name: &str, ty: &str, orders: &[&str], args: &[Scalar]) -> Step {
    let source = text(name, ty, orders, "process");
    Step {
        cell,
        form: parse_form(&source).unwrap_or_else(|e| panic!("{source}: {e}")),
        args: args.to_vec(),
    }
}

fn i(value: i32) -> Scalar {
    Scalar::I32(value)
}

#[derive(Clone, Debug)]
struct Litmus {
    name: String,
    init: Vec<Scalar>,
    threads: Vec<Vec<Step>>,
}

fn litmus(name: impl Into<String>, init: &[Scalar], threads: Vec<Vec<Step>>) -> Litmus {
    Litmus {
        name: name.into(),
        init: init.to_vec(),
        threads,
    }
}

// ---- Model side ---------------------------------------------------------------

fn model_operation(step: &Step) -> Result<Operation, SourceMapError> {
    let operands: Vec<_> = step.args.iter().copied().map(Operand::Constant).collect();
    source_operation(
        step.form.operation,
        step.form.scalar,
        step.form.scope,
        step.form.order,
        step.form.failure,
        CellId(step.cell),
        &operands,
    )
}

fn allowed(litmus: &Litmus, scope: Scope) -> BTreeSet<Outcome> {
    let program = Program {
        id: ProgramId(1),
        cells: litmus
            .init
            .iter()
            .map(|initial| Cell {
                initial: *initial,
                scope,
                owner: (scope == Scope::Thread).then_some(ThreadId(0)),
            })
            .collect(),
        threads: litmus
            .threads
            .iter()
            .map(|thread| {
                thread
                    .iter()
                    .map(|step| {
                        let mut operation = model_operation(step).unwrap();
                        operation.scope = scope;
                        operation
                    })
                    .collect()
            })
            .collect(),
    };
    let limits = ModelLimits {
        // One failed internal attempt per concurrent writer is enough for these
        // litmus: a synthesized fetch can only be interfered with by another write.
        failed_attempts: litmus.threads.len().saturating_sub(1).min(2),
        states: 50_000_000,
        work: 50_000_000_000,
        ..ModelLimits::default()
    };
    let report = explore(&program, limits).unwrap_or_else(|e| panic!("{}: {e}", litmus.name));
    assert_eq!(
        report.completeness,
        Completeness::Complete,
        "{}: exploration incomplete",
        litmus.name
    );
    assert!(!report.outcomes.is_empty(), "{}", litmus.name);
    report.outcomes.into_keys().collect()
}

// ---- Runtime side -------------------------------------------------------------

enum Rt {
    P32(Atomic<i32>),
    P64(Atomic<i64>),
    PB(Atomic<bool>),
    T32(ThreadAtomic<i32>),
    T64(ThreadAtomic<i64>),
    TB(ThreadAtomic<bool>),
}

/// Process-scope cells only: `Send + Sync`, shared by the stress threads.
enum PRt {
    P32(Atomic<i32>),
    P64(Atomic<i64>),
    PB(Atomic<bool>),
}

fn prt_new(initial: Scalar) -> PRt {
    match initial {
        Scalar::I32(v) => PRt::P32(Atomic::new(v)),
        Scalar::I64(v) => PRt::P64(Atomic::new(v)),
        Scalar::Bool(v) => PRt::PB(Atomic::new(v)),
    }
}

fn rt_new(initial: Scalar, scope: Scope) -> Rt {
    match (initial, scope) {
        (Scalar::I32(v), Scope::Process) => Rt::P32(Atomic::new(v)),
        (Scalar::I64(v), Scope::Process) => Rt::P64(Atomic::new(v)),
        (Scalar::Bool(v), Scope::Process) => Rt::PB(Atomic::new(v)),
        (Scalar::I32(v), Scope::Thread) => Rt::T32(ThreadAtomic::new(v)),
        (Scalar::I64(v), Scope::Thread) => Rt::T64(ThreadAtomic::new(v)),
        (Scalar::Bool(v), Scope::Thread) => Rt::TB(ThreadAtomic::new(v)),
    }
}

fn trap(error: AtomicError) -> Observation {
    Observation::Trap(match error {
        AtomicError::DivisionByZero => ArithmeticError::DivisionByZero,
        AtomicError::DivisionOverflow => ArithmeticError::DivisionOverflow,
        AtomicError::ShiftOutOfRange => ArithmeticError::ShiftOutOfRange,
        other => panic!("order error {other} reached a legal form"),
    })
}

macro_rules! integer_cell {
    ($cell:expr, $variant:ident, $form:expr, $args:expr) => {{
        let cell = $cell;
        let order = $form.order.unwrap();
        let failure = $form.failure;
        let arg = |index: usize| match $args[index] {
            Scalar::$variant(value) => value,
            other => panic!("operand kind {other:?}"),
        };
        let value = |result: Result<_, AtomicError>| match result {
            Ok(old) => Observation::Value(Scalar::$variant(old)),
            Err(error) => trap(error),
        };
        let compare = |result: Result<_, AtomicError>| match result {
            Ok((old, success)) => Observation::CompareExchange {
                old: Scalar::$variant(old),
                success,
            },
            Err(error) => panic!("{error}"),
        };
        match $form.operation {
            S::Load => value(cell.load(order)),
            S::Store => {
                cell.store(arg(0), order).unwrap();
                Observation::Stored
            }
            S::Exchange => value(cell.exchange(arg(0), order)),
            S::CompareExchange => {
                compare(cell.compare_exchange(arg(0), arg(1), order, failure.unwrap()))
            }
            S::CompareExchangeWeak => {
                compare(cell.compare_exchange_weak(arg(0), arg(1), order, failure.unwrap()))
            }
            S::FetchAdd => value(cell.fetch_add(arg(0), order)),
            S::FetchSub => value(cell.fetch_sub(arg(0), order)),
            S::FetchMul => value(cell.fetch_mul(arg(0), order)),
            S::FetchDiv => value(cell.fetch_div(arg(0), order)),
            S::FetchRem => value(cell.fetch_rem(arg(0), order)),
            S::FetchShl => value(cell.fetch_shl(arg(0), order)),
            S::FetchShr => value(cell.fetch_shr(arg(0), order)),
            S::FetchAnd => value(cell.fetch_and(arg(0), order)),
            S::FetchOr => value(cell.fetch_or(arg(0), order)),
            S::FetchXor => value(cell.fetch_xor(arg(0), order)),
            S::FetchNeg => value(cell.fetch_neg(order)),
            other => panic!("{other:?} is not an integer access"),
        }
    }};
}

macro_rules! bool_cell {
    ($cell:expr, $form:expr, $args:expr) => {{
        let cell = $cell;
        let order = $form.order.unwrap();
        let failure = $form.failure;
        let arg = |index: usize| match $args[index] {
            Scalar::Bool(value) => value,
            other => panic!("operand kind {other:?}"),
        };
        let value = |old: bool| Observation::Value(Scalar::Bool(old));
        match $form.operation {
            S::Load => value(cell.load(order).unwrap()),
            S::Store => {
                cell.store(arg(0), order).unwrap();
                Observation::Stored
            }
            S::Exchange => value(cell.exchange(arg(0), order).unwrap()),
            S::CompareExchange | S::CompareExchangeWeak => {
                let result = if $form.operation == S::CompareExchange {
                    cell.compare_exchange(arg(0), arg(1), order, failure.unwrap())
                } else {
                    cell.compare_exchange_weak(arg(0), arg(1), order, failure.unwrap())
                };
                let (old, success) = result.unwrap();
                Observation::CompareExchange {
                    old: Scalar::Bool(old),
                    success,
                }
            }
            S::FetchAnd => value(cell.fetch_and(arg(0), order).unwrap()),
            S::FetchOr => value(cell.fetch_or(arg(0), order).unwrap()),
            S::FetchXor => value(cell.fetch_xor(arg(0), order).unwrap()),
            S::FetchNot => value(cell.fetch_not(order).unwrap()),
            other => panic!("{other:?} is not a boolean access"),
        }
    }};
}

fn exec(cell: &Rt, step: &Step) -> Observation {
    match cell {
        Rt::P32(c) => integer_cell!(c, I32, step.form, step.args),
        Rt::P64(c) => integer_cell!(c, I64, step.form, step.args),
        Rt::T32(c) => integer_cell!(c, I32, step.form, step.args),
        Rt::T64(c) => integer_cell!(c, I64, step.form, step.args),
        Rt::PB(c) => bool_cell!(c, step.form, step.args),
        Rt::TB(c) => bool_cell!(c, step.form, step.args),
    }
}

fn pexec(cell: &PRt, step: &Step) -> Observation {
    match cell {
        PRt::P32(c) => integer_cell!(c, I32, step.form, step.args),
        PRt::P64(c) => integer_cell!(c, I64, step.form, step.args),
        PRt::PB(c) => bool_cell!(c, step.form, step.args),
    }
}

fn rt_reset(cell: &PRt, initial: Scalar) {
    match (cell, initial) {
        (PRt::P32(c), Scalar::I32(v)) => c.store(v, Order::SeqCst).unwrap(),
        (PRt::P64(c), Scalar::I64(v)) => c.store(v, Order::SeqCst).unwrap(),
        (PRt::PB(c), Scalar::Bool(v)) => c.store(v, Order::SeqCst).unwrap(),
        _ => unreachable!("cell kind matches its initial value"),
    }
}

/// Execute one thread's steps; a trap stops the thread (later steps are not executed).
fn run_thread(cells: &[PRt], steps: &[Step], broken_add: bool) -> Vec<Observation> {
    let mut out = Vec::with_capacity(steps.len());
    let mut stopped = false;
    for step in steps {
        if stopped {
            out.push(Observation::NotExecuted);
            continue;
        }
        let observation = if broken_add && step.form.operation == S::FetchAdd {
            // Deliberately non-atomic mutant used only by the detection control.
            let PRt::P32(cell) = &cells[step.cell] else {
                unreachable!()
            };
            let Scalar::I32(argument) = step.args[0] else {
                unreachable!()
            };
            let old = cell.load(Order::SeqCst).unwrap();
            std::thread::yield_now();
            cell.store(old.wrapping_add(argument), Order::SeqCst)
                .unwrap();
            Observation::Value(Scalar::I32(old))
        } else {
            pexec(&cells[step.cell], step)
        };
        stopped = matches!(observation, Observation::Trap(_));
        out.push(observation);
    }
    out
}

fn spin(rng: &mut u64) {
    *rng ^= *rng << 13;
    *rng ^= *rng >> 7;
    *rng ^= *rng << 17;
    let count = *rng % 96;
    for _ in 0..count {
        std::hint::spin_loop();
    }
    if (*rng).is_multiple_of(7) {
        std::thread::yield_now();
    }
}

fn wait_for(counter: &AtomicUsize, target: usize) {
    let mut spins = 0u32;
    while counter.load(Ordering::Acquire) < target {
        spins += 1;
        if spins.is_multiple_of(256) {
            std::thread::yield_now();
        } else {
            std::hint::spin_loop();
        }
    }
}

/// Run the litmus on real threads and count every observed outcome.
fn stress(litmus: &Litmus, count: usize, seed: u64, broken_add: bool) -> BTreeMap<Outcome, u64> {
    let cells: Vec<_> = litmus
        .init
        .iter()
        .map(|initial| prt_new(*initial))
        .collect();
    let threads = litmus.threads.len();
    let go = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let results: Vec<Mutex<Vec<Observation>>> =
        (0..threads).map(|_| Mutex::new(Vec::new())).collect();
    let mut seen = BTreeMap::new();
    std::thread::scope(|scope| {
        for (index, steps) in litmus.threads.iter().enumerate() {
            let (cells, go, done, stop, results) = (&cells, &go, &done, &stop, &results);
            scope.spawn(move || {
                let mut rng = seed ^ (0x9E37_79B9_7F4A_7C15u64.wrapping_mul(index as u64 + 1));
                let mut generation = 0;
                loop {
                    wait_for(go, generation + 1);
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    generation += 1;
                    spin(&mut rng);
                    let observed = run_thread(cells, steps, broken_add);
                    *results[index].lock().unwrap() = observed;
                    done.fetch_add(1, Ordering::Release);
                }
            });
        }
        for round in 0..count {
            for (cell, initial) in cells.iter().zip(&litmus.init) {
                rt_reset(cell, *initial);
            }
            done.store(0, Ordering::Release);
            go.store(round + 1, Ordering::Release);
            wait_for(&done, threads);
            let outcome = Outcome(
                results
                    .iter()
                    .map(|slot| slot.lock().unwrap().clone())
                    .collect(),
            );
            *seen.entry(outcome).or_insert(0u64) += 1;
        }
        stop.store(true, Ordering::Release);
        go.store(count + 1, Ordering::Release);
    });
    seen
}

fn violations(allowed: &BTreeSet<Outcome>, seen: &BTreeMap<Outcome, u64>) -> Vec<Outcome> {
    seen.keys()
        .filter(|o| !allowed.contains(*o))
        .cloned()
        .collect()
}

/// Differential: model-allowed outcomes against real-runtime observations.
fn differential(litmus: &Litmus, count: usize) -> (BTreeSet<Outcome>, BTreeMap<Outcome, u64>) {
    let allowed = allowed(litmus, Scope::Process);
    let seen = observe(litmus, &allowed, count);
    (allowed, seen)
}

/// Run the litmus on the runtime and require every observation to be in `allowed`.
fn observe(litmus: &Litmus, allowed: &BTreeSet<Outcome>, count: usize) -> BTreeMap<Outcome, u64> {
    let seen = stress(litmus, count, 0x5EED_0003_0004, false);
    let bad = violations(allowed, &seen);
    assert!(
        bad.is_empty(),
        "{}: runtime produced outcomes the oracle forbids: {bad:#?}",
        litmus.name
    );
    println!(
        "litmus {:<44} allowed {:>3} observed {:>3} of {count}",
        litmus.name,
        allowed.len(),
        seen.len()
    );
    seen
}

fn pairs(allowed: &BTreeSet<Outcome>, thread: usize, a: usize, b: usize) -> BTreeSet<(i32, i32)> {
    let value = |o: &Outcome, index: usize| match o.0[thread][index] {
        Observation::Value(Scalar::I32(v)) => v,
        ref other => panic!("{other:?}"),
    };
    allowed.iter().map(|o| (value(o, a), value(o, b))).collect()
}

// ---- Independent serial oracle (CPU-A3), not derived from model or runtime ----

macro_rules! arithmetic {
    ($name:ident, $ty:ty, $variant:ident, $bits:expr) => {
        fn $name(op: S, old: $ty, arg: Option<$ty>) -> (Observation, $ty) {
            let ok = |new: $ty| (Observation::Value(Scalar::$variant(old)), new);
            let trap = |e| (Observation::Trap(e), old);
            let a = arg.unwrap_or(0);
            match op {
                S::FetchAdd => ok(old.wrapping_add(a)),
                S::FetchSub => ok(old.wrapping_sub(a)),
                S::FetchMul => ok(old.wrapping_mul(a)),
                S::FetchNeg => ok(old.wrapping_neg()),
                S::FetchAnd => ok(old & a),
                S::FetchOr => ok(old | a),
                S::FetchXor => ok(old ^ a),
                S::FetchDiv | S::FetchRem => {
                    if a == 0 {
                        trap(ArithmeticError::DivisionByZero)
                    } else if old == <$ty>::MIN && a == -1 {
                        trap(ArithmeticError::DivisionOverflow)
                    } else if op == S::FetchDiv {
                        ok(old / a)
                    } else {
                        ok(old % a)
                    }
                }
                S::FetchShl | S::FetchShr => {
                    if !(0..$bits).contains(&a) {
                        trap(ArithmeticError::ShiftOutOfRange)
                    } else if op == S::FetchShl {
                        ok(old << a)
                    } else {
                        ok(old >> a)
                    }
                }
                other => panic!("{other:?}"),
            }
        }
    };
}
arithmetic!(arithmetic_i32, i32, I32, 32);
arithmetic!(arithmetic_i64, i64, I64, 64);

/// One operation applied to a cell holding `old`: its observation and the new cell value.
fn serial(step: &Step, old: Scalar) -> (Observation, Scalar) {
    use Observation::*;
    match step.form.operation {
        S::Load => (Value(old), old),
        S::Store => (Stored, step.args[0]),
        S::Exchange => (Value(old), step.args[0]),
        S::CompareExchange | S::CompareExchangeWeak => {
            let hit = old == step.args[0];
            (
                CompareExchange { old, success: hit },
                if hit { step.args[1] } else { old },
            )
        }
        S::FetchNot => match old {
            Scalar::Bool(v) => (Value(old), Scalar::Bool(!v)),
            other => panic!("{other:?}"),
        },
        operation => match (old, step.args.first().copied()) {
            (Scalar::I32(o), a) => {
                let (obs, new) = arithmetic_i32(
                    operation,
                    o,
                    a.map(|a| match a {
                        Scalar::I32(v) => v,
                        _ => unreachable!(),
                    }),
                );
                (obs, Scalar::I32(new))
            }
            (Scalar::I64(o), a) => {
                let (obs, new) = arithmetic_i64(
                    operation,
                    o,
                    a.map(|a| match a {
                        Scalar::I64(v) => v,
                        _ => unreachable!(),
                    }),
                );
                (obs, Scalar::I64(new))
            }
            (Scalar::Bool(o), Some(Scalar::Bool(a))) => {
                let new = match operation {
                    S::FetchAnd => o & a,
                    S::FetchOr => o | a,
                    S::FetchXor => o ^ a,
                    other => panic!("{other:?}"),
                };
                (Value(old), Scalar::Bool(new))
            }
            other => panic!("{other:?}"),
        },
    }
}

/// Every serial order of single-step threads on one cell.
fn serial_outcomes(litmus: &Litmus) -> BTreeSet<Outcome> {
    fn permutations(n: usize) -> Vec<Vec<usize>> {
        if n == 0 {
            return vec![vec![]];
        }
        let mut out = Vec::new();
        for rest in permutations(n - 1) {
            for at in 0..=rest.len() {
                let mut p = rest.clone();
                p.insert(at, n - 1);
                out.push(p);
            }
        }
        out
    }
    permutations(litmus.threads.len())
        .into_iter()
        .map(|order| {
            let mut cell = litmus.init[0];
            let mut observed = vec![Vec::new(); litmus.threads.len()];
            for thread in order {
                let (observation, new) = serial(&litmus.threads[thread][0], cell);
                cell = new;
                observed[thread].push(observation);
            }
            Outcome(observed)
        })
        .collect()
}

// ---- 1. CPU-A-ORDER: the static order matrix ----------------------------------

/// Independent CPU-A2 oracle written from the specification table.
fn legal(kind: &str, order: &str, failure: Option<&str>) -> bool {
    match kind {
        "load" => ["relaxed", "acquire", "seq_cst"].contains(&order),
        "store" => ["relaxed", "release", "seq_cst"].contains(&order),
        "rmw" => true,
        "cas" => {
            let table: &[(&str, &[&str])] = &[
                ("relaxed", &["relaxed"]),
                ("acquire", &["relaxed", "acquire"]),
                ("release", &["relaxed"]),
                ("acq_rel", &["relaxed", "acquire"]),
                ("seq_cst", &["relaxed", "acquire", "seq_cst"]),
            ];
            table
                .iter()
                .find(|(success, _)| *success == order)
                .is_some_and(|(_, failures)| failures.contains(&failure.unwrap()))
        }
        _ => unreachable!(),
    }
}

fn order_of(name: &str) -> Order {
    ORDERS.iter().find(|(n, _)| *n == name).unwrap().1
}

/// (word, kind for the oracle, scalar, value operands)
fn order_forms() -> Vec<(&'static str, &'static str, &'static str, Vec<Scalar>)> {
    let mut forms = vec![
        ("load", "load", "i32", vec![]),
        ("load", "load", "i64", vec![]),
        ("load", "load", "bool", vec![]),
        ("store", "store", "i32", vec![i(1)]),
        ("store", "store", "i64", vec![Scalar::I64(1)]),
        ("store", "store", "bool", vec![Scalar::Bool(true)]),
        ("exchange", "rmw", "i32", vec![i(1)]),
        ("exchange", "rmw", "i64", vec![Scalar::I64(1)]),
        ("exchange", "rmw", "bool", vec![Scalar::Bool(true)]),
        ("compare_exchange", "cas", "i32", vec![i(7), i(1)]),
        (
            "compare_exchange",
            "cas",
            "i64",
            vec![Scalar::I64(7), Scalar::I64(1)],
        ),
        (
            "compare_exchange",
            "cas",
            "bool",
            vec![Scalar::Bool(false), Scalar::Bool(true)],
        ),
        ("compare_exchange_weak", "cas", "i32", vec![i(7), i(1)]),
        (
            "compare_exchange_weak",
            "cas",
            "i64",
            vec![Scalar::I64(7), Scalar::I64(1)],
        ),
        (
            "compare_exchange_weak",
            "cas",
            "bool",
            vec![Scalar::Bool(false), Scalar::Bool(true)],
        ),
        ("fetch_not", "rmw", "bool", vec![]),
        ("fetch_and", "rmw", "bool", vec![Scalar::Bool(true)]),
        ("fetch_or", "rmw", "bool", vec![Scalar::Bool(true)]),
        ("fetch_xor", "rmw", "bool", vec![Scalar::Bool(true)]),
    ];
    for scalar in ["i32", "i64"] {
        for word in [
            "fetch_add",
            "fetch_sub",
            "fetch_mul",
            "fetch_div",
            "fetch_rem",
            "fetch_shl",
            "fetch_shr",
            "fetch_and",
            "fetch_or",
            "fetch_xor",
            "fetch_neg",
        ] {
            let one = if scalar == "i32" {
                i(1)
            } else {
                Scalar::I64(1)
            };
            let args = if word == "fetch_neg" {
                vec![]
            } else {
                vec![one]
            };
            forms.push((word, "rmw", scalar, args));
        }
    }
    forms
}

fn initial_of(scalar: &str) -> Scalar {
    match scalar {
        "i32" => i(7),
        "i64" => Scalar::I64(7),
        _ => Scalar::Bool(false),
    }
}

#[test]
fn illegal_order_pairs_fail_in_every_layer_before_any_effect() {
    let mut checked = 0;
    let mut rejected = 0;
    for (word, kind, scalar, args) in order_forms() {
        let failures: Vec<Option<&str>> = if kind == "cas" {
            ORDERS.iter().map(|(n, _)| Some(*n)).collect()
        } else {
            vec![None]
        };
        for (order, _) in ORDERS {
            for failure in &failures {
                for scope in ["process", "thread"] {
                    let orders: Vec<&str> = std::iter::once(order).chain(*failure).collect();
                    let source = text(word, scalar, &orders, scope);
                    let expect = legal(kind, order, *failure);
                    checked += 1;
                    // Layer 1: the real parser, statically, with the same diagnostic.
                    let parsed = parse_form(&source);
                    match (&parsed, expect) {
                        (Ok(_), true) => {}
                        (Err(e), false) => {
                            assert_eq!(
                                (e.code, e.message.as_str()),
                                ("CPU001", "invalid static atomic order"),
                                "{source}"
                            )
                        }
                        (got, _) => panic!("{source}: legal={expect} but parse {got:?}"),
                    }
                    // Layer 2: the model mapping, from the same static fields.
                    let form = Form {
                        operation: parsed
                            .as_ref()
                            .map_or_else(|_| word_op(word), |f| f.operation),
                        scalar: scalar_type(scalar),
                        scope: if scope == "thread" {
                            Scope::Thread
                        } else {
                            Scope::Process
                        },
                        order: Some(order_of(order)),
                        failure: failure.map(order_of),
                    };
                    let operands: Vec<_> = args.iter().copied().map(Operand::Constant).collect();
                    let mapped = source_operation(
                        form.operation,
                        form.scalar,
                        form.scope,
                        form.order,
                        form.failure,
                        CellId(0),
                        &operands,
                    );
                    assert_eq!(mapped.is_ok(), expect, "{source}: {mapped:?}");
                    if let Err(error) = mapped {
                        assert!(
                            matches!(error, SourceMapError::InvalidOrder(_)),
                            "{source}: {error:?}"
                        );
                    }
                    // Layer 3: the model itself refuses a hand-built illegal operation.
                    if !expect {
                        let operation = Operation {
                            cell: CellId(0),
                            scope: form.scope,
                            order: form.order.unwrap(),
                            condition: None,
                            action: raw_action(form, &operands),
                        };
                        let program = Program {
                            id: ProgramId(2),
                            cells: vec![Cell {
                                initial: initial_of(scalar),
                                scope: form.scope,
                                owner: (form.scope == Scope::Thread).then_some(ThreadId(0)),
                            }],
                            threads: vec![vec![operation]],
                        };
                        assert!(
                            matches!(
                                explore(&program, ModelLimits::default()),
                                Err(ModelError::InvalidProgram(_))
                            ),
                            "{source}: model accepted an illegal order"
                        );
                    }
                    // Layer 4: the runtime returns a typed error and leaves the cell alone.
                    run_order_case(word, scalar, scope, order, *failure, &args, expect);
                    rejected += usize::from(!expect);
                }
            }
        }
    }
    println!("order matrix: {checked} forms, {rejected} rejected in all four layers");
    assert_eq!(
        (checked, rejected),
        (650, 216),
        "41 forms x orders x scopes; 16 illegal pairs per CAS form"
    );
}

fn is_fetch(operation: S) -> bool {
    !matches!(
        operation,
        S::New | S::Load | S::Store | S::Exchange | S::CompareExchange | S::CompareExchangeWeak
    )
}

fn word_op(word: &str) -> S {
    match word {
        "load" => S::Load,
        "store" => S::Store,
        "exchange" => S::Exchange,
        "compare_exchange" => S::CompareExchange,
        "compare_exchange_weak" => S::CompareExchangeWeak,
        "fetch_add" => S::FetchAdd,
        "fetch_sub" => S::FetchSub,
        "fetch_mul" => S::FetchMul,
        "fetch_div" => S::FetchDiv,
        "fetch_rem" => S::FetchRem,
        "fetch_shl" => S::FetchShl,
        "fetch_shr" => S::FetchShr,
        "fetch_and" => S::FetchAnd,
        "fetch_or" => S::FetchOr,
        "fetch_xor" => S::FetchXor,
        "fetch_neg" => S::FetchNeg,
        "fetch_not" => S::FetchNot,
        other => panic!("{other}"),
    }
}

fn scalar_type(scalar: &str) -> Type {
    match scalar {
        "i32" => Type::I32,
        "i64" => Type::I64,
        _ => Type::Bool,
    }
}

/// The action an illegal-order form would carry, built without `source_operation`.
fn raw_action(form: Form, operands: &[Operand]) -> khan::cpu_memory_model::Action {
    use khan::cpu_memory_model::Action;
    match form.operation {
        S::Load => Action::Load,
        S::Store => Action::Store(operands[0]),
        S::CompareExchange | S::CompareExchangeWeak => Action::CompareExchange {
            expected: operands[0],
            desired: operands[1],
            failure: form.failure.unwrap(),
            weak: form.operation == S::CompareExchangeWeak,
        },
        other => panic!("{other:?} has no illegal static order"),
    }
}

fn run_order_case(
    word: &str,
    scalar: &str,
    scope: &str,
    order: &str,
    failure: Option<&str>,
    args: &[Scalar],
    legal: bool,
) {
    let orders: Vec<&str> = std::iter::once(order).chain(failure).collect();
    let source = text(word, scalar, &orders, scope);
    let step = Step {
        cell: 0,
        form: Form {
            operation: word_op(word),
            scalar: scalar_type(scalar),
            scope: if scope == "thread" {
                Scope::Thread
            } else {
                Scope::Process
            },
            order: Some(order_of(order)),
            failure: failure.map(order_of),
        },
        args: args.to_vec(),
    };
    let cell = rt_new(initial_of(scalar), step.form.scope);
    if legal {
        // Legal forms execute; no panic means no order error reached the runtime.
        let _ = exec(&cell, &step);
        return;
    }
    // The runtime entry points return typed errors; call them directly with the
    // illegal order since `exec` is only for legal forms.
    let error = match &cell {
        Rt::P32(c) => illegal_call(c, &step),
        Rt::P64(c) => illegal_call(c, &step),
        Rt::PB(c) => illegal_call(c, &step),
        Rt::T32(c) => illegal_call(c, &step),
        Rt::T64(c) => illegal_call(c, &step),
        Rt::TB(c) => illegal_call(c, &step),
    };
    let expected = match step.form.operation {
        S::Load => AtomicError::InvalidLoadOrder,
        S::Store => AtomicError::InvalidStoreOrder,
        _ => AtomicError::InvalidCompareExchangeOrder,
    };
    assert_eq!(error, expected, "{source}");
    // No effect: the initial value is intact, and a following legal load sees it.
    let load = Step {
        cell: 0,
        form: Form {
            operation: S::Load,
            order: Some(Order::SeqCst),
            failure: None,
            ..step.form
        },
        args: vec![],
    };
    assert_eq!(
        exec(&cell, &load),
        Observation::Value(initial_of(scalar)),
        "{source}: effect before the error"
    );
}

trait Illegal {
    fn illegal(&self, step: &Step) -> AtomicError;
}
macro_rules! illegal_impl {
    ($cell:ident, $scalar:ty, $variant:ident) => {
        impl Illegal for $cell<$scalar> {
            fn illegal(&self, step: &Step) -> AtomicError {
                let order = step.form.order.unwrap();
                let arg = |i: usize| match step.args[i] {
                    Scalar::$variant(v) => v,
                    _ => unreachable!(),
                };
                match step.form.operation {
                    S::Load => self.load(order).unwrap_err(),
                    S::Store => self.store(arg(0), order).unwrap_err(),
                    S::CompareExchange => self
                        .compare_exchange(arg(0), arg(1), order, step.form.failure.unwrap())
                        .unwrap_err(),
                    S::CompareExchangeWeak => self
                        .compare_exchange_weak(arg(0), arg(1), order, step.form.failure.unwrap())
                        .unwrap_err(),
                    other => panic!("{other:?}"),
                }
            }
        }
    };
}
illegal_impl!(Atomic, i32, I32);
illegal_impl!(Atomic, i64, I64);
illegal_impl!(Atomic, bool, Bool);
illegal_impl!(ThreadAtomic, i32, I32);
illegal_impl!(ThreadAtomic, i64, I64);
illegal_impl!(ThreadAtomic, bool, Bool);

fn illegal_call<C: Illegal>(cell: &C, step: &Step) -> AtomicError {
    cell.illegal(step)
}

#[test]
fn unsupported_scalar_and_operand_shapes_fail_before_the_model() {
    for source in [
        "atomic.fetch_add [bool] order.relaxed scope.process",
        "atomic.fetch_neg [bool] order.relaxed scope.process",
        "atomic.fetch_not [i32] order.relaxed scope.process",
        "atomic.load [f64] order.relaxed scope.process",
        "atomic.load [i32] order.relaxed scope.device",
        "atomic.load [i32] scope.process",
    ] {
        assert!(parse_form(source).is_err(), "{source}");
    }
    let c = |v| Operand::Constant(v);
    let map = |op, ty, args: &[Operand], order, failure| {
        source_operation(op, ty, Scope::Process, order, failure, CellId(0), args)
    };
    use Order::*;
    assert_eq!(
        map(S::New, Type::I32, &[], None, None),
        Err(SourceMapError::NotAnAccess)
    );
    assert_eq!(
        map(S::Load, Type::F64, &[], Some(Relaxed), None),
        Err(SourceMapError::UnsupportedScalar)
    );
    assert_eq!(
        map(S::Load, Type::I32, &[], None, None),
        Err(SourceMapError::MissingOrder)
    );
    assert_eq!(
        map(S::Load, Type::I32, &[], Some(Relaxed), Some(Relaxed)),
        Err(SourceMapError::UnexpectedOrder)
    );
    assert_eq!(
        map(
            S::CompareExchange,
            Type::I32,
            &[c(i(0)), c(i(1))],
            Some(SeqCst),
            None
        ),
        Err(SourceMapError::MissingOrder)
    );
    assert_eq!(
        map(
            S::FetchAdd,
            Type::Bool,
            &[c(Scalar::Bool(true))],
            Some(Relaxed),
            None
        ),
        Err(SourceMapError::UnsupportedScalar)
    );
    assert_eq!(
        map(S::FetchNot, Type::I32, &[], Some(Relaxed), None),
        Err(SourceMapError::UnsupportedScalar)
    );
    assert_eq!(
        map(S::Store, Type::I32, &[], Some(Relaxed), None),
        Err(SourceMapError::Operands {
            expected: 1,
            found: 0
        })
    );
    assert_eq!(
        map(
            S::Store,
            Type::I32,
            &[c(Scalar::I64(1))],
            Some(Relaxed),
            None
        ),
        Err(SourceMapError::OperandKind)
    );
    assert_eq!(
        map(S::Store, Type::I32, &[c(i(1))], Some(Acquire), None),
        Err(SourceMapError::InvalidOrder(AtomicError::InvalidStoreOrder))
    );
}

// ---- 2. Numeric forms against the independent serial oracle -------------------

#[test]
fn every_form_single_thread_matches_model_runtime_and_the_serial_oracle() {
    let int_values = |kind: &str| -> Vec<Scalar> {
        if kind == "i32" {
            [0, 1, -1, i32::MIN, i32::MAX, 31, 32].map(i).to_vec()
        } else {
            [0, 1, -1, i64::MIN, i64::MAX, 63, 64]
                .map(Scalar::I64)
                .to_vec()
        }
    };
    let mut cases = 0usize;
    let mut traps = 0usize;
    for scalar in ["i32", "i64", "bool"] {
        let inits: Vec<Scalar> = if scalar == "bool" {
            vec![Scalar::Bool(false), Scalar::Bool(true)]
        } else {
            int_values(scalar).into_iter().take(5).collect()
        };
        let operands: Vec<Scalar> = if scalar == "bool" {
            vec![Scalar::Bool(false), Scalar::Bool(true)]
        } else {
            int_values(scalar)
        };
        let words: &[&str] = if scalar == "bool" {
            &[
                "load",
                "store",
                "exchange",
                "compare_exchange",
                "compare_exchange_weak",
                "fetch_and",
                "fetch_or",
                "fetch_xor",
                "fetch_not",
            ]
        } else {
            &[
                "load",
                "store",
                "exchange",
                "compare_exchange",
                "compare_exchange_weak",
                "fetch_add",
                "fetch_sub",
                "fetch_mul",
                "fetch_div",
                "fetch_rem",
                "fetch_shl",
                "fetch_shr",
                "fetch_and",
                "fetch_or",
                "fetch_xor",
                "fetch_neg",
            ]
        };
        for word in words {
            let arity = match *word {
                "load" | "fetch_neg" | "fetch_not" => 0,
                "compare_exchange" | "compare_exchange_weak" => 2,
                _ => 1,
            };
            for init in &inits {
                let argument_sets: Vec<Vec<Scalar>> = match arity {
                    0 => vec![vec![]],
                    1 => operands.iter().map(|a| vec![*a]).collect(),
                    _ => operands
                        .iter()
                        .take(4)
                        .map(|d| vec![*init, *d])
                        .chain(operands.iter().take(2).map(|e| vec![*e, operands[1]]))
                        .collect(),
                };
                for args in argument_sets {
                    for (order, scope) in [
                        ("seq_cst", "process"),
                        ("relaxed", "process"),
                        ("acq_rel", "thread"),
                    ] {
                        let legal_orders: Vec<&str> = match *word {
                            "load" => vec![if order == "acq_rel" { "acquire" } else { order }],
                            "store" => vec![if order == "acq_rel" { "release" } else { order }],
                            "compare_exchange" | "compare_exchange_weak" => {
                                vec![
                                    if order == "acq_rel" { "acq_rel" } else { order },
                                    if order == "relaxed" {
                                        "relaxed"
                                    } else {
                                        "acquire"
                                    },
                                ]
                            }
                            _ => vec![order],
                        };
                        let source = text(word, scalar, &legal_orders, scope);
                        let form = parse_form(&source).unwrap_or_else(|e| panic!("{source}: {e}"));
                        let step = Step {
                            cell: 0,
                            form,
                            args: args.clone(),
                        };
                        let lit = Litmus {
                            name: source.clone(),
                            init: vec![*init],
                            threads: vec![vec![step.clone()]],
                        };
                        let scope_kind = form.scope;
                        let allowed = allowed(&lit, scope_kind);
                        let (expected, _) = serial(&step, *init);
                        // Exactly the serial result; a weak CAS may additionally fail spuriously.
                        if form.operation == S::CompareExchangeWeak {
                            assert!(
                                allowed.contains(&Outcome(vec![vec![expected.clone()]])),
                                "{source} {init:?} {args:?}"
                            );
                            for extra in &allowed {
                                let spurious = matches!(&extra.0[0][0], Observation::CompareExchange { old, success: false } if *old == *init);
                                assert!(
                                    spurious || *extra == Outcome(vec![vec![expected.clone()]]),
                                    "{source} {init:?} {args:?}: {extra:?}"
                                );
                            }
                        } else {
                            assert_eq!(
                                allowed,
                                BTreeSet::from([Outcome(vec![vec![expected.clone()]])]),
                                "{source} {init:?} {args:?}"
                            );
                        }
                        // The real runtime on a fresh cell of the same family.
                        let cell = rt_new(*init, scope_kind);
                        let observed = exec(&cell, &step);
                        assert!(
                            allowed.contains(&Outcome(vec![vec![observed.clone()]])),
                            "{source} {init:?} {args:?}: runtime {observed:?}, allowed {allowed:?}"
                        );
                        traps += usize::from(matches!(observed, Observation::Trap(_)));
                        cases += 1;
                    }
                }
            }
        }
    }
    println!("single-thread form matrix: {cases} cases ({traps} traps)");
    assert!(cases > 3000 && traps > 100);
}

// ---- 3. Contended forms: serial-set equality, then runtime subset -------------

fn race(word: &str, scalar: &str, order: &[&str], init: Scalar, args: [&[Scalar]; 2]) -> Litmus {
    litmus(
        format!("race {word} [{scalar}] {}", order.join("/")),
        &[init],
        args.iter()
            .map(|a| vec![step(0, word, scalar, order, a)])
            .collect(),
    )
}

#[test]
fn contended_rmw_forms_allow_exactly_the_serial_outcomes_and_the_runtime_stays_inside() {
    let l = Scalar::I64;
    let mut races = Vec::new();
    for order in ["relaxed", "acq_rel", "seq_cst"] {
        let o = [order];
        races.extend([
            race("fetch_add", "i32", &o, i(5), [&[i(3)], &[i(4)]]),
            race("fetch_sub", "i32", &o, i(5), [&[i(3)], &[i(4)]]),
            race("fetch_mul", "i32", &o, i(3), [&[i(2)], &[i(5)]]),
            race("fetch_div", "i32", &o, i(100), [&[i(3)], &[i(7)]]),
            race("fetch_rem", "i32", &o, i(100), [&[i(7)], &[i(9)]]),
            race("fetch_shl", "i32", &o, i(1), [&[i(2)], &[i(3)]]),
            race("fetch_shr", "i32", &o, i(1024), [&[i(2)], &[i(3)]]),
            race(
                "fetch_and",
                "i32",
                &o,
                i(0b1111),
                [&[i(0b1100)], &[i(0b0110)]],
            ),
            race(
                "fetch_or",
                "i32",
                &o,
                i(0b0001),
                [&[i(0b1100)], &[i(0b0110)]],
            ),
            race(
                "fetch_xor",
                "i32",
                &o,
                i(0b1010),
                [&[i(0b1100)], &[i(0b0110)]],
            ),
            race("fetch_neg", "i32", &o, i(5), [&[], &[]]),
            race("exchange", "i32", &o, i(0), [&[i(1)], &[i(2)]]),
            race("fetch_add", "i64", &o, l(i64::MAX - 1), [&[l(1)], &[l(2)]]),
            race("fetch_mul", "i64", &o, l(i64::MAX), [&[l(2)], &[l(3)]]),
            race("fetch_neg", "i64", &o, l(i64::MIN), [&[], &[]]),
            race(
                "fetch_and",
                "bool",
                &o,
                Scalar::Bool(true),
                [&[Scalar::Bool(false)], &[Scalar::Bool(true)]],
            ),
            race(
                "fetch_or",
                "bool",
                &o,
                Scalar::Bool(false),
                [&[Scalar::Bool(true)], &[Scalar::Bool(false)]],
            ),
            race(
                "fetch_xor",
                "bool",
                &o,
                Scalar::Bool(false),
                [&[Scalar::Bool(true)], &[Scalar::Bool(true)]],
            ),
            race("fetch_not", "bool", &o, Scalar::Bool(false), [&[], &[]]),
            // Terminal arithmetic against a concurrent correction.
            race("fetch_div", "i32", &o, i(i32::MIN), [&[i(-1)], &[i(2)]]),
            race("fetch_rem", "i32", &o, i(i32::MIN), [&[i(-1)], &[i(3)]]),
            race("fetch_div", "i32", &o, i(9), [&[i(0)], &[i(3)]]),
            race("fetch_shl", "i32", &o, i(1), [&[i(32)], &[i(3)]]),
            race("fetch_shr", "i64", &o, l(-1), [&[l(-1)], &[l(63)]]),
        ]);
    }
    for (success, failure) in [
        ("relaxed", "relaxed"),
        ("acq_rel", "acquire"),
        ("seq_cst", "seq_cst"),
    ] {
        let o = [success, failure];
        races.push(race(
            "compare_exchange",
            "i32",
            &o,
            i(0),
            [&[i(0), i(1)], &[i(0), i(2)]],
        ));
        races.push(race(
            "compare_exchange",
            "bool",
            &o,
            Scalar::Bool(false),
            [
                &[Scalar::Bool(false), Scalar::Bool(true)],
                &[Scalar::Bool(false), Scalar::Bool(true)],
            ],
        ));
    }
    let mut total = 0;
    let (mut explored, mut oracle_only) = (0, 0);
    for race in &races {
        let serial = serial_outcomes(race);
        let synthesized_sc = race.threads[0][0].form.order == Some(Order::SeqCst)
            && is_fetch(race.threads[0][0].form.operation);
        let seen = if synthesized_sc {
            // CPU-MM1 exploration of a synthesized seq_cst fetch race is outside the
            // declared bound (see the next test); the serial oracle is the reference.
            oracle_only += 1;
            observe(race, &serial, iterations(40_000))
        } else {
            explored += 1;
            let allowed = allowed(race, Scope::Process);
            assert_eq!(
                allowed, serial,
                "{}: CPU-MM1 differs from the serial oracle",
                race.name
            );
            observe(race, &allowed, iterations(40_000))
        };
        total += seen.values().sum::<u64>();
    }
    println!(
        "contended RMW: {} litmus ({explored} model-explored, {oracle_only} oracle-only), {total} runtime executions",
        races.len()
    );
}

#[test]
fn model_exploration_of_a_synthesized_seq_cst_fetch_race_reports_incomplete_not_success() {
    let race = race("fetch_add", "i32", &["seq_cst"], i(0), [&[i(1)], &[i(1)]]);
    let program = Program {
        id: ProgramId(3),
        cells: vec![Cell {
            initial: i(0),
            scope: Scope::Process,
            owner: None,
        }],
        threads: race
            .threads
            .iter()
            .map(|t| t.iter().map(|s| model_operation(s).unwrap()).collect())
            .collect(),
    };
    let report = explore(&program, ModelLimits::default()).unwrap();
    assert!(
        matches!(report.completeness, Completeness::Incomplete(_)),
        "{report:?}"
    );
    assert!(
        report.outcomes.is_empty(),
        "an incomplete exploration retains no partial outcome claim"
    );
}

#[test]
fn weak_compare_exchange_adds_only_spurious_failures() {
    for (success, failure) in [
        ("relaxed", "relaxed"),
        ("acq_rel", "acquire"),
        ("seq_cst", "seq_cst"),
    ] {
        let race = race(
            "compare_exchange_weak",
            "i32",
            &[success, failure],
            i(0),
            [&[i(0), i(1)], &[i(0), i(2)]],
        );
        let allowed = allowed(&race, Scope::Process);
        let serial = serial_outcomes(&race);
        assert!(serial.is_subset(&allowed));
        for extra in allowed.difference(&serial) {
            // An extra outcome has a failed weak CAS whose observed value equals `expected`,
            // and it is a value the cell really held (never an invented value).
            let failed_equal = extra.0.iter().flatten().any(|o| matches!(o, Observation::CompareExchange { old, success: false } if *old == i(0)));
            assert!(failed_equal, "{extra:?}");
        }
        assert!(
            allowed.len() > serial.len(),
            "spurious failure must be visible in the model"
        );
        differential(&race, iterations(60_000));
    }
}

// ---- 4. Classic litmus families ------------------------------------------------

fn mp(store: &str, load: &str) -> Litmus {
    litmus(
        format!("MP store.{store} load.{load}"),
        &[i(0), i(0)],
        vec![
            vec![
                step(0, "store", "i32", &["relaxed"], &[i(42)]),
                step(1, "store", "i32", &[store], &[i(1)]),
            ],
            vec![
                step(1, "load", "i32", &[load], &[]),
                step(0, "load", "i32", &["relaxed"], &[]),
            ],
        ],
    )
}

#[test]
fn message_passing_every_store_and_load_order() {
    for store in ["relaxed", "release", "seq_cst"] {
        for load in ["relaxed", "acquire", "seq_cst"] {
            let l = mp(store, load);
            let (allowed, _) = differential(&l, iterations(200_000));
            let weak = pairs(&allowed, 1, 0, 1).contains(&(1, 0));
            let synchronizes = store != "relaxed" && load != "relaxed";
            assert_eq!(
                weak, !synchronizes,
                "{}: (flag=1, data=0) must be allowed exactly without release/acquire",
                l.name
            );
        }
    }
}

fn sb(store: &str, load: &str) -> Litmus {
    litmus(
        format!("SB store.{store} load.{load}"),
        &[i(0), i(0)],
        vec![
            vec![
                step(0, "store", "i32", &[store], &[i(1)]),
                step(1, "load", "i32", &[load], &[]),
            ],
            vec![
                step(1, "store", "i32", &[store], &[i(1)]),
                step(0, "load", "i32", &[load], &[]),
            ],
        ],
    )
}

#[test]
fn store_buffering_relaxed_acquire_release_and_seq_cst() {
    for (store, load) in [
        ("relaxed", "relaxed"),
        ("release", "acquire"),
        ("seq_cst", "relaxed"),
        ("relaxed", "seq_cst"),
        ("seq_cst", "seq_cst"),
    ] {
        let l = sb(store, load);
        let (allowed, _) = differential(&l, iterations(200_000));
        let both_zero = allowed.iter().any(|o| {
            o.0[0][1] == Observation::Value(i(0)) && o.0[1][1] == Observation::Value(i(0))
        });
        assert_eq!(
            both_zero,
            !(store == "seq_cst" && load == "seq_cst"),
            "{}",
            l.name
        );
    }
}

#[test]
fn load_buffering_coherence_and_independent_reads() {
    for (load, store) in [("relaxed", "relaxed"), ("acquire", "release")] {
        let l = litmus(
            format!("LB load.{load} store.{store}"),
            &[i(0), i(0)],
            vec![
                vec![
                    step(0, "load", "i32", &[load], &[]),
                    step(1, "store", "i32", &[store], &[i(1)]),
                ],
                vec![
                    step(1, "load", "i32", &[load], &[]),
                    step(0, "store", "i32", &[store], &[i(1)]),
                ],
            ],
        );
        let (allowed, _) = differential(&l, iterations(200_000));
        let cycle = allowed.iter().any(|o| {
            o.0[0][0] == Observation::Value(i(1)) && o.0[1][0] == Observation::Value(i(1))
        });
        assert_eq!(cycle, load == "relaxed", "{}", l.name);
    }
    // CoRR: two reads of one cell never go backwards in modification order.
    let corr = litmus(
        "CoRR",
        &[i(0)],
        vec![
            vec![
                step(0, "store", "i32", &["relaxed"], &[i(1)]),
                step(0, "store", "i32", &["relaxed"], &[i(2)]),
            ],
            vec![
                step(0, "load", "i32", &["relaxed"], &[]),
                step(0, "load", "i32", &["relaxed"], &[]),
            ],
            vec![
                step(0, "load", "i32", &["relaxed"], &[]),
                step(0, "load", "i32", &["relaxed"], &[]),
            ],
        ],
    );
    let (allowed, _) = differential(&corr, iterations(200_000));
    for thread in [1, 2] {
        let seen = pairs(&allowed, thread, 0, 1);
        assert!(
            !seen.contains(&(2, 1)) && !seen.contains(&(1, 0)) && !seen.contains(&(2, 0)),
            "{seen:?}"
        );
        assert!(seen.contains(&(0, 2)) && seen.contains(&(1, 2)));
    }
    // CoWW + read-your-writes on one thread.
    let coww = litmus(
        "CoWW/CoWR",
        &[i(0)],
        vec![
            vec![
                step(0, "store", "i32", &["relaxed"], &[i(1)]),
                step(0, "load", "i32", &["relaxed"], &[]),
            ],
            vec![step(0, "store", "i32", &["relaxed"], &[i(2)])],
        ],
    );
    let (allowed, _) = differential(&coww, iterations(100_000));
    assert!(
        allowed
            .iter()
            .all(|o| o.0[0][1] != Observation::Value(i(0))),
        "a thread never reads the initial value after its own store"
    );
}

#[test]
fn iriw_acquire_release_versus_seq_cst() {
    for (store, load) in [("release", "acquire"), ("seq_cst", "seq_cst")] {
        let l = litmus(
            format!("IRIW store.{store} load.{load}"),
            &[i(0), i(0)],
            vec![
                vec![step(0, "store", "i32", &[store], &[i(1)])],
                vec![step(1, "store", "i32", &[store], &[i(1)])],
                vec![
                    step(0, "load", "i32", &[load], &[]),
                    step(1, "load", "i32", &[load], &[]),
                ],
                vec![
                    step(1, "load", "i32", &[load], &[]),
                    step(0, "load", "i32", &[load], &[]),
                ],
            ],
        );
        let (allowed, _) = differential(&l, iterations(200_000));
        let split = allowed.iter().any(|o| {
            o.0[2] == [Observation::Value(i(1)), Observation::Value(i(0))]
                && o.0[3] == [Observation::Value(i(1)), Observation::Value(i(0))]
        });
        assert_eq!(split, store == "release", "{}", l.name);
    }
}

#[test]
fn release_sequences_through_rmw_and_failed_compare_exchange() {
    for rmw in ["relaxed", "acq_rel"] {
        let l = litmus(
            format!("release sequence through fetch_add.{rmw}"),
            &[i(0), i(0)],
            vec![
                vec![
                    step(0, "store", "i32", &["relaxed"], &[i(42)]),
                    step(1, "store", "i32", &["release"], &[i(1)]),
                ],
                vec![step(1, "fetch_add", "i32", &[rmw], &[i(1)])],
                vec![
                    step(1, "load", "i32", &["acquire"], &[]),
                    step(0, "load", "i32", &["relaxed"], &[]),
                ],
            ],
        );
        let (allowed, _) = differential(&l, iterations(200_000));
        // Reading the RMW's value 2 acquires the head release store's payload.
        assert!(
            allowed
                .iter()
                .all(|o| o.0[2][0] != Observation::Value(i(2))
                    || o.0[2][1] == Observation::Value(i(42))),
            "{}",
            l.name
        );
    }
    // A failed CAS with acquire failure order synchronizes with the release store it read.
    for failure in ["relaxed", "acquire"] {
        let success = if failure == "relaxed" {
            "relaxed"
        } else {
            "acquire"
        };
        let l = litmus(
            format!("failed CAS failure.{failure}"),
            &[i(0), i(0)],
            vec![
                vec![
                    step(0, "store", "i32", &["relaxed"], &[i(42)]),
                    step(1, "store", "i32", &["release"], &[i(1)]),
                ],
                vec![
                    step(
                        1,
                        "compare_exchange",
                        "i32",
                        &[success, failure],
                        &[i(0), i(5)],
                    ),
                    step(0, "load", "i32", &["relaxed"], &[]),
                ],
            ],
        );
        let (allowed, _) = differential(&l, iterations(200_000));
        let stale = allowed.iter().any(|o| {
            matches!(&o.0[1][0], Observation::CompareExchange { old, success: false } if *old == i(1))
                && o.0[1][1] == Observation::Value(i(0))
        });
        assert_eq!(stale, failure == "relaxed", "{}", l.name);
    }
}

#[test]
fn three_cell_mixed_scalar_and_traps_after_effects() {
    // A trap stops its thread but keeps earlier effects; the other thread sees them.
    let l = litmus(
        "store then trap then skipped",
        &[i(0), Scalar::I64(8)],
        vec![
            vec![
                step(0, "store", "i32", &["seq_cst"], &[i(9)]),
                step(1, "fetch_div", "i64", &["seq_cst"], &[Scalar::I64(0)]),
                step(0, "store", "i32", &["seq_cst"], &[i(10)]),
            ],
            vec![step(0, "load", "i32", &["seq_cst"], &[])],
        ],
    );
    let (allowed, _) = differential(&l, iterations(100_000));
    assert!(allowed.iter().all(|o| o.0[0][1]
        == Observation::Trap(ArithmeticError::DivisionByZero)
        && o.0[0][2] == Observation::NotExecuted));
    assert!(
        allowed
            .iter()
            .all(|o| matches!(o.0[1][0], Observation::Value(Scalar::I32(0 | 9))))
    );
}

// ---- 5. The comparison itself is not vacuous ----------------------------------

#[test]
fn a_forbidden_outcome_is_detected_by_the_comparison() {
    let l = mp("release", "acquire");
    let allowed = allowed(&l, Scope::Process);
    let forbidden = Outcome(vec![
        vec![Observation::Stored, Observation::Stored],
        vec![Observation::Value(i(1)), Observation::Value(i(0))],
    ]);
    assert!(!allowed.contains(&forbidden));
    let seen = BTreeMap::from([(forbidden.clone(), 1u64)]);
    assert_eq!(violations(&allowed, &seen), vec![forbidden]);
    // The relaxed version allows the same outcome, so the order really matters to the oracle.
    assert!(allowed_contains_weak(&mp("relaxed", "relaxed")));
    assert!(!allowed_contains_weak(&mp("release", "seq_cst")));
}

fn allowed_contains_weak(l: &Litmus) -> bool {
    pairs(&allowed(l, Scope::Process), 1, 0, 1).contains(&(1, 0))
}

#[test]
fn a_non_atomic_fetch_add_mutant_is_caught_by_the_race_litmus() {
    let race = race("fetch_add", "i32", &["acq_rel"], i(0), [&[i(1)], &[i(1)]]);
    let allowed = allowed(&race, Scope::Process);
    assert_eq!(allowed.len(), 2, "serial add outcomes (0,1) and (1,0)");
    let genuine = stress(&race, 4000, 7, false);
    assert!(violations(&allowed, &genuine).is_empty());
    let mutant = stress(&race, 4000, 7, true);
    let lost = violations(&allowed, &mutant);
    assert!(
        !lost.is_empty(),
        "load/yield/store mutant never lost an update: the differential cannot catch a broken RMW"
    );
    println!("mutant lost-update outcomes detected: {}", lost.len());
}
