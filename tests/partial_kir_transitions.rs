use khan::ast::{ParameterMode, Type};
use khan::check::LanguageProfile;
use khan::kir::*;
use khan::type_context::{Field, NominalIdentity, RawTypeTable, TypeDefinition};

fn value(id: usize, ty: Type) -> Value {
    Value {
        id: ValueId(id),
        ty: ty.into(),
    }
}
fn parent(id: usize) -> Value {
    value(id, Type::Defined(6))
}
fn instruction(kind: InstructionKind) -> Instruction {
    Instruction {
        kind,
        span: Default::default(),
    }
}
fn drop_record(owner: Value) -> Instruction {
    instruction(InstructionKind::OwnerDrop {
        owner,
        conditional: false,
    })
}
fn drop_buffer(buffer: Value) -> Instruction {
    instruction(InstructionKind::BufferDrop {
        buffer,
        conditional: false,
    })
}
fn take(parent_in: Value, parent_out: Value, output: Value, path: Vec<usize>) -> Instruction {
    instruction(InstructionKind::OwnerFieldTake {
        parent_in,
        parent_out,
        output,
        path,
    })
}
fn program(instructions: Vec<Instruction>) -> Program {
    let mut types = RawTypeTable::legacy();
    types.types.push(TypeDefinition::Record {
        identity: NominalIdentity {
            source_digest: [69; 32],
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
    Program {
        controls: vec![],
        types,
        profile: LanguageProfile::DataTypesExperiment0,
        source_interfaces: [(
            "modify".into(),
            SourceInterface {
                signature_origin: khan::ast::SignatureOrigin::Explicit,
                declared_effects: None,
                export_allowed: false,
            },
        )]
        .into(),
        functions: vec![Function {
            name: "modify".into(),
            inputs: vec![parent(0).ty],
            input_modes: vec![ParameterMode::Take],
            outputs: vec![],
            result_loans: vec![],
            entry: BlockId(0),
            source_names: Default::default(),
            blocks: vec![BasicBlock {
                id: BlockId(0),
                parameters: vec![parent(0)],
                instructions,
                terminator: Terminator::Return(vec![]),
            }],
        }],
    }
}

#[test]
fn actual_two_result_ssa_extracts_first_and_all_owner_fields() {
    let left = value(2, Type::BufferI64);
    let right = value(4, Type::BufferI64);
    let ir = verify(
        program(vec![
            take(parent(0), parent(1), left, vec![0]),
            take(parent(1), parent(3), right, vec![1]),
            instruction(InstructionKind::OwnerRecordField {
                record: parent(3),
                output: value(5, Type::I64),
                field: 2,
            }),
            drop_buffer(left),
            drop_buffer(right),
            drop_record(parent(3)),
        ]),
        &Default::default(),
    )
    .unwrap();
    assert_eq!(
        ir.resource_ir().functions()["modify"]
            .certificate()
            .exit_summaries()[0]
            .retained_allocations,
        0
    );
}

#[test]
fn taking_copy_field_creates_hole_and_reinitialization_restores_it() {
    let marker = value(2, Type::I64);
    verify(
        program(vec![
            take(parent(0), parent(1), marker, vec![2]),
            instruction(InstructionKind::OwnerFieldInit {
                parent_in: parent(1),
                parent_out: parent(3),
                incoming: marker,
                path: vec![2],
            }),
            instruction(InstructionKind::OwnerRecordField {
                record: parent(3),
                output: value(4, Type::I64),
                field: 2,
            }),
            drop_record(parent(3)),
        ]),
        &Default::default(),
    )
    .unwrap();
}

#[test]
fn stale_parent_and_absent_field_are_rejected_by_resource_authority() {
    for record in [parent(0), parent(1)] {
        let p = program(vec![
            take(parent(0), parent(1), value(2, Type::I64), vec![2]),
            instruction(InstructionKind::OwnerRecordField {
                record,
                output: value(3, Type::I64),
                field: 2,
            }),
            drop_record(parent(1)),
        ]);
        let e = verify(p, &Default::default()).unwrap_err();
        assert_eq!(e.code, "E0300");
        assert!(
            e.message.contains(if record.id == ValueId(0) {
                "O100"
            } else {
                "O104"
            }),
            "{e}"
        );
    }
}

#[test]
fn restoring_owned_slot_consumes_incoming_once() {
    let extracted = value(2, Type::BufferI64);
    let good = program(vec![
        take(parent(0), parent(1), extracted, vec![0]),
        instruction(InstructionKind::OwnerFieldInit {
            parent_in: parent(1),
            parent_out: parent(3),
            incoming: extracted,
            path: vec![0],
        }),
        drop_record(parent(3)),
    ]);
    verify(good.clone(), &Default::default()).unwrap();
    let mut duplicate = good;
    duplicate.functions[0].blocks[0]
        .instructions
        .insert(2, drop_buffer(extracted));
    let e = verify(duplicate, &Default::default()).unwrap_err();
    assert_eq!(e.code, "E0300");
    assert!(e.message.contains("O100"), "{e}");
}

#[test]
fn replacing_initialized_field_drops_old_obligation_and_consumes_incoming() {
    let incoming = value(2, Type::BufferI64);
    verify(
        program(vec![
            take(parent(0), parent(1), incoming, vec![0]),
            instruction(InstructionKind::OwnerFieldReplace {
                parent_in: parent(1),
                parent_out: parent(3),
                incoming,
                path: vec![1],
            }),
            drop_record(parent(3)),
        ]),
        &Default::default(),
    )
    .unwrap();
}

#[test]
fn malformed_path_type_and_parent_outputs_reject_before_ownership_transition() {
    for (parent_out, output, path) in [
        (parent(1), value(2, Type::Bool), vec![2]),
        (parent(1), value(2, Type::BufferI64), vec![3]),
        (parent(1), value(2, Type::Defined(6)), vec![]),
        (parent(1), value(2, Type::BufferI64), vec![0; 256]),
        (
            value(1, Type::BufferI64),
            value(2, Type::BufferI64),
            vec![0],
        ),
    ] {
        let e = verify(
            program(vec![take(parent(0), parent_out, output, path)]),
            &Default::default(),
        )
        .unwrap_err();
        assert!(matches!(e.code, "K006" | "K900"), "{e}");
    }
}

#[test]
fn missing_extracted_cleanup_is_not_a_scalar_annotation() {
    let e = verify(
        program(vec![
            take(parent(0), parent(1), value(2, Type::BufferI64), vec![0]),
            drop_record(parent(1)),
        ]),
        &Default::default(),
    )
    .unwrap_err();
    assert_eq!(e.code, "E0300");
    assert!(e.message.contains("O201"), "{e}");
}

fn restored_diamond(intermediate: bool, consuming: bool, stale_read: bool) -> Program {
    let mut p = program(vec![]);
    let condition = value(5, Type::Bool);
    let child = value(3, Type::BufferI64);
    let phi = parent(4);
    let join = BlockId(if intermediate { 4 } else { 3 });
    let moved_left = parent(8);
    let moved_right = parent(9);
    let mut unchanged = vec![];
    if consuming {
        unchanged.push(instruction(InstructionKind::OwnerMove {
            input: parent(0),
            output: moved_left,
        }));
    }
    let mut changed = vec![take(parent(0), parent(1), child, vec![0])];
    let mut continuation = vec![];
    if intermediate {
        continuation.push(instruction(InstructionKind::OwnerFieldInit {
            parent_in: parent(7),
            parent_out: parent(2),
            incoming: child,
            path: vec![0],
        }));
    } else {
        changed.push(instruction(InstructionKind::OwnerFieldInit {
            parent_in: parent(1),
            parent_out: parent(2),
            incoming: child,
            path: vec![0],
        }));
    }
    if consuming {
        let target = if intermediate {
            &mut continuation
        } else {
            &mut changed
        };
        target.push(instruction(InstructionKind::OwnerMove {
            input: parent(2),
            output: moved_right,
        }));
    }
    let mut joined = vec![instruction(InstructionKind::OwnerRecordField {
        record: if stale_read { parent(0) } else { phi },
        output: value(6, Type::I64),
        field: 2,
    })];
    joined.push(drop_record(phi));
    let blocks = &mut p.functions[0].blocks;
    *blocks = vec![
        BasicBlock {
            id: BlockId(0),
            parameters: vec![parent(0)],
            instructions: vec![instruction(InstructionKind::Constant {
                output: condition,
                value: khan::ast::Literal::Bool(true),
            })],
            terminator: Terminator::Branch {
                condition,
                then_edge: Edge {
                    target: BlockId(1),
                    arguments: vec![],
                },
                else_edge: Edge {
                    target: BlockId(2),
                    arguments: vec![],
                },
            },
        },
        BasicBlock {
            id: BlockId(1),
            parameters: vec![],
            instructions: unchanged,
            terminator: Terminator::Jump(Edge {
                target: join,
                arguments: vec![if consuming { moved_left } else { parent(0) }],
            }),
        },
        BasicBlock {
            id: BlockId(2),
            parameters: vec![],
            instructions: changed,
            terminator: Terminator::Jump(Edge {
                target: if intermediate { BlockId(3) } else { join },
                arguments: vec![if intermediate {
                    parent(1)
                } else if consuming {
                    moved_right
                } else {
                    parent(2)
                }],
            }),
        },
    ];
    if intermediate {
        blocks.push(BasicBlock {
            id: BlockId(3),
            parameters: vec![parent(7)],
            instructions: continuation,
            terminator: Terminator::Jump(Edge {
                target: join,
                arguments: vec![if consuming { moved_right } else { parent(2) }],
            }),
        });
    }
    blocks.push(BasicBlock {
        id: join,
        parameters: vec![phi],
        instructions: joined,
        terminator: Terminator::Return(vec![]),
    });
    p
}

#[test]
fn direct_and_intermediate_phi_cannot_resurrect_stale_parent_versions() {
    for intermediate in [false, true] {
        let e = verify(
            restored_diamond(intermediate, false, true),
            &Default::default(),
        )
        .unwrap_err();
        assert_eq!(e.code, "E0300");
        assert!(e.message.starts_with("O100 in modify:"), "{e}");
    }
}

#[test]
fn actual_consuming_edges_allow_restored_conditional_parent() {
    for intermediate in [false, true] {
        verify(
            restored_diamond(intermediate, true, false),
            &Default::default(),
        )
        .unwrap();
        let e = verify(
            restored_diamond(intermediate, true, true),
            &Default::default(),
        )
        .unwrap_err();
        assert_eq!(e.code, "E0300");
        assert!(e.message.contains("O100"), "{e}");
    }
}
