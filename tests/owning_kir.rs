use khan::ast::{ParameterMode, Type};
use khan::check::LanguageProfile;
use khan::kir::*;
use khan::type_context::{Field, NominalIdentity, RawTypeTable, TypeDefinition};
fn v(id: usize, ty: impl Into<khan::ast::InterfaceSort>) -> Value {
    Value {
        id: ValueId(id),
        ty: ty.into(),
    }
}
fn i(kind: InstructionKind) -> Instruction {
    Instruction {
        kind,
        span: Default::default(),
    }
}
fn pack() -> Program {
    let mut types = RawTypeTable::legacy();
    types.types.push(TypeDefinition::Record {
        identity: NominalIdentity {
            source_digest: [8; 32],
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
        ],
    });
    let a = v(0, Type::BufferI64);
    let b = v(1, Type::BufferI64);
    let p = v(2, Type::Defined(6));
    Program {
        controls: vec![],
        types,
        profile: LanguageProfile::DataTypesExperiment0,
        source_interfaces: [(
            "pack".into(),
            SourceInterface {
                signature_origin: khan::ast::SignatureOrigin::Explicit,
                declared_effects: None,
                export_allowed: false,
            },
        )]
        .into(),
        functions: vec![Function {
            name: "pack".into(),
            inputs: vec![a.ty, b.ty],
            input_modes: vec![ParameterMode::Take; 2],
            outputs: vec![],
            result_loans: vec![],
            entry: BlockId(0),
            source_names: Default::default(),
            blocks: vec![BasicBlock {
                id: BlockId(0),
                parameters: vec![a, b],
                instructions: vec![
                    i(InstructionKind::OwnerRecordConstruct {
                        output: p,
                        fields: vec![a, b],
                    }),
                    i(InstructionKind::OwnerDrop {
                        owner: p,
                        conditional: false,
                    }),
                ],
                terminator: Terminator::Return(vec![]),
            }],
        }],
    }
}
#[test]
fn owning_record_pack_is_in_the_actual_resource_certificate() {
    let ir = verify(pack(), &Default::default()).unwrap();
    assert_eq!(ir.resource_ir().functions()["pack"].places().len(), 3);
}
#[test]
fn duplicate_pack_child_is_not_two_owners() {
    let mut p = pack();
    if let InstructionKind::OwnerRecordConstruct { fields, .. } =
        &mut p.functions[0].blocks[0].instructions[0].kind
    {
        fields[1] = fields[0];
    }
    assert!(verify(p, &Default::default()).is_err());
}
#[test]
fn removing_whole_drop_leaves_a_real_obligation() {
    let mut p = pack();
    p.functions[0].blocks[0].instructions.pop();
    assert!(verify(p, &Default::default()).is_err());
}
#[test]
fn copy_construct_cannot_hide_a_buffer() {
    let mut p = pack();
    let first = &mut p.functions[0].blocks[0].instructions[0].kind;
    if let InstructionKind::OwnerRecordConstruct { output, fields } = first {
        *first = InstructionKind::RecordConstruct {
            output: *output,
            fields: fields.clone(),
        };
    }
    assert!(verify(p, &Default::default()).is_err());
}
#[test]
fn scoped_view_is_borrowed_not_a_new_buffer_owner() {
    let mut p = pack();
    let owner = v(2, Type::Defined(6));
    let view = v(3, Type::BufferI64);
    p.functions[0].blocks[0].instructions.insert(
        1,
        i(InstructionKind::FieldProjectBegin {
            output: view,
            record: owner,
            field: 0,
            mode: ParameterMode::In,
            region: 1,
        }),
    );
    p.functions[0].blocks[0].instructions.insert(
        2,
        i(InstructionKind::FieldProjectEnd {
            projection: view,
            region: 1,
        }),
    );
    verify(p.clone(), &Default::default()).unwrap();
    p.functions[0].blocks[0].instructions.remove(2);
    assert!(verify(p, &Default::default()).is_err());
}
#[test]
fn projection_region_and_field_mutations_reject() {
    for mutation in 0..2 {
        let mut p = pack();
        let owner = v(2, Type::Defined(6));
        let view = v(3, Type::BufferI64);
        p.functions[0].blocks[0].instructions.insert(
            1,
            i(InstructionKind::FieldProjectBegin {
                output: view,
                record: owner,
                field: if mutation == 0 { 2 } else { 0 },
                mode: ParameterMode::In,
                region: 1,
            }),
        );
        p.functions[0].blocks[0].instructions.insert(
            2,
            i(InstructionKind::FieldProjectEnd {
                projection: view,
                region: if mutation == 1 { 2 } else { 1 },
            }),
        );
        assert!(verify(p, &Default::default()).is_err());
    }
}
#[test]
fn owning_return_requires_an_explicit_whole_move() {
    let mut p = pack();
    p.functions[0].outputs = vec![Type::Defined(6).into()];
    p.functions[0].result_loans = vec![None];
    p.functions[0].blocks[0].instructions.pop();
    let owner = v(2, Type::Defined(6));
    p.functions[0].blocks[0].terminator = Terminator::Return(vec![owner]);
    assert!(verify(p.clone(), &Default::default()).is_err());
    let moved = v(3, Type::Defined(6));
    p.functions[0].blocks[0]
        .instructions
        .push(i(InstructionKind::OwnerMove {
            output: moved,
            input: owner,
        }));
    p.functions[0].blocks[0].terminator = Terminator::Return(vec![moved]);
    verify(p, &Default::default()).unwrap();
}
#[test]
fn whole_owner_phi_preserves_all_constituents() {
    let mut p = pack();
    p.functions[0].blocks[0].instructions.pop();
    let owner = v(2, Type::Defined(6));
    let phi = v(3, Type::Defined(6));
    p.functions[0].blocks[0].terminator = Terminator::Jump(Edge {
        target: BlockId(1),
        arguments: vec![owner],
    });
    p.functions[0].blocks.push(BasicBlock {
        id: BlockId(1),
        parameters: vec![phi],
        instructions: vec![i(InstructionKind::OwnerDrop {
            owner: phi,
            conditional: false,
        })],
        terminator: Terminator::Return(vec![]),
    });
    verify(p.clone(), &Default::default()).unwrap();
    p.functions[0].blocks[0].terminator = Terminator::Jump(Edge {
        target: BlockId(1),
        arguments: vec![owner, owner],
    });
    p.functions[0].blocks[1].parameters.push(v(4, owner.ty));
    assert!(verify(p, &Default::default()).is_err());
}
#[test]
fn dropping_or_moving_parent_with_a_live_view_rejects() {
    for move_it in [false, true] {
        let mut p = pack();
        let owner = v(2, Type::Defined(6));
        let view = v(3, Type::BufferI64);
        p.functions[0].blocks[0].instructions.insert(
            1,
            i(InstructionKind::FieldProjectBegin {
                output: view,
                record: owner,
                field: 0,
                mode: ParameterMode::In,
                region: 1,
            }),
        );
        if move_it {
            p.functions[0].blocks[0].instructions[2] = i(InstructionKind::OwnerMove {
                output: v(4, owner.ty),
                input: owner,
            });
        }
        assert!(verify(p, &Default::default()).is_err());
    }
}
#[test]
fn projected_buffer_can_cross_a_synchronous_borrowed_call() {
    let mut p = pack();
    let owner = v(2, Type::Defined(6));
    let view = v(3, Type::BufferI64);
    let output = v(4, Type::I64);
    p.source_interfaces.insert(
        "length".into(),
        SourceInterface {
            signature_origin: khan::ast::SignatureOrigin::Explicit,
            declared_effects: None,
            export_allowed: false,
        },
    );
    p.functions.push(Function {
        name: "length".into(),
        inputs: vec![Type::BufferI64.into()],
        input_modes: vec![ParameterMode::In],
        outputs: vec![Type::I64.into()],
        result_loans: vec![None],
        entry: BlockId(0),
        source_names: Default::default(),
        blocks: vec![BasicBlock {
            id: BlockId(0),
            parameters: vec![v(0, Type::BufferI64)],
            instructions: vec![i(InstructionKind::BufferLen {
                output: v(1, Type::I64),
                buffer: v(0, Type::BufferI64),
            })],
            terminator: Terminator::Return(vec![v(1, Type::I64)]),
        }],
    });
    let instructions = &mut p.functions[0].blocks[0].instructions;
    instructions.insert(
        1,
        i(InstructionKind::FieldProjectBegin {
            output: view,
            record: owner,
            field: 0,
            mode: ParameterMode::In,
            region: 1,
        }),
    );
    instructions.insert(
        2,
        i(InstructionKind::Call {
            callee: "length".into(),
            arguments: vec![view],
            outputs: vec![output],
        }),
    );
    instructions.insert(
        3,
        i(InstructionKind::FieldProjectEnd {
            projection: view,
            region: 1,
        }),
    );
    verify(p, &Default::default()).unwrap();
}
#[test]
fn a_factory_result_retains_composite_shape_without_local_construction() {
    let mut p = pack();
    p.functions[0].name = "factory".into();
    p.source_interfaces.remove("pack");
    p.source_interfaces.insert(
        "factory".into(),
        SourceInterface {
            signature_origin: khan::ast::SignatureOrigin::Explicit,
            declared_effects: None,
            export_allowed: false,
        },
    );
    p.source_interfaces.insert(
        "caller".into(),
        SourceInterface {
            signature_origin: khan::ast::SignatureOrigin::Explicit,
            declared_effects: None,
            export_allowed: false,
        },
    );
    p.functions[0].outputs = vec![Type::Defined(6).into()];
    p.functions[0].result_loans = vec![None];
    p.functions[0].blocks[0].instructions.pop();
    p.functions[0].blocks[0]
        .instructions
        .push(i(InstructionKind::OwnerMove {
            input: v(2, Type::Defined(6)),
            output: v(3, Type::Defined(6)),
        }));
    p.functions[0].blocks[0].terminator = Terminator::Return(vec![v(3, Type::Defined(6))]);
    let a = v(0, Type::BufferI64);
    let b = v(1, Type::BufferI64);
    let x = v(2, a.ty);
    let y = v(3, b.ty);
    let output = v(4, Type::Defined(6));
    p.functions.push(Function {
        name: "caller".into(),
        inputs: vec![a.ty, b.ty],
        input_modes: vec![ParameterMode::Take; 2],
        outputs: vec![],
        result_loans: vec![],
        entry: BlockId(0),
        source_names: Default::default(),
        blocks: vec![BasicBlock {
            id: BlockId(0),
            parameters: vec![a, b],
            instructions: vec![
                i(InstructionKind::BufferMove {
                    input: a,
                    output: x,
                }),
                i(InstructionKind::BufferMove {
                    input: b,
                    output: y,
                }),
                i(InstructionKind::Call {
                    callee: "factory".into(),
                    arguments: vec![x, y],
                    outputs: vec![output],
                }),
                i(InstructionKind::OwnerDrop {
                    owner: output,
                    conditional: false,
                }),
            ],
            terminator: Terminator::Return(vec![]),
        }],
    });
    let ir = verify(p, &Default::default()).unwrap();
    let boundary = ir.resource_ir().functions()["caller"]
        .certificate()
        .program()
        .blocks[0]
        .operations
        .iter()
        .find_map(|op| match op {
            khan::ownership::Op::CallBoundaryTyped { results, .. } => Some(results),
            _ => None,
        })
        .unwrap();
    assert_eq!(boundary[0].1.leaf_count(), 2);
}
#[test]
fn forward_view_phi_retains_loan_and_cannot_be_an_owner() {
    let mut p = pack();
    let owner = v(2, Type::Defined(6));
    let view = v(3, Type::BufferI64);
    let phi = v(4, view.ty);
    p.functions[0].blocks[0].instructions.pop();
    p.functions[0].blocks[0]
        .instructions
        .push(i(InstructionKind::FieldProjectBegin {
            output: view,
            record: owner,
            field: 0,
            mode: ParameterMode::In,
            region: 1,
        }));
    p.functions[0].blocks[0].terminator = Terminator::Jump(Edge {
        target: BlockId(1),
        arguments: vec![view],
    });
    p.functions[0].blocks.push(BasicBlock {
        id: BlockId(1),
        parameters: vec![phi],
        instructions: vec![
            i(InstructionKind::BufferLen {
                output: v(5, Type::I64),
                buffer: phi,
            }),
            i(InstructionKind::FieldProjectEnd {
                projection: phi,
                region: 1,
            }),
            i(InstructionKind::OwnerDrop {
                owner,
                conditional: false,
            }),
        ],
        terminator: Terminator::Return(vec![]),
    });
    verify(p.clone(), &Default::default()).unwrap();
    p.functions[0].blocks[1].instructions[0] = i(InstructionKind::BufferMove {
        input: phi,
        output: v(5, Type::BufferI64),
    });
    assert!(verify(p, &Default::default()).is_err());
}
#[test]
fn view_cannot_be_carried_through_a_continuing_backedge() {
    let mut p = pack();
    let owner = v(2, Type::Defined(6));
    let view = v(3, Type::BufferI64);
    let phi = v(4, view.ty);
    p.functions[0].blocks[0].instructions.pop();
    p.functions[0].blocks[0]
        .instructions
        .push(i(InstructionKind::FieldProjectBegin {
            output: view,
            record: owner,
            field: 0,
            mode: ParameterMode::In,
            region: 1,
        }));
    p.functions[0].blocks[0].terminator = Terminator::Jump(Edge {
        target: BlockId(1),
        arguments: vec![view],
    });
    p.functions[0].blocks.push(BasicBlock {
        id: BlockId(1),
        parameters: vec![phi],
        instructions: vec![],
        terminator: Terminator::Jump(Edge {
            target: BlockId(1),
            arguments: vec![phi],
        }),
    });
    assert!(verify(p, &Default::default()).is_err());
}
#[test]
fn unsupported_adapters_reject_owning_operations_before_execution() {
    let checked=khan::compile_with_profile("record Pair { left Buffer<i64>, right Buffer<i64> } fn scalar() -> i64 effects [allocation trap] { 1 buffer.new 2 buffer.new record.new Pair drop 41 }", &khan::Limits::default(),LanguageProfile::DataTypesExperiment0).unwrap();
    assert_eq!(
        khan::mlir::emit(&khan::kir::lower(&checked).unwrap())
            .unwrap_err()
            .code,
        "B008"
    );
    assert_eq!(
        khan::native::emit_checked_llvm(&checked, "scalar")
            .unwrap_err()
            .code,
        "J002"
    );
    let error =
        khan::const_eval::evaluate(&checked, "scalar", vec![], &Default::default()).unwrap_err();
    assert_eq!(error.code, "CE002");
    assert!(error.message.contains("owning"));
}
