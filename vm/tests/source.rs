#![cfg(feature = "source")]
use khan_common_vm::*;

fn execute(source: &str) -> u32 {
    let checked = khan::compile(source).unwrap();
    let kir = khan::kir::lower(&checked).unwrap();
    let image = source::from_kir(&kir, "main").unwrap();
    let program = verify(image.bytes(), image.trusted_digest()).unwrap();
    let launch = LaunchDescriptor {
        lanes: 1,
        workgroup_size: 1,
        workgroups: [1, 1, 1],
        quantum: 64,
        fuel: 4096,
        generation: 1,
    };
    let mut session = CpuSession::new(program, launch, GuestMemory::empty(), None).unwrap();
    let mut outcome = session.run().unwrap();
    while let Some(ticket) = outcome.continuation {
        outcome = session.resume(ticket, &session.snapshot(), 0).unwrap();
    }
    assert_eq!(outcome.status, RunStatus::Complete);
    let reference = khan::eval::execute(&checked, "main", vec![], &Default::default()).unwrap();
    let expected = match reference.values[0] {
        khan::eval::Value::I32(v) => v as u32,
        _ => panic!("non-i32 source reference"),
    };
    let output = session.outputs().unwrap()[0].bits;
    assert_eq!(output, expected, "actual source reference/VM differential");
    output
}

#[test]
fn actual_checked_kir_scalar_branch_and_loop_execute() {
    assert_eq!(execute("fn main()->i32 {2i32 3i32 +}"), 5);
    assert_eq!(execute("fn main()->i32 {true if {7i32}else {9i32}}"), 7);
    assert_eq!(
        execute("fn main()->i32 {0i32 while {dup 5i32 <}{1i32 +}}"),
        5
    );
    assert_eq!(
        execute(
            "fn main()->i32 {1i32 2i32 0i32 while {dup 1i32 <}{1i32 + rot rot swap rot} drop drop}"
        ),
        2
    );
}

#[test]
fn unsupported_actual_source_fails_closed() {
    for source in [
        "fn main()->f32 {2f32}",
        "fn main()->i64 {2i64}",
        "fn helper()->i32 {2i32} fn main()->i32 {helper}",
    ] {
        let checked = khan::compile(source).unwrap();
        let kir = khan::kir::lower(&checked).unwrap();
        assert!(source::from_kir(&kir, "main").is_err(), "{source}");
    }
}

#[test]
fn actual_checked_gpu_kernel_maps_proven_lane_index_and_wraps() {
    let proof=khan::gpu::compile("kernel add(in x Buffer<u32>,inout y Buffer<u32>){y gpu.index x gpu.index gpu.load 1u32 gpu.add.wrap gpu.store}",&Default::default(),&Default::default()).unwrap();
    let adapter = source::from_kernel(&proof, 2).unwrap();
    let vm = verify(adapter.image().bytes(), adapter.image().trusted_digest()).unwrap();
    let mut session = CpuSession::new(
        vm,
        LaunchDescriptor {
            lanes: 2,
            workgroup_size: 1,
            workgroups: [2, 1, 1],
            quantum: 64,
            fuel: 64,
            generation: 1,
        },
        GuestMemory {
            read_only: vec![u32::MAX, 2],
            lane_partitioned: vec![9, 9],
            atomic: vec![],
        },
        None,
    )
    .unwrap();
    assert_eq!(session.run().unwrap().status, RunStatus::Complete);
    assert_eq!(session.completed_memory().unwrap().lane_partitioned, [0, 3]);
    let reference = khan::gpu::evaluate(
        &proof,
        2,
        &[],
        vec![
            khan::gpu::StorageData::U32(vec![u32::MAX, 2]),
            khan::gpu::StorageData::U32(vec![9, 9]),
        ],
    )
    .unwrap();
    assert_eq!(
        reference[1],
        khan::gpu::StorageData::U32(session.completed_memory().unwrap().lane_partitioned.clone())
    );
    let unsupported = khan::gpu::compile(
        "kernel f(inout y Buffer<f32>){y gpu.index 1f32 gpu.store}",
        &Default::default(),
        &Default::default(),
    )
    .unwrap();
    assert!(source::from_kernel(&unsupported, 2).is_err());
}

#[test]
fn checked_kernel_uniform_scalar_select_and_kir_input_mapping_execute() {
    use khan::gpu::{self, Scalar, StorageData};
    let proof=gpu::compile("kernel choice(inout y Buffer<u32>,flag bool,a u32,b u32){y gpu.index a b flag select gpu.store}",&Default::default(),&Default::default()).unwrap();
    for flag in [false, true] {
        let adapter = source::from_kernel(&proof, 2).unwrap();
        let parameters = [Scalar::Bool(flag), Scalar::U32(7), Scalar::U32(9)];
        let initial = adapter.initial_registers(&parameters).unwrap();
        assert_eq!(initial[0], initial[1]);
        let mut session = CpuSession::new(
            verify(adapter.image().bytes(), adapter.image().trusted_digest()).unwrap(),
            LaunchDescriptor {
                lanes: 2,
                workgroup_size: 1,
                workgroups: [2, 1, 1],
                quantum: 64,
                fuel: 64,
                generation: 1,
            },
            GuestMemory {
                lane_partitioned: vec![0, 0],
                ..Default::default()
            },
            Some(initial),
        )
        .unwrap();
        assert_eq!(session.run().unwrap().status, RunStatus::Complete);
        let expected = if flag { 9 } else { 7 };
        assert_eq!(
            session.completed_memory().unwrap().lane_partitioned,
            [expected, expected]
        );
        assert_eq!(
            gpu::evaluate(&proof, 2, &parameters, vec![StorageData::U32(vec![0, 0])]).unwrap()[0],
            StorageData::U32(vec![expected, expected])
        );
        assert!(
            adapter
                .initial_registers(&[Scalar::U32(1), Scalar::U32(7), Scalar::U32(9)])
                .is_err()
        );
    }
    let checked = khan::compile("fn main(x i32)->i32 {x 1i32 +}").unwrap();
    let kir = khan::kir::lower(&checked).unwrap();
    let image = source::from_kir(&kir, "main").unwrap();
    let program = verify(image.bytes(), image.trusted_digest()).unwrap();
    let mut row = vec![0; program.register_types().len()];
    assert_eq!(image.source_inputs().len(), 1);
    row[image.source_inputs()[0] as usize] = 41;
    let mut s = CpuSession::new(
        program,
        LaunchDescriptor {
            lanes: 1,
            workgroup_size: 1,
            workgroups: [1, 1, 1],
            quantum: 64,
            fuel: 64,
            generation: 1,
        },
        GuestMemory::empty(),
        Some(vec![row]),
    )
    .unwrap();
    assert_eq!(s.run().unwrap().status, RunStatus::Complete);
    assert_eq!(s.outputs().unwrap()[0].bits, 42);
}
