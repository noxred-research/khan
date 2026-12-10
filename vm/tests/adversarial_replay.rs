//! Replay fixtures for the sequenced continuation frame (capability + serialized snapshot). A frame that was
//! already accepted must fail when it is submitted again, and the failed attempt must not change live state
//! or consume the session's authority. Every call goes through `CpuSession::{run, resume, snapshot}`.
use khan_common_vm::*;

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn session(fuel: u32, quantum: u32) -> CpuSession {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("../generated/malformed.json")).unwrap();
    let program = verify(
        &bytes(corpus["good_image_hex"].as_str().unwrap()),
        TrustedDigest::from_trusted_source(
            bytes(corpus["good_trusted_digest"].as_str().unwrap())
                .try_into()
                .unwrap(),
        ),
    )
    .unwrap();
    CpuSession::new(
        program,
        LaunchDescriptor {
            lanes: 1,
            workgroup_size: 1,
            workgroups: [1, 1, 1],
            quantum,
            fuel,
            generation: 1,
        },
        GuestMemory::empty(),
        None,
    )
    .unwrap()
}

#[test]
fn an_accepted_snapshot_frame_cannot_be_replayed_against_a_later_checkpoint() {
    let mut vm = session(1, 1);
    let first = vm.run().unwrap();
    assert_eq!(first.status, RunStatus::FuelExhausted);
    let accepted = vm.snapshot();
    let second = vm
        .resume(first.continuation.unwrap(), &accepted, 3)
        .unwrap();
    assert_eq!(second.status, RunStatus::Yielded);
    let live = vm.snapshot();
    assert_ne!(
        accepted, live,
        "progress must change the serialized state or replay would be indistinguishable"
    );
    let before = vm.observation();
    let replay = vm
        .resume(second.continuation.unwrap(), &accepted, 0)
        .unwrap_err();
    assert_eq!(replay.error.class, "continuation_identity");
    assert_eq!(
        vm.observation(),
        before,
        "a replayed frame changed live state"
    );
    // The refused attempt returned the authority intact: the genuine frame is still accepted exactly once.
    let mut ticket = replay.ticket;
    for _ in 0..8 {
        let next = vm.resume(ticket, &vm.snapshot(), 0).unwrap();
        match next.continuation {
            Some(next_ticket) => ticket = next_ticket,
            None => {
                assert_eq!(next.status, RunStatus::Complete);
                return;
            }
        }
    }
    panic!("the checkpointed program did not complete");
}

#[test]
fn a_completed_session_refuses_a_second_dispatch_and_keeps_its_result() {
    let mut vm = session(1, 1);
    let first = vm.run().unwrap();
    let mut ticket = first.continuation.unwrap();
    let mut snapshot = vm.snapshot();
    let done = loop {
        let outcome = vm.resume(ticket, &snapshot, 3).unwrap();
        match outcome.continuation {
            Some(next) => {
                ticket = next;
                snapshot = vm.snapshot();
            }
            None => break outcome,
        }
    };
    assert_eq!(done.status, RunStatus::Complete);
    let finished = vm.observation();
    assert!(
        vm.run().is_err(),
        "a terminated session must refuse a second dispatch"
    );
    assert_eq!(vm.observation(), finished);
    assert_eq!(vm.outputs().unwrap()[0].bits, 5);
}
