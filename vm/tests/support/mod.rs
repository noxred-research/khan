//! Shared helpers for the opcode-table and malformed-image sweep tests: hex, trusted digests, launch shapes and the
//! batch front end of the independent Python reference runtime.
#![allow(dead_code)]
use khan_common_vm::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(text: &str) -> Vec<u8> {
    assert_eq!(text.len() % 2, 0);
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// The external trusted digest of exactly these bytes (what a producer would publish out of band).
pub fn trusted_for(bytes: &[u8]) -> TrustedDigest {
    TrustedDigest::from_trusted_source(sha256(bytes))
}

/// Recompute the embedded content digest (bytes 64..96 hashed with the field zeroed), as a producer would.
pub fn reseal(raw: &[u8]) -> Vec<u8> {
    let mut bytes = raw.to_vec();
    if bytes.len() >= 96 {
        bytes[64..96].fill(0);
        let digest = sha256(&bytes);
        bytes[64..96].copy_from_slice(&digest);
    }
    bytes
}

pub fn launch(lanes: u32, fuel: u32, quantum: u32) -> LaunchDescriptor {
    let (workgroup_size, groups) = if lanes <= 256 { (lanes, 1) } else { (1, lanes) };
    LaunchDescriptor {
        lanes,
        workgroup_size,
        workgroups: [groups, 1, 1],
        quantum,
        fuel,
        generation: 1,
    }
}

/// A reference-runtime request for the program, mirroring a CPU launch with these refills.
pub fn reference_request(
    program: &VerifiedProgram,
    lanes: u32,
    fuel: u32,
    quantum: u32,
    memory: &GuestMemory,
    initial: &Option<Vec<Vec<u32>>>,
    refills: &[u32],
) -> Value {
    json!({
        "verified": program.reference_view(),
        "launch": {"lanes": lanes, "fuel": fuel, "quantum": quantum},
        "memory": {"read_only": memory.read_only, "lane_partitioned": memory.lane_partitioned, "atomic": memory.atomic},
        "initial": initial,
        "refills": refills,
    })
}

/// Run every request through one Python process; one observation (or `reference_error`) per request, in order.
pub fn reference_batch(requests: &[Value]) -> Vec<Value> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("reference_batch.py");
    let mut child = Command::new("python3")
        .arg(script)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let lines: Vec<String> = requests
        .iter()
        .map(|r| serde_json::to_string(r).unwrap())
        .collect();
    let writer = std::thread::spawn(move || {
        for line in lines {
            stdin.write_all(line.as_bytes()).unwrap();
            stdin.write_all(b"\n").unwrap();
        }
    });
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    let results: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        results.len(),
        requests.len(),
        "one reference line per request"
    );
    results
}

/// The schema table, parsed from the same bytes the generator consumed.
pub fn schema() -> Value {
    serde_json::from_str(include_str!("../../schema/instructions.json")).unwrap()
}

/// `ProducedImage` has no `Debug`, so `unwrap_err` is unavailable on producer results.
pub trait Rejection {
    fn rejection(self) -> VerifyError;
}

impl Rejection for Result<ProducedImage, VerifyError> {
    fn rejection(self) -> VerifyError {
        match self {
            Err(error) => error,
            Ok(_) => panic!("image unexpectedly verified"),
        }
    }
}
