use khan::{
    ast::{SignatureOrigin, Type},
    check::{LanguageProfile, check_with_profile},
    eval::{RunLimits, Value, execute},
    source::Limits,
};

fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    let limits = Limits::default();
    let tokens = khan::lexer::lex(source, &limits)?;
    let ast =
        khan::parser::parse_with_profile(&tokens, &limits, LanguageProfile::RowEffectsExperiment0)?;
    check_with_profile(ast, &limits, LanguageProfile::RowEffectsExperiment0)
}

#[test]
fn inferred_word_materializes_suffix_and_preserves_different_caller_rows() {
    let checked = compile("word plus_one infer {1 +} fn main() -> (bool, i64, f32, i64) effects [allocation trap nontermination-possible host-io device-launch unsafe-contract] {true 40 plus_one 2.0f32 8 plus_one}").unwrap();
    assert_eq!(
        checked.signatures()["plus_one"].inputs,
        [khan::ast::InterfaceSort::Data(Type::I64)]
    );
    assert_eq!(
        checked.signatures()["plus_one"].outputs,
        [khan::ast::InterfaceSort::Data(Type::I64)]
    );
    assert_eq!(
        checked.program().functions[0].signature_origin,
        SignatureOrigin::Inferred
    );
    assert_eq!(
        execute(&checked, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        [
            Value::Bool(true),
            Value::I64(41),
            Value::F32(2.0),
            Value::I64(9)
        ]
    );
    assert!(
        khan::native::emit_llvm(&checked, None)
            .unwrap()
            .contains("define")
    );
}

#[test]
fn inference_is_opt_in_at_parser_and_certificate_boundary() {
    let source = "word increment infer {1 +}";
    assert!(khan::compile(source).is_err());
    let l = Limits::default();
    let ast = khan::parser::parse_with_profile(
        &khan::lexer::lex(source, &l).unwrap(),
        &l,
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap();
    assert!(khan::check::check(ast, &l).is_err());
}

#[test]
fn monomorphic_variables_are_solved_by_calls_and_not_guessed() {
    let p = compile("word copy infer {dup} fn main() -> (i32,i32) effects [allocation trap nontermination-possible host-io device-launch unsafe-contract] {3i32 copy}").unwrap();
    assert_eq!(
        p.signatures()["copy"].inputs,
        [khan::ast::InterfaceSort::Data(Type::I32)]
    );
    assert!(compile("word copy infer {dup} fn main() effects [allocation trap nontermination-possible host-io device-launch unsafe-contract] {1i32 copy drop drop true copy drop drop}").is_err());
    assert_eq!(compile("word copy infer {dup}").unwrap_err().code, "I901");
    let unresolved = compile("word copy infer {dup}").unwrap_err();
    assert!(unresolved.message.contains("copy"));
    assert!(unresolved.message.contains("explicit stack signature"));
}

#[test]
fn branch_and_loop_constraints_infer_inputs_without_infinite_rows() {
    let p = compile("word inc_if infer {if {1 +} else {}} word reach infer {while {dup 3 <} {1 +}} fn main() -> i64 effects [allocation trap nontermination-possible host-io device-launch unsafe-contract] {0 true inc_if reach}").unwrap();
    assert_eq!(
        p.signatures()["inc_if"].inputs,
        [
            khan::ast::InterfaceSort::Data(Type::I64),
            khan::ast::InterfaceSort::Data(Type::Bool)
        ]
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        [Value::I64(3)]
    );
    assert!(compile("word bad infer {if {1} else {}}").is_err());
    assert!(compile("word bad infer {while {true} {1}}").is_err());
}

#[test]
fn recursion_requires_explicit_signatures_even_through_explicit_callees() {
    for s in [
        "word a infer {a}",
        "word a infer {b} word b [--] {a}",
        "word a [--] {b c} word b [--] {a} word c infer {b}",
    ] {
        assert_eq!(compile(s).unwrap_err().code, "I903");
    }
    assert!(compile("word a [i64 -- i64] {a}").is_ok());
    assert!(compile("word a infer {b} word b infer {1 +} fn main() effects [allocation trap nontermination-possible host-io device-launch unsafe-contract] {1 a drop}").is_ok());
}

#[test]
fn copy_constraints_cannot_hide_affine_ownership() {
    assert!(compile("word copy infer {dup} fn main() effects [allocation trap nontermination-possible host-io device-launch unsafe-contract] {1 buffer.new copy drop drop}").is_err());
    assert!(compile("word consume infer {buffer.drop} fn main() effects [allocation trap nontermination-possible host-io device-launch unsafe-contract] {1 buffer.new let b b consume b buffer.len drop}").is_err());
    assert!(compile("word consume infer {buffer.drop} fn main() effects [allocation trap nontermination-possible host-io device-launch unsafe-contract] {1 buffer.new consume}").is_ok());
}

#[test]
fn explicit_boundary_underflow_names_and_main_stay_explicit() {
    assert_eq!(compile("fn main() effects [allocation trap nontermination-possible host-io device-launch unsafe-contract] {1 +}").unwrap_err().code,"E0204");
    assert_eq!(compile("word main infer {}").unwrap_err().code, "I903");
    assert!(compile("word x infer {missing}").is_err());
    assert!(compile("word x infer {1 let x}").is_err());
    assert!(compile("fn main() effects [allocation trap nontermination-possible host-io device-launch unsafe-contract] {1}").is_err());
}

#[test]
fn inferred_constraints_are_deterministically_bounded() {
    let l = Limits {
        max_steps: 3,
        ..Limits::default()
    };
    let t = khan::lexer::lex("word add infer {1 +}", &l).unwrap();
    let p =
        khan::parser::parse_with_profile(&t, &l, LanguageProfile::RowEffectsExperiment0).unwrap();
    assert!(check_with_profile(p, &l, LanguageProfile::RowEffectsExperiment0).is_err());
}

#[test]
fn actual_native_inferred_words_match_reference_with_prefix_and_owner_cleanup() {
    use std::{fs, process::Command};
    let source = "word increment infer {1 +} word consume infer {buffer.drop} fn main() effects [allocation trap nontermination-possible host-io] {true 40 increment println println 1 buffer.new consume 0 while {dup 3 <} {increment} println}";
    let checked = compile(source).unwrap();
    let expected = execute(&checked, "main", vec![], &RunLimits::default()).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let directory = root.join(format!("target/inference-native-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let runtime = directory.join("runtime.a");
    let output = Command::new("rustc")
        .arg(root.join("runtime/native.rs"))
        .args([
            "--crate-type=staticlib",
            "--edition=2024",
            "-C",
            "panic=abort",
            "-O",
            "-o",
        ])
        .arg(&runtime)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let llvm = directory.join("main.ll");
    fs::write(
        &llvm,
        khan::native::emit_llvm(&checked, Some("main")).unwrap(),
    )
    .unwrap();
    let output = Command::new("llvm-as")
        .arg(&llvm)
        .arg("-o")
        .arg(directory.join("main.bc"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let executable = directory.join("main");
    let output = Command::new("clang")
        .args(["-O2", "-Wno-override-module"])
        .arg(&llvm)
        .arg(&runtime)
        .args(["-ldl", "-lpthread", "-lm", "-o"])
        .arg(&executable)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let output = Command::new(executable).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, expected.output.as_bytes());
}

#[test]
fn finishing_judgments_are_stable_under_larger_budgets() {
    let source =
        "word copy infer {dup} word add infer {+} fn main() -> i32 effects [] {5i32 copy add}";
    let ordinary = compile(source).unwrap();
    let limits = Limits {
        max_steps: 10_000_000,
        ..Limits::default()
    };
    let tokens = khan::lexer::lex(source, &limits).unwrap();
    let ast =
        khan::parser::parse_with_profile(&tokens, &limits, LanguageProfile::RowEffectsExperiment0)
            .unwrap();
    let larger = check_with_profile(ast, &limits, LanguageProfile::RowEffectsExperiment0).unwrap();
    assert_eq!(ordinary.signatures(), larger.signatures());
    assert_eq!(ordinary.program(), larger.program());
}

#[test]
fn delayed_constraints_survive_nested_calls_and_owner_carrying_loops() {
    let p=compile("word inner infer {over drop} word outer infer {inner} word loop_owner infer {while {false} {}} fn main() -> (bool,i64) effects [allocation trap nontermination-possible] {true 9 outer 1 buffer.new loop_owner buffer.drop}").unwrap();
    assert_eq!(
        p.signatures()["outer"].inputs,
        [
            khan::ast::InterfaceSort::Data(Type::Bool),
            khan::ast::InterfaceSort::Data(Type::I64)
        ]
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        [Value::Bool(true), Value::I64(9)]
    );
}

#[test]
fn effects_clauses_are_gated_closed_and_not_advisory() {
    assert!(khan::compile("fn main() effects [] {}").is_err());
    assert!(compile("fn main() {}").is_err());
    assert!(compile("fn main() effects [typo] {}").is_err());
    assert!(compile("fn main() effects [trap trap] {}").is_err());
    assert!(compile("fn main() effects [] {1 println}").is_err());
}

#[test]
fn legacy_small_live_stack_is_not_limited_by_lexical_token_arena() {
    let mut source = String::from("fn main() {1 2 ");
    source.push_str(&"over drop ".repeat(35_000));
    source.push_str("drop drop}");
    let limits = Limits::default();
    assert!(khan::lexer::lex(&source, &limits).unwrap().len() < limits.max_tokens);
    let ordinary = khan::compile_with_limits(&source, &limits).unwrap();
    let raised = Limits {
        max_steps: limits.max_steps * 10,
        ..limits
    };
    let larger = khan::compile_with_limits(&source, &raised).unwrap();
    assert_eq!(ordinary.signatures(), larger.signatures());
    assert_eq!(ordinary.program(), larger.program());
}

#[test]
fn raising_frontend_depth_keeps_completed_effect_judgments_valid() {
    let source = "fn main() effects [] {}";
    let ordinary = compile(source).unwrap();
    for max_depth in [256, 1280] {
        let limits = Limits {
            max_depth,
            ..Limits::default()
        };
        let tokens = khan::lexer::lex(source, &limits).unwrap();
        let ast = khan::parser::parse_with_profile(
            &tokens,
            &limits,
            LanguageProfile::RowEffectsExperiment0,
        )
        .unwrap();
        let raised =
            check_with_profile(ast, &limits, LanguageProfile::RowEffectsExperiment0).unwrap();
        assert_eq!(ordinary.signatures(), raised.signatures());
        assert_eq!(ordinary.effects(), raised.effects());
    }
}
