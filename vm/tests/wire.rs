use khan_common_vm::{TrustedDigest, verify};
fn bytes(hex: &str) -> Vec<u8> {
    assert_eq!(hex.len() % 2, 0);
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}
#[test]
fn actual_generated_images_are_consumed_by_shipped_verifier() {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("../generated/malformed.json")).unwrap();
    let trust = TrustedDigest::from_trusted_source(
        bytes(corpus["good_trusted_digest"].as_str().unwrap())
            .try_into()
            .unwrap(),
    );
    let raw = bytes(corpus["good_image_hex"].as_str().unwrap());
    let proof = verify(&raw, trust).unwrap();
    assert_eq!(proof.instructions().len(), 4);
    assert_eq!(proof.pc_facts().len(), 4);
    for fixture in corpus["fixtures"].as_array().unwrap() {
        let raw = bytes(fixture["image_hex"].as_str().unwrap());
        let trust = TrustedDigest::from_trusted_source(
            bytes(fixture["trusted_digest"].as_str().unwrap())
                .try_into()
                .unwrap(),
        );
        let e = verify(&raw, trust).expect_err(fixture["name"].as_str().unwrap());
        assert_eq!(
            e.class,
            fixture["class"].as_str().unwrap(),
            "{}",
            fixture["name"]
        );
    }
    println!(
        "VERIFIER_CORPUS_RECEIPT {}",
        serde_json::json!({"images":corpus["fixtures"].as_array().unwrap().len(),"classes":corpus["fixtures"].as_array().unwrap().iter().map(|f|f["class"].as_str().unwrap()).collect::<std::collections::BTreeSet<_>>().len(),"owned_input_mutation_control":"separate shipped verifier test"})
    );
}
#[test]
fn verified_image_is_immutable_owned_after_caller_mutation() {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("../generated/malformed.json")).unwrap();
    let trust = TrustedDigest::from_trusted_source(
        bytes(corpus["good_trusted_digest"].as_str().unwrap())
            .try_into()
            .unwrap(),
    );
    let mut raw = bytes(corpus["good_image_hex"].as_str().unwrap());
    let proof = verify(&raw, trust).unwrap();
    let frozen = proof.image().to_vec();
    raw.fill(0xff);
    assert_eq!(proof.image(), frozen);
    assert_eq!(
        proof.instructions()[0].opcode,
        khan_common_vm::Opcode::CONST as u32
    );
    assert_eq!(proof.digest(), trust.bytes());
}
