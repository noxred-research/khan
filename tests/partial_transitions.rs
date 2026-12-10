//! Actual abstract-kernel partial transitions, without source/ABI admission.
use khan::ast::Type;
use khan::ownership::*;
use khan::type_context::*;

fn shape() -> OwnershipShape {
    let mut raw = RawTypeTable::legacy();
    for (name, fields) in [
        ("Empty", vec![]),
        (
            "Pair",
            vec![
                Field {
                    name: "first".into(),
                    ty: 5,
                },
                Field {
                    name: "last".into(),
                    ty: 5,
                },
            ],
        ),
        (
            "Owner",
            vec![
                Field {
                    name: "first".into(),
                    ty: 5,
                },
                Field {
                    name: "pair".into(),
                    ty: 7,
                },
                Field {
                    name: "last".into(),
                    ty: 5,
                },
                Field {
                    name: "marker".into(),
                    ty: 0,
                },
                Field {
                    name: "empty".into(),
                    ty: 6,
                },
            ],
        ),
    ] {
        raw.types.push(TypeDefinition::Record {
            identity: NominalIdentity {
                source_digest: [64; 32],
                declaration: name.into(),
                arguments: vec![],
            },
            fields,
        });
    }
    TypeContext::validate(&raw, &Default::default())
        .unwrap()
        .ownership_shape(Type::Defined(8), Default::default())
        .unwrap()
}
fn program(operations: Vec<Op>) -> OwnershipProgram {
    OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![BasicBlock {
            id: BlockId(0),
            operations,
            terminator: Terminator::Return,
        }],
    }
}
fn check(operations: Vec<Op>) -> Result<ValidatedOwnershipProgram, OwnershipError> {
    verify(&program(operations), &Default::default())
}
fn allocate(place: u32, shape: OwnershipShape) -> Op {
    Op::AllocateTyped {
        place: Place(place),
        region: Region(0),
        shape,
    }
}
fn take(parent: u32, next: u32, path: &[usize], child: Option<u32>) -> Op {
    Op::PathTake {
        parent_in: Place(parent),
        parent_out: Place(next),
        field_out: child.map(Place),
        path: path.to_vec(),
    }
}
fn init(parent: u32, next: u32, path: &[usize], child: Option<u32>) -> Op {
    Op::PathInit {
        parent_in: Place(parent),
        parent_out: Place(next),
        incoming: child.map(Place),
        path: path.to_vec(),
    }
}
fn replace(parent: u32, next: u32, path: &[usize], child: Option<u32>) -> Op {
    Op::PathReplace {
        parent_in: Place(parent),
        parent_out: Place(next),
        incoming: child.map(Place),
        path: path.to_vec(),
    }
}
fn read(parent: u32, path: &[usize]) -> Op {
    Op::AccessPath {
        place: Place(parent),
        path: path.to_vec(),
        kind: AccessKind::Read,
    }
}
fn drop(place: u32) -> Op {
    Op::Drop {
        place: Place(place),
    }
}
#[test]
fn taking_first_middle_all_owned_fields_preserves_parent_copy_storage_and_empty_obligation() {
    let ops = vec![
        allocate(0, shape()),
        take(0, 1, &[0], Some(10)),
        take(1, 2, &[1], Some(11)),
        take(2, 3, &[2], Some(12)),
        read(3, &[3]),
        read(3, &[4]),
        Op::Move {
            from: Place(3),
            to: Place(4),
        },
        drop(4),
        drop(12),
        drop(11),
        drop(10),
    ];
    assert_eq!(
        check(ops).unwrap().exit_summaries()[0].retained_allocations,
        0
    );
}
#[test]
fn nested_subtree_take_and_restore_preserves_exact_type_and_siblings() {
    let owner = shape();
    let ops = vec![
        allocate(0, owner),
        take(0, 1, &[1], Some(10)),
        read(1, &[0]),
        read(10, &[1]),
        init(1, 2, &[1], Some(10)),
        read(2, &[]),
        drop(2),
    ];
    check(ops).unwrap();
}
#[test]
fn copy_and_empty_record_take_create_real_holes_without_resource_places() {
    for path in [vec![3], vec![4]] {
        let mut ops = vec![allocate(0, shape()), take(0, 1, &path, None)];
        let mut absent = ops.clone();
        absent.push(read(1, &path));
        assert_eq!(check(absent).unwrap_err().code, "O104");
        ops.extend([init(1, 2, &path, None), read(2, &path), drop(2)]);
        check(ops).unwrap();
    }
}
#[test]
fn partial_parent_local_move_and_drop_pass_but_call_and_return_reject() {
    let ops = vec![allocate(0, shape()), take(0, 1, &[0], Some(10)), drop(10)];
    let mut moved = ops.clone();
    moved.extend([
        Op::Move {
            from: Place(1),
            to: Place(2),
        },
        drop(2),
    ]);
    check(moved).unwrap();
    for op in [
        Op::TransferOut { place: Place(1) },
        Op::CallBoundaryTyped {
            callee: "consume".into(),
            takes: vec![Place(1)],
            results: vec![],
        },
    ] {
        let mut rejected = ops.clone();
        rejected.push(op);
        assert_eq!(check(rejected).unwrap_err().code, "O104");
    }
}
#[test]
fn replacing_nested_two_leaf_field_consumes_incoming_and_drops_old_subtree() {
    let owner = shape();
    let pair = owner.field(1).unwrap();
    check(vec![
        allocate(0, owner),
        allocate(10, pair),
        replace(0, 1, &[1], Some(10)),
        read(1, &[]),
        drop(1),
    ])
    .unwrap();
}
#[test]
fn disjoint_exclusive_view_survives_take_init_replace_parent_ssa_versions() {
    let owner = shape();
    let leaf = owner.field(2).unwrap();
    check(vec![
        allocate(0, owner),
        Op::Project {
            from: Place(0),
            to: Place(20),
            field: 0,
            loan: LoanId(0),
            kind: LoanKind::Exclusive,
            region: Region(0),
        },
        take(0, 1, &[2], Some(10)),
        Op::Access {
            place: Place(20),
            kind: AccessKind::Write,
        },
        init(1, 2, &[2], Some(10)),
        allocate(11, leaf),
        replace(2, 3, &[2], Some(11)),
        Op::Access {
            place: Place(20),
            kind: AccessKind::Write,
        },
        Op::EndProjection { place: Place(20) },
        drop(3),
    ])
    .unwrap();
}
#[test]
fn init_requires_absence_and_replace_requires_initialized_storage() {
    let owner = shape();
    let leaf = owner.field(0).unwrap();
    assert_eq!(
        check(vec![
            allocate(0, owner.clone()),
            allocate(10, leaf.clone()),
            init(0, 1, &[0], Some(10))
        ])
        .unwrap_err()
        .code,
        "O103"
    );
    assert_eq!(
        check(vec![
            allocate(0, owner),
            take(0, 1, &[0], Some(10)),
            replace(1, 2, &[0], Some(10))
        ])
        .unwrap_err()
        .code,
        "O104"
    );
}
#[test]
fn shape_context_copy_owner_operand_and_stale_parent_mismatches_reject() {
    let owner = shape();
    let foreign = shape().field(1).unwrap();
    assert_eq!(
        check(vec![
            allocate(0, owner.clone()),
            allocate(10, foreign),
            replace(0, 1, &[1], Some(10))
        ])
        .unwrap_err()
        .code,
        "O107"
    );
    for op in [
        take(0, 1, &[3], Some(10)),
        take(0, 1, &[0], None),
        take(0, 1, &[], Some(10)),
        take(0, 1, &[99], None),
    ] {
        assert_eq!(
            check(vec![allocate(0, owner.clone()), op])
                .unwrap_err()
                .code,
            "O107"
        );
    }
    assert_eq!(
        check(vec![
            allocate(0, owner),
            take(0, 1, &[0], Some(10)),
            read(0, &[2])
        ])
        .unwrap_err()
        .code,
        "O100"
    );
}
#[test]
fn overlapping_loan_and_disjoint_pending_job_permissions_are_not_erased() {
    let owner = shape();
    let project = Op::Project {
        from: Place(0),
        to: Place(20),
        field: 0,
        loan: LoanId(0),
        kind: LoanKind::Shared,
        region: Region(0),
    };
    assert_eq!(
        check(vec![
            allocate(0, owner.clone()),
            project.clone(),
            take(0, 1, &[0], Some(10))
        ])
        .unwrap_err()
        .code,
        "O101"
    );
    check(vec![
        allocate(0, owner),
        project,
        Op::Submit {
            job: JobId(0),
            reads: vec![Place(20)],
            writes: vec![],
        },
        Op::EndProjection { place: Place(20) },
        take(0, 1, &[2], Some(10)),
        Op::Complete { job: JobId(0) },
        drop(1),
        drop(10),
    ])
    .unwrap();
}

#[test]
fn typed_foreign_buffer_context_rejects_but_legacy_untyped_buffer_is_valid() {
    let owner = shape();
    assert_eq!(
        check(vec![
            allocate(0, owner.clone()),
            allocate(10, shape().field(0).unwrap()),
            replace(0, 1, &[0], Some(10))
        ])
        .unwrap_err()
        .code,
        "O107"
    );
    check(vec![
        allocate(0, owner),
        Op::Allocate {
            place: Place(10),
            region: Region(0),
            capabilities: khan::ownership::Capabilities {
                transfer: true,
                share: true,
            },
        },
        replace(0, 1, &[0], Some(10)),
        drop(1),
    ])
    .unwrap();
}
#[test]
fn init_cannot_erase_failed_write_retained_allocations_or_partially_present_subtree() {
    let owner = shape();
    let leaf = owner.field(0).unwrap();
    let project = Op::Project {
        from: Place(0),
        to: Place(20),
        field: 0,
        loan: LoanId(0),
        kind: LoanKind::Exclusive,
        region: Region(0),
    };
    assert_eq!(
        check(vec![
            allocate(0, owner.clone()),
            project,
            Op::Submit {
                job: JobId(0),
                reads: vec![],
                writes: vec![Place(20)]
            },
            Op::EndProjection { place: Place(20) },
            Op::Fail {
                job: JobId(0),
                completion_known: true
            },
            allocate(10, leaf),
            init(0, 1, &[0], Some(10))
        ])
        .unwrap_err()
        .code,
        "O103"
    );
    let pair = owner.field(1).unwrap();
    assert_eq!(
        check(vec![
            allocate(0, owner),
            take(0, 1, &[1, 0], Some(10)),
            allocate(11, pair),
            init(1, 2, &[1], Some(11))
        ])
        .unwrap_err()
        .code,
        "O103"
    );
}
#[test]
fn extraction_must_reserve_an_additional_independent_aggregate_obligation() {
    let owner = shape();
    let pair = owner.field(1).unwrap();
    let mut operations = vec![];
    for p in 10..=12 {
        operations.extend([
            allocate(p, pair.clone()),
            take(p, p, &[0], Some(30)),
            take(p, p, &[1], Some(31)),
            drop(30),
            drop(31),
        ]);
    }
    operations.extend([
        allocate(0, owner),
        take(0, 1, &[1], Some(20)),
        drop(20),
        drop(1),
        drop(10),
        drop(11),
        drop(12),
    ]);
    // Empty partial parents occupy three real root obligations but no buffers.
    assert_eq!(
        verify(
            &program(operations.clone()),
            &VerificationLimits {
                max_live_resources: 4,
                ..Default::default()
            }
        )
        .unwrap_err()
        .code,
        "O300"
    );
    verify(
        &program(operations),
        &VerificationLimits {
            max_live_resources: 5,
            ..Default::default()
        },
    )
    .unwrap();
}
#[test]
fn path_installation_cannot_change_region_or_consume_borrowed_parent() {
    let owner = shape();
    let leaf = owner.field(0).unwrap();
    assert_eq!(
        check(vec![
            allocate(0, owner.clone()),
            Op::BeginRegion { region: Region(1) },
            Op::AllocateTyped {
                place: Place(10),
                region: Region(1),
                shape: leaf
            },
            replace(0, 1, &[0], Some(10))
        ])
        .unwrap_err()
        .code,
        "O102"
    );
    let input = TypedInput {
        place: Place(0),
        kind: InputKind::Exclusive,
        shape: owner,
    };
    verify_with_typed_inputs(
        &program(vec![take(0, 1, &[0], Some(10))]),
        std::slice::from_ref(&input),
        &Default::default(),
    )
    .expect_err("borrowed parent must be fully restored before return");
    verify_with_typed_inputs(
        &program(vec![take(0, 1, &[0], Some(10)), init(1, 2, &[0], Some(10))]),
        std::slice::from_ref(&input),
        &Default::default(),
    )
    .expect("exclusive partial mutation must preserve the restored caller owner");
}

#[test]
fn ordinary_reinitialize_cannot_resurrect_taken_owned_copy_or_empty_fields() {
    for (path, child) in [(vec![0], Some(10)), (vec![3], None), (vec![4], None)] {
        let mut ops = vec![allocate(0, shape()), take(0, 1, &path, child)];
        if let Some(child) = child {
            ops.push(drop(child));
        }
        ops.push(Op::Reinitialize { place: Place(1) });
        ops.push(read(1, &[]));
        ops.push(drop(1));
        assert_eq!(check(ops).unwrap_err().code, "O104");
    }
}
#[test]
fn failed_copy_write_is_present_uninitialized_storage_not_a_genuine_init_hole() {
    let owner = shape();
    let prefix = vec![
        allocate(0, owner),
        Op::Project {
            from: Place(0),
            to: Place(20),
            field: 3,
            loan: LoanId(0),
            kind: LoanKind::Exclusive,
            region: Region(0),
        },
        Op::Submit {
            job: JobId(0),
            reads: vec![],
            writes: vec![Place(20)],
        },
        Op::EndProjection { place: Place(20) },
        Op::Fail {
            job: JobId(0),
            completion_known: true,
        },
    ];
    let mut invalid = prefix.clone();
    invalid.extend([init(0, 1, &[3], None), drop(1)]);
    assert_eq!(check(invalid).unwrap_err().code, "O103");
    let mut valid = prefix;
    valid.extend([Op::Reinitialize { place: Place(0) }, read(0, &[]), drop(0)]);
    check(valid).unwrap();
}

#[test]
fn copy_and_empty_replacement_use_initialized_storage_without_resource_aliases() {
    check(vec![
        allocate(0, shape()),
        replace(0, 1, &[3], None),
        replace(1, 2, &[4], None),
        read(2, &[]),
        drop(2),
    ])
    .unwrap();
}
#[test]
fn full_record_pack_cannot_consume_a_partial_constituent() {
    let owner = shape();
    let pair = owner.field(1).unwrap();
    let leaf = owner.field(0).unwrap();
    assert_eq!(
        check(vec![
            allocate(0, pair),
            take(0, 1, &[0], Some(10)),
            allocate(11, leaf.clone()),
            allocate(12, leaf),
            Op::Pack {
                place: Place(2),
                region: Region(0),
                shape: owner,
                fields: vec![(0, Place(11)), (1, Place(1)), (2, Place(12))]
            }
        ])
        .unwrap_err()
        .code,
        "O104"
    );
}
#[test]
fn maximum_depth_take_and_reinstall_run_on_normal_thread_with_original_limits() {
    let mut raw = RawTypeTable::legacy();
    let mut child = 5;
    for depth in 0..255 {
        let next = raw.types.len();
        raw.types.push(TypeDefinition::Record {
            identity: NominalIdentity {
                source_digest: [72; 32],
                declaration: format!("D{depth}"),
                arguments: vec![],
            },
            fields: vec![Field {
                name: "child".into(),
                ty: child,
            }],
        });
        child = next;
    }
    let context = TypeContext::validate(&raw, &Default::default()).unwrap();
    let owner = context
        .ownership_shape(Type::Defined(child), Default::default())
        .unwrap();
    let path = vec![0; 255];
    let operations = vec![
        allocate(0, owner),
        take(0, 1, &path, Some(10)),
        init(1, 2, &path, Some(10)),
        read(2, &[]),
        drop(2),
    ];
    check(operations.clone()).unwrap();
    assert_eq!(
        verify(
            &program(operations),
            &VerificationLimits {
                max_operations: 5000,
                ..Default::default()
            }
        )
        .unwrap_err()
        .code,
        "O300"
    );
}
#[test]
fn loop_backedge_cannot_alpha_rename_new_replacement_allocations() {
    let owner = shape();
    let leaf = owner.field(0).unwrap();
    let p = OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            BasicBlock {
                id: BlockId(0),
                operations: vec![allocate(0, owner)],
                terminator: Terminator::Goto(BlockId(1)),
            },
            BasicBlock {
                id: BlockId(1),
                operations: vec![],
                terminator: Terminator::Branch {
                    then_block: BlockId(2),
                    else_block: BlockId(3),
                },
            },
            BasicBlock {
                id: BlockId(2),
                operations: vec![allocate(10, leaf), replace(0, 0, &[0], Some(10))],
                terminator: Terminator::Goto(BlockId(1)),
            },
            BasicBlock {
                id: BlockId(3),
                operations: vec![drop(0)],
                terminator: Terminator::Return,
            },
        ],
    };
    assert_eq!(verify(&p, &Default::default()).unwrap_err().code, "O200");
}
