use khan::{
    digest::sha256_hex,
    eval::{RunLimits, execute},
    modules::ModuleLimits,
    package::{BuildIdentity, PackageLimits, TargetProfile, resolve},
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "khan-packages-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn graph(&self) {
        self.write(
            "app/Khan.toml",
            &manifest(
                "app",
                "main",
                "main = \"src/main.kh\"\nunused = \"src/unused.kh\"",
                "math = \"libs/math\"",
            ),
        );
        self.write(
            "app/src/main.kh",
            "module main; use math.math as m; fn main(){m.answer println}",
        );
        self.write("app/src/unused.kh", "module unused; pub fn value()->i64{7}");
        self.write(
            "libs/math/Khan.toml",
            &manifest(
                "math",
                "math",
                "math = \"src/math.kh\"",
                "base = \"libs/base\"",
            ),
        );
        self.write(
            "libs/math/src/math.kh",
            "module math; use base.base as b; pub fn answer()->i64{b.value 2 +}",
        );
        self.write(
            "libs/base/Khan.toml",
            &manifest("base", "base", "base = \"src/base.kh\"", ""),
        );
        self.write(
            "libs/base/src/base.kh",
            "module base; pub fn value()->i64{40}",
        );
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn manifest(name: &str, entry: &str, sources: &str, deps: &str) -> String {
    format!(
        "schema_version = 2\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"{entry}\"\npublish = false\n[sources]\n{sources}\n[dependencies]\n{deps}\n"
    )
}
fn identity(target: TargetProfile) -> BuildIdentity {
    BuildIdentity::new(&sha256_hex(b"unit compiler identity"), target).unwrap()
}
fn load(root: &Workspace) -> khan::package::PackageSnapshot {
    resolve(
        &root.0,
        &root.0.join("app"),
        &identity(TargetProfile::Reference),
        &PackageLimits::default(),
    )
    .unwrap()
}

#[test]
fn transitive_local_packages_compile_through_actual_module_checker_and_reference() {
    let root = Workspace::new();
    root.graph();
    let mut snapshot = load(&root);
    assert_eq!(snapshot.files().len(), 7);
    assert_eq!(snapshot.root_source_id(), "app/src/main.kh");
    assert_eq!(snapshot.target(), TargetProfile::Reference);
    let lock = snapshot.lock_bytes().to_vec();
    snapshot.validate_lock_bytes(&lock).unwrap();
    let lock_path = root.0.join("app/Khan.lock");
    snapshot.write_new(&lock_path, &lock).unwrap();
    snapshot.load_lock(&lock_path).unwrap();
    assert_eq!(snapshot.files().len(), 8);
    let compiled = snapshot.compile(&ModuleLimits::default()).unwrap();
    assert_eq!(
        execute(
            compiled.program(),
            compiled.entry(),
            vec![],
            &RunLimits::default()
        )
        .unwrap()
        .output,
        "42\n"
    );
    assert!(snapshot.protect_output(&lock_path).is_err());
}

#[test]
fn legacy_created_package_stays_single_source_without_destructive_migration() {
    let root = Workspace::new();
    khan::tooling::create_project(&root.0.join("app"), "app").unwrap();
    let old = fs::read(root.0.join("app/Khan.toml")).unwrap();
    let source = fs::read(root.0.join("app/src/main.kh")).unwrap();
    let snapshot = load(&root);
    assert!(snapshot.is_legacy());
    let checked = snapshot.compile(&ModuleLimits::default()).unwrap();
    assert_eq!(
        execute(
            checked.program(),
            checked.entry(),
            vec![],
            &RunLimits::default()
        )
        .unwrap()
        .output,
        "42\n"
    );
    assert!(
        snapshot
            .v2_manifest_proposal()
            .unwrap()
            .contains("schema_version = 2")
    );
    assert_eq!(fs::read(root.0.join("app/Khan.toml")).unwrap(), old);
    assert_eq!(fs::read(root.0.join("app/src/main.kh")).unwrap(), source);
}

#[test]
fn legacy_manifest_cannot_smuggle_module_visibility_into_export_all_profile() {
    let root = Workspace::new();
    khan::tooling::create_project(&root.0.join("app"), "app").unwrap();
    root.write(
        "app/src/main.kh",
        "module main; pub fn exposed()->i64{42} fn hidden()->i64{9} fn main(){}",
    );
    let snapshot = load(&root);
    assert!(snapshot.is_legacy());
    assert!(snapshot.compile(&ModuleLimits::default()).is_err());
}

#[test]
fn content_locks_are_relocatable_and_pin_unused_sources_and_target() {
    let a = Workspace::new();
    a.graph();
    let b = Workspace::new();
    b.graph();
    let old = load(&a);
    let moved = load(&b);
    assert_eq!(old.lock_bytes(), moved.lock_bytes());
    assert_eq!(old.cache_key(), moved.cache_key());
    a.write("app/src/unused.kh", "module unused; pub fn value()->i64{8}");
    assert!(old.verify_unchanged().is_err());
    let changed = load(&a);
    assert!(changed.validate_lock_bytes(old.lock_bytes()).is_err());
    let wasm = resolve(
        &b.0,
        &b.0.join("app"),
        &identity(TargetProfile::Wasm),
        &PackageLimits::default(),
    )
    .unwrap();
    assert_ne!(wasm.cache_key(), moved.cache_key());
    assert!(wasm.validate_lock_bytes(moved.lock_bytes()).is_err());
    let mut extra = moved.lock_bytes().to_vec();
    extra.extend_from_slice(b"unknown\ttrue\n");
    assert!(moved.validate_lock_bytes(&extra).is_err());
}

#[test]
fn all_declared_sources_compile_and_undeclared_language_files_are_not_ignored() {
    let root = Workspace::new();
    root.graph();
    root.write("app/src/unused.kh", "module unused; fn broken(){missing}");
    assert!(load(&root).compile(&ModuleLimits::default()).is_err());
    root.write("app/src/hidden.khan", "module hidden; fn f(){}");
    assert_eq!(
        resolve(
            &root.0,
            &root.0.join("app"),
            &identity(TargetProfile::Reference),
            &PackageLimits::default()
        )
        .unwrap_err()
        .code,
        "P203"
    );
}

#[test]
fn manifest_closure_rejects_unknown_authorities_and_traversal() {
    let root = Workspace::new();
    root.graph();
    let valid = fs::read_to_string(root.0.join("app/Khan.toml")).unwrap();
    for invalid in [
        valid.replace("publish = false", "publish = true"),
        valid.replace("src/main.kh", "../outside.kh"),
        valid.replace("libs/math", "https://example.com/math"),
        valid.replace(
            "schema_version = 2",
            "schema_version = 2\nbuild = \"shell\"",
        ),
        format!("{valid}[unknown]\nx = \"y\"\n"),
    ] {
        root.write("app/Khan.toml", &invalid);
        assert!(
            resolve(
                &root.0,
                &root.0.join("app"),
                &identity(TargetProfile::Reference),
                &PackageLimits::default()
            )
            .is_err()
        );
    }
}

#[test]
fn dependency_cycles_and_nested_package_ownership_fail() {
    let root = Workspace::new();
    root.graph();
    root.write(
        "libs/base/Khan.toml",
        &manifest("base", "base", "base = \"src/base.kh\"", "app = \"app\""),
    );
    assert_eq!(
        resolve(
            &root.0,
            &root.0.join("app"),
            &identity(TargetProfile::Reference),
            &PackageLimits::default()
        )
        .unwrap_err()
        .code,
        "P204"
    );
    root.graph();
    root.write(
        "app/Khan.toml",
        &manifest(
            "app",
            "main",
            "main = \"src/main.kh\"",
            "nested = \"app/nested\"",
        ),
    );
    assert_eq!(
        resolve(
            &root.0,
            &root.0.join("app"),
            &identity(TargetProfile::Reference),
            &PackageLimits::default()
        )
        .unwrap_err()
        .code,
        "P203"
    );
}

#[test]
fn package_depth_counts_bytes_and_directory_walk_have_cumulative_budgets() {
    let root = Workspace::new();
    root.graph();
    for limits in [
        PackageLimits {
            max_packages: 1,
            ..PackageLimits::default()
        },
        PackageLimits {
            max_dependency_depth: 2,
            ..PackageLimits::default()
        },
        PackageLimits {
            max_source_bytes: 10,
            ..PackageLimits::default()
        },
        PackageLimits {
            max_total_bytes: 50,
            ..PackageLimits::default()
        },
        PackageLimits {
            max_directory_entries: 1,
            ..PackageLimits::default()
        },
    ] {
        assert_eq!(
            resolve(
                &root.0,
                &root.0.join("app"),
                &identity(TargetProfile::Reference),
                &limits
            )
            .unwrap_err()
            .code,
            "P200"
        );
    }
}

#[cfg(unix)]
#[test]
fn physical_aliases_symlinks_and_fifos_are_rejected_before_reading() {
    use std::os::unix::fs::symlink;
    let root = Workspace::new();
    root.graph();
    let path = root.0.join("app/src/unused.kh");
    fs::remove_file(&path).unwrap();
    fs::hard_link(root.0.join("app/src/main.kh"), &path).unwrap();
    assert_eq!(
        resolve(
            &root.0,
            &root.0.join("app"),
            &identity(TargetProfile::Reference),
            &PackageLimits::default()
        )
        .unwrap_err()
        .code,
        "P203"
    );
    fs::remove_file(&path).unwrap();
    symlink(root.0.join("app/src/main.kh"), &path).unwrap();
    assert!(
        resolve(
            &root.0,
            &root.0.join("app"),
            &identity(TargetProfile::Reference),
            &PackageLimits::default()
        )
        .is_err()
    );
    fs::remove_file(&path).unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        resolve(
            &root.0,
            &root.0.join("app"),
            &identity(TargetProfile::Reference),
            &PackageLimits::default()
        )
        .is_err()
    );
}

#[test]
fn output_guards_cover_every_input_alias_and_reject_stale_snapshot_install() {
    let root = Workspace::new();
    root.graph();
    let snapshot = load(&root);
    for input in snapshot.files() {
        assert!(snapshot.protect_output(input.path()).is_err());
    }
    let alias = root.0.join("alias");
    fs::hard_link(root.0.join("libs/base/src/base.kh"), &alias).unwrap();
    assert!(snapshot.protect_output(&alias).is_err());
    let output = root.0.join("result.bin");
    snapshot.write_new(&output, b"one").unwrap();
    assert!(snapshot.write_new(&output, b"two").is_err());
    assert_eq!(fs::read(&output).unwrap(), b"one");
    root.write(
        "libs/base/src/base.kh",
        "module base; pub fn value()->i64{41}",
    );
    let refused = root.0.join("refused.bin");
    assert!(snapshot.write_new(&refused, b"stale").is_err());
    assert!(!refused.exists());
}

#[test]
fn snapshot_replay_uses_captured_bytes_and_no_implicit_transitive_imports() {
    let root = Workspace::new();
    root.graph();
    let snapshot = load(&root);
    root.write("libs/base/src/base.kh", "invalid new source");
    let checked = snapshot.compile(&ModuleLimits::default()).unwrap();
    assert_eq!(
        execute(
            checked.program(),
            checked.entry(),
            vec![],
            &RunLimits::default()
        )
        .unwrap()
        .output,
        "42\n"
    );
    root.graph();
    root.write(
        "app/src/main.kh",
        "module main; use base.base as b; fn main(){b.value println}",
    );
    assert!(load(&root).compile(&ModuleLimits::default()).is_err());
}

#[test]
fn repeated_aliases_share_one_canonical_dependency_without_duplicate_files() {
    let root = Workspace::new();
    root.graph();
    root.write(
        "app/Khan.toml",
        &manifest(
            "app",
            "main",
            "main = \"src/main.kh\"\nunused = \"src/unused.kh\"",
            "math = \"libs/math\"\nsecond = \"libs/math\"",
        ),
    );
    let snapshot = load(&root);
    assert_eq!(snapshot.files().len(), 7);
    snapshot.compile(&ModuleLimits::default()).unwrap();
}

#[test]
fn roots_are_explicit_and_compiler_identity_is_a_closed_sha256_contract() {
    let root = Workspace::new();
    root.graph();
    assert!(
        resolve(
            Path::new("."),
            &root.0.join("app"),
            &identity(TargetProfile::Reference),
            &PackageLimits::default()
        )
        .is_err()
    );
    assert!(BuildIdentity::new("latest", TargetProfile::Reference).is_err());
}

#[test]
fn artifact_install_uses_owned_inode_and_never_a_replaceable_staging_name() {
    use std::sync::{Arc, atomic::AtomicBool};
    let root = Workspace::new();
    root.graph();
    let snapshot = load(&root);
    let done = Arc::new(AtomicBool::new(false));
    let start = Arc::new(std::sync::Barrier::new(2));
    let watching = root.0.clone();
    let flag = done.clone();
    let signal = start.clone();
    let attacker = std::thread::spawn(move || {
        signal.wait();
        while !flag.load(Ordering::Acquire) {
            for entry in fs::read_dir(&watching).unwrap().flatten() {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".khan-package-")
                {
                    let moved = watching.join("captured-original");
                    if fs::rename(entry.path(), &moved).is_ok() {
                        fs::write(entry.path(), b"replaced-temporary-content").unwrap();
                        return true;
                    }
                }
            }
            std::thread::yield_now();
        }
        false
    });
    let bytes = vec![0x5a; 32 * 1024 * 1024];
    let output = root.0.join("large-output.bin");
    start.wait();
    let result = snapshot.write_new(&output, &bytes);
    done.store(true, Ordering::Release);
    let substituted = attacker.join().unwrap();
    result.unwrap();
    assert!(
        fs::read(&output).unwrap() == bytes,
        "staging pathname substituted installed bytes"
    );
    assert!(!substituted, "a mutable staging pathname was published");
}

#[cfg(unix)]
#[test]
fn output_permissions_are_set_on_owned_files_before_installation() {
    use std::os::unix::fs::PermissionsExt;
    let root = Workspace::new();
    root.graph();
    let snapshot = load(&root);
    let data = root.0.join("data.bin");
    let executable = root.0.join("executable.bin");
    snapshot.write_new(&data, b"private data").unwrap();
    snapshot
        .write_new_executable(&executable, b"permission fixture")
        .unwrap();
    assert_eq!(
        fs::metadata(data).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(executable).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

#[test]
fn every_transitive_manifest_and_loaded_lock_remains_a_live_input() {
    let root = Workspace::new();
    root.graph();
    let mut snapshot = load(&root);
    let lock = root.0.join("app/Khan.lock");
    snapshot.write_new(&lock, snapshot.lock_bytes()).unwrap();
    snapshot.load_lock(&lock).unwrap();
    fs::write(&lock, "changed lock").unwrap();
    assert!(snapshot.verify_unchanged().is_err());
    let snapshot = load(&root);
    let manifest = root.0.join("libs/base/Khan.toml");
    let changed = fs::read_to_string(&manifest)
        .unwrap()
        .replace("0.1.0", "0.1.1");
    fs::write(&manifest, changed).unwrap();
    assert!(snapshot.verify_unchanged().is_err());
    assert!(
        load(&root)
            .validate_lock_bytes(snapshot.lock_bytes())
            .is_err()
    );
}
