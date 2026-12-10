use khan_common_vm::*;
fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}
fn program() -> VerifiedProgram {
    let c: serde_json::Value =
        serde_json::from_str(include_str!("../generated/malformed.json")).unwrap();
    verify(
        &bytes(c["good_image_hex"].as_str().unwrap()),
        TrustedDigest::from_trusted_source(
            bytes(c["good_trusted_digest"].as_str().unwrap())
                .try_into()
                .unwrap(),
        ),
    )
    .unwrap()
}
fn launch(fuel: u32, quantum: u32) -> LaunchDescriptor {
    LaunchDescriptor {
        lanes: 1,
        workgroup_size: 1,
        workgroups: [1, 1, 1],
        quantum,
        fuel,
        generation: 1,
    }
}
#[test]
fn actual_generated_cpu_executes_and_charges_halted_padding() {
    let mut vm = CpuSession::new(program(), launch(8, 8), GuestMemory::empty(), None).unwrap();
    let out = vm.run().unwrap();
    assert_eq!(out.status, RunStatus::Complete);
    assert_eq!(out.fuel, 0);
    assert_eq!(out.executed, 4);
    assert_eq!(out.padding, 4);
    assert_eq!(
        vm.outputs().unwrap(),
        vec![Constant {
            kind: ValueType::U32,
            bits: 5
        }]
    );
    assert_eq!(vm.lane(0).unwrap().zero, 0);
}
#[test]
fn fuel_exhaustion_retains_only_authenticated_one_shot_checkpoint() {
    let mut vm = CpuSession::new(program(), launch(1, 1), GuestMemory::empty(), None).unwrap();
    let out = vm.run().unwrap();
    assert_eq!(out.status, RunStatus::FuelExhausted);
    assert!(vm.outputs().is_err());
    let ticket = out.continuation.unwrap();
    let snapshot = vm.snapshot();
    let mut forged = snapshot.clone();
    let last = forged.last_mut().unwrap();
    *last ^= 1;
    let rejection = vm.resume(ticket, &forged, 3).unwrap_err();
    assert!(matches!(
        rejection.error.class,
        "continuation_identity" | "continuation_stack"
    ));
    let ticket = rejection.ticket;
    let out = vm.resume(ticket, &snapshot, 3).unwrap();
    assert_eq!(out.status, RunStatus::Yielded);
    let out = vm
        .resume(out.continuation.unwrap(), &vm.snapshot(), 0)
        .unwrap();
    let out = vm
        .resume(out.continuation.unwrap(), &vm.snapshot(), 0)
        .unwrap();
    assert_eq!(out.status, RunStatus::Complete);
    assert_eq!(vm.outputs().unwrap()[0].bits, 5);
}
