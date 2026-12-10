//! Executed assertions for ownership-core.md, ownership-model.md,
//! owner-loans-proof.md and returned-loans.md rules that previously had no
//! executed test (P008-T01 semantics audit gap closure).

#[cfg(unix)]
#[path = "common/exec_fixture.rs"]
mod exec_fixture;
use khan::Limits;
use khan::ast::Type;
use khan::check::LanguageProfile;
use khan::ownership::*;
use khan::type_context::{OwnershipShape, RawTypeTable, TypeContext, TypeDefinition};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "khan-spec-own-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn allocate(place: u32) -> Op {
    Op::Allocate {
        place: Place(place),
        region: Region(0),
        capabilities: Capabilities {
            transfer: true,
            share: true,
        },
    }
}

fn borrow(loan: u32, place: u32, kind: LoanKind) -> Op {
    Op::Borrow {
        loan: LoanId(loan),
        place: Place(place),
        kind,
        region: Region(0),
    }
}

fn drop_owner(place: u32) -> Op {
    Op::Drop {
        place: Place(place),
    }
}

fn single(operations: Vec<Op>) -> OwnershipProgram {
    OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![BasicBlock {
            id: BlockId(0),
            operations,
            terminator: Terminator::Return,
        }],
    }
}

/// `Ok(())` or the stable code with the failing operation index.
fn outcome(program: &OwnershipProgram) -> Result<(), (&'static str, Option<usize>)> {
    verify(program, &VerificationLimits::default())
        .map(|_| ())
        .map_err(|e| (e.code, e.operation))
}

fn outcome_with_inputs(
    program: &OwnershipProgram,
    inputs: &[Input],
) -> Result<(), (&'static str, Option<usize>)> {
    verify_with_inputs(program, inputs, &VerificationLimits::default())
        .map(|_| ())
        .map_err(|e| (e.code, e.operation))
}

fn input(place: u32, kind: InputKind) -> Input {
    Input {
        place: Place(place),
        kind,
        capabilities: Capabilities {
            transfer: true,
            share: true,
        },
    }
}

/// ownership-core.md: default standalone limits are 4,096 blocks, 100,000
/// verification work units, 4,096 live allocations, 4,096 loans, 4,096
/// pending jobs and 128 active regions including the root; each is enforced
/// with `O300`.
#[test]
fn default_verifier_limits_have_the_documented_values_and_are_enforced() {
    let defaults = VerificationLimits::default();
    assert_eq!(defaults.max_blocks, 4096);
    assert_eq!(defaults.max_operations, 100_000);
    assert_eq!(defaults.max_live_resources, 4096);
    assert_eq!(defaults.max_active_loans, 4096);
    assert_eq!(defaults.max_pending_jobs, 4096);
    assert_eq!(defaults.max_regions, 128);

    // Blocks: a Goto chain of exactly 4096 blocks verifies, 4097 do not.
    let chain = |n: usize| OwnershipProgram {
        entry: BlockId(0),
        blocks: (0..n)
            .map(|i| BasicBlock {
                id: BlockId(i as u32),
                operations: vec![],
                terminator: if i + 1 == n {
                    Terminator::Return
                } else {
                    Terminator::Goto(BlockId(i as u32 + 1))
                },
            })
            .collect(),
    };
    assert_eq!(outcome(&chain(4096)), Ok(()));
    assert_eq!(outcome(&chain(4097)), Err(("O300", None)));

    // Live allocations: 4096 simultaneous owners verify, the 4097th is O300.
    let owners = |n: u32| {
        let mut operations: Vec<Op> = (0..n).map(allocate).collect();
        operations.extend((0..n).map(drop_owner));
        single(operations)
    };
    assert_eq!(outcome(&owners(4096)), Ok(()));
    assert_eq!(outcome(&owners(4097)), Err(("O300", Some(4096))));

    // Regions: 127 nested scoped regions plus the root make 128; one more fails.
    let nested = |n: u32| {
        let mut operations: Vec<Op> = (1..=n)
            .map(|i| Op::BeginRegion { region: Region(i) })
            .collect();
        operations.extend((1..=n).rev().map(|i| Op::EndRegion { region: Region(i) }));
        single(operations)
    };
    assert_eq!(outcome(&nested(127)), Ok(()));
    assert_eq!(outcome(&nested(128)), Err(("O300", Some(127))));

    // Loans and pending jobs: 4096 of either cannot be reached inside the shared
    // 100,000-unit work allowance, so enforce the same fields at narrower values.
    let loans = |n: u32| {
        let mut operations = vec![allocate(0)];
        operations.extend((0..n).map(|i| borrow(i, 0, LoanKind::Shared)));
        operations.extend((0..n).map(|i| Op::EndLoan { loan: LoanId(i) }));
        operations.push(drop_owner(0));
        single(operations)
    };
    let jobs = |n: u32| {
        let mut operations = vec![allocate(0)];
        operations.extend((0..n).map(|i| Op::Submit {
            job: JobId(i),
            reads: vec![Place(0)],
            writes: vec![],
        }));
        operations.extend((0..n).map(|i| Op::Complete { job: JobId(i) }));
        operations.push(drop_owner(0));
        single(operations)
    };
    let narrow = VerificationLimits {
        max_active_loans: 2,
        max_pending_jobs: 2,
        ..VerificationLimits::default()
    };
    assert!(verify(&loans(2), &narrow).is_ok());
    let error = verify(&loans(3), &narrow).unwrap_err();
    assert_eq!((error.code, error.operation), ("O300", Some(3)));
    assert!(verify(&jobs(2), &narrow).is_ok());
    let error = verify(&jobs(3), &narrow).unwrap_err();
    assert_eq!((error.code, error.operation), ("O300", Some(3)));

    // Work: a lowered verification-work allowance rejects a program the default accepts.
    let busy = {
        let mut operations = vec![allocate(0)];
        operations.extend((0..100).map(|_| Op::Access {
            place: Place(0),
            kind: AccessKind::Read,
        }));
        operations.push(drop_owner(0));
        single(operations)
    };
    assert_eq!(outcome(&busy), Ok(()));
    let tiny = VerificationLimits {
        max_operations: 5,
        ..VerificationLimits::default()
    };
    assert_eq!(verify(&busy, &tiny).unwrap_err().code, "O300");
}

/// ownership-core.md operations table: CheckLive validates availability of a
/// deferred named reference but grants no read, borrow, initialization or
/// consumption permission.
#[test]
fn check_live_validates_availability_and_grants_no_permission() {
    let check = Op::CheckLive { place: Place(0) };

    // Availability: live owner passes; empty or moved-from places are O100.
    assert_eq!(
        outcome(&single(vec![allocate(0), check.clone(), drop_owner(0)])),
        Ok(())
    );
    assert_eq!(
        outcome(&single(vec![check.clone()])),
        Err(("O100", Some(0)))
    );
    assert_eq!(
        outcome(&single(vec![
            allocate(0),
            Op::Move {
                from: Place(0),
                to: Place(1)
            },
            check.clone(),
            drop_owner(1),
        ])),
        Err(("O100", Some(2)))
    );

    // No consumption: the owner is still live and unclosed at Return (O201).
    assert_eq!(
        outcome(&single(vec![allocate(0), check.clone()])),
        Err(("O201", None))
    );

    // No read permission: under an exclusive loan CheckLive succeeds, the
    // following owner read is still a conflict.
    assert_eq!(
        outcome(&single(vec![
            allocate(0),
            borrow(0, 0, LoanKind::Exclusive),
            check.clone(),
            Op::Access {
                place: Place(0),
                kind: AccessKind::Read
            },
        ])),
        Err(("O101", Some(3)))
    );
    // No borrow/release authority: an outstanding shared loan still blocks drop.
    assert_eq!(
        outcome(&single(vec![
            allocate(0),
            borrow(0, 0, LoanKind::Shared),
            check.clone(),
            drop_owner(0),
        ])),
        Err(("O101", Some(3)))
    );

    // Borrowed interface inputs: CheckLive passes (the input is available) but
    // grants no write, exclusive reborrow, drop or move permission.
    let shared = [input(0, InputKind::Shared)];
    assert_eq!(
        outcome_with_inputs(&single(vec![check.clone()]), &shared),
        Ok(())
    );
    for (follow, expected) in [
        (
            Op::Access {
                place: Place(0),
                kind: AccessKind::Write,
            },
            "O101",
        ),
        (borrow(0, 0, LoanKind::Exclusive), "O101"),
        (drop_owner(0), "O107"),
        (
            Op::Move {
                from: Place(0),
                to: Place(1),
            },
            "O107",
        ),
    ] {
        assert_eq!(
            outcome_with_inputs(&single(vec![check.clone(), follow.clone()]), &shared),
            Err((expected, Some(1))),
            "{follow:?}"
        );
    }
}

/// ownership-core.md identity and state: distinct typed identifiers, places
/// hold bindings (not addresses), allocation identity separates interface inputs
/// from operation results, reusing a place after its owner is dropped is
/// allowed, and a loop may allocate/drop each iteration if the backedge
/// returns to the same abstract state.
#[test]
fn identifiers_are_distinct_namespaces_and_allocation_identity_is_not_place_identity() {
    // Place(0), Region(0), LoanId(0), JobId(0) and BlockId(0) coexist without collision.
    let all_zero = single(vec![
        allocate(0),
        borrow(0, 0, LoanKind::Shared),
        Op::AccessLoan {
            loan: LoanId(0),
            kind: AccessKind::Read,
        },
        Op::EndLoan { loan: LoanId(0) },
        Op::Submit {
            job: JobId(0),
            reads: vec![Place(0)],
            writes: vec![],
        },
        Op::Complete { job: JobId(0) },
        drop_owner(0),
    ]);
    assert_eq!(outcome(&all_zero), Ok(()));

    // Reusing a place after its previous owner is dropped is allowed.
    assert_eq!(
        outcome(&single(vec![
            allocate(0),
            drop_owner(0),
            allocate(0),
            drop_owner(0)
        ])),
        Ok(())
    );
    // But a live place cannot be overwritten by another allocation.
    assert_eq!(
        outcome(&single(vec![allocate(0), allocate(0)])),
        Err(("O103", Some(1)))
    );

    // Interface inputs are preconditions with their own identity: an Owned input
    // at Place(0) coexists with an operation-result allocation at Place(1); moving
    // the input does not disturb the result allocation.
    let owned = [input(0, InputKind::Owned)];
    assert_eq!(
        outcome_with_inputs(
            &single(vec![
                allocate(1),
                Op::Move {
                    from: Place(0),
                    to: Place(2)
                },
                drop_owner(2),
                drop_owner(1),
            ]),
            &owned
        ),
        Ok(())
    );
    // The input is a precondition, not a fake Allocate: allocating onto its place
    // overwrites a live owner, and an Owned input must be consumed.
    assert_eq!(
        outcome_with_inputs(&single(vec![allocate(0)]), &owned),
        Err(("O103", Some(0)))
    );
    assert_eq!(
        outcome_with_inputs(&single(vec![]), &owned),
        Err(("O201", None))
    );
    // After the input owner is dropped, the place may be reused by a new allocation.
    assert_eq!(
        outcome_with_inputs(
            &single(vec![drop_owner(0), allocate(0), drop_owner(0)]),
            &owned
        ),
        Ok(())
    );

    // A loop may allocate and drop every iteration; leaking across the backedge
    // changes the abstract state and is a join disagreement.
    let looping = |operations: Vec<Op>| OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            BasicBlock {
                id: BlockId(0),
                operations: vec![],
                terminator: Terminator::Goto(BlockId(1)),
            },
            BasicBlock {
                id: BlockId(1),
                operations,
                terminator: Terminator::Branch {
                    then_block: BlockId(1),
                    else_block: BlockId(2),
                },
            },
            BasicBlock {
                id: BlockId(2),
                operations: vec![],
                terminator: Terminator::Return,
            },
        ],
    };
    assert_eq!(outcome(&looping(vec![allocate(0), drop_owner(0)])), Ok(()));
    assert_eq!(outcome(&looping(vec![allocate(0)])), Err(("O200", None)));
}

/// ownership-core.md / returned-loans.md: the verifier and the returned-loan
/// profile supply no async/GPU/thread syntax; source programs lower to ownership
/// programs that never contain Submit/Spawn/Complete/Fail/Abandon, and the
/// asynchronous words are rejected as unknown source words before any
/// ownership analysis (RL026: a synchronous returned loan cannot escape into
/// a job because no job can be written in source).
#[test]
fn source_has_no_async_gpu_or_thread_syntax_and_lowers_to_no_job_operations() {
    for word in ["spawn", "submit", "await", "thread.spawn", "gpu.in"] {
        let source =
            format!("fn main() effects [allocation trap host-io] {{ 1 buffer.new {word} }}");
        for profile in [
            LanguageProfile::ReturnedLoansExperiment0,
            LanguageProfile::DataTypesExperiment0,
        ] {
            let error =
                khan::compile_with_profile(&source, &Limits::default(), profile).expect_err(word);
            assert_eq!(error.code, "G001", "{word} under {profile:?}");
            assert!(
                error
                    .message
                    .contains(&format!("unknown source word {word}")),
                "{}",
                error.message
            );
        }
        let plain = format!("fn main() {{ 1 buffer.new {word} }}");
        let error = khan::compile(&plain).expect_err(word);
        assert_eq!(error.code, "E0203", "{word} in the default profile");
        assert!(
            error
                .message
                .contains(&format!("unknown word or binding {word}")),
            "{}",
            error.message
        );
    }

    // Every example/profile program the ownership verifier certifies contains
    // only the synchronous operation set: no job operation is ever produced.
    let programs = [
        (
            LanguageProfile::ReturnedLoansExperiment0,
            include_str!("../examples/returned-loans.kh"),
        ),
        (
            LanguageProfile::ReturnedLoansExperiment0,
            include_str!("../examples/returned-loan-fields.kh"),
        ),
        (
            LanguageProfile::DataTypesExperiment0,
            include_str!("../examples/owning-records.kh"),
        ),
    ];
    for (profile, source) in programs {
        let checked = khan::compile_with_profile(source, &Limits::default(), profile).unwrap();
        let kir = khan::kir::lower(&checked).unwrap();
        let mut operations = 0usize;
        for (name, function) in kir.resource_ir().functions() {
            for block in &function.certificate().program().blocks {
                for op in &block.operations {
                    operations += 1;
                    let text = format!("{op:?}");
                    for forbidden in ["Submit", "Spawn", "Complete", "Fail", "Abandon"] {
                        assert!(
                            !text.starts_with(forbidden),
                            "{name} lowered a {forbidden} operation: {text}"
                        );
                    }
                }
            }
        }
        assert!(
            operations > 0,
            "the lowered program has ownership operations"
        );
    }
}

// ---------------------------------------------------------------------------
// Finite owner/loan model (ownership-model.md) and the Lean model statement.

struct ModelRun {
    stdout: String,
    stderr: String,
    code: Option<i32>,
}

/// Builds `examples/ownership_model.rs` with the same cargo that runs this
/// test; the executable path is the one cargo itself reports.
static MODEL_EXECUTABLE: LazyLock<PathBuf> = LazyLock::new(|| {
    let cargo = std::env::var_os("CARGO").expect("cargo sets CARGO for integration tests");
    let output = Command::new(cargo)
        .current_dir(ROOT)
        .args([
            "build",
            "--locked",
            "--offline",
            "--example",
            "ownership_model",
            "--message-format=json",
        ])
        .output()
        .expect("run cargo build --example ownership_model");
    assert!(
        output.status.success(),
        "building the ownership model failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|message| message["reason"] == "compiler-artifact")
        .filter(|message| message["target"]["name"] == "ownership_model")
        .filter_map(|message| message["executable"].as_str().map(PathBuf::from))
        .next_back()
        .expect("cargo reports the ownership_model executable")
});

fn model_executable() -> &'static Path {
    &MODEL_EXECUTABLE
}

fn run_model(arguments: &[&str]) -> ModelRun {
    let output = Command::new(model_executable())
        .args(arguments)
        .output()
        .expect("run ownership_model");
    ModelRun {
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
        code: output.status.code(),
    }
}

static MODEL_STDOUT: LazyLock<String> = LazyLock::new(|| {
    let run = run_model(&[]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    run.stdout
});

fn model_report() -> Value {
    serde_json::from_str(&MODEL_STDOUT).expect("model report is JSON")
}

/// ownership-core.md/ownership-model.md: the bounded graph has exactly 637
/// states, 39 actions per state, 6,141 accepted and 18,702 rejected transitions,
/// 637 cleanup states, maximum witness length 7 under a 10,000 ceiling; the
/// model is a tested (not proved) bounded correspondence with the production
/// verifier entry point.
#[test]
fn finite_model_closes_with_the_documented_measurements_against_production_verify() {
    let report = model_report();
    assert_eq!(report["states"], 637);
    assert_eq!(report["actions_per_state"], 39);
    assert_eq!(report["accepted_transitions"], 6141);
    assert_eq!(report["rejected_transitions"], 18702);
    assert_eq!(report["cleanup_progress_checked_states"], 637);
    assert_eq!(report["maximum_witness_length"], 7);
    assert_eq!(report["bounds"]["state_ceiling"], 10_000);
    assert_eq!(report["bounds"]["places"], 3);
    assert_eq!(report["bounds"]["loan_ids"], 2);
    assert_eq!(report["closed_reachable_state_graph"], true);
    assert_eq!(report["claim_class"], "tested");
    assert_eq!(report["qualification"], "not-qualified");
    assert_eq!(report["production_entrypoint"], "khan::ownership::verify");
    // The transition denominator is exactly states x actions.
    assert_eq!(637 * 39, 6141 + 18702);
}

/// ownership-model.md: the negative control removes the loan-conflict guard and
/// must exit nonzero when production verification rejects the admitted shared-
/// then-exclusive loan with O101 at operation index 2.
#[test]
fn model_canary_exits_nonzero_because_production_rejects_a_conflicting_loan() {
    let run = run_model(&["--canary-allow-conflicting-loans"]);
    assert_eq!(run.code, Some(1), "{}", run.stdout);
    assert!(run.stderr.contains("MODEL_MISMATCH"), "{}", run.stderr);
    assert!(run.stderr.contains("code: \"O101\""), "{}", run.stderr);
    assert!(run.stderr.contains("operation: Some(2)"), "{}", run.stderr);
    // The same sequence the canary reaches, fed to the production verifier directly.
    assert_eq!(
        outcome(&single(vec![
            allocate(0),
            borrow(0, 0, LoanKind::Shared),
            borrow(1, 0, LoanKind::Exclusive),
        ])),
        Err(("O101", Some(2)))
    );
    // Unknown model arguments are a usage error, not a silent run.
    let run = run_model(&["--bogus"]);
    assert_eq!(run.code, Some(2));
}

/// ownership-model.md production correspondence: a model-accepted action
/// verifies with exactly one block-zero exit and nothing retained or returned
/// after cleanup; a model-rejected action rejects at the candidate's operation
/// index (not later during cleanup).
#[test]
fn model_actions_correspond_to_production_with_one_empty_exit_or_candidate_index_rejection() {
    let witness = vec![allocate(0), borrow(0, 0, LoanKind::Shared)];
    let cleanup = vec![Op::EndLoan { loan: LoanId(0) }, drop_owner(0)];

    // Accepted: a second shared loan on the same allocation, then cleanup.
    let mut accepted = witness.clone();
    accepted.push(borrow(1, 0, LoanKind::Shared));
    accepted.extend([Op::EndLoan { loan: LoanId(1) }]);
    accepted.extend(cleanup.clone());
    let certificate = verify(&single(accepted), &VerificationLimits::default()).unwrap();
    let exits = certificate.exit_summaries();
    assert_eq!(exits.len(), 1);
    assert_eq!(exits[0].block, BlockId(0));
    assert_eq!(exits[0].retained_allocations, 0);
    assert_eq!(exits[0].returned_allocations, 0);
    assert_eq!(exits[0].pending_jobs, 0);
    assert_eq!(exits[0].quarantined_jobs, 0);
    assert!(exits[0].returned_borrows.is_empty());

    // Rejected: an exclusive loan over a shared one fails at the candidate's own
    // operation index (2), before any cleanup operation.
    for rejected in [
        borrow(1, 0, LoanKind::Exclusive),
        Op::Access {
            place: Place(0),
            kind: AccessKind::Write,
        },
        drop_owner(0),
        Op::Move {
            from: Place(0),
            to: Place(1),
        },
    ] {
        let mut operations = witness.clone();
        operations.push(rejected.clone());
        operations.extend(cleanup.clone());
        assert_eq!(
            outcome(&single(operations)),
            Err(("O101", Some(2))),
            "{rejected:?}"
        );
    }
    // A loan write through a shared loan is rejected at its own index too.
    let mut operations = witness.clone();
    operations.push(Op::AccessLoan {
        loan: LoanId(0),
        kind: AccessKind::Write,
    });
    operations.extend(cleanup);
    assert!(outcome(&single(operations)).is_err_and(|(_, index)| index == Some(2)));
}

// Handle tokens (T01-T06), views (V01-V04) and control flow (J01, L01) of ownership-model.md.

struct Handles {
    buffer: OwnershipShape,
    strong: OwnershipShape,
    weak: OwnershipShape,
}

fn handles() -> Handles {
    let mut raw = RawTypeTable::legacy();
    raw.types.extend([
        TypeDefinition::LocalShared { payload: 5 },
        TypeDefinition::LocalWeak { payload: 5 },
    ]);
    let context = TypeContext::validate(&raw, &Default::default()).unwrap();
    let handle = |index: usize| {
        context
            .affine_handle_shape(context.ground_type(index).unwrap(), Default::default())
            .unwrap()
    };
    Handles {
        buffer: context
            .ownership_shape(Type::BufferI64, Default::default())
            .unwrap(),
        strong: handle(6),
        weak: handle(7),
    }
}

impl Handles {
    fn owner(&self, place: u32) -> Op {
        Op::AllocateTyped {
            place: Place(place),
            region: Region(0),
            shape: self.buffer.clone(),
        }
    }
    fn strong_from(&self, from: u32, to: u32) -> Op {
        Op::SharedNew {
            from: Some(Place(from)),
            to: Place(to),
            region: Region(0),
            shape: self.strong.clone(),
            payload: self.buffer.clone().into(),
        }
    }
    fn weak_empty(&self, place: u32) -> Op {
        Op::WeakEmpty {
            place: Place(place),
            region: Region(0),
            shape: self.weak.clone(),
        }
    }
    fn retain(&self, from: u32, to: u32) -> Op {
        Op::SharedRetain {
            from: Place(from),
            to: Place(to),
            shape: self.strong.clone(),
        }
    }
    fn downgrade(&self, from: u32, to: u32) -> Op {
        Op::SharedDowngrade {
            from: Place(from),
            to: Place(to),
            shape: self.weak.clone(),
        }
    }
    fn weak_retain(&self, from: u32, to: u32) -> Op {
        Op::WeakRetain {
            from: Place(from),
            to: Place(to),
            shape: self.weak.clone(),
        }
    }
}

fn shared_drop(place: u32) -> Op {
    Op::SharedDrop {
        place: Place(place),
    }
}

fn view(loan: u32, from: u32, to: u32, kind: LoanKind) -> Op {
    Op::ViewBorrow {
        from: Place(from),
        to: Place(to),
        path: vec![],
        loan: LoanId(loan),
        kind,
        region: Region(0),
    }
}

fn end_view(place: u32) -> Op {
    Op::EndView {
        place: Place(place),
        conditional: false,
    }
}

fn access(place: u32, kind: AccessKind) -> Op {
    Op::Access {
        place: Place(place),
        kind,
    }
}

/// ownership-model.md V01-V04: a view is a child of one owner with its own loan; reads always
/// succeed, writes need an exclusive view, a move may weaken but never strengthen it, and it ends
/// through its own place.
#[test]
fn views_follow_the_returned_loan_lattice_and_end_through_their_place() {
    let h = handles();
    let shared = LoanKind::Shared;
    let exclusive = LoanKind::Exclusive;
    let (read, write) = (AccessKind::Read, AccessKind::Write);
    let moved = |kind| Op::ViewMove {
        from: Place(1),
        to: Place(2),
        kind,
    };
    type OwnershipCase = (Vec<Op>, Result<(), (&'static str, Option<usize>)>);
    let cases: Vec<OwnershipCase> = vec![
        (
            vec![
                h.owner(0),
                view(0, 0, 1, shared),
                access(1, read),
                end_view(1),
                drop_owner(0),
            ],
            Ok(()),
        ),
        (
            vec![
                h.owner(0),
                view(0, 0, 1, exclusive),
                access(1, write),
                end_view(1),
                drop_owner(0),
            ],
            Ok(()),
        ),
        (
            vec![h.owner(0), view(0, 0, 1, shared), access(1, write)],
            Err(("O101", Some(2))),
        ),
        (
            vec![h.owner(0), view(0, 0, 1, exclusive), access(0, read)],
            Err(("O101", Some(2))),
        ),
        (
            vec![h.owner(0), view(0, 0, 1, shared), drop_owner(0)],
            Err(("O101", Some(2))),
        ),
        (
            vec![h.owner(0), h.owner(1), view(0, 0, 1, shared)],
            Err(("O103", Some(2))),
        ),
        (vec![view(0, 0, 1, shared)], Err(("O100", Some(0)))),
        (
            vec![
                h.owner(0),
                view(0, 0, 1, shared),
                moved(shared),
                end_view(2),
                drop_owner(0),
            ],
            Ok(()),
        ),
        (
            vec![
                h.owner(0),
                view(0, 0, 1, exclusive),
                moved(shared),
                end_view(2),
                drop_owner(0),
            ],
            Ok(()),
        ),
        (
            vec![h.owner(0), view(0, 0, 1, shared), moved(exclusive)],
            Err(("O101", Some(2))),
        ),
        (
            vec![h.owner(0), h.owner(2), view(0, 0, 1, shared), moved(shared)],
            Err(("O103", Some(3))),
        ),
        (vec![end_view(1)], Err(("O100", Some(0)))),
        (
            vec![h.owner(0), view(0, 0, 1, shared), end_view(1)],
            Err(("O201", None)),
        ),
        (
            vec![h.owner(0), view(0, 0, 1, shared), drop_owner(1)],
            Err(("O107", Some(2))),
        ),
        (vec![h.owner(0), view(0, 0, 1, shared)], Err(("O201", None))),
    ];
    for (index, (operations, expected)) in cases.into_iter().enumerate() {
        assert_eq!(outcome(&single(operations)), expected, "case {index}");
    }
}

/// ownership-model.md T01-T06: handle tokens are affine owners; creation consumes a typed owner,
/// retain/downgrade/weak retain read a token without consuming it and need an empty destination
/// and no exclusive loan, and dropping a token needs no loan on it.
#[test]
fn handle_tokens_are_affine_owners_with_exact_kind_count_operations() {
    let h = handles();
    type OwnershipCase = (Vec<Op>, Result<(), (&'static str, Option<usize>)>);
    let cases: Vec<OwnershipCase> = vec![
        (
            vec![h.owner(0), h.strong_from(0, 1), shared_drop(1)],
            Ok(()),
        ),
        (
            vec![h.owner(0), h.strong_from(0, 1), access(0, AccessKind::Read)],
            Err(("O100", Some(2))),
        ),
        (
            vec![h.owner(0), h.strong_from(0, 1), h.strong_from(0, 2)],
            Err(("O100", Some(2))),
        ),
        (vec![h.weak_empty(0), shared_drop(0)], Ok(())),
        (
            vec![
                h.owner(0),
                h.strong_from(0, 1),
                h.retain(1, 2),
                shared_drop(2),
                h.downgrade(1, 2),
                shared_drop(1),
                shared_drop(2),
            ],
            Ok(()),
        ),
        (
            vec![
                h.weak_empty(0),
                h.weak_retain(0, 1),
                shared_drop(0),
                shared_drop(1),
            ],
            Ok(()),
        ),
        (
            vec![h.weak_empty(0), h.retain(0, 1)],
            Err(("O107", Some(1))),
        ),
        (
            vec![h.owner(0), h.strong_from(0, 1), h.weak_retain(1, 2)],
            Err(("O107", Some(2))),
        ),
        (
            vec![h.owner(0), h.strong_from(0, 1), h.downgrade(1, 1)],
            Err(("O103", Some(2))),
        ),
        (vec![h.retain(0, 1)], Err(("O100", Some(0)))),
        (
            vec![
                h.owner(0),
                h.strong_from(0, 1),
                borrow(0, 1, LoanKind::Exclusive),
                h.retain(1, 2),
            ],
            Err(("O101", Some(3))),
        ),
        (
            vec![
                h.owner(0),
                h.strong_from(0, 1),
                borrow(0, 1, LoanKind::Shared),
                h.retain(1, 2),
                Op::EndLoan { loan: LoanId(0) },
                shared_drop(1),
                shared_drop(2),
            ],
            Ok(()),
        ),
        (
            vec![
                h.owner(0),
                h.strong_from(0, 1),
                borrow(0, 1, LoanKind::Shared),
                shared_drop(1),
            ],
            Err(("O101", Some(3))),
        ),
        (vec![h.owner(0), shared_drop(0)], Err(("O107", Some(1)))),
        (vec![h.owner(0), h.strong_from(0, 1), drop_owner(1)], Ok(())),
        (
            vec![
                h.owner(0),
                view(0, 0, 1, LoanKind::Shared),
                h.strong_from(0, 2),
            ],
            Err(("O101", Some(2))),
        ),
    ];
    for (index, (operations, expected)) in cases.into_iter().enumerate() {
        assert_eq!(outcome(&single(operations)), expected, "case {index}");
    }
}

fn block(id: u32, operations: Vec<Op>, terminator: Terminator) -> BasicBlock {
    BasicBlock {
        id: BlockId(id),
        operations,
        terminator,
    }
}

fn diamond(prefix: Vec<Op>, yes: Vec<Op>, no: Vec<Op>, join: Vec<Op>) -> OwnershipProgram {
    OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            block(
                0,
                prefix,
                Terminator::Branch {
                    then_block: BlockId(1),
                    else_block: BlockId(2),
                },
            ),
            block(1, yes, Terminator::Goto(BlockId(3))),
            block(2, no, Terminator::Goto(BlockId(3))),
            block(3, join, Terminator::Return),
        ],
    }
}

fn natural_loop(prefix: Vec<Op>, body: Vec<Op>, exit: Vec<Op>) -> OwnershipProgram {
    OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            block(0, prefix, Terminator::Goto(BlockId(1))),
            block(
                1,
                vec![],
                Terminator::Branch {
                    then_block: BlockId(2),
                    else_block: BlockId(3),
                },
            ),
            block(2, body, Terminator::Goto(BlockId(1))),
            block(3, exit, Terminator::Return),
        ],
    }
}

/// ownership-model.md J01: loans (including the operation that created them) and surviving owner
/// identities agree exactly at a join; owners created separately in the two arms reconcile.
#[test]
fn diamond_joins_compare_loan_provenance_and_fresh_owner_identity() {
    let end = |loan: u32| Op::EndLoan { loan: LoanId(loan) };
    let join_code = |program: OwnershipProgram| outcome(&program).map_err(|(code, _)| code);
    // Fresh in both arms: reconciled. Fresh against pre-branch: rejected.
    assert_eq!(
        join_code(diamond(
            vec![],
            vec![allocate(1)],
            vec![allocate(1)],
            vec![drop_owner(1)]
        )),
        Ok(())
    );
    assert_eq!(
        join_code(diamond(
            vec![allocate(1)],
            vec![],
            vec![drop_owner(1), allocate(1)],
            vec![drop_owner(1)]
        )),
        Err("O200")
    );
    // A loan created before the branch survives both arms; the same loan created in each arm is
    // a different loan origin and is rejected, and so is an arm that ends or moves.
    let prefix = vec![allocate(1), borrow(0, 1, LoanKind::Shared)];
    let cleanup = vec![end(0), drop_owner(1)];
    assert_eq!(
        join_code(diamond(prefix.clone(), vec![], vec![], cleanup.clone())),
        Ok(())
    );
    assert_eq!(
        join_code(diamond(
            vec![allocate(1)],
            vec![borrow(0, 1, LoanKind::Shared)],
            vec![borrow(0, 1, LoanKind::Shared)],
            cleanup.clone()
        )),
        Err("O200")
    );
    assert_eq!(
        join_code(diamond(prefix, vec![end(0)], vec![], vec![drop_owner(1)])),
        Err("O200")
    );
    assert_eq!(
        join_code(diamond(
            vec![allocate(1)],
            vec![Op::Move {
                from: Place(1),
                to: Place(2)
            }],
            vec![],
            vec![drop_owner(1)]
        )),
        Err("O200")
    );
}

/// ownership-model.md L01: a backedge must return to the header state exactly, so a carried
/// allocation or loan cannot be replaced, and an iteration-local allocation or loan may come and go.
#[test]
fn loop_backedges_return_to_the_header_state_exactly() {
    let end = |loan: u32| Op::EndLoan { loan: LoanId(loan) };
    let looped = |body: Vec<Op>| {
        outcome(&natural_loop(
            vec![allocate(1), borrow(0, 1, LoanKind::Shared)],
            body,
            vec![end(0), drop_owner(1)],
        ))
        .map_err(|(code, _)| code)
    };
    assert_eq!(looped(vec![]), Ok(()));
    assert_eq!(looped(vec![allocate(2), drop_owner(2)]), Ok(()));
    assert_eq!(looped(vec![borrow(1, 1, LoanKind::Shared), end(1)]), Ok(()));
    assert_eq!(
        looped(vec![end(0), borrow(0, 1, LoanKind::Shared)]),
        Err("O200")
    );
    assert_eq!(looped(vec![allocate(2)]), Err("O200"));
    assert_eq!(looped(vec![end(0)]), Err("O200"));
    let carried = |body: Vec<Op>| {
        outcome(&natural_loop(vec![allocate(1)], body, vec![drop_owner(1)]))
            .map_err(|(code, _)| code)
    };
    assert_eq!(carried(vec![drop_owner(1), allocate(1)]), Err("O200"));
    assert_eq!(
        carried(vec![
            Op::Move {
                from: Place(1),
                to: Place(2)
            },
            Op::Move {
                from: Place(2),
                to: Place(1)
            }
        ]),
        Ok(())
    );
}

/// ownership-model.md typed and control-flow graphs: the exact closure measurements, with the
/// straight-line graph unchanged, an Atomic-family symmetry check and the reborrow skip count.
#[test]
fn typed_and_control_flow_models_close_with_the_documented_measurements() {
    let report = model_report();
    assert_eq!(report["model_revision"], "heap-owner-loans-2");
    let typed = &report["typed_model"];
    assert_eq!(typed["model_revision"], "typed-handles-views-1");
    assert_eq!(typed["states"], 14_635);
    assert_eq!(typed["actions_per_state"], 147);
    assert_eq!(typed["accepted_transitions"], 163_824);
    assert_eq!(typed["rejected_transitions"], 1_908_033);
    assert_eq!(typed["skipped_reborrow_actions"], 79_488);
    assert_eq!(typed["maximum_witness_length"], 8);
    assert_eq!(typed["cleanup_progress_checked_states"], 14_635);
    assert_eq!(typed["bounds"]["state_ceiling"], 200_000);
    assert_eq!(typed["family_symmetry"]["atomic_sequences_accepted"], 2);
    assert_eq!(typed["family_symmetry"]["foreign_family_rejections"], 6);
    assert_eq!(
        14_635u64 * 147,
        163_824 + 1_908_033 + 79_488,
        "typed transition denominator"
    );
    let control = &report["control_flow"];
    assert_eq!(control["bounds"]["arm_length"], 2);
    assert_eq!(control["bounds"]["pair_arm_length"], 1);
    assert_eq!(control["prefix_states"], 637);
    assert_eq!(control["diamond_joins_accepted"], 7_636);
    assert_eq!(control["diamond_joins_rejected"], 56_133);
    assert_eq!(control["reconciled_fresh_owner_joins"], 2_175);
    assert_eq!(control["diamond_arm_rejections"], 10_950);
    assert_eq!(control["loop_backedges_accepted"], 637);
    assert_eq!(control["loop_backedges_rejected"], 15_534);
    assert_eq!(control["loop_body_rejections"], 5_475);
    let joins = &report["returned_loan_joins"];
    assert_eq!(
        joins["comparison"],
        "khan::compile_with_profile(ReturnedLoansExperiment0)"
    );
    assert_eq!(joins["cases"], 576);
    assert_eq!(joins["accepted"], 28);
    assert_eq!(joins["rejected"], 548);
    assert_eq!(joins["accepted_with_distinct_creators"], 8);
    // The straight-line pins are untouched by the typed and control-flow closures.
    assert_eq!(report["states"], 637);
    assert_eq!(report["accepted_transitions"], 6141);
}

/// ownership-model.md negative controls: each new construct's mutant is rejected by production.
#[test]
fn new_construct_canaries_exit_nonzero_with_the_production_code() {
    for (flag, marker, code) in [
        (
            "--canary-allow-renamed-join-loans",
            "MODEL_CONTROL_MISMATCH",
            "\"O200\"",
        ),
        (
            "--canary-allow-loop-carried-replacement",
            "MODEL_CONTROL_MISMATCH",
            "\"O200\"",
        ),
        (
            "--canary-allow-retain-through-exclusive-loan",
            "TYPED_MISMATCH",
            "\"O101\"",
        ),
        (
            "--canary-allow-write-through-shared-view",
            "TYPED_MISMATCH",
            "\"O101\"",
        ),
        (
            "--canary-allow-cross-root-join",
            "MODEL_SOURCE_MISMATCH",
            "expected_accept=true",
        ),
    ] {
        let run = run_model(&[flag]);
        assert_eq!(run.code, Some(1), "{flag}: {}", run.stdout);
        assert!(run.stderr.contains(marker), "{flag}: {}", run.stderr);
        assert!(run.stderr.contains(code), "{flag}: {}", run.stderr);
        assert!(!run.stderr.contains("MODEL_CANARY_SURVIVED"), "{flag}");
    }
}

fn python3() -> Command {
    Command::new("python3")
}

/// ownership-model.md: `tools/ownership_model.py --binary` requires the declared
/// bounds, all 39 actions per state, the exact transition denominator and cleanup
/// progress, runs the canary, and rejects stale source identities and vacuous or
/// inconsistent denominators.
#[test]
fn model_gate_accepts_the_real_executable_and_rejects_stale_or_vacuous_reports() {
    let gate = Path::new(ROOT).join("tools/ownership_model.py");
    let run_gate = |binary: &Path| {
        python3()
            .arg(&gate)
            .arg("--binary")
            .arg(binary)
            .output()
            .expect("python3 is required for the ownership model gate")
    };

    let output = run_gate(model_executable());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(receipt["kind"], "khan-finite-ownership-model-gate");
    assert_eq!(receipt["claim_class"], "tested");
    assert_eq!(receipt["qualification"], "not-qualified");
    assert_eq!(receipt["publication_authorized"], false);
    assert_eq!(receipt["model"]["states"], 637);
    assert_eq!(receipt["canary"]["killed"], true);
    assert_eq!(receipt["canary"]["exit_code"], 1);
    assert_eq!(receipt["independent_model"]["typed"]["states"], 14_635);
    assert_eq!(
        receipt["independent_model"]["control_flow"]["diamond_joins_accepted"],
        7_636
    );
    assert_eq!(receipt["canaries"].as_array().unwrap().len(), 5);
    assert_eq!(
        receipt["independent_model"]["returned_loan_joins"]["cases"],
        576
    );
    assert!(
        receipt["canaries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|canary| canary["killed"] == true && canary["exit_code"] == 1)
    );
    assert!(
        receipt["canary"]["diagnostic"]
            .as_str()
            .unwrap()
            .contains("O101")
    );

    // Doctored reports: a stand-in executable replays the real report with one field changed.
    let real = MODEL_STDOUT.clone();
    let scratch = Scratch::new("gate");
    let doctored = |name: &str, edit: &dyn Fn(&mut Value)| {
        let mut report: Value = serde_json::from_str(&real).unwrap();
        edit(&mut report);
        let data = scratch.path(&format!("{name}.json"));
        std::fs::write(&data, serde_json::to_string(&report).unwrap()).unwrap();
        let script = scratch.path(&format!("{name}.sh"));
        let body = format!("#!/bin/sh\ncat '{}'\n", data.display());
        #[cfg(unix)]
        exec_fixture::install_executable(&script, body.as_bytes(), 0o755);
        #[cfg(not(unix))]
        std::fs::write(&script, body).unwrap();
        let output = run_gate(&script);
        assert!(!output.status.success(), "{name} must be rejected");
        String::from_utf8_lossy(&output.stderr).into_owned()
    };
    let stale = doctored("stale", &|r| {
        r["compiled_source_sha256"]["verifier"] = "0".repeat(64).into();
    });
    assert!(
        stale.contains("stale model or verifier source identities"),
        "{stale}"
    );
    let vacuous = doctored("vacuous", &|r| {
        r["states"] = 0.into();
    });
    assert!(
        vacuous.contains("invalid or vacuous model denominator: states"),
        "{vacuous}"
    );
    let actions = doctored("actions", &|r| {
        r["actions_per_state"] = 38.into();
    });
    assert!(
        actions.contains("outside the declared finite scope"),
        "{actions}"
    );
    let denominator = doctored("denominator", &|r| {
        r["rejected_transitions"] = 18701.into();
    });
    assert!(
        denominator.contains("transition denominator mismatch"),
        "{denominator}"
    );
    let progress = doctored("progress", &|r| {
        r["cleanup_progress_checked_states"] = 636.into();
    });
    assert!(
        progress.contains("cleanup progress at every reachable state"),
        "{progress}"
    );
    let bounds = doctored("bounds", &|r| {
        r["bounds"]["places"] = 4.into();
    });
    assert!(
        bounds.contains("declared bounded graph closure"),
        "{bounds}"
    );
}

/// owner-loans-proof.md: the Lean calculus abstracts payload and initialization;
/// regions, transfer/share capabilities, diagnostics, CFG origins and exit
/// certificates are not represented. The model state is exactly owner bindings
/// and flat loans.
#[test]
fn lean_model_represents_only_owner_bindings_and_flat_loans() {
    let source = std::fs::read_to_string(Path::new(ROOT).join("proofs/OwnerLoans.lean")).unwrap();
    let structure_fields = |name: &str| -> Vec<String> {
        let header = format!("structure {name} where\n");
        let start = source
            .find(&header)
            .unwrap_or_else(|| panic!("structure {name}"));
        source[start + header.len()..]
            .lines()
            .take_while(|line| line.starts_with("  ") && !line.trim_start().starts_with("deriving"))
            .map(|line| line.trim().split(' ').next().unwrap().to_owned())
            .collect()
    };
    assert_eq!(structure_fields("State"), ["owners", "loans"]);
    assert_eq!(structure_fields("Loan"), ["allocation", "exclusive"]);
    let steps: Vec<&str> = source
        .split("inductive Step : State → State → Prop where\n")
        .nth(1)
        .expect("Step relation")
        .lines()
        .take_while(|line| line.starts_with("  "))
        .filter(|line| line.starts_with("  | "))
        .map(|line| line.trim_start_matches("  | ").split(' ').next().unwrap())
        .collect();
    assert_eq!(
        steps,
        [
            "allocate",
            "move",
            "read",
            "write",
            "drop",
            "sharedBorrow",
            "exclusiveBorrow",
            "loanRead",
            "loanWrite",
            "endLoan"
        ]
    );
    let lowered = source.to_lowercase();
    // Code (not the documentation comment) never mentions the unrepresented facts.
    let code: String = lowered.split("-/").skip(1).collect::<Vec<_>>().join("-/");
    for absent in [
        "region",
        "capabilit",
        "diagnostic",
        "origin",
        "certificate",
        "initializ",
        "transfer",
        "payload",
    ] {
        assert!(!code.contains(absent), "Lean model mentions {absent}");
    }
    assert!(
        lowered.contains("payload values and allocation failure are outside"),
        "the file states the payload abstraction"
    );
}

/// owner-loans-proof.md typed and control-flow modules: the typed `Step` has exactly the modeled
/// constructors (no reborrow constructor), the control module defines the join and backedge
/// relations, and every new module and mutant is free of proof bypasses.
#[test]
fn lean_typed_and_control_modules_declare_exactly_the_modeled_rules() {
    let read =
        |name: &str| std::fs::read_to_string(Path::new(ROOT).join("proofs").join(name)).unwrap();
    let typed = read("OwnerLoansTyped.lean");
    let steps: Vec<&str> = typed
        .split("inductive Step : State → State → Prop where\n")
        .nth(1)
        .expect("typed Step relation")
        .lines()
        .take_while(|line| line.starts_with("  "))
        .filter(|line| line.starts_with("  | "))
        .map(|line| line.trim_start_matches("  | ").split(' ').next().unwrap())
        .collect();
    assert_eq!(
        steps,
        [
            "allocate",
            "weakEmpty",
            "move",
            "read",
            "write",
            "viewRead",
            "viewWrite",
            "drop",
            "handleDrop",
            "borrow",
            "loanRead",
            "loanWrite",
            "endLoan",
            "strongNew",
            "countOwned",
            "countViewed",
            "viewBorrow",
            "viewMove",
            "viewEnd"
        ]
    );
    let control = read("OwnerLoansControl.lean");
    for definition in [
        "structure CLoan where",
        "structure Join (armA armB : Nat → Prop)",
        "def Backedge (header e : CState) : Prop := e = header",
        "def Covers (recorded x : CState) : Prop",
    ] {
        assert!(control.contains(definition), "{definition}");
    }
    for name in [
        "OwnerLoansTyped.lean",
        "OwnerLoansControl.lean",
        "OwnerLoansTokenMutant.lean",
        "OwnerLoansViewMutant.lean",
        "OwnerLoansJoinMutant.lean",
        "OwnerLoansLoopMutant.lean",
    ] {
        let source = read(name);
        let code: String = source
            .lines()
            .filter(|line| !line.trim_start().starts_with("--"))
            .collect::<Vec<_>>()
            .join("\n");
        // Mentions inside the leading documentation comment are allowed; code is not.
        let code = code.split("-/").skip(1).collect::<Vec<_>>().join("-/");
        let words: Vec<&str> = code
            .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '#'))
            .collect();
        for bypass in [
            "sorry",
            "admit",
            "unsafe",
            "native_decide",
            "axiom",
            "#guard_msgs",
        ] {
            assert!(!words.contains(&bypass), "{name} contains {bypass}");
        }
        if name.ends_with("Mutant.lean") {
            assert!(
                source.contains("-- This is the real negative control."),
                "{name}"
            );
        }
    }
}

/// returned-loans.md: `LoanId`, `LoanKind::Shared` and `InputKind::Shared`
/// describe borrowing permissions, not source shared-owner types; the source
/// profile has no shared-owner type, and a Shared-input borrow grants read
/// access only.
#[test]
fn shared_loan_kinds_are_permissions_not_source_shared_owner_types() {
    // Source: `Shared` is not a type in the returned-loan profile and `Shared`
    // / `LocalShared` handles are unavailable there.
    for (source, code) in [
        (
            "fn f(in x Shared[i64]) effects [] {} fn main() effects [] {}",
            "E0103",
        ),
        (
            "fn f(in x LocalShared[i64]) effects [] {} fn main() effects [] {}",
            "E0103",
        ),
        (
            "fn main() effects [allocation trap host-io] { 1 buffer.new Shared.new }",
            "G001",
        ),
    ] {
        let error = khan::compile_with_profile(
            source,
            &Limits::default(),
            LanguageProfile::ReturnedLoansExperiment0,
        )
        .expect_err(source);
        assert_eq!(error.code, code, "{source}: {error:?}");
    }
    // Verifier: a Shared input / LoanKind::Shared allows reads only; it is
    // a borrowing permission, never an owner (cannot be dropped, moved or written).
    let shared = [input(0, InputKind::Shared)];
    assert_eq!(
        outcome_with_inputs(
            &single(vec![Op::Access {
                place: Place(0),
                kind: AccessKind::Read
            }]),
            &shared
        ),
        Ok(())
    );
    assert_eq!(
        outcome(&single(vec![
            allocate(0),
            borrow(0, 0, LoanKind::Shared),
            Op::AccessLoan {
                loan: LoanId(0),
                kind: AccessKind::Write
            },
        ])),
        Err(("O101", Some(2)))
    );
}
