use khan::ast::{InterfaceSort, Type};
use khan::ownership::*;
use khan::type_context::{
    Field, NominalIdentity, OwnershipShape, RawTypeTable, TypeContext, TypeContextLimits,
    TypeDefinition, UnionOwnershipShape, Variant,
};
fn shapes() -> (OwnershipShape, OwnershipShape, OwnershipShape) {
    let mut raw = RawTypeTable::legacy();
    for (name, fields) in [
        (
            "Pair",
            vec![
                Field {
                    name: "left".into(),
                    ty: 5,
                },
                Field {
                    name: "right".into(),
                    ty: 5,
                },
            ],
        ),
        (
            "Outer",
            vec![Field {
                name: "pair".into(),
                ty: 6,
            }],
        ),
    ] {
        raw.types.push(TypeDefinition::Record {
            identity: NominalIdentity {
                source_digest: [1; 32],
                declaration: name.into(),
                arguments: vec![],
            },
            fields,
        });
    }
    let c = TypeContext::validate(&raw, &TypeContextLimits::default()).unwrap();
    (
        c.ownership_shape(Type::BufferI64, Default::default())
            .unwrap(),
        c.ownership_shape(Type::Defined(6), Default::default())
            .unwrap(),
        c.ownership_shape(Type::Defined(7), Default::default())
            .unwrap(),
    )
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
fn setup(pair: OwnershipShape) -> Vec<Op> {
    vec![
        Op::Allocate {
            place: Place(0),
            region: Region(0),
            capabilities: Capabilities {
                transfer: true,
                share: true,
            },
        },
        Op::Allocate {
            place: Place(1),
            region: Region(0),
            capabilities: Capabilities {
                transfer: true,
                share: true,
            },
        },
        Op::Pack {
            place: Place(2),
            region: Region(0),
            shape: pair,
            fields: vec![(0, Place(0)), (1, Place(1))],
        },
    ]
}
#[test]
fn pack_move_drop_consumes_all_leaves() {
    let (_, pair, outer) = shapes();
    let mut ops = setup(pair);
    ops.extend([
        Op::Pack {
            place: Place(3),
            region: Region(0),
            shape: outer,
            fields: vec![(0, Place(2))],
        },
        Op::Move {
            from: Place(3),
            to: Place(4),
        },
        Op::Drop { place: Place(4) },
    ]);
    let proof = verify(&program(ops), &Default::default()).unwrap();
    assert_eq!(proof.exit_summaries()[0].retained_allocations, 0);
}
#[test]
fn duplicate_child_cannot_create_composite() {
    let (_, pair, _) = shapes();
    let mut ops = setup(pair.clone());
    ops.truncate(2);
    ops.push(Op::Pack {
        place: Place(2),
        region: Region(0),
        shape: pair,
        fields: vec![(0, Place(0)), (1, Place(0))],
    });
    assert_eq!(
        verify(&program(ops), &Default::default()).unwrap_err().code,
        "O103"
    );
}
#[test]
fn nested_view_reborrow_restores_parent() {
    let (_, pair, outer) = shapes();
    let mut ops = setup(pair);
    ops.extend([
        Op::Pack {
            place: Place(3),
            region: Region(0),
            shape: outer,
            fields: vec![(0, Place(2))],
        },
        Op::BeginRegion { region: Region(1) },
        Op::Project {
            from: Place(3),
            to: Place(4),
            field: 0,
            loan: LoanId(0),
            kind: LoanKind::Exclusive,
            region: Region(1),
        },
        Op::Project {
            from: Place(4),
            to: Place(5),
            field: 0,
            loan: LoanId(1),
            kind: LoanKind::Exclusive,
            region: Region(1),
        },
        Op::Borrow {
            place: Place(5),
            loan: LoanId(2),
            kind: LoanKind::Shared,
            region: Region(1),
        },
        Op::AccessLoan {
            loan: LoanId(2),
            kind: AccessKind::Read,
        },
        Op::EndLoan { loan: LoanId(2) },
        Op::Access {
            place: Place(5),
            kind: AccessKind::Write,
        },
        Op::EndProjection { place: Place(5) },
        Op::Access {
            place: Place(4),
            kind: AccessKind::Write,
        },
        Op::EndProjection { place: Place(4) },
        Op::EndRegion { region: Region(1) },
        Op::Drop { place: Place(3) },
    ]);
    verify(&program(ops), &Default::default()).unwrap();
}
#[test]
fn parent_is_suspended_while_exclusive_child_lives() {
    let (_, pair, _) = shapes();
    let mut ops = setup(pair);
    ops.extend([
        Op::Project {
            from: Place(2),
            to: Place(3),
            field: 0,
            loan: LoanId(0),
            kind: LoanKind::Exclusive,
            region: Region(0),
        },
        Op::Borrow {
            place: Place(3),
            loan: LoanId(1),
            kind: LoanKind::Exclusive,
            region: Region(0),
        },
        Op::Access {
            place: Place(3),
            kind: AccessKind::Read,
        },
    ]);
    assert_eq!(
        verify(&program(ops), &Default::default()).unwrap_err().code,
        "O101"
    );
}
#[test]
fn typed_borrowed_inputs_never_become_owner() {
    let (_, pair, _) = shapes();
    let inputs = [TypedInput {
        place: Place(0),
        kind: InputKind::Shared,
        shape: pair,
    }];
    assert_eq!(
        verify_with_typed_inputs(
            &program(vec![Op::Move {
                from: Place(0),
                to: Place(1)
            }]),
            &inputs,
            &Default::default()
        )
        .unwrap_err()
        .code,
        "O107"
    );
    let p = verify_with_typed_inputs(
        &program(vec![Op::Access {
            place: Place(0),
            kind: AccessKind::Read,
        }]),
        &inputs,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(p.exit_summaries()[0].retained_allocations, 0);
}
#[test]
fn typed_results_create_exact_leaf_contract() {
    let (_, pair, _) = shapes();
    let ops = vec![
        Op::CallBoundaryTyped {
            callee: "factory".into(),
            takes: vec![],
            results: vec![(Place(0), pair)],
        },
        Op::TransferOut { place: Place(0) },
    ];
    let p = verify(&program(ops), &Default::default()).unwrap();
    assert_eq!(p.exit_summaries()[0].returned_allocations, 2);
}
#[test]
fn cross_context_pack_is_rejected() {
    let (_, pair, outer) = shapes();
    let (_, foreign, _) = shapes();
    assert_eq!(pair.canonical_hash(), foreign.canonical_hash());
    let ops = vec![
        Op::AllocateTyped {
            place: Place(0),
            region: Region(0),
            shape: foreign,
        },
        Op::Pack {
            place: Place(1),
            region: Region(0),
            shape: outer,
            fields: vec![(0, Place(0))],
        },
    ];
    assert_eq!(
        verify(&program(ops), &Default::default()).unwrap_err().code,
        "O107"
    );
}

#[test]
fn projected_owner_cannot_move_drop_transfer_or_pack() {
    let (_, pair, _) = shapes();
    for tail in [
        Op::Move {
            from: Place(3),
            to: Place(4),
        },
        Op::Drop { place: Place(3) },
        Op::TransferOut { place: Place(3) },
        Op::Pack {
            place: Place(4),
            region: Region(0),
            shape: pair.clone(),
            fields: vec![(0, Place(3)), (1, Place(3))],
        },
    ] {
        let mut ops = setup(pair.clone());
        ops.push(Op::Project {
            from: Place(2),
            to: Place(3),
            field: 0,
            loan: LoanId(0),
            kind: LoanKind::Shared,
            region: Region(0),
        });
        ops.push(tail);
        assert_eq!(
            verify(&program(ops), &Default::default()).unwrap_err().code,
            "O107"
        );
    }
}
#[test]
fn projection_cannot_escalate_permission_or_outlive_parent() {
    let (_, pair, _) = shapes();
    let prefix = |kind| {
        let mut ops = setup(pair.clone());
        ops.extend([
            Op::BeginRegion { region: Region(1) },
            Op::Project {
                from: Place(2),
                to: Place(3),
                field: 0,
                loan: LoanId(0),
                kind,
                region: Region(1),
            },
        ]);
        ops
    };
    let mut ops = prefix(LoanKind::Shared);
    ops.push(Op::Borrow {
        place: Place(3),
        loan: LoanId(1),
        kind: LoanKind::Exclusive,
        region: Region(1),
    });
    assert_eq!(
        verify(&program(ops), &Default::default()).unwrap_err().code,
        "O101"
    );
    let mut ops = prefix(LoanKind::Exclusive);
    ops.push(Op::Borrow {
        place: Place(3),
        loan: LoanId(1),
        kind: LoanKind::Shared,
        region: Region(0),
    });
    assert_eq!(
        verify(&program(ops), &Default::default()).unwrap_err().code,
        "O102"
    );
    let mut ops = prefix(LoanKind::Exclusive);
    ops.extend([
        Op::Borrow {
            place: Place(3),
            loan: LoanId(1),
            kind: LoanKind::Shared,
            region: Region(1),
        },
        Op::EndProjection { place: Place(3) },
    ]);
    assert_eq!(
        verify(&program(ops), &Default::default()).unwrap_err().code,
        "O101"
    );
}
#[test]
fn consuming_parent_is_rejected_while_projection_lives() {
    let (_, pair, _) = shapes();
    for operation in [
        Op::Move {
            from: Place(2),
            to: Place(4),
        },
        Op::Drop { place: Place(2) },
        Op::TransferOut { place: Place(2) },
    ] {
        let mut ops = setup(pair.clone());
        ops.extend([
            Op::Project {
                from: Place(2),
                to: Place(3),
                field: 0,
                loan: LoanId(0),
                kind: LoanKind::Shared,
                region: Region(0),
            },
            operation,
        ]);
        assert_eq!(
            verify(&program(ops), &Default::default()).unwrap_err().code,
            "O101"
        );
    }
}
#[test]
fn typed_call_cannot_exceed_leaf_quota_or_install_copy_result() {
    let (_, pair, _) = shapes();
    let limits = VerificationLimits {
        max_live_resources: 1,
        ..Default::default()
    };
    let ops = vec![Op::CallBoundaryTyped {
        callee: "factory".into(),
        takes: vec![],
        results: vec![(Place(0), pair.clone())],
    }];
    assert_eq!(verify(&program(ops), &limits).unwrap_err().code, "O300");
    let c = TypeContext::legacy();
    let copy = c.ownership_shape(Type::I64, Default::default()).unwrap();
    assert_eq!(
        verify(
            &program(vec![Op::CallBoundaryTyped {
                callee: "factory".into(),
                takes: vec![],
                results: vec![(Place(0), copy)]
            }]),
            &Default::default()
        )
        .unwrap_err()
        .code,
        "O107"
    );
}

fn intrinsic_outcome_context() -> TypeContext {
    let identity = |name: &str| NominalIdentity {
        source_digest: [73; 32],
        declaration: name.into(),
        arguments: vec![],
    };
    let field = |ty| Field {
        name: "value".into(),
        ty,
    };
    let mut raw = RawTypeTable::legacy();
    raw.types.extend([
        TypeDefinition::OwnedText,                    // 6
        TypeDefinition::LocalShared { payload: 6 },   // 7
        TypeDefinition::AtomicShared { payload: 6 },  // 8
        TypeDefinition::LocalUpgrade { payload: 6 },  // 9
        TypeDefinition::AtomicUpgrade { payload: 6 }, // 10
        TypeDefinition::LocalUnwrap { payload: 6 },   // 11
        TypeDefinition::AtomicUnwrap { payload: 6 },  // 12
        TypeDefinition::Record {
            // 13
            identity: identity("NestedOutcome"),
            fields: vec![field(9)],
        },
        TypeDefinition::TaggedUnion {
            // 14
            identity: identity("NestedChoice"),
            variants: vec![
                Variant {
                    name: "Nested".into(),
                    fields: vec![field(13)],
                },
                Variant {
                    name: "Ordinary".into(),
                    fields: vec![field(5)],
                },
            ],
        },
        TypeDefinition::LocalShared { payload: 9 },   // 15
        TypeDefinition::AtomicShared { payload: 10 }, // 16
        TypeDefinition::LocalWeak { payload: 9 },     // 17
        TypeDefinition::AtomicWeak { payload: 10 },   // 18
        TypeDefinition::TaggedUnion {
            // 19
            identity: identity("OpaqueHandles"),
            variants: vec![
                Variant {
                    name: "Local".into(),
                    fields: vec![
                        field(15),
                        Field {
                            name: "weak".into(),
                            ty: 17,
                        },
                    ],
                },
                Variant {
                    name: "Atomic".into(),
                    fields: vec![
                        field(16),
                        Field {
                            name: "weak".into(),
                            ty: 18,
                        },
                    ],
                },
            ],
        },
        TypeDefinition::TaggedUnion {
            // 20
            identity: identity("OrdinaryChoice"),
            variants: vec![
                Variant {
                    name: "Text".into(),
                    fields: vec![field(6)],
                },
                Variant {
                    name: "Buffer".into(),
                    fields: vec![field(5)],
                },
            ],
        },
        TypeDefinition::LocalUnwrap { payload: 9 },   // 21
        TypeDefinition::AtomicUnwrap { payload: 10 }, // 22
    ]);
    TypeContext::validate(&raw, &Default::default()).unwrap()
}

fn affine_union(context: &TypeContext, index: usize) -> UnionOwnershipShape {
    context
        .affine_union_shape(Type::Defined(index), Default::default())
        .unwrap()
}

fn assert_outcome_operation_rejected(operations: Vec<Op>) {
    let rejected = operations.len() - 1;
    let error = verify(&program(operations), &Default::default()).unwrap_err();
    assert_eq!(error.code, "O107");
    assert_eq!(error.operation, Some(rejected));
    assert!(
        error.message.contains("intrinsic shared outcome"),
        "{}",
        error.message
    );
}

#[test]
fn intrinsic_outcomes_cannot_be_allocated_or_variant_packed_in_either_family() {
    let context = intrinsic_outcome_context();
    for index in 9..=12 {
        let union = affine_union(&context, index);
        for selected in union.alternatives() {
            assert_outcome_operation_rejected(vec![Op::AllocateTyped {
                place: Place(0),
                region: Region(0),
                shape: selected.clone(),
            }]);
            let mut operations = Vec::new();
            let mut fields = Vec::new();
            for field in 0..selected.field_count() {
                let child = selected.field(field).unwrap();
                if !child.is_copy() {
                    operations.push(Op::AllocateTyped {
                        place: Place(field as u32),
                        region: Region(0),
                        shape: child,
                    });
                    fields.push((field, Place(field as u32)));
                }
            }
            operations.push(Op::VariantPack {
                place: Place(10),
                region: Region(0),
                shape: selected.clone(),
                fields,
            });
            assert_outcome_operation_rejected(operations);
        }
        for variant in 0..2 {
            let selected = union.case(variant).unwrap();
            let mut operations = Vec::new();
            let mut fields = Vec::new();
            for field in 0..selected.field_count() {
                let child = selected.field(field).unwrap();
                if !child.is_copy() {
                    operations.push(Op::AllocateTyped {
                        place: Place(field as u32),
                        region: Region(0),
                        shape: child,
                    });
                    fields.push((field, Place(field as u32)));
                }
            }
            operations.push(Op::VariantPackAlternatives {
                place: Place(10),
                region: Region(0),
                shape: union.clone(),
                variant,
                fields,
            });
            assert_outcome_operation_rejected(operations);
        }
    }
}

#[test]
fn nested_empty_outcome_cannot_enter_record_or_alternative_constructors() {
    let context = intrinsic_outcome_context();
    let union = affine_union(&context, 14);
    let nested_empty = union
        .alternatives()
        .iter()
        .filter(|shape| shape.active_variant() == Some(0))
        .map(|shape| shape.field(0).unwrap())
        .find(|record| record.field(0).unwrap().active_variant() == Some(1))
        .unwrap();
    assert_outcome_operation_rejected(vec![Op::AllocateTyped {
        place: Place(0),
        region: Region(0),
        shape: nested_empty.clone(),
    }]);
    assert_outcome_operation_rejected(vec![Op::Pack {
        place: Place(0),
        region: Region(0),
        shape: nested_empty,
        fields: vec![],
    }]);
    // A clean selected arm does not authorize a contract containing other outcomes.
    assert_outcome_operation_rejected(vec![
        Op::AllocateTyped {
            place: Place(0),
            region: Region(0),
            shape: context
                .ownership_shape(Type::BufferI64, Default::default())
                .unwrap(),
        },
        Op::VariantPackAlternatives {
            place: Place(1),
            region: Region(0),
            shape: union,
            variant: 1,
            fields: vec![(0, Place(0))],
        },
    ]);
}

#[test]
fn intrinsic_outcome_call_result_contracts_cannot_mint_owners() {
    let context = intrinsic_outcome_context();
    let buffer = context
        .ownership_shape(Type::BufferI64, Default::default())
        .unwrap();
    for index in [9, 10, 11, 12, 14, 21, 22] {
        let union = affine_union(&context, index);
        for selected in union.alternatives() {
            let mut results = vec![(Place(1), buffer.clone())];
            results.push((Place(2), selected.clone()));
            let ordinary_call = Op::CallBoundaryTyped {
                callee: "forged_outcome".into(),
                takes: vec![Place(0)],
                results: results.clone(),
            };
            let variant_call = Op::CallBoundaryVariants {
                callee: "forged_ordinary_outcome".into(),
                takes: vec![Place(0)],
                ordinary_results: results,
                results: vec![],
            };
            // NestedChoice's ordinary Buffer arm is legal as a selected shape.
            if index == 14 && selected.active_variant() == Some(1) {
                continue;
            }
            for call in [ordinary_call, variant_call] {
                assert_outcome_operation_rejected(vec![
                    Op::AllocateTyped {
                        place: Place(0),
                        region: Region(0),
                        shape: buffer.clone(),
                    },
                    call,
                ]);
            }
        }
        assert_outcome_operation_rejected(vec![
            Op::AllocateTyped {
                place: Place(0),
                region: Region(0),
                shape: buffer.clone(),
            },
            Op::CallBoundaryVariants {
                callee: "forged_variant_outcome".into(),
                takes: vec![Place(0)],
                ordinary_results: vec![(Place(1), buffer.clone())],
                results: vec![(Place(2), union)],
            },
        ]);
    }
}

#[test]
fn ordinary_and_variant_interfaces_reject_intrinsic_outcomes_before_body() {
    let context = intrinsic_outcome_context();
    for index in [9, 10, 11, 12, 14, 21, 22] {
        let union = affine_union(&context, index);
        for kind in [InputKind::Owned, InputKind::Shared, InputKind::Exclusive] {
            for selected in union.alternatives() {
                if index == 14 && selected.active_variant() == Some(1) {
                    continue;
                }
                for shape in std::iter::once(selected.clone())
                    .chain((index == 14).then(|| selected.field(0).unwrap()))
                {
                    let inputs = [TypedInput {
                        place: Place(0),
                        kind,
                        shape,
                    }];
                    for result in [
                        verify_with_typed_inputs(&program(vec![]), &inputs, &Default::default()),
                        verify_with_variant_inputs(
                            &program(vec![]),
                            &inputs,
                            &[],
                            &Default::default(),
                        ),
                    ] {
                        let error = result.unwrap_err();
                        assert_eq!(error.code, "O107");
                        assert_eq!(error.operation, None);
                        assert!(error.message.contains("intrinsic shared outcome"));
                    }
                }
            }
            let error = verify_with_variant_inputs(
                &program(vec![]),
                &[],
                &[TypedUnionInput {
                    place: Place(0),
                    kind,
                    shape: union.clone(),
                }],
                &Default::default(),
            )
            .unwrap_err();
            assert_eq!(error.code, "O107");
            assert_eq!(error.operation, None);
            assert!(error.message.contains("intrinsic shared outcome"));
        }
    }
}

#[test]
fn ordinary_unions_and_opaque_outcome_payload_handles_remain_legal() {
    let context = intrinsic_outcome_context();
    for index in [19, 20] {
        let union = affine_union(&context, index);
        for kind in [InputKind::Owned, InputKind::Shared, InputKind::Exclusive] {
            let operations = if kind == InputKind::Owned {
                vec![Op::Drop { place: Place(0) }]
            } else {
                vec![]
            };
            verify_with_variant_inputs(
                &program(operations),
                &[],
                &[TypedUnionInput {
                    place: Place(0),
                    kind,
                    shape: union.clone(),
                }],
                &Default::default(),
            )
            .unwrap();
        }
        verify(
            &program(vec![
                Op::CallBoundaryVariants {
                    callee: "ordinary_or_handle_factory".into(),
                    takes: vec![],
                    ordinary_results: vec![],
                    results: vec![(Place(0), union.clone())],
                },
                Op::Drop { place: Place(0) },
            ]),
            &Default::default(),
        )
        .unwrap();
        for selected in union.alternatives() {
            let mut operations = Vec::new();
            let mut fields = Vec::new();
            for field in 0..selected.field_count() {
                operations.push(Op::AllocateTyped {
                    place: Place(field as u32),
                    region: Region(0),
                    shape: selected.field(field).unwrap(),
                });
                fields.push((field, Place(field as u32)));
            }
            operations.extend([
                Op::VariantPackAlternatives {
                    place: Place(10),
                    region: Region(0),
                    shape: union.clone(),
                    variant: selected.active_variant().unwrap(),
                    fields,
                },
                Op::Drop { place: Place(10) },
            ]);
            verify(&program(operations), &Default::default()).unwrap();
        }
    }
}

fn shared_binding_context() -> TypeContext {
    let mut raw = RawTypeTable::legacy();
    raw.types.extend([
        TypeDefinition::OwnedText,                   // 6
        TypeDefinition::LocalShared { payload: 6 },  // 7
        TypeDefinition::LocalWeak { payload: 6 },    // 8
        TypeDefinition::AtomicShared { payload: 6 }, // 9
        TypeDefinition::AtomicWeak { payload: 6 },   // 10
        TypeDefinition::LocalShared { payload: 5 },  // 11
        TypeDefinition::LocalWeak { payload: 5 },    // 12
        TypeDefinition::AtomicShared { payload: 5 }, // 13
        TypeDefinition::AtomicWeak { payload: 5 },   // 14
        TypeDefinition::Record {
            identity: NominalIdentity {
                source_digest: [49; 32],
                declaration: "HandleAndSibling".into(),
                arguments: vec![],
            },
            fields: vec![
                Field {
                    name: "handle".into(),
                    ty: 7,
                },
                Field {
                    name: "sibling".into(),
                    ty: 5,
                },
            ],
        }, // 15
    ]);
    TypeContext::validate(&raw, &Default::default()).unwrap()
}

fn binding_shape(context: &TypeContext, index: usize) -> OwnershipShape {
    context
        .affine_handle_shape(context.ground_type(index).unwrap(), Default::default())
        .unwrap()
}

fn count_cases(context: &TypeContext, from: Place) -> Vec<(OwnershipShape, Op)> {
    let mut cases = Vec::new();
    for (strong, weak) in [(7, 8), (9, 10)] {
        let strong = binding_shape(context, strong);
        let weak = binding_shape(context, weak);
        cases.push((
            strong.clone(),
            Op::SharedRetain {
                from,
                to: Place(20),
                shape: strong.clone(),
            },
        ));
        cases.push((
            strong,
            Op::SharedDowngrade {
                from,
                to: Place(20),
                shape: weak.clone(),
            },
        ));
        cases.push((
            weak.clone(),
            Op::WeakRetain {
                from,
                to: Place(20),
                shape: weak,
            },
        ));
    }
    cases
}

#[test]
fn count_primitives_preserve_owned_shared_and_explicitly_weakened_bindings() {
    let context = shared_binding_context();
    for kind in [InputKind::Owned, InputKind::Shared, InputKind::Exclusive] {
        for viewed in [false, true] {
            if kind == InputKind::Exclusive && !viewed {
                continue;
            }
            let source = if viewed { Place(1) } else { Place(0) };
            for (shape, operation) in count_cases(&context, source) {
                let mut operations = Vec::new();
                if viewed {
                    operations.push(Op::ViewBorrow {
                        from: Place(0),
                        to: source,
                        path: vec![],
                        loan: LoanId(1),
                        kind: LoanKind::Shared,
                        region: Region(0),
                    });
                }
                operations.extend([
                    operation,
                    Op::Access {
                        place: source,
                        kind: AccessKind::Read,
                    },
                    Op::SharedDrop { place: Place(20) },
                ]);
                if viewed {
                    operations.push(Op::EndView {
                        place: source,
                        conditional: false,
                    });
                }
                operations.push(Op::Access {
                    place: Place(0),
                    kind: AccessKind::Read,
                });
                if kind == InputKind::Owned {
                    operations.push(Op::SharedDrop { place: Place(0) });
                }
                verify_with_typed_inputs(
                    &program(operations),
                    &[TypedInput {
                        place: Place(0),
                        kind,
                        shape,
                    }],
                    &Default::default(),
                )
                .unwrap();
            }
        }
    }
}

#[test]
fn count_primitives_reject_exclusive_inputs_and_exclusive_views() {
    let context = shared_binding_context();
    for viewed in [false, true] {
        let source = if viewed { Place(1) } else { Place(0) };
        for (shape, operation) in count_cases(&context, source) {
            let mut operations = Vec::new();
            if viewed {
                operations.push(Op::ViewBorrow {
                    from: Place(0),
                    to: source,
                    path: vec![],
                    loan: LoanId(1),
                    kind: LoanKind::Exclusive,
                    region: Region(0),
                });
            }
            operations.push(operation);
            let error = verify_with_typed_inputs(
                &program(operations),
                &[TypedInput {
                    place: Place(0),
                    kind: InputKind::Exclusive,
                    shape,
                }],
                &Default::default(),
            )
            .unwrap_err();
            assert_eq!(error.code, "O107");
            assert_eq!(error.operation, Some(usize::from(viewed)));
        }
    }
    let strong = binding_shape(&context, 7);
    verify_with_typed_inputs(
        &program(vec![
            Op::ViewBorrow {
                from: Place(0),
                to: Place(1),
                path: vec![],
                loan: LoanId(1),
                kind: LoanKind::Exclusive,
                region: Region(0),
            },
            Op::ViewBorrow {
                from: Place(1),
                to: Place(2),
                path: vec![],
                loan: LoanId(2),
                kind: LoanKind::Shared,
                region: Region(0),
            },
            Op::SharedRetain {
                from: Place(2),
                to: Place(20),
                shape: strong.clone(),
            },
            Op::SharedDrop { place: Place(20) },
            Op::EndView {
                place: Place(2),
                conditional: false,
            },
            Op::EndView {
                place: Place(1),
                conditional: false,
            },
        ]),
        &[TypedInput {
            place: Place(0),
            kind: InputKind::Exclusive,
            shape: strong,
        }],
        &Default::default(),
    )
    .unwrap();
}

#[test]
fn count_primitives_require_exact_actual_family_payload_and_context() {
    let context = shared_binding_context();
    let foreign = shared_binding_context();
    for (input, operation) in [
        (
            7,
            Op::SharedRetain {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&context, 9),
            },
        ),
        (
            7,
            Op::SharedRetain {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&context, 11),
            },
        ),
        (
            7,
            Op::SharedRetain {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&foreign, 7),
            },
        ),
        (
            8,
            Op::SharedRetain {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&context, 8),
            },
        ),
        (
            7,
            Op::WeakRetain {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&context, 7),
            },
        ),
        (
            8,
            Op::WeakRetain {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&context, 10),
            },
        ),
        (
            8,
            Op::WeakRetain {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&context, 12),
            },
        ),
        (
            8,
            Op::WeakRetain {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&foreign, 8),
            },
        ),
        (
            7,
            Op::SharedDowngrade {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&context, 10),
            },
        ),
        (
            7,
            Op::SharedDowngrade {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&context, 12),
            },
        ),
        (
            7,
            Op::SharedDowngrade {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&foreign, 8),
            },
        ),
        (
            8,
            Op::SharedDowngrade {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&context, 8),
            },
        ),
        (
            5,
            Op::SharedRetain {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&context, 7),
            },
        ),
        (
            7,
            Op::SharedRetain {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&context, 6),
            },
        ),
        (
            7,
            Op::SharedDowngrade {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&context, 15),
            },
        ),
        (
            6,
            Op::SharedRetain {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&context, 7),
            },
        ),
        (
            15,
            Op::SharedDowngrade {
                from: Place(0),
                to: Place(20),
                shape: binding_shape(&context, 8),
            },
        ),
    ] {
        let error = verify_with_typed_inputs(
            &program(vec![operation]),
            &[TypedInput {
                place: Place(0),
                kind: InputKind::Owned,
                shape: binding_shape(&context, input),
            }],
            &Default::default(),
        )
        .unwrap_err();
        assert_eq!(error.code, "O107");
        assert_eq!(error.operation, Some(0));
    }
}

#[test]
fn weak_empty_produces_owned_affine_tokens_only_for_weak_families() {
    let context = shared_binding_context();
    for index in [8, 10] {
        let shape = binding_shape(&context, index);
        verify(
            &program(vec![
                Op::WeakEmpty {
                    place: Place(0),
                    region: Region(0),
                    shape: shape.clone(),
                },
                Op::WeakRetain {
                    from: Place(0),
                    to: Place(1),
                    shape,
                },
                Op::SharedDrop { place: Place(0) },
                Op::SharedDrop { place: Place(1) },
            ]),
            &Default::default(),
        )
        .unwrap();
    }
    for index in [6, 7, 9, 15] {
        assert_eq!(
            verify(
                &program(vec![Op::WeakEmpty {
                    place: Place(0),
                    region: Region(0),
                    shape: binding_shape(&context, index)
                },]),
                &Default::default()
            )
            .unwrap_err()
            .code,
            "O107"
        );
    }
    assert_eq!(
        verify(
            &program(vec![Op::WeakEmpty {
                place: Place(0),
                region: Region(9),
                shape: binding_shape(&context, 8)
            },]),
            &Default::default()
        )
        .unwrap_err()
        .code,
        "O102"
    );
}

#[test]
fn count_reads_initialized_field_without_requiring_absent_sibling() {
    let context = shared_binding_context();
    for projection in [false, true] {
        let mut operations = vec![
            Op::AllocateTyped {
                place: Place(0),
                region: Region(0),
                shape: binding_shape(&context, 15),
            },
            Op::PathTake {
                parent_in: Place(0),
                parent_out: Place(0),
                field_out: Some(Place(2)),
                path: vec![1],
            },
            Op::Drop { place: Place(2) },
        ];
        operations.push(if projection {
            Op::Project {
                from: Place(0),
                to: Place(1),
                field: 0,
                loan: LoanId(1),
                kind: LoanKind::Shared,
                region: Region(0),
            }
        } else {
            Op::ViewBorrow {
                from: Place(0),
                to: Place(1),
                path: vec![0],
                loan: LoanId(1),
                kind: LoanKind::Shared,
                region: Region(0),
            }
        });
        operations.extend([
            Op::SharedRetain {
                from: Place(1),
                to: Place(20),
                shape: binding_shape(&context, 7),
            },
            Op::SharedDowngrade {
                from: Place(1),
                to: Place(21),
                shape: binding_shape(&context, 8),
            },
            Op::SharedDrop { place: Place(20) },
            Op::SharedDrop { place: Place(21) },
            if projection {
                Op::EndProjection { place: Place(1) }
            } else {
                Op::EndView {
                    place: Place(1),
                    conditional: false,
                }
            },
            Op::Drop { place: Place(0) },
        ]);
        verify(&program(operations), &Default::default()).unwrap();
    }
}

#[test]
fn readonly_counts_preserve_loans_and_reject_exclusive_overlap_or_write_leases() {
    let context = shared_binding_context();
    for (shape, operation) in count_cases(&context, Place(0)) {
        let loan = |kind| Op::Borrow {
            loan: LoanId(1),
            place: Place(0),
            kind,
            region: Region(0),
        };
        verify_with_typed_inputs(
            &program(vec![
                loan(LoanKind::Shared),
                operation.clone(),
                Op::AccessLoan {
                    loan: LoanId(1),
                    kind: AccessKind::Read,
                },
                Op::SharedDrop { place: Place(20) },
                Op::EndLoan { loan: LoanId(1) },
                Op::SharedDrop { place: Place(0) },
            ]),
            &[TypedInput {
                place: Place(0),
                kind: InputKind::Owned,
                shape: shape.clone(),
            }],
            &Default::default(),
        )
        .unwrap();
        for conflict in [
            loan(LoanKind::Exclusive),
            Op::Submit {
                job: JobId(1),
                reads: vec![],
                writes: vec![Place(0)],
            },
        ] {
            let error = verify_with_typed_inputs(
                &program(vec![conflict, operation.clone()]),
                &[TypedInput {
                    place: Place(0),
                    kind: InputKind::Owned,
                    shape: shape.clone(),
                }],
                &Default::default(),
            )
            .unwrap_err();
            assert_eq!(error.code, "O101");
            assert_eq!(error.operation, Some(1));
        }
    }
}

#[test]
fn shared_drop_rejects_borrowed_loaned_leased_uninitialized_and_nonhandle_inputs() {
    let context = shared_binding_context();
    for index in [7, 8, 9, 10] {
        let shape = binding_shape(&context, index);
        for kind in [InputKind::Shared, InputKind::Exclusive] {
            assert_eq!(
                verify_with_typed_inputs(
                    &program(vec![Op::SharedDrop { place: Place(0) }]),
                    &[TypedInput {
                        place: Place(0),
                        kind,
                        shape: shape.clone()
                    }],
                    &Default::default(),
                )
                .unwrap_err()
                .code,
                "O107"
            );
        }
        for (prefix, place, code) in [
            (
                vec![Op::Borrow {
                    loan: LoanId(1),
                    place: Place(0),
                    kind: LoanKind::Shared,
                    region: Region(0),
                }],
                Place(0),
                "O101",
            ),
            (
                vec![Op::ViewBorrow {
                    from: Place(0),
                    to: Place(1),
                    path: vec![],
                    loan: LoanId(1),
                    kind: LoanKind::Shared,
                    region: Region(0),
                }],
                Place(1),
                "O107",
            ),
            (
                vec![Op::Submit {
                    job: JobId(1),
                    reads: vec![Place(0)],
                    writes: vec![],
                }],
                Place(0),
                "O101",
            ),
            (
                vec![
                    Op::Submit {
                        job: JobId(1),
                        reads: vec![],
                        writes: vec![Place(0)],
                    },
                    Op::Fail {
                        job: JobId(1),
                        completion_known: true,
                    },
                ],
                Place(0),
                "O104",
            ),
        ] {
            let mut operations = prefix;
            operations.push(Op::SharedDrop { place });
            assert_eq!(
                verify_with_typed_inputs(
                    &program(operations),
                    &[TypedInput {
                        place: Place(0),
                        kind: InputKind::Owned,
                        shape: shape.clone()
                    }],
                    &Default::default(),
                )
                .unwrap_err()
                .code,
                code
            );
        }
        assert_eq!(
            verify_with_typed_inputs(
                &program(vec![
                    Op::SharedDrop { place: Place(0) },
                    Op::SharedDrop { place: Place(0) }
                ]),
                &[TypedInput {
                    place: Place(0),
                    kind: InputKind::Owned,
                    shape
                }],
                &Default::default(),
            )
            .unwrap_err()
            .code,
            "O100"
        );
    }
    for index in [6, 15] {
        assert_eq!(
            verify_with_typed_inputs(
                &program(vec![Op::SharedDrop { place: Place(0) }]),
                &[TypedInput {
                    place: Place(0),
                    kind: InputKind::Owned,
                    shape: binding_shape(&context, index)
                }],
                &Default::default(),
            )
            .unwrap_err()
            .code,
            "O107"
        );
    }
}

#[test]
fn count_outputs_require_fresh_places_and_reject_stale_inputs() {
    let context = shared_binding_context();
    for (shape, operation) in count_cases(&context, Place(0)) {
        for (prefix, code) in [
            (
                Op::AllocateTyped {
                    place: Place(20),
                    region: Region(0),
                    shape: shape.clone(),
                },
                "O103",
            ),
            (
                Op::Move {
                    from: Place(0),
                    to: Place(1),
                },
                "O100",
            ),
            (Op::SharedDrop { place: Place(0) }, "O100"),
        ] {
            assert_eq!(
                verify_with_typed_inputs(
                    &program(vec![prefix, operation.clone()]),
                    &[TypedInput {
                        place: Place(0),
                        kind: InputKind::Owned,
                        shape: shape.clone()
                    }],
                    &Default::default(),
                )
                .unwrap_err()
                .code,
                code
            );
        }
    }
}

#[test]
fn count_outputs_keep_actual_scoped_owner_region() {
    let context = shared_binding_context();
    for (shape, operation) in count_cases(&context, Place(0)) {
        let prefix = vec![
            Op::BeginRegion { region: Region(1) },
            Op::AllocateTyped {
                place: Place(0),
                region: Region(1),
                shape,
            },
            operation,
        ];
        let mut escaped = prefix.clone();
        escaped.push(Op::TransferOut { place: Place(20) });
        assert_eq!(
            verify(&program(escaped), &Default::default())
                .unwrap_err()
                .code,
            "O102"
        );
        let mut operations = prefix;
        operations.extend([
            Op::SharedDrop { place: Place(0) },
            Op::SharedDrop { place: Place(20) },
            Op::EndRegion { region: Region(1) },
        ]);
        verify(&program(operations), &Default::default()).unwrap();
    }
}

#[test]
fn count_allocation_and_argument_quotas_are_enforced() {
    let context = shared_binding_context();
    for (shape, operation) in count_cases(&context, Place(0)) {
        assert_eq!(
            verify_with_typed_inputs(
                &program(vec![operation.clone()]),
                &[TypedInput {
                    place: Place(0),
                    kind: InputKind::Owned,
                    shape
                }],
                &VerificationLimits {
                    max_live_resources: 1,
                    ..Default::default()
                },
            )
            .unwrap_err()
            .code,
            "O300"
        );
        assert_eq!(
            verify(
                &program(vec![operation]),
                &VerificationLimits {
                    max_operations: 1,
                    ..Default::default()
                },
            )
            .unwrap_err()
            .code,
            "O300"
        );
    }
    assert_eq!(
        verify(
            &program(vec![Op::WeakEmpty {
                place: Place(0),
                region: Region(0),
                shape: binding_shape(&context, 8)
            },]),
            &VerificationLimits {
                max_live_resources: 0,
                ..Default::default()
            }
        )
        .unwrap_err()
        .code,
        "O300"
    );
}

#[test]
fn count_primitives_reject_retired_or_hidden_binding_views() {
    let context = shared_binding_context();
    for (shape, operation) in count_cases(&context, Place(1)) {
        for hidden in [false, true] {
            let mut operations = vec![Op::ViewBorrow {
                from: Place(0),
                to: Place(1),
                path: vec![],
                loan: LoanId(1),
                kind: LoanKind::Shared,
                region: Region(0),
            }];
            if hidden {
                operations.extend([
                    Op::ViewBorrow {
                        from: Place(1),
                        to: Place(2),
                        path: vec![],
                        loan: LoanId(2),
                        kind: LoanKind::Shared,
                        region: Region(0),
                    },
                    Op::HideView { place: Place(1) },
                ]);
            } else {
                operations.push(Op::EndView {
                    place: Place(1),
                    conditional: false,
                });
            }
            operations.push(operation.clone());
            let error = verify_with_typed_inputs(
                &program(operations),
                &[TypedInput {
                    place: Place(0),
                    kind: InputKind::Owned,
                    shape: shape.clone(),
                }],
                &Default::default(),
            )
            .unwrap_err();
            assert_eq!(error.code, "O100");
            assert_eq!(error.operation, Some(if hidden { 3 } else { 2 }));
        }
    }
}

#[test]
fn count_primitives_reject_failed_handle_storage_and_intrinsic_outcome_results() {
    let context = shared_binding_context();
    for (shape, operation) in count_cases(&context, Place(0)) {
        assert_eq!(
            verify_with_typed_inputs(
                &program(vec![
                    Op::Submit {
                        job: JobId(1),
                        reads: vec![],
                        writes: vec![Place(0)]
                    },
                    Op::Fail {
                        job: JobId(1),
                        completion_known: true
                    },
                    operation,
                ]),
                &[TypedInput {
                    place: Place(0),
                    kind: InputKind::Owned,
                    shape
                }],
                &Default::default(),
            )
            .unwrap_err()
            .code,
            "O104"
        );
    }
    let outcome = intrinsic_outcome_context();
    for selected in affine_union(&outcome, 9).alternatives() {
        for operation in [
            Op::SharedRetain {
                from: Place(0),
                to: Place(20),
                shape: selected.clone(),
            },
            Op::SharedDowngrade {
                from: Place(0),
                to: Place(20),
                shape: selected.clone(),
            },
            Op::WeakRetain {
                from: Place(0),
                to: Place(20),
                shape: selected.clone(),
            },
            Op::WeakEmpty {
                place: Place(20),
                region: Region(0),
                shape: selected.clone(),
            },
        ] {
            assert_eq!(
                verify_with_typed_inputs(
                    &program(vec![operation]),
                    &[TypedInput {
                        place: Place(0),
                        kind: InputKind::Owned,
                        shape: binding_shape(&context, 7),
                    }],
                    &Default::default(),
                )
                .unwrap_err()
                .code,
                "O107"
            );
        }
    }
}

fn shared_creation_context() -> TypeContext {
    let mut raw = RawTypeTable::legacy();
    let identity = |name: &str| NominalIdentity {
        source_digest: [81; 32],
        declaration: name.into(),
        arguments: vec![],
    };
    raw.types.extend([
        TypeDefinition::OwnedText,                   // 6
        TypeDefinition::LocalShared { payload: 6 },  // 7
        TypeDefinition::AtomicShared { payload: 6 }, // 8
        TypeDefinition::LocalWeak { payload: 6 },    // 9
        TypeDefinition::Record {
            // 10
            identity: identity("TextRecord"),
            fields: vec![Field {
                name: "text".into(),
                ty: 6,
            }],
        },
        TypeDefinition::LocalShared { payload: 10 }, // 11
        TypeDefinition::Record {
            // 12
            identity: identity("CopyRecord"),
            fields: vec![Field {
                name: "number".into(),
                ty: 0,
            }],
        },
        TypeDefinition::LocalShared { payload: 12 }, // 13
        TypeDefinition::LocalShared { payload: 0 },  // 14
        TypeDefinition::LocalShared { payload: 5 },  // 15
        TypeDefinition::TaggedUnion {
            // 16
            identity: identity("MaybeText"),
            variants: vec![
                Variant {
                    name: "Empty".into(),
                    fields: vec![],
                },
                Variant {
                    name: "Full".into(),
                    fields: vec![Field {
                        name: "text".into(),
                        ty: 6,
                    }],
                },
            ],
        },
        TypeDefinition::Record {
            // 17
            identity: identity("SelectedEmpty"),
            fields: vec![Field {
                name: "choice".into(),
                ty: 16,
            }],
        },
        TypeDefinition::LocalShared { payload: 17 }, // 18
        TypeDefinition::TaggedUnion {
            // 19: select the nested record through a real union contract.
            identity: identity("SelectedRecord"),
            variants: vec![Variant {
                name: "Record".into(),
                fields: vec![Field {
                    name: "payload".into(),
                    ty: 17,
                }],
            }],
        },
        TypeDefinition::TaggedUnion {
            // 20
            identity: identity("CopyChoice"),
            variants: vec![
                Variant {
                    name: "Empty".into(),
                    fields: vec![],
                },
                Variant {
                    name: "Number".into(),
                    fields: vec![Field {
                        name: "number".into(),
                        ty: 0,
                    }],
                },
            ],
        },
        TypeDefinition::LocalShared { payload: 20 }, // 21
        TypeDefinition::AtomicShared { payload: 20 }, // 22
        TypeDefinition::LocalUnwrap { payload: 20 }, // 23
        TypeDefinition::AtomicUnwrap { payload: 20 }, // 24
        TypeDefinition::Record {
            // 25
            identity: identity("CopyChoiceRecord"),
            fields: vec![Field {
                name: "choice".into(),
                ty: 20,
            }],
        },
        TypeDefinition::LocalShared { payload: 25 }, // 26
        TypeDefinition::AtomicShared { payload: 25 }, // 27
        TypeDefinition::LocalUnwrap { payload: 25 }, // 28
        TypeDefinition::AtomicUnwrap { payload: 25 }, // 29
    ]);
    TypeContext::validate(&raw, &Default::default()).unwrap()
}

fn shared_creation(
    context: &TypeContext,
    handle: usize,
    payload: OwnershipShape,
    from: Option<Place>,
) -> Op {
    Op::SharedNew {
        from,
        to: Place(20),
        region: Region(0),
        shape: binding_shape(context, handle),
        payload: payload.into(),
    }
}

#[test]
fn shared_creation_consumes_complete_affine_owners_and_not_copy_contracts() {
    let context = shared_creation_context();
    for (handle, payload, copy) in [
        (7, 6, false),
        (8, 6, false),
        (11, 10, false),
        (13, 12, true),
        (14, 0, true),
    ] {
        let payload = binding_shape(&context, payload);
        let operation = shared_creation(
            &context,
            handle,
            payload.clone(),
            (!copy).then_some(Place(0)),
        );
        let inputs = if copy {
            vec![]
        } else {
            vec![TypedInput {
                place: Place(0),
                kind: InputKind::Owned,
                shape: payload,
            }]
        };
        verify_with_typed_inputs(
            &program(vec![operation.clone(), Op::SharedDrop { place: Place(20) }]),
            &inputs,
            &VerificationLimits {
                max_live_resources: 1,
                ..Default::default()
            },
        )
        .unwrap();
        if !copy {
            assert_eq!(
                verify_with_typed_inputs(
                    &program(vec![operation, Op::CheckLive { place: Place(0) }]),
                    &inputs,
                    &Default::default(),
                )
                .unwrap_err()
                .code,
                "O100"
            );
        }
    }
    verify(
        &program(vec![
            Op::Allocate {
                place: Place(0),
                region: Region(0),
                capabilities: Capabilities {
                    transfer: true,
                    share: true,
                },
            },
            shared_creation(&context, 15, binding_shape(&context, 5), Some(Place(0))),
            Op::SharedDrop { place: Place(20) },
        ]),
        &Default::default(),
    )
    .unwrap();
}

#[test]
fn shared_creation_rejects_wrong_payload_context_family_owner_and_copy_mode() {
    let context = shared_creation_context();
    let foreign = shared_creation_context();
    let text = binding_shape(&context, 6);
    for operation in [
        shared_creation(&context, 7, binding_shape(&foreign, 6), Some(Place(0))),
        shared_creation(&foreign, 7, text.clone(), Some(Place(0))),
        shared_creation(&foreign, 7, binding_shape(&foreign, 6), Some(Place(0))),
        shared_creation(&context, 7, binding_shape(&context, 5), Some(Place(0))),
        shared_creation(&context, 9, text.clone(), Some(Place(0))),
        shared_creation(&context, 6, text.clone(), Some(Place(0))),
        shared_creation(&context, 7, text.clone(), None),
        shared_creation(&context, 14, binding_shape(&context, 0), Some(Place(0))),
        shared_creation(&context, 11, binding_shape(&context, 10), Some(Place(0))),
    ] {
        assert_eq!(
            verify_with_typed_inputs(
                &program(vec![operation]),
                &[TypedInput {
                    place: Place(0),
                    kind: InputKind::Owned,
                    shape: text.clone()
                }],
                &Default::default(),
            )
            .unwrap_err()
            .code,
            "O107"
        );
    }
    for kind in [InputKind::Shared, InputKind::Exclusive] {
        assert_eq!(
            verify_with_typed_inputs(
                &program(vec![shared_creation(
                    &context,
                    7,
                    text.clone(),
                    Some(Place(0))
                )]),
                &[TypedInput {
                    place: Place(0),
                    kind,
                    shape: text.clone()
                }],
                &Default::default(),
            )
            .unwrap_err()
            .code,
            "O107"
        );
    }
    assert_eq!(
        verify(
            &program(vec![shared_creation(&context, 7, text, Some(Place(0)))]),
            &Default::default(),
        )
        .unwrap_err()
        .code,
        "O100"
    );
}

#[test]
fn shared_creation_rejects_partial_view_loaned_leased_and_failed_payloads() {
    let context = shared_creation_context();
    for (payload, handle, prefix, source, code) in [
        (
            10,
            11,
            vec![Op::PathTake {
                parent_in: Place(0),
                parent_out: Place(0),
                field_out: Some(Place(2)),
                path: vec![0],
            }],
            Place(0),
            "O104",
        ),
        (
            6,
            7,
            vec![Op::ViewBorrow {
                from: Place(0),
                to: Place(1),
                path: vec![],
                loan: LoanId(1),
                kind: LoanKind::Shared,
                region: Region(0),
            }],
            Place(1),
            "O107",
        ),
        (
            6,
            7,
            vec![Op::Borrow {
                place: Place(0),
                loan: LoanId(1),
                kind: LoanKind::Shared,
                region: Region(0),
            }],
            Place(0),
            "O101",
        ),
        (
            6,
            7,
            vec![Op::Submit {
                job: JobId(1),
                reads: vec![Place(0)],
                writes: vec![],
            }],
            Place(0),
            "O101",
        ),
        (
            6,
            7,
            vec![
                Op::Submit {
                    job: JobId(1),
                    reads: vec![],
                    writes: vec![Place(0)],
                },
                Op::Fail {
                    job: JobId(1),
                    completion_known: true,
                },
            ],
            Place(0),
            "O104",
        ),
    ] {
        let shape = binding_shape(&context, payload);
        let mut operations = prefix;
        operations.push(shared_creation(
            &context,
            handle,
            shape.clone(),
            Some(source),
        ));
        assert_eq!(
            verify_with_typed_inputs(
                &program(operations),
                &[TypedInput {
                    place: Place(0),
                    kind: InputKind::Owned,
                    shape
                }],
                &Default::default(),
            )
            .unwrap_err()
            .code,
            code
        );
    }
}

#[test]
fn shared_creation_respects_zero_leaf_affine_root_lifetime_and_consumption() {
    let context = shared_creation_context();
    let alternatives = affine_union(&context, 19);
    let payload = alternatives
        .alternatives()
        .iter()
        .find(|shape| shape.leaf_count() == 0)
        .unwrap()
        .field(0)
        .unwrap();
    assert!(!payload.is_copy());
    let allocate = Op::AllocateTyped {
        place: Place(0),
        region: Region(1),
        shape: payload.clone(),
    };
    let mut creation = shared_creation(&context, 18, payload, Some(Place(0)));
    let prefix = vec![Op::BeginRegion { region: Region(1) }, allocate];
    let mut wrong_region = prefix.clone();
    wrong_region.push(creation.clone());
    assert_eq!(
        verify(&program(wrong_region), &Default::default())
            .unwrap_err()
            .code,
        "O102"
    );
    if let Op::SharedNew { region, .. } = &mut creation {
        *region = Region(1);
    }
    let mut success = prefix;
    success.extend([
        creation,
        Op::SharedDrop { place: Place(20) },
        Op::EndRegion { region: Region(1) },
    ]);
    verify(&program(success), &Default::default()).unwrap();
}

#[test]
fn shared_creation_enforces_result_and_argument_quotas() {
    let context = shared_creation_context();
    for limits in [
        VerificationLimits {
            max_live_resources: 0,
            ..Default::default()
        },
        VerificationLimits {
            max_operations: 1,
            ..Default::default()
        },
    ] {
        assert_eq!(
            verify(
                &program(vec![shared_creation(
                    &context,
                    14,
                    binding_shape(&context, 0),
                    None
                )]),
                &limits,
            )
            .unwrap_err()
            .code,
            "O300"
        );
    }
}

#[test]
fn shared_creation_does_not_admit_intrinsic_outcome_payloads() {
    let context = intrinsic_outcome_context();
    for payload in affine_union(&context, 9).alternatives() {
        let error = verify(
            &program(vec![shared_creation(
                &context,
                15,
                payload.clone(),
                Some(Place(0)),
            )]),
            &Default::default(),
        )
        .unwrap_err();
        assert_eq!(error.code, "O107");
        assert!(error.message.contains("intrinsic shared outcome"));
    }
}

fn shared_transition_context(payload: usize) -> TypeContext {
    let mut raw = RawTypeTable::legacy();
    let identity = |name: &str| NominalIdentity {
        source_digest: [89; 32],
        declaration: name.into(),
        arguments: vec![],
    };
    raw.types.extend([
        TypeDefinition::OwnedText, // 6
        TypeDefinition::TaggedUnion {
            // 7
            identity: identity("MaybeTextPayload"),
            variants: vec![
                Variant {
                    name: "Empty".into(),
                    fields: vec![],
                },
                Variant {
                    name: "Full".into(),
                    fields: vec![Field {
                        name: "text".into(),
                        ty: 6,
                    }],
                },
            ],
        },
        TypeDefinition::Record {
            // 8
            identity: identity("NestedMaybeTextPayload"),
            fields: vec![Field {
                name: "choice".into(),
                ty: 7,
            }],
        },
        TypeDefinition::LocalShared { payload },   // 9
        TypeDefinition::LocalWeak { payload },     // 10
        TypeDefinition::LocalUpgrade { payload },  // 11
        TypeDefinition::LocalUnwrap { payload },   // 12
        TypeDefinition::AtomicShared { payload },  // 13
        TypeDefinition::AtomicWeak { payload },    // 14
        TypeDefinition::AtomicUpgrade { payload }, // 15
        TypeDefinition::AtomicUnwrap { payload },  // 16
    ]);
    TypeContext::validate(&raw, &Default::default()).unwrap()
}

fn shared_transition(context: &TypeContext, atomic: bool, upgrade: bool, from: Place) -> Op {
    let index = match (atomic, upgrade) {
        (false, true) => 11,
        (false, false) => 12,
        (true, true) => 15,
        (true, false) => 16,
    };
    let outcome = affine_union(context, index);
    if upgrade {
        Op::SharedUpgrade {
            from,
            to: Place(20),
            outcome,
        }
    } else {
        Op::SharedUnwrap {
            from,
            to: Place(20),
            outcome,
        }
    }
}

fn shared_transition_branches(
    prefix: Vec<Op>,
    success: Vec<Op>,
    failure: Vec<Op>,
) -> OwnershipProgram {
    OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            BasicBlock {
                id: BlockId(0),
                operations: prefix,
                terminator: Terminator::VariantSwitch {
                    place: Place(20),
                    cases: vec![(0, BlockId(1)), (1, BlockId(2))],
                },
            },
            BasicBlock {
                id: BlockId(1),
                operations: success,
                terminator: Terminator::Return,
            },
            BasicBlock {
                id: BlockId(2),
                operations: failure,
                terminator: Terminator::Return,
            },
        ],
    }
}

#[test]
fn shared_upgrade_materializes_both_runtime_tags_and_keeps_readonly_weak_authority() {
    let context = shared_transition_context(6);
    for atomic in [false, true] {
        let weak = binding_shape(&context, if atomic { 14 } else { 10 });
        for kind in [InputKind::Owned, InputKind::Shared, InputKind::Exclusive] {
            for viewed in [false, true] {
                if kind == InputKind::Exclusive && !viewed {
                    continue;
                }
                let from = if viewed { Place(1) } else { Place(0) };
                let mut prefix = Vec::new();
                if viewed {
                    prefix.push(Op::ViewBorrow {
                        from: Place(0),
                        to: from,
                        path: vec![],
                        loan: LoanId(1),
                        kind: LoanKind::Shared,
                        region: Region(0),
                    });
                }
                prefix.push(shared_transition(&context, atomic, true, from));
                let mut cleanup = vec![Op::Access {
                    place: from,
                    kind: AccessKind::Read,
                }];
                if viewed {
                    cleanup.push(Op::EndView {
                        place: from,
                        conditional: false,
                    });
                }
                if kind == InputKind::Owned {
                    cleanup.push(Op::SharedDrop { place: Place(0) });
                }
                let mut present = vec![
                    Op::VariantConsume {
                        parent: Place(20),
                        output: Some(Place(21)),
                        variant: 0,
                    },
                    Op::SharedRetain {
                        from: Place(21),
                        to: Place(22),
                        shape: binding_shape(&context, if atomic { 13 } else { 9 }),
                    },
                    Op::SharedDrop { place: Place(21) },
                    Op::SharedDrop { place: Place(22) },
                ];
                present.extend(cleanup.clone());
                let mut absent = vec![Op::Drop { place: Place(20) }];
                absent.extend(cleanup);
                verify_with_typed_inputs(
                    &shared_transition_branches(prefix, present, absent),
                    &[TypedInput {
                        place: Place(0),
                        kind,
                        shape: weak.clone(),
                    }],
                    &Default::default(),
                )
                .unwrap();
            }
        }
    }
}

#[test]
fn shared_unwrap_materializes_success_payload_and_failure_strong_for_copy_and_affine_types() {
    for payload in [0, 5, 6, 8] {
        let context = shared_transition_context(payload);
        for atomic in [false, true] {
            let strong = binding_shape(&context, if atomic { 13 } else { 9 });
            let success = vec![Op::VariantConsume {
                parent: Place(20),
                output: (payload != 0).then_some(Place(21)),
                variant: 0,
            }];
            let mut success = success;
            if payload != 0 {
                success.push(Op::Drop { place: Place(21) });
            }
            let failure = vec![
                Op::VariantConsume {
                    parent: Place(20),
                    output: Some(Place(21)),
                    variant: 1,
                },
                Op::SharedDrop { place: Place(21) },
            ];
            verify_with_typed_inputs(
                &shared_transition_branches(
                    vec![shared_transition(&context, atomic, false, Place(0))],
                    success,
                    failure,
                ),
                &[TypedInput {
                    place: Place(0),
                    kind: InputKind::Owned,
                    shape: strong,
                }],
                &Default::default(),
            )
            .unwrap();
        }
    }
}

#[test]
fn shared_transitions_reject_wrong_families_payloads_contexts_and_unowned_unwrap_inputs() {
    let context = shared_transition_context(6);
    let foreign = shared_transition_context(6);
    let other_payload = shared_transition_context(5);
    for atomic in [false, true] {
        for upgrade in [false, true] {
            let input = if atomic {
                if upgrade { 14 } else { 13 }
            } else if upgrade {
                10
            } else {
                9
            };
            for operation in [
                shared_transition(&foreign, atomic, upgrade, Place(0)),
                shared_transition(&other_payload, atomic, upgrade, Place(0)),
                shared_transition(&context, !atomic, upgrade, Place(0)),
                shared_transition(&context, atomic, !upgrade, Place(0)),
            ] {
                assert_eq!(
                    verify_with_typed_inputs(
                        &program(vec![operation]),
                        &[TypedInput {
                            place: Place(0),
                            kind: InputKind::Owned,
                            shape: binding_shape(&context, input),
                        }],
                        &Default::default(),
                    )
                    .unwrap_err()
                    .code,
                    "O107",
                );
            }
            for kind in [InputKind::Shared, InputKind::Exclusive] {
                if upgrade && kind == InputKind::Shared {
                    continue;
                }
                assert_eq!(
                    verify_with_typed_inputs(
                        &program(vec![shared_transition(&context, atomic, upgrade, Place(0))]),
                        &[TypedInput {
                            place: Place(0),
                            kind,
                            shape: binding_shape(&context, input)
                        }],
                        &Default::default(),
                    )
                    .unwrap_err()
                    .code,
                    "O107",
                );
            }
        }
    }
}

#[test]
fn shared_unwrap_rejects_views_live_loans_read_leases_and_failed_storage() {
    let context = shared_transition_context(6);
    for atomic in [false, true] {
        for (prefix, from, code) in [
            (
                vec![Op::ViewBorrow {
                    from: Place(0),
                    to: Place(1),
                    path: vec![],
                    loan: LoanId(1),
                    kind: LoanKind::Shared,
                    region: Region(0),
                }],
                Place(1),
                "O107",
            ),
            (
                vec![Op::Borrow {
                    place: Place(0),
                    loan: LoanId(1),
                    kind: LoanKind::Shared,
                    region: Region(0),
                }],
                Place(0),
                "O101",
            ),
            (
                vec![Op::Submit {
                    job: JobId(1),
                    reads: vec![Place(0)],
                    writes: vec![],
                }],
                Place(0),
                "O101",
            ),
            (
                vec![
                    Op::Submit {
                        job: JobId(1),
                        reads: vec![],
                        writes: vec![Place(0)],
                    },
                    Op::Fail {
                        job: JobId(1),
                        completion_known: true,
                    },
                ],
                Place(0),
                "O104",
            ),
        ] {
            let mut operations = prefix;
            operations.push(shared_transition(&context, atomic, false, from));
            assert_eq!(
                verify_with_typed_inputs(
                    &program(operations),
                    &[TypedInput {
                        place: Place(0),
                        kind: InputKind::Owned,
                        shape: binding_shape(&context, if atomic { 13 } else { 9 }),
                    }],
                    &Default::default(),
                )
                .unwrap_err()
                .code,
                code,
            );
        }
    }
}

#[test]
fn shared_upgrade_rejects_exclusive_views_and_accepts_actual_shared_reborrows() {
    let context = shared_transition_context(6);
    for atomic in [false, true] {
        let prefix = vec![Op::ViewBorrow {
            from: Place(0),
            to: Place(1),
            path: vec![],
            loan: LoanId(1),
            kind: LoanKind::Exclusive,
            region: Region(0),
        }];
        let mut invalid = prefix.clone();
        invalid.push(shared_transition(&context, atomic, true, Place(1)));
        let input = TypedInput {
            place: Place(0),
            kind: InputKind::Exclusive,
            shape: binding_shape(&context, if atomic { 14 } else { 10 }),
        };
        assert_eq!(
            verify_with_typed_inputs(
                &program(invalid),
                std::slice::from_ref(&input),
                &Default::default()
            )
            .unwrap_err()
            .code,
            "O107",
        );
        let mut valid = prefix;
        valid.extend([
            Op::ViewBorrow {
                from: Place(1),
                to: Place(2),
                path: vec![],
                loan: LoanId(2),
                kind: LoanKind::Shared,
                region: Region(0),
            },
            shared_transition(&context, atomic, true, Place(2)),
            Op::Drop { place: Place(20) },
            Op::EndView {
                place: Place(2),
                conditional: false,
            },
            Op::EndView {
                place: Place(1),
                conditional: false,
            },
        ]);
        verify_with_typed_inputs(&program(valid), &[input], &Default::default()).unwrap();
    }
}

#[test]
fn shared_unwrap_zero_leaf_payload_keeps_real_scoped_aggregate_obligations() {
    let context = shared_transition_context(7);
    for atomic in [false, true] {
        let prefix = vec![
            Op::BeginRegion { region: Region(1) },
            Op::AllocateTyped {
                place: Place(0),
                region: Region(1),
                shape: binding_shape(&context, if atomic { 13 } else { 9 }),
            },
            shared_transition(&context, atomic, false, Place(0)),
        ];
        let failure = vec![
            Op::Drop { place: Place(20) },
            Op::EndRegion { region: Region(1) },
        ];
        let mut proof = shared_transition_branches(
            prefix,
            vec![Op::VariantConsume {
                parent: Place(20),
                output: Some(Place(21)),
                variant: 0,
            }],
            failure,
        );
        proof.blocks[1].terminator = Terminator::VariantSwitch {
            place: Place(21),
            cases: vec![(0, BlockId(3)), (1, BlockId(4))],
        };
        for tag in [0, 1] {
            proof.blocks.push(BasicBlock {
                id: BlockId(3 + tag),
                operations: vec![
                    Op::Drop { place: Place(21) },
                    Op::EndRegion { region: Region(1) },
                ],
                terminator: Terminator::Return,
            });
        }
        verify(&proof, &Default::default()).unwrap();
        let mut escaped = proof.clone();
        escaped.blocks[3].operations[0] = Op::TransferOut { place: Place(21) };
        assert_eq!(
            verify(&escaped, &Default::default()).unwrap_err().code,
            "O102"
        );
        let mut expired = proof;
        expired.blocks[3].operations.swap(0, 1);
        assert_eq!(
            verify(&expired, &Default::default()).unwrap_err().code,
            "O102"
        );
    }
}

#[test]
fn shared_primitive_results_do_not_admit_tag_guessing_or_nullary_absent_extraction() {
    let context = shared_transition_context(6);
    for atomic in [false, true] {
        let weak = TypedInput {
            place: Place(0),
            kind: InputKind::Owned,
            shape: binding_shape(&context, if atomic { 14 } else { 10 }),
        };
        assert_eq!(
            verify_with_typed_inputs(
                &program(vec![
                    shared_transition(&context, atomic, true, Place(0)),
                    Op::VariantConsume {
                        parent: Place(20),
                        output: Some(Place(21)),
                        variant: 0
                    },
                ]),
                std::slice::from_ref(&weak),
                &Default::default(),
            )
            .unwrap_err()
            .code,
            "O107",
        );
        let guessed = shared_transition_branches(
            vec![shared_transition(&context, atomic, true, Place(0))],
            vec![
                Op::Drop { place: Place(20) },
                Op::SharedDrop { place: Place(0) },
            ],
            vec![Op::VariantConsume {
                parent: Place(20),
                output: None,
                variant: 1,
            }],
        );
        assert_eq!(
            verify_with_typed_inputs(&guessed, &[weak], &Default::default())
                .unwrap_err()
                .code,
            "O107",
        );
    }
}

#[test]
fn shared_upgrade_absent_keeps_scoped_affine_root_without_payload_leaves() {
    let context = shared_transition_context(6);
    for atomic in [false, true] {
        let proof = shared_transition_branches(
            vec![
                Op::BeginRegion { region: Region(1) },
                Op::WeakEmpty {
                    place: Place(0),
                    region: Region(1),
                    shape: binding_shape(&context, if atomic { 14 } else { 10 }),
                },
                shared_transition(&context, atomic, true, Place(0)),
            ],
            vec![
                Op::Drop { place: Place(20) },
                Op::SharedDrop { place: Place(0) },
                Op::EndRegion { region: Region(1) },
            ],
            vec![
                Op::Drop { place: Place(20) },
                Op::SharedDrop { place: Place(0) },
                Op::EndRegion { region: Region(1) },
            ],
        );
        verify(&proof, &Default::default()).unwrap();
        let mut escaped = proof.clone();
        escaped.blocks[2].operations[0] = Op::TransferOut { place: Place(20) };
        assert_eq!(
            verify(&escaped, &Default::default()).unwrap_err().code,
            "O102"
        );
        let mut expired = proof;
        expired.blocks[2].operations = vec![
            Op::SharedDrop { place: Place(0) },
            Op::EndRegion { region: Region(1) },
            Op::Drop { place: Place(20) },
        ];
        assert_eq!(
            verify(&expired, &Default::default()).unwrap_err().code,
            "O102"
        );
    }
}

#[test]
fn shared_outcome_primitives_enforce_actual_case_expansion_and_argument_work_limits() {
    let context = shared_transition_context(6);
    for atomic in [false, true] {
        for upgrade in [false, true] {
            let input = TypedInput {
                place: Place(0),
                kind: InputKind::Owned,
                shape: binding_shape(
                    &context,
                    if atomic {
                        if upgrade { 14 } else { 13 }
                    } else if upgrade {
                        10
                    } else {
                        9
                    },
                ),
            };
            for limits in [
                VerificationLimits {
                    max_operations: 1,
                    ..Default::default()
                },
                VerificationLimits {
                    max_live_resources: 1,
                    ..Default::default()
                },
            ] {
                assert_eq!(
                    verify_with_typed_inputs(
                        &program(vec![shared_transition(&context, atomic, upgrade, Place(0))]),
                        std::slice::from_ref(&input),
                        &limits,
                    )
                    .unwrap_err()
                    .code,
                    "O300",
                );
            }
        }
    }
}

#[test]
fn shared_upgrade_reads_under_read_lease_but_rejects_exclusive_overlap_and_write_lease() {
    let context = shared_transition_context(6);
    for atomic in [false, true] {
        let input = TypedInput {
            place: Place(0),
            kind: InputKind::Owned,
            shape: binding_shape(&context, if atomic { 14 } else { 10 }),
        };
        verify_with_typed_inputs(
            &program(vec![
                Op::Submit {
                    job: JobId(1),
                    reads: vec![Place(0)],
                    writes: vec![],
                },
                shared_transition(&context, atomic, true, Place(0)),
                Op::Drop { place: Place(20) },
                Op::Complete { job: JobId(1) },
                Op::SharedDrop { place: Place(0) },
            ]),
            std::slice::from_ref(&input),
            &Default::default(),
        )
        .unwrap();
        for conflict in [
            Op::Borrow {
                place: Place(0),
                loan: LoanId(1),
                kind: LoanKind::Exclusive,
                region: Region(0),
            },
            Op::Submit {
                job: JobId(1),
                reads: vec![],
                writes: vec![Place(0)],
            },
        ] {
            assert_eq!(
                verify_with_typed_inputs(
                    &program(vec![
                        conflict,
                        shared_transition(&context, atomic, true, Place(0))
                    ]),
                    std::slice::from_ref(&input),
                    &Default::default(),
                )
                .unwrap_err()
                .code,
                "O101",
            );
        }
    }
}

#[test]
fn product_interfaces_preserve_modes_and_keep_zero_leaf_affine_obligations() {
    let context = shared_transition_context(8);
    let shape = context
        .affine_ownership_alternatives(Type::Defined(8), Default::default())
        .unwrap();
    for kind in [InputKind::Owned, InputKind::Shared, InputKind::Exclusive] {
        let input = TypedProductInput {
            place: Place(0),
            kind,
            shape: shape.clone(),
        };
        let mut operations = vec![Op::Access {
            place: Place(0),
            kind: AccessKind::Read,
        }];
        if kind == InputKind::Owned {
            operations.extend([
                Op::Move {
                    from: Place(0),
                    to: Place(1),
                },
                Op::Drop { place: Place(1) },
            ]);
        }
        let proof = verify_with_product_inputs(
            &program(operations),
            &[],
            &[],
            std::slice::from_ref(&input),
            &Default::default(),
        )
        .unwrap();
        assert_eq!(proof.product_inputs(), std::slice::from_ref(&input));
        if kind != InputKind::Owned {
            assert_eq!(
                verify_with_product_inputs(
                    &program(vec![Op::Move {
                        from: Place(0),
                        to: Place(1)
                    }]),
                    &[],
                    &[],
                    &[input],
                    &Default::default(),
                )
                .unwrap_err()
                .code,
                "O107"
            );
        }
    }
    let empty = shape
        .alternatives()
        .iter()
        .find(|s| s.leaf_count() == 0)
        .unwrap();
    let input = TypedProductInput {
        place: Place(0),
        kind: InputKind::Owned,
        shape: empty.clone().into(),
    };
    assert_eq!(
        verify_with_product_inputs(
            &program(vec![]),
            &[],
            &[],
            std::slice::from_ref(&input),
            &Default::default(),
        )
        .unwrap_err()
        .code,
        "O201"
    );
    verify_with_product_inputs(
        &program(vec![Op::Drop { place: Place(0) }]),
        &[],
        &[],
        &[input],
        &Default::default(),
    )
    .unwrap();
    let copy = shared_creation_context();
    let copy = copy
        .affine_ownership_alternatives(Type::Defined(12), Default::default())
        .unwrap();
    assert_eq!(
        verify_with_product_inputs(
            &program(vec![]),
            &[],
            &[],
            &[TypedProductInput {
                place: Place(0),
                kind: InputKind::Owned,
                shape: copy
            }],
            &Default::default(),
        )
        .unwrap_err()
        .code,
        "O107"
    );
}

#[test]
fn product_construction_uses_actual_nested_tags_and_never_inactive_owners() {
    let context = shared_transition_context(8);
    let union = affine_union(&context, 7);
    let product = context
        .affine_ownership_alternatives(Type::Defined(8), Default::default())
        .unwrap();
    for selected in union.alternatives() {
        verify_with_typed_inputs(
            &program(vec![
                Op::PackProducts {
                    place: Place(1),
                    region: Region(0),
                    shape: product.clone(),
                    fields: vec![(0, Place(0))],
                },
                Op::PathTake {
                    parent_in: Place(1),
                    parent_out: Place(2),
                    field_out: Some(Place(3)),
                    path: vec![0],
                },
                Op::CheckActiveVariant {
                    place: Place(3),
                    variant: selected.active_variant().unwrap(),
                },
                Op::Drop { place: Place(2) },
                Op::Drop { place: Place(3) },
            ]),
            &[TypedInput {
                place: Place(0),
                kind: InputKind::Owned,
                shape: selected.clone(),
            }],
            &Default::default(),
        )
        .unwrap();
        for atomic in [false, true] {
            let flow = shared_transition_branches(
                vec![
                    Op::PackProducts {
                        place: Place(1),
                        region: Region(0),
                        shape: product.clone(),
                        fields: vec![(0, Place(0))],
                    },
                    Op::SharedNew {
                        from: Some(Place(1)),
                        to: Place(10),
                        region: Region(0),
                        shape: binding_shape(&context, if atomic { 13 } else { 9 }),
                        payload: product.clone(),
                    },
                    shared_transition(&context, atomic, false, Place(10)),
                ],
                vec![
                    Op::VariantConsume {
                        parent: Place(20),
                        output: Some(Place(21)),
                        variant: 0,
                    },
                    Op::Drop { place: Place(21) },
                ],
                vec![
                    Op::VariantConsume {
                        parent: Place(20),
                        output: Some(Place(21)),
                        variant: 1,
                    },
                    Op::SharedDrop { place: Place(21) },
                ],
            );
            verify_with_typed_inputs(
                &flow,
                &[TypedInput {
                    place: Place(0),
                    kind: InputKind::Owned,
                    shape: selected.clone(),
                }],
                &Default::default(),
            )
            .unwrap();
        }
    }
    verify_with_product_inputs(
        &program(vec![
            Op::PackProducts {
                place: Place(1),
                region: Region(0),
                shape: product,
                fields: vec![(0, Place(0))],
            },
            Op::Drop { place: Place(1) },
        ]),
        &[],
        &[TypedUnionInput {
            place: Place(0),
            kind: InputKind::Owned,
            shape: union,
        }],
        &[],
        &Default::default(),
    )
    .unwrap();
}

#[test]
fn ordinary_root_sums_and_nested_records_share_and_extract_through_full_contracts() {
    for payload in [7, 8] {
        let context = shared_transition_context(payload);
        let contract = context
            .affine_ownership_alternatives(Type::Defined(payload), Default::default())
            .unwrap();
        for atomic in [false, true] {
            let prefix = vec![
                Op::SharedNew {
                    from: Some(Place(0)),
                    to: Place(10),
                    region: Region(0),
                    shape: binding_shape(&context, if atomic { 13 } else { 9 }),
                    payload: contract.clone(),
                },
                shared_transition(&context, atomic, false, Place(10)),
            ];
            let flow = shared_transition_branches(
                prefix,
                vec![
                    Op::VariantConsume {
                        parent: Place(20),
                        output: Some(Place(21)),
                        variant: 0,
                    },
                    Op::Drop { place: Place(21) },
                ],
                vec![
                    Op::VariantConsume {
                        parent: Place(20),
                        output: Some(Place(21)),
                        variant: 1,
                    },
                    Op::SharedDrop { place: Place(21) },
                ],
            );
            let variants = if payload == 7 {
                vec![TypedUnionInput {
                    place: Place(0),
                    kind: InputKind::Owned,
                    shape: affine_union(&context, 7),
                }]
            } else {
                vec![]
            };
            let products = if payload == 8 {
                vec![TypedProductInput {
                    place: Place(0),
                    kind: InputKind::Owned,
                    shape: contract.clone(),
                }]
            } else {
                vec![]
            };
            verify_with_product_inputs(&flow, &[], &variants, &products, &Default::default())
                .unwrap();
        }
    }
}

#[test]
fn product_entry_and_constructor_keep_root_identity_and_intrinsic_guards_closed() {
    let context = shared_transition_context(8);
    let union = context
        .affine_ownership_alternatives(Type::Defined(7), Default::default())
        .unwrap();
    let intrinsic = intrinsic_outcome_context()
        .affine_ownership_alternatives(Type::Defined(13), Default::default())
        .unwrap();
    for shape in [union, intrinsic] {
        let input = TypedProductInput {
            place: Place(0),
            kind: InputKind::Owned,
            shape: shape.clone(),
        };
        assert_eq!(
            verify_with_product_inputs(&program(vec![]), &[], &[], &[input], &Default::default(),)
                .unwrap_err()
                .code,
            "O107"
        );
        assert_eq!(
            verify(
                &program(vec![Op::PackProducts {
                    place: Place(0),
                    region: Region(0),
                    shape,
                    fields: vec![],
                }]),
                &Default::default()
            )
            .unwrap_err()
            .code,
            "O107"
        );
    }
}

#[test]
fn copy_sum_and_nested_copy_record_payloads_require_no_owner_in_either_sharing_family() {
    let context = shared_creation_context();
    for (payload, strong, outcome) in [(20, 21, 23), (20, 22, 24), (25, 26, 28), (25, 27, 29)] {
        let contract = context
            .affine_ownership_alternatives(Type::Defined(payload), Default::default())
            .unwrap();
        let creation = Op::SharedNew {
            from: None,
            to: Place(0),
            region: Region(0),
            shape: binding_shape(&context, strong),
            payload: contract,
        };
        verify(
            &shared_transition_branches(
                vec![
                    creation.clone(),
                    Op::SharedUnwrap {
                        from: Place(0),
                        to: Place(20),
                        outcome: affine_union(&context, outcome),
                    },
                ],
                vec![Op::VariantConsume {
                    parent: Place(20),
                    output: None,
                    variant: 0,
                }],
                vec![
                    Op::VariantConsume {
                        parent: Place(20),
                        output: Some(Place(21)),
                        variant: 1,
                    },
                    Op::SharedDrop { place: Place(21) },
                ],
            ),
            &Default::default(),
        )
        .unwrap();
        let mut wrong_mode = creation;
        if let Op::SharedNew { from, to, .. } = &mut wrong_mode {
            *from = Some(Place(0));
            *to = Place(1);
        }
        assert_eq!(
            verify(&program(vec![wrong_mode]), &Default::default())
                .unwrap_err()
                .code,
            "O107"
        );
    }
}

fn variant_field_install_context() -> TypeContext {
    let mut raw = RawTypeTable::legacy();
    let identity = |name: &str| NominalIdentity {
        source_digest: [98; 32],
        declaration: name.into(),
        arguments: vec![],
    };
    let field = |name: &str, ty| Field {
        name: name.into(),
        ty,
    };
    raw.types.extend([
        TypeDefinition::TaggedUnion {
            identity: identity("FieldChoice"),
            variants: vec![
                Variant {
                    name: "Empty".into(),
                    fields: vec![],
                },
                Variant {
                    name: "One".into(),
                    fields: vec![field("value", 5)],
                },
                Variant {
                    name: "Two".into(),
                    fields: vec![field("left", 5), field("right", 5)],
                },
            ],
        },
        TypeDefinition::Record {
            identity: identity("ChoiceRecord"),
            fields: vec![field("choice", 6), field("keep", 5)],
        },
        TypeDefinition::Record {
            identity: identity("OuterChoiceRecord"),
            fields: vec![field("inner", 7), field("spare", 5), field("copy", 0)],
        },
        TypeDefinition::TaggedUnion {
            identity: identity("RootChoice"),
            variants: vec![Variant {
                name: "Record".into(),
                fields: vec![field("record", 8)],
            }],
        },
    ]);
    TypeContext::validate(&raw, &Default::default()).unwrap()
}

fn variant_field_record(context: &TypeContext, index: usize, tag: usize) -> OwnershipShape {
    let path = if index == 7 { &[0][..] } else { &[0, 0][..] };
    context
        .affine_ownership_alternatives(Type::Defined(index), Default::default())
        .unwrap()
        .alternatives()
        .iter()
        .find(|shape| shape.project(path).unwrap().active_variant() == Some(tag))
        .unwrap()
        .clone()
}

#[test]
fn same_nominal_field_replacement_and_reinit_eliminate_actual_new_tag_for_take_and_inout() {
    let context = variant_field_install_context();
    let choice = affine_union(&context, 6);
    for (old, new) in [(0, 2), (2, 0), (1, 2), (2, 1)] {
        for replace in [false, true] {
            for kind in [InputKind::Owned, InputKind::Exclusive, InputKind::Shared] {
                let inputs = [
                    TypedInput {
                        place: Place(0),
                        kind,
                        shape: variant_field_record(&context, 8, old),
                    },
                    TypedInput {
                        place: Place(10),
                        kind: InputKind::Owned,
                        shape: choice.case(new).unwrap().clone(),
                    },
                ];
                let mut operations = vec![];
                if !replace {
                    operations.extend([
                        Op::PathTake {
                            parent_in: Place(0),
                            parent_out: Place(0),
                            field_out: Some(Place(20)),
                            path: vec![0, 0],
                        },
                        Op::Drop { place: Place(20) },
                    ]);
                }
                operations.push(if replace {
                    Op::PathReplace {
                        parent_in: Place(0),
                        parent_out: Place(1),
                        incoming: Some(Place(10)),
                        path: vec![0, 0],
                    }
                } else {
                    Op::PathInit {
                        parent_in: Place(0),
                        parent_out: Place(1),
                        incoming: Some(Place(10)),
                        path: vec![0, 0],
                    }
                });
                operations.extend([
                    Op::PathTake {
                        parent_in: Place(1),
                        parent_out: Place(2),
                        field_out: Some(Place(21)),
                        path: vec![0, 0],
                    },
                    Op::CheckActiveVariant {
                        place: Place(21),
                        variant: new,
                    },
                    Op::PathInit {
                        parent_in: Place(2),
                        parent_out: Place(3),
                        incoming: Some(Place(21)),
                        path: vec![0, 0],
                    },
                ]);
                if kind == InputKind::Owned {
                    operations.push(Op::Drop { place: Place(3) });
                }
                let result =
                    verify_with_typed_inputs(&program(operations), &inputs, &Default::default());
                if kind == InputKind::Shared {
                    assert_eq!(result.unwrap_err().code, "O101");
                } else {
                    assert_eq!(result.unwrap().exit_summaries()[0].retained_allocations, 0);
                }
            }
        }
    }
}

#[test]
fn whole_record_field_install_keeps_actual_nested_selection_and_copy_field_mode() {
    let context = variant_field_install_context();
    let inputs = [
        TypedInput {
            place: Place(0),
            kind: InputKind::Owned,
            shape: variant_field_record(&context, 8, 0),
        },
        TypedInput {
            place: Place(10),
            kind: InputKind::Owned,
            shape: variant_field_record(&context, 7, 2),
        },
    ];
    verify_with_typed_inputs(
        &program(vec![
            Op::PathReplace {
                parent_in: Place(0),
                parent_out: Place(1),
                incoming: Some(Place(10)),
                path: vec![0],
            },
            Op::PathReplace {
                parent_in: Place(1),
                parent_out: Place(1),
                incoming: None,
                path: vec![2],
            },
            Op::PathTake {
                parent_in: Place(1),
                parent_out: Place(2),
                field_out: Some(Place(20)),
                path: vec![0, 0],
            },
            Op::CheckActiveVariant {
                place: Place(20),
                variant: 2,
            },
            Op::Drop { place: Place(20) },
            Op::Drop { place: Place(2) },
        ]),
        &inputs,
        &Default::default(),
    )
    .unwrap();
}

#[test]
fn changed_field_install_does_not_heal_unrelated_holes_or_complete_incomplete_inout() {
    let context = variant_field_install_context();
    for kind in [InputKind::Owned, InputKind::Exclusive] {
        let inputs = [
            TypedInput {
                place: Place(0),
                kind,
                shape: variant_field_record(&context, 8, 0),
            },
            TypedInput {
                place: Place(10),
                kind: InputKind::Owned,
                shape: affine_union(&context, 6).case(2).unwrap().clone(),
            },
        ];
        let prefix = vec![
            Op::PathTake {
                parent_in: Place(0),
                parent_out: Place(0),
                field_out: Some(Place(20)),
                path: vec![1],
            },
            Op::Drop { place: Place(20) },
            Op::PathReplace {
                parent_in: Place(0),
                parent_out: Place(1),
                incoming: Some(Place(10)),
                path: vec![0, 0],
            },
        ];
        let mut read = prefix.clone();
        read.push(Op::AccessPath {
            place: Place(1),
            path: vec![1],
            kind: AccessKind::Read,
        });
        assert_eq!(
            verify_with_typed_inputs(&program(read), &inputs, &Default::default())
                .unwrap_err()
                .code,
            "O104"
        );
        if kind == InputKind::Exclusive {
            assert_eq!(
                verify_with_typed_inputs(&program(prefix), &inputs, &Default::default())
                    .unwrap_err()
                    .code,
                "O104"
            );
        }
    }
}

#[test]
fn changed_field_install_rejects_foreign_context_aliasing_and_missing_affine_empty_owner() {
    let context = variant_field_install_context();
    let foreign = variant_field_install_context();
    for (incoming, shape, code) in [
        (
            Some(Place(10)),
            affine_union(&foreign, 6).case(2).unwrap().clone(),
            "O107",
        ),
        (
            Some(Place(0)),
            affine_union(&context, 6).case(2).unwrap().clone(),
            "O103",
        ),
        (
            None,
            affine_union(&context, 6).case(0).unwrap().clone(),
            "O107",
        ),
    ] {
        assert_eq!(
            verify_with_typed_inputs(
                &program(vec![Op::PathReplace {
                    parent_in: Place(0),
                    parent_out: Place(1),
                    incoming,
                    path: vec![0, 0],
                }]),
                &[
                    TypedInput {
                        place: Place(0),
                        kind: InputKind::Owned,
                        shape: variant_field_record(&context, 8, 0),
                    },
                    TypedInput {
                        place: Place(10),
                        kind: InputKind::Owned,
                        shape
                    },
                ],
                &Default::default(),
            )
            .unwrap_err()
            .code,
            code
        );
    }
}

#[test]
fn changed_install_keeps_sum_crossing_closed_and_exact_legacy_payload_receipts_revision_bound() {
    let context = variant_field_install_context();
    let root = affine_union(&context, 9)
        .alternatives()
        .iter()
        .find(|shape| shape.project(&[0, 0, 0]).unwrap().active_variant() == Some(0))
        .unwrap()
        .clone();
    for new in [0, 2] {
        let inputs = [
            TypedInput {
                place: Place(0),
                kind: InputKind::Owned,
                shape: root.clone(),
            },
            TypedInput {
                place: Place(10),
                kind: InputKind::Owned,
                shape: affine_union(&context, 6).case(new).unwrap().clone(),
            },
        ];
        let prefix = vec![
            Op::VariantRefine {
                place: Place(0),
                guard: VariantGuardId(1),
                variant: 0,
            },
            Op::VariantPath {
                parent: Place(0),
                guard: VariantGuardId(1),
                path: vec![0, 0, 0],
                action: VariantPathAction::Replace {
                    parent_out: Place(0),
                    incoming: Some(Place(10)),
                },
            },
        ];
        let mut complete = prefix.clone();
        complete.extend([
            Op::VariantEnd {
                guard: VariantGuardId(1),
            },
            Op::Drop { place: Place(0) },
        ]);
        let result = verify_with_typed_inputs(&program(complete), &inputs, &Default::default());
        if new == 2 {
            assert_eq!(result.unwrap_err().code, "O107");
        } else {
            result.unwrap();
            let mut stale = prefix;
            stale.push(Op::VariantPath {
                parent: Place(0),
                guard: VariantGuardId(1),
                path: vec![0, 0, 0],
                action: VariantPathAction::Access(AccessKind::Read),
            });
            assert_eq!(
                verify_with_typed_inputs(&program(stale), &inputs, &Default::default())
                    .unwrap_err()
                    .code,
                "O107"
            );
        }
    }
}

#[test]
fn case_varying_field_installs_preserve_correlated_sibling_holes() {
    let context = variant_field_install_context();
    let input = TypedInput {
        place: Place(0),
        kind: InputKind::Owned,
        shape: variant_field_record(&context, 7, 0),
    };
    let make_program = |read_sibling| {
        let mut joined = vec![
            Op::CallBoundaryVariants {
                callee: "ordinary_choice_factory".into(),
                takes: vec![],
                ordinary_results: vec![],
                results: vec![(Place(10), affine_union(&context, 6))],
            },
            Op::PathReplace {
                parent_in: Place(0),
                parent_out: Place(1),
                incoming: Some(Place(10)),
                path: vec![0],
            },
        ];
        if read_sibling {
            joined.push(Op::AccessPath {
                place: Place(1),
                path: vec![1],
                kind: AccessKind::Read,
            });
        }
        joined.push(Op::Drop { place: Place(1) });
        OwnershipProgram {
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
                        Op::PathTake {
                            parent_in: Place(0),
                            parent_out: Place(0),
                            field_out: Some(Place(20)),
                            path: vec![1],
                        },
                        Op::Drop { place: Place(20) },
                    ],
                    terminator: Terminator::Goto(BlockId(3)),
                },
                BasicBlock {
                    id: BlockId(2),
                    operations: vec![],
                    terminator: Terminator::Goto(BlockId(3)),
                },
                BasicBlock {
                    id: BlockId(3),
                    operations: joined,
                    terminator: Terminator::Return,
                },
            ],
        }
    };
    let proof = verify_with_typed_inputs(
        &make_program(false),
        std::slice::from_ref(&input),
        &Default::default(),
    )
    .unwrap();
    for exit in proof.exit_summaries() {
        assert_eq!(exit.retained_allocations, 0);
        assert_eq!(exit.returned_allocations, 0);
        assert_eq!(exit.pending_jobs, 0);
    }
    assert_eq!(
        verify_with_typed_inputs(&make_program(true), &[input], &Default::default())
            .unwrap_err()
            .code,
        "O104",
    );
}

fn source_only_call_program() -> OwnershipProgram {
    use khan::ast::{ParameterMode, SignatureOrigin};
    use khan::check::LanguageProfile;
    use khan::kir;
    let source =
        khan::shared_source_types::compile("", &["AtomicWeak[i64]"], &Default::default()).unwrap();
    let input = kir::Value {
        id: kir::ValueId(0),
        ty: InterfaceSort::Data(Type::I64),
    };
    let output = kir::Value {
        id: kir::ValueId(1),
        ty: InterfaceSort::Data(Type::I64),
    };
    let function = |name: &str, instructions, returned| kir::Function {
        name: name.into(),
        inputs: vec![Type::I64.into()],
        input_modes: vec![ParameterMode::Copy],
        outputs: vec![Type::I64.into()],
        result_loans: vec![None],
        entry: kir::BlockId(0),
        source_names: Default::default(),
        blocks: vec![kir::BasicBlock {
            id: kir::BlockId(0),
            parameters: vec![input],
            instructions,
            terminator: kir::Terminator::Return(vec![returned]),
        }],
    };
    let program = kir::Program {
        controls: vec![],
        types: source.context().raw_table(),
        profile: LanguageProfile::ReturnedLoansExperiment0,
        source_interfaces: ["caller", "identity"]
            .into_iter()
            .map(|name| {
                (
                    name.into(),
                    kir::SourceInterface {
                        signature_origin: SignatureOrigin::Explicit,
                        declared_effects: None,
                        export_allowed: false,
                    },
                )
            })
            .collect(),
        functions: vec![
            function(
                "caller",
                vec![kir::Instruction {
                    kind: kir::InstructionKind::Call {
                        callee: "identity".into(),
                        arguments: vec![input],
                        outputs: vec![output],
                    },
                    span: Default::default(),
                }],
                output,
            ),
            function("identity", vec![], input),
        ],
    };
    let verified =
        kir::verify_shared_affine(&source, source.roots(), program, &Default::default()).unwrap();
    let obligations = verified.ownership("caller").unwrap();
    assert!(
        obligations
            .exit_summaries()
            .iter()
            .all(|exit| exit.retained_allocations == 0 && exit.pending_jobs == 0)
    );
    obligations.program().clone()
}

fn assert_all_public_raw_routes_reject_source_call(program: &OwnershipProgram) {
    let limits = VerificationLimits::default();
    for result in [
        verify(program, &limits),
        verify_with_inputs(program, &[], &limits),
        verify_with_typed_inputs(program, &[], &limits),
        verify_with_variant_inputs(program, &[], &[], &limits),
        verify_with_product_inputs(program, &[], &[], &[], &limits),
    ] {
        assert_eq!(result.unwrap_err().code, "O107");
    }
}

#[test]
fn cloned_authenticated_source_call_cannot_replay_through_any_public_raw_verifier() {
    let cloned = source_only_call_program();
    assert_all_public_raw_routes_reject_source_call(&cloned);
    let operation = cloned
        .blocks
        .iter()
        .flat_map(|block| &block.operations)
        .find(|operation| matches!(operation, Op::SourceAffineCall { .. }))
        .unwrap()
        .clone();
    assert_all_public_raw_routes_reject_source_call(&program(vec![operation.clone()]));
    let mut unreachable = program(vec![]);
    unreachable.blocks.push(BasicBlock {
        id: BlockId(1),
        operations: vec![operation],
        terminator: Terminator::Trap,
    });
    assert_all_public_raw_routes_reject_source_call(&unreachable);
    // An authenticated descriptor cannot contaminate later unrelated verification.
    assert_eq!(
        verify(&program(vec![]), &Default::default())
            .unwrap()
            .exit_summaries()[0]
            .retained_allocations,
        0
    );
}

#[test]
fn cloned_authenticated_payload_operation_rejects_every_public_raw_route_before_reachability() {
    use khan::ast::{ParameterMode, SignatureOrigin};
    use khan::check::LanguageProfile;
    use khan::kir;
    for family in ["LocalShared", "AtomicShared"] {
        let source = khan::shared_source_types::compile(
            "",
            &[&format!("{family}[Buffer<i64>]")],
            &Default::default(),
        )
        .unwrap();
        let owner = kir::Value {
            id: kir::ValueId(0),
            ty: source
                .context()
                .ground_type_of(&source.roots()[0])
                .unwrap()
                .into(),
        };
        let view = kir::Value {
            id: kir::ValueId(1),
            ty: InterfaceSort::Data(Type::BufferI64),
        };
        let length = kir::Value {
            id: kir::ValueId(2),
            ty: InterfaceSort::Data(Type::I64),
        };
        let instruction = |kind| kir::Instruction {
            kind,
            span: Default::default(),
        };
        let typed = kir::Program {
            controls: vec![],
            types: source.context().raw_table(),
            profile: LanguageProfile::ReturnedLoansExperiment0,
            source_interfaces: [(
                "read".into(),
                kir::SourceInterface {
                    signature_origin: SignatureOrigin::Explicit,
                    declared_effects: None,
                    export_allowed: false,
                },
            )]
            .into_iter()
            .collect(),
            functions: vec![kir::Function {
                name: "read".into(),
                inputs: vec![owner.ty],
                input_modes: vec![ParameterMode::In],
                outputs: vec![],
                result_loans: vec![],
                entry: kir::BlockId(0),
                source_names: Default::default(),
                blocks: vec![kir::BasicBlock {
                    id: kir::BlockId(0),
                    parameters: vec![owner],
                    instructions: vec![
                        instruction(kir::InstructionKind::SharedPayloadBorrow {
                            input: owner,
                            output: view,
                        }),
                        instruction(kir::InstructionKind::BufferLen {
                            buffer: view,
                            output: length,
                        }),
                        instruction(kir::InstructionKind::ViewEnd {
                            input: view,
                            conditional: false,
                        }),
                    ],
                    terminator: kir::Terminator::Return(vec![]),
                }],
            }],
        };
        let proof =
            kir::verify_shared_affine(&source, source.roots(), typed, &Default::default()).unwrap();
        let obligations = proof.ownership("read").unwrap();
        assert_eq!(obligations.exit_summaries()[0].retained_allocations, 0);
        let operation = obligations
            .program()
            .blocks
            .iter()
            .flat_map(|block| &block.operations)
            .find(|operation| matches!(operation, Op::SharedPayloadBorrow { .. }))
            .unwrap()
            .clone();
        assert_all_public_raw_routes_reject_source_call(obligations.program());
        assert_all_public_raw_routes_reject_source_call(&program(vec![operation.clone()]));
        let mut unreachable = program(vec![]);
        unreachable.blocks.push(BasicBlock {
            id: BlockId(1),
            operations: vec![operation],
            terminator: Terminator::Trap,
        });
        assert_all_public_raw_routes_reject_source_call(&unreachable);
    }
}

#[test]
fn cloned_source_payload_exit_cannot_replay_before_reachability_on_any_public_route() {
    use khan::ast::{LoanPathStep, ParameterMode, ResultLoan, SignatureOrigin};
    use khan::check::LanguageProfile;
    use khan::kir;
    use khan::type_context::SharedHandleFamily;
    for (name, family) in [
        ("LocalShared", SharedHandleFamily::LocalStrong),
        ("AtomicShared", SharedHandleFamily::AtomicStrong),
    ] {
        let source = khan::shared_source_types::compile(
            "",
            &[&format!("{name}[Buffer<i64>]"), "Buffer<i64>"],
            &Default::default(),
        )
        .unwrap();
        let owner = kir::Value {
            id: kir::ValueId(0),
            ty: source
                .context()
                .ground_type_of(&source.roots()[0])
                .unwrap()
                .into(),
        };
        let view = kir::Value {
            id: kir::ValueId(1),
            ty: InterfaceSort::Data(Type::BufferI64),
        };
        let typed = kir::Program {
            controls: vec![],
            types: source.context().raw_table(),
            profile: LanguageProfile::ReturnedLoansExperiment0,
            source_interfaces: [(
                "borrow".into(),
                kir::SourceInterface {
                    signature_origin: SignatureOrigin::Explicit,
                    declared_effects: None,
                    export_allowed: false,
                },
            )]
            .into_iter()
            .collect(),
            functions: vec![kir::Function {
                name: "borrow".into(),
                inputs: vec![owner.ty],
                input_modes: vec![ParameterMode::In],
                outputs: vec![view.ty],
                result_loans: vec![Some(ResultLoan {
                    input: 0,
                    path: vec![LoanPathStep::SharedPayload { family }],
                    mode: ParameterMode::In,
                })],
                entry: kir::BlockId(0),
                source_names: Default::default(),
                blocks: vec![kir::BasicBlock {
                    id: kir::BlockId(0),
                    parameters: vec![owner],
                    instructions: vec![kir::Instruction {
                        kind: kir::InstructionKind::SharedPayloadBorrow {
                            input: owner,
                            output: view,
                        },
                        span: Default::default(),
                    }],
                    terminator: kir::Terminator::Return(vec![view]),
                }],
            }],
        };
        let proof =
            kir::verify_shared_affine(&source, source.roots(), typed, &Default::default()).unwrap();
        let obligations = proof.ownership("borrow").unwrap();
        let fact = &obligations.exit_summaries()[0].source_returned_borrows[0];
        assert_eq!(fact.input_ordinal(), 0);
        assert_eq!(fact.path(), &[LoanPathStep::SharedPayload { family }]);
        assert_eq!(fact.kind(), LoanKind::Shared);
        assert_eq!(fact.region(), Region(0));
        assert_eq!(
            fact.payload_chain()
                .next()
                .unwrap()
                .0
                .shared_handle()
                .unwrap()
                .0,
            family
        );
        let operation = obligations
            .program()
            .blocks
            .iter()
            .flat_map(|b| &b.operations)
            .find(|op| matches!(op, Op::ReturnSourceBorrowedResults { .. }))
            .unwrap()
            .clone();
        assert_all_public_raw_routes_reject_source_call(obligations.program());
        assert_all_public_raw_routes_reject_source_call(&program(vec![operation.clone()]));
        let mut unreachable = program(vec![]);
        unreachable.blocks.push(BasicBlock {
            id: BlockId(9),
            operations: vec![operation],
            terminator: Terminator::Trap,
        });
        assert_all_public_raw_routes_reject_source_call(&unreachable);
    }
}

#[test]
fn source_owned_exit_facts_keep_copy_gaps_and_authentic_batches_never_replay_raw() {
    use khan::ast::{ParameterMode, SignatureOrigin};
    use khan::check::LanguageProfile;
    use khan::kir;
    for family in ["LocalShared", "LocalWeak", "AtomicShared", "AtomicWeak"] {
        let source = khan::shared_source_types::compile(
            "",
            &[&format!("{family}[i64]")],
            &Default::default(),
        )
        .unwrap();
        let owner_type = source.context().ground_type_of(&source.roots()[0]).unwrap();
        let values = [
            kir::Value {
                id: kir::ValueId(0),
                ty: InterfaceSort::Data(Type::I64),
            },
            kir::Value {
                id: kir::ValueId(1),
                ty: InterfaceSort::Data(Type::I64),
            },
            kir::Value {
                id: kir::ValueId(2),
                ty: owner_type.into(),
            },
        ];
        let output = kir::Value {
            id: kir::ValueId(3),
            ty: owner_type.into(),
        };
        let typed = kir::Program {
            controls: vec![],
            types: source.context().raw_table(),
            profile: LanguageProfile::ReturnedLoansExperiment0,
            source_interfaces: [(
                "f".into(),
                kir::SourceInterface {
                    signature_origin: SignatureOrigin::Explicit,
                    declared_effects: None,
                    export_allowed: false,
                },
            )]
            .into_iter()
            .collect(),
            functions: vec![kir::Function {
                name: "f".into(),
                inputs: vec![Type::I64.into(), Type::I64.into(), owner_type.into()],
                input_modes: vec![
                    ParameterMode::Copy,
                    ParameterMode::Copy,
                    ParameterMode::Take,
                ],
                outputs: vec![Type::I64.into(), owner_type.into()],
                result_loans: vec![None, None],
                entry: kir::BlockId(0),
                source_names: Default::default(),
                blocks: vec![kir::BasicBlock {
                    id: kir::BlockId(0),
                    parameters: values.to_vec(),
                    instructions: vec![kir::Instruction {
                        kind: kir::InstructionKind::OwnerMove {
                            input: values[2],
                            output,
                        },
                        span: Default::default(),
                    }],
                    terminator: kir::Terminator::Return(vec![values[1], output]),
                }],
            }],
        };
        let proof =
            kir::verify_shared_affine(&source, source.roots(), typed, &Default::default()).unwrap();
        let ownership = proof.ownership("f").unwrap();
        let summary = &ownership.exit_summaries()[0];
        assert_eq!(summary.source_owned_results.len(), 1);
        assert!(summary.source_returned_borrows.is_empty());
        let result = &summary.source_owned_results[0];
        assert_eq!(result.result_ordinal(), 1);
        assert_eq!(result.input_dependencies(), &[2]);
        assert_eq!(result.shape().ground_type(), owner_type);
        let batch = ownership
            .program()
            .blocks
            .iter()
            .flat_map(|block| &block.operations)
            .find(|operation| matches!(operation, Op::ReturnSourceOwnedResults { .. }))
            .unwrap()
            .clone();
        assert_all_public_raw_routes_reject_source_call(&program(vec![batch.clone()]));
        let mut unreachable = program(vec![]);
        unreachable.blocks.push(BasicBlock {
            id: BlockId(9),
            operations: vec![batch],
            terminator: Terminator::Trap,
        });
        assert_all_public_raw_routes_reject_source_call(&unreachable);
        assert!(
            verify(&program(vec![]), &Default::default())
                .unwrap()
                .exit_summaries()[0]
                .source_owned_results
                .is_empty()
        );
    }
}
