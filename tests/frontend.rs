use khan::{
    ast::{Literal, NodeKind, Type},
    compile,
};

#[test]
fn named_parameters_and_forward_calls_have_static_stack_effects() {
    let checked =
        compile("fn main() -> i64 { 4 square } fn square(x i64) -> i64 { x x * }").unwrap();
    assert_eq!(
        checked.signatures()["square"].inputs,
        vec![khan::ast::InterfaceSort::Data(Type::I64)]
    );
    assert_eq!(checked.program().functions[1].params[0].name, "x");
}

#[test]
fn unknown_words_and_stack_errors_are_rejected_before_execution() {
    assert_eq!(compile("fn main() { missing }").unwrap_err().code, "E0203");
    assert_eq!(compile("fn main() { + }").unwrap_err().code, "E0204");
    assert_eq!(compile("fn main() { true 1 + }").unwrap_err().code, "E0205");
    assert_eq!(
        compile("fn main() -> i64 { true }").unwrap_err().code,
        "E0206"
    );
}

#[test]
fn scalar_function_has_checked_signature_and_precise_literal_span() {
    let source = "fn answer() -> i64 { 42 }";
    let checked = compile(source).expect("well-typed scalar function");
    let function = &checked.program().functions[0];
    assert_eq!(function.name, "answer");
    assert_eq!(
        function.outputs,
        vec![khan::ast::InterfaceSort::Data(Type::I64)]
    );
    assert_eq!(function.body.len(), 1);
    assert_eq!(function.body[0].kind, NodeKind::Push(Literal::I64(42)));
    assert_eq!(
        &source[function.body[0].span.start..function.body[0].span.end],
        "42"
    );
    assert_eq!(
        checked.signatures()["answer"].outputs,
        vec![khan::ast::InterfaceSort::Data(Type::I64)]
    );
}

#[test]
fn arrows_are_tokens_without_surrounding_spaces() {
    assert!(compile("fn answer()->i64{42}").is_ok());
    assert!(compile("word same[i64--i64]{ }").is_ok());
}

#[test]
fn word_and_function_control_flow_obey_stack_contracts() {
    let source = "word countdown [i64 -- i64] { while { dup 0 > } { 1 - } }\n\
                  fn select(flag bool) -> i64 { flag if { 42 } else { 0 } }\n\
                  fn bind() -> i64 { 5 let x x x + }";
    assert!(compile(source).is_ok());
    assert_eq!(
        compile("fn bad() { true if { 1 } else {} }")
            .unwrap_err()
            .code,
        "E0207"
    );
    assert_eq!(
        compile("fn bad() { while { 1 } {} }").unwrap_err().code,
        "E0205"
    );
    assert_eq!(
        compile("fn bad() { while { true } { 1 } }")
            .unwrap_err()
            .code,
        "E0208"
    );
    assert_eq!(
        compile("fn bad() { while { 1 true } {} }")
            .unwrap_err()
            .code,
        "E0208"
    );
}

#[test]
fn locals_do_not_escape_blocks_or_shadow_existing_names() {
    assert_eq!(
        compile("fn main() { true if { 1 let x } x }")
            .unwrap_err()
            .code,
        "E0203"
    );
    assert_eq!(
        compile("fn main() { 1 let x 2 let x }").unwrap_err().code,
        "E0202"
    );
    assert_eq!(
        compile("fn main(x i64, x i64) {}").unwrap_err().code,
        "E0202"
    );
    assert_eq!(
        compile("fn main() {} fn main() {}").unwrap_err().code,
        "E0201"
    );
    assert_eq!(compile("fn dup() {}").unwrap_err().code, "E0201");
    assert_eq!(
        compile("fn main() { 1 let later } fn later() {}")
            .unwrap_err()
            .code,
        "E0202"
    );
}

#[test]
fn literals_preserve_explicit_types_and_reject_overflow() {
    assert!(
        compile("fn nums() -> (i32,f32,f64,bool) { -2147483648i32 1.25f32 1e-3 true }").is_ok()
    );
    assert!(compile("fn min() -> i64 { -9223372036854775808 }").is_ok());
    for literal in [
        "9223372036854775808",
        "2147483648i32",
        "1e999f64",
        "1__0",
        "1_.0",
        "1.0i32",
    ] {
        assert_eq!(
            compile(&format!("fn main() {{ {literal} drop }}"))
                .unwrap_err()
                .code,
            "E0105",
            "{literal}"
        );
    }
    assert_eq!(compile("fn main() { 1i32 1 + }").unwrap_err().code, "E0205");
    assert_eq!(
        compile("fn main() { 1f32 2f32 % }").unwrap_err().code,
        "E0205"
    );
}

#[test]
fn recursive_signatures_are_checked_without_recursive_inference() {
    assert!(compile("fn even(x i64) -> bool { x 0 == if { true } else { x 1 - odd } } fn odd(x i64) -> bool { x 0 == if { false } else { x 1 - even } }").is_ok());
    assert_eq!(
        compile("fn rec(x i64) -> i64 { true rec }")
            .unwrap_err()
            .code,
        "E0205"
    );
}

#[test]
fn malformed_input_returns_stable_spanned_diagnostics() {
    for source in [
        "fn",
        "fn main(",
        "fn main() {",
        "word x [i64 --]",
        "fn x()->mystery{}",
        "fn x(){else{}}",
        "fn x(){1 let}",
    ] {
        let err = compile(source).unwrap_err();
        assert!(err.code.starts_with('E'));
        assert!(
            err.span.start <= err.span.end && err.span.end <= source.len(),
            "{source}: {err}"
        );
    }
    assert!(compile("# comment\n fn main() { # body\n }").is_ok());
    let source = "fn main() { λ }";
    let err = compile(source).unwrap_err();
    assert_eq!(err.code, "E0002");
    assert_eq!(&source[err.span.start..err.span.end], "λ");
}

#[test]
fn deterministic_frontend_budgets_fail_as_resources_not_types() {
    use khan::{Limits, compile_with_limits};
    let source = "fn main() { 1 drop }";
    for (limits, expected) in [
        (
            Limits {
                max_source_bytes: 3,
                ..Limits::default()
            },
            "E0001",
        ),
        (
            Limits {
                max_tokens: 2,
                ..Limits::default()
            },
            "E0003",
        ),
        (
            Limits {
                max_functions: 0,
                ..Limits::default()
            },
            "E0101",
        ),
        (
            Limits {
                max_depth: 0,
                ..Limits::default()
            },
            "E0104",
        ),
        (
            Limits {
                max_steps: 1,
                ..Limits::default()
            },
            "E0200",
        ),
        (
            Limits {
                max_locals: 0,
                ..Limits::default()
            },
            "E0200",
        ),
    ] {
        let source = if limits.max_locals == 0 {
            "fn main(){1 let x}"
        } else {
            source
        };
        assert_eq!(
            compile_with_limits(source, &limits).unwrap_err().code,
            expected
        );
    }
}

#[test]
fn call_result_expansion_cannot_exceed_stack_budget() {
    let limits = khan::Limits {
        max_stack_items: 3,
        ..khan::Limits::default()
    };
    assert_eq!(
        khan::compile_with_limits(
            "word pair [ -- i64 i64 ] { 1 2 } fn main() { pair pair drop drop drop drop }",
            &limits
        )
        .unwrap_err()
        .code,
        "E0200"
    );
    assert_eq!(
        khan::compile_with_limits(
            "word many [i64 i64 i64 i64 --] {drop drop drop drop}",
            &limits
        )
        .unwrap_err()
        .code,
        "E0200"
    );
}

#[test]
fn checker_rejects_inconsistent_constructed_function_interfaces() {
    let checked = compile("fn identity(x i64) -> i64 { x }").unwrap();
    let mut program = checked.into_program();
    program.functions[0].inputs = vec![Type::Bool.into()];
    assert_eq!(
        khan::check::check(program, &khan::Limits::default())
            .unwrap_err()
            .code,
        "E0209"
    );
}

#[test]
fn malformed_prefix_corpus_never_panics_or_escapes_source_spans() {
    let tokens = [
        "fn", "x", "(", ")", "{", "}", "->", "[", "]", "--", "let", "if", "while", "1", "i64", ",",
    ];
    for a in tokens {
        for b in tokens {
            for c in tokens {
                let source = format!("{a} {b} {c}");
                if let Err(err) = compile(&source) {
                    assert!(
                        err.span.start <= err.span.end && err.span.end <= source.len(),
                        "{source}: {err}"
                    );
                }
            }
        }
    }
}

#[test]
fn production_checker_validates_names_in_constructed_ast() {
    let original = compile("fn identity(x i64) -> i64 { x let y y }")
        .unwrap()
        .into_program();
    for bad_name in ["", "123", "x) { injected", "bad\nname", "λ"] {
        let mut program = original.clone();
        program.functions[0].name = bad_name.into();
        assert_eq!(
            khan::check::check(program, &khan::Limits::default())
                .unwrap_err()
                .code,
            "E0209"
        );

        let mut program = original.clone();
        program.functions[0].params[0].name = bad_name.into();
        assert_eq!(
            khan::check::check(program, &khan::Limits::default())
                .unwrap_err()
                .code,
            "E0209"
        );

        let mut program = original.clone();
        program.functions[0].body[1].kind = NodeKind::Let(bad_name.into());
        assert_eq!(
            khan::check::check(program, &khan::Limits::default())
                .unwrap_err()
                .code,
            "E0209"
        );
    }
}

#[test]
fn operation_errors_explain_bounded_before_and_after_stacks() {
    let error = compile("fn main(){1 true + drop}").unwrap_err();
    assert_eq!(error.code, "E0205");
    assert!(error.message.contains("before: [i64, bool]"), "{error}");
    assert!(error.message.contains("after: []"), "{error}");
    assert!(error.message.contains("+"), "{error}");

    let branch = compile("fn main(){true if{1}else{false} drop}").unwrap_err();
    assert_eq!(branch.code, "E0207");
    assert!(branch.message.contains("before: [bool]"), "{branch}");
    let mut source = String::from("fn main(){");
    source.push_str(&"1 ".repeat(1000));
    source.push_str("true + }");
    let long = compile(&source).unwrap_err();
    assert!(
        long.message.len() < 512,
        "diagnostic must bound stack detail"
    );
    assert!(
        long.message.contains("1001"),
        "total stack length remains visible"
    );
}

fn nested_empty_branches(depth: usize) -> String {
    format!(
        "fn main() {{ {} {} }}",
        "true if { ".repeat(depth),
        "} ".repeat(depth)
    )
}

#[test]
fn default_depth_boundary_compiles_on_the_ordinary_test_thread_stack() {
    let limits = khan::Limits::default();
    let checked = khan::compile_with_limits(&nested_empty_branches(127), &limits).unwrap();
    assert!(checked.signatures()["main"].outputs.is_empty());
    assert_eq!(
        khan::compile_with_limits(&nested_empty_branches(128), &limits)
            .unwrap_err()
            .code,
        "E0104"
    );
}

#[test]
fn raised_depth_boundary_compiles_without_changing_the_hard_depth_contract() {
    let limits = khan::Limits {
        max_depth: 256,
        ..khan::Limits::default()
    };
    let checked = khan::compile_with_limits(&nested_empty_branches(255), &limits).unwrap();
    assert!(checked.signatures()["main"].outputs.is_empty());
    assert_eq!(
        khan::compile_with_limits(&nested_empty_branches(256), &limits)
            .unwrap_err()
            .code,
        "E0104"
    );
    let raised = khan::Limits {
        max_depth: 2560,
        ..limits
    };
    let larger = khan::compile_with_limits(&nested_empty_branches(255), &raised).unwrap();
    assert_eq!(checked.signatures(), larger.signatures());
    assert_eq!(checked.program(), larger.program());
}
