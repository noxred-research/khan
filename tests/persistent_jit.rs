#[path = "common/exec_fixture.rs"]
mod exec_fixture;
use khan::{
    CheckedProgram,
    check::LanguageProfile,
    compile, compile_with_profile,
    eval::Value,
    jit::{NativeGeneration, ScalarJit},
};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::path::PathBuf;

fn directory() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    std::env::temp_dir().join(format!(
        "khan-persistent-jit-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
}

#[test]
fn actual_native_object_is_reused_by_a_new_loader_without_ir_codegen() {
    let directory = directory();
    let program = compile("fn base(x i64)->i64{x 1 +} fn answer()->i64{41 base}").unwrap();
    {
        let jit = ScalarJit::load_pinned_local_llvm_with_cache(&directory).unwrap();
        let generation = jit.compile_generation(&program).unwrap();
        assert!(!generation.incremental_stats().object_cache_hit);
        assert!(generation.incremental_stats().object_cache_published);
        assert_eq!(
            generation
                .function("answer")
                .unwrap()
                .run(&[], &Default::default())
                .unwrap()
                .values,
            [Value::I64(42)]
        );
    }
    let jit = ScalarJit::load_pinned_local_llvm_with_cache(&directory).unwrap();
    let generation = jit.compile_generation(&program).unwrap();
    assert!(generation.incremental_stats().object_cache_hit);
    assert_eq!(generation.incremental_stats().compiled_functions, 0);
    assert_eq!(generation.incremental_stats().reused_functions, 2);
    assert_eq!(
        generation
            .function("answer")
            .unwrap()
            .run(&[], &Default::default())
            .unwrap()
            .values,
        [Value::I64(42)]
    );
    std::fs::remove_dir_all(directory).unwrap();
}

const SOURCE: &str = "fn base(x i64)->i64{x 1 +} fn answer()->i64{41 base}";

struct CacheDirectory(PathBuf);

impl CacheDirectory {
    fn new() -> Self {
        Self(directory())
    }

    fn loader(&self) -> ScalarJit {
        ScalarJit::load_pinned_local_llvm_with_cache(&self.0).unwrap()
    }

    fn entries(&self) -> Vec<PathBuf> {
        let mut entries: Vec<_> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        for entry in &entries {
            let name = entry.file_name().unwrap().to_str().unwrap();
            assert_eq!(name.len(), 68);
            assert!(name.ends_with(".orc"));
            assert!(name[..64].bytes().all(|byte| byte.is_ascii_hexdigit()));
        }
        entries
    }

    fn seed(&self) -> PathBuf {
        let jit = self.loader();
        let generation = jit.compile_generation(&compile(SOURCE).unwrap()).unwrap();
        assert!(generation.incremental_stats().object_cache_published);
        assert_eq!(run(&generation, "answer"), [Value::I64(42)]);
        assert!(jit.take_cache_diagnostics().is_empty());
        let entries = self.entries();
        assert_eq!(entries.len(), 1);
        entries[0].clone()
    }
}

impl Drop for CacheDirectory {
    fn drop(&mut self) {
        if self.0.exists() {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

fn run(generation: &NativeGeneration, name: &str) -> Vec<Value> {
    generation
        .function(name)
        .unwrap()
        .run(&[], &Default::default())
        .unwrap()
        .values
}

fn assert_rebuild(cache: &CacheDirectory) {
    let jit = cache.loader();
    let generation = jit.compile_generation(&compile(SOURCE).unwrap()).unwrap();
    let stats = generation.incremental_stats();
    assert!(!stats.object_cache_hit);
    assert!(
        !stats.object_cache_published,
        "rejected entries are immutable"
    );
    assert_eq!(stats.compiled_functions, 2);
    assert_eq!(stats.created_batches, 1);
    assert_eq!(jit.live_generations(), 1);
    assert_eq!(run(&generation, "answer"), [Value::I64(42)]);
    let diagnostics = jit.take_cache_diagnostics();
    assert!(
        !diagnostics.is_empty(),
        "cache rejection must be observable"
    );
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code == "J004")
    );
    assert!(jit.take_cache_diagnostics().is_empty(), "diagnostics drain");
    assert!(jit.take_cleanup_diagnostics().is_empty());
}

#[test]
fn records_are_private_owned_regular_files_without_staging_artifacts() {
    let cache = CacheDirectory::new();
    let entry = cache.seed();
    let directory = std::fs::metadata(&cache.0).unwrap();
    let metadata = std::fs::symlink_metadata(entry).unwrap();
    assert_eq!(directory.mode() & 0o7777, 0o700);
    assert_eq!(metadata.mode() & 0o7777, 0o600);
    assert_eq!(directory.uid(), unsafe { libc::geteuid() });
    assert_eq!(metadata.uid(), directory.uid());
    assert!(metadata.is_file());
    assert_eq!(metadata.nlink(), 1);
}

#[test]
fn relative_paths_and_symlinked_cache_directories_are_rejected() {
    assert!(ScalarJit::load_pinned_local_llvm_with_cache(Path::new("relative-cache")).is_err());
    let cache = CacheDirectory::new();
    cache.seed();
    let link = cache.0.with_extension("directory-link");
    std::os::unix::fs::symlink(&cache.0, &link).unwrap();
    let rejected = ScalarJit::load_pinned_local_llvm_with_cache(&link).is_err();
    std::fs::remove_file(link).unwrap();
    assert!(rejected);
}

#[test]
fn damaged_headers_keys_objects_and_permissions_rebuild_without_replacement() {
    for damage in [
        "truncate",
        "length",
        "version",
        "key_hash",
        "key",
        "object",
        "permissions",
    ] {
        let cache = CacheDirectory::new();
        let entry = cache.seed();
        let mut bytes = std::fs::read(&entry).unwrap();
        match damage {
            "truncate" => {
                bytes.pop();
            }
            "length" => bytes[24..32].copy_from_slice(&u64::MAX.to_le_bytes()),
            "version" => bytes[0] ^= 1,
            "key_hash" => bytes[32] ^= 1,
            "key" => bytes[96] ^= 1,
            "object" => *bytes.last_mut().unwrap() ^= 1,
            "permissions" => {
                std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o644)).unwrap()
            }
            _ => unreachable!(),
        }
        std::fs::write(&entry, &bytes).unwrap();
        assert_rebuild(&cache);
        assert_rebuild(&cache);
        assert_eq!(std::fs::read(&entry).unwrap(), bytes, "{damage}");
        assert_eq!(cache.entries(), [entry]);
    }
}

#[test]
fn symlinks_hardlinks_and_fifos_never_supply_executable_bytes() {
    for kind in ["symlink", "hardlink", "fifo"] {
        let cache = CacheDirectory::new();
        let entry = cache.seed();
        let target = cache.0.with_extension(format!("{kind}-target"));
        match kind {
            "symlink" => {
                std::fs::rename(&entry, &target).unwrap();
                std::os::unix::fs::symlink(&target, &entry).unwrap();
            }
            "hardlink" => std::fs::hard_link(&entry, &target).unwrap(),
            "fifo" => {
                std::fs::remove_file(&entry).unwrap();
                use std::os::unix::ffi::OsStrExt;
                let name = std::ffi::CString::new(entry.as_os_str().as_bytes()).unwrap();
                assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            }
            _ => unreachable!(),
        }
        assert_rebuild(&cache);
        let metadata = std::fs::symlink_metadata(&entry).unwrap();
        match kind {
            "symlink" => assert!(metadata.is_symlink()),
            "hardlink" => assert_eq!(metadata.nlink(), 2),
            "fifo" => assert!(!metadata.is_file()),
            _ => unreachable!(),
        }
        if target.exists() {
            std::fs::remove_file(target).unwrap();
        }
    }
}

#[test]
fn wrong_owner_is_rejected_when_local_credentials_allow_fixture_creation() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let cache = CacheDirectory::new();
    let entry = cache.seed();
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(entry.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::chown(name.as_ptr(), 65534, !0) }, 0);
    assert_rebuild(&cache);
    assert_eq!(std::fs::metadata(entry).unwrap().uid(), 65534);
}

#[test]
fn llvm_rejects_a_hash_valid_non_object_and_rebuilds_with_a_fresh_engine() {
    let cache = CacheDirectory::new();
    let entry = cache.seed();
    let mut bytes = std::fs::read(&entry).unwrap();
    let key_len = u64::from_le_bytes(bytes[16..24].try_into().unwrap()) as usize;
    let object = b"this is not an LLVM object";
    bytes.truncate(96 + key_len);
    bytes[24..32].copy_from_slice(&(object.len() as u64).to_le_bytes());
    bytes[64..96].copy_from_slice(&khan::digest::sha256_bytes(object));
    bytes.extend_from_slice(object);
    std::fs::write(&entry, &bytes).unwrap();
    assert_rebuild(&cache);
    assert_rebuild(&cache);
    assert_eq!(std::fs::read(entry).unwrap(), bytes);
}

#[test]
fn unsafe_directory_authority_is_rejected_and_live_permission_changes_rebuild() {
    let cache = CacheDirectory::new();
    cache.seed();
    let jit = cache.loader();
    std::fs::set_permissions(&cache.0, std::fs::Permissions::from_mode(0o755)).unwrap();
    let error = match ScalarJit::load_pinned_local_llvm_with_cache(&cache.0) {
        Ok(_) => panic!("accepted a public executable cache directory"),
        Err(error) => error,
    };
    assert_eq!(error.code, "J004");
    let generation = jit.compile_generation(&compile(SOURCE).unwrap()).unwrap();
    assert!(!generation.incremental_stats().object_cache_hit);
    assert!(!generation.incremental_stats().object_cache_published);
    assert_eq!(run(&generation, "answer"), [Value::I64(42)]);
    assert!(!jit.take_cache_diagnostics().is_empty());
    std::fs::set_permissions(&cache.0, std::fs::Permissions::from_mode(0o700)).unwrap();
}

fn publish(cache: &CacheDirectory, program: &CheckedProgram, expected: i64) {
    let jit = cache.loader();
    let generation = jit.compile_generation(program).unwrap();
    assert!(!generation.incremental_stats().object_cache_hit);
    assert!(generation.incremental_stats().object_cache_published);
    assert_eq!(run(&generation, "answer"), [Value::I64(expected)]);
    assert!(jit.take_cache_diagnostics().is_empty());
}

fn assert_persistent_hit(cache: &CacheDirectory, program: &CheckedProgram, expected: i64) {
    let jit = cache.loader();
    let generation = jit.compile_generation(program).unwrap();
    assert!(generation.incremental_stats().object_cache_hit);
    assert_eq!(generation.incremental_stats().compiled_functions, 0);
    assert_eq!(run(&generation, "answer"), [Value::I64(expected)]);
    assert!(jit.take_cache_diagnostics().is_empty());
}

#[test]
fn trailing_comment_changes_miss_even_with_identical_checked_ast() {
    let cache = CacheDirectory::new();
    let first = compile(&format!("{SOURCE} # aa")).unwrap();
    let second = compile(&format!("{SOURCE} # bb")).unwrap();
    assert_eq!(first.program(), second.program());
    publish(&cache, &first, 42);
    publish(&cache, &second, 42);
    assert_persistent_hit(&cache, &first, 42);
    assert_persistent_hit(&cache, &second, 42);
    assert_eq!(cache.entries().len(), 2);
}

#[test]
fn checked_profile_and_native_body_changes_have_distinct_records() {
    let cache = CacheDirectory::new();
    let source = "fn answer()->i64 effects []{42}";
    let row = compile_with_profile(
        source,
        &Default::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap();
    let generic = compile_with_profile(
        source,
        &Default::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap();
    let edited = compile_with_profile(
        &source.replace("42", "43"),
        &Default::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap();
    for (program, value) in [(&row, 42), (&generic, 42), (&edited, 43)] {
        publish(&cache, program, value);
        assert_persistent_hit(&cache, program, value);
    }
    assert_eq!(cache.entries().len(), 3);
}

#[test]
fn generic_template_source_and_inferred_word_changes_invalidate_objects() {
    let cache = CacheDirectory::new();
    let template = "word id generic[T] where[T Copy][T -- T] effects []{} fn answer()->i64 effects []{42 generic.call id[i64]}";
    let first = compile_with_profile(
        template,
        &Default::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap();
    let changed = compile_with_profile(
        &template.replace("effects []{}", "effects []{dup drop}"),
        &Default::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap();
    publish(&cache, &first, 42);
    publish(&cache, &changed, 42);
    assert_persistent_hit(&cache, &first, 42);
    assert_persistent_hit(&cache, &changed, 42);
    let inferred = "word add_one infer{1 +} fn answer()->i64 effects []{41 add_one}";
    let first = compile_with_profile(
        inferred,
        &Default::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap();
    let changed = compile_with_profile(
        &inferred.replace("{1 +}", "{2 +}"),
        &Default::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap();
    publish(&cache, &first, 42);
    publish(&cache, &changed, 43);
    assert_persistent_hit(&cache, &first, 42);
    assert_persistent_hit(&cache, &changed, 43);
    assert_eq!(cache.entries().len(), 4);
}

#[test]
fn partial_object_hit_relocates_to_fresh_equivalent_retained_callees() {
    let cache = CacheDirectory::new();
    let before = compile(SOURCE).unwrap();
    let after = compile(&SOURCE.replace("41 base", "40 base")).unwrap();
    let retained = {
        let jit = cache.loader();
        let old = jit.compile_generation(&before).unwrap();
        let new = jit.compile_generation(&after).unwrap();
        assert_eq!(new.incremental_stats().compiled_functions, 1);
        assert_eq!(new.incremental_stats().reused_functions, 1);
        assert!(new.incremental_stats().object_cache_published);
        (old, new)
    };
    let jit = cache.loader();
    let fresh_base = jit.compile_generation(&before).unwrap();
    assert!(fresh_base.incremental_stats().object_cache_hit);
    let partial = jit.compile_generation(&after).unwrap();
    assert!(partial.incremental_stats().object_cache_hit);
    assert_eq!(partial.incremental_stats().compiled_functions, 0);
    assert_eq!(partial.incremental_stats().reused_functions, 2);
    assert_eq!(jit.live_generations(), 2);
    assert_eq!(run(&retained.0, "answer"), [Value::I64(42)]);
    assert_eq!(run(&retained.1, "answer"), [Value::I64(41)]);
    drop(retained);
    drop(fresh_base);
    jit.clear_incremental_cache();
    drop(jit);
    assert_eq!(run(&partial, "answer"), [Value::I64(41)]);
}

#[test]
fn cached_resource_batches_relocate_helpers_and_preserve_invocation_cleanup() {
    let cache = CacheDirectory::new();
    let source =
        "fn length(in b Buffer<i64>)->i64{b buffer.len} fn answer()->i64{2 buffer.new length}";
    let before = compile(source).unwrap();
    let after = compile(&source.replace("2 buffer.new", "3 buffer.new")).unwrap();
    let retained = {
        let jit = cache.loader();
        let old = jit.compile_generation(&before).unwrap();
        let edited = jit.compile_generation(&after).unwrap();
        assert!(edited.incremental_stats().object_cache_published);
        (old, edited)
    };
    let jit = cache.loader();
    let old = jit.compile_generation(&before).unwrap();
    assert!(old.incremental_stats().object_cache_hit);
    let generation = jit.compile_generation(&after).unwrap();
    assert!(generation.incremental_stats().object_cache_hit);
    assert_eq!(generation.incremental_stats().compiled_functions, 0);
    assert_eq!(generation.incremental_stats().reused_functions, 2);
    assert!(generation.function("length").is_err());
    drop(retained);
    drop(old);
    drop(jit);
    let result = generation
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
fn cached_failure_reports_its_own_source_span_after_an_independent_edit() {
    let cache = CacheDirectory::new();
    let source = "fn answer()->i64{1 0 /}";
    let original = compile(source).unwrap();
    let shifted = compile(&format!("   {source}")).unwrap();
    for program in [&original, &shifted] {
        let jit = cache.loader();
        let generation = jit.compile_generation(program).unwrap();
        assert!(generation.incremental_stats().object_cache_published);
    }
    let jit = cache.loader();
    let first = jit.compile_generation(&original).unwrap();
    let second = jit.compile_generation(&shifted).unwrap();
    assert!(first.incremental_stats().object_cache_hit);
    assert!(second.incremental_stats().object_cache_hit);
    jit.clear_incremental_cache();
    drop(jit);
    let first = first
        .function("answer")
        .unwrap()
        .run(&[], &Default::default())
        .unwrap_err();
    let second = second
        .function("answer")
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
fn loaded_objects_obey_quota_atomicity_and_detached_handle_reset_lifetime() {
    let cache = CacheDirectory::new();
    cache.seed();
    let jit = cache.loader();
    let program = compile(SOURCE).unwrap();
    let generation = jit.compile_generation(&program).unwrap();
    assert!(generation.incremental_stats().object_cache_hit);
    let handle = generation.function("answer").unwrap();
    let detached: Vec<_> = (0..7)
        .map(|_| jit.compile(&program, "answer").unwrap())
        .collect();
    assert_eq!(jit.live_generations(), 8);
    let exact = jit.compile_generation(&program).unwrap();
    assert_eq!(exact.incremental_stats().created_batches, 0);
    assert!(
        jit.compile_generation(&compile(&SOURCE.replace("41 base", "40 base")).unwrap())
            .is_err()
    );
    assert_eq!(run(&generation, "answer"), [Value::I64(42)]);
    drop(detached);
    drop(generation);
    drop(exact);
    jit.clear_incremental_cache();
    assert_eq!(jit.live_generations(), 1);
    assert_eq!(
        handle.run(&[], &Default::default()).unwrap().values,
        [Value::I64(42)]
    );
    drop(handle);
    assert_eq!(jit.live_generations(), 0);
    let restored = jit.compile_generation(&program).unwrap();
    assert!(restored.incremental_stats().object_cache_hit);
    assert_eq!(run(&restored, "answer"), [Value::I64(42)]);
    assert!(jit.take_cleanup_diagnostics().is_empty());
}

#[test]
fn rejected_checked_candidate_preserves_loaded_current_code_and_cache_records() {
    let cache = CacheDirectory::new();
    cache.seed();
    let jit = cache.loader();
    let program = compile(SOURCE).unwrap();
    let original = jit.compile_generation(&program).unwrap();
    let entries = cache.entries();
    let foreign = compile(&format!("{SOURCE} extern c fn unused()->i64;")).unwrap();
    assert!(jit.compile_generation(&foreign).is_err());
    assert_eq!(jit.live_generations(), 1);
    assert_eq!(cache.entries(), entries);
    let exact = jit.compile_generation(&program).unwrap();
    assert_eq!(exact.incremental_stats().created_batches, 0);
    assert_eq!(run(&original, "answer"), [Value::I64(42)]);
    assert_eq!(run(&exact, "answer"), [Value::I64(42)]);
}

#[test]
fn actual_object_reuse_survives_separate_processes_with_fresh_loader_addresses() {
    let cache = CacheDirectory::new();
    for mode in ["publish", "reuse"] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "persistent_cache_child", "--ignored"])
            .env("KHAN_PRIVATE_CACHE_TEST_PATH", &cache.0)
            .env("KHAN_PRIVATE_CACHE_TEST_MODE", mode)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{mode}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(cache.entries().len(), 1);
}

#[test]
fn changed_running_compiler_image_misses_without_altering_existing_records() {
    let cache = CacheDirectory::new();
    let original_entry = cache.seed();
    let original_record = std::fs::read(&original_entry).unwrap();
    let executable_directory = CacheDirectory::new();
    std::fs::create_dir(&executable_directory.0).unwrap();
    std::fs::set_permissions(
        &executable_directory.0,
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    let executable = executable_directory.0.join("persistent-jit");
    // ELF ignores the appended byte, but the actual executable identity must change.
    let mut image = std::fs::read(std::env::current_exe().unwrap()).unwrap();
    image.push(0);
    exec_fixture::install_executable(&executable, &image, 0o700);
    for mode in ["different-build", "reuse"] {
        let output = std::process::Command::new(&executable)
            .args(["--exact", "persistent_cache_child", "--ignored"])
            .env("KHAN_PRIVATE_CACHE_TEST_PATH", &cache.0)
            .env("KHAN_PRIVATE_CACHE_TEST_MODE", mode)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{mode}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(cache.entries().len(), 2);
    assert_eq!(std::fs::read(original_entry).unwrap(), original_record);
    assert_persistent_hit(&cache, &compile(SOURCE).unwrap(), 42);
}

#[test]
#[ignore = "private helper invoked only by the cross-process cache test"]
fn persistent_cache_child() {
    let (Some(path), Some(mode)) = (
        std::env::var_os("KHAN_PRIVATE_CACHE_TEST_PATH"),
        std::env::var_os("KHAN_PRIVATE_CACHE_TEST_MODE"),
    ) else {
        return;
    };
    let path = Path::new(&path);
    assert!(path.is_absolute());
    assert!(
        path.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("khan-persistent-jit-")
    );
    let mode = mode.to_str().unwrap();
    assert!(matches!(mode, "publish" | "reuse" | "different-build"));
    let jit = ScalarJit::load_pinned_local_llvm_with_cache(path).unwrap();
    let generation = jit.compile_generation(&compile(SOURCE).unwrap()).unwrap();
    let stats = generation.incremental_stats();
    assert_eq!(stats.object_cache_hit, mode == "reuse");
    assert_eq!(stats.object_cache_published, mode != "reuse");
    assert_eq!(
        stats.compiled_functions,
        if mode == "reuse" { 0 } else { 2 }
    );
    assert_eq!(run(&generation, "answer"), [Value::I64(42)]);
    assert!(jit.take_cache_diagnostics().is_empty());
}
