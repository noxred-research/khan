use khan::ast::{ParameterMode, Type};
use khan::check::LanguageProfile;
use khan::kir::*;
use khan::type_context::{Field, NominalIdentity, RawTypeTable, TypeDefinition};

fn table() -> RawTypeTable {
    let mut types = RawTypeTable::legacy();
    for name in ["Point", "Other"] {
        types.types.push(TypeDefinition::Record {
            identity: NominalIdentity {
                source_digest: [42; 32],
                declaration: name.into(),
                arguments: vec![],
            },
            fields: vec![
                Field {
                    name: "x".into(),
                    ty: 0,
                },
                Field {
                    name: "y".into(),
                    ty: 1,
                },
            ],
        });
    }
    types
}
fn value(id: usize, ty: Type) -> Value {
    Value {
        id: ValueId(id),
        ty: ty.into(),
    }
}
fn instruction(kind: InstructionKind) -> Instruction {
    Instruction {
        kind,
        span: Default::default(),
    }
}
fn interfaces(name: &str) -> std::collections::BTreeMap<String, SourceInterface> {
    [(
        name.into(),
        SourceInterface {
            signature_origin: khan::ast::SignatureOrigin::Explicit,
            declared_effects: None,
            export_allowed: true,
        },
    )]
    .into()
}
fn transport() -> Program {
    let p = value(0, Type::Defined(6));
    let q = value(1, Type::Defined(6));
    Program {
        controls: vec![],
        types: table(),
        profile: LanguageProfile::DataTypesExperiment0,
        source_interfaces: interfaces("identity"),
        functions: vec![Function {
            name: "identity".into(),
            inputs: vec![p.ty],
            input_modes: vec![ParameterMode::Copy],
            outputs: vec![p.ty],
            result_loans: vec![None],
            entry: BlockId(0),
            source_names: Default::default(),
            blocks: vec![
                BasicBlock {
                    id: BlockId(0),
                    parameters: vec![p],
                    instructions: vec![],
                    terminator: Terminator::Jump(Edge {
                        target: BlockId(1),
                        arguments: vec![p],
                    }),
                },
                BasicBlock {
                    id: BlockId(1),
                    parameters: vec![q],
                    instructions: vec![],
                    terminator: Terminator::Return(vec![q]),
                },
            ],
        }],
    }
}
fn construction() -> Program {
    let x = value(0, Type::I64);
    let y = value(1, Type::I32);
    let p = value(2, Type::Defined(6));
    let out = value(3, Type::I64);
    Program {
        types: table(),
        profile: LanguageProfile::DataTypesExperiment0,
        source_interfaces: interfaces("make"),
        controls: vec![],
        functions: vec![Function {
            name: "make".into(),
            inputs: vec![x.ty, y.ty],
            input_modes: vec![ParameterMode::Copy; 2],
            outputs: vec![out.ty],
            result_loans: vec![None],
            entry: BlockId(0),
            source_names: Default::default(),
            blocks: vec![BasicBlock {
                id: BlockId(0),
                parameters: vec![x, y],
                instructions: vec![
                    instruction(InstructionKind::RecordConstruct {
                        output: p,
                        fields: vec![x, y],
                    }),
                    instruction(InstructionKind::RecordField {
                        output: out,
                        record: p,
                        field: 0,
                    }),
                ],
                terminator: Terminator::Return(vec![out]),
            }],
        }],
    }
}
fn reject(p: Program) {
    assert!(verify(p, &Default::default()).is_err());
}
#[test]
fn nominal_records_really_transport_through_phi_and_certificate_context() {
    let verified = verify(transport(), &Default::default()).unwrap();
    assert_eq!(verified.type_context().len(), 8);
    let id = verified
        .type_context()
        .type_id_of(Type::Defined(6))
        .unwrap();
    assert!(verified.type_context().capabilities(&id).unwrap().copy);
    assert!(verified.clone().type_context().capabilities(&id).is_ok());
    let raw = verified.clone().into_program();
    assert_eq!(raw.types, table());
    let checked_again = verify(raw, &Default::default()).unwrap();
    assert!(checked_again.type_context().capabilities(&id).is_err());
    assert_eq!(verified, checked_again);
    assert_eq!(fold_constants(&verified).unwrap().program().types, table());
}
#[test]
fn nominal_construction_and_field_extraction_have_exact_ordered_types() {
    verify(construction(), &Default::default()).unwrap();
    let mut reordered = construction();
    if let InstructionKind::RecordConstruct { fields, .. } =
        &mut reordered.functions[0].blocks[0].instructions[0].kind
    {
        fields.swap(0, 1);
    }
    reject(reordered);
    let mut short = construction();
    if let InstructionKind::RecordConstruct { fields, .. } =
        &mut short.functions[0].blocks[0].instructions[0].kind
    {
        fields.pop();
    }
    reject(short);
    let mut wrong = construction();
    if let InstructionKind::RecordField { field, .. } =
        &mut wrong.functions[0].blocks[0].instructions[1].kind
    {
        *field = 1;
    }
    reject(wrong);
    let mut invalid = construction();
    if let InstructionKind::RecordField { field, .. } =
        &mut invalid.functions[0].blocks[0].instructions[1].kind
    {
        *field = usize::MAX;
    }
    reject(invalid);
}
#[test]
fn equally_shaped_nominal_types_cannot_cross_phi_or_return() {
    let mut raw = transport();
    raw.functions[0].blocks[1].parameters[0].ty = Type::Defined(7).into();
    reject(raw);
    let mut raw = transport();
    raw.functions[0].outputs[0] = Type::Defined(7).into();
    reject(raw);
}
#[test]
fn malformed_ground_references_are_rejected_in_unused_interfaces_and_values() {
    let mut raw = transport();
    raw.functions[0].inputs[0] = Type::Defined(999).into();
    reject(raw);
    let mut raw = transport();
    raw.functions[0].blocks[1].parameters[0].ty = Type::Defined(999).into();
    reject(raw);
    let mut raw = transport();
    raw.functions[0].outputs[0] = Type::Defined(usize::MAX).into();
    reject(raw);
    let mut raw = transport();
    raw.types
        .types
        .push(TypeDefinition::Primitive(Type::Defined(6)));
    reject(raw);
    let mut raw = transport();
    raw.types.types.push(TypeDefinition::Record {
        identity: NominalIdentity {
            source_digest: [42; 32],
            declaration: "Cycle".into(),
            arguments: vec![],
        },
        fields: vec![Field {
            name: "self".into(),
            ty: 8,
        }],
    });
    reject(raw);
}
#[test]
fn hidden_owner_records_and_unsupported_union_references_never_gain_a_certificate() {
    let mut raw = transport();
    if let TypeDefinition::Record { fields, .. } = &mut raw.types.types[6] {
        fields[0].ty = 5;
    }
    raw.functions[0].input_modes[0] = ParameterMode::Take;
    reject(raw);
    let mut raw = transport();
    raw.types.types[6] = TypeDefinition::OwnedText;
    reject(raw);
}
#[test]
fn copy_records_are_not_scalar_print_or_equality_operands() {
    let mut raw = transport();
    raw.functions[0].blocks[0]
        .instructions
        .push(instruction(InstructionKind::Print {
            value: value(0, Type::Defined(6)),
            newline: true,
        }));
    reject(raw);
    let mut raw = transport();
    raw.profile = LanguageProfile::Legacy;
    reject(raw);
    let mut raw = transport();
    raw.functions[0].blocks[0]
        .instructions
        .push(instruction(InstructionKind::Binary {
            output: value(2, Type::Bool),
            op: BinaryOp::Eq,
            left: value(0, Type::Defined(6)),
            right: value(0, Type::Defined(6)),
        }));
    reject(raw);
}
#[test]
fn record_field_receiver_must_be_nominal_and_defined_indices_cannot_alias_primitives() {
    let mut raw = construction();
    if let InstructionKind::RecordField { record, .. } =
        &mut raw.functions[0].blocks[0].instructions[1].kind
    {
        *record = value(0, Type::I64);
    }
    reject(raw);
    let mut raw = transport();
    raw.functions[0].inputs[0] = Type::Defined(0).into();
    reject(raw);
}

#[test]
fn calls_transport_exact_nominal_types_and_reject_equal_layout_substitution() {
    let mut raw = transport();
    raw.source_interfaces.extend(interfaces("caller"));
    let input = value(0, Type::Defined(6));
    let result = value(1, Type::Defined(6));
    raw.functions.push(Function {
        name: "caller".into(),
        inputs: vec![input.ty],
        input_modes: vec![ParameterMode::Copy],
        outputs: vec![result.ty],
        result_loans: vec![None],
        entry: BlockId(0),
        source_names: Default::default(),
        blocks: vec![BasicBlock {
            id: BlockId(0),
            parameters: vec![input],
            instructions: vec![instruction(InstructionKind::Call {
                callee: "identity".into(),
                arguments: vec![input],
                outputs: vec![result],
            })],
            terminator: Terminator::Return(vec![result]),
        }],
    });
    verify(raw.clone(), &Default::default()).unwrap();
    raw.functions[1].inputs[0] = Type::Defined(7).into();
    raw.functions[1].blocks[0].parameters[0].ty = Type::Defined(7).into();
    if let InstructionKind::Call { arguments, .. } =
        &mut raw.functions[1].blocks[0].instructions[0].kind
    {
        arguments[0].ty = Type::Defined(7).into();
    }
    reject(raw);
}
