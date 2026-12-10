use khan::ast::Type;
use khan::ownership::{
    self, AccessKind, BasicBlock, BlockId, LoanId, LoanKind, Op, OwnershipProgram, Place, Region,
    Terminator, VariantGuardId, VariantPathAction,
};
use khan::type_context::{
    Field, InitializedPaths, NominalIdentity, OwnershipShape, OwnershipShapeLimits, PathBudget,
    PathLimits, RawTypeTable, TypeContext, TypeDefinition, Variant,
};

fn context() -> TypeContext {
    let mut raw = RawTypeTable::legacy();
    raw.types.push(TypeDefinition::TaggedUnion {
        identity: NominalIdentity {
            source_digest: [91; 32],
            declaration: "Choice".into(),
            arguments: vec![],
        },
        variants: vec![
            Variant {
                name: "Pair".into(),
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
            },
            Variant {
                name: "Single".into(),
                fields: vec![Field {
                    name: "only".into(),
                    ty: 5,
                }],
            },
            Variant {
                name: "Empty".into(),
                fields: vec![],
            },
            Variant {
                name: "Copy".into(),
                fields: vec![Field {
                    name: "number".into(),
                    ty: 0,
                }],
            },
        ],
    });
    TypeContext::validate(&raw, &Default::default()).unwrap()
}
fn active(context: &TypeContext, tag: usize) -> OwnershipShape {
    context
        .active_variant_shape(Type::Defined(6), tag, Default::default())
        .unwrap()
}
fn program(operations: Vec<Op>) -> OwnershipProgram {
    let mut expanded = Vec::new();
    let mut guard = 0;
    for operation in operations {
        let payload = match &operation {
            Op::PathTake {
                parent_in,
                parent_out,
                field_out,
                path,
            } => Some((
                *parent_in,
                path.clone(),
                VariantPathAction::Take {
                    parent_out: *parent_out,
                    field_out: *field_out,
                },
            )),
            Op::PathInit {
                parent_in,
                parent_out,
                incoming,
                path,
            } => Some((
                *parent_in,
                path.clone(),
                VariantPathAction::Init {
                    parent_out: *parent_out,
                    incoming: *incoming,
                },
            )),
            Op::PathReplace {
                parent_in,
                parent_out,
                incoming,
                path,
            } => Some((
                *parent_in,
                path.clone(),
                VariantPathAction::Replace {
                    parent_out: *parent_out,
                    incoming: *incoming,
                },
            )),
            Op::AccessPath { place, path, kind } => {
                Some((*place, path.clone(), VariantPathAction::Access(*kind)))
            }
            _ => None,
        };
        if let Some((parent, path, action)) = payload {
            let receipt = VariantGuardId(guard);
            guard += 1;
            expanded.push(Op::VariantRefine {
                place: parent,
                variant: 0,
                guard: receipt,
            });
            expanded.push(Op::VariantPath {
                parent,
                guard: receipt,
                path,
                action,
            });
            expanded.push(Op::VariantEnd { guard: receipt });
        } else {
            if let Op::Project { from, .. } = &operation {
                let receipt = VariantGuardId(guard);
                guard += 1;
                expanded.push(Op::VariantRefine {
                    place: *from,
                    variant: 0,
                    guard: receipt,
                });
            }
            expanded.push(operation);
        }
    }
    OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![BasicBlock {
            id: BlockId(0),
            operations: expanded,
            terminator: Terminator::Return,
        }],
    }
}
fn new(place: u32) -> Op {
    Op::Allocate {
        place: Place(place),
        region: Region(0),
        capabilities: ownership::Capabilities {
            transfer: true,
            share: true,
        },
    }
}
fn pack(shape: OwnershipShape, fields: Vec<(usize, Place)>) -> Op {
    Op::VariantPack {
        place: Place(2),
        region: Region(0),
        shape,
        fields,
    }
}
fn pair(context: &TypeContext) -> Vec<Op> {
    vec![
        new(0),
        new(1),
        pack(active(context, 0), vec![(0, Place(0)), (1, Place(1))]),
    ]
}

#[test]
fn active_shapes_expand_only_selected_leaves_and_keep_nominal_identity() {
    let context = context();
    assert!(
        context
            .ownership_shape(Type::Defined(6), Default::default())
            .is_err()
    );
    let pair = active(&context, 0);
    let single = active(&context, 1);
    let empty = active(&context, 2);
    assert_eq!(pair.ground_type(), Type::Defined(6));
    assert_eq!(pair.active_variant(), Some(0));
    assert_eq!(pair.leaf_paths(), vec![vec![0], vec![1]]);
    assert_eq!(single.leaf_paths(), vec![vec![0]]);
    assert_eq!(empty.leaf_count(), 0);
    assert!(empty.leaf_paths().is_empty());
    assert!(
        !empty.is_copy(),
        "empty active case retains the affine union contract"
    );
    assert_ne!(pair, single);
    assert_eq!(pair.canonical_hash(), single.canonical_hash());
    assert!(!pair.is_record());
    assert!(pair.is_product());
    assert!(
        context
            .active_variant_shape(Type::Defined(6), 99, Default::default())
            .is_err()
    );
    assert!(
        context
            .active_variant_shape(Type::BufferI64, 0, Default::default())
            .is_err()
    );
}

#[test]
fn active_arm_bound_is_maximum_not_sum_and_inactive_arm_is_still_validated() {
    let context = context();
    let two = OwnershipShapeLimits {
        max_leaves: 2,
        ..Default::default()
    };
    assert!(
        context
            .active_variant_shape(Type::Defined(6), 0, two)
            .is_ok()
    );
    let one = OwnershipShapeLimits {
        max_leaves: 1,
        ..Default::default()
    };
    assert!(
        context
            .active_variant_shape(Type::Defined(6), 2, one)
            .is_err()
    );
    assert!(
        context
            .active_variant_shape(
                Type::Defined(6),
                0,
                OwnershipShapeLimits {
                    max_edges: 4,
                    ..Default::default()
                }
            )
            .is_err()
    );
}

#[test]
fn initialized_copy_holes_are_active_path_state_and_cross_tag_paths_fail() {
    let context = context();
    let shape = active(&context, 0);
    let mut budget = PathBudget::new(PathLimits::default()).unwrap();
    let full = InitializedPaths::new(shape.clone(), true, &mut budget).unwrap();
    let marker = shape.record_path(&[2], &mut budget).unwrap();
    let hole = full.with_path(&marker, false, &mut budget).unwrap();
    assert!(!hole.is_initialized(&marker, &mut budget).unwrap());
    assert!(
        hole.is_initialized(&shape.record_path(&[0], &mut budget).unwrap(), &mut budget)
            .unwrap()
    );
    let foreign = active(&context, 1).record_path(&[0], &mut budget).unwrap();
    assert!(hole.is_initialized(&foreign, &mut budget).is_err());
    let same = hole.with_path(&marker, true, &mut budget).unwrap();
    assert!(same.semantic_equal(&full, &mut budget).unwrap());
}

#[test]
fn actual_kernel_construct_take_first_and_all_preserves_real_parent() {
    let context = context();
    let mut ops = pair(&context);
    ops.extend([
        Op::CheckActiveVariant {
            place: Place(2),
            variant: 0,
        },
        Op::PathTake {
            parent_in: Place(2),
            parent_out: Place(3),
            field_out: Some(Place(4)),
            path: vec![0],
        },
        Op::CheckActiveVariant {
            place: Place(3),
            variant: 0,
        },
        Op::AccessPath {
            place: Place(3),
            path: vec![1],
            kind: AccessKind::Read,
        },
        Op::PathTake {
            parent_in: Place(3),
            parent_out: Place(5),
            field_out: Some(Place(6)),
            path: vec![1],
        },
        Op::AccessPath {
            place: Place(5),
            path: vec![2],
            kind: AccessKind::Read,
        },
        Op::Drop { place: Place(5) },
        Op::Drop { place: Place(4) },
        Op::Drop { place: Place(6) },
    ]);
    let proof = ownership::verify(&program(ops), &Default::default()).unwrap();
    assert_eq!(proof.exit_summaries()[0].retained_allocations, 0);
}

#[test]
fn active_empty_and_copy_payload_roots_move_and_drop_without_fake_leaf() {
    let context = context();
    for tag in [2, 3] {
        let mut ops = vec![
            pack(active(&context, tag), vec![]),
            Op::Move {
                from: Place(2),
                to: Place(3),
            },
            Op::CheckActiveVariant {
                place: Place(3),
                variant: tag,
            },
        ];
        if tag == 3 {
            ops.push(Op::VariantRefine {
                place: Place(3),
                variant: 3,
                guard: VariantGuardId(50),
            });
            ops.push(Op::VariantPath {
                parent: Place(3),
                guard: VariantGuardId(50),
                path: vec![0],
                action: VariantPathAction::Take {
                    parent_out: Place(4),
                    field_out: None,
                },
            });
            ops.push(Op::Drop { place: Place(4) });
        } else {
            ops.push(Op::Drop { place: Place(3) });
        }
        ownership::verify(&program(ops), &Default::default()).unwrap();
    }
}

#[test]
fn wrong_tag_ordinary_record_pack_and_duplicate_payload_owner_reject() {
    let context = context();
    let mut wrong = pair(&context);
    wrong.push(Op::CheckActiveVariant {
        place: Place(2),
        variant: 1,
    });
    assert_eq!(
        ownership::verify(&program(wrong), &Default::default())
            .unwrap_err()
            .code,
        "O107"
    );
    let record = vec![
        new(0),
        new(1),
        Op::Pack {
            place: Place(2),
            region: Region(0),
            shape: active(&context, 0),
            fields: vec![(0, Place(0)), (1, Place(1))],
        },
    ];
    assert_eq!(
        ownership::verify(&program(record), &Default::default())
            .unwrap_err()
            .code,
        "O107"
    );
    let dup = vec![
        new(0),
        pack(active(&context, 0), vec![(0, Place(0)), (1, Place(0))]),
    ];
    assert_eq!(
        ownership::verify(&program(dup), &Default::default())
            .unwrap_err()
            .code,
        "O103"
    );
}

#[test]
fn payload_loans_allow_disjoint_take_but_exclude_whole_move_and_overlap() {
    let context = context();
    let projection = Op::Project {
        from: Place(2),
        to: Place(8),
        field: 1,
        loan: LoanId(0),
        kind: LoanKind::Shared,
        region: Region(0),
    };
    let mut valid = pair(&context);
    valid.push(projection.clone());
    valid.extend([
        Op::PathTake {
            parent_in: Place(2),
            parent_out: Place(3),
            field_out: Some(Place(4)),
            path: vec![0],
        },
        Op::Access {
            place: Place(8),
            kind: AccessKind::Read,
        },
        Op::EndProjection { place: Place(8) },
        Op::Drop { place: Place(3) },
        Op::Drop { place: Place(4) },
    ]);
    ownership::verify(&program(valid), &Default::default()).unwrap();
    for op in [
        Op::Move {
            from: Place(2),
            to: Place(3),
        },
        Op::PathTake {
            parent_in: Place(2),
            parent_out: Place(3),
            field_out: Some(Place(4)),
            path: vec![1],
        },
    ] {
        let mut invalid = pair(&context);
        invalid.extend([projection.clone(), op]);
        assert_eq!(
            ownership::verify(&program(invalid), &Default::default())
                .unwrap_err()
                .code,
            "O101"
        );
    }
}

#[test]
fn partial_active_payload_cannot_return_and_taken_field_cannot_be_read() {
    let context = context();
    let take = Op::PathTake {
        parent_in: Place(2),
        parent_out: Place(3),
        field_out: Some(Place(4)),
        path: vec![0],
    };
    for op in [
        Op::TransferOut { place: Place(3) },
        Op::AccessPath {
            place: Place(3),
            path: vec![0],
            kind: AccessKind::Read,
        },
    ] {
        let mut ops = pair(&context);
        ops.extend([take.clone(), op]);
        assert_eq!(
            ownership::verify(&program(ops), &Default::default())
                .unwrap_err()
                .code,
            "O104"
        );
    }
}

#[test]
fn payload_init_and_replace_use_actual_partial_kernel() {
    let context = context();
    let mut ops = pair(&context);
    ops.extend([
        Op::PathTake {
            parent_in: Place(2),
            parent_out: Place(3),
            field_out: Some(Place(4)),
            path: vec![0],
        },
        Op::PathInit {
            parent_in: Place(3),
            parent_out: Place(5),
            incoming: Some(Place(4)),
            path: vec![0],
        },
        new(6),
        Op::PathReplace {
            parent_in: Place(5),
            parent_out: Place(7),
            incoming: Some(Place(6)),
            path: vec![1],
        },
        Op::CheckActiveVariant {
            place: Place(7),
            variant: 0,
        },
        Op::Drop { place: Place(7) },
    ]);
    ownership::verify(&program(ops), &Default::default()).unwrap();
}

#[test]
fn unrefined_record_path_and_missing_or_stale_receipt_reject() {
    let context = context();
    let raw = |ops| OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![BasicBlock {
            id: BlockId(0),
            operations: ops,
            terminator: Terminator::Return,
        }],
    };
    let mut missing = pair(&context);
    missing.push(Op::VariantPath {
        parent: Place(2),
        guard: VariantGuardId(0),
        path: vec![0],
        action: VariantPathAction::Access(AccessKind::Read),
    });
    assert_eq!(
        ownership::verify(&raw(missing), &Default::default())
            .unwrap_err()
            .code,
        "O107"
    );
    let mut ordinary = pair(&context);
    ordinary.push(Op::AccessPath {
        place: Place(2),
        path: vec![0],
        kind: AccessKind::Read,
    });
    assert_eq!(
        ownership::verify(&raw(ordinary), &Default::default())
            .unwrap_err()
            .code,
        "O107"
    );
    let mut stale = pair(&context);
    stale.extend([
        Op::VariantRefine {
            place: Place(2),
            variant: 0,
            guard: VariantGuardId(0),
        },
        Op::VariantPath {
            parent: Place(2),
            guard: VariantGuardId(0),
            path: vec![0],
            action: VariantPathAction::Take {
                parent_out: Place(3),
                field_out: Some(Place(4)),
            },
        },
        Op::VariantPath {
            parent: Place(3),
            guard: VariantGuardId(0),
            path: vec![1],
            action: VariantPathAction::Access(AccessKind::Read),
        },
    ]);
    assert_eq!(
        ownership::verify(&raw(stale), &Default::default())
            .unwrap_err()
            .code,
        "O107"
    );
}

#[test]
fn owning_union_unknown_input_dispatches_all_different_leaf_counts() {
    let context = context();
    let shape = context
        .union_ownership_shape(Type::Defined(6), Default::default())
        .unwrap();
    assert_eq!(shape.max_leaf_count(), 2);
    let switch = Terminator::VariantSwitch {
        place: Place(0),
        cases: (0..4).map(|tag| (tag, BlockId(tag as u32 + 1))).collect(),
    };
    let mut blocks = vec![BasicBlock {
        id: BlockId(0),
        operations: vec![],
        terminator: switch,
    }];
    for tag in 0..4 {
        blocks.push(BasicBlock {
            id: BlockId(tag as u32 + 1),
            operations: vec![
                Op::VariantRefine {
                    place: Place(0),
                    variant: tag,
                    guard: VariantGuardId(tag as u32),
                },
                Op::VariantEnd {
                    guard: VariantGuardId(tag as u32),
                },
                Op::Drop { place: Place(0) },
            ],
            terminator: Terminator::Return,
        });
    }
    let program = OwnershipProgram {
        entry: BlockId(0),
        blocks,
    };
    let input = ownership::TypedUnionInput {
        place: Place(0),
        kind: ownership::InputKind::Owned,
        shape,
    };
    let proof = ownership::verify_with_variant_inputs(
        &program,
        &[],
        std::slice::from_ref(&input),
        &Default::default(),
    )
    .unwrap();
    assert_eq!(proof.variant_inputs(), &[input]);
    assert_eq!(proof.exit_summaries().len(), 4);
    assert!(
        proof
            .exit_summaries()
            .iter()
            .all(|exit| exit.retained_allocations == 0)
    );
    let mut omitted = program.clone();
    let Terminator::VariantSwitch { cases, .. } = &mut omitted.blocks[0].terminator else {
        unreachable!()
    };
    cases.pop();
    assert_eq!(
        ownership::verify_with_variant_inputs(
            &omitted,
            &[],
            proof.variant_inputs(),
            &Default::default()
        )
        .unwrap_err()
        .code,
        "O107"
    );
}

#[test]
fn ordinary_boolean_branch_cannot_refine_unknown_union_input() {
    let context = context();
    let shape = context
        .union_ownership_shape(Type::Defined(6), Default::default())
        .unwrap();
    let input = ownership::TypedUnionInput {
        place: Place(0),
        kind: ownership::InputKind::Owned,
        shape,
    };
    let program = OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            BasicBlock {
                id: BlockId(0),
                operations: vec![],
                terminator: Terminator::Branch {
                    then_block: BlockId(1),
                    else_block: BlockId(2),
                },
            },
            BasicBlock {
                id: BlockId(1),
                operations: vec![
                    Op::VariantRefine {
                        place: Place(0),
                        variant: 0,
                        guard: VariantGuardId(0),
                    },
                    Op::Drop { place: Place(0) },
                ],
                terminator: Terminator::Return,
            },
            BasicBlock {
                id: BlockId(2),
                operations: vec![Op::Drop { place: Place(0) }],
                terminator: Terminator::Return,
            },
        ],
    };
    assert_eq!(
        ownership::verify_with_variant_inputs(&program, &[], &[input], &Default::default())
            .unwrap_err()
            .code,
        "O107"
    );
}

#[test]
fn variant_call_result_keeps_closed_sum_until_real_tag_dispatch() {
    let context = context();
    let shape = context
        .union_ownership_shape(Type::Defined(6), Default::default())
        .unwrap();
    let mut blocks = vec![BasicBlock {
        id: BlockId(0),
        operations: vec![
            new(10),
            Op::CallBoundaryVariants {
                ordinary_results: Vec::new(),
                callee: "factory".into(),
                takes: vec![Place(10)],
                results: vec![(Place(0), shape)],
            },
        ],
        terminator: Terminator::VariantSwitch {
            place: Place(0),
            cases: (0..4).map(|tag| (tag, BlockId(tag as u32 + 1))).collect(),
        },
    }];
    for tag in 0..4 {
        blocks.push(BasicBlock {
            id: BlockId(tag as u32 + 1),
            operations: vec![
                Op::CheckActiveVariant {
                    place: Place(0),
                    variant: tag,
                },
                Op::Drop { place: Place(0) },
            ],
            terminator: Terminator::Return,
        });
    }
    ownership::verify(
        &OwnershipProgram {
            entry: BlockId(0),
            blocks,
        },
        &Default::default(),
    )
    .unwrap();
}

#[test]
fn different_active_cases_rejoin_as_a_sum_and_cleanup_without_flattening() {
    let context = context();
    let input = ownership::TypedUnionInput {
        place: Place(0),
        kind: ownership::InputKind::Owned,
        shape: context
            .union_ownership_shape(Type::Defined(6), Default::default())
            .unwrap(),
    };
    let mut blocks = vec![BasicBlock {
        id: BlockId(0),
        operations: vec![],
        terminator: Terminator::VariantSwitch {
            place: Place(0),
            cases: (0..4).map(|tag| (tag, BlockId(tag as u32 + 1))).collect(),
        },
    }];
    for tag in 0..4 {
        blocks.push(BasicBlock {
            id: BlockId(tag as u32 + 1),
            operations: vec![Op::CheckActiveVariant {
                place: Place(0),
                variant: tag,
            }],
            terminator: Terminator::Goto(BlockId(5)),
        });
    }
    blocks.push(BasicBlock {
        id: BlockId(5),
        operations: vec![Op::Drop { place: Place(0) }],
        terminator: Terminator::Return,
    });
    let proof = ownership::verify_with_variant_inputs(
        &OwnershipProgram {
            entry: BlockId(0),
            blocks,
        },
        &[],
        &[input],
        &Default::default(),
    )
    .unwrap();
    assert_eq!(proof.exit_summaries()[0].retained_allocations, 0);
}

#[test]
fn refined_owned_record_payload_supports_nested_loan_and_copy_reads() {
    let mut raw = RawTypeTable::legacy();
    raw.types.push(TypeDefinition::Record {
        identity: NominalIdentity {
            source_digest: [92; 32],
            declaration: "Payload".into(),
            arguments: vec![],
        },
        fields: vec![
            Field {
                name: "buffer".into(),
                ty: 5,
            },
            Field {
                name: "marker".into(),
                ty: 0,
            },
        ],
    });
    raw.types.push(TypeDefinition::TaggedUnion {
        identity: NominalIdentity {
            source_digest: [92; 32],
            declaration: "E".into(),
            arguments: vec![],
        },
        variants: vec![
            Variant {
                name: "Owned".into(),
                fields: vec![Field {
                    name: "payload".into(),
                    ty: 6,
                }],
            },
            Variant {
                name: "Empty".into(),
                fields: vec![],
            },
        ],
    });
    let context = TypeContext::validate(&raw, &Default::default()).unwrap();
    let shape = context
        .active_variant_shape(Type::Defined(7), 0, Default::default())
        .unwrap();
    let ops = vec![
        new(0),
        Op::Pack {
            place: Place(1),
            region: Region(0),
            shape: context
                .ownership_shape(Type::Defined(6), Default::default())
                .unwrap(),
            fields: vec![(0, Place(0))],
        },
        Op::VariantPack {
            place: Place(2),
            region: Region(0),
            shape,
            fields: vec![(0, Place(1))],
        },
        Op::VariantRefine {
            place: Place(2),
            variant: 0,
            guard: VariantGuardId(0),
        },
        Op::Project {
            from: Place(2),
            to: Place(8),
            field: 0,
            loan: LoanId(0),
            kind: LoanKind::Shared,
            region: Region(0),
        },
        Op::AccessPath {
            place: Place(8),
            path: vec![1],
            kind: AccessKind::Read,
        },
        Op::Project {
            from: Place(8),
            to: Place(9),
            field: 0,
            loan: LoanId(1),
            kind: LoanKind::Shared,
            region: Region(0),
        },
        Op::Access {
            place: Place(9),
            kind: AccessKind::Read,
        },
        Op::EndProjection { place: Place(9) },
        Op::EndProjection { place: Place(8) },
        Op::VariantEnd {
            guard: VariantGuardId(0),
        },
        Op::Drop { place: Place(2) },
    ];
    let program = OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![BasicBlock {
            id: BlockId(0),
            operations: ops,
            terminator: Terminator::Return,
        }],
    };
    ownership::verify(&program, &Default::default()).unwrap();
}
