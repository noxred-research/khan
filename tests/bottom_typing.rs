use khan::{
    Limits,
    check::LanguageProfile,
    compile_with_profile,
    eval::{RunLimits, Value, execute},
};

fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
}

#[test]
fn explicit_trap_has_bottom_stack_and_real_runtime_failure() {
    let p = compile("fn main() -> i64 effects [trap] {trap +}").unwrap();
    let error = execute(&p, "main", vec![], &RunLimits::default()).unwrap_err();
    assert_eq!(error.code, "R012");
    assert!(error.message.contains("explicit trap"));
}

#[test]
fn pushed_dead_values_names_and_copy_rules_still_validate() {
    assert_eq!(
        compile("fn main() effects [trap] {trap 1 true +}")
            .unwrap_err()
            .code,
        "E0205"
    );
    assert_eq!(
        compile("fn main() effects [trap] {trap missing}")
            .unwrap_err()
            .code,
        "E0203"
    );
    assert_eq!(
        compile("fn main() effects [trap] {trap 1 buffer.new dup}")
            .unwrap_err()
            .code,
        "E0205"
    );
    assert!(compile("fn f(in b Buffer<i64>) effects [trap] {trap b dup}").is_err());
    assert!(compile("fn main() effects [trap] {trap 1 let x 2 let x}").is_err());
    assert!(compile("fn main() effects [trap] {trap unsafe.call missing}").is_err());
}

#[test]
fn a_live_branch_controls_return_shape_without_fabricating_values() {
    let p=compile("fn choose(x bool) -> i64 effects [trap] {x if {trap} else {42}} fn main() -> i64 effects [trap] {false choose}").unwrap();
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        [Value::I64(42)]
    );
    assert_eq!(
        execute(&p, "choose", vec![Value::Bool(true)], &RunLimits::default())
            .unwrap_err()
            .code,
        "R012"
    );
    assert!(compile("fn bad(x bool) -> i64 effects [trap] {x if {trap} else {true}}").is_err());
}

#[test]
fn both_dead_branches_are_bottom_but_known_conflicting_values_are_not_erased() {
    assert!(compile("fn f(x bool) -> i64 effects [trap] {x if {trap} else {trap} +}").is_ok());
    assert!(compile("fn f(x bool) effects [trap] {x if {trap 1} else {trap true}}").is_err());
    assert!(compile("fn f(x bool) effects [trap] {x if {trap 1} else {trap}}").is_ok());
}

#[test]
fn trap_in_condition_has_no_exit_and_trap_in_body_keeps_false_exit() {
    let p=compile("fn f() -> i64 effects [trap nontermination-possible] {while {trap} {}} fn main() -> i64 effects [trap nontermination-possible] {7 while {false} {trap}}").unwrap();
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        [Value::I64(7)]
    );
    assert_eq!(
        execute(&p, "f", vec![], &RunLimits::default())
            .unwrap_err()
            .code,
        "R012"
    );
    assert!(
        compile("fn main() -> i64 effects [nontermination-possible] {while {true} {}}").is_err()
    );
    assert!(
        compile("fn main() effects [trap nontermination-possible] {while {trap} {1 true +}}")
            .is_err()
    );
}

#[test]
fn always_dead_inferred_word_requests_an_explicit_interface() {
    let error = compile("word fail infer {trap}").unwrap_err();
    assert_eq!(error.code, "I901");
    assert!(error.message.contains("fail") && error.message.contains("explicit"));
    assert!(compile("word fail [-- i64] effects [trap] {trap}").is_ok());
}

#[test]
fn trap_is_contextual_to_profile_and_reserved_only_there() {
    let legacy = khan::compile("fn trap() -> i64 {42} fn main() -> i64 {trap}").unwrap();
    assert_eq!(
        execute(&legacy, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        [Value::I64(42)]
    );
    assert!(compile("fn trap() effects [] {}").is_err());
    assert!(compile("fn f(trap i64) effects [] {}").is_err());
    assert!(compile("fn main() effects [] {1 let trap}").is_err());
    assert!(khan::compile("fn main() {trap}").is_err());
}

#[test]
fn dead_validation_work_is_still_bounded() {
    let mut source = String::from("fn main() effects [trap] {trap ");
    source.push_str(&"+ ".repeat(200));
    source.push('}');
    let limits = Limits {
        max_steps: 100,
        ..Limits::default()
    };
    assert!(
        compile_with_profile(&source, &limits, LanguageProfile::RowEffectsExperiment0).is_err()
    );
    assert!(compile(&source).is_ok());
}

#[test]
fn dead_resource_operations_cannot_skip_the_real_ownership_verifier() {
    for (source, ownership_code) in [
        (
            "fn main() effects [allocation trap] {1 buffer.new let b trap b buffer.drop b buffer.len}",
            "O100",
        ),
        (
            "fn consume(take b Buffer<i64>) effects [] {} fn f(in b Buffer<i64>) effects [trap] {trap b consume}",
            "O107",
        ),
        (
            "fn both(inout a Buffer<i64>, inout b Buffer<i64>) effects [] {} fn main() effects [allocation trap] {1 buffer.new let b trap b b both}",
            "O101",
        ),
    ] {
        let error = compile(source).unwrap_err();
        assert_eq!(error.code, "E0300", "{source}: {error}");
        assert!(error.message.contains(ownership_code), "{error}");
    }
    assert!(compile("fn consume(take b Buffer<i64>) effects [] {} fn main() effects [allocation trap] {1 buffer.new let b trap b consume}").is_ok());
    assert_eq!(
        compile(
            "fn consume(take b Buffer<i64>) effects [] {} fn main() effects [trap] {trap consume}"
        )
        .unwrap_err()
        .code,
        "E0205"
    );
}

#[test]
fn trap_does_not_require_returning_an_owned_result_and_keeps_the_certificate_gate() {
    let p=compile("fn fail(take b Buffer<i64>) -> Buffer<i64> effects [trap] {trap} fn main() effects [allocation trap] {1 buffer.new fail buffer.drop}").unwrap();
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap_err()
            .code,
        "R012"
    );
    let mut ast = khan::compile("fn main() {}").unwrap().into_program();
    ast.functions[0].body.push(khan::ast::Node {
        kind: khan::ast::NodeKind::Trap,
        span: khan::Span::default(),
    });
    assert_eq!(
        khan::check::check(ast, &Limits::default())
            .unwrap_err()
            .code,
        "I903"
    );
}

#[test]
fn unreachable_scalar_constraints_cannot_later_be_instantiated_as_buffer() {
    let source = "word identity infer {let x x} fn main() effects [allocation trap] {1 buffer.new identity buffer.drop trap identity}";
    assert_eq!(compile(source).unwrap_err().code, "E0205");
    let p = compile("word add infer {1 +} fn main() effects [trap] {trap add}").unwrap();
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap_err()
            .code,
        "R012"
    );
}

#[test]
fn missing_dead_operands_are_fresh_without_consuming_a_shared_floor() {
    for source in [
        "fn main() effects [trap] {trap true if {+ drop} else {not drop}}",
        "fn main() effects [trap] {trap true if {drop} else {}}",
        "fn main() effects [trap] {trap true if {1} else {} drop}",
    ] {
        let p = compile(source).unwrap();
        assert_eq!(
            execute(&p, "main", vec![], &RunLimits::default())
                .unwrap_err()
                .code,
            "R012"
        );
    }
    assert!(compile("fn main() effects [trap] {trap true if {1} else {false} +}").is_err());
    assert!(compile("fn main() effects [trap] {trap true if {} else {false} +}").is_err());
    assert!(compile("fn main() effects [trap] {trap true if {false} else {} +}").is_err());
}
