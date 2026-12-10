use khan::{
    check::LanguageProfile,
    digest::sha256_hex,
    modules::ModuleLimits,
    package::{BuildIdentity, PackageLimits, PackageSnapshot, TargetProfile, resolve},
};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "khan-package-profiles-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn write(&self, path: &str, bytes: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn package(&self, profile: &str, source: &str) {
        self.write("app/Khan.toml", &manifest("app", 3, Some(profile), ""));
        self.write("app/src/main.kh", source);
    }
    fn resolve(&self) -> Result<PackageSnapshot, khan::Diagnostic> {
        resolve(
            &self.0,
            &self.0.join("app"),
            &BuildIdentity::new(
                &sha256_hex(b"profile test compiler"),
                TargetProfile::Reference,
            )
            .unwrap(),
            &PackageLimits::default(),
        )
    }
    fn cli(&self, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .args(args)
            .output()
            .unwrap()
    }
    fn lock(&self, target: &str, name: &str) -> PathBuf {
        let path = self.0.join(name);
        let result = self.cli(&[
            "lock",
            self.0.join("app").to_str().unwrap(),
            "--workspace",
            self.0.to_str().unwrap(),
            "--target",
            target,
            "-o",
            path.to_str().unwrap(),
        ]);
        assert!(result.status.success(), "{result:?}");
        path
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn manifest(name: &str, version: usize, profile: Option<&str>, deps: &str) -> String {
    let profile = profile
        .map(|p| format!("language_profile = \"{p}\"\n"))
        .unwrap_or_default();
    format!(
        "schema_version = {version}\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"main\"\npublish = false\n{profile}[sources]\nmain = \"src/main.kh\"\n[dependencies]\n{deps}"
    )
}
const ROW: &str = "module main; word plus_one infer {1 +} pub fn answer()->i64 effects []{41 plus_one} fn main() effects [host-io trap]{answer println}";

#[test]
fn old_package_schemas_cannot_relabel_the_cpu_profile() {
    let root = Workspace::new();
    root.write("app/src/main.kh", "module main; fn main() effects [] {}");
    for version in 2..=7 {
        root.write(
            "app/Khan.toml",
            &manifest("app", version, Some("cpu-concurrency-experiment-0"), ""),
        );
        assert_eq!(root.resolve().unwrap_err().code, "P201");
    }
    root.write(
        "app/Khan.toml",
        &manifest("app", 8, Some("cpu-concurrency-experiment-0"), ""),
    );
    assert_eq!(root.resolve().unwrap_err().code, "P201");
}

#[test]
fn v3_row_profile_compiles_captured_module_source_and_binds_lock() {
    let root = Workspace::new();
    root.package("row-effects-experiment-0", ROW);
    let snapshot = root.resolve().unwrap();
    assert_eq!(
        snapshot.language_profile(),
        LanguageProfile::RowEffectsExperiment0
    );
    let lock = std::str::from_utf8(snapshot.lock_bytes()).unwrap();
    assert!(lock.starts_with("khan-lock-v3\n"));
    assert!(lock.contains("language-profile\trow-effects-experiment-0\n"));
    assert!(lock.contains("\t3\trow-effects-experiment-0\n"));
    assert_eq!(
        snapshot
            .compile(&ModuleLimits::default())
            .unwrap_err()
            .diagnostic
            .code,
        "P104"
    );
    let compiled = snapshot
        .compile(&ModuleLimits {
            language_profile: LanguageProfile::RowEffectsExperiment0,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        khan::eval::execute(
            compiled.program(),
            compiled.entry(),
            vec![],
            &Default::default()
        )
        .unwrap()
        .output,
        "42\n"
    );
}

#[test]
fn v3_requires_one_known_profile_and_old_schemas_reject_profile_fields() {
    let root = Workspace::new();
    root.write("app/src/main.kh", "module main; fn main(){}");
    for text in [
        manifest("app", 3, None, ""),
        manifest("app", 3, Some("unknown"), ""),
        manifest("app", 4, Some("legacy"), ""),
        manifest("app", 2, Some("legacy"), ""),
        "schema_version = 1\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.kh\"\npublish = false\nlanguage_profile = \"legacy\"\n".into(),
        manifest("app", 3, Some("legacy"), "").replace("\"legacy\"", "legacy"),
        manifest("app", 3, Some("legacy"), "").replace("publish = false", "publish = true"),
        manifest("app", 3, Some("legacy"), "").replace("[sources]", "hooks = \"build\"\n[sources]"),
        manifest("app", 3, Some("legacy"), "").replace("[sources]", "language_profile = \"legacy\"\n[sources]"),
    ] {
        root.write("app/Khan.toml", &text);
        assert_eq!(root.resolve().unwrap_err().code, "P201", "{text}");
    }
}

#[test]
fn transitive_profiles_must_match_even_for_unused_dependencies() {
    let root = Workspace::new();
    root.package("row-effects-experiment-0", ROW);
    root.write(
        "app/Khan.toml",
        &manifest(
            "app",
            3,
            Some("row-effects-experiment-0"),
            "dep = \"dep\"\n",
        ),
    );
    root.write("dep/Khan.toml", &manifest("dep", 2, None, ""));
    root.write("dep/src/main.kh", "module main; pub fn value()->i64{7}");
    assert_eq!(root.resolve().unwrap_err().code, "P104");
    root.write(
        "app/Khan.toml",
        &manifest("app", 3, Some("legacy"), "dep = \"dep\"\n"),
    );
    root.write("app/src/main.kh", "module main; fn main(){}");
    let snapshot = root.resolve().unwrap();
    assert!(
        std::str::from_utf8(snapshot.lock_bytes())
            .unwrap()
            .contains("\t2\tlegacy\n")
    );
}

#[test]
fn original_v2_lock_records_remain_exact() {
    let root = Workspace::new();
    let manifest = manifest("app", 2, None, "");
    let source = "module main; fn main(){}";
    root.write("app/Khan.toml", &manifest);
    root.write("app/src/main.kh", source);
    let snapshot = root.resolve().unwrap();
    assert_eq!(
        snapshot.lock_bytes(),
        old_lock(&manifest, source).as_bytes()
    );
}

fn old_lock(manifest: &str, source: &str) -> String {
    let mut expected = format!(
        "khan-lock-v1\nprofile\tprivate-local-package-0\ncompiler\t{}\ntarget\treference-0\nroot\tapp\npackage\tapp\tapp\t0.1.0\t{}\nsource\tapp\tmain\tsrc/main.kh\t{}\t{}\n",
        sha256_hex(b"profile test compiler"),
        sha256_hex(manifest.as_bytes()),
        source.len(),
        sha256_hex(source.as_bytes())
    );
    expected.push_str(&format!("graph\t{}\n", sha256_hex(expected.as_bytes())));
    expected
}

#[test]
fn original_v1_lock_and_nonlegacy_override_denial_remain_exact() {
    let root = Workspace::new();
    let manifest = "schema_version = 1\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.kh\"\npublish = false\n";
    let source = "fn main(){}";
    root.write("app/Khan.toml", manifest);
    root.write("app/src/main.kh", source);
    let snapshot = root.resolve().unwrap();
    assert_eq!(snapshot.language_profile(), LanguageProfile::Legacy);
    assert_eq!(snapshot.lock_bytes(), old_lock(manifest, source).as_bytes());
    assert_eq!(
        snapshot
            .compile(&ModuleLimits {
                language_profile: LanguageProfile::RowEffectsExperiment0,
                ..Default::default()
            })
            .unwrap_err()
            .diagnostic
            .code,
        "P104"
    );
}

#[test]
fn transitive_profile_mismatch_is_not_hidden_by_matching_direct_dependency() {
    let root = Workspace::new();
    root.package("row-effects-experiment-0", ROW);
    root.write(
        "app/Khan.toml",
        &manifest(
            "app",
            3,
            Some("row-effects-experiment-0"),
            "dep = \"dep\"\n",
        ),
    );
    root.write(
        "dep/Khan.toml",
        &manifest(
            "dep",
            3,
            Some("row-effects-experiment-0"),
            "leaf = \"leaf\"\n",
        ),
    );
    root.write(
        "dep/src/main.kh",
        "module main; pub fn value()->i64 effects []{7}",
    );
    root.write("leaf/Khan.toml", &manifest("leaf", 3, Some("legacy"), ""));
    root.write("leaf/src/main.kh", "module main; pub fn value()->i64{7}");
    let error = root.resolve().unwrap_err();
    assert_eq!(error.code, "P104");
    assert!(error.message.contains("leaf"), "{error}");
}

#[test]
fn cli_uses_manifest_profile_and_optional_selector_only_asserts_equality() {
    let root = Workspace::new();
    root.package("row-effects-experiment-0", ROW);
    let lock = root.lock("reference", "reference.lock");
    let app = root.0.join("app");
    let args = [
        "run",
        app.to_str().unwrap(),
        "--workspace",
        root.0.to_str().unwrap(),
        "--locked",
        lock.to_str().unwrap(),
    ];
    let run = root.cli(&args);
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"42\n");
    let mut matching = args.to_vec();
    matching.extend(["--language-profile", "row-effects-experiment-0"]);
    let matched = root.cli(&matching);
    assert!(matched.status.success(), "{matched:?}");
    assert_eq!(matched.stdout, b"42\n");
    for extra in [
        vec!["--language-profile", "legacy"],
        vec!["--language-profile", "unknown"],
        vec!["--language-profile"],
        vec![
            "--language-profile",
            "row-effects-experiment-0",
            "--language-profile",
            "row-effects-experiment-0",
        ],
    ] {
        let mut denied_args = args.to_vec();
        denied_args.extend(extra);
        let denied = root.cli(&denied_args);
        assert!(!denied.status.success(), "{denied:?}");
        assert!(denied.stdout.is_empty());
    }
    let output = root.0.join("mismatched.lock");
    let denied = root.cli(&[
        "lock",
        app.to_str().unwrap(),
        "--workspace",
        root.0.to_str().unwrap(),
        "--language-profile",
        "legacy",
        "-o",
        output.to_str().unwrap(),
    ]);
    assert!(!denied.status.success());
    assert!(!output.exists());
}

#[test]
fn edited_profile_stales_snapshot_lock_and_cache_before_installing_output() {
    let root = Workspace::new();
    root.package(
        "row-effects-experiment-0",
        "module main; fn main() effects []{}",
    );
    let snapshot = root.resolve().unwrap();
    let lock = root.lock("native-llvm", "native.lock");
    root.write(
        "app/Khan.toml",
        &manifest("app", 3, Some("annotated-generics-experiment-0"), ""),
    );
    let changed = root.resolve().unwrap();
    assert_eq!(
        snapshot.language_profile(),
        LanguageProfile::RowEffectsExperiment0
    );
    assert_eq!(
        changed.language_profile(),
        LanguageProfile::AnnotatedGenericsExperiment0
    );
    assert_ne!(snapshot.cache_key(), changed.cache_key());
    assert_eq!(
        changed
            .validate_lock_bytes(snapshot.lock_bytes())
            .unwrap_err()
            .code,
        "P205"
    );
    assert!(snapshot.verify_unchanged().is_err());
    let output = root.0.join("stale.native");
    assert!(snapshot.write_new(&output, b"not admitted").is_err());
    assert!(!output.exists());
    let denied = root.cli(&[
        "build",
        root.0.join("app").to_str().unwrap(),
        "--workspace",
        root.0.to_str().unwrap(),
        "--locked",
        lock.to_str().unwrap(),
        "--experimental-llvm",
        "-o",
        output.to_str().unwrap(),
    ]);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("P205"));
    assert!(!output.exists());
}

#[test]
fn source_edit_keeps_snapshot_profile_but_stales_v3_lock_before_output() {
    let root = Workspace::new();
    root.package("row-effects-experiment-0", ROW);
    let snapshot = root.resolve().unwrap();
    let lock = root.lock("native-llvm", "native.lock");
    root.write(
        "app/src/main.kh",
        &ROW.replace("41 plus_one", "40 plus_one"),
    );
    let changed = root.resolve().unwrap();
    assert_eq!(snapshot.language_profile(), changed.language_profile());
    assert_ne!(snapshot.cache_key(), changed.cache_key());
    let captured = snapshot
        .compile(&ModuleLimits {
            language_profile: snapshot.language_profile(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        khan::eval::execute(
            captured.program(),
            captured.entry(),
            vec![],
            &Default::default()
        )
        .unwrap()
        .output,
        "42\n"
    );
    let output = root.0.join("edited.native");
    let denied = root.cli(&[
        "build",
        root.0.join("app").to_str().unwrap(),
        "--workspace",
        root.0.to_str().unwrap(),
        "--locked",
        lock.to_str().unwrap(),
        "--experimental-llvm",
        "-o",
        output.to_str().unwrap(),
    ]);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("P205"));
    assert!(!output.exists());
}

#[test]
fn row_v3_cli_executes_actual_native_and_wasm_with_declared_public_exports() {
    let root = Workspace::new();
    root.package("row-effects-experiment-0", ROW);
    assert_reference_and_backends(&root);
}

#[test]
fn annotated_v3_scalar_templates_execute_through_package_profile() {
    let root = Workspace::new();
    root.package("annotated-generics-experiment-0", "module main; pub word duplicate generic [T] where [T Copy] [T -- T T] effects []{dup} pub fn answer()->i64 effects []{21 generic.call duplicate [i64] +} fn main() effects [host-io trap]{answer println}");
    assert_reference_and_backends(&root);
}

#[test]
fn annotated_v3_imported_templates_execute_and_remain_outside_abi() {
    let root = Workspace::new();
    root.package("annotated-generics-experiment-0", "module main; use dep.main as d; pub fn answer()->i64 effects []{21 generic.call d.duplicate [i64] +} fn main() effects [host-io trap]{answer println}");
    root.write(
        "app/Khan.toml",
        &manifest(
            "app",
            3,
            Some("annotated-generics-experiment-0"),
            "dep = \"dep\"\n",
        ),
    );
    root.write(
        "dep/Khan.toml",
        &manifest("dep", 3, Some("annotated-generics-experiment-0"), ""),
    );
    root.write(
        "dep/src/main.kh",
        "module main; pub word duplicate generic [T] where [T Copy] [T -- T T] effects []{dup}",
    );
    assert_reference_and_backends(&root);
}

fn assert_reference_and_backends(root: &Workspace) {
    let reference_lock = root.lock("reference", "reference.lock");
    let reference = root.cli(&[
        "run",
        root.0.join("app").to_str().unwrap(),
        "--workspace",
        root.0.to_str().unwrap(),
        "--locked",
        reference_lock.to_str().unwrap(),
    ]);
    assert!(reference.status.success(), "{reference:?}");
    assert_eq!(reference.stdout, b"42\n");
    let native_lock = root.lock("native-llvm", "native.lock");
    let native = root.0.join("program.native");
    let build = root.cli(&[
        "build",
        root.0.join("app").to_str().unwrap(),
        "--workspace",
        root.0.to_str().unwrap(),
        "--locked",
        native_lock.to_str().unwrap(),
        "--experimental-llvm",
        "-o",
        native.to_str().unwrap(),
    ]);
    assert!(build.status.success(), "{build:?}");
    let run = Command::new(&native).output().unwrap();
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"42\n");
    let wasm_lock = root.lock("wasm32-web", "wasm.lock");
    let wasm = root.0.join("program.wasm");
    let build = root.cli(&[
        "build",
        root.0.join("app").to_str().unwrap(),
        "--workspace",
        root.0.to_str().unwrap(),
        "--locked",
        wasm_lock.to_str().unwrap(),
        "--target",
        "wasm32-web",
        "-o",
        wasm.to_str().unwrap(),
    ]);
    assert!(build.status.success(), "{build:?}");
    let script = "import fs from 'node:fs';import {instantiatePackage} from './web/wasm-runtime.mjs';const bytes=fs.readFileSync(process.argv[1]);const manifest=JSON.parse(fs.readFileSync(process.argv[2]));if(JSON.stringify(Object.keys(manifest.functions).sort())!==JSON.stringify(['answer','main']))throw Error('wrong public functions');const mod=await WebAssembly.compile(bytes);const exports=WebAssembly.Module.exports(mod).filter(x=>x.kind==='function').map(x=>x.name).sort();const expected=Object.values(manifest.functions).map(x=>x.export).sort();if(JSON.stringify(exports)!==JSON.stringify(expected))throw Error('wrong physical exports');let output='';const pkg=await instantiatePackage(manifest,bytes,{output:t=>output+=t});if(pkg.call('answer')!==42n)throw Error('wrong answer');pkg.call('main');pkg.dispose();process.stdout.write(output);";
    let node = Command::new("node")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["--input-type=module", "-e", script])
        .arg(&wasm)
        .arg(wasm.with_extension("web.json"))
        .output()
        .unwrap();
    assert!(node.status.success(), "{node:?}");
    assert_eq!(node.stdout, b"42\n");
}

#[test]
fn source_sharing_cannot_reuse_an_older_package_profile_contract() {
    let root = Workspace::new();
    root.write("app/src/main.kh", "module main; fn main(){}");
    for version in [3, 4, 5, 6] {
        root.write(
            "app/Khan.toml",
            &manifest("app", version, Some("shared-ownership-experiment-0"), ""),
        );
        assert_eq!(root.resolve().unwrap_err().code, "P201");
    }
}
