use khan::{Limits, check::LanguageProfile};
fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
}
const BOX: &str = "record Box generic [T] where [T Copy] {b Buffer<i64>,value T}";
const WORDS: &str = "word make generic [T] where [T Copy] [T -- Box[T]] effects [allocation trap] {1 buffer.new swap record.new Box[T]} word pass generic [T] where [T Copy] [Box[T] -- Box[T]] effects [] {} word value generic [T] where [T Copy] [Box[T] -- T] effects [] {field.get Box[T] value} word length generic [T] where [T Copy] [Box[T] -- i64] effects [trap] {field.with Box[T] b in {buffer.len}}";
#[test]
fn generic_owning_instances_execute_with_distinct_copy_values() {
    let source = format!(
        "{BOX} {WORDS} fn main() effects [allocation trap host-io] {{41 generic.call make [i64] generic.call pass [i64] generic.call value [i64] println true generic.call make [bool] generic.call length [bool] println}}"
    );
    let checked = compile(&source).unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "41\n1\n"
    );
}
#[test]
fn unused_generic_duplicate_owner_is_checked_universally() {
    let source = "record Pair generic [T] where [T Copy] {a Buffer<i64>,b Buffer<i64>,value T} word bad generic [T] where [T Copy] [T -- Pair[T]] effects [trap] {1 buffer.new let b b b rot record.new Pair[T]} fn main() effects [] {}";
    assert_eq!(compile(source).unwrap_err().code, "O103");
}
#[test]
fn unused_generic_use_after_drop_is_checked_universally() {
    let source = format!(
        "{BOX} word bad generic [T] where [T Copy] [Box[T] -- i64] effects [trap] {{let x x drop x field.with Box[T] b in {{buffer.len}}}} fn main() effects [] {{}}"
    );
    assert_eq!(compile(&source).unwrap_err().code, "O100");
}
#[test]
fn unused_generic_projection_cannot_escape() {
    let source = format!(
        "{BOX} word bad generic [T] where [T Copy] [Box[T] -- Buffer<i64>] effects [] {{field.with Box[T] b in {{}}}} fn main() effects [] {{}}"
    );
    assert_eq!(compile(&source).unwrap_err().code, "O107");
}
#[test]
fn fixed_buffer_field_never_makes_application_copy() {
    let source = format!(
        "{BOX} word bad generic [T] where [T Copy] [Box[T] -- Box[T] Box[T]] effects [] {{dup}} fn main() effects [] {{}}"
    );
    assert!(matches!(
        compile(&source).unwrap_err().code,
        "G002" | "E0205"
    ));
}
#[test]
fn copy_binder_never_gains_numeric_authority_from_ownership_erasure() {
    let source = format!(
        "{BOX} word bad generic [T] where [T Copy] [Box[T] -- T] effects [] {{field.get Box[T] value dup +}} fn main() effects [] {{}}"
    );
    assert_eq!(compile(&source).unwrap_err().code, "G002");
}

#[test]
fn unused_terminal_projection_retires_the_live_view() {
    let source = format!(
        "{BOX} word stop generic [T] where [T Copy] [Box[T] --] effects [trap] {{field.with Box[T] b in {{trap}}}} fn main() effects [] {{}}"
    );
    compile(&source).unwrap();
}
#[test]
fn unused_post_trap_duplicate_pack_cannot_hide_affine_error() {
    let source = "record Pair generic [T] where [T Copy] {a Buffer<i64>,b Buffer<i64>,value T} word bad generic [T] where [T Copy] [T --] effects [allocation trap] {1 buffer.new let b trap b b rot record.new Pair[T] drop} fn main() effects [] {}";
    assert_eq!(compile(source).unwrap_err().code, "O103");
}

#[test]
fn nested_generic_owner_projection_and_balanced_loop_execute() {
    let source = format!(
        "{BOX} {WORDS} record Outer generic [T] where [T Copy] {{inner Box[T],marker i64}} word wrap generic [T] where [T Copy] [Box[T] -- Outer[T]] effects [] {{99 record.new Outer[T]}} word size generic [T] where [T Copy] [Outer[T] -- i64] effects [] {{field.with Outer[T] inner in {{field.with Box[T] b in {{buffer.len}}}}}} word looped generic [T] where [T Copy] [Box[T] -- Box[T]] effects [nontermination-possible] {{let x while {{false}} {{x field.with Box[T] b in {{buffer.len drop}}}} x}} fn main() effects [allocation trap host-io nontermination-possible] {{3 generic.call make [i64] generic.call looped [i64] generic.call wrap [i64] generic.call size [i64] println}}"
    );
    let checked = compile(&source).unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "1\n"
    );
}
#[test]
fn ownership_abstraction_accepts_copy_record_arguments_without_sample_typing() {
    let source = format!(
        "{BOX} {WORDS} record Point {{x bool}} fn main() effects [allocation trap host-io] {{true record.new Point generic.call make [Point] generic.call value [Point] field.get Point x println}}"
    );
    let checked = compile(&source).unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "true\n"
    );
}

#[test]
fn malformed_unused_owned_template_expression_handles_return_diagnostics() {
    use khan::ast::{Declaration, NodeKind, TypeExpr};
    let text = format!(
        "{BOX} word pass generic [T] where [T Copy] [Box[T] -- Box[T]] effects [] {{}} fn main() effects [] {{}}"
    );
    let limits = Limits::default();
    let original = khan::parser::parse_source(
        &khan::lexer::lex(&text, &limits).unwrap(),
        &limits,
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    for mutation in 0..4 {
        let mut source = original.clone();
        let Declaration::GenericWord(word) = &mut source.declarations[0] else {
            panic!()
        };
        match mutation {
            0 => word.outputs[0] = TypeExpr::Application(usize::MAX).into(),
            1 => word.inputs[0] = TypeExpr::Application(usize::MAX).into(),
            2 => word.body.push(khan::ast::Node {
                kind: NodeKind::FieldWithExpr {
                    record_type: TypeExpr::Application(usize::MAX),
                    field: 0,
                    mode: khan::ast::ParameterMode::In,
                    body: vec![],
                },
                span: word.span,
            }),
            _ => {
                source.constructors.applications[0].arguments[0] = TypeExpr::Application(usize::MAX)
            }
        }
        assert!(
            khan::check::check_generic_templates(&source, &limits).is_err(),
            "accepted malformed expression mutation {mutation}"
        );
    }
}

#[test]
fn resource_free_generic_conditionals_and_loops_follow_rigid_typing() {
    let controls = "word select generic [T] where [T Copy] [-- bool] effects [] {true if {true} else {1 0 ==}} word spin generic [T] where [T Copy] [bool -- bool] effects [nontermination-possible] {while {dup} {not}}";
    compile(&format!("{controls} fn main() effects [] {{}}")).unwrap();
    let checked=compile(&format!("{controls} fn main() effects [trap host-io nontermination-possible] {{generic.call select [i64] println false generic.call spin [bool] println}}" )).unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "true\nfalse\n"
    );
}
#[test]
fn generic_resource_join_and_backedge_mismatch_still_reject() {
    for body in [
        "let x true if {x drop} else {} x",
        "let x while {false} {x drop} x",
    ] {
        let source = format!(
            "{BOX} word bad generic [T] where [T Copy] [Box[T] -- Box[T]] effects [nontermination-possible] {{{body}}} fn main() effects [] {{}}"
        );
        assert_eq!(compile(&source).unwrap_err().code, "O200");
    }
}

#[test]
fn generic_projection_calls_actual_synchronous_borrowed_helpers() {
    let helpers = "fn write(inout b Buffer<i64>) effects [trap] {b 0 7 buffer.set} fn read(in b Buffer<i64>)->i64 effects [trap] {b 0 buffer.get} word fill generic [T] where [T Copy] [Box[T] -- Box[T]] effects [trap] {let box box field.with Box[T] b inout {write} box} word first generic [T] where [T Copy] [Box[T] -- i64] effects [trap] {field.with Box[T] b in {read}}";
    compile(&format!("{BOX} {helpers} fn main() effects [] {{}}")).unwrap();
    let checked=compile(&format!("{BOX} {WORDS} {helpers} fn main() effects [allocation trap host-io] {{99 generic.call make [i64] generic.call fill [i64] generic.call first [i64] println}}" )).unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "7\n"
    );
}
#[test]
fn generic_shared_projection_cannot_grant_an_exclusive_helper_reborrow() {
    let source = format!(
        "{BOX} fn write(inout b Buffer<i64>) effects [trap] {{b 0 7 buffer.set}} word bad generic [T] where [T Copy] [Box[T] --] effects [trap] {{field.with Box[T] b in {{write}}}} fn main() effects [] {{}}"
    );
    let error = compile(&source).unwrap_err();
    assert_eq!(error.code, "O101");
    assert!(error.message.contains("shared projection"));
}

#[test]
fn raw_unsupported_or_over_budget_noncopy_interfaces_never_become_scalar_slots() {
    use khan::ast::{Declaration, Type, TypeExpr};
    use khan::type_context::{Field, NominalIdentity, TypeDefinition, Variant};
    let text = "word bad generic [T] where [T Copy] [Buffer<i64> -- Buffer<i64>] effects [] {let x x drop x} fn main() effects [] {}";
    let limits = Limits::default();
    let original = khan::parser::parse_source(
        &khan::lexer::lex(text, &limits).unwrap(),
        &limits,
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    for family in 0..4 {
        let mut source = original.clone();
        let index = match family {
            0 => {
                source.types.types.push(TypeDefinition::OwnedText);
                6
            }
            1 => {
                source.types.types.push(TypeDefinition::OwnedBytes);
                6
            }
            2 => {
                source.types.types.push(TypeDefinition::TaggedUnion {
                    identity: NominalIdentity {
                        source_digest: [5; 32],
                        declaration: "Choice".into(),
                        arguments: vec![],
                    },
                    variants: vec![Variant {
                        name: "Some".into(),
                        fields: vec![Field {
                            name: "b".into(),
                            ty: 5,
                        }],
                    }],
                });
                6
            }
            _ => {
                for index in 6..19 {
                    let child = if index == 6 { 5 } else { index - 1 };
                    source.types.types.push(TypeDefinition::Record {
                        identity: NominalIdentity {
                            source_digest: [5; 32],
                            declaration: format!("Level{index}"),
                            arguments: vec![],
                        },
                        fields: vec![
                            Field {
                                name: "left".into(),
                                ty: child,
                            },
                            Field {
                                name: "right".into(),
                                ty: child,
                            },
                        ],
                    });
                }
                18
            }
        };
        let Declaration::GenericWord(word) = &mut source.declarations[0] else {
            panic!()
        };
        word.inputs[0] = TypeExpr::Ground(Type::Defined(index)).into();
        word.outputs[0] = TypeExpr::Ground(Type::Defined(index)).into();
        if family <= 1 {
            source.profile = LanguageProfile::TextBytesExperiment0;
        }
        let error = khan::check::check_generic_templates(&source, &limits)
            .err()
            .expect("unsupported non-Copy interface was accepted");
        if family <= 1 {
            assert_eq!(
                error.code, "O100",
                "supported Text/Bytes must reject actual use after drop: {error}"
            );
        } else if family == 2 {
            assert_eq!(error.code, "DT001");
            assert!(
                error.message.contains("tagged union") && error.message.contains("active-variants"),
                "wrong old-profile rejection: {error}"
            );
        } else {
            assert!(
                error.message.contains("ownership") || error.message.contains("unsupported"),
                "wrong rejection for unsupported family {family}: {error}"
            );
        }
    }
}
#[test]
fn raw_copy_record_interfaces_remain_zero_resource_values() {
    use khan::ast::{Declaration, Type, TypeExpr};
    use khan::type_context::{Field, NominalIdentity, TypeDefinition};
    let text = "word identity generic [T] where [T Copy] [i64 -- i64] effects [] {let x x drop x} fn main() effects [] {}";
    let limits = Limits::default();
    let mut source = khan::parser::parse_source(
        &khan::lexer::lex(text, &limits).unwrap(),
        &limits,
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    source.types.types.push(TypeDefinition::Record {
        identity: NominalIdentity {
            source_digest: [7; 32],
            declaration: "Copy".into(),
            arguments: vec![],
        },
        fields: vec![Field {
            name: "value".into(),
            ty: 0,
        }],
    });
    let Declaration::GenericWord(word) = &mut source.declarations[0] else {
        panic!()
    };
    word.inputs[0] = TypeExpr::Ground(Type::Defined(6)).into();
    word.outputs[0] = TypeExpr::Ground(Type::Defined(6)).into();
    khan::check::check_generic_templates(&source, &limits).unwrap();
}
