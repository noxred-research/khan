#![cfg(feature = "mutations")]
use khan_common_vm::*;
use std::collections::BTreeMap;
fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}
#[test]
fn each_actual_malformed_class_has_a_guard_mutation_canary() {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("../generated/malformed.json")).unwrap();
    let mut observations = BTreeMap::<String, Vec<String>>::new();
    for fixture in corpus["fixtures"].as_array().unwrap() {
        let class = fixture["class"].as_str().unwrap();
        let raw = bytes(fixture["image_hex"].as_str().unwrap());
        let trust = TrustedDigest::from_trusted_source(
            bytes(fixture["trusted_digest"].as_str().unwrap())
                .try_into()
                .unwrap(),
        );
        assert_eq!(verify(&raw, trust).unwrap_err().class, class);
        // API is compiled only under mutations and discards the proof. A guard
        // skip can expose a second check, and must not grant execution authority.
        let skip = match class {
            "image_length" => "image_length",
            "header_magic" => "header_magic",
            "format_version" => "format_version",
            "profile_id" => "profile_id",
            "header_layout" => "header_layout",
            "instruction_layout" => "instruction_layout",
            "reserved_header" => "reserved_header",
            "declaration_limits" => "declaration_limits",
            "entry_target" => "entry_target",
            "schema_digest" => "schema_digest",
            "trusted_digest" => "trusted_digest",
            "content_digest" => "content_digest",
            "constant_type" => "constant_type",
            "boolean_bits" => "boolean_bits",
            "register_type" => "register_type",
            "operand_register" => "operand_register",
            "region_class" => "region_class",
            "region_rights" => "region_rights",
            "region_bounds" => "region_bounds",
            "region_overlap" => "region_overlap",
            "opcode_domain" => "opcode_domain",
            "unimplemented_opcode" => "unimplemented_opcode",
            "forbidden_gpu_opcode" => "forbidden_gpu_opcode",
            "operand_unused" => "operand_unused",
            "operand_type" => "operand_type",
            "operand_constant" => "operand_constant",
            "jump_target" => "jump_target",
            "write_readonly" => "write_readonly",
            "write_nonatomic" => "write_nonatomic",
            "stack_underflow" => "stack_underflow",
            "stack_overflow" => "stack_overflow",
            "stack_merge_depth" => "stack_merge_depth",
            "stack_merge_type" => "stack_merge_type",
            "verifier_work" => "verifier_work",
            _ => panic!("missing named guard canary {class}"),
        };
        let observed = match mutation_observation(&raw, trust, skip) {
            Ok(()) => "accepted nonexecutable".to_owned(),
            Err(e) => e.class.to_owned(),
        };
        observations
            .entry(class.to_owned())
            .or_default()
            .push(observed);
    }
    for (class, results) in &observations {
        assert!(
            results.iter().any(|value| value != class),
            "guard mutation unobserved: {class}: {results:?}"
        );
    }
    println!(
        "MUTATION_RECEIPT {}",
        serde_json::to_string(&observations).unwrap()
    );
}
