#![cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
use khan::{
    ast::{LoanPathStep, ParameterMode},
    check::LanguageProfile,
    eval::{RunLimits, Value},
    modules::ModuleLimits,
    package::{BuildIdentity, PackageLimits, PackageSnapshot, TargetProfile, resolve},
};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "khan-source-shared-package-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let workspace = Self(path);
        workspace.write("app/Khan.toml", &manifest("app", "dep = \"dep\"\n"));
        workspace.write("dep/Khan.toml", &manifest("dep", ""));
        workspace.install("local", "LocalShared", "LocalWeak");
        workspace
    }
    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn install(&self, family: &str, strong: &str, weak: &str) {
        self.write(
            "dep/src/main.kh",
            &format!(
                r#"module main;
            pub record Boxed {{ pub text Text, pub bytes Bytes, pub marker i64 }}
            pub word make generic [T] where [T Transfer T Share] [T -- {strong}[T]]
                effects [allocation trap] {{ {family}.shared.new[T] }}
            pub fn view(pad i64, in owner {strong}[Boxed])->in owner.payload.text Text effects [] {{
                pad drop owner {family}.shared.payload[Boxed] field.borrow Boxed text in
            }}
            pub fn imported()->i64 effects [] {{999}}
            fn private()->i64 effects [] {{888}}
        "#
            ),
        );
        self.write("app/src/main.kh", &format!(r#"module main; use dep.main as d;
            enum Choice {{ Textual Text, Number i64 }}
            record Node {{ value i64, next {weak}[Node] }}
            record Links {{ strong {strong}[i64], weak {weak}[i64], marker i64 }}
            pub fn relay(pad i64, in owner {strong}[d.Boxed])->in owner.payload.text Text effects [] {{ pad owner d.view }}
            pub fn answer()->i64 effects [allocation trap nontermination-possible] {{
                "héλ" b"\x00\x7f\xff" 29 record.new d.Boxed
                generic.call d.make[d.Boxed] let owner
                9 owner relay let text text text.len text drop
                owner {family}.shared.try_unwrap.match[d.Boxed]
                    {{ let box box field.with d.Boxed bytes in {{ 2 bytes.get }} box field.get d.Boxed marker + box drop }}
                    {{ {family}.shared.drop[d.Boxed] -1000 }} +
                73 enum.new Choice Number {family}.shared.new[Choice]
                {family}.shared.try_unwrap.match[Choice]
                    {{ enum.match Choice {{ Textual {{let value value text.len value drop}} Number {{}} }} }}
                    {{ {family}.shared.drop[Choice] -1000 }} +
                59 {family}.weak.empty[Node] record.new Node {family}.shared.new[Node] let node
                node {family}.shared.payload[Node] let node_view
                node_view field.get Node value
                node_view field.with Node next in {{
                    {family}.weak.upgrade.match[Node] {{ {family}.shared.drop[Node] -1000 }} {{ 2 }}
                }} + node_view drop
                node {family}.shared.try_unwrap.match[Node]
                    {{let item item field.get Node value item drop}}
                    {{{family}.shared.drop[Node] -1000}} + +
                31 {family}.shared.new[i64] let child
                child {family}.shared.downgrade[i64] let observer
                child {family}.shared.retain[i64] observer {family}.weak.retain[i64]
                7 record.new Links {family}.shared.new[Links] let parent
                child {family}.shared.drop[i64]
                parent {family}.shared.payload[Links] let view
                view field.with Links strong in {{ {family}.shared.payload[i64] }}
                view field.with Links weak in {{
                    {family}.weak.upgrade.match[i64]
                        {{let hit hit {family}.shared.payload[i64] hit {family}.shared.drop[i64]}}
                        {{-1000}}
                }} + view drop
                parent {family}.shared.try_unwrap.match[Links]
                    {{let links links field.get Links marker links drop}}
                    {{{family}.shared.drop[Links] -1000}} +
                observer {family}.weak.upgrade.match[i64] {{{family}.shared.drop[i64] -1000}} {{1}} +
                observer {family}.weak.drop[i64] +
            }}
            fn hidden()->i64 effects [] {{777}}
            fn main() effects [allocation trap nontermination-possible host-io] {{answer println}}
        "#));
    }
    fn snapshot(&self, target: TargetProfile) -> Result<PackageSnapshot, khan::Diagnostic> {
        resolve(
            &self.0,
            &self.0.join("app"),
            &BuildIdentity::new(&"a".repeat(64), target).unwrap(),
            &PackageLimits::default(),
        )
    }
    fn cli(&self, action: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg(action)
            .arg(self.0.join("app"))
            .arg("--workspace")
            .arg(&self.0)
            .args(args)
            .output()
            .unwrap()
    }
    fn lock(&self, target: &str) -> PathBuf {
        let path = self.0.join(format!("{target}.lock"));
        let result = self.cli("lock", &["--target", target, "-o", path.to_str().unwrap()]);
        assert!(result.status.success(), "{result:?}");
        path
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn manifest(name: &str, deps: &str) -> String {
    format!(
        "schema_version = 7\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"main\"\npublish = false\nlanguage_profile = \"shared-ownership-experiment-0\"\n[sources]\nmain = \"src/main.kh\"\n[dependencies]\n{deps}"
    )
}
fn limits() -> ModuleLimits {
    ModuleLimits {
        language_profile: LanguageProfile::SharedOwnershipExperiment0,
        ..Default::default()
    }
}

#[test]
fn checked_capture_runs_real_counts_payloads_recursive_weak_edges_and_imported_returned_paths() {
    for (family, strong, weak) in [
        ("local", "LocalShared", "LocalWeak"),
        ("atomic", "AtomicShared", "AtomicWeak"),
    ] {
        let workspace = Workspace::new();
        workspace.install(family, strong, weak);
        let mut snapshot = workspace.snapshot(TargetProfile::Reference).unwrap();
        assert_eq!(snapshot.artifact_abi(), None);
        assert_eq!(
            snapshot.compile(&limits()).unwrap_err().diagnostic.code,
            "P104"
        );
        let package = snapshot.prepare_contract(&limits()).unwrap();
        let answer = package.exported_symbol(package.root(), "answer").unwrap();
        let result =
            khan::eval::execute(package.program(), answer, vec![], &RunLimits::default()).unwrap();
        assert_eq!(result.values, [Value::I64(552)], "{family}");
        for name in ["view", "relay"] {
            let symbol = package
                .symbols()
                .iter()
                .find(|symbol| symbol.name == name)
                .unwrap();
            let signature = &package.program().signatures()[&symbol.internal_name];
            let relation = signature.result_loans[0].as_ref().unwrap();
            assert_eq!(relation.input, 1);
            assert_eq!(relation.mode, ParameterMode::In);
            assert!(matches!(
                relation.path[0],
                LoanPathStep::SharedPayload { .. }
            ));
            assert!(matches!(relation.path[1], LoanPathStep::RecordField(0)));
        }
        assert!(package.exported_symbol(package.root(), "hidden").is_none());
        assert!(
            package
                .exported_symbol(package.root(), "imported")
                .is_none()
        );
        assert!(snapshot.artifact_abi().is_some());
        snapshot.verify_unchanged().unwrap();
        // Fresh arena invocations yield the same prepared contract, not nonce-dependent identities.
        let original = snapshot.lock_bytes().to_vec();
        assert!(String::from_utf8_lossy(&original).starts_with("khan-lock-v8\n"));
        snapshot.compile(&limits()).unwrap();
        snapshot.prepare_contract(&limits()).unwrap();
        assert_eq!(snapshot.lock_bytes(), original);
    }
}

#[test]
fn source_lock_rejects_mutated_contracts_limit_drift_and_stale_imports_without_partial_publication()
{
    let workspace = Workspace::new();
    let mut snapshot = workspace.snapshot(TargetProfile::Reference).unwrap();
    let captured = snapshot.lock_bytes().to_vec();
    snapshot.prepare_contract(&limits()).unwrap();
    let prepared = snapshot.lock_bytes().to_vec();
    let key = snapshot.cache_key().to_owned();
    assert_eq!(
        snapshot.validate_lock_bytes(&captured).unwrap_err().code,
        "P205"
    );
    for index in [0, prepared.len() / 2, prepared.len() - 1] {
        let mut forged = prepared.clone();
        forged[index] ^= 1;
        assert_eq!(
            snapshot.validate_lock_bytes(&forged).unwrap_err().code,
            "P205"
        );
    }
    let mut changed = limits();
    changed.max_total_tokens -= 1;
    assert_eq!(
        snapshot.compile(&changed).unwrap_err().diagnostic.code,
        "P104"
    );
    assert_eq!(
        snapshot
            .prepare_contract(&changed)
            .unwrap_err()
            .diagnostic
            .code,
        "P104"
    );
    assert_eq!(snapshot.lock_bytes(), prepared);
    assert_eq!(snapshot.cache_key(), key);
    workspace.write(
        "dep/src/main.kh",
        "module main; pub fn imported()->i64 effects [] {1000}",
    );
    assert_eq!(snapshot.verify_unchanged().unwrap_err().code, "P202");
    // Compilation still uses the immutable capture, never substituted dependency bytes.
    snapshot.compile(&limits()).unwrap();
}

#[test]
fn old_manifests_dependency_profile_mismatch_unused_invalid_bodies_and_scoped_escape_stay_closed() {
    let workspace = Workspace::new();
    for schema in 1..=6 {
        workspace.write(
            "app/Khan.toml",
            &manifest("app", "dep = \"dep\"\n")
                .replace("schema_version = 7", &format!("schema_version = {schema}")),
        );
        assert!(workspace.snapshot(TargetProfile::Reference).is_err());
    }
    workspace.write("app/Khan.toml", &manifest("app", "dep = \"dep\"\n"));
    workspace.write(
        "dep/Khan.toml",
        &manifest("dep", "")
            .replace("schema_version = 7", "schema_version = 6")
            .replace(
                "shared-ownership-experiment-0",
                "returned-loans-experiment-0",
            ),
    );
    assert_eq!(
        workspace
            .snapshot(TargetProfile::Reference)
            .unwrap_err()
            .code,
        "P104"
    );
    workspace.write("dep/Khan.toml", &manifest("dep", "leaf = \"leaf\"\n"));
    workspace.write(
        "leaf/Khan.toml",
        &manifest("leaf", "")
            .replace("schema_version = 7", "schema_version = 6")
            .replace(
                "shared-ownership-experiment-0",
                "returned-loans-experiment-0",
            ),
    );
    workspace.write("leaf/src/main.kh", "module main;");
    assert_eq!(
        workspace
            .snapshot(TargetProfile::Reference)
            .unwrap_err()
            .code,
        "P104"
    );
    workspace.write("dep/Khan.toml", &manifest("dep", ""));
    for invalid in [
        "module main; fn unused(in owner LocalShared[i64]) effects [] {owner local.shared.drop[i64]} fn main() effects [] {}",
        "module main; fn unused(in owner LocalShared[i64])->LocalShared[i64] effects [trap nontermination-possible] {owner unused} fn main() effects [] {}",
        "module main; fn escape()->Text effects [allocation trap] {\"scoped\" local.shared.new[Text] let owner owner local.shared.payload[Text]} fn main() effects [] {}",
    ] {
        workspace.write("app/src/main.kh", invalid);
        let mut snapshot = workspace.snapshot(TargetProfile::Reference).unwrap();
        let capture = snapshot.lock_bytes().to_vec();
        let key = snapshot.cache_key().to_owned();
        let failure = snapshot.prepare_contract(&limits()).unwrap_err();
        assert_eq!(failure.source_id.as_deref(), Some("app/src/main.kh"));
        assert!(snapshot.prepare_lock_contract(&limits()).is_err());
        assert_eq!(snapshot.lock_bytes(), capture);
        assert_eq!(snapshot.cache_key(), key);
        assert_eq!(snapshot.artifact_abi(), None);
    }
}

#[test]
fn shared_contract_failure_keeps_capture_atomic_and_unsupported_wasm_never_gains_authority() {
    let workspace = Workspace::new();
    let mut wasm = workspace.snapshot(TargetProfile::Wasm).unwrap();
    let captured = wasm.lock_bytes().to_vec();
    assert_eq!(
        wasm.prepare_contract(&limits())
            .unwrap_err()
            .diagnostic
            .code,
        "P104"
    );
    assert_eq!(wasm.lock_bytes(), captured);
    assert_eq!(wasm.artifact_abi(), None);
    let package_limits = PackageLimits {
        max_lock_bytes: 2048,
        ..Default::default()
    };
    let mut bounded = resolve(
        &workspace.0,
        &workspace.0.join("app"),
        &BuildIdentity::new(&"a".repeat(64), TargetProfile::Reference).unwrap(),
        &package_limits,
    )
    .unwrap();
    let capture = bounded.lock_bytes().to_vec();
    let key = bounded.cache_key().to_owned();
    assert_eq!(
        bounded
            .prepare_contract(&limits())
            .unwrap_err()
            .diagnostic
            .code,
        "P200"
    );
    assert_eq!(bounded.lock_bytes(), capture);
    assert_eq!(bounded.cache_key(), key);
}

#[test]
fn actual_locked_reference_and_native_llvm_mlir_packages_keep_root_visibility_and_values() {
    for (family, strong, weak) in [
        ("local", "LocalShared", "LocalWeak"),
        ("atomic", "AtomicShared", "AtomicWeak"),
    ] {
        let workspace = Workspace::new();
        workspace.install(family, strong, weak);
        let reference = workspace.lock("reference");
        let run = workspace.cli("run", &["--locked", reference.to_str().unwrap()]);
        assert!(run.status.success(), "{run:?}");
        assert_eq!(run.stdout, b"552\n");
        for hidden in ["hidden", "imported", "d.imported", "private"] {
            assert!(
                !workspace
                    .cli(
                        "run",
                        &[
                            "--locked",
                            reference.to_str().unwrap(),
                            "--function",
                            hidden
                        ]
                    )
                    .status
                    .success()
            );
        }
        for target in ["native-llvm", "native-mlir"] {
            let lock = workspace.lock(target);
            let output = workspace.0.join(format!("{target}.bin"));
            let build = workspace.cli(
                "build",
                &[
                    "--locked",
                    lock.to_str().unwrap(),
                    "--target",
                    target,
                    "-o",
                    output.to_str().unwrap(),
                ],
            );
            assert!(build.status.success(), "{build:?}");
            let result = Command::new(output).output().unwrap();
            assert!(result.status.success(), "{result:?}");
            assert_eq!(result.stdout, b"552\n");
        }
        let output = workspace.0.join("forbidden.h");
        let native = workspace.0.join("native-llvm.lock");
        let rejected = workspace.cli(
            "build",
            &[
                "--locked",
                native.to_str().unwrap(),
                "--target",
                "native-llvm",
                "--emit",
                "c-header",
                "--export",
                "answer=answer",
                "-o",
                output.to_str().unwrap(),
            ],
        );
        assert!(!rejected.status.success());
        assert!(!output.exists());
        let wasm = workspace.0.join("forbidden.lock");
        assert!(
            !workspace
                .cli(
                    "lock",
                    &["--target", "wasm32-web", "-o", wasm.to_str().unwrap()]
                )
                .status
                .success()
        );
        assert!(!wasm.exists());
        assert!(
            !workspace
                .cli("lock", &["--target", "gpu", "-o", wasm.to_str().unwrap()])
                .status
                .success()
        );
    }
}

#[test]
fn checked_jit_preparation_preserves_scalar_entry_boundary_and_original_package_root() {
    let jit = khan::jit::ScalarJit::load_pinned_local_llvm().unwrap();
    for (family, strong, weak) in [
        ("local", "LocalShared", "LocalWeak"),
        ("atomic", "AtomicShared", "AtomicWeak"),
    ] {
        let workspace = Workspace::new();
        workspace.install(family, strong, weak);
        let mut snapshot = workspace.snapshot(TargetProfile::CheckedJit).unwrap();
        let package = snapshot.prepare_contract(&limits()).unwrap();
        let function = jit.compile_package(&package, "answer").unwrap();
        for _ in 0..2 {
            let result = function.run(&[], &RunLimits::default()).unwrap();
            assert_eq!(result.values, [Value::I64(552)]);
            assert_eq!(result.live_buffer_bytes, 0);
        }
        for entry in ["hidden", "imported", "d.imported", "private", "relay"] {
            assert!(jit.compile_package(&package, entry).is_err(), "{entry}");
        }
        let answer = package.exported_symbol(package.root(), "answer").unwrap();
        assert!(jit.compile(package.program(), answer).is_err());
    }
}

#[test]
fn exported_joint_owned_cases_mutable_poststates_and_borrowed_result_gaps_remain_checked() {
    let workspace = Workspace::new();
    workspace.write("dep/src/main.kh", "module main;");
    workspace.write(
        "app/src/main.kh",
        r#"module main;
        pub enum Choice { Empty i64, Full Text }
        pub record Box { item Choice, sibling LocalWeak[i64] }
        pub fn pair(flag bool, in left LocalShared[i64], gap i64, in right LocalShared[i64])
            ->(i64,LocalShared[i64],LocalShared[i64]) effects [trap] {
            gap flag if {left local.shared.retain[i64] right local.shared.retain[i64]}
                else {right local.shared.retain[i64] left local.shared.retain[i64]}
        }
        pub fn replace(inout box Box, take incoming Choice) effects [] {
            box field.take Box item drop incoming box field.init Box item
        }
        pub fn views(pad i64, in owner LocalShared[Choice])
            ->(i64,in owner.payload Choice,i64,in owner.payload Choice) effects [] {
            pad owner local.shared.payload[Choice] pad owner local.shared.payload[Choice]
        }
        pub fn answer()->i64 effects [allocation trap] {
            11 local.shared.new[i64] let left 22 local.shared.new[i64] let right
            false left 9 right pair let pair_right let pair_left
            pair_right local.shared.payload[i64] + pair_left local.shared.payload[i64] +
            pair_right local.shared.drop[i64] pair_left local.shared.drop[i64]
            left local.shared.drop[i64] right local.shared.drop[i64]
            0 enum.new Choice Empty local.weak.empty[i64] record.new Box let box
            box "updated" enum.new Choice Full replace
            box field.take Box item enum.match Choice {Empty {} Full {text.len}} +
            box drop
            "joint" enum.new Choice Full local.shared.new[Choice] let owner
            3 owner views let view_right drop let view_left drop
            view_left enum.match Choice {Empty {} Full {text.len}} +
            view_right enum.match Choice {Empty {} Full {text.len}} +
            view_left drop view_right drop
            owner local.shared.drop[Choice]
        }
        fn main() effects [] {}
    "#,
    );
    let mut snapshot = workspace.snapshot(TargetProfile::Reference).unwrap();
    let package = snapshot.prepare_contract(&limits()).unwrap();
    let answer = package.exported_symbol(package.root(), "answer").unwrap();
    assert_eq!(
        khan::eval::execute(package.program(), answer, vec![], &Default::default())
            .unwrap()
            .values,
        [Value::I64(59)]
    );
    let pair = package.exported_symbol(package.root(), "pair").unwrap();
    let proofs = package.program().resource_ir().functions()[pair].certificate();
    let mut relations = std::collections::BTreeSet::new();
    for exit in proofs.exit_summaries() {
        let [left, right] = exit.source_owned_results.as_slice() else {
            panic!("joint owner pair")
        };
        assert_eq!((left.result_ordinal(), right.result_ordinal()), (1, 2));
        relations.insert((
            left.input_dependencies().to_vec(),
            right.input_dependencies().to_vec(),
        ));
    }
    assert_eq!(
        relations,
        std::collections::BTreeSet::from([(vec![1], vec![3]), (vec![3], vec![1])])
    );
    let views = package.exported_symbol(package.root(), "views").unwrap();
    let borrowed_ordinals = package.program().signatures()[views]
        .result_loans
        .iter()
        .enumerate()
        .filter_map(|(ordinal, relation)| relation.as_ref().map(|_| ordinal))
        .collect::<Vec<_>>();
    assert_eq!(borrowed_ordinals, [1, 3]);
    for exit in package.program().resource_ir().functions()[views]
        .certificate()
        .exit_summaries()
    {
        let [first, second] = exit.source_returned_borrows.as_slice() else {
            panic!("joint borrowed pair")
        };
        assert_eq!((first.input_ordinal(), second.input_ordinal()), (1, 1));
        assert_eq!(first.shape(), second.shape());
    }
    snapshot.compile(&limits()).unwrap();
}
