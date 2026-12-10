use khan::{
    check::LanguageProfile,
    eval::{self, ResourceTrace, Value},
};
fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        source,
        &Default::default(),
        LanguageProfile::TextVariantsExperiment0,
    )
}
#[test]
fn actual_generic_copy_constructor_and_exhaustive_elimination_specialize() {
    let source = "enum U generic [T] where [T Copy] {A T,B i64} word make generic [T] where [T Copy] [T -- U[T]] effects [] {enum.new U[T] A} word eliminate generic [T] where [T Copy] [U[T] -- i64] effects [trap] {enum.match U[T] {A {drop 42} B {}}} fn main()->i64 effects [trap] {true generic.call make [bool] generic.call eliminate [bool]}";
    let checked = compile(source).unwrap();
    assert_eq!(
        eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .values,
        vec![Value::I64(42)]
    );
}
#[test]
fn actual_generic_owning_sum_preserves_unknown_cases_and_payload_cleanup() {
    let source = "enum U generic [T] where [T Copy] {Owned Buffer<i64>,Meta T} word make generic [T] where [T Copy] [Buffer<i64> -- U[T]] effects [] {enum.new U[T] Owned} word eliminate generic [T] where [T Copy] [U[T] -- i64] effects [] {enum.match U[T] {Owned {buffer.drop 42} Meta {drop 0}}} fn main()->i64 effects [allocation trap] {2 buffer.new generic.call make [bool] generic.call eliminate [bool]}";
    let checked = compile(source).unwrap();
    let mut trace = ResourceTrace::new(8).unwrap();
    assert_eq!(
        eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &Default::default(),
            &mut trace
        )
        .unwrap()
        .values,
        vec![Value::I64(42)]
    );
    assert_eq!(trace.releases(), &[16]);
}
#[test]
fn unused_generic_bad_payload_and_omitted_inactive_arm_still_reject() {
    let source = "enum U generic [T] where [T Copy] {Owned Buffer<i64>,Meta T} word bad generic [T] where [T Copy] [U[T] -- i64] effects [] {enum.match U[T] {Owned {dup buffer.drop buffer.drop 0} Meta {drop 0}}} fn main() effects [] {}";
    assert!(compile(source).is_err());
    let nonexhaustive = source.replace(" Meta {drop 0}", "");
    assert!(compile(&nonexhaustive).is_err());
}

#[test]
fn generic_owning_record_payload_partially_transfers_and_restores() {
    let types = "record P generic [T] where [T Copy] {a Buffer<i64>,b Buffer<i64>,n T} enum U generic [T] where [T Copy] {Owned P[T],Meta T}";
    let words = "word make generic [T] where [T Copy] [Buffer<i64> Buffer<i64> T -- U[T]] effects [] {record.new P[T] enum.new U[T] Owned} word use generic [T] where [T Copy] [U[T] -- i64] effects [trap] {enum.match U[T] {Owned {let p p field.take P[T] a let a a buffer.len p field.get P[T] n drop a p field.init P[T] a p drop} Meta {drop 0}}}";
    let source = format!(
        "{types} {words} fn main()->i64 effects [allocation trap] {{2 buffer.new 3 buffer.new true generic.call make [bool] generic.call use [bool]}}"
    );
    let checked = compile(&source).unwrap();
    let mut trace = ResourceTrace::new(8).unwrap();
    assert_eq!(
        eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &Default::default(),
            &mut trace
        )
        .unwrap()
        .values,
        vec![Value::I64(2)]
    );
    assert_eq!(trace.releases(), &[24, 16]);
    let bad = source.replace(
        "a p field.init P[T] a",
        "a drop p field.take P[T] a buffer.drop",
    );
    assert!(compile(&bad).is_err());
}
#[test]
fn generic_text_case_cleans_sealed_leaf_and_rejects_borrow_overlap_in_unused_word() {
    let source = "enum U generic [T] where [T Copy] {TextCase Text,Meta T} word use generic [T] where [T Copy] [U[T] -- i64] effects [trap] {enum.match U[T] {TextCase {let t t text.len t drop} Meta {drop 0}}} fn main()->i64 effects [allocation trap] {\"λ\" enum.new U[bool] TextCase generic.call use [bool]}";
    let checked = compile(source).unwrap();
    let mut trace = ResourceTrace::new(8).unwrap();
    assert_eq!(
        eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &Default::default(),
            &mut trace
        )
        .unwrap()
        .values,
        vec![Value::I64(2)]
    );
    assert_eq!(trace.releases(), &[194]);
    let bad = "record P generic [T] where [T Copy] {a Buffer<i64>,n T} enum U generic [T] where [T Copy] {Owned P[T],Meta T} word bad generic [T] where [T Copy] [U[T] -- i64] effects [trap] {enum.match U[T] {Owned {let p p field.with P[T] a in {p field.take P[T] a buffer.drop buffer.len} drop p drop 0} Meta {drop 0}}} fn main() effects [] {}";
    assert!(compile(bad).is_err());
}

#[test]
fn generic_two_unknown_inputs_and_case_preserving_result_keep_distinct_roots() {
    let source = "enum U generic [T] where [T Copy] {Owned Buffer<i64>,Meta T} word renew generic [T] where [T Copy] [U[T] -- U[T]] effects [allocation trap] {enum.match U[T] {Owned {buffer.drop 1 buffer.new enum.new U[T] Owned} Meta {enum.new U[T] Meta}}} word use generic [T] where [T Copy] [U[T] -- i64] effects [] {enum.match U[T] {Owned {buffer.drop 42} Meta {drop 0}}} word two generic [T] where [T Copy] [U[T] U[T] -- i64] effects [] {generic.call use [T] let n generic.call use [T] n +} fn main()->i64 effects [allocation trap] {2 buffer.new enum.new U[bool] Owned generic.call renew [bool] true enum.new U[bool] Meta generic.call two [bool]}";
    let checked = compile(source).unwrap();
    let mut trace = ResourceTrace::new(8).unwrap();
    assert_eq!(
        eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &Default::default(),
            &mut trace
        )
        .unwrap()
        .values,
        vec![Value::I64(42)]
    );
    assert_eq!(trace.releases(), &[16, 8]);
}

#[test]
fn generic_match_expansion_has_work_and_node_limits_and_wrong_payload_rejects() {
    use khan::generics::{self, GenericLimits};
    let source = "enum U generic [T] where [T Copy] {A T,B i64} word use generic [T] where [T Copy] [U[T] -- i64] effects [trap] {enum.match U[T] {A {drop 42} B {}}} fn main()->i64 effects [trap] {true enum.new U[bool] A generic.call use [bool]}";
    let checked = compile(source).unwrap();
    let work = checked.generics().unwrap().usage().work;
    let nodes = checked.generics().unwrap().usage().specialized_nodes;
    for limits in [
        GenericLimits {
            max_work: work - 1,
            ..Default::default()
        },
        GenericLimits {
            max_specialized_nodes: nodes - 1,
            ..Default::default()
        },
    ] {
        let error = generics::compile_with_profile(
            source,
            &Default::default(),
            &limits,
            LanguageProfile::TextVariantsExperiment0,
        )
        .unwrap_err();
        assert_eq!(error.code, "G900", "{error:?}");
    }
    let wrong = source.replace("true enum.new U[bool] A", "42 enum.new U[bool] A");
    assert!(compile(&wrong).is_err());
}

#[test]
fn raw_unused_generic_match_arms_authenticate_exhaustive_case_indices() {
    use khan::ast::{Declaration, NodeKind};
    for payload in ["T", "Buffer<i64>"] {
        let source = format!(
            "enum U generic [T] where [T Copy] {{A {payload},B {payload}}} word use generic [T] where [T Copy] [U[T] -- i64] effects [trap] {{enum.match U[T] {{A {{drop 42}} B {{drop 42}}}}}} fn main() effects [] {{}}"
        );
        let limits = Default::default();
        let parsed = khan::parser::parse_source(
            &khan::lexer::lex(&source, &limits).unwrap(),
            &limits,
            LanguageProfile::TextVariantsExperiment0,
        )
        .unwrap();
        khan::check::check_generic_templates(&parsed, &limits).unwrap();
        for mutation in 0..4 {
            let mut raw = parsed.clone();
            let Declaration::GenericWord(word) = &mut raw.declarations[0] else {
                panic!()
            };
            let NodeKind::VariantMatchExpr { arms, .. } = &mut word.body[0].kind else {
                panic!()
            };
            match mutation {
                0 => {
                    arms.pop();
                }
                1 => arms[1].0 = 0,
                2 => arms[1].0 = 2,
                3 => arms.swap(0, 1),
                _ => unreachable!(),
            }
            assert!(
                khan::check::check_generic_templates(&raw, &limits).is_err(),
                "payload={payload} mutation={mutation}"
            );
        }
    }
}

#[test]
fn generic_dispatch_preserves_text_bytes_leaf_identity_and_nominal_copy_argument() {
    for (construct, expected, releases) in [
        ("\"λ\" enum.new U[Marker] TextCase", 2, vec![194]),
        ("b\"abc\" enum.new U[Marker] BytesCase", 3, vec![195]),
        ("42 record.new Marker enum.new U[Marker] Meta", 42, vec![]),
    ] {
        let source = format!(
            "record Marker {{n i64}} enum U generic [T] where [T Copy] {{TextCase Text,BytesCase Bytes,Meta T}} word use generic [T] where [T Copy] [U[T] -- i64] effects [trap] {{enum.match U[T] {{TextCase {{let t t text.len t drop}} BytesCase {{let b b bytes.len b drop}} Meta {{drop 42}}}}}} fn main()->i64 effects [allocation trap] {{{construct} generic.call use [Marker]}}"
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
        assert_eq!(result.values, vec![Value::I64(expected)]);
        assert_eq!(trace.releases(), releases);
        let wrong_leaf = source.replace(
            "TextCase {let t t text.len t drop}",
            "TextCase {let t t bytes.len t drop}",
        );
        assert!(compile(&wrong_leaf).is_err());
    }
}
