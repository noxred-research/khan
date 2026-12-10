//! P005-T06: exact candidate environment-profile records for AMD targets. No AMD device is
//! present on this host, so every record is `unsupported`/`not-qualified` with its acquisition
//! gap; this file keeps the committed record honest against the code's own target table and
//! regenerates the host observations on request. Nothing here qualifies a profile.
//!
//! ```sh
//! KHAN_AMD_PROFILE_RECORD=evidence/amd-ports/candidate-profiles-2026-12-10.json \
//!   cargo test --test amdgpu_profiles regenerate -- --nocapture
//! ```
use khan::{
    amdgpu::{AmdArchitecture, MatrixUnit},
    digest::sha256_hex,
};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const RECORD: &str = include_str!("../evidence/amd-ports/candidate-profiles-2026-12-10.json");
const HIP_TESTS: &str = include_str!("hip.rs");

/// (architecture, ISA family, architecture family, typical boards that report the target).
const TARGETS: [(AmdArchitecture, &str, &str, &str); 6] = [
    (
        AmdArchitecture::Gfx900,
        "gfx9",
        "GCN5 (Vega 10)",
        "Radeon Instinct MI25, Radeon RX Vega 56/64",
    ),
    (
        AmdArchitecture::Gfx90a,
        "gfx9",
        "CDNA2",
        "Instinct MI210, MI250, MI250X",
    ),
    (
        AmdArchitecture::Gfx942,
        "gfx9",
        "CDNA3",
        "Instinct MI300A, MI300X",
    ),
    (
        AmdArchitecture::Gfx1030,
        "gfx10",
        "RDNA2",
        "Radeon RX 6800, 6800 XT, 6900 XT, 6950 XT",
    ),
    (
        AmdArchitecture::Gfx1100,
        "gfx11",
        "RDNA3",
        "Radeon RX 7900 XT, 7900 XTX",
    ),
    (
        AmdArchitecture::Gfx1201,
        "gfx12",
        "RDNA4",
        "Radeon RX 9070, 9070 XT",
    ),
];

fn matrix_name(unit: MatrixUnit) -> &'static str {
    match unit {
        MatrixUnit::None => "none",
        MatrixUnit::Mfma => "mfma",
        MatrixUnit::Wmma => "wmma",
    }
}
fn observe(program: &str, arguments: &[&str]) -> Value {
    match Command::new(program).args(arguments).output() {
        Ok(output) => json!({
            "command": format!("{program} {}", arguments.join(" ")).trim(),
            "exitCode": output.status.code(),
            "stdout": String::from_utf8_lossy(&output.stdout).trim(),
            "stderr": String::from_utf8_lossy(&output.stderr).trim(),
        }),
        Err(error) => json!({
            "command": format!("{program} {}", arguments.join(" ")).trim(),
            "exitCode": null,
            "error": error.to_string(),
        }),
    }
}
fn file_identity(path: &str) -> Value {
    match fs::read(path) {
        Ok(bytes) => json!({"path": path, "bytes": bytes.len(), "sha256": sha256_hex(&bytes)}),
        Err(error) => json!({"path": path, "error": error.to_string()}),
    }
}
fn profiles() -> Vec<Value> {
    TARGETS
        .iter()
        .map(|(architecture, isa, family, boards)| {
            let name = architecture.name();
            json!({
                "id": format!("amd-{name}-hip-rocm-linux"),
                "target": name,
                "sealedTargetId": architecture.target_id(),
                "isaFamily": isa,
                "architectureFamily": family,
                "wavefrontSize": architecture.wavefront_size(),
                "matrixUnit": matrix_name(architecture.matrix_unit()),
                "supportState": "unsupported",
                "qualification": "not-qualified",
                "device": null,
                "environment": {
                    "os": "Linux x86_64 (the Fedora 44 development host class)",
                    "kernelDriver": "amdgpu with /dev/kfd present",
                    "runtime": "HIP 7.1.x on ROCm 7.1.1 (libamdhip64.so.7)",
                    "toolchain": "pinned LLVM 23.1.7 llc and ld.lld for sealed images; ROCm clang 20 hipcc for independent inspection",
                    "hostAbi": "x86_64-linux-gnu",
                },
                "typicalBoards": boards,
                "offlineEvidence": [
                    "khan/evidence/amd-ports/environment-2026-11-14.json",
                    "khan/evidence/amd-ports/isa-2026-12-10.json",
                    "khan/evidence/amd-ports/code-objects-2026-12-10.json",
                ],
                "hardwareRowsRequired": [
                    "HIP module load of every sealed corpus code object (hipModuleLoadData and function lookup)",
                    "execution and bit-exact result of the portable corpus (histogram, reduce, scan, transpose, tiled matmul, elementwise ports) against the CPU reference",
                    "workgroup barrier and LDS visibility, subgroup/wavefront behavior, masked tails",
                    "relaxed system-scope atomic and fault-word ordering",
                    "XNACK and SRAMECC modes as reported by the device against the sealed image's feature bits",
                    "retained-resource and quarantine behavior on the real runtime (the fake-driver tests are protocol evidence only)",
                ],
                "acquisitionGap": {
                    "ownerRole": "B-AMD2 hardware farm owner (hardware) with C-GOVERNANCE (support ledger); no individual owner is named in this repository",
                    "missing": format!("a physical board reporting gcnArchName {name} (base target exactly {name}), a host with /dev/kfd and the amdgpu kernel driver, and ROCm 7.1.x"),
                    "status": "not acquired",
                },
                "acceptanceOnArrival": [
                    "KHAN_REQUIRE_HIP_DEVICE=1 cargo test --manifest-path khan/Cargo.toml --test hip real_system_runtime_probe_and_supported_device_dispatch -- --nocapture",
                    "KHAN_REQUIRE_HIP_DEVICE=1 cargo test --manifest-path khan/Cargo.toml --test hip real_system_runtime_probe_and_supported_device_program_dispatch -- --nocapture",
                ],
            })
        })
        .collect()
}

#[test]
fn committed_record_matches_the_target_table_and_never_claims_qualification() {
    let record: Value = serde_json::from_str(RECORD).unwrap();
    assert_eq!(record["kind"], "khan-amdgpu-candidate-environment-profiles");
    assert_eq!(record["task"], "P005-T06");
    let committed = record["profiles"].as_array().unwrap();
    assert_eq!(
        committed,
        &profiles(),
        "profile rows are generated from the code's own target table"
    );
    let ids: Vec<&str> = committed
        .iter()
        .map(|p| p["target"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        AmdArchitecture::ALL.map(AmdArchitecture::name),
        "exactly the reviewed allowlist, nothing generic"
    );
    for profile in committed {
        assert_eq!(profile["supportState"], "unsupported");
        assert_eq!(profile["qualification"], "not-qualified");
        assert_eq!(profile["device"], Value::Null);
        assert_eq!(profile["acquisitionGap"]["status"], "not acquired");
        for path in profile["offlineEvidence"].as_array().unwrap() {
            let relative = path.as_str().unwrap().strip_prefix("khan/").unwrap();
            assert!(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join(relative)
                    .exists(),
                "{path}"
            );
        }
        // Every acceptance command names a test that exists in tests/hip.rs.
        for command in profile["acceptanceOnArrival"].as_array().unwrap() {
            let command = command.as_str().unwrap();
            let name = command
                .split_whitespace()
                .skip_while(|word| *word != "hip")
                .nth(1)
                .unwrap();
            assert!(HIP_TESTS.contains(&format!("fn {name}(")), "{name}");
        }
    }
    // The family goal of P005-G03 is about distinct architecture families.
    let families: std::collections::BTreeSet<&str> = committed
        .iter()
        .map(|p| p["architectureFamily"].as_str().unwrap())
        .collect();
    assert_eq!(families.len(), 6, "six distinct families are listed");
    assert_eq!(record["scope"]["requiredQualifiedAmdFamilies"], 2);
    assert_eq!(record["scope"]["qualifiedAmdFamilies"], 0);
    assert_eq!(
        record["scope"]["nvidiaQualifiedComputeCapabilityMajors"],
        json!([])
    );
    assert_eq!(
        record["scope"]["decision"],
        "none recorded; P005-G03 scope narrowing needs an owner decision"
    );
    assert!(
        record["hostProbe"]["observations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["command"] == "ls /dev/kfd" && o["exitCode"] != 0),
        "the recorded host has no /dev/kfd"
    );
}

#[test]
fn regenerate_record_on_request() {
    let Some(path) = std::env::var_os("KHAN_AMD_PROFILE_RECORD") else {
        return;
    };
    let hip = file_identity("/usr/lib64/libamdhip64.so.7.1.52802");
    let record = json!({
        "schemaVersion": 1,
        "kind": "khan-amdgpu-candidate-environment-profiles",
        "date": "2026-12-10",
        "task": "P005-T06",
        "conclusion": "no AMD device is present on this host; every AMD profile stays unsupported and not-qualified, and each lists the hardware it still needs",
        "hostProbe": {
            "uname": observe("uname", &["-srm"]),
            "observations": [
                observe("ls", &["/dev/kfd"]),
                observe("ls", &["/dev/dri"]),
                observe("rocm-smi", &[]),
                observe("amdgpu-arch", &[]),
                observe("offload-arch", &[]),
                observe("lspci", &["-nn", "-d", "::0300"]),
            ],
            "hipRuntimeLibrary": hip,
            "hsaRuntimeLibrary": file_identity("/usr/lib64/libhsa-runtime64.so.1.18.0"),
        },
        "scope": {
            "planGate": "P005-G03",
            "requiredQualifiedAmdFamilies": 2,
            "qualifiedAmdFamilies": 0,
            "requiredQualifiedNvidiaComputeCapabilityMajors": 2,
            "nvidiaQualifiedComputeCapabilityMajors": [],
            "nvidiaNote": "only an sm_120 RTX 5090 (compute capability 12.0) is present; no NVIDIA profile is qualified either, and other majors compile only",
            "decision": "none recorded; P005-G03 scope narrowing needs an owner decision",
            "rule": "unqualified targets stay unsupported or experimental; no generic AMD support label",
        },
        "profiles": profiles(),
    });
    fs::write(path, serde_json::to_string_pretty(&record).unwrap() + "\n").unwrap();
}
