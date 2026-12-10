use khan::{
    compile,
    eval::{RunLimits, Value, execute},
};

fn run(source: &str) -> Result<khan::eval::RunResult, khan::source::Diagnostic> {
    execute(&compile(source)?, "main", vec![], &RunLimits::default())
}

#[test]
fn named_calls_and_postfix_words_execute() {
    let result = run("fn square(x i64) -> i64 { x x * } word twice [i64 -- i64] { dup + } fn main() { 12 square twice println }").unwrap();
    assert_eq!(result.output, "288\n");
    assert!(result.values.is_empty());
}

#[test]
fn branches_and_stack_carried_loops_execute() {
    let result = run("fn main() { 0 while { dup 5 < } { 1 + } dup 5 == if { 42 println } else { 99 println } drop }").unwrap();
    assert_eq!(result.output, "42\n");
}

#[test]
fn integer_arithmetic_wraps_and_defined_errors_trap() {
    assert_eq!(
        run("fn main() -> i64 { 9223372036854775807 1 + }")
            .unwrap()
            .values,
        vec![Value::I64(i64::MIN)]
    );
    assert_eq!(run("fn main() { 1 0 / drop }").unwrap_err().code, "R001");
    assert_eq!(
        run("fn main() { -9223372036854775808 -1 / drop }")
            .unwrap_err()
            .code,
        "R002"
    );
    assert_eq!(run("fn main() { 1 64 << drop }").unwrap_err().code, "R003");
}

#[test]
fn checked_casts_and_scalar_types_work() {
    assert_eq!(
        run("fn main() -> i32 { 127 i32.cast }").unwrap().values,
        vec![Value::I32(127)]
    );
    assert_eq!(
        run("fn main() { 2147483648 i32.cast drop }")
            .unwrap_err()
            .code,
        "R004"
    );
    assert_eq!(
        run("fn main() -> bool { true false or not }")
            .unwrap()
            .values,
        vec![Value::Bool(false)]
    );
    assert_eq!(
        run("fn main() -> f32 { 1.5f32 2.0f32 * }").unwrap().values,
        vec![Value::F32(3.0)]
    );
}

#[test]
fn bounds_on_execution_and_output_are_enforced() {
    let program = compile("fn main() { while { true } { } }").unwrap();
    let limits = RunLimits {
        max_steps: 100,
        ..RunLimits::default()
    };
    assert_eq!(
        execute(&program, "main", vec![], &limits).unwrap_err().code,
        "R100"
    );
    let program = compile("fn main() { 12345 println }").unwrap();
    let limits = RunLimits {
        max_output_bytes: 3,
        ..RunLimits::default()
    };
    assert_eq!(
        execute(&program, "main", vec![], &limits).unwrap_err().code,
        "R102"
    );
}

#[test]
fn recursion_has_a_distinct_budget_and_argument_contract() {
    let program =
        compile("fn again(x i64) -> i64 { x again } fn main() -> i64 { 1 again }").unwrap();
    let limits = RunLimits {
        max_call_depth: 10,
        ..RunLimits::default()
    };
    assert_eq!(
        execute(&program, "main", vec![], &limits).unwrap_err().code,
        "R101"
    );
    assert_eq!(
        execute(
            &program,
            "again",
            vec![Value::Bool(true)],
            &RunLimits::default()
        )
        .unwrap_err()
        .code,
        "R010"
    );
}

#[test]
fn trap_does_not_roll_back_observable_output() {
    let program = compile("fn main() { 7 println 1 0 / drop }").unwrap();
    let mut output = Vec::new();
    let failure = khan::eval::execute_with_writer(
        &program,
        "main",
        vec![],
        &RunLimits::default(),
        &mut output,
    )
    .unwrap_err();
    assert_eq!(failure.code, "R001");
    assert_eq!(output, b"7\n");
}

#[test]
fn combined_control_frames_bound_nested_recursive_execution() {
    let source = format!(
        "fn recurse() {{ {} recurse {} }} fn main() {{ recurse }}",
        "true if { ".repeat(90),
        "} ".repeat(90)
    );
    let checked = compile(&source).unwrap();
    let limits = RunLimits {
        max_call_depth: usize::MAX,
        ..RunLimits::default()
    };
    assert_eq!(
        execute(&checked, "main", vec![], &limits).unwrap_err().code,
        "R101"
    );
}
