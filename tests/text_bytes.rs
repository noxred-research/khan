use khan::{
    Limits,
    check::LanguageProfile,
    eval::{RunLimits, Value, execute},
};
fn compile(source: &str) -> khan::CheckedProgram {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::TextBytesExperiment0,
    )
    .unwrap()
}
#[test]
fn utf8_literal_and_scalar_vs_byte_length_execute_through_canonical_pipeline() {
    let p = compile(
        "fn main() -> (i64,i64) effects [allocation trap] { \"İ😀e\\u{301}\\0\" let t t text.len t text.scalars }",
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(10), Value::I64(5)]
    );
}
#[test]
fn empty_nul_combining_and_four_byte_scalar_output_exact_bytes() {
    let p = compile(
        "fn main() effects [allocation trap host-io] { \"\" text.print \"İ\\0😀e\\u{301}\" text.print }",
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .output
            .as_bytes(),
        b"\xc4\xb0\0\xf0\x9f\x98\x80e\xcc\x81"
    );
}
#[test]
fn owners_copy_explicitly_and_source_dup_cannot_copy_storage() {
    for body in [
        "\"x\" dup drop drop",
        "b\"\\xff\" dup drop drop",
        "\"x\" let t t drop t text.len drop",
        "\"x\" let t t text.encode drop t text.len drop",
    ] {
        assert!(
            khan::compile_with_profile(
                &format!("fn main() effects [allocation trap] {{ {body} }}"),
                &Limits::default(),
                LanguageProfile::TextBytesExperiment0
            )
            .is_err(),
            "{body}"
        );
    }
    let p =
        compile("fn main() -> i64 effects [allocation trap] { \"😀\" let t t text.copy text.len }");
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(4)]
    );
}
#[test]
fn byte_access_and_scalar_access_have_distinct_manual_oracles() {
    let p = compile(
        "fn main() -> (i64,i64,i64) effects [allocation trap] { \"İ😀\" let t t 0 text.byte t 1 text.scalar b\"\\xff\\0\" 0 bytes.get }",
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(196), Value::I64(128512), Value::I64(255)]
    );
}
#[test]
fn checked_byte_slice_borrows_owner_and_allocates_independent_copy() {
    let p = compile(
        "fn main() -> (i64,i64) effects [allocation trap] { \"İ😀\" let t t 2 6 text.slice.copy text.len t text.len }",
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(4), Value::I64(6)]
    );
    for body in [
        "\"İ\" 1 2 text.slice.copy drop",
        "\"😀\" 0 3 text.slice.copy drop",
    ] {
        let p = compile(&format!("fn main() effects [allocation trap] {{ {body} }}"));
        assert_eq!(
            execute(&p, "main", vec![], &RunLimits::default())
                .unwrap_err()
                .code,
            "TX103"
        );
    }
    for body in [
        "\"x\" -1 text.byte drop",
        "\"x\" 1 text.byte drop",
        "\"😀\" 1 text.scalar drop",
        "b\"\" 0 bytes.get drop",
        "\"x\" 2 1 text.slice.copy drop",
    ] {
        let p = compile(&format!("fn main() effects [allocation trap] {{ {body} }}"));
        assert_eq!(
            execute(&p, "main", vec![], &RunLimits::default())
                .unwrap_err()
                .code,
            "TX101"
        );
    }
}
#[test]
fn arbitrary_bytes_decode_validates_strict_utf8_without_replacement() {
    for bytes in [
        "\\xc0\\xaf",
        "\\xed\\xa0\\x80",
        "\\xf4\\x90\\x80\\x80",
        "\\xe2\\x82",
        "\\x80",
        "\\xc2\\x20",
    ] {
        let p = compile(&format!(
            "fn main() effects [allocation trap] {{ b\"{bytes}\" bytes.decode drop }}"
        ));
        let e = execute(&p, "main", vec![], &RunLimits::default()).unwrap_err();
        assert_eq!(e.code, "TX102");
        assert!(e.message.contains("byte 0"));
    }
    let p = compile(
        "fn main() effects [allocation trap host-io] { b\"\\xc4\\xb0\\0\" bytes.decode text.print }",
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .output,
        "İ\0"
    );
}
#[test]
fn text_fields_partially_move_reinitialize_and_borrow_through_existing_records() {
    let p = compile(
        "record R { t Text, b Bytes } fn main() -> (i64,i64) effects [allocation trap] { \"İ😀\" b\"\\xff\\0\" record.new R let r r field.with R t in {text.len} r field.take R t text.len \"e\\u{301}\" r field.init R t r field.with R t in {text.scalars} drop }",
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(6), Value::I64(6)]
    );
}
#[test]
fn raw_literal_surrogate_escape_and_malformed_escape_fail() {
    for literal in [
        "\"\\u{d800}\"",
        "\"\\u{110000}\"",
        "\"\\u{}\"",
        "\"\\q\"",
        "b\"\\xzz\"",
        "b\"İ\"",
        "\"unterminated",
    ] {
        assert_eq!(
            khan::compile_with_profile(
                &format!("fn main() effects [allocation trap] {{ {literal} drop }}"),
                &Limits::default(),
                LanguageProfile::TextBytesExperiment0
            )
            .unwrap_err()
            .code,
            "TX002",
            "{literal}"
        );
    }
    assert!(khan::compile("fn main() { \"ASCII\" drop }").is_err());
}
#[test]
fn literal_punctuation_is_payload_and_source_spans_remain_original_bytes() {
    let source = "fn main() effects [allocation trap host-io] { \"# -> -- { } İ\" text.print }";
    let p = compile(source);
    let node = &p.program().functions[0].body[0];
    assert_eq!(&source[node.span.start..node.span.end], "\"# -> -- { } İ\"");
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .output,
        "# -> -- { } İ"
    );
}
#[test]
fn unsupported_backends_and_constant_evaluation_fail_closed() {
    let p = compile("fn main() -> i64 effects [allocation trap] { \"İ\" text.len }");
    assert!(
        khan::native::emit_llvm(&p, Some("main"))
            .unwrap()
            .contains("@khan_partial_types_register_v2")
    );
    assert!(khan::const_eval::evaluate(&p, "main", vec![], &Default::default()).is_err());
}
#[test]
fn memory_quota_reuses_storage_and_terminal_failure_cleans_all_owners() {
    use khan::eval::{ResourceTrace, execute_with_resource_trace};
    let p = compile("fn main() effects [allocation trap] { \"İ\" drop \"İ\" drop }");
    let limits = RunLimits {
        max_heap_bytes: 194,
        ..Default::default()
    };
    let mut trace = ResourceTrace::new(16).unwrap();
    execute_with_resource_trace(&p, "main", vec![], &limits, &mut trace).unwrap();
    assert_eq!(trace.releases(), &[194, 194]);
    let p = compile(
        "fn main() effects [allocation trap] { \"İ\" let t t 1 text.byte drop t text.copy drop b\"\\xff\" bytes.decode drop }",
    );
    let mut trace = ResourceTrace::new(16).unwrap();
    assert_eq!(
        execute_with_resource_trace(&p, "main", vec![], &RunLimits::default(), &mut trace)
            .unwrap_err()
            .code,
        "TX102"
    );
    assert_eq!(trace.releases(), &[194, 193, 194]);
    let p = compile("fn main() effects [allocation trap] { \"İ\" drop }");
    assert_eq!(
        execute(
            &p,
            "main",
            vec![],
            &RunLimits {
                max_heap_bytes: 193,
                ..Default::default()
            }
        )
        .unwrap_err()
        .code,
        "R105"
    );
}
#[test]
fn raw_kir_cannot_relabel_owned_text_literal_as_bytes_or_scalar() {
    let p = compile("fn main() effects [allocation trap] { \"İ\" drop }");
    for ty in [khan::ast::Type::I64, khan::ast::Type::Defined(7)] {
        let mut raw = khan::kir::lower(&p).unwrap().into_program();
        for i in &mut raw.functions[0].blocks[0].instructions {
            if let khan::kir::InstructionKind::OctetLiteral { output, .. } = &mut i.kind {
                output.ty = ty.into();
            }
        }
        assert!(khan::kir::verify(raw, &Default::default()).is_err());
    }
}
#[test]
fn host_copy_adapter_keeps_context_identity_and_owned_bytes() {
    let source = "fn main() -> Text effects [allocation trap] { \"İ\\0😀\" } fn count(in t Text) -> i64 effects [trap] {t text.len}";
    let p = compile(source);
    let values = execute(&p, "main", vec![], &RunLimits::default())
        .unwrap()
        .values;
    let Value::Octets(v) = &values[0] else {
        panic!("missing text owner")
    };
    assert_eq!(v.as_text(), Some("İ\0😀"));
    assert_eq!(v.as_bytes(), b"\xc4\xb0\0\xf0\x9f\x98\x80");
    assert_eq!(
        execute(&p, "count", values.clone(), &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(7)]
    );
    let other = compile(source);
    assert_eq!(
        execute(&other, "count", values, &RunLimits::default())
            .unwrap_err()
            .code,
        "R010"
    );
}
#[test]
fn generic_word_can_operate_on_an_owned_text_with_sealed_contract() {
    let p = compile(
        "word length generic [T] where [T Copy] [Text -- i64] effects [trap] {text.len} fn main() -> i64 effects [allocation trap] { \"İ\" generic.call length [i64] }",
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(2)]
    );
}
#[test]
fn dead_text_operations_after_trap_replay_affine_rules() {
    for body in [
        "trap \"x\" dup drop drop",
        "\"x\" let t trap t drop t text.len drop",
    ] {
        assert!(
            khan::compile_with_profile(
                &format!("fn main() effects [allocation trap] {{ {body} }}"),
                &Limits::default(),
                LanguageProfile::TextBytesExperiment0
            )
            .is_err(),
            "{body}"
        );
    }
    let p = compile("fn main() effects [allocation trap] {trap \"x\" text.len drop}");
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap_err()
            .code,
        "R012"
    );
}
#[test]
fn generic_record_constructor_keeps_text_ground_type_and_ownership() {
    let p = compile(
        "record R generic [T] where [T Copy] {text Text,value T} word make generic [T] where [T Copy] [T -- R[T]] effects [allocation trap] {\"İ😀\" swap record.new R[T]} fn main() -> i64 effects [allocation trap] {42 generic.call make [i64] field.take R[i64] text text.len}",
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(6)]
    );
}
#[test]
fn modules_resolve_builtin_owned_text_in_original_source_provenance() {
    use khan::modules::{ModuleLimits, ModuleSource};
    use std::collections::BTreeMap;
    let root=ModuleSource{id:"root".into(),name:"root".into(),text:"module root; use lib as l; fn main() effects [allocation trap host-io] {l.make text.len println}".into(),imports:BTreeMap::from([("lib".into(),"lib".into())])};
    let lib = ModuleSource {
        id: "lib".into(),
        name: "lib".into(),
        text: "module lib; pub fn make() -> Text effects [allocation trap] {\"İ😀\"}".into(),
        imports: BTreeMap::new(),
    };
    let p = khan::modules::compile_package(
        "root",
        &[root, lib],
        &ModuleLimits {
            language_profile: LanguageProfile::TextBytesExperiment0,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        execute(p.program(), "main", vec![], &RunLimits::default())
            .unwrap()
            .output,
        "6\n"
    );
}
#[test]
fn modules_preserve_public_text_field_and_private_record_authority() {
    use khan::modules::{ModuleLimits, ModuleSource};
    use std::collections::BTreeMap;
    let lib=ModuleSource{id:"lib".into(),name:"lib".into(),text:"module lib; pub record R {pub text Text,hidden i64} pub fn make() -> R effects [allocation trap] {\"İ😀\" 42 record.new R}".into(),imports:BTreeMap::new()};
    let root=ModuleSource{id:"root".into(),name:"root".into(),text:"module root; use lib as l; fn main() effects [allocation trap host-io] {l.make field.take l.R text text.len println}".into(),imports:BTreeMap::from([("lib".into(),"lib".into())])};
    let limits = ModuleLimits {
        language_profile: LanguageProfile::TextBytesExperiment0,
        ..Default::default()
    };
    let p = khan::modules::compile_package("root", &[root.clone(), lib.clone()], &limits).unwrap();
    assert_eq!(
        execute(p.program(), "main", vec![], &RunLimits::default())
            .unwrap()
            .output,
        "6\n"
    );
    let bad=ModuleSource{text:"module root; use lib as l; fn main() effects [allocation trap] {l.make field.get l.R hidden drop}".into(),..root};
    assert_eq!(
        khan::modules::compile_package("root", &[bad, lib], &limits)
            .unwrap_err()
            .diagnostic
            .code,
        "M004"
    );
}
#[test]
fn removed_consuming_move_cannot_forge_an_octet_conversion_certificate() {
    let p = compile("fn main() effects [allocation trap] {b\"ok\" bytes.decode drop}");
    let mut raw = khan::kir::lower(&p).unwrap().into_program();
    let instructions = &mut raw.functions[0].blocks[0].instructions;
    let from = instructions
        .iter()
        .find_map(|i| {
            if let khan::kir::InstructionKind::OwnerMove { input, .. } = i.kind {
                Some(input)
            } else {
                None
            }
        })
        .unwrap();
    instructions.retain(|i| !matches!(i.kind, khan::kir::InstructionKind::OwnerMove { .. }));
    for instruction in instructions {
        if let khan::kir::InstructionKind::OctetOperation { input, .. } = &mut instruction.kind {
            *input = from;
        }
    }
    assert!(
        khan::kir::verify(raw, &Default::default())
            .unwrap_err()
            .message
            .contains("explicit OwnerMove")
    );
}
#[test]
fn runtime_and_literal_pool_work_limits_and_streamed_failure_preserve_boundaries() {
    use khan::eval::{ResourceTrace, execute_with_resource_trace, execute_with_writer};
    let source = format!(
        "fn main() effects [allocation trap] {{\"{}\" drop}}",
        "x".repeat(200)
    );
    let p = compile(&source);
    let mut trace = ResourceTrace::new(8).unwrap();
    assert_eq!(
        execute_with_resource_trace(
            &p,
            "main",
            vec![],
            &RunLimits {
                max_steps: 100,
                ..Default::default()
            },
            &mut trace
        )
        .unwrap_err()
        .code,
        "R100"
    );
    assert!(trace.releases().is_empty());
    let raw = khan::kir::lower(&p).unwrap().into_program();
    assert_eq!(
        khan::kir::verify(
            raw,
            &khan::kir::VerificationLimits {
                max_metadata_bytes: 100,
                ..Default::default()
            }
        )
        .unwrap_err()
        .code,
        "K900"
    );
    let p = compile(
        "fn main() effects [allocation trap host-io] {\"İ\\0\" text.print b\"\\xff\" bytes.decode drop}",
    );
    let mut bytes = vec![];
    assert_eq!(
        execute_with_writer(&p, "main", vec![], &RunLimits::default(), &mut bytes)
            .unwrap_err()
            .code,
        "TX102"
    );
    assert_eq!(bytes, b"\xc4\xb0\0");
    let p = compile("fn main() effects [allocation trap host-io] {\"İ\" text.print}");
    assert_eq!(
        execute(
            &p,
            "main",
            vec![],
            &RunLimits {
                max_output_bytes: 1,
                ..Default::default()
            }
        )
        .unwrap_err()
        .code,
        "R104"
    );
}
#[test]
fn generic_condition_replacement_preserves_exact_text_leaf_shape() {
    let p = compile(
        "record R generic [T] where [T Copy] {text Text,value T} word renew generic [T] where [T Copy] [R[T] -- R[T]] effects [allocation trap nontermination-possible] {let p while {\"😀\" p field.replace R[T] text false} {} p} fn main() -> (i64,i64) effects [allocation trap nontermination-possible] {\"İ\" 11 record.new R[i64] generic.call renew [i64] field.take R[i64] text text.len \"İİ\" true record.new R[bool] generic.call renew [bool] field.take R[bool] text text.len}",
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(4), Value::I64(4)]
    );
}
#[test]
fn legacy_user_words_with_new_experimental_spelling_keep_their_original_behavior() {
    for word in ["text.len", "bytes.decode", "text.print"] {
        let source = format!("fn {word}(x i64) -> i64 {{x}} fn main() -> i64 {{3 {word}}}");
        let p = khan::compile(&source).unwrap();
        assert_eq!(
            execute(&p, "main", vec![], &RunLimits::default())
                .unwrap()
                .values,
            vec![Value::I64(3)]
        );
    }
}
#[test]
fn old_data_profile_preserves_preexisting_user_spelling_and_nominal_names() {
    for word in ["text.len", "bytes.decode", "text.print"] {
        let source =
            format!("fn {word}()->i64 effects [] {{42}} fn main()->i64 effects [] {{{word}}}");
        let p = khan::compile_with_profile(
            &source,
            &Limits::default(),
            LanguageProfile::DataTypesExperiment0,
        )
        .unwrap();
        assert_eq!(
            execute(&p, "main", vec![], &RunLimits::default())
                .unwrap()
                .values,
            vec![Value::I64(42)]
        );
    }
    for name in ["Text", "Bytes"] {
        let source = format!(
            "record {name}{{x i64}} fn main()->i64 effects [] {{42 record.new {name} field.get {name} x}}"
        );
        let p = khan::compile_with_profile(
            &source,
            &Limits::default(),
            LanguageProfile::DataTypesExperiment0,
        )
        .unwrap();
        assert_eq!(
            execute(&p, "main", vec![], &RunLimits::default())
                .unwrap()
                .values,
            vec![Value::I64(42)]
        );
    }
}
#[test]
fn raw_ast_and_kir_cannot_downgrade_text_family_profile_authority() {
    for source in [
        "fn main() effects [allocation trap] {\"İ\" drop}",
        "record R {t Text} fn main() effects [trap] {trap}",
    ] {
        let p = compile(source);
        for profile in [
            LanguageProfile::Legacy,
            LanguageProfile::RowEffectsExperiment0,
            LanguageProfile::AnnotatedGenericsExperiment0,
            LanguageProfile::DataTypesExperiment0,
        ] {
            let mut raw = khan::kir::lower(&p).unwrap().into_program();
            raw.profile = profile;
            assert_eq!(
                khan::kir::verify(raw, &Default::default())
                    .unwrap_err()
                    .code,
                "K006"
            );
            assert_eq!(
                khan::check::check_with_profile(
                    p.clone().into_program(),
                    &Limits::default(),
                    profile
                )
                .unwrap_err()
                .code,
                "TX001"
            );
        }
    }
}
#[test]
fn old_data_module_aliases_are_calls_and_new_literals_require_explicit_profile() {
    use khan::modules::{ModuleLimits, ModuleSource};
    use std::collections::BTreeMap;
    let root=ModuleSource{id:"root".into(),name:"root".into(),text:"module root; use library as text; fn main() effects [host-io trap] {41 text.len println}".into(),imports:BTreeMap::from([("library".into(),"lib".into())])};
    let lib = ModuleSource {
        id: "lib".into(),
        name: "library".into(),
        text: "module library; pub fn len(x i64)->i64 effects [] {x 1 +}".into(),
        imports: BTreeMap::new(),
    };
    let p = khan::modules::compile_package(
        "root",
        &[root, lib],
        &ModuleLimits {
            language_profile: LanguageProfile::DataTypesExperiment0,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        execute(p.program(), "main", vec![], &RunLimits::default())
            .unwrap()
            .output,
        "42\n"
    );
    for profile in [
        LanguageProfile::Legacy,
        LanguageProfile::RowEffectsExperiment0,
        LanguageProfile::AnnotatedGenericsExperiment0,
        LanguageProfile::DataTypesExperiment0,
    ] {
        assert!(
            khan::compile_with_profile(
                "fn main() effects [allocation trap] {\"İ\" drop}",
                &Limits::default(),
                profile
            )
            .is_err()
        );
    }
}
#[test]
fn explicit_text_profile_is_available_at_real_cli_reference_frontdoor() {
    let dir = std::env::temp_dir().join(format!("khan-text-frontdoor-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.kh");
    std::fs::write(
        &path,
        "fn main() effects [allocation trap host-io] {\"İ\\0😀\" text.print}",
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("run")
        .arg(&path)
        .args(["--language-profile", "text-bytes-experiment-0"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"\xc4\xb0\0\xf0\x9f\x98\x80");
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
#[test]
fn editable_ast_literal_pool_is_bounded_before_kir_payload_copy() {
    let p = compile("fn main() effects [allocation trap] {\"x\" drop}");
    let mut raw = p.into_program();
    if let khan::ast::NodeKind::OctetLiteral { data, .. } = &mut raw.functions[0].body[0].kind {
        *data = khan::octets::Data::Text("x".repeat(20000));
    }
    assert!(
        khan::check::check_with_profile(
            raw,
            &Limits {
                max_source_bytes: 100,
                ..Default::default()
            },
            LanguageProfile::TextBytesExperiment0
        )
        .is_err()
    );
}
#[test]
fn empty_text_profile_cannot_emit_legacy_native_or_wasm_contract() {
    let p = compile("fn main() effects [] {}");
    let ir = khan::kir::lower(&p).unwrap();
    let native = khan::native::emit_verified_llvm(&ir, Some("main")).unwrap();
    assert!(native.contains("@khan_partial_types_register_v2"));
    assert!(!native.contains("@khan_partial_types_register_v1"));
    assert!(khan::native::emit_partial_wasm_llvm(&ir, &["main".into()]).is_err());
    assert!(khan::native::partial_wasm_layout_sha256(&ir).is_err());
}
#[test]
fn identical_module_bytes_have_distinct_text_and_data_profile_identity() {
    use khan::modules::{ModuleLimits, ModuleSource};
    use std::collections::BTreeMap;
    let source = ModuleSource {
        id: "root".into(),
        name: "root".into(),
        text: "module root; fn main() effects [] {}".into(),
        imports: BTreeMap::new(),
    };
    let run = |profile| {
        khan::modules::compile_package(
            "root",
            std::slice::from_ref(&source),
            &ModuleLimits {
                language_profile: profile,
                ..Default::default()
            },
        )
        .unwrap()
    };
    let text = run(LanguageProfile::TextBytesExperiment0);
    let data = run(LanguageProfile::DataTypesExperiment0);
    assert_eq!(
        data.program()
            .generics()
            .unwrap()
            .source_identity()
            .semantic_sha256(),
        "e07d6973d270518d765870e08c229c73f78cfe5c2dc2c12f05f3b4ecf86506e6"
    );
    assert_ne!(
        text.program()
            .generics()
            .unwrap()
            .source_identity()
            .semantic_sha256(),
        data.program()
            .generics()
            .unwrap()
            .source_identity()
            .semantic_sha256()
    );
}
#[test]
fn real_cli_empty_text_profile_cannot_install_legacy_llvm_artifact() {
    let dir = std::env::temp_dir().join(format!("khan-text-backend-gate-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("main.kh");
    let target = dir.join("out.ll");
    std::fs::write(&source, "fn main() effects [] {}").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args([
            "--language-profile",
            "text-bytes-experiment-0",
            "--emit",
            "llvm",
            "-o",
        ])
        .arg(&target)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let native = std::fs::read_to_string(&target).unwrap();
    assert!(native.contains("@khan_partial_types_register_v2"));
    assert!(!native.contains("@khan_partial_types_register_v1"));
    std::fs::remove_file(&target).unwrap();
    std::fs::remove_file(source).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
