use khan::{Limits, check::LanguageProfile};
fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
}
fn output(source: &str) -> String {
    khan::eval::execute(
        &compile(source).unwrap(),
        "main",
        vec![],
        &khan::eval::RunLimits::default(),
    )
    .unwrap()
    .output
}
#[test]
fn generic_copy_record_identity_and_dup_use_actual_nominal_grounding() {
    assert_eq!(
        output(
            "record P { x i64 } word copy generic [T] where [T Copy] [T -- T T] effects [] {dup} fn main() effects [host-io trap] {7 record.new P generic.call copy [P] field.get P x println field.get P x println}"
        ),
        "7\n7\n"
    );
}
#[test]
fn data_copy_bounds_do_not_prove_scalar_print_or_equality() {
    for body in ["println", "dup == drop", "dup + drop"] {
        let source = format!(
            "record P {{ x i64 }} word bad generic [T] where [T Copy] [T --] effects [host-io trap] {{{body}}} fn main() effects [] {{}}"
        );
        assert!(
            compile(&source).is_err(),
            "accepted universal Copy template {body}"
        );
    }
}
#[test]
fn numeric_bounds_reject_records_and_rigid_nominal_equations() {
    for source in [
        "record P { x i64 } word numeric generic [T] where [T Numeric] [T -- T] effects [] {} fn main() effects [] {1 record.new P generic.call numeric [P] drop}",
        "record P { x i64 } word bad generic [T] where [T Copy] [T -- P] effects [] {} fn main() effects [] {}",
        "word bad generic [T U] where [T Copy U Copy] [T -- U] effects [] {} fn main() effects [] {}",
    ] {
        assert!(compile(source).is_err(), "accepted {source}");
    }
}
#[test]
fn inferred_rows_and_explicit_calls_carry_records() {
    assert_eq!(
        output(
            "record P { x i64 } word identity infer effects [] {} fn first(p P) -> i64 effects [] {p field.get P x} fn main() effects [host-io trap] {19 record.new P identity first println}"
        ),
        "19\n"
    );
}
#[test]
fn branch_and_loop_rows_preserve_exact_record_identity() {
    assert_eq!(
        output(
            "record P { x i64 } fn main() effects [host-io trap nontermination-possible] {11 record.new P true if {} else {} while {false} {} field.get P x println}"
        ),
        "11\n"
    );
    assert!(compile("record P { x i64 } record Q { x i64 } fn main() effects [] {true if {1 record.new P} else {1 record.new Q} drop}").is_err());
}

#[test]
fn inferred_record_creation_and_extraction_ground_real_rows() {
    assert_eq!(
        output(
            "record P {x i64} word make infer effects [] {record.new P} word read infer effects [] {field.get P x} fn main() effects [host-io trap] {23 make read println}"
        ),
        "23\n"
    );
}
