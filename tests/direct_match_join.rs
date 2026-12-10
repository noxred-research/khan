use khan::{
    check::LanguageProfile,
    eval::{self, ResourceTrace, Value},
};
const TYPES: &str = "record Empty {} record Pair {left Buffer<i64>,right Buffer<i64>,marker i64} enum Choice {Owned Pair,Scalar i64,Empty Empty}";
fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        source,
        &Default::default(),
        LanguageProfile::ActiveVariantsExperiment0,
    )
}
#[test]
fn direct_owning_match_result_joins_transfer_each_active_case_in_reference() {
    for (construct, wanted, releases) in [
        (
            "2 buffer.new 3 buffer.new 42 record.new Pair enum.new Choice Owned",
            42,
            vec![24, 16],
        ),
        ("91 enum.new Choice Scalar", 91, vec![]),
        ("record.new Empty enum.new Choice Empty", 0, vec![]),
    ] {
        let source = format!(
            "{TYPES} fn retain(take e Choice)->Choice effects [] {{e enum.match Choice {{Owned {{enum.new Choice Owned}} Scalar {{enum.new Choice Scalar}} Empty {{enum.new Choice Empty}}}}}} fn main()->i64 effects [allocation trap] {{{construct} retain enum.match Choice {{Owned {{let p p field.get Pair marker p drop}} Scalar {{}} Empty {{drop 0}}}}}}"
        );
        let checked = compile(&source).unwrap();
        let mut trace = ResourceTrace::new(8).unwrap();
        let result = eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &Default::default(),
            &mut trace,
        )
        .unwrap();
        assert_eq!(result.values, vec![Value::I64(wanted)]);
        assert_eq!(trace.releases(), releases);
    }
    let bad = format!(
        "{TYPES} fn retain(take e Choice)->Choice effects [] {{e enum.match Choice {{Owned {{dup enum.new Choice Owned}} Scalar {{enum.new Choice Scalar}} Empty {{enum.new Choice Empty}}}}}} fn main() effects [] {{}}"
    );
    assert!(compile(&bad).is_err());
}

#[test]
fn direct_match_return_join_trap_cleans_only_the_active_payload_once() {
    for (construct, releases) in [
        (
            "2 buffer.new 3 buffer.new 42 record.new Pair enum.new Choice Owned",
            vec![24, 16],
        ),
        ("91 enum.new Choice Scalar", vec![]),
        ("record.new Empty enum.new Choice Empty", vec![]),
    ] {
        let source = format!(
            "{TYPES} fn retain(take e Choice)->Choice effects [] {{e enum.match Choice {{Owned {{enum.new Choice Owned}} Scalar {{enum.new Choice Scalar}} Empty {{enum.new Choice Empty}}}}}} fn main()->i64 effects [allocation trap] {{{construct} retain trap}}"
        );
        let checked = compile(&source).unwrap();
        let mut trace = ResourceTrace::new(8).unwrap();
        let error = eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &Default::default(),
            &mut trace,
        )
        .unwrap_err();
        assert_eq!(error.code, "R012", "{error:?}");
        assert_eq!(trace.releases(), releases);
    }
}
