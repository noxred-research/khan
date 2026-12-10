//! P007-T02/T04: package identity binds macro-derived source, generator and
//! compiler identity, declared inputs and grants. Fixtures are produced by the
//! real isolated `khan expand` CLI (reviewed worker in a bwrap sandbox); the
//! package layer then consumes the receipt it wrote.
#![cfg(all(target_os = "linux", target_env = "gnu"))]
#[path = "common/exec_fixture.rs"]
mod exec_fixture;
use khan::{
    digest::sha256_hex,
    eval::{RunLimits, execute},
    macros::{ExpandRequest, InputKind, MacroLimits, expand},
    modules::ModuleLimits,
    package::{BuildIdentity, PackageLimits, PackageSnapshot, TargetProfile, resolve},
    source::Diagnostic,
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

const ORIGINAL: &str = "module main; comptime { fn six() -> i64 {6} } macro add { ($n:int) => {$n $include(ten) + $eval(six) +} } fn main() { add!(32) println }";
const TEN: &[u8] = b"4";

struct Fixture {
    root: PathBuf,
    compiler: String,
    worker: String,
    bwrap: String,
}
struct Template {
    root: PathBuf,
    compiler: String,
    worker: String,
    bwrap: String,
}
/// One real isolated expansion per test process; every test gets a private copy
/// so the worker, reviewed identity and compiler are exercised once.
fn template() -> &'static Template {
    static TEMPLATE: OnceLock<Template> = OnceLock::new();
    TEMPLATE.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/package-macro-tests")
            .join(format!("template-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let fixture = Fixture::fresh(root);
        let template = Template {
            root: fixture.root.clone(),
            compiler: fixture.compiler.clone(),
            worker: fixture.worker.clone(),
            bwrap: fixture.bwrap.clone(),
        };
        std::mem::forget(fixture);
        template
    })
}
fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let template = template();
        let root = std::env::temp_dir().join(format!(
            "khan-package-macro-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        copy_tree(&template.root, &root);
        Self {
            root,
            compiler: template.compiler.clone(),
            worker: template.worker.clone(),
            bwrap: template.bwrap.clone(),
        }
    }
    /// A workspace whose `app` package declares `main` as macro-derived, produced
    /// by the real CLI. Originals, inputs and the review identity stay outside the
    /// package source tree.
    fn fresh(root: PathBuf) -> Self {
        fs::create_dir_all(root.join("gen")).unwrap();
        fs::create_dir_all(root.join("app/src")).unwrap();
        let compiler = sha256_hex(&fs::read(env!("CARGO_BIN_EXE_khan")).unwrap());
        let mut fixture = Self {
            root,
            compiler,
            worker: String::new(),
            bwrap: String::new(),
        };
        let review = fixture.review();
        fs::write(fixture.root.join("gen/main.src.kh"), ORIGINAL).unwrap();
        fs::write(fixture.root.join("gen/ten.txt"), TEN).unwrap();
        let expanded = fixture.root.join("app/src/main.kh");
        let output = fixture.expand(&review, &expanded, "7", true);
        assert!(output.status.success(), "{output:?}");
        let manifest = fs::read_to_string(expanded.with_extension("macro.manifest.txt")).unwrap();
        let line = |key: &str| {
            manifest
                .lines()
                .find_map(|l| l.strip_prefix(&format!("{key} ")))
                .unwrap()
                .to_owned()
        };
        fixture.worker = line("worker-sha256");
        fixture.bwrap = line("bwrap-sha256");
        fixture.write_manifest(&fixture.grants());
        fixture
    }
    fn cli(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .args(args)
            .current_dir(self.root.join("gen"))
            .output()
            .unwrap()
    }
    fn review(&self) -> PathBuf {
        let path = self.root.join("gen/identity.json");
        let output = self.cli(&[
            "macro-identity",
            env!("CARGO_BIN_EXE_khan-macro-worker"),
            "-o",
            path.to_str().unwrap(),
        ]);
        assert!(output.status.success(), "{output:?}");
        path
    }
    fn expand(&self, review: &Path, out: &Path, seed: &str, with_input: bool) -> Output {
        let pin = sha256_hex(TEN);
        let input = format!("ten:tokens:{pin}:ten.txt");
        let mut args = vec![
            "expand",
            "main.src.kh",
            "--review",
            review.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "--seed",
            seed,
        ];
        if with_input {
            args.extend(["--input-root", ".", "--input", &input]);
        }
        self.cli(&args)
    }
    fn grants(&self) -> String {
        format!(
            "[generated]\nmain = \"src/main.macro.json\"\n[grants]\nmain.generator = \"khan-macros-1\"\nmain.isolation = \"observed-bwrap\"\nmain.worker = \"{}\"\nmain.bwrap = \"{}\"\nmain.seed = \"7\"\nmain.limits = \"default\"\nmain.input.ten = \"tokens:{}\"\n",
            self.worker,
            self.bwrap,
            sha256_hex(TEN)
        )
    }
    fn write_manifest(&self, tables: &str) {
        fs::write(
            self.root.join("app/Khan.toml"),
            format!(
                "schema_version = 2\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"main\"\npublish = false\n[sources]\nmain = \"src/main.kh\"\n{tables}"
            ),
        )
        .unwrap();
    }
    /// Rewrite one grant line, or drop it when `replacement` is `None`.
    fn regrant(&self, key: &str, replacement: Option<&str>) {
        let tables = self
            .grants()
            .lines()
            .filter_map(|line| {
                if line.starts_with(&format!("{key} =")) {
                    replacement.map(str::to_owned)
                } else {
                    Some(line.to_owned())
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        self.write_manifest(&(tables + "\n"));
    }
    /// `kh` is the expanded module; the rest are the receipt's sidecars.
    fn evidence(&self, extension: &str) -> PathBuf {
        let name = match extension {
            "kh" => "main.kh".to_owned(),
            other => format!("main.macro.{other}"),
        };
        self.root.join("app/src").join(name)
    }
    fn resolve_with(&self, compiler: &str) -> Result<PackageSnapshot, Diagnostic> {
        resolve(
            &self.root,
            &self.root.join("app"),
            &BuildIdentity::new(compiler, TargetProfile::Reference).unwrap(),
            &PackageLimits::default(),
        )
    }
    fn resolve(&self) -> Result<PackageSnapshot, Diagnostic> {
        self.resolve_with(&self.compiler)
    }
    fn rejected(&self) -> String {
        self.resolve().expect_err("must be rejected").to_string()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn flip_last_byte(path: &Path) {
    let mut bytes = fs::read(path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(path, bytes).unwrap();
}

#[test]
fn cli_produced_bundle_binds_into_the_lock_and_compiles() {
    let fixture = Fixture::new();
    let snapshot = fixture.resolve().unwrap();
    let derived: Vec<_> = snapshot.derived_modules().collect();
    assert_eq!(derived.len(), 1);
    let module = derived[0];
    let receipt: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.evidence("json")).unwrap()).unwrap();
    assert_eq!(module.package, "app");
    assert_eq!(module.module, "main");
    assert_eq!(module.receipt_path, "app/src/main.macro.json");
    assert_eq!(module.generator, "khan-macros-1");
    assert_eq!(module.compiler_sha256, fixture.compiler);
    assert_eq!(module.isolation, "observed-bwrap");
    assert_eq!(
        module.worker_sha256.as_deref(),
        Some(fixture.worker.as_str())
    );
    assert_eq!(module.bwrap_sha256.as_deref(), Some(fixture.bwrap.as_str()));
    assert_eq!(module.seed, Some(7));
    assert_eq!(module.inputs.len(), 1);
    assert_eq!(module.inputs[0].name, "ten");
    assert_eq!(module.inputs[0].kind, "tokens");
    assert_eq!(module.inputs[0].sha256, sha256_hex(TEN));
    assert!(module.inputs[0].used);
    assert_eq!(module.source_sha256, sha256_hex(ORIGINAL.as_bytes()));
    assert_eq!(module.source_sha256, receipt["source_sha256"]);
    assert_eq!(module.request_sha256, receipt["request_sha256"]);
    assert_eq!(module.expanded_sha256, receipt["expanded_sha256"]);
    assert_eq!(
        module.bundle_sha256,
        receipt["derived_source_bundle_sha256"]
    );
    assert_eq!(
        module.receipt_sha256,
        sha256_hex(&fs::read(fixture.evidence("json")).unwrap())
    );

    let lock = std::str::from_utf8(snapshot.lock_bytes()).unwrap();
    let generated = lock
        .lines()
        .find(|l| l.starts_with("generated\tapp\tmain\t"))
        .expect("lock binds the generated module");
    for bound in [
        &module.receipt_sha256,
        &module.bundle_sha256,
        &module.compiler_sha256,
        &module.request_sha256,
        &module.source_sha256,
        &module.expanded_sha256,
        &module.span_map_sha256,
        &module.manifest_sha256,
        &fixture.worker,
        &fixture.bwrap,
    ] {
        assert!(generated.contains(bound.as_str()), "{generated}");
    }
    assert!(generated.contains("\t7\t"));
    assert!(generated.ends_with("\tnot-executed-by-this-engine"));
    assert!(lock.contains(&format!(
        "grant\tapp\tmain\tten\ttokens\t{}\tused\n",
        sha256_hex(TEN)
    )));
    // The four sidecars are captured as evidence next to manifest and source.
    for extension in ["json", "request.bin", "map.bin", "manifest.txt"] {
        assert!(
            snapshot
                .files()
                .iter()
                .any(|f| f.path() == fixture.evidence(extension)
                    && f.kind() == khan::package::InputKind::Evidence),
            "{extension}"
        );
    }
    snapshot.verify_unchanged().unwrap();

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
}

#[test]
fn every_evidence_artifact_is_bound_exactly() {
    for (extension, code) in [
        ("kh", "P207"),
        ("request.bin", "P207"),
        ("map.bin", "P207"),
        ("manifest.txt", "P207"),
    ] {
        let fixture = Fixture::new();
        flip_last_byte(&fixture.evidence(extension));
        let message = fixture.rejected();
        assert!(message.contains(code), "{extension}: {message}");
        assert!(message.contains("differ"), "{extension}: {message}");
    }
}

#[test]
fn any_receipt_change_invalidates_the_lock_and_cache_key() {
    let fixture = Fixture::new();
    let before = fixture.resolve().unwrap();
    let lock = before.lock_bytes().to_vec();
    let key = before.cache_key().to_owned();
    let mut receipt: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.evidence("json")).unwrap()).unwrap();
    // Only prose the package does not otherwise interpret: the receipt bytes are
    // still part of the identity.
    receipt["compiler_witness"] = "edited witness text".into();
    fs::write(
        fixture.evidence("json"),
        serde_json::to_vec_pretty(&receipt).unwrap(),
    )
    .unwrap();
    let after = fixture.resolve().unwrap();
    assert_ne!(after.lock_bytes(), lock.as_slice());
    assert_ne!(after.cache_key(), key);
    assert!(
        after
            .validate_lock_bytes(&lock)
            .unwrap_err()
            .to_string()
            .contains("P205")
    );
}

#[test]
fn rewriting_a_bound_artifact_after_resolution_is_detected() {
    let fixture = Fixture::new();
    let snapshot = fixture.resolve().unwrap();
    snapshot.verify_unchanged().unwrap();
    flip_last_byte(&fixture.evidence("request.bin"));
    let message = snapshot.verify_unchanged().unwrap_err().to_string();
    assert!(message.contains("P202"), "{message}");
}

#[test]
fn undeclared_or_changed_generator_authority_is_rejected() {
    let ten = format!("tokens:{}", sha256_hex(TEN));
    let other = sha256_hex(b"other");
    let cases: Vec<(&str, Option<String>, &str)> = vec![
        ("main.seed", Some("\"8\"".into()), "seed"),
        ("main.seed", Some("\"none\"".into()), "seed"),
        ("main.seed", None, "requires explicit"),
        ("main.generator", None, "requires explicit"),
        (
            "main.generator",
            Some("\"khan-macros-2\"".into()),
            "generator",
        ),
        ("main.isolation", None, "requires explicit"),
        (
            "main.isolation",
            Some("\"none\"".into()),
            "pin worker and bwrap",
        ),
        ("main.limits", None, "requires explicit"),
        (
            "main.limits",
            Some("\"huge\"".into()),
            "default macro budgets",
        ),
        (
            "main.worker",
            Some(format!("\"{other}\"")),
            "pinned reviewed identity",
        ),
        (
            "main.bwrap",
            Some(format!("\"{other}\"")),
            "pinned reviewed identity",
        ),
        ("main.worker", None, "pin worker and bwrap"),
        // Dropping the only input grant makes the consumed input undeclared.
        ("main.input.ten", None, "undeclared input ten"),
        (
            "main.input.ten",
            Some(format!("main.input.ten = \"octets:{}\"", sha256_hex(TEN))),
            "granted kind/digest",
        ),
        (
            "main.input.ten",
            Some(format!("main.input.ten = \"tokens:{other}\"")),
            "granted kind/digest",
        ),
    ];
    for (key, replacement, expected) in cases {
        let fixture = Fixture::new();
        let replacement = replacement.map(|r| {
            if r.starts_with("main.") {
                r
            } else {
                format!("{key} = {r}")
            }
        });
        fixture.regrant(key, replacement.as_deref());
        let message = fixture.rejected();
        assert!(
            message.contains("P208"),
            "{key} -> {replacement:?}: {message}"
        );
        assert!(
            message.contains(expected),
            "{key} -> {replacement:?}: {message}"
        );
    }
    // A grant with no matching input in the request is also authority the
    // evidence does not use.
    let fixture = Fixture::new();
    fixture.write_manifest(&format!(
        "{}main.input.extra = \"{ten}\"\n",
        fixture.grants()
    ));
    assert!(fixture.rejected().contains("granted input extra"));
    // Grants cannot name a module that is not declared as generated.
    let fixture = Fixture::new();
    fixture.write_manifest(&format!("{}main2.seed = \"1\"\n", fixture.grants()));
    let message = fixture.rejected();
    assert!(message.contains("P208"), "{message}");
}

#[test]
fn malformed_declarations_fail_closed_as_manifest_errors() {
    for tables in [
        "[generated]\nmain = \"src/main.json\"\n",
        "[generated]\nmissing = \"src/main.macro.json\"\n",
        "[generated]\nmain = \"../main.macro.json\"\n",
        "[grants]\nmain.seed = \"1\"\n",
    ] {
        let fixture = Fixture::new();
        fixture.write_manifest(tables);
        let message = fixture.rejected();
        assert!(
            ["P201", "P202", "P208"]
                .iter()
                .any(|code| message.contains(code)),
            "{tables}: {message}"
        );
    }
}

#[test]
fn compiler_profile_and_source_identity_are_bound() {
    let fixture = Fixture::new();
    let other = sha256_hex(b"another compiler");
    let message = fixture.resolve_with(&other).unwrap_err().to_string();
    assert!(
        message.contains("P207") && message.contains("re-expand"),
        "{message}"
    );

    // The receipt names the expanded file; another declared path is refused.
    let fixture = Fixture::new();
    fs::copy(
        fixture.evidence("kh"),
        fixture.root.join("app/src/other.kh"),
    )
    .unwrap();
    let grants = fixture
        .grants()
        .replace(
            "main = \"src/main.macro.json\"",
            "other = \"src/main.macro.json\"",
        )
        .replace("\nmain.", "\nother.");
    fixture.write_manifest(&format!("other = \"src/other.kh\"\n{grants}"));
    let message = fixture.rejected();
    assert!(
        message.contains("P207") && message.contains("expanded source file"),
        "{message}"
    );

    // The request's language profile must be the package's profile.
    let fixture = Fixture::new();
    let manifest = fs::read_to_string(fixture.root.join("app/Khan.toml")).unwrap();
    fs::write(
        fixture.root.join("app/Khan.toml"),
        manifest.replace(
            "schema_version = 2\n",
            "schema_version = 3\nlanguage_profile = \"row-effects-experiment-0\"\n",
        ),
    )
    .unwrap();
    let message = fixture.rejected();
    assert!(
        message.contains("P207") && message.contains("profile"),
        "{message}"
    );
}

#[test]
fn receipt_that_authorizes_publication_or_escapes_its_directory_is_rejected() {
    let fixture = Fixture::new();
    let mut receipt: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.evidence("json")).unwrap()).unwrap();
    receipt["publication_authorized"] = true.into();
    fs::write(
        fixture.evidence("json"),
        serde_json::to_vec(&receipt).unwrap(),
    )
    .unwrap();
    let message = fixture.rejected();
    assert!(
        message.contains("P208") && message.contains("publication"),
        "{message}"
    );

    let fixture = Fixture::new();
    let mut receipt: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.evidence("json")).unwrap()).unwrap();
    receipt["request"] = "../outside.bin".into();
    fs::write(
        fixture.evidence("json"),
        serde_json::to_vec(&receipt).unwrap(),
    )
    .unwrap();
    let message = fixture.rejected();
    assert!(
        message.contains("P207") && message.contains("sibling"),
        "{message}"
    );

    let fixture = Fixture::new();
    let mut receipt: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.evidence("json")).unwrap()).unwrap();
    receipt["surprise"] = 1.into();
    fs::write(
        fixture.evidence("json"),
        serde_json::to_vec(&receipt).unwrap(),
    )
    .unwrap();
    assert!(fixture.rejected().contains("unknown or missing fields"));
}

#[test]
fn failed_worker_leaves_no_bundle_so_the_package_cannot_resolve() {
    let fixture = Fixture::new();
    for extension in [
        "kh",
        "macro.json",
        "macro.request.bin",
        "macro.map.bin",
        "macro.manifest.txt",
    ] {
        fs::remove_file(fixture.root.join("app/src/main").with_extension(extension)).unwrap();
    }
    let review = fixture.root.join("gen/identity.json");
    let mut identity: serde_json::Value =
        serde_json::from_slice(&fs::read(&review).unwrap()).unwrap();
    identity["worker"]["binary"]["sha256"] = "0".repeat(64).into();
    fs::write(&review, serde_json::to_vec(&identity).unwrap()).unwrap();
    let output = fixture.expand(&review, &fixture.root.join("app/src/main.kh"), "7", true);
    assert!(!output.status.success());
    for extension in [
        "kh",
        "macro.json",
        "macro.request.bin",
        "macro.map.bin",
        "macro.manifest.txt",
    ] {
        assert!(
            !fixture
                .root
                .join("app/src/main")
                .with_extension(extension)
                .exists()
        );
    }
    assert!(fixture.rejected().contains("P202"));
}

/// Library-built bundle in the CLI's exact format, for facts the CLI cannot
/// produce: unisolated expansion and non-default budgets.
fn write_bundle(root: &Path, compiler: &str, limits: MacroLimits) {
    let mut request = ExpandRequest::new("main.src.kh", ORIGINAL, compiler);
    request.limits = limits;
    request.seed = Some(7);
    request.inputs.push(
        khan::macros::DeclaredInput::new("ten", InputKind::Tokens, &sha256_hex(TEN), TEN.to_vec())
            .unwrap(),
    );
    let expansion = expand(&request).unwrap();
    let bundle = expansion.source_bundle(&request).unwrap();
    let manifest = expansion.manifest();
    let src = root.join("app/src");
    fs::write(src.join("main.kh"), bundle.expanded()).unwrap();
    fs::write(src.join("main.macro.map.bin"), bundle.span_map_bytes()).unwrap();
    fs::write(src.join("main.macro.request.bin"), bundle.request_bytes()).unwrap();
    fs::write(src.join("main.macro.manifest.txt"), bundle.manifest_text()).unwrap();
    let receipt = serde_json::json!({"schema_version":1,"kind":"khan-private-macro-source-bundle","generator":manifest.generator,
        "compiler_sha256":compiler,"source_sha256":manifest.source_sha256,"expanded_sha256":manifest.expanded_sha256,
        "span_map_sha256":manifest.map_sha256,"request_sha256":manifest.request_sha256,"manifest_sha256":sha256_hex(bundle.manifest_text().as_bytes()),
        "derived_source_bundle_sha256":bundle.sha256(),"compiler_witness":"expanded-source-only; bundle captures original derivation",
        "source":"main.kh","span_map":"main.macro.map.bin","request":"main.macro.request.bin","manifest":"main.macro.manifest.txt",
        "compiler_checked":false,"publication_authorized":false,"qualification":"experimental"});
    fs::write(
        src.join("main.macro.json"),
        serde_json::to_vec_pretty(&receipt).unwrap(),
    )
    .unwrap();
}

#[test]
fn library_bundle_matches_the_cli_receipt_shape_and_unisolated_runs_need_an_explicit_grant() {
    let fixture = Fixture::new();
    let cli: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.evidence("json")).unwrap()).unwrap();
    write_bundle(&fixture.root, &fixture.compiler, MacroLimits::default());
    let library: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.evidence("json")).unwrap()).unwrap();
    let keys = |v: &serde_json::Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(&cli), keys(&library));

    // Granted as sandboxed, an in-process (isolation none) bundle is refused.
    let message = fixture.rejected();
    assert!(
        message.contains("P208") && message.contains("isolation none"),
        "{message}"
    );

    // Granting exactly what ran binds it, and the lock records the weaker claim.
    fixture.regrant("main.isolation", Some("main.isolation = \"none\""));
    let tables = fs::read_to_string(fixture.root.join("app/Khan.toml")).unwrap();
    let tables: String = tables
        .lines()
        .filter(|l| !l.starts_with("main.worker") && !l.starts_with("main.bwrap"))
        .map(|l| format!("{l}\n"))
        .collect();
    fs::write(fixture.root.join("app/Khan.toml"), tables).unwrap();
    let snapshot = fixture.resolve().unwrap();
    let module = snapshot.derived_modules().next().unwrap();
    assert_eq!(module.isolation, "none");
    assert_eq!(module.worker_sha256, None);
    assert!(
        std::str::from_utf8(snapshot.lock_bytes())
            .unwrap()
            .contains("\tnone\tnone\tnone\t")
    );
}

#[test]
fn budgets_beyond_the_granted_defaults_are_undeclared_authority() {
    let fixture = Fixture::new();
    let mut limits = MacroLimits::default();
    limits.max_expansions += 1;
    write_bundle(&fixture.root, &fixture.compiler, limits);
    fixture.regrant("main.isolation", Some("main.isolation = \"none\""));
    let manifest = fs::read_to_string(fixture.root.join("app/Khan.toml")).unwrap();
    fs::write(
        fixture.root.join("app/Khan.toml"),
        manifest
            .lines()
            .filter(|l| !l.starts_with("main.worker") && !l.starts_with("main.bwrap"))
            .map(|l| format!("{l}\n"))
            .collect::<String>(),
    )
    .unwrap();
    let message = fixture.rejected();
    assert!(
        message.contains("P208") && message.contains("budgets"),
        "{message}"
    );
}

#[test]
fn locked_cli_lock_check_and_run_use_the_bound_bundle() {
    let fixture = Fixture::new();
    let lock = fixture.root.join("app.lock");
    let cli = |action: &str, extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg(action)
            .arg(fixture.root.join("app"))
            .arg("--workspace")
            .arg(&fixture.root)
            .args(extra)
            .output()
            .unwrap()
    };
    let locked = cli("lock", &["-o", lock.to_str().unwrap()]);
    assert!(locked.status.success(), "{locked:?}");
    let stdout = String::from_utf8(locked.stdout).unwrap();
    assert!(
        stdout.contains("bound macro-derived module main bundle "),
        "{stdout}"
    );
    assert!(
        stdout.contains("isolation observed-bwrap granted inputs 1"),
        "{stdout}"
    );
    let run = cli("run", &["--locked", lock.to_str().unwrap()]);
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"42\n");

    // The locked build refuses a bound artifact that changed after locking.
    flip_last_byte(&fixture.evidence("map.bin"));
    let run = cli("run", &["--locked", lock.to_str().unwrap()]);
    assert!(!run.status.success());
    assert!(run.stdout.is_empty());
    assert!(String::from_utf8_lossy(&run.stderr).contains("P207"));
}

#[test]
fn derived_modules_of_a_dependency_package_are_bound_into_the_root_lock() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.root.join("top/src")).unwrap();
    fs::write(
        fixture.root.join("top/Khan.toml"),
        "schema_version = 2\nname = \"top\"\nversion = \"0.1.0\"\nentry = \"top\"\npublish = false\n[sources]\ntop = \"src/top.kh\"\n[dependencies]\ngen = \"app\"\n",
    )
    .unwrap();
    fs::write(
        fixture.root.join("top/src/top.kh"),
        "module top; fn main(){ 1 println }",
    )
    .unwrap();
    let resolve_top = || {
        resolve(
            &fixture.root,
            &fixture.root.join("top"),
            &BuildIdentity::new(&fixture.compiler, TargetProfile::Reference).unwrap(),
            &PackageLimits::default(),
        )
    };
    let snapshot = resolve_top().unwrap();
    let module = snapshot.derived_modules().next().unwrap();
    assert_eq!(
        (module.package.as_str(), module.module.as_str()),
        ("app", "main")
    );
    assert!(
        std::str::from_utf8(snapshot.lock_bytes())
            .unwrap()
            .contains("generated\tapp\tmain\tapp/src/main.macro.json\t")
    );
    // The dependency's evidence is as binding as the root's.
    flip_last_byte(&fixture.evidence("map.bin"));
    let message = resolve_top().unwrap_err().to_string();
    assert!(message.contains("P207"), "{message}");
}

impl Fixture {
    fn package_cli(&self, action: &str, extra: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg(action)
            .arg(self.root.join("app"))
            .arg("--workspace")
            .arg(&self.root)
            .args(extra)
            .output()
            .unwrap()
    }
    fn lock_path(&self) -> PathBuf {
        self.root.join("app.lock")
    }
    fn identity(&self) -> String {
        self.root.join("gen/identity.json").to_str().unwrap().into()
    }
    /// Rewrite the bundle the way a forger with every digest in hand would: new
    /// expanded bytes and/or manifest text, with the manifest line, receipt digests
    /// and bundle digest all recomputed so every binding check still passes.
    fn forge(&self, expanded: Option<&str>, manifest_edit: impl Fn(&str) -> String) {
        let read = |name: &str| fs::read(self.root.join("app/src").join(name)).unwrap();
        let expanded_old = read("main.kh");
        let expanded_new = expanded.map_or(expanded_old.clone(), |e| e.as_bytes().to_vec());
        let manifest_old = String::from_utf8(read("main.macro.manifest.txt")).unwrap();
        let manifest_new = manifest_edit(
            &manifest_old.replace(&sha256_hex(&expanded_old), &sha256_hex(&expanded_new)),
        );
        let (request, map) = (read("main.macro.request.bin"), read("main.macro.map.bin"));
        let mut bundle = Sha256Bound::new();
        for bytes in [
            request.as_slice(),
            expanded_new.as_slice(),
            map.as_slice(),
            manifest_new.as_bytes(),
        ] {
            bundle.push(bytes);
        }
        let mut receipt: serde_json::Value =
            serde_json::from_slice(&fs::read(self.evidence("json")).unwrap()).unwrap();
        receipt["expanded_sha256"] = sha256_hex(&expanded_new).into();
        receipt["manifest_sha256"] = sha256_hex(manifest_new.as_bytes()).into();
        receipt["derived_source_bundle_sha256"] = bundle.finish().into();
        fs::write(self.evidence("kh"), expanded_new).unwrap();
        fs::write(self.evidence("manifest.txt"), manifest_new).unwrap();
        fs::write(
            self.evidence("json"),
            serde_json::to_vec_pretty(&receipt).unwrap(),
        )
        .unwrap();
    }
}
/// The bundle digest: domain-separated, length-prefixed artifacts.
struct Sha256Bound(Vec<u8>);
impl Sha256Bound {
    fn new() -> Self {
        Self(b"KMXBND\x01\0".to_vec())
    }
    fn push(&mut self, bytes: &[u8]) {
        self.0.extend((bytes.len() as u64).to_le_bytes());
        self.0.extend(bytes);
    }
    fn finish(self) -> String {
        sha256_hex(&self.0)
    }
}

#[test]
fn rederivation_accepts_the_genuine_bundle_and_binds_the_lock() {
    let fixture = Fixture::new();
    let identity = fixture.identity();
    let locked = fixture.package_cli(
        "lock",
        &[
            "--rederive",
            &identity,
            "-o",
            fixture.lock_path().to_str().unwrap(),
        ],
    );
    assert!(locked.status.success(), "{locked:?}");
    let stdout = String::from_utf8(locked.stdout).unwrap();
    assert!(
        stdout.contains("rederived macro-derived module main byte-identical"),
        "{stdout}"
    );
    assert_eq!(
        fs::read(fixture.lock_path()).unwrap(),
        fixture.resolve().unwrap().lock_bytes()
    );
}

#[test]
fn consistent_digest_forgeries_pass_binding_but_fail_rederivation() {
    for (what, expanded, edit) in [
        (
            "forged output",
            Some("module main ; fn main ( ) { 99 println }\n"),
            Box::new(|m: &str| m.to_owned()) as Box<dyn Fn(&str) -> String>,
        ),
        (
            "forged derivation record",
            None,
            Box::new(|m: &str| m.replace("\nevals 1\n", "\nevals 0\n")),
        ),
    ] {
        let fixture = Fixture::new();
        fixture.forge(expanded, &*edit);
        // Every static binding check is satisfied by the rewritten evidence...
        let snapshot = fixture.resolve().unwrap_or_else(|d| panic!("{what}: {d}"));
        snapshot.verify_unchanged().unwrap();
        let plain = fixture.package_cli("lock", &["-o", fixture.lock_path().to_str().unwrap()]);
        assert!(plain.status.success(), "{what}: {plain:?}");
        fs::remove_file(fixture.lock_path()).unwrap();
        // ...and only the independent rederivation refuses it.
        let identity = fixture.identity();
        let checked = fixture.package_cli(
            "lock",
            &[
                "--rederive",
                &identity,
                "-o",
                fixture.lock_path().to_str().unwrap(),
            ],
        );
        assert!(!checked.status.success(), "{what}: {checked:?}");
        let stderr = String::from_utf8_lossy(&checked.stderr);
        assert!(
            stderr.contains("MX622")
                && stderr.contains("differs from the independent rederivation"),
            "{what}: {stderr}"
        );
        assert!(checked.stdout.is_empty(), "{what}");
        assert!(!fixture.lock_path().exists(), "{what}: lock was written");
    }
}

#[test]
fn rederivation_needs_the_right_compiler_a_derived_module_and_the_pinned_worker() {
    let fixture = Fixture::new();
    // A reviewed identity for another compiler cannot vouch for this module.
    let mut review: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.identity()).unwrap()).unwrap();
    review["compiler_sha256"] = "0".repeat(64).into();
    fs::write(fixture.identity(), serde_json::to_vec(&review).unwrap()).unwrap();
    let out = fixture.package_cli("lock", &["--rederive", &fixture.identity()]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("MX602"),
        "{out:?}"
    );

    // A worker pin other than the identity that produced the bundle is refused
    // at binding already; the rederivation checks the fresh run against the pin
    // too (not separately exercised: it needs a second reviewed worker build).
    let fixture = Fixture::new();
    fixture.regrant(
        "main.worker",
        Some(&format!(
            "main.worker = \"{}\"",
            sha256_hex(b"other worker")
        )),
    );
    assert!(fixture.rejected().contains("P208"));

    // --rederive on a package with nothing derived is a usage error, not a pass.
    let fixture = Fixture::new();
    fixture.write_manifest("");
    let out = fixture.package_cli("lock", &["--rederive", &fixture.identity()]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no macro-derived module"));
}

#[test]
fn an_unisolated_library_bundle_rederives_identically_in_the_sandbox() {
    let fixture = Fixture::new();
    write_bundle(&fixture.root, &fixture.compiler, MacroLimits::default());
    fixture.regrant("main.isolation", Some("main.isolation = \"none\""));
    let manifest = fs::read_to_string(fixture.root.join("app/Khan.toml")).unwrap();
    fs::write(
        fixture.root.join("app/Khan.toml"),
        manifest
            .lines()
            .filter(|l| !l.starts_with("main.worker") && !l.starts_with("main.bwrap"))
            .map(|l| format!("{l}\n"))
            .collect::<String>(),
    )
    .unwrap();
    let out = fixture.package_cli("lock", &["--rederive", &fixture.identity()]);
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("byte-identical"));
}

fn identity_of(fixture: &Fixture, worker: &Path, name: &str) -> String {
    let path = fixture.root.join("gen").join(name);
    let output = fixture.cli(&[
        "macro-identity",
        worker.to_str().unwrap(),
        "-o",
        path.to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{output:?}");
    path.to_str().unwrap().into()
}

#[test]
fn a_verifier_with_the_same_worker_bytes_is_not_an_independent_check() {
    let fixture = Fixture::new();
    let copy = fixture.root.join("gen/worker-copy");
    fs::copy(env!("CARGO_BIN_EXE_khan-macro-worker"), &copy).unwrap();
    exec_fixture::wait_until_executable(&copy);
    let same = identity_of(&fixture, &copy, "identity-copy.json");
    let out = fixture.package_cli(
        "lock",
        &[
            "--rederive",
            &fixture.identity(),
            "--rederive-verifier",
            &same,
        ],
    );
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("MX602") && stderr.contains("separately built worker"),
        "{stderr}"
    );
    // A verifier without a primary rederivation is a usage error.
    let out = fixture.package_cli("lock", &["--rederive-verifier", &same]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("P201"));
}

/// Needs a second reviewed worker built from the same source in another path and
/// profile, for example:
/// `CARGO_TARGET_DIR=/tmp/second cargo build --release --bin khan-macro-worker`
/// then `KHAN_SECOND_MACRO_WORKER=/tmp/second/release/khan-macro-worker`.
fn second_worker() -> PathBuf {
    let path = PathBuf::from(
        std::env::var_os("KHAN_SECOND_MACRO_WORKER")
            .expect("set KHAN_SECOND_MACRO_WORKER to a separately built khan-macro-worker"),
    );
    assert!(path.is_absolute() && path.is_file(), "{path:?}");
    assert_ne!(
        fs::read(&path).unwrap(),
        fs::read(env!("CARGO_BIN_EXE_khan-macro-worker")).unwrap(),
        "the second worker must be a different build"
    );
    path
}

#[test]
#[ignore = "needs KHAN_SECOND_MACRO_WORKER, a separately built khan-macro-worker"]
fn two_separately_built_workers_agree_on_the_genuine_bundle() {
    let fixture = Fixture::new();
    let second = identity_of(&fixture, &second_worker(), "identity-second.json");
    let out = fixture.package_cli(
        "lock",
        &[
            "--rederive",
            &fixture.identity(),
            "--rederive-verifier",
            &second,
            "-o",
            fixture.lock_path().to_str().unwrap(),
        ],
    );
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    let second_sha: serde_json::Value =
        serde_json::from_slice(&fs::read(&second).unwrap()).unwrap();
    let second_sha = second_sha["worker"]["binary"]["sha256"].as_str().unwrap();
    assert_ne!(second_sha, fixture.worker);
    assert!(
        stdout.contains(&format!("agreed by separately built worker {second_sha}")),
        "{stdout}"
    );
    assert!(fixture.lock_path().exists());
}

#[test]
#[ignore = "needs KHAN_SECOND_MACRO_WORKER, a separately built khan-macro-worker"]
fn a_primary_rederivation_with_another_worker_build_violates_the_granted_pin() {
    let fixture = Fixture::new();
    let second = identity_of(&fixture, &second_worker(), "identity-second.json");
    // The second build reproduces the bundle byte for byte, yet it is not the
    // worker the package granted, so using it as the primary is refused.
    let out = fixture.package_cli(
        "lock",
        &[
            "--rederive",
            &second,
            "-o",
            fixture.lock_path().to_str().unwrap(),
        ],
    );
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("P208") && stderr.contains("worker other than the granted pin"),
        "{stderr}"
    );
    assert!(!fixture.lock_path().exists());
}

#[test]
#[ignore = "needs KHAN_SECOND_MACRO_WORKER, a separately built khan-macro-worker"]
fn forgeries_also_fail_the_two_worker_check() {
    let fixture = Fixture::new();
    let second = identity_of(&fixture, &second_worker(), "identity-second.json");
    fixture.forge(
        Some("module main ; fn main ( ) { 99 println }\n"),
        |m: &str| m.to_owned(),
    );
    fixture.resolve().expect("binding passes the forgery");
    let out = fixture.package_cli(
        "lock",
        &[
            "--rederive",
            &fixture.identity(),
            "--rederive-verifier",
            &second,
        ],
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("MX622"));
}
