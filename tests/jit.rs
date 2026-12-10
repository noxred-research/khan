//! Actual local ORC calls through the narrow, checked-source leaf experiment.
use khan::{compile, jit::LeafJit};

#[test]
fn actual_checked_source_executes_in_orc() {
    let jit = LeafJit::load_pinned_local_llvm().unwrap();
    let checked = compile("fn answer()->i64 {40 2 +}").unwrap();
    let mut answer = jit.compile_pure_i64_leaf(&checked, "answer").unwrap();
    assert_eq!(answer.call().unwrap(), 42);
    answer.close().unwrap();
    assert!(answer.call().is_err());
    assert_eq!(jit.live_generations(), 0);
    assert!(jit.take_cleanup_diagnostics().is_empty());
}

#[test]
fn all_package_origins_including_legacy_root_are_rejected() {
    use khan::check::LanguageProfile;
    use khan::modules::{ModuleLimits, ModuleSource, compile_package};
    for profile in [
        LanguageProfile::Legacy,
        LanguageProfile::RowEffectsExperiment0,
        LanguageProfile::AnnotatedGenericsExperiment0,
    ] {
        let effects = if profile.is_experimental() {
            " effects []"
        } else {
            ""
        };
        let sources = [ModuleSource {
            id: "root".into(),
            name: "root".into(),
            text: format!("module root; fn hidden()->i64{effects}{{42}} fn main(){effects}{{}}"),
            imports: Default::default(),
        }];
        let limits = ModuleLimits {
            language_profile: profile,
            ..Default::default()
        };
        let package = compile_package("root", &sources, &limits).unwrap();
        let internal = &package
            .symbols()
            .iter()
            .find(|s| s.name == "hidden")
            .unwrap()
            .internal_name;
        let jit = LeafJit::load_pinned_local_llvm().unwrap();
        let diagnostic = match jit.compile_pure_i64_leaf(package.program(), internal) {
            Ok(_) => panic!("{profile:?} admitted private source entry"),
            Err(error) => error,
        };
        assert_eq!(diagnostic.code, "J001");
        assert!(diagnostic.message.contains("requires standalone source"));
        assert_eq!(jit.live_generations(), 0);
    }
    let sources = [ModuleSource {
        id: "root".into(),
        name: "root".into(),
        text: "fn answer()->i64{42} fn main(){}".into(),
        imports: Default::default(),
    }];
    let package = compile_package(
        "root",
        &sources,
        &ModuleLimits {
            allow_legacy_root: true,
            ..Default::default()
        },
    )
    .unwrap();
    let jit = LeafJit::load_pinned_local_llvm().unwrap();
    let diagnostic = match jit.compile_pure_i64_leaf(package.program(), "answer") {
        Ok(_) => panic!("admitted legacy package origin"),
        Err(error) => error,
    };
    assert!(diagnostic.message.contains("requires standalone source"));
    assert_eq!(jit.live_generations(), 0);
}

#[test]
fn retained_old_and_new_generations_have_independent_native_meanings() {
    let jit = LeafJit::load_pinned_local_llvm().unwrap();
    let mut old = jit
        .compile_pure_i64_leaf(&compile("fn value()->i64{40 2 +}").unwrap(), "value")
        .unwrap();
    let retained = old.clone();
    let mut new = jit
        .compile_pure_i64_leaf(&compile("fn value()->i64{9 2 -}").unwrap(), "value")
        .unwrap();
    assert_eq!(old.call().unwrap(), 42);
    assert_eq!(new.call().unwrap(), 7);
    assert!(old.close().unwrap_err().message.contains("retained"));
    assert_eq!(retained.call().unwrap(), 42);
    drop(retained);
    old.close().unwrap();
    assert_eq!(new.call().unwrap(), 7);
    new.close().unwrap();
    assert_eq!(jit.live_generations(), 0);
    assert!(jit.take_cleanup_diagnostics().is_empty());
}

#[test]
fn leaf_keeps_library_and_code_alive_after_loader_is_dropped() {
    let leaf = {
        let jit = LeafJit::load_pinned_local_llvm().unwrap();
        jit.compile_pure_i64_leaf(&compile("fn answer()->i64{42}").unwrap(), "answer")
            .unwrap()
    };
    assert_eq!(leaf.call().unwrap(), 42);
    let retained = leaf.clone();
    drop(leaf);
    assert_eq!(retained.call().unwrap(), 42);
}

#[test]
fn all_unsupported_source_and_kir_operations_are_denied_before_execution() {
    let jit = LeafJit::load_pinned_local_llvm().unwrap();
    for body in [
        "40 2 /",
        "40 2 %",
        "1 2 <<",
        "1 2 >>",
        "1 i32.cast i64.cast",
        "1 println 42",
        "1 buffer.new buffer.drop 42",
        "0 while{true}{}",
        "true if{42}else{7}",
        "other",
    ] {
        let source = format!("fn other()->i64{{42}} fn answer()->i64{{{body}}}");
        let checked = compile(&source).unwrap_or_else(|e| panic!("{source}: {e}"));
        let diagnostic = match jit.compile_pure_i64_leaf(&checked, "answer") {
            Ok(_) => panic!("admitted {source}"),
            Err(error) => error,
        };
        assert_eq!(diagnostic.code, "J001");
        assert_eq!(jit.live_generations(), 0);
    }
    let trapped = khan::compile_with_profile(
        "fn answer()->i64 effects [trap]{trap}",
        &Default::default(),
        khan::check::LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap();
    assert!(jit.compile_pure_i64_leaf(&trapped, "answer").is_err());
    let checked = compile("fn answer()->i64{42} fn unused(){1 0 / drop}").unwrap();
    assert!(jit.compile_pure_i64_leaf(&checked, "answer").is_err());
    assert_eq!(jit.live_generations(), 0);
}

#[test]
fn wrapping_i64_and_finite_stack_words_match_scalar_contract() {
    let jit = LeafJit::load_pinned_local_llvm().unwrap();
    for (body, expected) in [
        ("9223372036854775807 1 +", i64::MIN),
        ("-9223372036854775808 neg", i64::MIN),
        ("40 2 * 38 -", 42),
        ("6 3 & 40 |", 42),
        ("42 dup 0 ^ swap drop", 42),
    ] {
        let checked = compile(&format!("fn answer()->i64{{{body}}}")).unwrap();
        let mut leaf = jit.compile_pure_i64_leaf(&checked, "answer").unwrap();
        assert_eq!(leaf.call().unwrap(), expected, "{body}");
        leaf.close().unwrap();
    }
}

#[test]
fn retained_engine_quota_is_charged_until_last_handle_and_failed_edits_preserve_old() {
    let jit = LeafJit::load_pinned_local_llvm().unwrap();
    let checked = compile("fn answer()->i64{42}").unwrap();
    let mut leaves = (0..8)
        .map(|_| jit.compile_pure_i64_leaf(&checked, "answer").unwrap())
        .collect::<Vec<_>>();
    let held = leaves[0].clone();
    assert_eq!(jit.live_generations(), 8);
    assert!(jit.compile_pure_i64_leaf(&checked, "answer").is_err());
    assert_eq!(held.call().unwrap(), 42);
    drop(leaves.remove(0));
    assert_eq!(jit.live_generations(), 8);
    drop(held);
    assert_eq!(jit.live_generations(), 7);
    let next = jit.compile_pure_i64_leaf(&checked, "answer").unwrap();
    assert_eq!(next.call().unwrap(), 42);
    let invalid = compile("fn answer()->i64{1 0 /}").unwrap();
    assert!(jit.compile_pure_i64_leaf(&invalid, "answer").is_err());
    for leaf in &leaves {
        assert_eq!(leaf.call().unwrap(), 42);
    }
    drop(next);
    drop(leaves);
    assert_eq!(jit.live_generations(), 0);
}

#[test]
fn standalone_compiler_prefix_lookalikes_are_actual_user_entries() {
    let jit = LeafJit::load_pinned_local_llvm().unwrap();
    for name in ["__km_0_0_hidden", "__kg_instance_0_0_0"] {
        let checked = compile(&format!("fn {name}()->i64{{42}}")).unwrap();
        let mut leaf = jit.compile_pure_i64_leaf(&checked, name).unwrap();
        assert_eq!(leaf.call().unwrap(), 42);
        leaf.close().unwrap();
    }
}

#[test]
fn exact_entry_signature_and_allocation_allowances_fail_closed() {
    let jit = LeafJit::load_pinned_local_llvm().unwrap();
    for source in [
        "fn answer(x i64)->i64{x}",
        "fn answer()->i32{42i32}",
        "fn answer()->(i64,i64){40 2}",
        "fn answer(){42 drop}",
    ] {
        assert!(
            jit.compile_pure_i64_leaf(&compile(source).unwrap(), "answer")
                .is_err()
        );
    }
    let checked = compile("fn answer()->i64{42}").unwrap();
    assert!(jit.compile_pure_i64_leaf(&checked, "missing").is_err());
    assert!(
        jit.compile_pure_i64_leaf(&checked, &"a".repeat(129))
            .is_err()
    );
    let source = format!(
        "fn answer()->i64{{42}} {}",
        (0..32)
            .map(|i| format!("fn f{i}()->i64{{1}} "))
            .collect::<String>()
    );
    assert!(
        jit.compile_pure_i64_leaf(&compile(&source).unwrap(), "answer")
            .is_err()
    );
    let source = format!("fn answer()->i64{{{}42}}", "1 drop ".repeat(1025));
    assert!(
        jit.compile_pure_i64_leaf(&compile(&source).unwrap(), "answer")
            .is_err()
    );
    assert_eq!(jit.live_generations(), 0);
}

#[test]
fn all_standalone_profiles_share_actual_native_leaf_boundary() {
    use khan::check::LanguageProfile;
    let jit = LeafJit::load_pinned_local_llvm().unwrap();
    for profile in [
        LanguageProfile::Legacy,
        LanguageProfile::RowEffectsExperiment0,
        LanguageProfile::AnnotatedGenericsExperiment0,
    ] {
        let effects = if profile.is_experimental() {
            " effects []"
        } else {
            ""
        };
        let checked = khan::compile_with_profile(
            &format!("fn answer()->i64{effects}{{40 2 +}}"),
            &Default::default(),
            profile,
        )
        .unwrap();
        let mut leaf = jit.compile_pure_i64_leaf(&checked, "answer").unwrap();
        assert_eq!(leaf.call().unwrap(), 42);
        leaf.close().unwrap();
    }
}

#[test]
fn raw_templates_specializations_and_foreign_declarations_are_rejected() {
    let jit = LeafJit::load_pinned_local_llvm().unwrap();
    let checked = khan::compile_with_profile("word id generic [T] where [T Copy] [T -- T] effects []{} fn answer()->i64 effects []{42 generic.call id [i64]}", &Default::default(), khan::check::LanguageProfile::AnnotatedGenericsExperiment0).unwrap();
    let generated = checked.generics().unwrap().instances()[0].symbol();
    for entry in ["id", generated, "answer"] {
        assert!(jit.compile_pure_i64_leaf(&checked, entry).is_err());
    }
    for source in [
        "extern c fn foreign_value()->i64; fn answer()->i64{42}",
        "extern c fn foreign_value()->i64; fn answer()->i64{unsafe.call foreign_value}",
    ] {
        assert!(
            jit.compile_pure_i64_leaf(&compile(source).unwrap(), "answer")
                .is_err()
        );
    }
    assert_eq!(jit.live_generations(), 0);
}

#[test]
fn independent_thread_bound_loaders_use_one_initialized_llvm_library() {
    let threads = (0..4)
        .map(|i| {
            std::thread::spawn(move || {
                let jit = LeafJit::load_pinned_local_llvm().unwrap();
                let checked = compile(&format!("fn answer()->i64{{{i} 42 +}}")).unwrap();
                let mut leaf = jit.compile_pure_i64_leaf(&checked, "answer").unwrap();
                assert_eq!(leaf.call().unwrap(), 42 + i);
                leaf.close().unwrap();
                assert_eq!(jit.live_generations(), 0);
            })
        })
        .collect::<Vec<_>>();
    for thread in threads {
        thread.join().unwrap();
    }
}
