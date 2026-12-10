use khan::{
    Limits,
    check::LanguageProfile,
    eval::{RunLimits, Value, execute},
};
fn compile(s: &str) -> khan::CheckedProgram {
    khan::compile_with_profile(s, &Limits::default(), LanguageProfile::TextViewsExperiment0)
        .unwrap()
}
#[test]
fn noncopy_unicode_range_borrow_runs_without_payload_copy() {
    let p = compile(
        "fn count(in v Text)->i64 effects[trap]{v text.scalars} fn main()->i64 effects[allocation trap]{\"İ😀\\0\" let t t 2 6 text.slice.with {count} t text.len +}",
    );
    let limits = RunLimits {
        max_heap_bytes: 199,
        ..RunLimits::default()
    };
    assert_eq!(
        execute(&p, "main", vec![], &limits).unwrap().values,
        vec![Value::I64(8)]
    );
    let copy = compile(
        "fn main()->i64 effects[allocation trap]{\"İ😀\\0\" let t t 2 6 text.slice.copy text.scalars t text.len +}",
    );
    assert_eq!(
        execute(&copy, "main", vec![], &limits).unwrap_err().code,
        "R105"
    );
}
#[test]
fn nested_utf8_ranges_compose_against_original_owner() {
    let p = compile(
        "fn read(in v Text)->(i64,i64,i64) effects[trap]{v text.len v text.scalars v 0 text.scalar} fn main()->(i64,i64,i64,i64) effects[allocation trap]{\"xİ😀\\0z\" let t t 1 8 text.slice.with {2 6 text.slice.with {read}} t text.len}",
    );
    let limits = RunLimits {
        max_heap_bytes: 201,
        ..RunLimits::default()
    };
    assert_eq!(
        execute(&p, "main", vec![], &limits).unwrap().values,
        vec![
            Value::I64(4),
            Value::I64(1),
            Value::I64(128512),
            Value::I64(9)
        ]
    );
}
#[test]
fn arbitrary_bytes_views_and_nested_offsets_do_not_reinterpret_utf8() {
    let p = compile(
        "fn main()->(i64,i64) effects[allocation trap]{b\"\\xff\\xc4\\xb0\\0\" let b b 1 4 bytes.slice.with {1 3 bytes.slice.with {0 bytes.get}} b bytes.len}",
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(176), Value::I64(4)]
    );
}
#[test]
fn empty_end_view_and_embedded_nul_output_are_exact() {
    let p = compile(
        "fn main()->i64 effects[allocation trap host-io]{\"İ\\0😀\" let t t 2 3 text.slice.with {text.print} t 7 7 text.slice.with {text.scalars}}",
    );
    let result = execute(&p, "main", vec![], &RunLimits::default()).unwrap();
    assert_eq!(result.output.as_bytes(), b"\0");
    assert_eq!(result.values, vec![Value::I64(0)]);
}
#[test]
fn range_and_utf8_boundary_failures_keep_exact_existing_codes() {
    for (body, code) in [
        ("\"İ😀\" 1 2 text.slice.with {text.len drop}", "TX103"),
        ("\"İ😀\" 2 5 text.slice.with {text.len drop}", "TX103"),
        ("b\"\\xff\" -1 1 bytes.slice.with {bytes.len drop}", "TX101"),
        ("b\"xx\" 2 1 bytes.slice.with {bytes.len drop}", "TX101"),
        ("b\"xx\" 0 3 bytes.slice.with {bytes.len drop}", "TX101"),
    ] {
        let p = compile(&format!("fn main() effects[allocation trap]{{{body}}}"));
        assert_eq!(
            execute(&p, "main", vec![], &RunLimits::default())
                .unwrap_err()
                .code,
            code,
            "{body}"
        );
    }
}
#[test]
fn views_cannot_escape_or_broaden_permissions() {
    let cases = [
        ("\"x\" 0 1 text.slice.with {let v}", "E0300", "O107"),
        (
            "\"x\" 0 1 text.slice.with {text.encode drop}",
            "E0300",
            "O107",
        ),
        (
            "\"x\" 0 1 text.slice.with {dup text.len drop text.len drop}",
            "E0205",
            "",
        ),
        (
            "\"x\" let t t 0 1 text.slice.with {text.len drop t drop}",
            "E0300",
            "O101",
        ),
        (
            "\"x\" let t t 0 1 text.slice.with {text.len drop t text.encode drop}",
            "E0300",
            "O101",
        ),
    ];
    for (body, code, reason) in cases {
        let error = khan::compile_with_profile(
            &format!("fn main() effects[allocation trap]{{{body}}}"),
            &Limits::default(),
            LanguageProfile::TextViewsExperiment0,
        )
        .unwrap_err();
        assert_eq!(error.code, code, "{body}: {error:?}");
        if !reason.is_empty() {
            assert!(error.message.starts_with(reason), "{body}: {error:?}");
        }
    }
    let error = khan::compile_with_profile(
        "fn main()->Text effects[allocation trap]{\"x\" 0 1 text.slice.with {}}",
        &Limits::default(),
        LanguageProfile::TextViewsExperiment0,
    )
    .unwrap_err();
    assert_eq!(error.code, "O107");
}
#[test]
fn failing_bounds_preserve_reverse_owner_event_cleanup() {
    use khan::eval::{ResourceTrace, execute_with_resource_trace};
    let p = compile(
        "fn main() effects[allocation trap]{\"a\" \"bc\" swap 0 9 text.slice.with {text.len drop} drop}",
    );
    let mut trace = ResourceTrace::new(4).unwrap();
    assert_eq!(
        execute_with_resource_trace(&p, "main", vec![], &RunLimits::default(), &mut trace)
            .unwrap_err()
            .code,
        "TX101"
    );
    assert_eq!(trace.releases(), &[194, 193]);
}
#[test]
fn generic_word_view_executes_and_unused_owner_escape_is_rejected() {
    let p = compile(
        "word count generic[T] where[T Copy] [T Text -- T i64] effects[trap]{0 4 text.slice.with {text.scalars}} fn main()->(i64,i64) effects[allocation trap]{42 \"😀\" generic.call count[i64]}",
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(42), Value::I64(1)]
    );
    let error=khan::compile_with_profile("word leak generic[T] where[T Copy] [T -- Text] effects[allocation trap]{\"x\" 0 1 text.slice.with {swap drop}} fn main() effects[]{}",&Limits::default(),LanguageProfile::TextViewsExperiment0).unwrap_err();
    assert_eq!(error.code, "O107");
}
#[test]
fn nested_record_view_allows_disjoint_sibling_partial_take() {
    let p = compile(
        "record R {text Text,bytes Bytes} fn main()->i64 effects[allocation trap]{\"İ😀\" b\"\\xff\" record.new R let r r field.with R text in {2 6 text.slice.with {text.scalars r field.take R bytes bytes.len +}}}",
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(2)]
    );
}
#[test]
fn borrowed_in_calls_cannot_return_pack_or_consume_views() {
    for source in [
        "fn steal(take v Text) effects[trap]{v drop} fn main() effects[allocation trap]{\"x\" 0 1 text.slice.with {steal}}",
        "fn write(inout v Text) effects[trap]{v text.len drop} fn main() effects[allocation trap]{\"x\" 0 1 text.slice.with {write}}",
        "record R {v Text} fn main()->R effects[allocation trap]{\"x\" 0 1 text.slice.with {record.new R}}",
    ] {
        let error = khan::compile_with_profile(
            source,
            &Limits::default(),
            LanguageProfile::TextViewsExperiment0,
        )
        .unwrap_err();
        assert_eq!(error.code, "E0300", "{source}: {error:?}");
        assert!(
            error.message.starts_with("O107") || error.message.starts_with("O101"),
            "{source}: {error:?}"
        );
    }
}
#[test]
fn views_transport_through_control_flow_without_changing_region() {
    let p = compile(
        "fn main()->(i64,i64) effects[allocation trap]{\"İ😀\" let t t 0 6 text.slice.with {true if {2 6 text.slice.with {text.scalars}} else {text.scalars}} t text.len}",
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(1), Value::I64(6)]
    );
}
#[test]
fn omitted_source_after_trap_still_replays_view_ownership() {
    let source = "fn main() effects[allocation trap]{\"x\" let t trap t 0 1 text.slice.with {text.len drop t drop}}";
    let error = khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::TextViewsExperiment0,
    )
    .unwrap_err();
    assert_eq!(error.code, "E0300", "{error:?}");
    assert!(error.message.starts_with("O101:"), "{error:?}");
    let p = compile(
        "fn main() effects[allocation trap]{\"x\" let t trap t 0 1 text.slice.with {text.len drop}}",
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap_err()
            .code,
        "R012"
    );
}
#[test]
fn new_profile_authority_cannot_be_downgraded_in_raw_ast_or_kir() {
    let p =
        compile("fn main()->i64 effects[allocation trap]{\"😀\" 0 4 text.slice.with {text.len}}");
    let mut raw = khan::kir::lower(&p).unwrap().into_program();
    raw.profile = LanguageProfile::TextBytesExperiment0;
    assert_eq!(
        khan::kir::verify(raw, &Default::default())
            .unwrap_err()
            .code,
        "TX900"
    );
    assert_eq!(
        khan::check::check_with_profile(
            p.clone().into_program(),
            &Limits::default(),
            LanguageProfile::TextBytesExperiment0
        )
        .unwrap_err()
        .code,
        "TX900"
    );
}
#[test]
fn raw_kir_view_region_and_missing_end_mutants_reject() {
    use khan::kir::InstructionKind;
    let p =
        compile("fn main()->i64 effects[allocation trap]{\"x\" 0 1 text.slice.with {text.len}}");
    for mutation in 0..3 {
        let mut raw = khan::kir::lower(&p).unwrap().into_program();
        for block in &mut raw.functions[0].blocks {
            if mutation == 2 {
                block
                    .instructions
                    .retain(|i| !matches!(i.kind, InstructionKind::OctetProjectEnd { .. }));
            }
            for i in &mut block.instructions {
                if mutation == 0
                    && let InstructionKind::OctetProjectBegin { region, .. } = &mut i.kind
                {
                    *region = 0;
                }
                if mutation == 1
                    && let InstructionKind::OctetProjectEnd { region, .. } = &mut i.kind
                {
                    *region += 100;
                }
            }
        }
        let error = khan::kir::verify(raw, &Default::default()).unwrap_err();
        assert_eq!(
            error.code,
            if mutation == 0 { "K006" } else { "E0300" },
            "mutation{mutation}: {error:?}"
        );
    }
}
#[test]
fn new_profile_backend_and_layout_routes_are_closed_even_for_empty_program() {
    for source in [
        "fn main() effects[]{}",
        "fn main()->i64 effects[allocation trap]{\"x\" 0 1 text.slice.with {text.len}}",
    ] {
        let p = compile(source);
        let ir = khan::kir::lower(&p).unwrap();
        assert_eq!(
            khan::native::emit_llvm(&p, Some("main")).unwrap_err().code,
            "TX900"
        );
        assert_eq!(
            khan::native::emit_verified_llvm(&ir, Some("main"))
                .unwrap_err()
                .code,
            "TX900"
        );
        assert_eq!(
            khan::native::text_wasm_layout_sha256(&ir).unwrap_err().code,
            "TX900"
        );
        assert_eq!(
            khan::native::partial_wasm_layout_sha256(&ir)
                .unwrap_err()
                .code,
            "TX900"
        );
        assert_eq!(
            khan::native::emit_text_wasm_llvm(&ir, &["main".into()])
                .err()
                .unwrap()
                .code,
            "TX900"
        );
    }
}
#[test]
fn old_profile_user_declarations_keep_new_dotted_spellings() {
    for profile in [
        LanguageProfile::Legacy,
        LanguageProfile::RowEffectsExperiment0,
        LanguageProfile::AnnotatedGenericsExperiment0,
        LanguageProfile::DataTypesExperiment0,
        LanguageProfile::TextBytesExperiment0,
    ] {
        let effects = if profile == LanguageProfile::Legacy {
            ""
        } else {
            "effects[]"
        };
        for name in ["text.slice.with", "bytes.slice.with"] {
            let source =
                format!("fn {name}()->i64 {effects}{{42}} fn main()->i64 {effects}{{{name}}}");
            let p = khan::compile_with_profile(&source, &Limits::default(), profile).unwrap();
            assert_eq!(
                execute(&p, "main", vec![], &RunLimits::default())
                    .unwrap()
                    .values,
                vec![Value::I64(42)]
            );
        }
    }
}
#[test]
fn authorized_module_view_body_retains_defining_source_and_profile_identity() {
    use khan::modules::{ModuleLimits, ModuleSource};
    use std::collections::BTreeMap;
    let root=ModuleSource{id:"root".into(),name:"root".into(),text:"module root; use lib as l; fn main() effects[allocation trap host-io]{\"😀\" l.count println}".into(),imports:BTreeMap::from([("lib".into(),"lib".into())])};
    let lib=ModuleSource{id:"lib".into(),name:"lib".into(),text:"module lib; pub fn count(in v Text)->i64 effects[trap]{v 0 4 text.slice.with {text.scalars}}".into(),imports:BTreeMap::new()};
    let p = khan::modules::compile_package(
        "root",
        &[root, lib],
        &ModuleLimits {
            language_profile: LanguageProfile::TextViewsExperiment0,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(p.program().profile(), LanguageProfile::TextViewsExperiment0);
    assert_eq!(
        execute(p.program(), "main", vec![], &RunLimits::default())
            .unwrap()
            .output,
        "1\n"
    );
}
#[test]
fn work_and_output_budgets_charge_selected_extent_and_remain_cumulative() {
    let literal = "a".repeat(4096) + "😀";
    let p = compile(&format!(
        "fn main()->i64 effects[allocation trap]{{\"{literal}\" 4096 4100 text.slice.with {{text.scalars}}}}"
    ));
    let limits = RunLimits {
        max_steps: 4300,
        ..RunLimits::default()
    };
    assert_eq!(
        execute(&p, "main", vec![], &limits).unwrap().values,
        vec![Value::I64(1)]
    );
    let full = compile(&format!(
        "fn main()->i64 effects[allocation trap]{{\"{literal}\" text.scalars}}"
    ));
    assert_eq!(
        execute(&full, "main", vec![], &limits).unwrap_err().code,
        "R100"
    );
    let p = compile(
        "fn main() effects[allocation trap host-io]{\"prefix\\0suffix\" 6 7 text.slice.with {text.print}}",
    );
    let limit = RunLimits {
        max_output_bytes: 1,
        ..RunLimits::default()
    };
    assert_eq!(
        execute(&p, "main", vec![], &limit)
            .unwrap()
            .output
            .as_bytes(),
        b"\0"
    );
    let zero = RunLimits {
        max_output_bytes: 0,
        ..RunLimits::default()
    };
    assert_eq!(execute(&p, "main", vec![], &zero).unwrap_err().code, "R104");
}
#[test]
fn independent_copy_may_escape_view_but_carries_only_selected_bytes() {
    let p = compile(
        "fn main()->Text effects[allocation trap]{b\"\\xff\\xc4\\xb0\\0\" 1 3 bytes.slice.with {bytes.copy bytes.decode}}",
    );
    let result = execute(&p, "main", vec![], &RunLimits::default()).unwrap();
    let Value::Octets(value) = &result.values[0] else {
        panic!("Text result")
    };
    assert_eq!(value.as_text(), Some("İ"));
    assert_eq!(value.as_bytes(), b"\xc4\xb0");
}
#[test]
fn loop_view_reads_and_post_failure_quota_reuse_keep_lifetime_rules() {
    use khan::eval::{ResourceTrace, execute_with_resource_trace};
    let p = compile(
        "fn read(in t Text)->i64 effects[trap nontermination-possible]{0 while{dup 3 <}{1 + t 0 4 text.slice.with {text.scalars drop}}} fn main()->i64 effects[allocation trap nontermination-possible]{\"😀\" read}",
    );
    assert_eq!(
        execute(&p, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(3)]
    );
    let failure =
        compile("fn main() effects[allocation trap]{\"a\" 0 1 text.slice.with {\"bc\" drop trap}}");
    let mut trace = ResourceTrace::new(4).unwrap();
    let limits = RunLimits {
        max_heap_bytes: 387,
        ..RunLimits::default()
    };
    assert_eq!(
        execute_with_resource_trace(&failure, "main", vec![], &limits, &mut trace)
            .unwrap_err()
            .code,
        "R012"
    );
    assert_eq!(trace.releases(), &[194, 193]);
    let next =
        compile("fn main()->i64 effects[allocation trap]{\"a\" 0 1 text.slice.with {text.len}}");
    assert_eq!(
        execute(
            &next,
            "main",
            vec![],
            &RunLimits {
                max_heap_bytes: 193,
                ..Default::default()
            }
        )
        .unwrap()
        .values,
        vec![Value::I64(1)]
    );
}
#[test]
fn constant_adapter_is_closed_for_new_profile_including_empty_source() {
    let p = compile("fn main() effects[]{}");
    assert_eq!(
        khan::const_eval::evaluate(&p, "main", vec![], &Default::default())
            .unwrap_err()
            .code,
        "CE002"
    );
}
#[test]
fn source_view_families_cannot_retag_and_raw_kir_output_family_rejects() {
    for body in [
        "b\"\\xff\" 0 1 text.slice.with {text.len drop}",
        "\"x\" 0 1 bytes.slice.with {bytes.len drop}",
        "b\"x\" 0 1 bytes.slice.with {text.len drop}",
    ] {
        let error = khan::compile_with_profile(
            &format!("fn main() effects[allocation trap]{{{body}}}"),
            &Limits::default(),
            LanguageProfile::TextViewsExperiment0,
        )
        .unwrap_err();
        assert_eq!(error.code, "E0205", "{body}: {error:?}");
    }
    let p =
        compile("fn main()->i64 effects[allocation trap]{\"x\" 0 1 text.slice.with {text.len}}");
    let mut raw = khan::kir::lower(&p).unwrap().into_program();
    let bytes = raw
        .types
        .types
        .iter()
        .position(|d| matches!(d, khan::type_context::TypeDefinition::OwnedBytes))
        .unwrap();
    for block in &mut raw.functions[0].blocks {
        for i in &mut block.instructions {
            if let khan::kir::InstructionKind::OctetProjectBegin { output, .. } = &mut i.kind {
                output.ty = khan::ast::Type::Defined(bytes).into();
            }
        }
    }
    assert_eq!(
        khan::kir::verify(raw, &Default::default())
            .unwrap_err()
            .code,
        "K006"
    );
}
#[test]
fn scoped_view_does_not_grant_private_module_field_access() {
    use khan::modules::{ModuleLimits, ModuleSource};
    use std::collections::BTreeMap;
    let root=ModuleSource{id:"root".into(),name:"root".into(),text:"module root; use lib as l; fn main() effects[allocation trap]{l.make field.with l.R secret in {0 1 text.slice.with {text.len drop}}}".into(),imports:BTreeMap::from([("lib".into(),"lib".into())])};
    let lib=ModuleSource{id:"lib".into(),name:"lib".into(),text:"module lib; pub record R {secret Text} pub fn make()->R effects[allocation trap]{\"x\" record.new R}".into(),imports:BTreeMap::new()};
    let error = khan::modules::compile_package(
        "root",
        &[root, lib],
        &ModuleLimits {
            language_profile: LanguageProfile::TextViewsExperiment0,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(error.diagnostic.code, "M004");
}
#[test]
fn real_cli_runs_unicode_view_and_rejects_unadmitted_routes_without_artifacts() {
    use std::process::Command;
    let root = std::env::temp_dir().join(format!("khan-private-views-cli-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let source = root.join("main.kh");
    std::fs::write(&source,"fn main() effects[allocation trap host-io]{\"İ😀\\0\" let t t 2 6 text.slice.with {text.scalars} t text.len + println}").unwrap();
    let cli = env!("CARGO_BIN_EXE_khan");
    let output = Command::new(cli)
        .arg("run")
        .arg(&source)
        .args(["--language-profile", "text-views-experiment-0"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"8\n");
    let empty = root.join("empty.kh");
    std::fs::write(&empty, "fn main() effects[]{}").unwrap();
    for (name, args, code) in [
        ("native", vec!["build", "--experimental-llvm"], "TX900"),
        ("llvm", vec!["build", "--emit", "llvm"], "TX900"),
        ("wasm", vec!["build", "--target", "wasm32-web"], "TX900"),
        (
            "header",
            vec![
                "build",
                "--emit",
                "c-header",
                "--export",
                "main=khan_view_main",
            ],
            "C003",
        ),
    ] {
        let artifact = root.join(name);
        let mut command = Command::new(cli);
        command
            .arg(args[0])
            .arg(&empty)
            .args(&args[1..])
            .args(["--language-profile", "text-views-experiment-0", "-o"])
            .arg(&artifact);
        let output = command.output().unwrap();
        assert!(!output.status.success(), "{name}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(code),
            "{name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!artifact.exists(), "{name} artifact");
        assert!(
            !artifact.with_extension("web.json").exists(),
            "{name} sidecar"
        );
    }
    let output = Command::new(cli)
        .arg("const")
        .arg(&empty)
        .args(["--language-profile", "text-views-experiment-0"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("CE002"));
    assert!(output.stdout.is_empty());
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn borrowed_control_storage_is_bounded_and_failure_releases_only_real_owner() {
    use khan::eval::{ResourceTrace, execute_with_resource_trace};
    let p = compile(
        "fn main()->i64 effects[allocation trap]{\"x\" 0 1 text.slice.with {0 1 text.slice.with {0 1 text.slice.with {0 1 text.slice.with {text.len}}}}}",
    );
    let mut trace = ResourceTrace::new(8).unwrap();
    let limits = RunLimits {
        max_stack_values: 3,
        max_heap_bytes: 193,
        ..Default::default()
    };
    assert_eq!(
        execute_with_resource_trace(&p, "main", vec![], &limits, &mut trace)
            .unwrap_err()
            .code,
        "R105"
    );
    assert_eq!(trace.releases(), &[193]);
    let limits = RunLimits {
        max_stack_values: 4,
        max_heap_bytes: 193,
        ..Default::default()
    };
    assert_eq!(
        execute(&p, "main", vec![], &limits).unwrap().values,
        vec![Value::I64(1)]
    );
}
#[test]
fn exact_old_record_heap_thresholds_are_preserved() {
    for (profile, source, minimum) in [
        (
            LanguageProfile::DataTypesExperiment0,
            "record R{v Buffer<i64>} fn main()->i64 effects[allocation trap]{1 buffer.new record.new R field.with R v in {buffer.len}}",
            648,
        ),
        (
            LanguageProfile::TextBytesExperiment0,
            "record R{v Text} fn main()->i64 effects[allocation trap]{\"x\" record.new R field.with R v in {text.len}}",
            833,
        ),
        (
            LanguageProfile::TextBytesExperiment0,
            "record R{v Text,b Buffer<i64>} fn main()->i64 effects[allocation trap]{\"x\" 1 buffer.new record.new R field.with R v in {text.len}}",
            905,
        ),
    ] {
        let p = khan::compile_with_profile(source, &Limits::default(), profile).unwrap();
        assert_eq!(
            execute(
                &p,
                "main",
                vec![],
                &RunLimits {
                    max_heap_bytes: minimum,
                    ..Default::default()
                }
            )
            .unwrap()
            .values,
            vec![Value::I64(1)]
        );
        assert_eq!(
            execute(
                &p,
                "main",
                vec![],
                &RunLimits {
                    max_heap_bytes: minimum - 1,
                    ..Default::default()
                }
            )
            .unwrap_err()
            .code,
            "R105"
        );
    }
}
#[test]
fn real_gpu_cli_rejects_explicit_new_language_profile_before_kernel_emission() {
    use std::process::Command;
    let root =
        std::env::temp_dir().join(format!("khan-private-views-gpu-cli-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let source = root.join("kernel.kh");
    std::fs::write(&source,"kernel k(in x Buffer<f32>,inout y Buffer<f32>){y gpu.index x gpu.index gpu.load gpu.store}").unwrap();
    let target = root.join("kernel.wgsl");
    let output = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args([
            "--target",
            "webgpu-wgsl",
            "--language-profile",
            "text-views-experiment-0",
            "-o",
        ])
        .arg(&target)
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("kernel targets use their separate checked profile")
    );
    assert!(!target.exists());
    std::fs::remove_dir_all(root).unwrap();
}
