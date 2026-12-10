//! Executes the rule-to-fixture gate (`verification/check_rule_fixtures.py`) against the real index,
//! dossier and sources, and proves it rejects a doctored index. The gate itself, not this file,
//! owns the correspondence rules; this test only ties it into `cargo test`.
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

fn gate(index: Option<&Path>) -> Output {
    let mut command = Command::new("python3");
    command
        .arg(Path::new(ROOT).join("verification/check_rule_fixtures.py"))
        .current_dir(ROOT);
    if let Some(index) = index {
        command.arg("--index").arg(index);
    }
    command
        .output()
        .expect("python3 is required for the rule-to-fixture gate")
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("khan-rule-fixture-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Scratch(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn index() -> Value {
    serde_json::from_slice(
        &std::fs::read(Path::new(ROOT).join("verification/rule-fixture-index.json")).unwrap(),
    )
    .unwrap()
}

/// verification/README.md: the checked-in index and dossier pass, every specification rule row is
/// indexed, the report is tested and not-qualified, and unresolved findings keep the release gate shut.
#[test]
fn rule_fixture_gate_accepts_the_checked_in_index_and_reports_release_blockers() {
    let output = gate(None);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["kind"], "khan-rule-fixture-gate");
    assert_eq!(report["claim_class"], "tested");
    assert_eq!(report["qualification"], "not-qualified");
    assert_eq!(report["publication_authorized"], false);
    assert_eq!(report["index"]["by_family"]["model-rule"], 23);
    assert_eq!(report["index"]["by_family"]["cleanup"], 1);
    assert_eq!(report["index"]["by_family"]["operation"], 20);
    assert_eq!(report["index"]["by_family"]["diagnostic"], 13);
    assert_eq!(report["dossier"]["release_ready"], false);
    assert_eq!(
        report["dossier"]["independent_signature_authenticated"],
        false
    );
    assert!(
        !report["dossier"]["release_blockers"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let release = Command::new("python3")
        .arg(Path::new(ROOT).join("verification/check_rule_fixtures.py"))
        .arg("--release")
        .current_dir(ROOT)
        .output()
        .unwrap();
    assert!(!release.status.success());
    let stderr = String::from_utf8_lossy(&release.stderr);
    assert!(
        stderr.contains("unresolved findings are release blockers"),
        "{stderr}"
    );
    assert!(
        stderr.contains("independent reviewer signature is absent"),
        "{stderr}"
    );
}

/// A fixture that names a missing test, a removed rule entry and a stale pinned proof digest each
/// fail the gate with a specific reason.
#[test]
fn rule_fixture_gate_rejects_missing_fixture_missing_rule_and_stale_proof_identity() {
    let scratch = Scratch::new("doctored");
    let run = |name: &str, edit: &dyn Fn(&mut Value), expected: &str| {
        let mut doctored = index();
        edit(&mut doctored);
        let path = scratch.0.join(format!("{name}.json"));
        std::fs::write(&path, serde_json::to_vec(&doctored).unwrap()).unwrap();
        let output = gate(Some(&path));
        assert!(!output.status.success(), "{name} must be rejected");
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(stderr.contains(expected), "{name}: {stderr}");
    };
    run(
        "missing-fixture",
        &|index| index["rules"][1]["fixtures"][0]["test"] = "no_such_fixture".into(),
        "no executable #[test] function with that name",
    );
    run(
        "missing-rule",
        &|index| {
            index["rules"].as_array_mut().unwrap().remove(6);
        },
        "has no index entry",
    );
    run(
        "stale-proof",
        &|index| index["proof_identity"]["proofs/OwnerLoans.lean"] = "0".repeat(64).into(),
        "stale proof identity: proofs/OwnerLoans.lean",
    );
}
