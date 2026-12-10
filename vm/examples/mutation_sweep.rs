//! Writes the P012-T01 malformed-image mutation receipt:
//! `cargo run --example mutation_sweep --features mutations -- <new receipt.json>`
//! The receipt records its inputs (schema digest, shipped sources, harness) next to the observed counts and is never overwritten.
#[path = "../tests/support/mod.rs"]
mod support;
#[path = "../tests/support/sweep.rs"]
mod sweep;

use serde_json::json;
use std::path::Path;

fn main() {
    let out = std::env::args()
        .nth(1)
        .expect("usage: mutation_sweep <new receipt.json>");
    assert!(
        !Path::new(&out).exists(),
        "refusing to overwrite an existing receipt: {out}"
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let digest = |relative: &str| {
        let bytes = std::fs::read(root.join(relative)).unwrap();
        (
            format!("khan/vm/{relative}"),
            support::hex(&support::sha256(&bytes)),
        )
    };
    let inputs: std::collections::BTreeMap<_, _> = [
        "schema/instructions.json",
        "generated/malformed.json",
        "src/wire.rs",
        "src/image.rs",
        "src/runtime.rs",
        "tests/support/sweep.rs",
        "tests/support/mod.rs",
        "reference_runtime.py",
        "reference_batch.py",
    ]
    .into_iter()
    .map(digest)
    .collect();
    let mut sweep = sweep::Sweep::default();
    sweep.run_all();
    let execution = sweep.execute_accepted();
    let mut receipt = sweep.receipt(&execution);
    let clean = sweep.panics.is_empty()
        && sweep.unknown_classes.is_empty()
        && execution.panics.is_empty()
        && execution.reference_mismatches.is_empty()
        && sweep.original_trust_accepted == 0;
    receipt["schema_version"] = json!(1);
    receipt["kind"] = json!("khan-vm-malformed-image-mutation-receipt");
    receipt["qualification"] = json!("not-qualified");
    receipt["publication_authorized"] = json!(false);
    receipt["verifier"] = json!(
        "khan_common_vm::verify (the shipped library entry point), debug profile, feature `mutations` enabled for guard-removal observation"
    );
    receipt["reference"] = json!(
        "khan/vm/reference_batch.py over generated/reference.py (independent Python execution oracle)"
    );
    receipt["inputs_sha256"] = json!(inputs);
    receipt["status"] = json!(if clean {
        "observed-all-invariants-held"
    } else {
        "observed-with-violations"
    });
    std::fs::write(&out, serde_json::to_vec_pretty(&receipt).unwrap()).unwrap();
    println!(
        "{} mutants; status {}",
        receipt["mutants"], receipt["status"]
    );
    if !clean {
        eprintln!("mutation sweep violated an invariant; receipt retained at {out}");
        std::process::exit(1);
    }
}
