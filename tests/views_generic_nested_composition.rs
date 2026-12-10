use khan::{
    check::LanguageProfile,
    eval::{self, Value},
};
const SOURCE: &str = "enum Inner generic[T] where[T Copy]{TextCase Text,Meta T} enum Outer generic[T] where[T Copy]{Wrapped Inner[T],Meta T} word wrap generic[T] where[T Copy][Inner[T] -- Outer[T]] effects[]{enum.new Outer[T] Wrapped} word use generic[T] where[T Copy][Outer[T] -- i64] effects[trap]{enum.match Outer[T]{Wrapped{enum.match Inner[T]{TextCase{2 6 text.slice.with {text.scalars}} Meta{drop 0}}} Meta{drop 0}}} fn main()->i64 effects[allocation trap]{\"İ😀\" enum.new Inner[bool] TextCase generic.call wrap[bool] generic.call use[bool]}";
#[test]
fn generic_nested_text_payload_has_real_borrowed_extent_source_oracle() {
    let p = khan::compile_with_profile(
        SOURCE,
        &Default::default(),
        LanguageProfile::TextViewsVariantsExperiment0,
    )
    .unwrap();
    assert_eq!(
        eval::execute(&p, "main", vec![], &Default::default())
            .unwrap()
            .values,
        vec![Value::I64(1)]
    );
}
fn compile(s: &str) -> khan::CheckedProgram {
    khan::compile_with_profile(
        s,
        &Default::default(),
        LanguageProfile::TextViewsVariantsExperiment0,
    )
    .unwrap()
}
#[test]
fn generic_nested_text_view_releases_exact_payload_once() {
    use eval::{ResourceTrace, execute_with_resource_trace};
    let p = compile(SOURCE);
    let mut trace = ResourceTrace::new(8).unwrap();
    assert_eq!(
        execute_with_resource_trace(&p, "main", vec![], &Default::default(), &mut trace)
            .unwrap()
            .values,
        vec![Value::I64(1)]
    );
    assert_eq!(trace.releases(), &[198]);
}
#[test]
fn unknown_nested_sum_inputs_results_preserve_text_and_arbitrary_bytes_views() {
    let types =
        "enum Inner{TextCase Text,BytesCase Bytes,Number i64} enum Outer{Wrapped Inner,Number i64}";
    let make = "fn make(flag bool)->Outer effects[allocation trap]{flag if{\"İ😀\" enum.new Inner TextCase}else{b\"\\xff\\0\" enum.new Inner BytesCase} enum.new Outer Wrapped}";
    let reduce = "fn reduce(take e Outer)->i64 effects[trap]{e enum.match Outer{Wrapped{enum.match Inner{TextCase{2 6 text.slice.with {text.scalars}} BytesCase{0 1 bytes.slice.with {0 bytes.get}} Number{}}} Number{}}}";
    let p = compile(&format!(
        "{types} {make} {reduce} fn main()->(i64,i64) effects[allocation trap]{{true make reduce false make reduce}}"
    ));
    assert_eq!(
        eval::execute(&p, "main", vec![], &Default::default())
            .unwrap()
            .values,
        vec![Value::I64(1), Value::I64(255)]
    );
}
#[test]
fn unused_generic_and_nested_views_cannot_move_origin_or_return_borrow() {
    let prefix = "enum U generic[T] where[T Copy]{TextCase Text,Meta T}";
    let bad = format!(
        "{prefix} word bad generic[T] where[T Copy][U[T] -- i64] effects[trap]{{enum.match U[T]{{TextCase{{let t t 0 1 text.slice.with {{text.len drop t text.encode bytes.len}}}} Meta{{drop 0}}}}}} fn main() effects[]{{}}"
    );
    let error = khan::compile_with_profile(
        &bad,
        &Default::default(),
        LanguageProfile::TextViewsVariantsExperiment0,
    )
    .unwrap_err();
    assert_eq!(error.code, "O101", "{error:?}");
    let escape = format!(
        "{prefix} word leak generic[T] where[T Copy][U[T] -- Text] effects[allocation trap]{{enum.match U[T]{{TextCase{{0 1 text.slice.with {{}}}} Meta{{drop \"x\"}}}}}} fn main() effects[]{{}}"
    );
    assert_eq!(
        khan::compile_with_profile(
            &escape,
            &Default::default(),
            LanguageProfile::TextViewsVariantsExperiment0
        )
        .unwrap_err()
        .code,
        "O107"
    );
}
#[test]
fn combined_raw_ir_profile_downgrade_cannot_retain_missing_feature_authority() {
    let p = compile(SOURCE);
    for (profile, code) in [
        (LanguageProfile::TextVariantsExperiment0, "TX900"),
        (LanguageProfile::TextViewsExperiment0, "K006"),
        (LanguageProfile::TextBytesExperiment0, "K006"),
    ] {
        let mut raw = khan::kir::lower(&p).unwrap().into_program();
        raw.profile = profile;
        assert_eq!(
            khan::kir::verify(raw, &Default::default())
                .unwrap_err()
                .code,
            code
        );
    }
}
#[test]
fn combined_empty_and_unused_type_programs_keep_all_artifact_adapters_closed() {
    for source in [
        "fn main() effects[]{}",
        "enum U{T Text,B Bytes} fn main() effects[]{}",
    ] {
        let p = compile(source);
        let ir = khan::kir::lower(&p).unwrap();
        assert_eq!(
            khan::const_eval::evaluate(&p, "main", vec![], &Default::default())
                .unwrap_err()
                .code,
            "CE002"
        );
        assert_eq!(
            khan::native::emit_verified_llvm(&ir, Some("main"))
                .unwrap_err()
                .code,
            "B001"
        );
        assert_eq!(
            khan::native::text_wasm_layout_sha256(&ir).unwrap_err().code,
            "TX900"
        );
        assert_eq!(
            khan::native::partial_wasm_layout_sha256(&ir)
                .unwrap_err()
                .code,
            "B001"
        );
        assert_eq!(khan::mlir::emit(&ir).unwrap_err().code, "TX900");
        assert_eq!(
            khan::c_abi::generate_verified(&ir, &[]).err().unwrap().code,
            "C003"
        );
    }
}
#[test]
fn mixed_view_decode_failure_retains_prior_nul_output_and_drains_active_payload() {
    use eval::{ResourceTrace, execute_with_resource_trace, execute_with_writer};
    let p = compile(
        "enum U{B Bytes,N i64} fn reduce(take u U) effects[allocation trap host-io]{u enum.match U{B{0 2 bytes.slice.with {\"\\0\" text.print bytes.copy bytes.decode drop}} N{drop}}} fn main() effects[allocation trap host-io]{b\"\\0\\xff\" enum.new U B reduce}",
    );
    let mut output = Vec::new();
    assert_eq!(
        execute_with_writer(&p, "main", vec![], &Default::default(), &mut output)
            .unwrap_err()
            .code,
        "TX102"
    );
    assert_eq!(output, b"\0");
    let mut trace = ResourceTrace::new(8).unwrap();
    assert_eq!(
        execute_with_resource_trace(&p, "main", vec![], &Default::default(), &mut trace)
            .unwrap_err()
            .code,
        "TX102"
    );
    assert_eq!(trace.releases(), &[193, 194, 194]);
}
#[test]
fn old_component_profiles_keep_new_combined_word_namespace_and_gate() {
    for profile in [
        LanguageProfile::TextVariantsExperiment0,
        LanguageProfile::TextViewsExperiment0,
        LanguageProfile::TextBytesExperiment0,
    ] {
        let source = "fn stable()->i64 effects[]{42} fn main()->i64 effects[]{stable}";
        let p = khan::compile_with_profile(source, &Default::default(), profile).unwrap();
        assert_eq!(
            eval::execute(&p, "main", vec![], &Default::default())
                .unwrap()
                .values,
            vec![Value::I64(42)]
        );
    }
}
#[test]
fn generic_record_payload_view_composes_with_disjoint_partial_leaf_take() {
    use eval::{ResourceTrace, execute_with_resource_trace};
    let types = "record P generic[T] where[T Copy]{text Text,bytes Bytes,n T} enum U generic[T] where[T Copy]{Owned P[T],Meta T}";
    let word = "word use generic[T] where[T Copy][U[T] -- i64] effects[trap]{enum.match U[T]{Owned{let p p field.with P[T] text in {2 6 text.slice.with {text.scalars p field.take P[T] bytes bytes.len +}}} Meta{drop 0}}}";
    let p = compile(&format!(
        "{types} {word} fn main()->i64 effects[allocation trap]{{\"İ😀\" b\"\\xff\\0\" true record.new P[bool] enum.new U[bool] Owned generic.call use[bool]}}"
    ));
    let mut trace = ResourceTrace::new(8).unwrap();
    assert_eq!(
        execute_with_resource_trace(&p, "main", vec![], &Default::default(), &mut trace)
            .unwrap()
            .values,
        vec![Value::I64(3)]
    );
    assert_eq!(trace.releases(), &[194, 198]);
}
#[test]
fn active_payload_view_control_quota_failure_is_not_hidden_copy_and_cleans_origin() {
    use eval::{ResourceTrace, RunLimits, execute_with_resource_trace};
    let source = "enum U{T Text,N i64} fn read(take u U)->i64 effects[trap]{u enum.match U{T{0 1 text.slice.with {0 1 text.slice.with {0 1 text.slice.with {0 1 text.slice.with {text.len}}}}} N{}}} fn main()->i64 effects[allocation trap]{\"x\" enum.new U T read}";
    let p = compile(source);
    let mut trace = ResourceTrace::new(8).unwrap();
    let error = execute_with_resource_trace(
        &p,
        "main",
        vec![],
        &RunLimits {
            max_stack_values: 3,
            ..Default::default()
        },
        &mut trace,
    )
    .unwrap_err();
    assert_eq!(error.code, "R105");
    assert!(error.message.contains("view metadata"));
    assert_eq!(trace.releases(), &[193]);
    assert_eq!(
        eval::execute(
            &p,
            "main",
            vec![],
            &RunLimits {
                max_stack_values: 4,
                ..Default::default()
            }
        )
        .unwrap()
        .values,
        vec![Value::I64(1)]
    );
}
#[test]
fn mixed_raw_same_payload_wrong_tag_rejects_before_view_authority() {
    use khan::kir::InstructionKind;
    let p = compile(
        "enum U{A Text,B Text} fn read(take u U)->i64 effects[trap]{u enum.match U{A{0 1 text.slice.with {text.len}} B{0 1 text.slice.with {text.len}}}} fn main()->i64 effects[allocation trap]{\"x\" enum.new U A read}",
    );
    let mut raw = khan::kir::lower(&p).unwrap().into_program();
    let i = raw
        .functions
        .iter_mut()
        .flat_map(|f| &mut f.blocks)
        .flat_map(|b| &mut b.instructions)
        .find(|i| matches!(i.kind, InstructionKind::VariantPayload { variant: 0, .. }))
        .unwrap();
    if let InstructionKind::VariantPayload { variant, .. } = &mut i.kind {
        *variant = 1;
    }
    assert_eq!(
        khan::kir::verify(raw, &Default::default())
            .unwrap_err()
            .code,
        "K006"
    );
}
#[test]
fn real_combined_cli_executes_generic_nested_view_and_keeps_package_closed() {
    use khan::package::{BuildIdentity, PackageLimits, TargetProfile, resolve};
    use std::{fs, process::Command};
    let root = std::env::temp_dir().join(format!("khan-mixed-view-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let input = root.join("main.kh");
    fs::write(
        &input,
        SOURCE.replace(
            "fn main()->i64 effects[allocation trap]",
            "fn value()->i64 effects[allocation trap]",
        ) + " fn main() effects[allocation trap host-io]{value println}",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("run")
        .arg(&input)
        .args(["--language-profile", "text-views-variants-experiment-0"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"1\n");
    fs::create_dir(root.join("app")).unwrap();
    fs::create_dir(root.join("app/src")).unwrap();
    fs::write(
        root.join("app/src/main.kh"),
        "module main; fn main() effects[]{}",
    )
    .unwrap();
    fs::write(root.join("app/Khan.toml"),"schema_version=5\nname=\"app\"\nversion=\"0.1.0\"\nentry=\"main\"\npublish=false\nlanguage_profile=\"text-views-variants-experiment-0\"\n[sources]\nmain=\"src/main.kh\"\n").unwrap();
    let error = resolve(
        &root,
        &root.join("app"),
        &BuildIdentity::new(&"a".repeat(64), TargetProfile::Reference).unwrap(),
        &PackageLimits::default(),
    )
    .unwrap_err();
    assert_eq!(error.code, "P201");
    fs::remove_dir_all(root).unwrap();
}
