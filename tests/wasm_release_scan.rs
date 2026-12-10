//! Consolidated release-artifact scan (P009-T02): real artifacts of every implemented Wasm profile pass, and every injected
//! defect class is rejected with its code. The corpus is produced by `web/abi/release-mutants.mjs` from the production
//! compiler, so the JavaScript scan (`web/test/wasm-release-scan.test.mjs`) and this Rust scan read the same mutants.
use khan::wasm_features::{
    CUSTOM_SECTIONS, ScanOptions, error_table_json, profile_pins, release_scan,
};
use serde_json::Value;
use std::{collections::BTreeSet, fs, path::PathBuf, process::Command, sync::LazyLock};

struct Case {
    id: String,
    defect: String,
    expect: Option<String>,
    release: bool,
    host_paths: Vec<String>,
    wasm: Vec<u8>,
    manifest: Value,
}

static CORPUS: LazyLock<Vec<Case>> = LazyLock::new(|| {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let out = root.join(format!(
        "target/wasm-release-scan-tests/{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&out);
    let run = Command::new("node")
        .arg(root.join("web/abi/release-mutants.mjs"))
        .args(["--khan", env!("CARGO_BIN_EXE_khan"), "--out"])
        .arg(&out)
        .output()
        .expect("node runs");
    assert!(
        run.status.success(),
        "corpus generation failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let index: Value = serde_json::from_slice(&fs::read(out.join("index.json")).unwrap()).unwrap();
    index["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["engines"].as_array().unwrap().iter().any(|e| e == "rust"))
        .map(|c| Case {
            id: c["id"].as_str().unwrap().to_owned(),
            defect: c["defect"].as_str().unwrap().to_owned(),
            expect: c["expect"].as_str().map(str::to_owned),
            release: c["release"].as_bool().unwrap(),
            host_paths: c["host_paths"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p.as_str().unwrap().to_owned())
                .collect(),
            wasm: fs::read(out.join(c["wasm"].as_str().unwrap())).unwrap(),
            manifest: serde_json::from_slice(
                &fs::read(out.join(c["manifest"].as_str().unwrap())).unwrap(),
            )
            .unwrap(),
        })
        .collect()
});

fn scan(case: &Case) -> Result<khan::wasm_features::ScanReport, String> {
    release_scan(
        &case.wasm,
        &case.manifest,
        &ScanOptions {
            release: case.release,
            host_paths: case.host_paths.clone(),
        },
    )
}

#[test]
fn every_injected_defect_is_rejected_with_its_code_and_every_clean_artifact_passes() {
    let mut rejected = BTreeSet::new();
    let mut accepted = 0;
    for case in CORPUS.iter() {
        let result = scan(case);
        match &case.expect {
            None => {
                result.unwrap_or_else(|e| panic!("{}: clean artifact rejected: {e}", case.id));
                accepted += 1;
            }
            Some(code) => {
                let error = result
                    .err()
                    .unwrap_or_else(|| panic!("{}: defect accepted", case.id));
                assert!(
                    error.starts_with(&format!("{code}:")),
                    "{}: expected {code}, got {error}",
                    case.id
                );
                rejected.insert((case.defect.clone(), code.clone()));
            }
        }
    }
    let codes: BTreeSet<&str> = rejected.iter().map(|(_, c)| c.as_str()).collect();
    assert_eq!(
        codes,
        BTreeSet::from([
            "F020", "F021", "F022", "F023", "F024", "F025", "F026", "F027"
        ])
    );
    assert!(rejected.len() >= 30, "defect classes: {}", rejected.len());
    assert!(accepted >= 20, "clean controls: {accepted}");
}

#[test]
fn every_implemented_profile_and_feature_set_has_clean_and_mutated_coverage() {
    let pins = profile_pins();
    let mut expected = BTreeSet::new();
    let shared_available = std::env::var_os("KHAN_SHARED_FIXTURES").is_some();
    for (abi, profile) in pins["profiles"].as_object().unwrap() {
        if profile["kind"] == "shared" && !shared_available {
            continue;
        }
        for feature in profile["feature_sets"].as_object().unwrap().keys() {
            expected.insert(format!("{abi}/{feature}"));
        }
    }
    for kind in [
        "clean-release",
        "memory-maximum-above-ceiling",
        "extra-function-export",
        "start-section",
    ] {
        let covered: BTreeSet<String> = CORPUS
            .iter()
            .filter(|c| c.defect == kind)
            .map(|c| {
                format!(
                    "{}/{}",
                    c.manifest["abi_version"].as_str().unwrap(),
                    c.manifest["feature_set"].as_str().unwrap()
                )
            })
            .collect();
        // The shared Atomic profile carries its TLS initializer as a start section, so it has no start-section defect to inject.
        let mut want = expected.clone();
        if kind == "start-section" {
            want.remove("khan-shared-wasm32-checked-atomic-v1/atomics-bulk-memory");
        }
        assert_eq!(covered, want, "{kind}");
    }
    assert_eq!(expected.len(), if shared_available { 13 } else { 11 });
}

#[test]
fn the_loader_gate_does_not_require_pinned_presence_but_the_release_gate_does() {
    let find = |id: &str| CORPUS.iter().find(|c| c.id == id).unwrap();
    assert!(scan(find("scalar-mvp:fixed-export-missing-loader")).is_ok());
    let release = scan(find("scalar-mvp:fixed-export-missing-release")).unwrap_err();
    assert!(release.starts_with("F020:"), "{release}");
    assert!(scan(find("scalar-mvp:build-directory-control")).is_ok());
    assert!(
        scan(find("scalar-mvp:build-directory-in-artifact"))
            .unwrap_err()
            .starts_with("F022:")
    );
}

#[test]
fn scalar_artifacts_pass_only_codes_from_the_shared_error_table() {
    let clean = CORPUS
        .iter()
        .find(|c| c.id == "scalar-mvp:clean-release")
        .unwrap();
    let report = scan(clean).unwrap();
    assert!(report.fail_codes.contains(&1), "{:?}", report.fail_codes);
    let table: Value = serde_json::from_str(error_table_json()).unwrap();
    let abi: BTreeSet<i64> = table["errors"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["origin"] != "binding")
        .map(|r| r["code"].as_i64().unwrap())
        .collect();
    assert!(report.fail_codes.is_subset(&abi));
}

#[test]
fn pins_record_the_embedded_error_table_the_lifecycle_and_the_custom_section_allowlist() {
    let pins = profile_pins();
    assert_eq!(
        pins["error_table_sha256"].as_str().unwrap(),
        khan::digest::sha256_hex(error_table_json().as_bytes())
    );
    assert_eq!(
        pins["lifecycle"]["states"],
        serde_json::json!(["ready", "executing", "poisoned", "disposed"])
    );
    let rules = &pins["release_scan"]["custom_sections"];
    let mut pinned: BTreeSet<&str> = BTreeSet::new();
    for key in ["all", "simd128", "threads"] {
        for name in rules[key].as_array().unwrap() {
            pinned.insert(name.as_str().unwrap());
        }
    }
    assert_eq!(pinned, BTreeSet::from(CUSTOM_SECTIONS));
}
