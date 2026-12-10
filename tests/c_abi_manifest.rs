//! The versioned ABI manifest emitted with the C header, and a consumer that
//! pins it: library-side verification and a C consumer that refuses to compile
//! against a drifted header.
#[path = "common/c_abi_harness.rs"]
mod harness;
use harness::*;
use khan::c_abi::{CONTRACT_ID, CONTRACT_VERSION, generate, verify_manifest};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, process::Command};

const V1: &str = "record P { a i64, b f64 }\nrecord Q { p P, flag bool }\n\
extern c fn c_twist(v P) -> P;\n\
fn id(v P) -> P effects [] { v }\n\
fn twist(v P) -> P effects [allocation trap nontermination-possible host-io device-launch unsafe-contract] { v unsafe.call c_twist }\n\
fn wrap(v P, flag bool) -> Q effects [] { v flag record.new Q }\n\
fn count(x i64) -> i64 effects [] { x }\n";

fn exports() -> Vec<khan::c_abi::Export> {
    vec![
        export("id", "api_id"),
        export("twist", "api_twist"),
        export("wrap", "api_wrap"),
        export("count", "api_count"),
    ]
}
fn manifest_of(source: &str, selected: &[khan::c_abi::Export]) -> (khan::c_abi::Artifact, Value) {
    let artifact = generate(&checked(source), selected).unwrap();
    let document: Value = serde_json::from_str(artifact.manifest()).unwrap();
    (artifact, document)
}

#[test]
fn manifest_records_contract_layouts_symbols_and_a_digest() {
    let (artifact, manifest) = manifest_of(V1, &exports());
    assert_eq!(manifest["format"], "khan-c-abi-manifest");
    assert_eq!(manifest["format_version"], 1);
    assert_eq!(manifest["contract"]["id"], CONTRACT_ID);
    assert_eq!(manifest["contract"]["version"], CONTRACT_VERSION);
    assert_eq!(manifest["requires"], serde_json::json!(["x86_64-sysv"]));
    let aggregates = manifest["aggregates"].as_array().unwrap();
    let p = aggregates.iter().find(|a| a["name"] == "khan_c_P").unwrap();
    assert_eq!(
        (p["size"].as_u64(), p["align"].as_u64()),
        (Some(16), Some(8))
    );
    assert_eq!(p["fields"][1]["offset"], 8);
    assert_eq!(p["fields"][1]["type"], "double");
    let q = aggregates.iter().find(|a| a["name"] == "khan_c_Q").unwrap();
    assert_eq!(q["fields"][0]["type"]["record"], "khan_c_P");
    // Aggregates, exports and imports are listed in deterministic order.
    let symbols = |section: &str| {
        manifest[section]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["symbol"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        symbols("exports"),
        ["api_count", "api_id", "api_twist", "api_wrap"]
    );
    assert_eq!(symbols("imports"), ["c_twist"]);
    // The digest is the SHA-256 of the document without it, and the header
    // carries the same per-symbol fingerprints the manifest lists.
    verify_manifest(artifact.manifest(), artifact.manifest()).unwrap();
    for entry in manifest["exports"].as_array().unwrap() {
        let symbol = entry["symbol"].as_str().unwrap();
        let fingerprint = entry["fingerprint"].as_str().unwrap();
        assert!(
            artifact.header().contains(&format!(
                "#define KHAN_C_SYMBOL_{symbol} 0x{fingerprint}ULL"
            )),
            "{symbol}"
        );
    }
    assert!(
        artifact
            .header()
            .contains(&format!("#define KHAN_C_ABI_CONTRACT {CONTRACT_VERSION}"))
    );
    // Selection order does not change the manifest.
    let mut reversed = exports();
    reversed.reverse();
    assert_eq!(
        artifact.manifest(),
        generate(&checked(V1), &reversed).unwrap().manifest()
    );
}

#[test]
fn scalar_only_artifacts_carry_no_platform_requirement() {
    let (_, manifest) = manifest_of(
        "fn square(x i64) -> i64 effects [] { x x * }\n",
        &[export("square", "api_square")],
    );
    assert_eq!(manifest["requires"], serde_json::json!([]));
    assert_eq!(manifest["aggregates"], serde_json::json!([]));
}

#[test]
fn the_consumer_check_accepts_additions_and_rejects_every_drift() {
    let (pinned, _) = manifest_of(V1, &exports());
    let pinned = pinned.manifest();
    // An internal rename is not an ABI change; a new export is allowed.
    let renamed = V1.replace("fn count(", "fn count_renamed(");
    let mut selected = exports();
    selected[3] = export("count_renamed", "api_count");
    selected.push(export("count_renamed", "api_extra"));
    let (current, _) = manifest_of(&renamed, &selected);
    verify_manifest(pinned, current.manifest()).unwrap();

    let drifted = |source: &str, selected: &[khan::c_abi::Export]| {
        let (artifact, _) = manifest_of(source, selected);
        verify_manifest(pinned, artifact.manifest()).unwrap_err()
    };
    // A layout change reaches every symbol that mentions the record.
    let wider = V1.replace(
        "record P { a i64, b f64 }",
        "record P { a i64, b f64, c i32 }",
    );
    let drift = drifted(&wider, &exports());
    assert!(
        drift
            .iter()
            .any(|d| d.contains("aggregates entry khan_c_P changed")),
        "{drift:?}"
    );
    assert!(
        drift
            .iter()
            .any(|d| d.contains("exports entry api_id changed")),
        "{drift:?}"
    );
    assert!(
        drift
            .iter()
            .any(|d| d.contains("imports entry c_twist changed")),
        "{drift:?}"
    );
    // A changed signature, a removed export and a new import are drift.
    let narrower = V1.replace(
        "fn count(x i64) -> i64 effects [] { x }",
        "fn count(x i32) -> i32 effects [] { x }",
    );
    assert!(
        drifted(&narrower, &exports())
            .iter()
            .any(|d| d.contains("exports entry api_count changed"))
    );
    let removed = drifted(V1, &exports()[..3]);
    assert_eq!(removed, ["exports entry api_count was removed"]);
    let more_imports = format!(
        "extern c fn c_extra(x i64) -> i64;\nfn call_extra(x i64) -> i64 effects [allocation trap nontermination-possible host-io device-launch unsafe-contract] {{ x unsafe.call c_extra }}\n{V1}"
    );
    let mut with_extra = exports();
    with_extra.push(export("call_extra", "api_call_extra"));
    assert!(
        drifted(&more_imports, &with_extra)
            .iter()
            .any(|d| d.contains("imports entry c_extra is new and must be defined by the consumer"))
    );
}

#[test]
fn tampered_unversioned_or_non_json_manifests_are_rejected() {
    let (artifact, _) = manifest_of(V1, &exports());
    let good = artifact.manifest();
    let tampered = good.replace("\"size\": 16", "\"size\": 24");
    assert_ne!(tampered, good);
    let error = verify_manifest(good, &tampered).unwrap_err();
    assert_eq!(
        error,
        ["current manifest digest does not match its content"]
    );
    let error = verify_manifest(&tampered, good).unwrap_err();
    assert_eq!(error, ["pinned manifest digest does not match its content"]);
    assert!(
        verify_manifest("not json", good).unwrap_err()[0]
            .starts_with("pinned manifest is not JSON")
    );
    // A different contract version is drift even with a valid digest.
    let mut document: Value = serde_json::from_str(good).unwrap();
    document["contract"]["version"] = serde_json::json!(CONTRACT_VERSION + 1);
    document.as_object_mut().unwrap().remove("digest");
    let body = serde_json::to_string(&document).unwrap();
    document["digest"] = serde_json::json!(
        Sha256::digest(body.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let newer = serde_json::to_string_pretty(&document).unwrap();
    let drift = verify_manifest(good, &newer).unwrap_err();
    assert!(drift[0].starts_with("contract changed"), "{drift:?}");
}

/// A consumer written against the pinned manifest pins the contract and each
/// interface fingerprint it uses, and fails to compile against a drifted header.
#[test]
fn a_c_consumer_pinned_to_the_manifest_refuses_a_drifted_header() {
    let (artifact, manifest) = manifest_of(V1, &exports());
    let fingerprint = |symbol: &str| {
        manifest["exports"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["symbol"] == symbol)
            .unwrap()["fingerprint"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let consumer = format!(
        "#include \"exports.h\"\n\
#if KHAN_C_ABI_CONTRACT != {CONTRACT_VERSION}\n#error \"Khan C ABI contract drift\"\n#endif\n\
#if KHAN_C_SYMBOL_api_id != 0x{}ULL\n#error \"api_id interface drift\"\n#endif\n\
#if KHAN_C_SYMBOL_api_count != 0x{}ULL\n#error \"api_count interface drift\"\n#endif\n\
_Static_assert(sizeof(khan_c_P) == 16 && _Alignof(khan_c_P) == 8, \"pinned layout of khan_c_P\");\n\
int main(void) {{ return 0; }}\n",
        fingerprint("api_id"),
        fingerprint("api_count")
    );
    let dir = directory();
    let compile = |header: &str| {
        fs::write(dir.join("exports.h"), header).unwrap();
        fs::write(dir.join("consumer.c"), &consumer).unwrap();
        Command::new("clang")
            .args(["-std=c11", "-fsyntax-only", "-Wall", "-Werror"])
            .arg(dir.join("consumer.c"))
            .output()
            .unwrap()
    };
    let ok = compile(artifact.header());
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    // A widened record changes the fingerprint of every interface using it.
    let wider = V1.replace(
        "record P { a i64, b f64 }",
        "record P { a i64, b f64, c i32 }",
    );
    let (drifted, _) = manifest_of(&wider, &exports());
    let bad = compile(drifted.header());
    assert!(!bad.status.success());
    assert!(
        String::from_utf8_lossy(&bad.stderr).contains("api_id interface drift")
            || String::from_utf8_lossy(&bad.stderr).contains("pinned layout"),
        "{}",
        String::from_utf8_lossy(&bad.stderr)
    );
    // A different signature behind the same symbol is caught the same way.
    let narrower = V1.replace(
        "fn count(x i64) -> i64 effects [] { x }",
        "fn count(x i32) -> i32 effects [] { x }",
    );
    let (changed, _) = manifest_of(&narrower, &exports());
    let bad = compile(changed.header());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("api_count interface drift"));
}

#[test]
fn command_line_emits_the_manifest_the_library_generates() {
    let dir = directory();
    let source = dir.join("manifest.kh");
    fs::write(&source, V1).unwrap();
    let output = dir.join("manifest.json");
    run(Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args(["--language-profile", "data-types-experiment-0"])
        .args(["--emit", "c-manifest"])
        .args(["--export", "id=api_id", "--export", "twist=api_twist"])
        .args(["--export", "wrap=api_wrap", "--export", "count=api_count"])
        .arg("-o")
        .arg(&output));
    let (artifact, _) = manifest_of(V1, &exports());
    assert_eq!(fs::read_to_string(&output).unwrap(), artifact.manifest());
    verify_manifest(artifact.manifest(), &fs::read_to_string(&output).unwrap()).unwrap();
}
