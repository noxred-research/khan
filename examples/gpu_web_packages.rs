//! Emits the fixed WGSL tile-matmul and softmax packages named by a scenario list, for the browser
//! runner `web/qualification/run-webgpu-tiles.mjs`. The digests printed here are the trusted pins.
//!
//! `cargo run --example gpu_web_packages -- <scenarios.json> <out-dir>` where `scenarios.json` is
//! `[{"id": "...", "kind": "matmul", "args": [batch, m, k, n, relu]}, {"id": "...", "kind": "softmax", "args": [rows, cols]}]`.
use khan::gpu_web_tile::{sha256_hex, softmax_package_text, tile_matmul_package_text};
use serde_json::{Value, json};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let scenarios: Vec<Value> = serde_json::from_slice(&std::fs::read(&args[1]).unwrap()).unwrap();
    let out = std::path::Path::new(&args[2]);
    std::fs::create_dir_all(out).unwrap();
    let mut manifest = Vec::new();
    for scenario in scenarios {
        let id = scenario["id"].as_str().unwrap();
        let a: Vec<u64> = scenario["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                v.as_u64()
                    .unwrap_or_else(|| u64::from(v.as_bool().unwrap()))
            })
            .collect();
        let text = match scenario["kind"].as_str().unwrap() {
            "matmul" => tile_matmul_package_text(a[0], a[1], a[2], a[3], a[4] == 1),
            "softmax" => softmax_package_text(a[0], a[1]),
            other => panic!("unknown kind {other}"),
        };
        // A refused extent is a recorded outcome, never a skipped scenario.
        match text {
            Ok(text) => {
                std::fs::write(out.join(format!("{id}.json")), &text).unwrap();
                manifest.push(json!({"id": id, "sha256": sha256_hex(&text), "bytes": text.len()}));
            }
            Err(refusal) => {
                manifest.push(json!({"id": id, "refused": refusal.message, "code": refusal.code}))
            }
        }
    }
    println!("{}", serde_json::to_string(&manifest).unwrap());
}
