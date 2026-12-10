use khan_common_vm::wgsl::{DispatchForm, emit};
use khan_common_vm::*;
use sha2::{Digest, Sha256};
#[test]
fn emitted_package_binds_verified_image_full_width_identity_effects_and_layout() {
    let mut builder = ImageBuilder::default();
    builder.register(ValueType::U32).unwrap();
    builder.output = Some(0);
    builder.constant(0, ValueType::U32, 42).unwrap();
    builder.emit(Opcode::HALT, 0, 0, 0).unwrap();
    let image = builder.finish().unwrap();
    let proof = verify(image.bytes(), image.trusted_digest()).unwrap();
    for form in [DispatchForm::Switch, DispatchForm::SelectChain] {
        let package = emit(&proof, form).unwrap();
        let data: serde_json::Value = serde_json::from_slice(package.bytes()).unwrap();
        assert_eq!(
            package.digest(),
            <[u8; 32]>::from(Sha256::digest(package.bytes()))
        );
        assert_eq!(data["verified"], proof.reference_view());
        assert_eq!(data["pcFacts"], serde_json::json!([[], []]));
        assert_eq!(
            data["reflection"]["bindingUsages"],
            serde_json::json!([128, 136, 140, 140, 140, 72])
        );
        assert_eq!(data["reflection"]["controlLaneWords"], CONTROL_LANE_WORDS);
    }
}
#[test]
fn malformed_full_width_opcode_and_cross_lane_region_never_reach_gpu_emission() {
    let mut builder = ImageBuilder::default();
    builder.emit(Opcode::HALT, 0, 0, 0).unwrap();
    let image = builder.finish().unwrap();
    let mut raw = image.bytes().to_vec();
    raw[128..132].copy_from_slice(&256u32.to_le_bytes());
    // Preserve both digest layers so only production opcode verification can reject.
    raw[64..96].fill(0);
    let content = Sha256::digest(&raw);
    raw[64..96].copy_from_slice(&content);
    let trust = TrustedDigest::from_trusted_source(Sha256::digest(&raw).into());
    assert_eq!(verify(&raw, trust).unwrap_err().class, "opcode_domain");
    let mut builder = ImageBuilder::default();
    builder.emit(Opcode::HALT, 0, 0, 0).unwrap();
    builder.regions = vec![RegionDescriptor {
        class: RegionClass::LanePartitioned,
        kind: ValueType::U32,
        base: 0,
        length: 1,
        stride: 1,
        partitions: 2,
        rights: 3,
    }];
    assert_eq!(builder.finish().err().unwrap().class, "region_bounds");
}
