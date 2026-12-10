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
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "khan-owning-package-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
    fn write(&self, p: &str, s: &str) {
        let p = self.0.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, s).unwrap();
    }
    fn graph(&self) {
        self.write(
            "app/Khan.toml",
            &manifest(
                "app",
                4,
                Some("data-types-experiment-0"),
                "main",
                "geo = \"libs/geo\"",
            ),
        );
        self.write("app/src/main.kh", APP);
        self.write(
            "libs/geo/Khan.toml",
            &manifest("geo", 4, Some("data-types-experiment-0"), "geometry", ""),
        );
        self.write("libs/geo/src/geometry.kh", GEO);
    }
    fn resolve(&self, target: TargetProfile) -> Result<PackageSnapshot, khan::Diagnostic> {
        resolve(
            &self.0,
            &self.0.join("app"),
            &BuildIdentity::new(&sha256_hex(b"record compiler"), target).unwrap(),
            &PackageLimits::default(),
        )
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn manifest(name: &str, version: usize, profile: Option<&str>, entry: &str, deps: &str) -> String {
    let profile = profile
        .map(|p| format!("language_profile = \"{p}\"\n"))
        .unwrap_or_default();
    format!(
        "schema_version = {version}\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"{entry}\"\npublish = false\n{profile}[sources]\n{entry} = \"src/{entry}.kh\"\n[dependencies]\n{deps}\n"
    )
}
const GEO: &str = "module geometry; pub record Point { pub x i64, y i64 } pub fn point()->Point effects []{2 3 record.new Point} pub fn sum(p Point)->i64 effects []{p field.get Point x p field.get Point y +} pub word identity generic [T] where [T Copy] [T -- T] effects [] {}";
const APP: &str = "module main; use geo.geometry as g; pub fn answer()->i64 effects []{g.point generic.call g.identity [g.Point] g.sum} fn main() effects [trap host-io]{g.point field.get g.Point x println answer println}";
fn limits() -> ModuleLimits {
    ModuleLimits {
        language_profile: LanguageProfile::DataTypesExperiment0,
        ..Default::default()
    }
}
#[test]
fn owning_contract_preparation_binds_unused_and_generated_types_and_tampering() {
    let w = Workspace::new();
    w.graph();
    for source in [
        "module main; record Owner {b Buffer<i64>} fn main() effects []{}",
        "module main; record Box generic [T] where [T Copy] {b Buffer<i64>,value T} word make generic [T] where [T Copy] [T -- Box[T]] effects [allocation trap] {1 buffer.new swap record.new Box[T]} fn main() effects [allocation trap] {1 generic.call make [i64] drop}",
    ] {
        w.write("app/src/main.kh", source);
        let mut snapshot = w.resolve(TargetProfile::Wasm).unwrap();
        let old = snapshot.lock_bytes().to_vec();
        assert_eq!(
            snapshot.compile(&limits()).unwrap_err().diagnostic.code,
            "P104"
        );
        snapshot.prepare_contract(&limits()).unwrap();
        assert_eq!(snapshot.validate_lock_bytes(&old).unwrap_err().code, "P205");
        let lock = String::from_utf8(snapshot.lock_bytes().to_vec()).unwrap();
        assert!(lock.contains("artifact-abi\towning-records-wasm-0\n"));
        assert!(lock.contains("ownership-contract\towning-records-v1\n"));
        assert!(lock.contains("owning-type-graph\t"));
        snapshot.compile(&limits()).unwrap();
        for changed in [
            lock.replace("owning-records-wasm-0", "copy-records-wasm-0"),
            lock.replace("owning-records-v1", "owning-records-v0"),
            lock.replace("ground-types-v1", "ground-types-v0"),
        ] {
            assert_eq!(
                snapshot
                    .validate_lock_bytes(changed.as_bytes())
                    .unwrap_err()
                    .code,
                "P205"
            );
        }
    }
}
#[test]
fn semantic_preparation_preserves_copy_lock_bytes_and_supplied_limits() {
    let w = Workspace::new();
    w.graph();
    let mut snapshot = w.resolve(TargetProfile::Wasm).unwrap();
    let old = snapshot.lock_bytes().to_vec();
    let key = snapshot.cache_key().to_owned();
    snapshot.prepare_contract(&limits()).unwrap();
    assert_eq!(snapshot.lock_bytes(), old);
    assert_eq!(snapshot.cache_key(), key);
    let mut tight = limits();
    tight.frontend.max_source_bytes = 1;
    assert!(snapshot.prepare_contract(&tight).is_err());
    assert_eq!(snapshot.lock_bytes(), old);
    assert_eq!(
        snapshot
            .prepare_contract(&ModuleLimits::default())
            .unwrap_err()
            .diagnostic
            .code,
        "P104"
    );
    assert_eq!(snapshot.lock_bytes(), old);
}
#[test]
fn resolver_retains_invalid_source_capture_and_failed_preparation_is_atomic() {
    let w = Workspace::new();
    w.graph();
    w.write("app/src/main.kh", "module main; fn main( broken");
    let mut snapshot = w.resolve(TargetProfile::Wasm).unwrap();
    let old = snapshot.lock_bytes().to_vec();
    assert!(snapshot.prepare_contract(&limits()).is_err());
    assert_eq!(snapshot.lock_bytes(), old);
}
#[test]
fn changed_captured_inputs_remain_anchored_after_contract_preparation() {
    let w = Workspace::new();
    w.graph();
    w.write(
        "app/src/main.kh",
        "module main; record Owner {b Buffer<i64>} fn main() effects []{}",
    );
    let mut snapshot = w.resolve(TargetProfile::Wasm).unwrap();
    snapshot.prepare_contract(&limits()).unwrap();
    let lock = w.0.join("owning.lock");
    snapshot.write_new(&lock, snapshot.lock_bytes()).unwrap();
    w.write(
        "app/src/main.kh",
        "module main; record Owner {b Buffer<i64>} fn main() effects []{trap}",
    );
    assert!(snapshot.load_lock(&lock).is_err());
    // In-memory compile is intentionally independent of ambient file reads;
    // materialization and lock loading retain the existing anchored checks.
    snapshot.compile(&limits()).unwrap();
    assert!(snapshot.write_new(&w.0.join("artifact"), b"no").is_err());
}

#[test]
fn prepared_owning_contract_survives_failed_repreparation_after_lock_loading() {
    let w = Workspace::new();
    w.graph();
    w.write("app/src/main.kh", "module main; record Box generic [T] where [T Copy] {b Buffer<i64>,value T} word make generic [T] where [T Copy] [T -- Box[T]] effects [allocation trap] {1 buffer.new swap record.new Box[T]} fn main() effects [allocation trap] {1 generic.call make [i64] drop}");
    let mut snapshot = w.resolve(TargetProfile::Wasm).unwrap();
    snapshot.prepare_contract(&limits()).unwrap();
    let lock = w.0.join("loaded.lock");
    snapshot.write_new(&lock, snapshot.lock_bytes()).unwrap();
    snapshot.load_lock(&lock).unwrap();
    let bytes = snapshot.lock_bytes().to_vec();
    let key = snapshot.cache_key().to_owned();
    let mut tight = limits();
    tight.generic_limits.max_instances = 0;
    assert!(snapshot.prepare_contract(&tight).is_err());
    assert_eq!(snapshot.lock_bytes(), bytes);
    assert_eq!(snapshot.cache_key(), key);
    assert_eq!(snapshot.artifact_abi(), Some("owning-records-wasm-0"));
    snapshot.compile(&limits()).unwrap();
    snapshot.verify_unchanged().unwrap();
}

#[test]
fn valid_owning_contract_render_budget_never_downgrades_to_copy() {
    let w = Workspace::new();
    w.graph();
    w.write(
        "app/src/main.kh",
        "module main; record Owner {b Buffer<i64>} fn main() effects []{}",
    );
    let baseline = w.resolve(TargetProfile::Wasm).unwrap();
    let budgets = PackageLimits {
        max_lock_bytes: baseline.lock_bytes().len(),
        ..Default::default()
    };
    let mut snapshot = resolve(
        &w.0,
        &w.0.join("app"),
        &BuildIdentity::new(&sha256_hex(b"record compiler"), TargetProfile::Wasm).unwrap(),
        &budgets,
    )
    .unwrap();
    let old = snapshot.lock_bytes().to_vec();
    assert_eq!(
        snapshot
            .prepare_lock_contract(&limits())
            .unwrap_err()
            .diagnostic
            .code,
        "P200"
    );
    assert_eq!(snapshot.lock_bytes(), old);
    assert_eq!(
        snapshot.compile(&limits()).unwrap_err().diagnostic.code,
        "P104"
    );
}

#[test]
fn buffer_text_and_uninstantiated_owner_constructor_do_not_select_owning_abi() {
    let w = Workspace::new();
    w.graph();
    w.write("app/src/main.kh", "module main; record Box generic [T] where [T Copy] {b Buffer<i64>,value T} fn main() effects []{}");
    let mut snapshot = w.resolve(TargetProfile::Wasm).unwrap();
    let old = snapshot.lock_bytes().to_vec();
    snapshot.prepare_contract(&limits()).unwrap();
    assert_eq!(snapshot.lock_bytes(), old);
    assert_eq!(snapshot.artifact_abi(), Some("copy-records-wasm-0"));
}
