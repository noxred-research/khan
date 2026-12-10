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
            "khan-package-records-{}-{}",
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
#[test]
fn v4_data_manifest_selects_exact_profile_and_versioned_target_contract() {
    let w = Workspace::new();
    w.graph();
    for (target, abi) in [
        (TargetProfile::Reference, "reference-data-0"),
        (TargetProfile::NativeLlvm, "native-llvm-internal-records-0"),
        (TargetProfile::Wasm, "copy-records-wasm-0"),
        (TargetProfile::NativeMlir, "unsupported-data-mlir-0"),
    ] {
        let s = w.resolve(target).unwrap();
        assert_eq!(s.language_profile(), LanguageProfile::DataTypesExperiment0);
        let lock = std::str::from_utf8(s.lock_bytes()).unwrap();
        assert!(lock.starts_with("khan-lock-v4\n"));
        assert!(lock.contains("language-profile\tdata-types-experiment-0\n"));
        assert!(lock.contains("data-module-contract\tdata-modules-1\n"));
        let previous_contract = lock.replace("data-modules-1", "data-modules-0");
        assert_eq!(
            s.validate_lock_bytes(previous_contract.as_bytes())
                .unwrap_err()
                .code,
            "P205"
        );
        assert!(lock.contains("type-contract\tground-types-v1\n"));
        assert!(lock.contains(&format!("artifact-abi\t{abi}\n")));
        assert!(lock.contains("\t4\tdata-types-experiment-0\n"));
        assert_eq!(
            s.compile(&ModuleLimits::default())
                .unwrap_err()
                .diagnostic
                .code,
            "P104"
        );
    }
}
#[test]
fn v4_requires_only_data_and_exact_private_headers() {
    let w = Workspace::new();
    w.write("app/src/main.kh", "module main; fn main(){}");
    for m in [
        manifest("app", 4, None, "main", ""),
        manifest("app", 4, Some("legacy"), "main", ""),
        manifest("app", 4, Some("row-effects-experiment-0"), "main", ""),
        manifest(
            "app",
            4,
            Some("annotated-generics-experiment-0"),
            "main",
            "",
        ),
        manifest("app", 4, Some("unknown"), "main", ""),
        manifest("app", 3, Some("data-types-experiment-0"), "main", ""),
        manifest("app", 4, Some("data-types-experiment-0"), "main", "")
            .replace("publish = false", "publish = true"),
        manifest("app", 4, Some("data-types-experiment-0"), "main", "")
            .replace("[sources]", "hooks = \"build\"\n[sources]"),
        manifest("app", 4, Some("data-types-experiment-0"), "main", "").replace(
            "[sources]",
            "language_profile = \"data-types-experiment-0\"\n[sources]",
        ),
    ] {
        w.write("app/Khan.toml", &m);
        assert_eq!(
            w.resolve(TargetProfile::Reference).unwrap_err().code,
            "P201",
            "{m}"
        );
    }
}
#[test]
fn unused_mixed_dependency_profile_is_rejected() {
    let w = Workspace::new();
    w.graph();
    w.write("app/src/main.kh", "module main; fn main() effects []{}");
    w.write(
        "libs/geo/Khan.toml",
        &manifest("geo", 3, Some("legacy"), "geometry", ""),
    );
    assert_eq!(
        w.resolve(TargetProfile::Reference).unwrap_err().code,
        "P104"
    );
}
#[test]
fn captured_v4_graph_executes_and_locks_original_visibility_bytes() {
    let w = Workspace::new();
    w.graph();
    let original = w.resolve(TargetProfile::Reference).unwrap();
    let checked = original
        .compile(&ModuleLimits {
            language_profile: LanguageProfile::DataTypesExperiment0,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        khan::eval::execute(
            checked.program(),
            checked.entry(),
            vec![],
            &Default::default()
        )
        .unwrap()
        .output,
        "2\n5\n"
    );
    for source in [
        GEO.replace("pub x", "x"),
        GEO.replace("y i64", "pub y i64"),
        GEO.replace("y i64", "y i32"),
        GEO.replace("pub x i64, y i64", "y i64, pub x i64"),
    ] {
        w.write("libs/geo/src/geometry.kh", &source);
        // Growth first exceeds the exact captured-file byte allowance; other
        // mutations reach the content/identity comparison. Both fail closed.
        assert_eq!(
            original.verify_unchanged().unwrap_err().code,
            if source.len() > GEO.len() {
                "P200"
            } else {
                "P202"
            }
        );
        let changed = w.resolve(TargetProfile::Reference).unwrap();
        assert_ne!(original.cache_key(), changed.cache_key());
        assert_eq!(
            changed
                .validate_lock_bytes(original.lock_bytes())
                .unwrap_err()
                .code,
            "P205"
        );
    }
    w.write("libs/geo/src/geometry.kh", GEO);
    let wasm = w.resolve(TargetProfile::Wasm).unwrap();
    assert_ne!(wasm.cache_key(), original.cache_key());
    assert_eq!(
        wasm.validate_lock_bytes(original.lock_bytes())
            .unwrap_err()
            .code,
        "P205"
    );
}
#[test]
fn original_v3_lock_bytes_remain_exact() {
    let w = Workspace::new();
    let m = manifest("app", 3, Some("legacy"), "main", "");
    let source = "module main; fn main(){}";
    w.write("app/Khan.toml", &m);
    w.write("app/src/main.kh", source);
    let s = w.resolve(TargetProfile::Reference).unwrap();
    let mut expected = format!(
        "khan-lock-v3\nprofile\tprivate-local-package-0\ncompiler\t{}\ntarget\treference-0\nroot\tapp\nlanguage-profile\tlegacy\npackage\tapp\tapp\t0.1.0\t{}\t3\tlegacy\nsource\tapp\tmain\tsrc/main.kh\t{}\t{}\n",
        sha256_hex(b"record compiler"),
        sha256_hex(m.as_bytes()),
        source.len(),
        sha256_hex(source.as_bytes())
    );
    expected.push_str(&format!("graph\t{}\n", sha256_hex(expected.as_bytes())));
    assert_eq!(s.lock_bytes(), expected.as_bytes());
}

#[test]
fn v4_route_manifest_compiler_target_and_lock_tampering_are_bound() {
    let w = Workspace::new();
    w.graph();
    let original = w.resolve(TargetProfile::Reference).unwrap();
    let mut bytes = original.lock_bytes().to_vec();
    bytes[0] = b'X';
    assert_eq!(
        original.validate_lock_bytes(&bytes).unwrap_err().code,
        "P205"
    );
    w.write(
        "app/Khan.toml",
        &manifest(
            "app",
            4,
            Some("data-types-experiment-0"),
            "main",
            "renamed = \"libs/geo\"",
        ),
    );
    let changed = w.resolve(TargetProfile::Reference).unwrap();
    assert_ne!(changed.cache_key(), original.cache_key());
    assert_eq!(
        changed
            .validate_lock_bytes(original.lock_bytes())
            .unwrap_err()
            .code,
        "P205"
    );
    w.write(
        "app/Khan.toml",
        &manifest(
            "app",
            4,
            Some("data-types-experiment-0"),
            "main",
            "geo = \"libs/geo\"",
        ),
    );
    let other = resolve(
        &w.0,
        &w.0.join("app"),
        &BuildIdentity::new(&sha256_hex(b"other compiler"), TargetProfile::Reference).unwrap(),
        &PackageLimits::default(),
    )
    .unwrap();
    assert_ne!(other.cache_key(), original.cache_key());
    assert_eq!(
        other
            .validate_lock_bytes(original.lock_bytes())
            .unwrap_err()
            .code,
        "P205"
    );
    let lock = w.0.join("locked.txt");
    original.write_new(&lock, original.lock_bytes()).unwrap();
    let mut loaded = w.resolve(TargetProfile::Reference).unwrap();
    loaded.load_lock(&lock).unwrap();
    fs::write(&lock, b"tampered").unwrap();
    assert_eq!(loaded.verify_unchanged().unwrap_err().code, "P202");
    assert!(!w.0.join("never.native").exists());
}

#[cfg(unix)]
#[test]
fn v4_anchored_graph_rejects_symlinks_hardlinks_special_and_undeclared_sources() {
    use std::os::unix::fs::symlink;
    for attack in 0..4 {
        let w = Workspace::new();
        w.graph();
        let path = w.0.join("libs/geo/src/geometry.kh");
        match attack {
            0 => {
                fs::remove_file(&path).unwrap();
                symlink(w.0.join("app/src/main.kh"), &path).unwrap();
            }
            1 => {
                fs::remove_file(&path).unwrap();
                fs::hard_link(w.0.join("app/src/main.kh"), &path).unwrap();
            }
            2 => {
                fs::remove_file(&path).unwrap();
                assert!(
                    std::process::Command::new("mkfifo")
                        .arg(&path)
                        .status()
                        .unwrap()
                        .success()
                );
            }
            _ => w.write("libs/geo/src/hidden.kh", "module hidden; fn main(){}"),
        }
        assert!(
            w.resolve(TargetProfile::Reference).is_err(),
            "attack {attack}"
        );
    }
}

#[test]
fn v4_output_and_snapshot_inventory_protection_remains_anchored() {
    let w = Workspace::new();
    w.graph();
    let snapshot = w.resolve(TargetProfile::Reference).unwrap();
    for input in snapshot.files() {
        assert_eq!(
            snapshot
                .write_new(input.path(), b"overwrite")
                .unwrap_err()
                .code,
            "P206"
        );
    }
    w.write("libs/geo/src/hidden.kh", "module hidden;");
    assert!(snapshot.verify_unchanged().is_err());
    let output = w.0.join("artifact.native");
    assert!(snapshot.write_new(&output, b"not admitted").is_err());
    assert!(!output.exists());
}
