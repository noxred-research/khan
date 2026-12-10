use khan_common_vm::*;

fn session(fuel: u32, quantum: u32) -> CpuSession {
    let mut b = ImageBuilder::default();
    b.register(ValueType::U32).unwrap();
    b.output = Some(0);
    b.constant(0, ValueType::U32, 5).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    let image = b.finish().unwrap();
    let proof = verify(image.bytes(), image.trusted_digest()).unwrap();
    CpuSession::new(
        proof,
        LaunchDescriptor {
            lanes: 1,
            workgroup_size: 1,
            workgroups: [1, 1, 1],
            quantum,
            fuel,
            generation: 7,
        },
        GuestMemory::empty(),
        None,
    )
    .unwrap()
}

#[test]
fn capabilities_are_session_bound_one_shot_and_failures_are_transactional() {
    let mut a = session(1, 1);
    let mut b = session(1, 1);
    let ta = a.run().unwrap().continuation.unwrap();
    let tb = b.run().unwrap().continuation.unwrap();
    let sa = a.snapshot();
    let sb = b.snapshot();
    let before = b.observation();
    let e = b.resume(ta, &sa, 1).unwrap_err();
    assert_eq!(e.error.class, "continuation_identity");
    assert_eq!(b.observation(), before);
    let out = a.resume(e.ticket, &sa, 1).unwrap();
    assert_eq!(out.status, RunStatus::Complete);
    assert!(a.run().is_err());
    assert!(b.run().is_err());
    // A byte-identical snapshot from another session cannot replace its issuer.
    assert_eq!(sa, sb);
    let out = b.resume(tb, &sb, 1).unwrap();
    assert_eq!(out.status, RunStatus::Complete);
}

#[test]
fn u32_refill_overflow_and_snapshot_tamper_preserve_live_state_and_authority() {
    let mut s = session(u32::MAX, 1);
    let ticket = s.run().unwrap().continuation.unwrap();
    let bytes = s.snapshot();
    let before = s.observation();
    let e = s.resume(ticket, &bytes, 2).unwrap_err();
    assert_eq!(e.error.class, "continuation_fuel");
    assert_eq!(s.observation(), before);
    let mut altered = bytes.clone();
    altered[0] ^= 1;
    let e = s.resume(e.ticket, &altered, 0).unwrap_err();
    assert_eq!(e.error.class, "continuation_identity");
    assert_eq!(s.observation(), before);
    assert_eq!(
        s.resume(e.ticket, &bytes, 0).unwrap().status,
        RunStatus::Complete
    );
}

#[test]
fn zero_fuel_and_invalid_launch_memory_and_boolean_inputs_are_explicit() {
    let mut s = session(0, 1);
    assert_eq!(s.run().unwrap().status, RunStatus::FuelExhausted);
    assert!(s.outputs().is_err());
    assert!(s.completed_memory().is_err());
    let mut b = ImageBuilder::default();
    b.register(ValueType::Bool).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    let image = b.finish().unwrap();
    let launch = LaunchDescriptor {
        lanes: 1,
        workgroup_size: 1,
        workgroups: [1, 1, 1],
        quantum: 1,
        fuel: 1,
        generation: 1,
    };
    assert!(
        CpuSession::new(
            verify(image.bytes(), image.trusted_digest()).unwrap(),
            launch,
            GuestMemory::empty(),
            Some(vec![vec![2]])
        )
        .is_err()
    );
    let wrong = LaunchDescriptor {
        workgroups: [2, 1, 1],
        ..launch
    };
    assert!(
        CpuSession::new(
            verify(image.bytes(), image.trusted_digest()).unwrap(),
            wrong,
            GuestMemory::empty(),
            None
        )
        .is_err()
    );
}

#[test]
fn dispatch_budget_rejects_excess_work_without_mutating_live_state() {
    let mut b = ImageBuilder::default();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    let image = b.finish().unwrap();
    let launch = LaunchDescriptor {
        lanes: MAX_LANES,
        workgroup_size: 256,
        workgroups: [MAX_LANES / 256, 1, 1],
        quantum: MAX_QUANTUM,
        fuel: MAX_QUANTUM,
        generation: 1,
    };
    let mut s = CpuSession::new(
        verify(image.bytes(), image.trusted_digest()).unwrap(),
        launch,
        GuestMemory::empty(),
        None,
    )
    .unwrap();
    let before = s.observation();
    assert_eq!(s.run().unwrap_err().class, "host_quota");
    assert_eq!(s.observation(), before);
}
