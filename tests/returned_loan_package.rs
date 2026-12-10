use khan::{
    ast::ParameterMode,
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
        let path = std::env::temp_dir().join(format!(
            "khan-returned-package-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let w = Self(path);
        w.write("app/Khan.toml", &manifest("app", ""));
        w.write("app/src/main.kh", SOURCE);
        w
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn resolve(&self, target: TargetProfile) -> PackageSnapshot {
        resolve(
            &self.0,
            &self.0.join("app"),
            &BuildIdentity::new(&"a".repeat(64), target).unwrap(),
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
fn manifest(name: &str, deps: &str) -> String {
    format!(
        "schema_version = 6\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"main\"\npublish = false\nlanguage_profile = \"returned-loans-experiment-0\"\n[sources]\nmain = \"src/main.kh\"\n[dependencies]\n{deps}"
    )
}
const SOURCE: &str = "module main; fn loan(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b } pub fn answer()->i64 effects [] {42} fn main() effects [] {}";
fn limits() -> ModuleLimits {
    ModuleLimits {
        language_profile: LanguageProfile::ReturnedLoansExperiment0,
        ..Default::default()
    }
}
fn line(lock: &[u8], key: &str) -> String {
    String::from_utf8_lossy(lock)
        .lines()
        .find(|line| line.starts_with(key))
        .unwrap()
        .to_owned()
}

#[test]
fn v7_capture_requires_semantic_preparation_and_binds_every_target_abi() {
    let w = Workspace::new();
    let mut keys = std::collections::BTreeSet::new();
    for (target, abi) in [
        (TargetProfile::Reference, "reference-returned-loans-0"),
        (TargetProfile::NativeLlvm, "returned-loans-native-v2"),
        (TargetProfile::Wasm, "returned-loans-wasm-v2"),
        (TargetProfile::NativeMlir, "returned-loans-mlir-v2"),
    ] {
        let mut s = w.resolve(target);
        let capture = s.lock_bytes().to_vec();
        let capture_key = s.cache_key().to_owned();
        assert!(String::from_utf8_lossy(&capture).starts_with("khan-lock-v7\n"));
        assert!(String::from_utf8_lossy(&capture).contains("storage-contract\tcapture-only\n"));
        assert_eq!(s.artifact_abi(), None);
        assert_eq!(s.compile(&limits()).unwrap_err().diagnostic.code, "P104");
        let checked = s.prepare_contract(&limits()).unwrap();
        let symbol = checked
            .symbols()
            .iter()
            .find(|symbol| symbol.name == "loan")
            .unwrap();
        let signature = &checked.program().signatures()[&symbol.internal_name];
        let loan = signature.result_loans[0].as_ref().unwrap();
        assert_eq!(loan.input, 0);
        assert!(loan.path.is_empty());
        assert_eq!(loan.mode, ParameterMode::In);
        let digest = khan::returned_loan_identity::program_digest(
            &khan::kir::lower(checked.program()).unwrap(),
            PackageLimits::default().max_lock_bytes,
        )
        .unwrap();
        let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            line(s.lock_bytes(), "returned-relationships-sha256\t"),
            format!("returned-relationships-sha256\t{digest}")
        );
        let lock = String::from_utf8_lossy(s.lock_bytes());
        for required in [
            "language-profile\treturned-loans-experiment-0\n",
            "relationship-contract\tkhan-returned-loans-v2\n",
            "storage-contract\treturned-loans-records-v1\n",
            "returned-relationships-sha256\t",
            "storage-type-layout\t",
            "storage-kir-sha256\t",
            "storage-export-surface\t",
            "storage-limits\t",
            "returned-runtime:views-1024,view-work-8388608,path-parent-depth-256,handoff-cells-262144",
            "record-storage:roots-4096,snapshot-cache-16777216,geometry-1048576",
            "descriptor-rows-4096,descriptor-edges-65536,descriptor-depth-256",
            "ownership-work-8388608,call-ownership-work-1048576,shared-payload-heap-16777216",
            "native-execution:frame-bytes-8192,record-sync-scratch-4096,frames-256,instructions-1048576",
        ] {
            assert!(lock.contains(required), "missing {required}");
        }
        assert!(lock.contains(&format!("artifact-abi\t{abi}\n")));
        assert_eq!(s.artifact_abi(), Some(abi));
        assert_ne!(s.cache_key(), capture_key);
        assert_eq!(s.validate_lock_bytes(&capture).unwrap_err().code, "P205");
        s.compile(&limits()).unwrap();
        assert!(keys.insert(s.cache_key().to_owned()));
        for forged in [
            lock.replace("khan-lock-v7", "khan-lock-v6"),
            lock.replace("returned-loans-records-v1", "text-bytes-records-v2"),
            lock.replace(abi, "octets-native-0"),
            lock.replace("relationship-contract\tkhan-returned-loans-v2\n", ""),
            lock.replace("khan-returned-loans-v2", "khan-returned-loans-v1"),
            lock.replace("khan-returned-loans-v2", "khan-returned-loans-v99"),
            format!("{lock}relationship-contract\tkhan-returned-loans-v2\n"),
            lock[..lock.len() - 1].to_owned(),
        ] {
            assert_eq!(
                s.validate_lock_bytes(forged.as_bytes()).unwrap_err().code,
                "P205"
            );
        }
    }
}

#[test]
fn older_profiles_keep_old_contracts_and_cannot_reuse_returned_loan_cache() {
    let w = Workspace::new();
    w.write("app/src/main.kh", "module main; fn main() effects [] {}");
    let mut returned = w.resolve(TargetProfile::Wasm);
    returned.prepare_contract(&limits()).unwrap();
    let key = returned.cache_key().to_owned();
    let loan_lock = returned.lock_bytes().to_vec();
    w.write(
        "app/Khan.toml",
        &manifest("app", "")
            .replace("schema_version = 6", "schema_version = 5")
            .replace("returned-loans-experiment-0", "text-bytes-experiment-0"),
    );
    let mut old = w.resolve(TargetProfile::Wasm);
    old.prepare_contract(&ModuleLimits {
        language_profile: LanguageProfile::TextBytesExperiment0,
        ..Default::default()
    })
    .unwrap();
    assert!(String::from_utf8_lossy(old.lock_bytes()).starts_with("khan-lock-v6\n"));
    assert_eq!(old.artifact_abi(), Some("text-bytes-wasm-0"));
    assert_ne!(key, old.cache_key());
    assert_eq!(
        old.validate_lock_bytes(&loan_lock).unwrap_err().code,
        "P205"
    );
    assert_eq!(
        returned
            .validate_lock_bytes(old.lock_bytes())
            .unwrap_err()
            .code,
        "P205"
    );
    for bad in [
        manifest("app", "").replace("schema_version = 6", "schema_version = 5"),
        manifest("app", "").replace("returned-loans-experiment-0", "text-bytes-experiment-0"),
    ] {
        w.write("app/Khan.toml", &bad);
        assert_eq!(
            resolve(
                &w.0,
                &w.0.join("app"),
                &BuildIdentity::new(&"a".repeat(64), TargetProfile::Reference).unwrap(),
                &Default::default()
            )
            .unwrap_err()
            .code,
            "P201"
        );
    }
}

#[test]
fn reprepare_is_atomic_limits_cannot_drift_and_source_snapshot_remains_authority() {
    let w = Workspace::new();
    let mut s = w.resolve(TargetProfile::Reference);
    s.prepare_contract(&limits()).unwrap();
    let lock = s.lock_bytes().to_vec();
    let key = s.cache_key().to_owned();
    let mut changed = limits();
    changed.max_total_tokens -= 1;
    assert_eq!(s.compile(&changed).unwrap_err().diagnostic.code, "P104");
    assert_eq!(
        s.prepare_contract(&changed).unwrap_err().diagnostic.code,
        "P104"
    );
    assert_eq!(s.lock_bytes(), lock);
    assert_eq!(s.cache_key(), key);
    assert_eq!(
        s.compile(&ModuleLimits::default())
            .unwrap_err()
            .diagnostic
            .code,
        "P104"
    );
    w.write("app/src/main.kh", &SOURCE.replace("42", "43"));
    assert_eq!(s.verify_unchanged().unwrap_err().code, "P202");
    // Compilation uses captured bytes, never a replacement file or object claim.
    s.compile(&limits()).unwrap();
    let mut replacement = w.resolve(TargetProfile::Reference);
    replacement.prepare_contract(&limits()).unwrap();
    assert_ne!(replacement.cache_key(), key);
}

#[test]
fn imported_captured_source_preserves_normalized_contract_not_object_claims() {
    let w = Workspace::new();
    w.write("app/Khan.toml", &manifest("app", "dep = \"dep\"\n"));
    w.write("dep/Khan.toml", &manifest("dep", ""));
    w.write(
        "dep/src/main.kh",
        "module main; pub fn loan(in b Buffer<i64>) -> in b Buffer<i64> effects [] {b}",
    );
    w.write("app/src/main.kh", "module main; use dep.main as d; pub fn relay(in b Buffer<i64>) -> in b Buffer<i64> effects [] {b d.loan} fn main() effects [] {}");
    let mut s = w.resolve(TargetProfile::Reference);
    let checked = s.prepare_contract(&limits()).unwrap();
    for name in ["loan", "relay"] {
        let symbol = checked
            .symbols()
            .iter()
            .find(|symbol| symbol.name == name)
            .unwrap();
        let signature = &checked.program().signatures()[&symbol.internal_name];
        assert_eq!(signature.result_loans[0].as_ref().unwrap().input, 0);
        assert_eq!(
            signature.result_loans[0].as_ref().unwrap().mode,
            ParameterMode::In
        );
    }
    let relationships = line(s.lock_bytes(), "returned-relationships-sha256\t");
    w.write(
        "dep/src/main.kh",
        "module main; pub fn loan(in b Buffer<i64>) -> Buffer<i64> effects [] {b}",
    );
    let mut changed = w.resolve(TargetProfile::Reference);
    assert!(changed.prepare_contract(&limits()).is_err());
    assert_eq!(
        line(s.lock_bytes(), "returned-relationships-sha256\t"),
        relationships
    );
    assert_eq!(s.verify_unchanged().unwrap_err().code, "P202");
}
