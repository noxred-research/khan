//! Kernel-only foundations; no partial source operation is admitted here.
use khan::ast::Type;
use khan::ownership::*;
use khan::type_context::*;

fn shape() -> OwnershipShape {
    let mut raw = RawTypeTable::legacy();
    raw.types.push(TypeDefinition::Record {
        identity: NominalIdentity {
            source_digest: [42; 32],
            declaration: "Pair".into(),
            arguments: vec![],
        },
        fields: vec![
            Field {
                name: "left".into(),
                ty: 5,
            },
            Field {
                name: "right".into(),
                ty: 5,
            },
            Field {
                name: "marker".into(),
                ty: 0,
            },
        ],
    });
    TypeContext::validate(&raw, &Default::default())
        .unwrap()
        .ownership_shape(Type::Defined(6), Default::default())
        .unwrap()
}
fn check(operations: Vec<Op>) -> Result<ValidatedOwnershipProgram, OwnershipError> {
    verify(
        &OwnershipProgram {
            entry: BlockId(0),
            blocks: vec![BasicBlock {
                id: BlockId(0),
                operations,
                terminator: Terminator::Return,
            }],
        },
        &Default::default(),
    )
}
fn setup() -> Vec<Op> {
    vec![Op::AllocateTyped {
        place: Place(0),
        region: Region(0),
        shape: shape(),
    }]
}
fn project(field: usize, place: u32, loan: u32, kind: LoanKind) -> Op {
    Op::Project {
        from: Place(0),
        to: Place(place),
        field,
        loan: LoanId(loan),
        kind,
        region: Region(0),
    }
}
#[test]
fn disjoint_exclusive_record_siblings_are_live_together() {
    let mut ops = setup();
    ops.extend([
        project(0, 1, 0, LoanKind::Exclusive),
        project(1, 2, 1, LoanKind::Exclusive),
        Op::Access {
            place: Place(1),
            kind: AccessKind::Write,
        },
        Op::Access {
            place: Place(2),
            kind: AccessKind::Write,
        },
        Op::EndProjection { place: Place(2) },
        Op::Access {
            place: Place(1),
            kind: AccessKind::Write,
        },
        Op::EndProjection { place: Place(1) },
        Op::Drop { place: Place(0) },
    ]);
    assert_eq!(
        check(ops).unwrap().exit_summaries()[0].retained_allocations,
        0
    );
}
#[test]
fn disjoint_shared_and_exclusive_record_siblings_are_live_together() {
    let mut ops = setup();
    ops.extend([
        project(0, 1, 0, LoanKind::Shared),
        project(1, 2, 1, LoanKind::Exclusive),
        Op::Access {
            place: Place(1),
            kind: AccessKind::Read,
        },
        Op::Access {
            place: Place(2),
            kind: AccessKind::Write,
        },
        Op::EndProjection { place: Place(2) },
        Op::EndProjection { place: Place(1) },
        Op::Drop { place: Place(0) },
    ]);
    check(ops).unwrap();
}
#[test]
fn same_field_and_whole_parent_overlap_still_reject() {
    for op in [
        project(0, 2, 1, LoanKind::Shared),
        Op::Access {
            place: Place(0),
            kind: AccessKind::Read,
        },
        Op::Drop { place: Place(0) },
        Op::Move {
            from: Place(0),
            to: Place(2),
        },
    ] {
        let mut ops = setup();
        ops.extend([project(0, 1, 0, LoanKind::Exclusive), op]);
        assert_eq!(check(ops).unwrap_err().code, "O101");
    }
}

#[test]
fn copy_field_storage_has_a_checked_loan_footprint() {
    let mut ops = setup();
    ops.extend([
        project(2, 1, 0, LoanKind::Exclusive),
        project(0, 2, 1, LoanKind::Exclusive),
        Op::AccessPath {
            place: Place(0),
            path: vec![1],
            kind: AccessKind::Write,
        },
        Op::Access {
            place: Place(1),
            kind: AccessKind::Write,
        },
        Op::EndProjection { place: Place(2) },
        Op::EndProjection { place: Place(1) },
        Op::Drop { place: Place(0) },
    ]);
    check(ops).unwrap();
    let mut ops = setup();
    ops.extend([
        project(2, 1, 0, LoanKind::Exclusive),
        Op::AccessPath {
            place: Place(0),
            path: vec![2],
            kind: AccessKind::Read,
        },
    ]);
    assert_eq!(check(ops).unwrap_err().code, "O101");
}
#[test]
fn failed_copy_storage_job_marks_only_its_field_uninitialized() {
    let mut ops = setup();
    ops.extend([
        project(2, 1, 0, LoanKind::Exclusive),
        Op::Submit {
            job: JobId(0),
            reads: vec![],
            writes: vec![Place(1)],
        },
        Op::EndProjection { place: Place(1) },
        Op::Fail {
            job: JobId(0),
            completion_known: true,
        },
        Op::AccessPath {
            place: Place(0),
            path: vec![0],
            kind: AccessKind::Read,
        },
    ]);
    let mut rejected = ops.clone();
    rejected.push(Op::AccessPath {
        place: Place(0),
        path: vec![2],
        kind: AccessKind::Read,
    });
    assert_eq!(check(rejected).unwrap_err().code, "O104");
    ops.extend([
        project(0, 1, 1, LoanKind::Exclusive),
        Op::Reinitialize { place: Place(1) },
        Op::EndProjection { place: Place(1) },
    ]);
    let mut still_absent = ops.clone();
    still_absent.push(Op::Access {
        place: Place(0),
        kind: AccessKind::Read,
    });
    assert_eq!(check(still_absent).unwrap_err().code, "O104");
    ops.extend([
        Op::Reinitialize { place: Place(0) },
        Op::Access {
            place: Place(0),
            kind: AccessKind::Read,
        },
        Op::Drop { place: Place(0) },
    ]);
    check(ops).unwrap();
}
#[test]
fn dropped_parent_retains_only_leased_sibling_allocations() {
    let mut ops = setup();
    ops.extend([
        project(0, 1, 0, LoanKind::Exclusive),
        Op::Submit {
            job: JobId(0),
            reads: vec![],
            writes: vec![Place(1)],
        },
        Op::EndProjection { place: Place(1) },
        Op::Drop { place: Place(0) },
        Op::Abandon { job: JobId(0) },
    ]);
    assert_eq!(
        check(ops).unwrap().exit_summaries()[0].retained_allocations,
        1
    );
}
#[test]
fn invalid_paths_and_borrow_strengthening_remain_closed() {
    for path in [vec![3], vec![0, 0], vec![0; 257]] {
        let mut ops = setup();
        ops.push(Op::AccessPath {
            place: Place(0),
            path,
            kind: AccessKind::Read,
        });
        assert!(matches!(check(ops).unwrap_err().code, "O107" | "O300"));
    }
    let mut ops = setup();
    ops.extend([
        project(0, 1, 0, LoanKind::Shared),
        Op::Borrow {
            loan: LoanId(1),
            place: Place(1),
            kind: LoanKind::Exclusive,
            region: Region(0),
        },
    ]);
    assert_eq!(check(ops).unwrap_err().code, "O101");
}

fn deep_shape(depth: usize) -> OwnershipShape {
    let mut raw = RawTypeTable::legacy();
    let mut child = 5;
    for level in 0..depth {
        let index = raw.types.len();
        raw.types.push(TypeDefinition::Record {
            identity: NominalIdentity {
                source_digest: [95; 32],
                declaration: format!("Depth{level}"),
                arguments: vec![],
            },
            fields: vec![Field {
                name: "f".into(),
                ty: child,
            }],
        });
        child = index;
    }
    TypeContext::validate(&raw, &Default::default())
        .unwrap()
        .ownership_shape(Type::Defined(child), Default::default())
        .unwrap()
}
#[test]
fn caller_path_work_limit_applies_to_one_deep_query_and_repeated_small_queries() {
    let shape = deep_shape(40);
    for mut operations in [
        vec![Op::AccessPath {
            place: Place(0),
            path: vec![0; 40],
            kind: AccessKind::Read,
        }],
        vec![
            Op::AccessPath {
                place: Place(0),
                path: vec![],
                kind: AccessKind::Read
            };
            20
        ],
    ] {
        operations.push(Op::Drop { place: Place(0) });
        let program = OwnershipProgram {
            entry: BlockId(0),
            blocks: vec![BasicBlock {
                id: BlockId(0),
                operations,
                terminator: Terminator::Return,
            }],
        };
        let inputs = [TypedInput {
            place: Place(0),
            kind: InputKind::Owned,
            shape: shape.clone(),
        }];
        assert_eq!(
            verify_with_typed_inputs(
                &program,
                &inputs,
                &VerificationLimits {
                    max_operations: 43,
                    ..Default::default()
                }
            )
            .unwrap_err()
            .code,
            "O300"
        );
        verify_with_typed_inputs(&program, &inputs, &VerificationLimits::default()).unwrap();
    }
}
