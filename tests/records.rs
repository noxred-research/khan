use khan::{Limits, check::LanguageProfile};
fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
}
#[test]
fn actual_source_records_execute() {
    let checked=compile("record Point { x i64, y i64 } fn main() effects [host-io trap] { 2 3 record.new Point field.get Point x println }").unwrap();
    let output =
        khan::eval::execute(&checked, "main", vec![], &khan::eval::RunLimits::default()).unwrap();
    assert_eq!(output.output, "2\n");
}
#[test]
fn source_nominals_reject_equal_shapes_and_invalid_declarations() {
    for source in [
        "record A { x i64 } record B { x i64 } fn main() effects [] {1 record.new A field.get B x drop}",
        "record A { x i64, x i64 } fn main() effects [] {}",
        "record A { x A } fn main() effects [] {}",
        "record A { x Missing } fn main() effects [] {}",
        "record A { x Buffer<i64> } fn main() effects [trap] {1 buffer.new record.new A dup drop drop}",
    ] {
        assert!(compile(source).is_err(), "accepted {source}");
    }
}
#[test]
fn forward_nested_records_and_empty_record_execute() {
    let checked=compile("record Outer { inner Inner } record Inner { value i32 } record Empty {} fn main() effects [host-io trap] {41i32 record.new Inner record.new Outer field.get Outer inner field.get Inner value println record.new Empty dup drop drop}").unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &khan::eval::RunLimits::default())
            .unwrap()
            .output,
        "41\n"
    );
    assert_eq!(checked.program().type_origins.len(), 3);
    assert!(
        checked
            .program()
            .type_origins
            .iter()
            .all(|origin| origin.span.end > origin.span.start)
    );
}
#[test]
fn field_order_count_names_and_nominal_calls_are_checked() {
    for source in [
        "record P { x i64, y bool } fn main() effects [] {true 2 record.new P drop}",
        "record P { x i64, y i64 } fn main() effects [] {2 record.new P drop}",
        "record P { x i64 } fn main() effects [] {1 record.new P field.get P absent drop}",
        "record P { x i64 } record Q { x i64 } fn consume(q Q) effects [] {q drop} fn main() effects [] {1 record.new P consume}",
        "record P { x i64 } fn main() effects [host-io trap] {1 record.new P println}",
        "record P { x i64 } fn main() effects [] {1 record.new P dup == drop}",
        "record P { x Buffer<i64> } fn main() effects [trap] {trap 1 buffer.new record.new P dup drop drop}",
    ] {
        assert!(compile(source).is_err(), "accepted {source}");
    }
}
#[test]
fn legacy_and_other_profiles_do_not_admit_record_syntax() {
    for profile in [
        LanguageProfile::Legacy,
        LanguageProfile::RowEffectsExperiment0,
        LanguageProfile::AnnotatedGenericsExperiment0,
    ] {
        assert!(
            khan::compile_with_profile(
                "record P { x i64 } fn main() effects [] {}",
                &Limits::default(),
                profile
            )
            .is_err()
        );
    }
}
#[test]
fn field_quota_is_enforced_before_allocation() {
    let limits = Limits {
        max_stack_items: 1,
        ..Limits::default()
    };
    assert_eq!(
        khan::compile_with_profile(
            "record P {x i64,y i64} fn main() effects [] {}",
            &limits,
            LanguageProfile::DataTypesExperiment0
        )
        .unwrap_err()
        .code,
        "DT900"
    );
}

#[test]
fn type_resolution_work_and_name_quotas_are_independent_of_execution() {
    let limits = Limits {
        max_steps: 1,
        ..Limits::default()
    };
    assert_eq!(
        khan::compile_with_profile(
            "record P {x i64} fn main() effects [] {}",
            &limits,
            LanguageProfile::DataTypesExperiment0
        )
        .unwrap_err()
        .code,
        "DT900"
    );
    let source = format!(
        "record P {{{} i64}} fn main() effects [] {{}}",
        "x".repeat(257)
    );
    assert_eq!(compile(&source).unwrap_err().code, "DT900");
    assert!(compile("record fn {} fn main() effects [] {}").is_err());
}
#[test]
fn nested_record_profile_source_exhausts_a_budget_without_host_stack_overflow() {
    let source = format!(
        "record P {{x i64}} fn main() effects [trap] {{trap {}1 record.new P drop{}}}",
        "while {false} {".repeat(255),
        "} ".repeat(255)
    );
    let limits = Limits {
        max_depth: 256,
        ..Limits::default()
    };
    let tokens = khan::lexer::lex(&source, &limits).unwrap();
    khan::parser::parse_source(&tokens, &limits, LanguageProfile::DataTypesExperiment0).unwrap();
    let error = khan::compile_with_profile(&source, &limits, LanguageProfile::DataTypesExperiment0)
        .unwrap_err();
    assert!(matches!(error.code, "O300" | "G900" | "I900"), "{error}");
}
