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

fn instruction(kind: InstructionKind) -> Instruction {
    Instruction {
        kind,
        span: Default::default(),
    }
}

fn owner() -> Value {
    value(0, Type::Defined(6))
}
fn left() -> Value {
    value(1, Type::BufferI64)
}
fn right() -> Value {
    value(2, Type::BufferI64)
}

fn projection(output: Value, field: usize, region: u32) -> Instruction {
    instruction(InstructionKind::FieldProjectBegin {
        output,
        record: owner(),
        field,
        mode: ParameterMode::InOut,
        region,
    })
}

fn end(projection: Value, region: u32) -> Instruction {
    instruction(InstructionKind::FieldProjectEnd { projection, region })
}

fn program(instructions: Vec<Instruction>) -> Program {
    let mut types = RawTypeTable::legacy();
    types.types.push(TypeDefinition::Record {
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
    Program {
        controls: vec![],
        types,
        profile: LanguageProfile::DataTypesExperiment0,
        source_interfaces: [(
            "use_pair".into(),
            SourceInterface {
                signature_origin: khan::ast::SignatureOrigin::Explicit,
                declared_effects: None,
                export_allowed: false,
            },
        )]
        .into(),
        functions: vec![Function {
            name: "use_pair".into(),
            inputs: vec![owner().ty],
            input_modes: vec![ParameterMode::Take],
            outputs: vec![],
            result_loans: vec![],
            entry: BlockId(0),
            source_names: Default::default(),
            blocks: vec![BasicBlock {
                id: BlockId(0),
                parameters: vec![owner()],
                instructions,
                terminator: Terminator::Return(vec![]),
            }],
        }],
    }
}

fn drop_owner() -> Instruction {
    instruction(InstructionKind::OwnerDrop {
        owner: owner(),
        conditional: false,
    })
}

#[test]
fn copy_sibling_read_preserves_exclusive_owner_field_loan() {
    let p = program(vec![
        projection(left(), 0, 1),
        instruction(InstructionKind::OwnerRecordField {
            output: value(3, Type::I64),
            record: owner(),
            field: 2,
        }),
        instruction(InstructionKind::BufferLen {
            output: value(4, Type::I64),
            buffer: left(),
        }),
        end(left(), 1),
        drop_owner(),
    ]);
    verify(p, &Default::default()).unwrap();
}

#[test]
fn exclusive_siblings_are_live_together_and_each_remains_accessible() {
    let p = program(vec![
        projection(left(), 0, 1),
        projection(right(), 1, 2),
        instruction(InstructionKind::BufferLen {
            output: value(3, Type::I64),
            buffer: left(),
        }),
        instruction(InstructionKind::BufferLen {
            output: value(4, Type::I64),
            buffer: right(),
        }),
        end(right(), 2),
        end(left(), 1),
        drop_owner(),
    ]);
    verify(p, &Default::default()).unwrap();
}

#[test]
fn overlapping_exclusive_siblings_are_rejected() {
    let p = program(vec![
        projection(left(), 0, 1),
        projection(right(), 0, 2),
        end(right(), 2),
        end(left(), 1),
        drop_owner(),
    ]);
    assert!(verify(p, &Default::default()).is_err());
}

#[test]
fn whole_owner_drop_still_conflicts_with_disjoint_field_loan() {
    let p = program(vec![projection(left(), 0, 1), drop_owner(), end(left(), 1)]);
    assert!(verify(p, &Default::default()).is_err());
}

#[test]
fn copy_field_access_cannot_forge_descriptor_path_or_result_type() {
    for (field, output_type) in [(3, Type::I64), (2, Type::Bool), (0, Type::I64)] {
        let p = program(vec![
            projection(left(), 0, 1),
            instruction(InstructionKind::OwnerRecordField {
                output: value(3, output_type),
                record: owner(),
                field,
            }),
            end(left(), 1),
            drop_owner(),
        ]);
        assert!(verify(p, &Default::default()).is_err());
    }
}

#[test]
fn removing_sibling_projection_cleanup_retains_real_loan_obligation() {
    let p = program(vec![
        projection(left(), 0, 1),
        projection(right(), 1, 2),
        end(right(), 2),
        drop_owner(),
    ]);
    assert!(verify(p, &Default::default()).is_err());
}
