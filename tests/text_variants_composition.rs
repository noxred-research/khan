use khan::{
    check::LanguageProfile as P,
    eval::{self, ResourceTrace, Value},
};
fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(source, &Default::default(), P::TextVariantsExperiment0)
}
const TYPES: &str = "record Empty {} record Payload {text Text,bytes Bytes,buffer Buffer<i64>,n i64} enum Choice {Owned Payload,Number i64,Empty Empty}";
#[test]
fn real_mixed_text_bytes_buffer_payload_moves_matches_and_cleans_only_active() {
    let source = format!(
        "{TYPES} fn make()->Choice effects [allocation trap] {{\"λ\" b\"\\x01\\x02\\x03\" 2 buffer.new 42 record.new Payload enum.new Choice Owned}} fn consume(take e Choice)->i64 effects [trap] {{e enum.match Choice {{Owned {{let p p field.with Payload text in {{text.len}} drop p field.with Payload bytes in {{bytes.len}} drop p field.get Payload n p drop}} Number {{}} Empty {{drop 0}}}}}} fn main()->i64 effects [allocation trap] {{make consume}}"
    );
    let program = compile(&source).unwrap();
    let mut trace = ResourceTrace::new(16).unwrap();
    assert_eq!(
        eval::execute_with_resource_trace(
            &program,
            "main",
            vec![],
            &Default::default(),
            &mut trace
        )
        .unwrap()
        .values,
        vec![Value::I64(42)]
    );
    assert_eq!(trace.releases(), &[16, 195, 194]);
}
#[test]
fn combined_source_profile_grants_no_empty_old_artifact_contract() {
    let checked = compile("fn main()->i64 effects [] {42}").unwrap();
    let kir = khan::kir::lower(&checked).unwrap();
    assert!(khan::native::emit_verified_llvm(&kir, Some("main")).is_err());
    assert!(khan::native::partial_wasm_layout_sha256(&kir).is_err());
    assert!(khan::native::text_wasm_layout_sha256(&kir).is_err());
    assert!(khan::native::emit_text_wasm_llvm(&kir, &["main".to_string()]).is_err());
    assert!(khan::mlir::emit(&kir).is_err());
}

#[test]
fn partial_text_payload_detaches_reinstalls_and_preserves_leaf_identity() {
    let good = format!(
        r#"{TYPES} fn main()->i64 effects [allocation trap] {{"λ" b"abc" 2 buffer.new 42 record.new Payload enum.new Choice Owned enum.match Choice {{Owned {{let p p field.take Payload text let t t text.len p field.get Payload n + t p field.init Payload text p drop}} Number {{}} Empty {{drop 0}}}}}}"#
    );
    let program = compile(&good).unwrap();
    let mut trace = ResourceTrace::new(16).unwrap();
    assert_eq!(
        eval::execute_with_resource_trace(
            &program,
            "main",
            vec![],
            &Default::default(),
            &mut trace
        )
        .unwrap()
        .values,
        vec![Value::I64(44)]
    );
    assert_eq!(trace.releases(), &[16, 195, 194]);
    let wrong = good.replace(
        "t p field.init Payload text",
        "t drop b\"x\" p field.init Payload text",
    );
    assert!(compile(&wrong).is_err());
    let hole = good.replace(
        "t p field.init Payload text p drop",
        "t drop p enum.new Choice Owned drop",
    );
    assert!(compile(&hole).is_err());
}
#[test]
fn raw_unused_families_cannot_change_combined_admission() {
    let source = format!("{TYPES} fn main()->i64 effects [] {{42}}");
    let program = compile(&source).unwrap();
    let raw = khan::kir::lower(&program).unwrap().into_program();
    for profile in [
        P::DataTypesExperiment0,
        P::TextBytesExperiment0,
        P::ActiveVariantsExperiment0,
    ] {
        let mut changed = raw.clone();
        changed.profile = profile;
        assert!(khan::kir::verify(changed, &Default::default()).is_err());
    }
    for profile in [P::DataTypesExperiment0, P::ActiveVariantsExperiment0] {
        let old = "fn text.len()->i64 effects [] {7} fn bytes.decode()->i64 effects [] {9} fn main()->i64 effects [] {text.len bytes.decode +}";
        let checked = khan::compile_with_profile(old, &Default::default(), profile).unwrap();
        assert_eq!(
            eval::execute(&checked, "main", vec![], &Default::default())
                .unwrap()
                .values,
            vec![Value::I64(16)]
        );
    }
}
