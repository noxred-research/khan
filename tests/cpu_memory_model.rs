//! Independent finite semantic oracles, not hardware observation claims.
//! An allowed outcome missing from hardware samples is not model-forbidden.
use khan::cpu_atomic_contract::{Order, Scope};
use khan::cpu_memory_model::*;
use std::collections::BTreeSet;

fn cell(value: i32) -> Cell {
    Cell {
        initial: Scalar::I32(value),
        scope: Scope::Process,
        owner: None,
    }
}
fn op(cell: usize, order: Order, action: Action) -> Operation {
    Operation {
        cell: CellId(cell),
        scope: Scope::Process,
        order,
        condition: None,
        action,
    }
}
fn load(cell: usize, order: Order) -> Operation {
    op(cell, order, Action::Load)
}
fn store(cell: usize, value: i32, order: Order) -> Operation {
    op(
        cell,
        order,
        Action::Store(Operand::Constant(Scalar::I32(value))),
    )
}
fn program(cells: Vec<Cell>, threads: Vec<Vec<Operation>>) -> Program {
    Program {
        id: ProgramId(73),
        cells,
        threads,
    }
}
fn oid(thread: usize, index: usize) -> OpId {
    OpId {
        thread: ThreadId(thread),
        index,
    }
}
fn eid(thread: usize, index: usize, step: usize) -> EventId {
    EventId {
        op: oid(thread, index),
        step,
    }
}
fn write(thread: usize, index: usize, step: usize) -> WriteId {
    WriteId::Event(eid(thread, index, step))
}
fn event(
    thread: usize,
    index: usize,
    step: usize,
    role: EventRole,
    reads_from: Option<WriteId>,
) -> EventChoice {
    EventChoice {
        id: eid(thread, index, step),
        role,
        reads_from,
    }
}
fn run(program: &Program) -> Exploration {
    let report = explore(program, Limits::default()).unwrap();
    assert_eq!(report.completeness, Completeness::Complete, "{report:?}");
    report
}
fn value(outcome: &Outcome, thread: usize, index: usize) -> i32 {
    match outcome.0[thread][index] {
        Observation::Value(Scalar::I32(value)) => value,
        ref other => panic!("expected i32 observation, got {other:?}"),
    }
}
fn cas_value(outcome: &Outcome, thread: usize, index: usize) -> (i32, bool) {
    match outcome.0[thread][index] {
        Observation::CompareExchange {
            old: Scalar::I32(value),
            success,
        } => (value, success),
        ref other => panic!("expected CAS observation, got {other:?}"),
    }
}
fn pair_outcomes(report: &Exploration, thread: usize, a: usize, b: usize) -> BTreeSet<(i32, i32)> {
    report
        .outcomes
        .keys()
        .map(|outcome| (value(outcome, thread, a), value(outcome, thread, b)))
        .collect()
}
fn mp(release: Order, acquire: Order) -> Program {
    program(
        vec![cell(0), cell(0)],
        vec![
            vec![store(0, 42, Order::Relaxed), store(1, 1, release)],
            vec![load(1, acquire), load(0, Order::Relaxed)],
        ],
    )
}
fn cas(
    cell: usize,
    expected: i32,
    desired: i32,
    order: Order,
    failure: Order,
    weak: bool,
) -> Operation {
    op(
        cell,
        order,
        Action::CompareExchange {
            expected: Operand::Constant(Scalar::I32(expected)),
            desired: Operand::Constant(Scalar::I32(desired)),
            failure,
            weak,
        },
    )
}

#[test]
fn message_passing_exact_allowed_sets() {
    let ra = run(&mp(Order::Release, Order::Acquire));
    assert_eq!(
        pair_outcomes(&ra, 1, 0, 1),
        BTreeSet::from([(0, 0), (0, 42), (1, 42)])
    );
    let relaxed = run(&mp(Order::Relaxed, Order::Relaxed));
    assert_eq!(
        pair_outcomes(&relaxed, 1, 0, 1),
        BTreeSet::from([(0, 0), (0, 42), (1, 0), (1, 42)])
    );
}

#[test]
fn store_buffering_relaxed_ra_and_sc_exact_allowed_sets() {
    for (store_order, load_order, expected) in [
        (
            Order::Relaxed,
            Order::Relaxed,
            BTreeSet::from([(0, 0), (0, 1), (1, 0), (1, 1)]),
        ),
        (
            Order::Release,
            Order::Acquire,
            BTreeSet::from([(0, 0), (0, 1), (1, 0), (1, 1)]),
        ),
        (
            Order::SeqCst,
            Order::SeqCst,
            BTreeSet::from([(0, 1), (1, 0), (1, 1)]),
        ),
    ] {
        let input = program(
            vec![cell(0), cell(0)],
            vec![
                vec![store(0, 1, store_order), load(1, load_order)],
                vec![store(1, 1, store_order), load(0, load_order)],
            ],
        );
        let report = run(&input);
        let actual: BTreeSet<_> = report
            .outcomes
            .keys()
            .map(|o| (value(o, 0, 1), value(o, 1, 1)))
            .collect();
        assert_eq!(actual, expected);
    }
}

#[test]
fn release_sequence_rmw_and_plain_store_exact_allowed_sets() {
    let reader = vec![load(1, Order::Acquire), load(0, Order::Relaxed)];
    let writer = vec![store(0, 42, Order::Relaxed), store(1, 1, Order::Release)];
    let input = program(
        vec![cell(0), cell(0)],
        vec![
            writer.clone(),
            vec![op(
                1,
                Order::Relaxed,
                Action::Fetch {
                    op: FetchOp::Add,
                    argument: Some(Operand::Constant(Scalar::I32(1))),
                },
            )],
            reader.clone(),
        ],
    );
    let report = run(&input);
    let actual: BTreeSet<_> = report
        .outcomes
        .keys()
        .map(|o| (value(o, 1, 0), value(o, 2, 0), value(o, 2, 1)))
        .collect();
    // old=0 makes an independent RMW write of 1 before the release store.
    // old=1 produces 2 inside the release sequence, publishing D=42.
    assert_eq!(
        actual,
        BTreeSet::from([
            (0, 0, 0),
            (0, 0, 42),
            (0, 1, 0),
            (0, 1, 42),
            (1, 0, 0),
            (1, 0, 42),
            (1, 1, 42),
            (1, 2, 42),
        ])
    );
    let plain = run(&program(
        vec![cell(0), cell(0)],
        vec![writer, vec![store(1, 2, Order::Relaxed)], reader],
    ));
    assert_eq!(
        pair_outcomes(&plain, 2, 0, 1),
        BTreeSet::from([(0, 0), (0, 42), (1, 42), (2, 0), (2, 42)])
    );
}

#[test]
fn failed_cas_acquire_and_relaxed_exact_allowed_sets() {
    for (failure, expected) in [
        (
            Order::Acquire,
            BTreeSet::from([(0, true, 0), (0, true, 42), (1, false, 42)]),
        ),
        (
            Order::Relaxed,
            BTreeSet::from([(0, true, 0), (0, true, 42), (1, false, 0), (1, false, 42)]),
        ),
    ] {
        let input = program(
            vec![cell(0), cell(0)],
            vec![
                vec![store(0, 42, Order::Relaxed), store(1, 1, Order::Release)],
                vec![
                    cas(1, 0, 2, Order::AcqRel, failure, false),
                    load(0, Order::Relaxed),
                ],
            ],
        );
        let report = run(&input);
        let actual: BTreeSet<_> = report
            .outcomes
            .keys()
            .map(|o| {
                let (old, success) = cas_value(o, 1, 0);
                (old, success, value(o, 1, 1))
            })
            .collect();
        assert_eq!(actual, expected);
    }
}

#[test]
fn strong_and_weak_cas_spurious_cases_exact_allowed_sets() {
    for (weak, expected) in [
        (false, BTreeSet::from([(0, true, 1)])),
        (true, BTreeSet::from([(0, true, 1), (0, false, 0)])),
    ] {
        let input = program(
            vec![cell(0)],
            vec![vec![
                cas(0, 0, 1, Order::Relaxed, Order::Relaxed, weak),
                load(0, Order::Relaxed),
            ]],
        );
        let report = run(&input);
        let actual: BTreeSet<_> = report
            .outcomes
            .keys()
            .map(|o| {
                let (old, success) = cas_value(o, 0, 0);
                (old, success, value(o, 0, 1))
            })
            .collect();
        assert_eq!(actual, expected);
    }
}

#[test]
fn successful_cas_is_release_sequence_rmw_exact_allowed_set() {
    let input = program(
        vec![cell(0), cell(0)],
        vec![
            vec![store(0, 42, Order::Relaxed), store(1, 1, Order::Release)],
            vec![cas(1, 1, 2, Order::Relaxed, Order::Relaxed, false)],
            vec![load(1, Order::Acquire), load(0, Order::Relaxed)],
        ],
    );
    let report = run(&input);
    let actual: BTreeSet<_> = report
        .outcomes
        .keys()
        .map(|o| {
            let (old, success) = cas_value(o, 1, 0);
            (old, success, value(o, 2, 0), value(o, 2, 1))
        })
        .collect();
    assert_eq!(
        actual,
        BTreeSet::from([
            (0, false, 0, 0),
            (0, false, 0, 42),
            (0, false, 1, 42),
            (1, true, 0, 0),
            (1, true, 0, 42),
            (1, true, 1, 42),
            (1, true, 2, 42),
        ])
    );
}

#[test]
fn sc_iriw_uses_one_process_order_exact_allowed_set() {
    let input = program(
        vec![cell(0), cell(0)],
        vec![
            vec![store(0, 1, Order::SeqCst)],
            vec![store(1, 1, Order::SeqCst)],
            vec![load(0, Order::SeqCst), load(1, Order::SeqCst)],
            vec![load(1, Order::SeqCst), load(0, Order::SeqCst)],
        ],
    );
    let report = run(&input);
    let actual: BTreeSet<_> = report
        .outcomes
        .keys()
        .map(|o| {
            (
                value(o, 2, 0),
                value(o, 2, 1),
                value(o, 3, 0),
                value(o, 3, 1),
            )
        })
        .collect();
    assert_eq!(
        actual,
        BTreeSet::from([
            (0, 0, 0, 0),
            (0, 0, 0, 1),
            (0, 0, 1, 0),
            (0, 0, 1, 1),
            (0, 1, 0, 0),
            (0, 1, 0, 1),
            (0, 1, 1, 0),
            (0, 1, 1, 1),
            (1, 0, 0, 0),
            (1, 0, 0, 1),
            (1, 0, 1, 1),
            (1, 1, 0, 0),
            (1, 1, 0, 1),
            (1, 1, 1, 0),
            (1, 1, 1, 1),
        ])
    );
}

fn candidate(input: &Program, events: Vec<EventChoice>, orders: Vec<Vec<WriteId>>) -> Candidate {
    Candidate {
        program: input.id,
        events,
        modification_order: orders,
        sequentially_consistent: vec![],
    }
}
fn rejects(input: &Program, candidate: &Candidate, reason: &'static str) {
    assert_eq!(
        check(input, candidate, Limits::default()),
        Err(ModelError::Forbidden(reason))
    );
}

#[test]
fn all_four_coherence_constraints_reject_real_counterexamples() {
    let ww = program(
        vec![cell(0)],
        vec![vec![
            store(0, 1, Order::Relaxed),
            store(0, 2, Order::Relaxed),
        ]],
    );
    let c = candidate(
        &ww,
        vec![
            event(0, 0, 0, EventRole::Store, None),
            event(0, 1, 0, EventRole::Store, None),
        ],
        vec![vec![
            WriteId::Init(CellId(0)),
            write(0, 1, 0),
            write(0, 0, 0),
        ]],
    );
    rejects(&ww, &c, "write-write coherence");
    let wr = program(
        vec![cell(0)],
        vec![vec![store(0, 1, Order::Relaxed), load(0, Order::Relaxed)]],
    );
    let c = candidate(
        &wr,
        vec![
            event(0, 0, 0, EventRole::Store, None),
            event(0, 1, 0, EventRole::Load, Some(WriteId::Init(CellId(0)))),
        ],
        vec![vec![WriteId::Init(CellId(0)), write(0, 0, 0)]],
    );
    rejects(&wr, &c, "write-read coherence");
    let rw = program(
        vec![cell(0)],
        vec![vec![load(0, Order::Relaxed), store(0, 1, Order::Relaxed)]],
    );
    let c = candidate(
        &rw,
        vec![
            event(0, 0, 0, EventRole::Load, Some(write(0, 1, 0))),
            event(0, 1, 0, EventRole::Store, None),
        ],
        vec![vec![WriteId::Init(CellId(0)), write(0, 1, 0)]],
    );
    rejects(&rw, &c, "read-write coherence");
    let rr = program(
        vec![cell(0)],
        vec![
            vec![load(0, Order::Relaxed), load(0, Order::Relaxed)],
            vec![store(0, 1, Order::Relaxed)],
        ],
    );
    let c = candidate(
        &rr,
        vec![
            event(0, 0, 0, EventRole::Load, Some(write(1, 0, 0))),
            event(0, 1, 0, EventRole::Load, Some(WriteId::Init(CellId(0)))),
            event(1, 0, 0, EventRole::Store, None),
        ],
        vec![vec![WriteId::Init(CellId(0)), write(1, 0, 0)]],
    );
    rejects(&rr, &c, "read-read coherence");
}

#[test]
fn actual_data_and_control_dependencies_forbid_thin_air() {
    for control in [false, true] {
        let dependent = |thread, target| {
            let mut write_op = if control {
                store(target, 1, Order::Relaxed)
            } else {
                op(
                    target,
                    Order::Relaxed,
                    Action::Store(Operand::Read(oid(thread, 0))),
                )
            };
            if control {
                write_op.condition = Some(Condition {
                    source: oid(thread, 0),
                    equals: Scalar::I32(1),
                });
            }
            write_op
        };
        let input = program(
            vec![cell(0), cell(0)],
            vec![
                vec![load(0, Order::Relaxed), dependent(0, 1)],
                vec![load(1, Order::Relaxed), dependent(1, 0)],
            ],
        );
        let c = candidate(
            &input,
            vec![
                event(0, 0, 0, EventRole::Load, Some(write(1, 1, 0))),
                event(0, 1, 0, EventRole::Store, None),
                event(1, 0, 0, EventRole::Load, Some(write(0, 1, 0))),
                event(1, 1, 0, EventRole::Store, None),
            ],
            vec![
                vec![WriteId::Init(CellId(0)), write(1, 1, 0)],
                vec![WriteId::Init(CellId(1)), write(0, 1, 0)],
            ],
        );
        rejects(&input, &c, "rooted no-thin-air dependency cycle");
        let report = run(&input);
        let values: BTreeSet<_> = report
            .outcomes
            .keys()
            .map(|o| (value(o, 0, 0), value(o, 1, 0)))
            .collect();
        assert_eq!(values, BTreeSet::from([(0, 0)]));
    }
    // Independent constants are roots: LB=1,1 is allowed, not a dependency cycle.
    let independent = program(
        vec![cell(0), cell(0)],
        vec![
            vec![load(0, Order::Relaxed), store(1, 1, Order::Relaxed)],
            vec![load(1, Order::Relaxed), store(0, 1, Order::Relaxed)],
        ],
    );
    let report = run(&independent);
    let actual: BTreeSet<_> = report
        .outcomes
        .keys()
        .map(|o| (value(o, 0, 0), value(o, 1, 0)))
        .collect();
    assert_eq!(actual, BTreeSet::from([(0, 0), (0, 1), (1, 0), (1, 1)]));
}

#[test]
fn malformed_identities_indices_types_and_fabricated_read_sources_reject() {
    let input = program(vec![cell(0)], vec![vec![load(0, Order::Relaxed)]]);
    let good = candidate(
        &input,
        vec![event(
            0,
            0,
            0,
            EventRole::Load,
            Some(WriteId::Init(CellId(0))),
        )],
        vec![vec![WriteId::Init(CellId(0))]],
    );
    assert!(check(&input, &good, Limits::default()).is_ok());
    let mut bad = good.clone();
    bad.program = ProgramId(74);
    assert!(matches!(
        check(&input, &bad, Limits::default()),
        Err(ModelError::MalformedCandidate(_))
    ));
    let mut bad = good.clone();
    bad.events[0].id.op.index = usize::MAX;
    assert!(matches!(
        check(&input, &bad, Limits::default()),
        Err(ModelError::MalformedCandidate(_))
    ));
    let mut bad = good.clone();
    bad.events.push(bad.events[0]);
    assert!(matches!(
        check(&input, &bad, Limits::default()),
        Err(ModelError::MalformedCandidate(_))
    ));
    let mut bad = good.clone();
    bad.events[0].reads_from = Some(write(0, 999, 0));
    assert!(matches!(
        check(&input, &bad, Limits::default()),
        Err(ModelError::MalformedCandidate(_))
    ));
    let mut bad = good.clone();
    bad.events[0].reads_from = Some(WriteId::Init(CellId(999)));
    assert!(matches!(
        check(&input, &bad, Limits::default()),
        Err(ModelError::MalformedCandidate(_))
    ));
    let mut bad = good.clone();
    bad.modification_order[0].push(WriteId::Init(CellId(0)));
    assert!(matches!(
        check(&input, &bad, Limits::default()),
        Err(ModelError::MalformedCandidate(_))
    ));
    let mut bad_program = input.clone();
    bad_program.threads[0][0].cell = CellId(999);
    assert!(matches!(
        explore(&bad_program, Limits::default()),
        Err(ModelError::InvalidProgram(_))
    ));
    bad_program = input.clone();
    bad_program.threads[0][0].action = Action::Store(Operand::Constant(Scalar::Bool(true)));
    assert!(matches!(
        explore(&bad_program, Limits::default()),
        Err(ModelError::InvalidProgram(_))
    ));
    bad_program = input.clone();
    bad_program.threads[0][0].action = Action::Store(Operand::Read(oid(1, 0)));
    assert!(matches!(
        explore(&bad_program, Limits::default()),
        Err(ModelError::InvalidProgram(_))
    ));
    // No candidate value input can fabricate 17: the only live write is init=0.
    assert_eq!(
        run(&input)
            .outcomes
            .keys()
            .map(|o| value(o, 0, 0))
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([0])
    );
}

#[test]
fn rmw_predecessor_and_cas_outcome_are_checked_not_trusted() {
    let input = program(
        vec![cell(0)],
        vec![
            vec![store(0, 1, Order::Relaxed)],
            vec![cas(0, 0, 2, Order::Relaxed, Order::Relaxed, false)],
        ],
    );
    let c = candidate(
        &input,
        vec![
            event(0, 0, 0, EventRole::Store, None),
            event(1, 0, 0, EventRole::Rmw, Some(WriteId::Init(CellId(0)))),
        ],
        vec![vec![
            WriteId::Init(CellId(0)),
            write(0, 0, 0),
            write(1, 0, 0),
        ]],
    );
    rejects(
        &input,
        &c,
        "RMW must read immediate modification-order predecessor",
    );
    let mut wrong = c.clone();
    wrong.events[1].reads_from = Some(write(0, 0, 0));
    rejects(
        &input,
        &wrong,
        "CAS success/failure does not match observed expected value",
    );
    let no_writer = program(
        vec![cell(0)],
        vec![vec![cas(0, 0, 1, Order::Relaxed, Order::Relaxed, false)]],
    );
    let c = candidate(
        &no_writer,
        vec![event(
            0,
            0,
            0,
            EventRole::CasFailure,
            Some(WriteId::Init(CellId(0))),
        )],
        vec![vec![WriteId::Init(CellId(0))]],
    );
    rejects(
        &no_writer,
        &c,
        "CAS success/failure does not match observed expected value",
    );
}

#[test]
fn failed_cas_neither_breaks_nor_extends_release_sequence() {
    // T1 has a failed relaxed observation between the release and its own RMW.
    // The failure is not present in MO, and the following exchange still extends.
    let input = program(
        vec![cell(0), cell(0)],
        vec![
            vec![store(0, 42, Order::Relaxed), store(1, 1, Order::Release)],
            vec![
                cas(1, 99, 8, Order::Relaxed, Order::Relaxed, false),
                op(
                    1,
                    Order::Relaxed,
                    Action::Exchange(Operand::Constant(Scalar::I32(2))),
                ),
            ],
            vec![load(1, Order::Acquire), load(0, Order::Relaxed)],
        ],
    );
    let c = candidate(
        &input,
        vec![
            event(0, 0, 0, EventRole::Store, None),
            event(0, 1, 0, EventRole::Store, None),
            event(1, 0, 0, EventRole::CasFailure, Some(write(0, 1, 0))),
            event(1, 1, 0, EventRole::Rmw, Some(write(0, 1, 0))),
            event(2, 0, 0, EventRole::Load, Some(write(1, 1, 0))),
            event(2, 1, 0, EventRole::Load, Some(write(0, 0, 0))),
        ],
        vec![
            vec![WriteId::Init(CellId(0)), write(0, 0, 0)],
            vec![WriteId::Init(CellId(1)), write(0, 1, 0), write(1, 1, 0)],
        ],
    );
    assert!(check(&input, &c, Limits::default()).is_ok());
    let mut stale = c.clone();
    stale.events[5].reads_from = Some(WriteId::Init(CellId(0)));
    rejects(&input, &stale, "write-read coherence");
    let mut forged = c.clone();
    forged.modification_order[1].insert(2, write(1, 0, 0));
    assert!(matches!(
        check(&input, &forged, Limits::default()),
        Err(ModelError::MalformedCandidate(_))
    ));
}

#[test]
fn same_thread_plain_store_breaks_modern_release_sequence() {
    let input = program(
        vec![cell(0), cell(0)],
        vec![
            vec![
                store(0, 42, Order::Relaxed),
                store(1, 1, Order::Release),
                store(1, 2, Order::Relaxed),
            ],
            vec![load(1, Order::Acquire), load(0, Order::Relaxed)],
        ],
    );
    assert_eq!(
        pair_outcomes(&run(&input), 1, 0, 1),
        BTreeSet::from([(0, 0), (0, 42), (1, 42), (2, 0), (2, 42)])
    );
}

#[test]
fn release_and_acquire_rmw_halves_have_distinct_effects() {
    for (rmw_order, expected) in [
        (Order::Release, BTreeSet::from([(1, 0), (1, 42)])),
        (Order::Acquire, BTreeSet::from([(1, 42)])),
    ] {
        let input = program(
            vec![cell(0), cell(0)],
            vec![
                vec![store(0, 42, Order::Relaxed), store(1, 1, Order::Release)],
                vec![
                    op(
                        1,
                        rmw_order,
                        Action::Exchange(Operand::Constant(Scalar::I32(2))),
                    ),
                    load(0, Order::Relaxed),
                ],
            ],
        );
        let actual: BTreeSet<_> = run(&input)
            .outcomes
            .keys()
            .filter(|o| value(o, 1, 0) == 1)
            .map(|o| (value(o, 1, 0), value(o, 1, 1)))
            .collect();
        assert_eq!(actual, expected);
    }
    for (rmw_order, expected) in [
        (Order::Release, BTreeSet::from([(2, 42)])),
        (Order::Acquire, BTreeSet::from([(2, 0), (2, 42)])),
    ] {
        let input = program(
            vec![cell(0), cell(0)],
            vec![
                vec![
                    store(0, 42, Order::Relaxed),
                    op(
                        1,
                        rmw_order,
                        Action::Exchange(Operand::Constant(Scalar::I32(2))),
                    ),
                ],
                vec![load(1, Order::Acquire), load(0, Order::Relaxed)],
            ],
        );
        let actual: BTreeSet<_> = run(&input)
            .outcomes
            .keys()
            .filter(|o| value(o, 1, 0) == 2)
            .map(|o| (value(o, 1, 0), value(o, 1, 1)))
            .collect();
        assert_eq!(actual, expected);
    }
}

fn single_fetch(initial: Scalar, fetch: FetchOp, argument: Option<Scalar>) -> Program {
    let mut input = program(
        vec![Cell {
            initial,
            scope: Scope::Process,
            owner: None,
        }],
        vec![vec![
            op(
                0,
                Order::Relaxed,
                Action::Fetch {
                    op: fetch,
                    argument: argument.map(Operand::Constant),
                },
            ),
            load(0, Order::Relaxed),
        ]],
    );
    input.threads[0][1].order = Order::Relaxed;
    input
}
#[test]
fn all_scalar_fetch_operations_have_independent_expected_values() {
    let i32_cases = [
        (i32::MAX, FetchOp::Add, Some(1), i32::MIN),
        (i32::MIN, FetchOp::Sub, Some(1), i32::MAX),
        (i32::MAX, FetchOp::Mul, Some(2), -2),
        (-7, FetchOp::Div, Some(3), -2),
        (-7, FetchOp::Rem, Some(3), -1),
        (6, FetchOp::And, Some(3), 2),
        (4, FetchOp::Or, Some(3), 7),
        (6, FetchOp::Xor, Some(3), 5),
        (0, FetchOp::Not, None, -1),
        (i32::MIN, FetchOp::Neg, None, i32::MIN),
        (1, FetchOp::Shl, Some(31), i32::MIN),
        (-8, FetchOp::Shr, Some(2), -2),
    ];
    for (initial, fetch, argument, expected) in i32_cases {
        let report = run(&single_fetch(
            Scalar::I32(initial),
            fetch,
            argument.map(Scalar::I32),
        ));
        assert_eq!(report.outcomes.len(), 1);
        let outcome = report.outcomes.keys().next().unwrap();
        assert_eq!(
            outcome.0[0],
            vec![
                Observation::Value(Scalar::I32(initial)),
                Observation::Value(Scalar::I32(expected))
            ]
        );
    }
    let i64_cases = [
        (i64::MAX, FetchOp::Add, Some(1), i64::MIN),
        (i64::MIN, FetchOp::Sub, Some(1), i64::MAX),
        (i64::MAX, FetchOp::Mul, Some(2), -2),
        (-7, FetchOp::Div, Some(3), -2),
        (-7, FetchOp::Rem, Some(3), -1),
        (6, FetchOp::And, Some(3), 2),
        (4, FetchOp::Or, Some(3), 7),
        (6, FetchOp::Xor, Some(3), 5),
        (0, FetchOp::Not, None, -1),
        (i64::MIN, FetchOp::Neg, None, i64::MIN),
        (1, FetchOp::Shl, Some(63), i64::MIN),
        (-8, FetchOp::Shr, Some(2), -2),
    ];
    for (initial, fetch, argument, expected) in i64_cases {
        let report = run(&single_fetch(
            Scalar::I64(initial),
            fetch,
            argument.map(Scalar::I64),
        ));
        let outcome = report.outcomes.keys().next().unwrap();
        assert_eq!(report.outcomes.len(), 1);
        assert_eq!(
            outcome.0[0],
            vec![
                Observation::Value(Scalar::I64(initial)),
                Observation::Value(Scalar::I64(expected))
            ]
        );
    }
    for (initial, fetch, argument, expected) in [
        (true, FetchOp::And, Some(false), false),
        (false, FetchOp::Or, Some(true), true),
        (true, FetchOp::Xor, Some(true), false),
        (true, FetchOp::Not, None, false),
    ] {
        let report = run(&single_fetch(
            Scalar::Bool(initial),
            fetch,
            argument.map(Scalar::Bool),
        ));
        let outcome = report.outcomes.keys().next().unwrap();
        assert_eq!(report.outcomes.len(), 1);
        assert_eq!(
            outcome.0[0],
            vec![
                Observation::Value(Scalar::Bool(initial)),
                Observation::Value(Scalar::Bool(expected))
            ]
        );
    }
}

#[test]
fn terminal_arithmetic_uses_real_latest_observation_and_keeps_prior_effects() {
    for (fetch, argument, error, event_count) in [
        (FetchOp::Div, 0, ArithmeticError::DivisionByZero, 0),
        (FetchOp::Rem, 0, ArithmeticError::DivisionByZero, 0),
        (FetchOp::Shl, -1, ArithmeticError::ShiftOutOfRange, 0),
        (FetchOp::Shr, 32, ArithmeticError::ShiftOutOfRange, 0),
        (FetchOp::Div, -1, ArithmeticError::DivisionOverflow, 1),
        (FetchOp::Rem, -1, ArithmeticError::DivisionOverflow, 1),
    ] {
        let input = single_fetch(Scalar::I32(i32::MIN), fetch, Some(Scalar::I32(argument)));
        let report = run(&input);
        assert_eq!(report.outcomes.len(), 1);
        let (outcome, witness) = report.outcomes.iter().next().unwrap();
        assert_eq!(
            outcome.0[0],
            vec![Observation::Trap(error), Observation::NotExecuted]
        );
        assert_eq!(witness.events.len(), event_count);
        assert_eq!(
            witness.modification_order[0],
            vec![WriteId::Init(CellId(0))]
        );
    }
    let input = program(
        vec![cell(7)],
        vec![
            vec![op(
                0,
                Order::Acquire,
                Action::Fetch {
                    op: FetchOp::Div,
                    argument: Some(Operand::Constant(Scalar::I32(-1))),
                },
            )],
            vec![store(0, i32::MIN, Order::Release)],
        ],
    );
    let trap = candidate(
        &input,
        vec![
            event(
                0,
                0,
                0,
                EventRole::FetchInitial,
                Some(WriteId::Init(CellId(0))),
            ),
            event(0, 0, 1, EventRole::FetchFailure, Some(write(1, 0, 0))),
            event(1, 0, 0, EventRole::Store, None),
        ],
        vec![vec![WriteId::Init(CellId(0)), write(1, 0, 0)]],
    );
    assert_eq!(
        check(&input, &trap, Limits::default()).unwrap().0[0][0],
        Observation::Trap(ArithmeticError::DivisionOverflow)
    );
    let mut stale = trap.clone();
    stale.events[0].reads_from = Some(write(1, 0, 0));
    stale.events[1].reads_from = Some(WriteId::Init(CellId(0)));
    rejects(
        &input,
        &stale,
        "arithmetic trap must stop at most recent observation",
    );
    let report = run(&input);
    assert_eq!(
        report
            .outcomes
            .keys()
            .map(|o| o.0[0][0].clone())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            Observation::Value(Scalar::I32(7)),
            Observation::Trap(ArithmeticError::DivisionOverflow)
        ])
    );
}

#[test]
fn terminal_acquire_and_sc_observations_publish_without_modifying() {
    for order in [Order::Acquire, Order::SeqCst] {
        let input = program(
            vec![cell(0), cell(7)],
            vec![
                vec![
                    store(0, 42, Order::Relaxed),
                    store(1, i32::MIN, Order::Release),
                ],
                vec![op(
                    1,
                    order,
                    Action::Fetch {
                        op: FetchOp::Div,
                        argument: Some(Operand::Constant(Scalar::I32(-1))),
                    },
                )],
            ],
        );
        let mut c = candidate(
            &input,
            vec![
                event(0, 0, 0, EventRole::Store, None),
                event(0, 1, 0, EventRole::Store, None),
                event(1, 0, 0, EventRole::FetchInitial, Some(write(0, 1, 0))),
            ],
            vec![
                vec![WriteId::Init(CellId(0)), write(0, 0, 0)],
                vec![WriteId::Init(CellId(1)), write(0, 1, 0)],
            ],
        );
        if order == Order::SeqCst {
            c.sequentially_consistent.push(eid(1, 0, 0));
        }
        assert_eq!(
            check(&input, &c, Limits::default()).unwrap().0[1][0],
            Observation::Trap(ArithmeticError::DivisionOverflow)
        );
        assert_eq!(c.modification_order[1].len(), 2);
    }
}

#[test]
fn order_scope_and_unsupported_combinations_are_explicit() {
    let orders = [
        Order::Relaxed,
        Order::Acquire,
        Order::Release,
        Order::AcqRel,
        Order::SeqCst,
    ];
    for order in orders {
        let input = program(vec![cell(0)], vec![vec![load(0, order)]]);
        assert_eq!(
            explore(&input, Limits::default()).is_ok(),
            matches!(order, Order::Relaxed | Order::Acquire | Order::SeqCst)
        );
        let input = program(vec![cell(0)], vec![vec![store(0, 1, order)]]);
        assert_eq!(
            explore(&input, Limits::default()).is_ok(),
            matches!(order, Order::Relaxed | Order::Release | Order::SeqCst)
        );
        for failure in orders {
            let legal = match order {
                Order::Relaxed | Order::Release => failure == Order::Relaxed,
                Order::Acquire | Order::AcqRel => {
                    matches!(failure, Order::Relaxed | Order::Acquire)
                }
                Order::SeqCst => matches!(failure, Order::Relaxed | Order::Acquire | Order::SeqCst),
            };
            let input = program(
                vec![cell(0)],
                vec![vec![cas(0, 0, 1, order, failure, false)]],
            );
            assert_eq!(explore(&input, Limits::default()).is_ok(), legal);
        }
        let mut confined = program(
            vec![cell(0)],
            vec![vec![load(
                0,
                if order.permits_load() {
                    order
                } else {
                    Order::Relaxed
                },
            )]],
        );
        confined.cells[0].scope = Scope::Thread;
        confined.cells[0].owner = Some(ThreadId(0));
        confined.threads[0][0].scope = Scope::Thread;
        let report = run(&confined);
        assert!(
            report
                .outcomes
                .values()
                .all(|c| c.sequentially_consistent.is_empty())
        );
        confined.threads.push(vec![Operation {
            scope: Scope::Thread,
            ..load(0, Order::Relaxed)
        }]);
        assert!(matches!(
            explore(&confined, Limits::default()),
            Err(ModelError::InvalidProgram(_))
        ));
    }
    for fetch in [
        FetchOp::Add,
        FetchOp::Sub,
        FetchOp::Mul,
        FetchOp::Div,
        FetchOp::Rem,
        FetchOp::Neg,
        FetchOp::Shl,
        FetchOp::Shr,
    ] {
        let input = single_fetch(
            Scalar::Bool(false),
            fetch,
            if fetch == FetchOp::Neg {
                None
            } else {
                Some(Scalar::Bool(true))
            },
        );
        assert!(matches!(
            explore(&input, Limits::default()),
            Err(ModelError::InvalidProgram(_))
        ));
    }
    let mut input = program(vec![cell(0)], vec![vec![load(0, Order::Relaxed)]]);
    input.threads[0][0].scope = Scope::Thread;
    assert!(matches!(
        explore(&input, Limits::default()),
        Err(ModelError::InvalidProgram(_))
    ));
}

#[test]
fn finite_bounds_fail_explicitly_before_materializing_combinations() {
    let input = mp(Order::Release, Order::Acquire);
    for (limits, expected) in [
        (
            Limits {
                threads: 1,
                ..Limits::default()
            },
            Limit::Threads,
        ),
        (
            Limits {
                cells: 1,
                ..Limits::default()
            },
            Limit::Cells,
        ),
        (
            Limits {
                operations_per_thread: 1,
                ..Limits::default()
            },
            Limit::Operations,
        ),
        (
            Limits {
                events: 3,
                ..Limits::default()
            },
            Limit::Events,
        ),
        (
            Limits {
                states: 1,
                ..Limits::default()
            },
            Limit::States,
        ),
        (
            Limits {
                work: 1,
                ..Limits::default()
            },
            Limit::Work,
        ),
    ] {
        let report = explore(&input, limits).unwrap();
        assert_eq!(report.completeness, Completeness::Incomplete(expected));
        assert_eq!(report.checked_candidates, 0);
        assert!(report.outcomes.is_empty());
    }
    let limits = Limits {
        failed_attempts: 3,
        ..Limits::default()
    };
    assert!(matches!(
        explore(&input, limits),
        Err(ModelError::InvalidProgram(_))
    ));
    let input = single_fetch(Scalar::I32(1), FetchOp::Add, Some(Scalar::I32(1)));
    let report = explore(
        &input,
        Limits {
            failed_attempts: 0,
            ..Limits::default()
        },
    )
    .unwrap();
    assert_eq!(report.completeness, Completeness::Complete);
    assert!(
        report
            .outcomes
            .values()
            .all(|c| c.events.iter().all(|e| e.role != EventRole::FetchFailure))
    );
    let mut bad = report.outcomes.values().next().unwrap().clone();
    bad.events[1].id.step = 4;
    assert_eq!(
        check(&input, &bad, Limits::default()),
        Err(ModelError::Limit(Limit::Attempts))
    );
}

#[test]
fn skipped_fetch_does_not_stop_its_thread() {
    let mut fetch = op(
        0,
        Order::Relaxed,
        Action::Fetch {
            op: FetchOp::Div,
            argument: Some(Operand::Constant(Scalar::I32(0))),
        },
    );
    fetch.condition = Some(Condition {
        source: oid(0, 0),
        equals: Scalar::I32(1),
    });
    let input = program(
        vec![cell(0)],
        vec![vec![
            load(0, Order::Relaxed),
            fetch,
            load(0, Order::Relaxed),
        ]],
    );
    let report = run(&input);
    assert_eq!(report.outcomes.len(), 1);
    assert_eq!(
        report.outcomes.keys().next().unwrap().0[0],
        vec![
            Observation::Value(Scalar::I32(0)),
            Observation::NotExecuted,
            Observation::Value(Scalar::I32(0)),
        ]
    );
}

#[test]
fn derived_synchronization_rejects_happens_before_cycle() {
    let input = program(
        vec![cell(0), cell(0)],
        vec![
            vec![load(0, Order::Acquire), store(1, 1, Order::Release)],
            vec![load(1, Order::Acquire), store(0, 1, Order::Release)],
        ],
    );
    let c = candidate(
        &input,
        vec![
            event(0, 0, 0, EventRole::Load, Some(write(1, 1, 0))),
            event(0, 1, 0, EventRole::Store, None),
            event(1, 0, 0, EventRole::Load, Some(write(0, 1, 0))),
            event(1, 1, 0, EventRole::Store, None),
        ],
        vec![
            vec![WriteId::Init(CellId(0)), write(1, 1, 0)],
            vec![WriteId::Init(CellId(1)), write(0, 1, 0)],
        ],
    );
    rejects(&input, &c, "happens-before cycle");
}

#[test]
fn execution_prerequisites_of_guarded_reads_reject_cyclic_values() {
    let mut guarded = load(2, Order::Relaxed);
    guarded.condition = Some(Condition {
        source: oid(0, 0),
        equals: Scalar::I32(1),
    });
    let input = program(
        vec![cell(0), cell(0), cell(1)],
        vec![
            vec![
                load(0, Order::Relaxed),
                guarded,
                op(1, Order::Relaxed, Action::Store(Operand::Read(oid(0, 1)))),
            ],
            vec![
                load(1, Order::Relaxed),
                op(0, Order::Relaxed, Action::Store(Operand::Read(oid(1, 0)))),
            ],
        ],
    );
    let execution = candidate(
        &input,
        vec![
            event(0, 0, 0, EventRole::Load, Some(write(1, 1, 0))),
            event(0, 1, 0, EventRole::Load, Some(WriteId::Init(CellId(2)))),
            event(0, 2, 0, EventRole::Store, None),
            event(1, 0, 0, EventRole::Load, Some(write(0, 2, 0))),
            event(1, 1, 0, EventRole::Store, None),
        ],
        vec![
            vec![WriteId::Init(CellId(0)), write(1, 1, 0)],
            vec![WriteId::Init(CellId(1)), write(0, 2, 0)],
            vec![WriteId::Init(CellId(2))],
        ],
    );
    assert!(matches!(
        check(&input, &execution, Limits::default()),
        Err(ModelError::Forbidden(_))
    ));
}

#[test]
fn execution_prerequisites_of_cas_desired_reject_skipped_results() {
    let mut guarded = load(0, Order::Relaxed);
    guarded.condition = Some(Condition {
        source: oid(0, 0),
        equals: Scalar::I32(1),
    });
    let input = program(
        vec![cell(1), cell(0)],
        vec![vec![
            load(1, Order::Relaxed),
            guarded,
            op(
                0,
                Order::Relaxed,
                Action::CompareExchange {
                    expected: Operand::Constant(Scalar::I32(0)),
                    desired: Operand::Read(oid(0, 1)),
                    failure: Order::Relaxed,
                    weak: false,
                },
            ),
        ]],
    );
    let execution = candidate(
        &input,
        vec![
            event(0, 0, 0, EventRole::Load, Some(WriteId::Init(CellId(1)))),
            event(
                0,
                2,
                0,
                EventRole::CasFailure,
                Some(WriteId::Init(CellId(0))),
            ),
        ],
        vec![
            vec![WriteId::Init(CellId(0))],
            vec![WriteId::Init(CellId(1))],
        ],
    );
    assert!(matches!(
        check(&input, &execution, Limits::default()),
        Err(ModelError::Forbidden(_))
    ));
}
