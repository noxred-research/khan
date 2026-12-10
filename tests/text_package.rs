use khan::{
    check::LanguageProfile,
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
            "khan-text-package-{}-{}",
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
        resolve(
            &self.0,
            &self.0.join("app"),
            &BuildIdentity::new(&"a".repeat(64), t).unwrap(),
            &PackageLimits::default(),
        )
        .unwrap()
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
const MANIFEST: &str = "schema_version = 5\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"main\"\npublish = false\nlanguage_profile = \"text-bytes-experiment-0\"\n[sources]\nmain = \"src/main.kh\"\n";
const SOURCE: &str = "module main; record Unused {text Text,bytes Bytes} pub record R generic[T] where[T Copy]{text Text,value T} word make generic[T] where[T Copy][T -- R[T]] effects[allocation trap]{\"İ😀\" swap record.new R[T]} pub fn answer()->i64 effects[allocation trap]{42 generic.call make[i64] field.take R[i64] text text.len} fn hidden()->i64 effects[]{7} fn main() effects[allocation trap host-io]{answer println}";
fn limits() -> ModuleLimits {
    ModuleLimits {
        language_profile: LanguageProfile::TextBytesExperiment0,
        ..Default::default()
    }
}
#[test]
fn captured_text_graph_has_no_authority_until_exact_semantic_v6_preparation() {
    let w = Workspace::new();
    for (t, abi) in [
        (TargetProfile::Reference, "reference-text-bytes-0"),
        (TargetProfile::NativeLlvm, "octets-native-0"),
        (TargetProfile::Wasm, "text-bytes-wasm-0"),
    ] {
        let mut s = w.resolve(t);
        let capture = s.lock_bytes().to_vec();
        assert!(String::from_utf8_lossy(&capture).starts_with("khan-lock-v6\n"));
        assert!(String::from_utf8_lossy(&capture).contains("storage-contract\tcapture-only\n"));
        assert_eq!(s.artifact_abi(), None);
        assert_eq!(s.compile(&limits()).unwrap_err().diagnostic.code, "P104");
        let p = s.prepare_contract(&limits()).unwrap();
        let lock = String::from_utf8(s.lock_bytes().to_vec()).unwrap();
        assert!(lock.contains("storage-contract\ttext-bytes-records-v2\n"));
        assert!(lock.contains("storage-type-layout\t"));
        assert!(lock.contains("storage-kir-sha256\t"));
        assert!(lock.contains("storage-limits\t"));
        assert!(lock.contains(&format!("artifact-abi\t{abi}\n")));
        assert_eq!(s.artifact_abi(), Some(abi));
        let actual =
            khan::native::text_wasm_layout_sha256(&khan::kir::lower(p.program()).unwrap()).unwrap();
        assert!(lock.contains(&format!("storage-type-layout\t{actual}\n")));
        s.compile(&limits()).unwrap();
        assert_eq!(s.validate_lock_bytes(&capture).unwrap_err().code, "P205");
    }
}
#[test]
fn semantic_limits_profile_layout_and_snapshot_drift_fail_closed() {
    let w = Workspace::new();
    let mut s = w.resolve(TargetProfile::Wasm);
    s.prepare_contract(&limits()).unwrap();
    let old = s.lock_bytes().to_vec();
    let key = s.cache_key().to_owned();
    let mut l = limits();
    l.frontend.max_steps -= 1;
    assert_eq!(s.compile(&l).unwrap_err().diagnostic.code, "P104");
    let mut l = limits();
    l.generic_limits.max_instances -= 1;
    assert_eq!(s.compile(&l).unwrap_err().diagnostic.code, "P104");
    let mut l = limits();
    l.max_modules -= 1;
    assert_eq!(s.compile(&l).unwrap_err().diagnostic.code, "P104");
    let l = ModuleLimits {
        language_profile: LanguageProfile::DataTypesExperiment0,
        ..limits()
    };
    assert_eq!(s.compile(&l).unwrap_err().diagnostic.code, "P104");
    for forged in [
        String::from_utf8(old.clone())
            .unwrap()
            .replace("khan-lock-v6", "khan-lock-v5"),
        String::from_utf8(old.clone())
            .unwrap()
            .replace("text-bytes-records-v2", "partial-records-v1"),
    ] {
        assert_eq!(
            s.validate_lock_bytes(forged.as_bytes()).unwrap_err().code,
            "P205"
        );
    }
    assert_eq!(s.lock_bytes(), old);
    assert_eq!(s.cache_key(), key);
    w.write(
        "app/src/main.kh",
        &SOURCE.replace("42 generic.call", "43 generic.call"),
    );
    assert_eq!(s.verify_unchanged().unwrap_err().code, "P202");
}
#[test]
fn invalid_source_is_only_capture_authority_and_resource_failures_cannot_fallback() {
    let w = Workspace::new();
    w.write(
        "app/src/main.kh",
        "module main; fn main() effects[allocation trap]{\"\\u{D800}\" drop}",
    );
    let mut s = w.resolve(TargetProfile::Reference);
    let old = s.lock_bytes().to_vec();
    s.prepare_lock_contract(&limits()).unwrap();
    assert_eq!(s.lock_bytes(), old);
    assert_eq!(s.artifact_abi(), None);
    assert!(s.compile(&limits()).is_err());
    w.write("app/src/main.kh", SOURCE);
    let mut s = w.resolve(TargetProfile::Wasm);
    let capture = s.lock_bytes().to_vec();
    let mut l = limits();
    l.frontend.max_tokens = 1;
    assert!(s.prepare_lock_contract(&l).is_err());
    assert_eq!(s.lock_bytes(), capture);
    assert_eq!(s.artifact_abi(), None);
    let mut s = w.resolve(TargetProfile::NativeMlir);
    let capture = s.lock_bytes().to_vec();
    assert_eq!(
        s.prepare_contract(&limits()).unwrap_err().diagnostic.code,
        "P104"
    );
    assert_eq!(s.lock_bytes(), capture);
    assert_eq!(s.artifact_abi(), None);
}
#[test]
fn schema_and_profile_are_exact_and_empty_text_still_requires_v6() {
    let w = Workspace::new();
    w.write("app/src/main.kh", "module main; fn main() effects[]{}");
    let mut s = w.resolve(TargetProfile::Wasm);
    s.prepare_contract(&limits()).unwrap();
    assert_eq!(s.artifact_abi(), Some("text-bytes-wasm-0"));
    for manifest in [
        MANIFEST.replace("schema_version = 5", "schema_version = 4"),
        MANIFEST.replace("text-bytes-experiment-0", "data-types-experiment-0"),
    ] {
        w.write("app/Khan.toml", &manifest);
        assert!(
            resolve(
                &w.0,
                &w.0.join("app"),
                &BuildIdentity::new(&"a".repeat(64), TargetProfile::Reference).unwrap(),
                &Default::default()
            )
            .is_err()
        );
    }
}
#[test]
fn failed_reprepare_and_bounded_kir_hash_leave_previous_authority_unchanged() {
    let w = Workspace::new();
    let mut s = w.resolve(TargetProfile::Wasm);
    s.prepare_contract(&limits()).unwrap();
    let old = s.lock_bytes().to_vec();
    let key = s.cache_key().to_owned();
    let mut changed = limits();
    changed.max_total_tokens -= 1;
    assert_eq!(
        s.prepare_contract(&changed).unwrap_err().diagnostic.code,
        "P104"
    );
    assert_eq!(s.lock_bytes(), old);
    assert_eq!(s.cache_key(), key);
    let small = PackageLimits {
        max_lock_bytes: 1800,
        ..Default::default()
    };
    let mut s = resolve(
        &w.0,
        &w.0.join("app"),
        &BuildIdentity::new(&"a".repeat(64), TargetProfile::Wasm).unwrap(),
        &small,
    )
    .unwrap();
    let capture = s.lock_bytes().to_vec();
    let key = s.cache_key().to_owned();
    assert_eq!(
        s.prepare_contract(&limits()).unwrap_err().diagnostic.code,
        "P200"
    );
    assert_eq!(s.lock_bytes(), capture);
    assert_eq!(s.cache_key(), key);
    assert_eq!(s.artifact_abi(), None);
}
#[test]
fn target_compiler_package_limits_and_export_source_drift_change_exact_lock() {
    let w = Workspace::new();
    let mut s = w.resolve(TargetProfile::Wasm);
    s.prepare_contract(&limits()).unwrap();
    let old = s.lock_bytes().to_vec();
    for target in [TargetProfile::Reference, TargetProfile::NativeLlvm] {
        let mut other = w.resolve(target);
        other.prepare_contract(&limits()).unwrap();
        assert_eq!(other.validate_lock_bytes(&old).unwrap_err().code, "P205");
    }
    let mut p = PackageLimits::default();
    p.max_output_bytes -= 1;
    let mut other = resolve(
        &w.0,
        &w.0.join("app"),
        &BuildIdentity::new(&"a".repeat(64), TargetProfile::Wasm).unwrap(),
        &p,
    )
    .unwrap();
    other.prepare_contract(&limits()).unwrap();
    assert_eq!(other.validate_lock_bytes(&old).unwrap_err().code, "P205");
    let mut other = resolve(
        &w.0,
        &w.0.join("app"),
        &BuildIdentity::new(&"b".repeat(64), TargetProfile::Wasm).unwrap(),
        &Default::default(),
    )
    .unwrap();
    other.prepare_contract(&limits()).unwrap();
    assert_eq!(other.validate_lock_bytes(&old).unwrap_err().code, "P205");
    w.write(
        "app/src/main.kh",
        &SOURCE.replace("fn hidden", "pub fn hidden"),
    );
    let mut other = w.resolve(TargetProfile::Wasm);
    other.prepare_contract(&limits()).unwrap();
    assert_eq!(other.validate_lock_bytes(&old).unwrap_err().code, "P205");
}

#[test]
fn wrapped_ownership_work_failure_is_not_invalid_source_capture() {
    let w = Workspace::new();
    w.write("app/src/main.kh","module main; record R {b Buffer<i64>} fn main() effects [allocation trap] {1 buffer.new record.new R let r true if {r field.take R b buffer.drop 2 buffer.new r field.init R b} else {r field.take R b buffer.drop 3 buffer.new r field.init R b} r drop}");
    for steps in [315, 320, 350, 370] {
        let l = ModuleLimits {
            frontend: khan::Limits {
                max_steps: steps,
                ..Default::default()
            },
            ..limits()
        };
        let mut s = w.resolve(TargetProfile::Reference);
        let capture = s.lock_bytes().to_vec();
        let error = s.prepare_contract(&l).unwrap_err();
        assert_eq!(error.diagnostic.code, "E0300");
        assert!(error.diagnostic.message.starts_with("O300 in "));
        assert_eq!(s.prepare_lock_contract(&l).unwrap_err(), error);
        assert_eq!(s.lock_bytes(), capture);
        assert_eq!(s.artifact_abi(), None);
    }
}

#[test]
fn ordinary_invalid_ownership_in_budget_named_function_remains_capture_only() {
    let w = Workspace::new();
    w.write("app/src/main.kh","module main; fn O300() effects[allocation trap]{1 buffer.new let b b buffer.drop b buffer.len drop} fn main() effects[]{}");
    let mut s = w.resolve(TargetProfile::Reference);
    let capture = s.lock_bytes().to_vec();
    let failure = s.prepare_contract(&limits()).unwrap_err();
    assert_eq!(failure.diagnostic.code, "E0300");
    assert!(failure.diagnostic.message.starts_with("O100 in "));
    assert!(failure.diagnostic.message.contains("O300"));
    s.prepare_lock_contract(&limits()).unwrap();
    assert_eq!(s.lock_bytes(), capture);
    assert_eq!(s.artifact_abi(), None);
}
