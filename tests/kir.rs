use khan::{ast::Literal, compile, kir::*};

fn resource_program(source: &str) -> Program {
    lower(&compile(source).unwrap()).unwrap().into_program()
}
fn ownership_rejects(program: Program, needle: &str) {
    let error = verify(program, &VerificationLimits::default()).unwrap_err();
    assert!(error.message.contains(needle), "{error}");
}

#[test]
fn constructed_resource_ir_rejects_use_after_move_and_drop() {
    let mut moved = resource_program("fn make()->Buffer<i64>{1 buffer.new}");
    let input = moved.functions[0].blocks[0]
        .instructions
        .iter()
        .find_map(|i| match i.kind {
            InstructionKind::BufferMove { input, .. } => Some(input),
            _ => None,
        })
        .unwrap();
    moved.functions[0].blocks[0].instructions.push(Instruction {
        kind: InstructionKind::BufferLen {
            output: Value {
                id: ValueId(999),
                ty: khan::ast::Type::I64.into(),
            },
            buffer: input,
        },
        span: Default::default(),
    });
    ownership_rejects(moved, "O100");

    let mut dropped = resource_program("fn main(){1 buffer.new buffer.drop}");
    let buffer = dropped.functions[0].blocks[0]
        .instructions
        .iter()
        .find_map(|i| match i.kind {
            InstructionKind::BufferDrop { buffer, .. } => Some(buffer),
            _ => None,
        })
        .unwrap();
    dropped.functions[0].blocks[0]
        .instructions
        .push(Instruction {
            kind: InstructionKind::BufferLen {
                output: Value {
                    id: ValueId(999),
                    ty: khan::ast::Type::I64.into(),
                },
                buffer,
            },
            span: Default::default(),
        });
    ownership_rejects(dropped, "O100");
}

#[test]
fn consuming_calls_and_returns_require_real_rekey_operations() {
    let mut call = resource_program("fn sink(take b Buffer<i64>){} fn main(){1 buffer.new sink}");
    let block = &mut call.functions[1].blocks[0];
    let (moved, input) = block
        .instructions
        .iter()
        .find_map(|i| match i.kind {
            InstructionKind::BufferMove { output, input } => Some((output, input)),
            _ => None,
        })
        .unwrap();
    block
        .instructions
        .retain(|i| !matches!(i.kind,InstructionKind::BufferMove{output,..} if output==moved));
    for instruction in &mut block.instructions {
        if let InstructionKind::Call { arguments, .. } = &mut instruction.kind {
            arguments[0] = input;
        }
    }
    ownership_rejects(call, "K110");

    let mut returned = resource_program("fn make()->Buffer<i64>{1 buffer.new}");
    let block = &mut returned.functions[0].blocks[0];
    let input = block
        .instructions
        .iter()
        .find_map(|i| match i.kind {
            InstructionKind::BufferMove { input, .. } => Some(input),
            _ => None,
        })
        .unwrap();
    block
        .instructions
        .retain(|i| !matches!(i.kind, InstructionKind::BufferMove { .. }));
    block.terminator = Terminator::Return(vec![input]);
    ownership_rejects(returned, "K110");
}

#[test]
fn changing_callee_modes_rechecks_the_actual_body_and_call_aliases() {
    use khan::ast::ParameterMode;
    let mut escaped = resource_program("fn identity(take b Buffer<i64>)->Buffer<i64>{b}");
    escaped.functions[0].input_modes[0] = ParameterMode::In;
    ownership_rejects(escaped, "O107");

    let mut invalid_write = resource_program("fn write(inout b Buffer<i64>){b 0 1 buffer.set}");
    invalid_write.functions[0].input_modes[0] = ParameterMode::In;
    ownership_rejects(invalid_write, "O101");

    let mut alias = resource_program(
        "fn use(in a Buffer<i64>,inout b Buffer<i64>){} fn main(){1 buffer.new let a 1 buffer.new let b a b use}",
    );
    for instruction in &mut alias.functions[1].blocks[0].instructions {
        if let InstructionKind::Call { arguments, .. } = &mut instruction.kind {
            arguments[1] = arguments[0];
        }
    }
    ownership_rejects(alias, "O101");
}

#[test]
fn block_argument_aliases_do_not_create_additional_owners() {
    use khan::ast::{ParameterMode, Type};
    let buffer = |id| Value {
        id: ValueId(id),
        ty: Type::BufferI64.into(),
    };
    let condition = Value {
        id: ValueId(1),
        ty: Type::Bool.into(),
    };
    let instruction = |kind| Instruction {
        kind,
        span: Default::default(),
    };
    let edge = Edge {
        target: BlockId(1),
        arguments: vec![buffer(0), buffer(0)],
    };
    let program = Program {
        types: khan::type_context::RawTypeTable::legacy(),
        profile: khan::check::LanguageProfile::Legacy,
        source_interfaces: Default::default(),
        controls: vec![],
        functions: vec![Function {
            name: "alias".into(),
            inputs: vec![Type::BufferI64.into(), Type::Bool.into()],
            input_modes: vec![ParameterMode::Take, ParameterMode::Copy],
            outputs: vec![],
            result_loans: vec![],
            entry: BlockId(0),
            source_names: Default::default(),
            blocks: vec![
                BasicBlock {
                    id: BlockId(0),
                    parameters: vec![buffer(0), condition],
                    instructions: vec![],
                    terminator: Terminator::Branch {
                        condition,
                        then_edge: edge.clone(),
                        else_edge: edge,
                    },
                },
                BasicBlock {
                    id: BlockId(1),
                    parameters: vec![buffer(2), buffer(3)],
                    instructions: vec![
                        instruction(InstructionKind::BufferMove {
                            output: buffer(4),
                            input: buffer(2),
                        }),
                        instruction(InstructionKind::BufferMove {
                            output: buffer(5),
                            input: buffer(3),
                        }),
                        instruction(InstructionKind::BufferDrop {
                            buffer: buffer(4),
                            conditional: false,
                        }),
                        instruction(InstructionKind::BufferDrop {
                            buffer: buffer(5),
                            conditional: false,
                        }),
                    ],
                    terminator: Terminator::Return(vec![]),
                },
            ],
        }],
    };
    ownership_rejects(program, "O100");
}

#[test]
fn source_buffer_phis_and_loop_carried_aliases_preserve_ownership() {
    let source = "word keep[Buffer<i64> i64 -- Buffer<i64>]{while{dup 0 >}{1 -} drop} fn main()->i64{1 buffer.new let b b true if{}else{} 3 keep let result result buffer.len}";
    let checked = compile(source).unwrap();
    let ir = lower(&checked).unwrap();
    let function = &ir.program().functions[0];
    let places = ir.resource_ir().functions()["keep"].places();
    let buffer_parameters = function
        .blocks
        .iter()
        .flat_map(|b| &b.parameters)
        .filter(|v| v.ty == khan::ast::Type::BufferI64.into())
        .collect::<Vec<_>>();
    assert!(buffer_parameters.len() >= 3);
    assert!(
        buffer_parameters
            .iter()
            .all(|v| places[&v.id] == places[&buffer_parameters[0].id])
    );
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &khan::eval::RunLimits::default())
            .unwrap()
            .values,
        vec![khan::eval::Value::I64(1)]
    );
}

#[test]
fn checked_source_certificate_is_the_same_verified_ssa_resource_projection() {
    let checked = compile(
        "fn read(in b Buffer<i64>)->i64{b buffer.len} fn main()->i64{1 buffer.new let b b read}",
    )
    .unwrap();
    let ir = lower(&checked).unwrap();
    assert_eq!(checked.resource_ir(), ir.resource_ir());
    let reverified = verify(ir.into_program(), &VerificationLimits::default()).unwrap();
    assert_eq!(checked.resource_ir(), reverified.resource_ir());
}

#[test]
fn verification_charges_calls_with_no_operands_or_results() {
    let source = format!("fn noop(){{}} fn main(){{ {} }}", "noop ".repeat(100));
    let program = resource_program(&source);
    let limits = VerificationLimits {
        max_steps: 20,
        ..VerificationLimits::default()
    };
    assert_eq!(verify(program, &limits).unwrap_err().code, "K900");
}
#[test]
fn actual_lowering_has_typed_block_arguments_and_loop_edges() {
    let p=compile("fn square(x i64) -> i64 { x x * } fn main() { 0 while { dup 5 < } { 1 + } dup 5 == if { square println } else { drop 0 println } }").unwrap();
    let ir = lower(&p).unwrap();
    assert!(ir.program().functions[1].blocks.len() >= 7);
    assert!(
        ir.program().functions[1]
            .blocks
            .iter()
            .any(|b| !b.parameters.is_empty() && b.id != BlockId(0))
    );
    verify(ir.program().clone(), &VerificationLimits::default()).unwrap();
}
#[test]
fn named_and_stack_forms_lower_to_the_same_operations() {
    let a = lower(&compile("fn f(x i64) -> i64 { x x * }").unwrap()).unwrap();
    let b = lower(&compile("word f [i64 -- i64] { dup * }").unwrap()).unwrap();
    assert_eq!(a.structural_text(), b.structural_text());
}
#[test]
fn verifier_rejects_undefined_values_duplicate_definitions_and_wrong_edges() {
    let p = lower(&compile("fn main() { 0 while { dup 5 < } { 1 + } println }").unwrap()).unwrap();
    let mut bad = p.program().clone();
    let block = &mut bad.functions[0].blocks[0];
    if let Terminator::Jump(edge) = &mut block.terminator {
        edge.arguments[0].id = ValueId(99999);
    } else {
        panic!()
    }
    assert_eq!(
        verify(bad, &VerificationLimits::default())
            .unwrap_err()
            .code,
        "K003"
    );
    let mut bad = p.program().clone();
    let first = bad.functions[0].blocks[0].instructions[0].clone();
    bad.functions[0].blocks[0].instructions.push(first);
    assert_eq!(
        verify(bad, &VerificationLimits::default())
            .unwrap_err()
            .code,
        "K002"
    );
    let mut bad = p.program().clone();
    if let Terminator::Jump(edge) = &mut bad.functions[0].blocks[0].terminator {
        edge.arguments.clear();
    }
    assert_eq!(
        verify(bad, &VerificationLimits::default())
            .unwrap_err()
            .code,
        "K004"
    );
}
#[test]
fn mutation_cannot_use_a_value_from_a_non_dominating_branch() {
    let p = lower(&compile("fn main() { true if { 42 println } else { 0 println } }").unwrap())
        .unwrap();
    let mut bad = p.program().clone();
    let value = match &bad.functions[0].blocks[1].instructions[0].kind {
        InstructionKind::Constant { output, .. } => *output,
        _ => panic!(),
    };
    bad.functions[0].blocks[2].instructions.push(Instruction {
        kind: InstructionKind::Print {
            value,
            newline: true,
        },
        span: Default::default(),
    });
    assert_eq!(
        verify(bad, &VerificationLimits::default())
            .unwrap_err()
            .code,
        "K005"
    );
}
#[test]
fn integer_constant_folding_is_verified_and_does_not_fold_defined_failure_away() {
    let p = lower(
        &compile("fn f() -> i64 { 9223372036854775807 1 + } fn failure() -> i64 { 1 0 / }")
            .unwrap(),
    )
    .unwrap();
    let folded = fold_constants(&p).unwrap();
    assert!(
        folded.program().functions[0].blocks[0]
            .instructions
            .iter()
            .any(|i| matches!(
                i.kind,
                InstructionKind::Constant {
                    value: Literal::I64(i64::MIN),
                    ..
                }
            ))
    );
    assert!(
        folded.program().functions[1].blocks[0]
            .instructions
            .iter()
            .any(|i| matches!(
                i.kind,
                InstructionKind::Binary {
                    op: BinaryOp::Div,
                    ..
                }
            ))
    );
}
#[test]
fn ir_verification_and_lowering_have_explicit_budgets() {
    let p = lower(&compile("fn main() { 1 println }").unwrap()).unwrap();
    let budget = VerificationLimits {
        max_steps: 0,
        ..VerificationLimits::default()
    };
    assert_eq!(
        verify(p.program().clone(), &budget).unwrap_err().code,
        "K900"
    );
}

#[test]
fn constructed_ir_cannot_bypass_resource_modes_or_identifier_limits() {
    let p = lower(&compile("fn main() { 42 println }").unwrap()).unwrap();
    let mut invalid = p.program().clone();
    invalid.functions[0].name = String::new();
    assert!(verify(invalid, &VerificationLimits::default()).is_err());
    let mut invalid = p.program().clone();
    if let InstructionKind::Constant { output, .. } =
        &mut invalid.functions[0].blocks[0].instructions[0].kind
    {
        output.id = ValueId(usize::MAX);
    }
    assert_eq!(
        verify(invalid, &VerificationLimits::default())
            .unwrap_err()
            .code,
        "K900"
    );
    let mut invalid = p.program().clone();
    invalid.functions[0]
        .source_names
        .insert(ValueId(9999), vec!["unbound".into()]);
    assert!(verify(invalid, &VerificationLimits::default()).is_err());
    // Resource interfaces now exist, but their declared modes are mandatory.
    let mut invalid = p.into_program();
    invalid.functions[0].inputs = vec![khan::ast::Type::BufferI64.into()];
    invalid.functions[0].input_modes = vec![khan::ast::ParameterMode::Copy];
    invalid.functions[0].blocks[0].parameters.push(Value {
        id: ValueId(999),
        ty: khan::ast::Type::BufferI64.into(),
    });
    assert_eq!(
        verify(invalid, &VerificationLimits::default())
            .unwrap_err()
            .code,
        "K006"
    );
}
