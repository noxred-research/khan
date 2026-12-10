//! Lane-ownership adversarial fixtures for the shipped CPU session: a writer lane is never chosen by data and no two
//! invocations share a partition. Each test drives `CpuSession::{new, run}` (the public entry points) with a
//! program built through `ImageBuilder` and verified by the shipped verifier.
use khan_common_vm::*;

const LANES: u32 = 4;
const POISON: u32 = 9;

fn lane_store_program(partitions: u32) -> VerifiedProgram {
    let mut b = ImageBuilder::default();
    b.register(ValueType::U32).unwrap(); // output
    b.register(ValueType::U32).unwrap(); // lane id
    b.register(ValueType::U32).unwrap(); // data-chosen offset, supplied per lane
    b.output = Some(0);
    b.regions.push(RegionDescriptor {
        class: RegionClass::LanePartitioned,
        kind: ValueType::U32,
        base: 0,
        length: partitions,
        stride: 1,
        partitions,
        rights: 3,
    });
    b.emit(Opcode::LANE_ID, 1, 0, 0).unwrap();
    b.emit(Opcode::STORE_U32, 1, 0, 2).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    let image = b.finish().unwrap();
    verify(image.bytes(), image.trusted_digest()).unwrap()
}

fn launch(lanes: u32, workgroup_size: u32, workgroups: u32) -> LaunchDescriptor {
    LaunchDescriptor {
        lanes,
        workgroup_size,
        workgroups: [workgroups, 1, 1],
        quantum: 16,
        fuel: 16,
        generation: 1,
    }
}

fn poisoned() -> GuestMemory {
    GuestMemory {
        lane_partitioned: vec![POISON; LANES as usize],
        ..Default::default()
    }
}

fn offsets(per_lane: [u32; LANES as usize]) -> Option<Vec<Vec<u32>>> {
    Some(per_lane.iter().map(|offset| vec![0, 0, *offset]).collect())
}

#[test]
fn a_data_chosen_offset_cannot_move_a_write_into_another_lanes_partition() {
    let mut session = CpuSession::new(
        lane_store_program(LANES),
        launch(LANES, 1, LANES),
        poisoned(),
        offsets([0, 1, 0, u32::MAX]),
    )
    .unwrap();
    let outcome = session.run().unwrap();
    assert_eq!(outcome.status, RunStatus::Faulted);
    // Lane 1 chose offset 1 and lane 3 chose u32::MAX: both are outside their one-cell partition and fault.
    assert_eq!(session.lane(1).unwrap().fault, FAULT_BOUNDS);
    assert_eq!(session.lane(3).unwrap().fault, FAULT_BOUNDS);
    assert_eq!(session.lane(0).unwrap().fault, 0);
    assert_eq!(session.lane(2).unwrap().fault, 0);
    // Lane 1's attempted cell (1 + 1 = 2) still holds lane 2's own write, and lane 1/3 cells keep their poison.
    assert_eq!(
        session.audit_memory().lane_partitioned,
        [0, POISON, 2, POISON]
    );
}

#[test]
fn every_invocation_owns_exactly_its_own_partition_cell() {
    let mut session = CpuSession::new(
        lane_store_program(LANES),
        launch(LANES, 1, LANES),
        poisoned(),
        offsets([0, 0, 0, 0]),
    )
    .unwrap();
    assert_eq!(session.run().unwrap().status, RunStatus::Complete);
    // Four distinct invocation ids wrote four distinct cells; none collided and none stayed poisoned.
    assert_eq!(session.audit_memory().lane_partitioned, [0, 1, 2, 3]);
    let mut grouped = CpuSession::new(
        lane_store_program(LANES),
        launch(LANES, 2, LANES / 2),
        poisoned(),
        offsets([0, 0, 0, 0]),
    )
    .unwrap();
    assert_eq!(grouped.run().unwrap().status, RunStatus::Complete);
    assert_eq!(grouped.audit_memory().lane_partitioned, [0, 1, 2, 3]);
}

#[test]
fn launch_shapes_that_would_make_two_invocations_share_a_partition_are_refused_before_execution() {
    // Fewer partitions than lanes: lanes 2 and 3 would alias lanes 0 and 1.
    let aliasing = CpuSession::new(
        lane_store_program(2),
        launch(LANES, 1, LANES),
        poisoned(),
        offsets([0; 4]),
    );
    assert_eq!(aliasing.err().map(|e| e.class), Some("launch"));
    // A dispatch whose workgroup shape does not cover each lane exactly once.
    for (size, groups) in [(1, LANES - 1), (1, LANES + 1), (2, LANES), (0, LANES)] {
        let refused = CpuSession::new(
            lane_store_program(LANES),
            launch(LANES, size, groups),
            poisoned(),
            offsets([0; 4]),
        );
        assert_eq!(
            refused.err().map(|e| e.class),
            Some("launch"),
            "shape {size}x{groups}"
        );
    }
    let mut oversized = launch(LANES, 1, LANES);
    oversized.workgroups = [LANES, 2, 1];
    assert_eq!(
        CpuSession::new(
            lane_store_program(LANES),
            oversized,
            poisoned(),
            offsets([0; 4])
        )
        .err()
        .map(|e| e.class),
        Some("launch")
    );
}
