use khan::{
    compile,
    eval::Value,
    jit::{NativeGeneration, ScalarJit},
};

fn answer(generation: &NativeGeneration, name: &str) -> Vec<Value> {
    generation
        .function(name)
        .unwrap()
        .run(&[], &Default::default())
        .unwrap()
        .values
}

#[test]
fn unchanged_checked_candidate_reuses_one_owned_native_batch() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let program = compile("fn answer()->i64{42} fn stable()->i64{17}").unwrap();
    let first = jit.compile_generation(&program).unwrap();
    let second = jit.compile_generation(&program).unwrap();
    assert_eq!(
        jit.live_generations(),
        1,
        "unchanged source creates no engine"
    );
    assert_eq!(
        first
            .function("answer")
            .unwrap()
            .run(&[], &Default::default())
            .unwrap()
            .values,
        [Value::I64(42)]
    );
    assert_eq!(
        second
            .function("stable")
            .unwrap()
            .run(&[], &Default::default())
            .unwrap()
            .values,
        [Value::I64(17)]
    );
}

#[test]
fn one_edited_caller_links_to_retained_body_without_recompiling_it() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let old = jit
        .compile_generation(
            &compile("fn base(x i64)->i64{x 1 +} fn answer()->i64{41 base} fn spare()->i64{17}")
                .unwrap(),
        )
        .unwrap();
    let new = jit
        .compile_generation(
            &compile("fn base(x i64)->i64{x 1 +} fn answer()->i64{40 base} fn spare()->i64{17}")
                .unwrap(),
        )
        .unwrap();
    assert_eq!(new.incremental_stats().compiled_functions, 1);
    assert_eq!(new.incremental_stats().reused_functions, 2);
    assert_eq!(new.incremental_stats().created_batches, 1);
    assert_eq!(answer(&old, "answer"), [Value::I64(42)]);
    assert_eq!(answer(&new, "answer"), [Value::I64(41)]);
    drop(old);
    assert_eq!(answer(&new, "answer"), [Value::I64(41)]);
    assert_eq!(jit.live_generations(), 2);
}

#[test]
fn changing_a_callee_rebuilds_all_transitive_callers() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let old = jit
        .compile_generation(
            &compile("fn base()->i64{1} fn mid()->i64{base} fn top()->i64{mid} fn spare()->i64{9}")
                .unwrap(),
        )
        .unwrap();
    let new = jit
        .compile_generation(
            &compile("fn base()->i64{2} fn mid()->i64{base} fn top()->i64{mid} fn spare()->i64{9}")
                .unwrap(),
        )
        .unwrap();
    assert_eq!(new.incremental_stats().compiled_functions, 3);
    assert_eq!(new.incremental_stats().reused_functions, 1);
    assert_eq!(answer(&old, "top"), [Value::I64(1)]);
    assert_eq!(answer(&new, "top"), [Value::I64(2)]);
}

#[test]
fn shifted_source_locations_recompile_and_report_owning_span() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let source = "fn divide()->i64{1 0 /}";
    let old = jit.compile_generation(&compile(source).unwrap()).unwrap();
    let new = jit
        .compile_generation(&compile(&format!("   {source}")).unwrap())
        .unwrap();
    assert_eq!(new.incremental_stats().compiled_functions, 1);
    let first = old
        .function("divide")
        .unwrap()
        .run(&[], &Default::default())
        .unwrap_err();
    let second = new
        .function("divide")
        .unwrap()
        .run(&[], &Default::default())
        .unwrap_err();
    assert_eq!(first.diagnostic.code, "R001");
    assert_eq!(second.diagnostic.code, "R001");
    assert_eq!(
        second.diagnostic.span.start,
        first.diagnostic.span.start + 3
    );
    assert_eq!(second.diagnostic.span.end, first.diagnostic.span.end + 3);
}

#[test]
fn unused_foreign_candidate_cannot_replace_a_good_cache() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let program = compile("fn answer()->i64{42}").unwrap();
    let old = jit.compile_generation(&program).unwrap();
    let bad = compile("fn answer()->i64{42} extern c fn unused()->i64;").unwrap();
    assert!(jit.compile_generation(&bad).is_err());
    assert_eq!(jit.live_generations(), 1);
    let hit = jit.compile_generation(&program).unwrap();
    assert_eq!(hit.incremental_stats().created_batches, 0);
    assert_eq!(answer(&old, "answer"), [Value::I64(42)]);
    assert_eq!(answer(&hit, "answer"), [Value::I64(42)]);
}

#[test]
fn exact_hits_work_at_quota_but_new_candidates_preserve_previous_code() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let program = compile("fn answer()->i64{42}").unwrap();
    let old = jit.compile_generation(&program).unwrap();
    let detached: Vec<_> = (0..7)
        .map(|_| jit.compile(&program, "answer").unwrap())
        .collect();
    assert_eq!(jit.live_generations(), 8);
    let hit = jit.compile_generation(&program).unwrap();
    assert_eq!(hit.incremental_stats().created_batches, 0);
    assert!(
        jit.compile_generation(&compile("fn answer()->i64{43}").unwrap())
            .is_err()
    );
    assert_eq!(answer(&old, "answer"), [Value::I64(42)]);
    assert_eq!(answer(&hit, "answer"), [Value::I64(42)]);
    drop(detached);
    let next = jit
        .compile_generation(&compile("fn answer()->i64{43}").unwrap())
        .unwrap();
    assert_eq!(answer(&next, "answer"), [Value::I64(43)]);
}

#[test]
fn independent_edits_compact_history_before_exhausting_engine_slots() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let mut values = [0; 9];
    let mut compacted = false;
    for revision in 0..25 {
        if revision > 0 {
            values[(revision - 1) % values.len()] ^= 1;
        }
        let source: String = values
            .iter()
            .enumerate()
            .map(|(i, value)| format!("fn f{i}()->i64{{{value}}} "))
            .collect();
        let generation = jit.compile_generation(&compile(&source).unwrap()).unwrap();
        compacted |= generation.incremental_stats().compacted;
        for (i, value) in values.iter().enumerate() {
            assert_eq!(answer(&generation, &format!("f{i}")), [Value::I64(*value)]);
        }
        assert!(jit.live_generations() <= 8);
    }
    assert!(
        compacted,
        "bounded history must perform an actual full rebuild"
    );
}

#[test]
fn maximum_cold_function_catalog_materializes_in_one_batch() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let source: String = (0..128)
        .map(|i| format!("fn item{i}()->i64{{{i}}} "))
        .collect();
    let generation = jit.compile_generation(&compile(&source).unwrap()).unwrap();
    assert_eq!(generation.incremental_stats().compiled_functions, 128);
    assert_eq!(generation.incremental_stats().created_batches, 1);
    assert_eq!(jit.live_generations(), 1);
    assert_eq!(answer(&generation, "item127"), [Value::I64(127)]);
}

#[test]
fn selected_buffer_caller_uses_old_resource_helper_and_cleans_current_invocation() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let old = jit.compile_generation(&compile("fn length(in b Buffer<i64>)->i64{b buffer.len} fn answer()->i64{2 buffer.new length}").unwrap()).unwrap();
    let new = jit.compile_generation(&compile("fn length(in b Buffer<i64>)->i64{b buffer.len} fn answer()->i64{3 buffer.new length}").unwrap()).unwrap();
    assert_eq!(new.incremental_stats().compiled_functions, 1);
    assert_eq!(new.incremental_stats().reused_functions, 1);
    assert!(new.function("length").is_err());
    drop(old);
    let result = new
        .function("answer")
        .unwrap()
        .run(&[], &Default::default())
        .unwrap();
    assert_eq!(result.values, [Value::I64(3)]);
    assert_eq!(result.live_buffer_handles, 0);
    assert_eq!(result.live_buffer_bytes, 0);
    assert_eq!(result.released_bytes, [24]);
}

#[test]
fn explicit_whole_generation_path_remains_independent() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let program = compile("fn answer()->i64{42}").unwrap();
    let first = jit.compile_generation_full(&program).unwrap();
    let second = jit.compile_generation_full(&program).unwrap();
    assert_eq!(jit.live_generations(), 2);
    assert_eq!(answer(&first, "answer"), [Value::I64(42)]);
    assert_eq!(answer(&second, "answer"), [Value::I64(42)]);
}

#[test]
fn recursive_component_rebuilds_as_one_batch_with_an_unchanged_other_entry() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let source =
        "fn a(n i64)->i64{n 0 == if{1}else{n 1 - b}} fn b(n i64)->i64{n a} fn spare()->i64{9}";
    let old = jit.compile_generation(&compile(source).unwrap()).unwrap();
    let new = jit
        .compile_generation(&compile(&source.replace("if{1}", "if{2}")).unwrap())
        .unwrap();
    assert_eq!(new.incremental_stats().compiled_functions, 2);
    assert_eq!(new.incremental_stats().reused_functions, 1);
    assert_eq!(
        old.function("b")
            .unwrap()
            .run(&[Value::I64(3)], &Default::default())
            .unwrap()
            .values,
        [Value::I64(1)]
    );
    assert_eq!(
        new.function("b")
            .unwrap()
            .run(&[Value::I64(3)], &Default::default())
            .unwrap()
            .values,
        [Value::I64(2)]
    );
}

#[test]
fn retained_internal_aggregate_abi_preserves_boolean_and_float_bits() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let source = "fn base()->(bool,i32,f32){true 7i32 -0.0f32} fn answer()->(bool,i32,f32){base}";
    let old = jit.compile_generation(&compile(source).unwrap()).unwrap();
    let new = jit
        .compile_generation(&compile(&format!("{source} ").replace("{base}", "{base }")).unwrap())
        .unwrap();
    assert_eq!(new.incremental_stats().compiled_functions, 1);
    assert_eq!(new.incremental_stats().reused_functions, 1);
    drop(old);
    let values = answer(&new, "answer");
    assert_eq!(&values[..2], [Value::Bool(true), Value::I32(7)]);
    assert!(matches!(values[2], Value::F32(x) if x.to_bits() == (-0.0f32).to_bits()));
}

#[test]
fn resource_only_batch_is_materialized_for_a_later_scalar_caller() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let source = "fn length(in b Buffer<i64>)->i64{b buffer.len}";
    let old = jit.compile_generation(&compile(source).unwrap()).unwrap();
    assert_eq!(old.incremental_stats().compiled_functions, 1);
    assert_eq!(jit.live_generations(), 1);
    assert!(old.function("length").is_err());
    let hit = jit.compile_generation(&compile(source).unwrap()).unwrap();
    assert_eq!(hit.incremental_stats().created_batches, 0);
    let new = jit
        .compile_generation(
            &compile(&format!("{source} fn answer()->i64{{2 buffer.new length}}")).unwrap(),
        )
        .unwrap();
    assert_eq!(new.incremental_stats().compiled_functions, 1);
    assert_eq!(new.incremental_stats().reused_functions, 1);
    drop(old);
    drop(hit);
    assert_eq!(answer(&new, "answer"), [Value::I64(2)]);
}

#[test]
fn deleted_functions_disappear_without_invalidating_a_stable_remaining_body() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let old = jit
        .compile_generation(&compile("fn answer()->i64{42} fn gone()->i64{7}").unwrap())
        .unwrap();
    let new = jit
        .compile_generation(&compile("fn answer()->i64{42}").unwrap())
        .unwrap();
    assert_eq!(new.incremental_stats().compiled_functions, 0);
    assert_eq!(new.incremental_stats().created_batches, 0);
    assert_eq!(new.incremental_stats().reused_functions, 1);
    assert!(new.function("gone").is_err());
    assert_eq!(answer(&old, "gone"), [Value::I64(7)]);
    assert_eq!(answer(&new, "answer"), [Value::I64(42)]);
}

#[test]
fn detached_repl_handle_keeps_original_source_identity_after_edit_and_reset() {
    use khan::{
        check::LanguageProfile,
        repl::{ExecutionBackend, Repl, ReplLimits},
    };
    let mut repl = Repl::with_backend(
        ReplLimits::default(),
        LanguageProfile::Legacy,
        ExecutionBackend::ExperimentalLlvmOrc,
    )
    .unwrap();
    let old_source = "# old source\n   fn bad()->i64{1 0 /}";
    repl.submit("old.kh", old_source).unwrap();
    let old = repl.native_handle("bad").unwrap();
    repl.submit("new.kh", "# new source\n fn bad()->i64{2 0 /}")
        .unwrap();
    let new = repl.native_handle("bad").unwrap();
    repl.reset().unwrap();
    let old_failure = old.run(&[], &Default::default()).unwrap_err();
    let new_failure = new.run(&[], &Default::default()).unwrap_err();
    assert_eq!(old_failure.source_id.as_deref(), Some("old.kh"));
    assert_eq!(new_failure.source_id.as_deref(), Some("new.kh"));
    assert_eq!(
        old_failure.diagnostic.span.start,
        old_source.rfind('/').unwrap()
    );
    assert_eq!(old_failure.diagnostic.code, "R001");
    assert_eq!(new_failure.diagnostic.code, "R001");
}
