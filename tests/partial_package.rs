use khan::{
    check::LanguageProfile,
    digest::sha256_hex,
    modules::ModuleLimits,
    package::{BuildIdentity, PackageLimits, PackageSnapshot, TargetProfile, resolve},
};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "partial-package-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        let w = Self(p);
        w.write("app/Khan.toml", MANIFEST);
        w.write("app/src/main.kh", SOURCE);
        w
    }
    fn write(&self, p: &str, s: &str) {
        let p = self.0.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, s).unwrap();
    }
    fn resolve(&self, t: TargetProfile) -> PackageSnapshot {
        self.resolve_with(t, &PackageLimits::default(), b"package compiler")
    }
    fn resolve_with(&self, t: TargetProfile, l: &PackageLimits, c: &[u8]) -> PackageSnapshot {
        resolve(
            &self.0,
            &self.0.join("app"),
            &BuildIdentity::new(&sha256_hex(c), t).unwrap(),
            l,
        )
        .unwrap()
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
const MANIFEST: &str = "schema_version = 4\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"main\"\npublish = false\nlanguage_profile = \"data-types-experiment-0\"\n[sources]\nmain = \"src/main.kh\"\n";
const SOURCE: &str = "module main; record Pair {left Buffer<i64>,right Buffer<i64>} pub fn answer()->i64 effects [allocation trap]{1 buffer.new 2 buffer.new record.new Pair let p p field.take Pair left buffer.drop p field.with Pair right in {buffer.len}} fn main() effects [allocation trap host-io]{answer println}";
fn limits() -> ModuleLimits {
    ModuleLimits {
        language_profile: LanguageProfile::DataTypesExperiment0,
        ..Default::default()
    }
}
#[test]
fn partial_storage_requires_derived_v5_contract_on_each_target() {
    let w = Workspace::new();
    for (t, abi) in [
        (TargetProfile::Reference, "reference-data-0"),
        (TargetProfile::NativeLlvm, "partial-records-native-0"),
        (TargetProfile::Wasm, "partial-records-wasm-0"),
        (TargetProfile::NativeMlir, "unsupported-partial-mlir-0"),
    ] {
        let mut s = w.resolve(t);
        let old = s.lock_bytes().to_vec();
        assert_eq!(s.compile(&limits()).unwrap_err().diagnostic.code, "P104");
        let checked = s.prepare_contract(&limits()).unwrap();
        let lock = std::str::from_utf8(s.lock_bytes()).unwrap();
        assert!(lock.starts_with("khan-lock-v5\n"), "{lock}");
        assert!(lock.contains("storage-contract\tpartial-records-v1\n"));
        assert!(lock.contains(&format!("artifact-abi\t{abi}\n")));
        assert!(lock.contains("partial-type-layout\t"));
        assert!(lock.contains("\t4\tdata-types-experiment-0\n"));
        assert_eq!(s.artifact_abi(), Some(abi));
        s.compile(&limits()).unwrap();
        assert_eq!(s.validate_lock_bytes(&old).unwrap_err().code, "P205");
        if t == TargetProfile::Wasm {
            let actual = khan::native::partial_wasm_layout_sha256(
                &khan::kir::lower(checked.program()).unwrap(),
            )
            .unwrap();
            assert!(lock.contains(&format!("partial-type-layout\t{actual}\n")));
        }
    }
}
#[test]
fn partial_contract_tampering_and_target_compiler_source_route_changes_reject() {
    let w = Workspace::new();
    let mut s = w.resolve(TargetProfile::Wasm);
    s.prepare_contract(&limits()).unwrap();
    let lock = String::from_utf8(s.lock_bytes().to_vec()).unwrap();
    let key = s.cache_key().to_owned();
    for changed in [
        lock.replace("khan-lock-v5", "khan-lock-v4"),
        lock.replace("partial-records-v1", "owning-records-v1"),
        lock.replace("partial-records-wasm-0", "copy-records-wasm-0"),
        lock.replace("partial-type-layout\t", "partial-type-layout\t0"),
        lock.replace("ground-types-v1", "ground-types-v0"),
        lock.replace("compiler\t", "compiler\t0"),
        lock.replace("wasm-scalar-resource-0", "native-llvm-experimental-0"),
    ] {
        assert_eq!(
            s.validate_lock_bytes(changed.as_bytes()).unwrap_err().code,
            "P205"
        );
    }
    for t in [
        TargetProfile::Reference,
        TargetProfile::NativeLlvm,
        TargetProfile::NativeMlir,
    ] {
        let mut changed = w.resolve(t);
        changed.prepare_contract(&limits()).unwrap();
        assert_ne!(changed.cache_key(), key);
        assert_eq!(
            changed
                .validate_lock_bytes(lock.as_bytes())
                .unwrap_err()
                .code,
            "P205"
        );
    }
    let mut changed = w.resolve_with(TargetProfile::Wasm, &Default::default(), b"other compiler");
    changed.prepare_contract(&limits()).unwrap();
    assert_ne!(changed.cache_key(), key);
    assert!(changed.validate_lock_bytes(lock.as_bytes()).is_err());
    for source in [
        SOURCE.replace("pub fn answer", "fn answer"),
        SOURCE.replace(
            "left Buffer<i64>,right Buffer<i64>",
            "right Buffer<i64>,left Buffer<i64>",
        ),
        SOURCE.replace("record Pair", "record Unused {marker i32} record Pair"),
        SOURCE.replace("2 buffer.new", "3 buffer.new"),
    ] {
        w.write("app/src/main.kh", &source);
        let mut changed = w.resolve(TargetProfile::Wasm);
        changed.prepare_contract(&limits()).unwrap();
        assert_ne!(changed.cache_key(), key);
        assert!(changed.validate_lock_bytes(lock.as_bytes()).is_err());
    }
    w.write("app/src/main.kh", SOURCE);
    w.write(
        "app/Khan.toml",
        &MANIFEST.replace(
            "main = \"src/main.kh\"",
            "main = \"src/main.kh\"\n[dependencies]\nextra = \"extra\"",
        ),
    );
    w.write(
        "extra/Khan.toml",
        &MANIFEST.replace("name = \"app\"", "name = \"extra\""),
    );
    w.write(
        "extra/src/main.kh",
        "module main; pub fn helper()->i64 effects []{7}",
    );
    let mut changed = w.resolve(TargetProfile::Wasm);
    changed.prepare_contract(&limits()).unwrap();
    assert_ne!(changed.cache_key(), key);
    assert!(changed.validate_lock_bytes(lock.as_bytes()).is_err());
}
#[test]
fn exact_limits_and_failed_render_leave_prepared_contract_unchanged() {
    let w = Workspace::new();
    let mut s = w.resolve(TargetProfile::NativeLlvm);
    s.prepare_contract(&limits()).unwrap();
    let old = s.lock_bytes().to_vec();
    let key = s.cache_key().to_owned();
    let mut tight = limits();
    tight.frontend.max_source_bytes = 1;
    assert!(s.prepare_contract(&tight).is_err());
    assert!(s.prepare_lock_contract(&tight).is_err());
    let mut tight = limits();
    tight.max_modules = 0;
    assert!(s.prepare_contract(&tight).is_err());
    assert!(s.prepare_lock_contract(&tight).is_err());
    let mut tight = limits();
    tight.generic_limits.max_instances = 0;
    assert!(s.prepare_contract(&tight).is_err());
    assert!(s.prepare_lock_contract(&tight).is_err());
    assert!(s.prepare_contract(&Default::default()).is_err());
    assert!(s.prepare_lock_contract(&Default::default()).is_err());
    assert_eq!(s.lock_bytes(), old);
    assert_eq!(s.cache_key(), key);
    s.compile(&limits()).unwrap();
    let baseline = w.resolve(TargetProfile::NativeLlvm);
    let budgets = PackageLimits {
        max_lock_bytes: baseline.lock_bytes().len(),
        ..Default::default()
    };
    let mut limited = w.resolve_with(TargetProfile::NativeLlvm, &budgets, b"package compiler");
    let old = limited.lock_bytes().to_vec();
    assert_eq!(
        limited
            .prepare_lock_contract(&limits())
            .unwrap_err()
            .diagnostic
            .code,
        "P200"
    );
    assert_eq!(limited.lock_bytes(), old);
    assert_eq!(
        limited.compile(&limits()).unwrap_err().diagnostic.code,
        "P104"
    );
}
#[test]
fn loaded_partial_lock_rechecks_inputs_and_failed_repreparation_is_atomic() {
    let w = Workspace::new();
    let mut s = w.resolve(TargetProfile::Wasm);
    s.prepare_contract(&limits()).unwrap();
    let lock = w.0.join("partial.lock");
    s.write_new(&lock, s.lock_bytes()).unwrap();
    s.load_lock(&lock).unwrap();
    let bytes = s.lock_bytes().to_vec();
    let mut tight = limits();
    tight.frontend.max_source_bytes = 1;
    assert!(s.prepare_contract(&tight).is_err());
    assert_eq!(s.lock_bytes(), bytes);
    s.compile(&limits()).unwrap();
    w.write(
        "app/src/main.kh",
        &SOURCE.replace("2 buffer.new", "3 buffer.new"),
    );
    assert!(s.verify_unchanged().is_err());
    assert!(s.write_new(&w.0.join("never.wasm"), b"no").is_err());
    assert!(!w.0.join("never.wasm").exists());
    s.compile(&limits()).unwrap();
}
#[test]
fn copy_whole_owner_text_and_uninstantiated_templates_do_not_acquire_partial_semantics() {
    let w = Workspace::new();
    for source in [
        "module main; record Point {x i64} fn main() effects []{}",
        "module main; record Owner {b Buffer<i64>} fn main() effects []{}",
        "module main; # field.take field.init field.replace\nrecord Box generic [T] where [T Copy] {b Buffer<i64>,value T} fn main() effects []{}",
    ] {
        w.write("app/src/main.kh", source);
        for t in [
            TargetProfile::Reference,
            TargetProfile::NativeLlvm,
            TargetProfile::Wasm,
            TargetProfile::NativeMlir,
        ] {
            let mut s = w.resolve(t);
            let old = s.lock_bytes().to_vec();
            s.prepare_contract(&limits()).unwrap();
            assert!(
                std::str::from_utf8(s.lock_bytes())
                    .unwrap()
                    .starts_with("khan-lock-v4\n")
            );
            assert!(
                !std::str::from_utf8(s.lock_bytes())
                    .unwrap()
                    .contains("partial-records")
            );
            if t != TargetProfile::Wasm || !source.contains("record Owner") {
                assert_eq!(s.lock_bytes(), old);
            }
        }
    }
}
#[test]
fn original_copy_and_whole_owning_v4_lock_bytes_are_exact_on_all_targets() {
    let w = Workspace::new();
    for (source, owning) in [
        (
            "module main; record Point {x i64} fn main() effects []{}",
            false,
        ),
        (
            "module main; record Owner {b Buffer<i64>} fn main() effects []{}",
            true,
        ),
    ] {
        w.write("app/src/main.kh", source);
        for (t, baseline) in [
            (TargetProfile::Reference, "reference-data-0"),
            (TargetProfile::NativeLlvm, "native-llvm-internal-records-0"),
            (TargetProfile::NativeMlir, "unsupported-data-mlir-0"),
            (TargetProfile::Wasm, "copy-records-wasm-0"),
        ] {
            let mut s = w.resolve(t);
            let checked = s.prepare_contract(&limits()).unwrap();
            let abi = if owning && t == TargetProfile::Wasm {
                "owning-records-wasm-0"
            } else {
                baseline
            };
            let mut expected = format!(
                "khan-lock-v4\nprofile\tprivate-local-package-0\ncompiler\t{}\ntarget\t{}\nroot\tapp\nlanguage-profile\tdata-types-experiment-0\ndata-module-contract\tdata-modules-1\ntype-contract\tground-types-v1\nartifact-abi\t{abi}\n",
                sha256_hex(b"package compiler"),
                t.name()
            );
            if owning && t == TargetProfile::Wasm {
                let context = checked.program().type_context();
                let mut hashes = (0..context.len())
                    .map(|i| {
                        context
                            .canonical_hash(&context.type_id(i).unwrap())
                            .unwrap()
                    })
                    .collect::<Vec<_>>();
                hashes.sort_unstable();
                let mut framed = b"khan-owning-package-type-graph\0v1\0".to_vec();
                framed.extend_from_slice(&(hashes.len() as u64).to_le_bytes());
                for h in hashes {
                    framed.extend_from_slice(&h);
                }
                expected.push_str(&format!(
                    "ownership-contract\towning-records-v1\nowning-type-graph\t{}\n",
                    sha256_hex(&framed)
                ));
            }
            expected.push_str(&format!("package\tapp\tapp\t0.1.0\t{}\t4\tdata-types-experiment-0\nsource\tapp\tmain\tsrc/main.kh\t{}\t{}\n",sha256_hex(MANIFEST.as_bytes()),source.len(),sha256_hex(source.as_bytes())));
            let key = sha256_hex(expected.as_bytes());
            expected.push_str(&format!("graph\t{key}\n"));
            assert_eq!(s.lock_bytes(), expected.as_bytes());
            assert_eq!(s.cache_key(), key);
        }
    }
}
#[test]
fn descriptor_failure_after_valid_semantic_check_cannot_fall_back_to_old_capture_lock() {
    let w = Workspace::new();
    let mut source = "module main; record D0 {value i64} ".to_owned();
    for i in 1..23 {
        source.push_str(&format!(
            "record D{i} {{left D{},right D{}}} ",
            i - 1,
            i - 1
        ));
    }
    // Valid unused Copy declarations exceed physical expansion, not source limits.
    source.push_str("record Owner {b Buffer<i64>} fn main() effects [allocation trap]{1 buffer.new record.new Owner field.take Owner b buffer.drop}");
    w.write("app/src/main.kh", &source);
    let mut s = w.resolve(TargetProfile::Wasm);
    let old = s.lock_bytes().to_vec();
    khan::modules::compile_package(s.root_source_id(), &s.module_sources(), &limits()).unwrap();
    let error = s.prepare_lock_contract(&limits()).unwrap_err();
    assert_eq!(error.diagnostic.code, "P104");
    assert!(
        error
            .diagnostic
            .message
            .contains("partial storage contract preparation")
    );
    assert_eq!(s.lock_bytes(), old);
    assert!(s.compile(&limits()).is_err());
}
#[test]
fn imported_partial_graph_and_generated_types_bind_captured_module_authority() {
    let w = Workspace::new();
    w.write(
        "app/Khan.toml",
        &format!("{MANIFEST}[dependencies]\ngeo = \"geo\"\n"),
    );
    w.write(
        "geo/Khan.toml",
        &MANIFEST.replace("name = \"app\"", "name = \"geo\""),
    );
    const GEO: &str = "module main; pub record Pair {pub left Buffer<i64>,pub right Buffer<i64>} pub fn make()->Pair effects [allocation trap]{1 buffer.new 2 buffer.new record.new Pair} pub record Box generic [T] where [T Copy] {pub value T} pub word box generic [T] where [T Copy] [T -- Box[T]] effects []{record.new Box[T]}";
    const APP: &str = "module main; use geo.main as g; pub fn answer()->i64 effects [allocation trap]{g.make let p p field.take g.Pair left buffer.drop p field.with g.Pair right in {buffer.len} generic.call g.box [i64] field.get g.Box[i64] value} fn main() effects [allocation trap host-io]{answer println}";
    w.write("geo/src/main.kh", GEO);
    w.write("app/src/main.kh", APP);
    let mut s = w.resolve(TargetProfile::Wasm);
    s.prepare_contract(&limits()).unwrap();
    let old = s.lock_bytes().to_vec();
    let key = s.cache_key().to_owned();
    let lock = w.0.join("imported.lock");
    s.write_new(&lock, &old).unwrap();
    s.load_lock(&lock).unwrap();
    for change in [
        GEO.replace("2 buffer.new", "3 buffer.new"),
        GEO.replace("pub right Buffer<i64>", "pub right Buffer<i64> "),
    ] {
        w.write("geo/src/main.kh", &change);
        let mut changed = w.resolve(TargetProfile::Wasm);
        changed.prepare_contract(&limits()).unwrap();
        assert_ne!(changed.cache_key(), key);
        assert_eq!(changed.validate_lock_bytes(&old).unwrap_err().code, "P205");
        assert!(s.load_lock(&lock).is_err());
    }
    w.write("geo/src/main.kh", GEO);
    w.write(
        "app/Khan.toml",
        &format!("{MANIFEST}[dependencies]\nrenamed = \"geo\"\n"),
    );
    w.write(
        "app/src/main.kh",
        &APP.replace("use geo.main", "use renamed.main"),
    );
    let mut changed = w.resolve(TargetProfile::Wasm);
    changed.prepare_contract(&limits()).unwrap();
    assert_ne!(changed.cache_key(), key);
    assert!(changed.validate_lock_bytes(&old).is_err());
}

#[test]
fn lock_preparation_respects_each_frontend_and_module_limit() {
    let w = Workspace::new();
    let mut snapshot = w.resolve(TargetProfile::Wasm);
    snapshot.prepare_contract(&limits()).unwrap();
    let original = snapshot.lock_bytes().to_vec();
    let key = snapshot.cache_key().to_owned();
    let mut cases = Vec::new();
    let mut tight = limits();
    tight.frontend.max_steps = 1;
    cases.push(tight);
    let mut tight = limits();
    tight.frontend.max_tokens = 1;
    cases.push(tight);
    let mut tight = limits();
    tight.frontend.max_functions = 1;
    cases.push(tight);
    let mut tight = limits();
    tight.frontend.max_locals = 0;
    cases.push(tight);
    let mut tight = limits();
    tight.frontend.max_depth = 0;
    cases.push(tight);
    let mut tight = limits();
    tight.max_total_source_bytes = 1;
    cases.push(tight);
    let mut tight = limits();
    tight.max_total_tokens = 1;
    cases.push(tight);
    for tight in cases {
        let failure = snapshot.prepare_contract(&tight).unwrap_err();
        let lock_failure = snapshot.prepare_lock_contract(&tight).unwrap_err();
        assert_eq!(failure.diagnostic.code, lock_failure.diagnostic.code);
        assert_eq!(snapshot.lock_bytes(), original);
        assert_eq!(snapshot.cache_key(), key);
    }
}
#[test]
fn descriptor_context_limit_errors_never_become_invalid_source_capture_locks() {
    let w = Workspace::new();
    let fields = (0..32000)
        .map(|i| format!("f{i} i64"))
        .collect::<Vec<_>>()
        .join(",");
    let source = format!(
        "module main; record Wide {{{fields}}} record Owner {{b Buffer<i64>}} fn main() effects [allocation trap]{{1 buffer.new record.new Owner field.take Owner b buffer.drop}}"
    );
    w.write("app/src/main.kh", &source);
    let mut s = w.resolve(TargetProfile::Wasm);
    let old = s.lock_bytes().to_vec();
    let checked_error = s.prepare_contract(&limits()).unwrap_err();
    assert_eq!(checked_error.diagnostic.code, "DT900");
    let lock_error = s.prepare_lock_contract(&limits()).unwrap_err();
    assert_eq!(lock_error.diagnostic.code, "DT900");
    assert_eq!(s.lock_bytes(), old);
}
