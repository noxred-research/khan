use khan::{
    compile,
    const_eval::{ConstantLimits, evaluate},
    eval::Value,
};

#[test]
fn cpu_profile_scalar_source_cannot_use_legacy_execution_or_constant_routes() {
    let checked = khan::compile_with_profile(
        "fn entry() -> i64 effects [host-io trap] { 7 println 42 }",
        &Default::default(),
        khan::check::LanguageProfile::CpuConcurrencyExperiment0,
    )
    .unwrap();
    let mut output = Vec::new();
    let error = khan::eval::execute_with_writer(
        &checked,
        "entry",
        vec![],
        &Default::default(),
        &mut output,
    )
    .unwrap_err();
    assert_eq!(error.code, "R010");
    assert!(output.is_empty());
    let error = evaluate(&checked, "entry", vec![], &ConstantLimits::default()).unwrap_err();
    assert_eq!(error.code, "CE002");
}

#[test]
fn evaluates_actual_typed_calls_loops_and_multiple_results_deterministically() {
    let checked = compile("word count [i64 -- i64] { while { dup 0 > } { 1 - } } fn values(x i64) -> (i64, bool) { x count 42 + true } fn main() { 99 println }").unwrap();
    let a = evaluate(
        &checked,
        "values",
        vec![Value::I64(4)],
        &ConstantLimits::default(),
    )
    .unwrap();
    let b = evaluate(
        &checked,
        "values",
        vec![Value::I64(4)],
        &ConstantLimits::default(),
    )
    .unwrap();
    assert_eq!(a, b);
    assert_eq!(a.values, vec![Value::I64(42), Value::Bool(true)]);
    assert!(a.steps > 0 && a.analysis_steps > 0);
}

#[test]
fn rejects_transitive_output_even_in_untaken_branches() {
    for source in [
        "fn entry() { 7 println }",
        "fn effect() { 7 println } fn entry() { false if { effect } }",
        "fn recurse() { true if { recurse } else { 7 println } } fn entry() { recurse }",
    ] {
        let checked = compile(source).unwrap();
        let error = evaluate(&checked, "entry", vec![], &ConstantLimits::default()).unwrap_err();
        assert_eq!(error.code, "CE003");
        assert!(error.span.end > error.span.start);
    }
}

#[test]
fn internal_buffers_obey_heap_bounds_and_never_escape() {
    let checked =
        compile("fn entry() -> i64 { 2 buffer.new let b b 0 42 buffer.set b 0 buffer.get }")
            .unwrap();
    let mut limits = ConstantLimits::default();
    limits.execution.max_heap_bytes = 16;
    assert_eq!(
        evaluate(&checked, "entry", vec![], &limits).unwrap().values,
        vec![Value::I64(42)]
    );
    limits.execution.max_heap_bytes = 15;
    assert_eq!(
        evaluate(&checked, "entry", vec![], &limits)
            .unwrap_err()
            .code,
        "R105"
    );
    let resource = compile("fn entry() -> Buffer<i64> { 1 buffer.new }").unwrap();
    assert_eq!(
        evaluate(&resource, "entry", vec![], &limits)
            .unwrap_err()
            .code,
        "CE002"
    );
}

#[test]
fn budgets_traps_and_arguments_remain_distinct() {
    let checked = compile("fn entry(x i64) -> i64 { x 0 / }").unwrap();
    let mut limits = ConstantLimits {
        max_analysis_steps: 0,
        ..ConstantLimits::default()
    };
    assert_eq!(
        evaluate(&checked, "entry", vec![Value::I64(1)], &limits)
            .unwrap_err()
            .code,
        "CE900"
    );
    limits.max_analysis_steps = 100;
    assert_eq!(
        evaluate(&checked, "entry", vec![Value::I64(1)], &limits)
            .unwrap_err()
            .code,
        "R001"
    );
    assert_eq!(
        evaluate(&checked, "missing", vec![], &limits)
            .unwrap_err()
            .code,
        "CE001"
    );
    assert_eq!(
        evaluate(&checked, "entry", vec![Value::Bool(true)], &limits)
            .unwrap_err()
            .code,
        "R010"
    );
    let recursive = compile("fn entry() { entry }").unwrap();
    limits.execution.max_steps = 4;
    assert_eq!(
        evaluate(&recursive, "entry", vec![], &limits)
            .unwrap_err()
            .code,
        "R100"
    );
    limits.execution.max_steps = 100;
    limits.execution.max_call_depth = 2;
    assert_eq!(
        evaluate(&recursive, "entry", vec![], &limits)
            .unwrap_err()
            .code,
        "R101"
    );
}

type Setter = fn(&mut ConstantLimits, usize);
const CONSTANT_LADDER: &[usize] = &[
    0, 1, 2, 3, 4, 5, 6, 8, 10, 12, 16, 20, 24, 32, 48, 64, 96, 128, 256, 1024, 4096, 65_536,
    1_000_000, 10_000_000,
];
const CONSTANT_DIMENSIONS: &[(&str, &str, Setter)] = &[
    ("max_analysis_steps", "CE900", |l, v| {
        l.max_analysis_steps = v
    }),
    ("execution.max_steps", "R100", |l, v| {
        l.execution.max_steps = v
    }),
    ("execution.max_call_depth", "R101", |l, v| {
        l.execution.max_call_depth = v
    }),
    ("execution.max_control_frames", "R101", |l, v| {
        l.execution.max_control_frames = v
    }),
    ("execution.max_stack_values", "R103", |l, v| {
        l.execution.max_stack_values = v
    }),
    ("execution.max_heap_bytes", "R105", |l, v| {
        l.execution.max_heap_bytes = v
    }),
];

/// (name, source, entry, arguments, words that may be named by an exit)
fn constant_fixtures() -> Vec<(&'static str, &'static str, &'static str, Vec<Value>)> {
    vec![
        (
            "calls, loop and multiple results",
            "word count [i64 -- i64] { while { dup 0 > } { 1 - } } fn values(x i64) -> (i64, bool) { x count 42 + true }",
            "values",
            vec![Value::I64(4)],
        ),
        (
            "nested calls",
            "fn leaf(x i64) -> i64 { x 1 + } fn mid(x i64) -> i64 { x leaf leaf } fn entry(x i64) -> i64 { x mid mid }",
            "entry",
            vec![Value::I64(1)],
        ),
        (
            "internal buffer",
            "fn entry() -> i64 { 2 buffer.new let b b 0 42 buffer.set b 0 buffer.get }",
            "entry",
            vec![],
        ),
        (
            "terminating recursion",
            "fn fact(n i64) -> i64 { n 1 > if { n n 1 - fact * } else { 1 } }",
            "fact",
            vec![Value::I64(5)],
        ),
    ]
}

#[test]
fn raising_any_constant_budget_preserves_results_or_exits_with_its_own_named_code() {
    for (name, source, entry, args) in constant_fixtures() {
        let checked = compile(source).unwrap_or_else(|e| panic!("{name}: {e}"));
        let baseline = evaluate(&checked, entry, args.clone(), &ConstantLimits::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(baseline.steps > 0 && baseline.analysis_steps > 0, "{name}");
        for (dimension, expected_code, set) in CONSTANT_DIMENSIONS {
            let mut finished_at = None;
            for &value in CONSTANT_LADDER {
                let mut limits = ConstantLimits::default();
                set(&mut limits, value);
                let context = format!("{name}: {dimension}={value}");
                match evaluate(&checked, entry, args.clone(), &limits) {
                    Ok(result) => {
                        finished_at.get_or_insert(value);
                        assert_eq!(result, baseline, "{context}");
                    }
                    Err(error) => {
                        assert!(
                            finished_at.is_none(),
                            "{context}: failed after a smaller budget finished: {error}"
                        );
                        assert_eq!(error.code, *expected_code, "{context}: {error}");
                        assert!(
                            error.message.contains(&format!("`{entry}`"))
                                || (error.code == "CE900" && error.message.contains("`")),
                            "{context}: exit does not name the constant function: {error}"
                        );
                        let advice = match error.code {
                            "CE900" => "raise ConstantLimits::max_analysis_steps",
                            _ => "needs a larger ConstantLimits::execution",
                        };
                        assert!(error.message.contains(advice), "{context}: {error}");
                    }
                }
            }
            assert!(finished_at.is_some(), "{name}: {dimension} never finished");
            let mut tenfold = ConstantLimits::default();
            set(&mut tenfold, finished_at.unwrap().max(1) * 10);
            assert_eq!(
                evaluate(&checked, entry, args.clone(), &tenfold).unwrap(),
                baseline,
                "{name}: {dimension} tenfold"
            );
        }
    }
}

#[test]
fn analysis_exit_names_the_word_being_analyzed_not_only_the_entry() {
    let checked =
        compile("fn leaf(x i64) -> i64 { x 1 + } fn entry(x i64) -> i64 { x leaf leaf }").unwrap();
    let mut names = std::collections::BTreeSet::new();
    for steps in 0..64 {
        let limits = ConstantLimits {
            max_analysis_steps: steps,
            ..ConstantLimits::default()
        };
        if let Err(error) = evaluate(&checked, "entry", vec![Value::I64(1)], &limits) {
            assert_eq!(error.code, "CE900");
            assert!(
                error.message.contains("(constant entry `entry`)"),
                "{error}"
            );
            for word in ["entry", "leaf"] {
                if error.message.contains(&format!("in `{word}` (")) {
                    names.insert(word);
                }
            }
        }
    }
    assert_eq!(names.into_iter().collect::<Vec<_>>(), ["entry", "leaf"]);
}

#[test]
fn every_budget_exit_leaves_effect_and_ownership_contracts_intact() {
    // No undeclared effects: output stays rejected at every analysis budget that
    // can reach it, never silently dropped, and a larger budget changes nothing.
    let checked = compile("fn helper() { 7 println } fn entry() -> i64 { helper 1 }").unwrap();
    let mut saw_reject = false;
    for &budget in CONSTANT_LADDER {
        let limits = ConstantLimits {
            max_analysis_steps: budget,
            ..ConstantLimits::default()
        };
        let error = evaluate(&checked, "entry", vec![], &limits).unwrap_err();
        assert!(matches!(error.code, "CE900" | "CE003"), "{budget}: {error}");
        saw_reject |= error.code == "CE003";
        assert!(!error.message.is_empty());
    }
    assert!(
        saw_reject,
        "a sufficient analysis budget must reach the output"
    );
    // Raising execution output allowance never lets a constant call print.
    let mut limits = ConstantLimits::default();
    limits.execution.max_output_bytes = 1 << 20;
    assert_eq!(
        evaluate(&checked, "entry", vec![], &limits)
            .unwrap_err()
            .code,
        "CE003"
    );
}
