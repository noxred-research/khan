use khan_common_vm::*;
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[allow(clippy::too_many_arguments)]
fn compare(
    builder: ImageBuilder,
    memory: GuestMemory,
    initial: Option<Vec<Vec<u32>>>,
    lanes: u32,
    fuel: u32,
    quantum: u32,
    refills: &[u32],
    expected: Value,
) {
    let image = builder.finish().unwrap();
    let proof = verify(image.bytes(), image.trusted_digest()).unwrap();
    let launch = LaunchDescriptor {
        lanes,
        workgroup_size: 1,
        workgroups: [lanes, 1, 1],
        fuel,
        quantum,
        generation: 3,
    };
    let input = json!({"verified":proof.reference_view(),"launch":{"lanes":lanes,"fuel":fuel,"quantum":quantum},"memory":{"read_only":memory.read_only,"lane_partitioned":memory.lane_partitioned,"atomic":memory.atomic},"initial":initial,"refills":refills});
    let mut cpu = CpuSession::new(proof, launch, memory, initial).unwrap();
    let mut result = cpu.run().unwrap();
    for refill in refills {
        let ticket = result.continuation.take().unwrap();
        result = cpu.resume(ticket, &cpu.snapshot(), *refill).unwrap();
    }
    let actual = cpu.observation();
    for (key, value) in expected.as_object().unwrap() {
        let checked = if ["faults", "zero_flags", "registers"].contains(&key.as_str()) {
            let field = match key.as_str() {
                "faults" => "fault",
                "zero_flags" => "zero",
                _ => "registers",
            };
            json!(
                actual["lanes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| s[field].clone())
                    .collect::<Vec<_>>()
            )
        } else {
            actual[key].clone()
        };
        assert_eq!(&checked, value, "manual oracle {key}");
    }
    let reference = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("generated/reference.py");
    let mut child = Command::new("python3")
        .arg(reference)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(serde_json::to_string(&input).unwrap().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let reference: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        actual, reference,
        "actual generated CPU/reference differential"
    );
    println!(
        "DIFFERENTIAL_CASE {}",
        json!({"image_digest":input["verified"]["digest"],"opcodes":input["verified"]["instructions"].as_array().unwrap().iter().map(|w|w[0].clone()).collect::<Vec<_>>(),"manual_oracle":expected,"cpu_equals_independent_reference":true})
    );
}

#[test]
fn halted_and_faulted_lanes_preserve_registers_flags_and_first_fault() {
    let mut b = binary(Opcode::ADD_U32, ValueType::U32, 0, 0);
    b.constant(2, ValueType::U32, 42).unwrap();
    compare(
        b,
        GuestMemory::empty(),
        None,
        1,
        8,
        8,
        &[],
        json!({"status":"Complete","outputs":[0],"registers":[[0,0,0]],"zero_flags":[1],"executed":5,"padding":3}),
    );
    let mut b = ImageBuilder::default();
    for _ in 0..3 {
        b.register(ValueType::U32).unwrap();
    }
    b.output = Some(0);
    b.constant(0, ValueType::U32, 1).unwrap();
    b.emit(Opcode::ADD_U32, 2, 1, 1).unwrap();
    b.emit(Opcode::DIV_U32, 0, 0, 1).unwrap();
    b.constant(0, ValueType::U32, 99).unwrap();
    b.emit(Opcode::TRAP, 0, 0, 0).unwrap();
    compare(
        b,
        GuestMemory::empty(),
        None,
        1,
        8,
        8,
        &[],
        json!({"status":"Faulted","outputs":null,"registers":[[1,0,0]],"zero_flags":[1],"faults":[FAULT_DIV_ZERO],"executed":3,"padding":5}),
    );
}

fn binary(op: Opcode, kind: ValueType, left: u32, right: u32) -> ImageBuilder {
    let mut b = ImageBuilder::default();
    for t in [kind, kind, kind] {
        b.register(t).unwrap();
    }
    b.output = Some(2);
    b.constant(0, kind, left).unwrap();
    b.constant(1, kind, right).unwrap();
    b.constant(2, kind, 0x55).unwrap();
    b.emit(op, 2, 0, 1).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    b
}

#[test]
fn independent_manual_integer_fault_and_shift_goldens() {
    for (op, ty, a, b, result) in [
        (Opcode::ADD_U32, ValueType::U32, u32::MAX, 1, 0),
        (Opcode::SUB_I32, ValueType::I32, 0, 1, u32::MAX),
        (Opcode::MUL_U32, ValueType::U32, 0x80000000, 2, 0),
        (
            Opcode::DIV_I32,
            ValueType::I32,
            (-7i32) as u32,
            3,
            (-2i32) as u32,
        ),
        (Opcode::REM_I32, ValueType::I32, (-7i32) as u32, 3, u32::MAX),
        (Opcode::SHR_I32, ValueType::I32, 0x80000000, 31, u32::MAX),
        (Opcode::SHR_U32, ValueType::U32, 0x80000000, 31, 1),
        (Opcode::SHL_U32, ValueType::U32, 1, 31, 0x80000000),
        (Opcode::ROTL_U32, ValueType::U32, 1, 32, 1),
        (Opcode::ROTR_U32, ValueType::U32, 1, 1, 0x80000000),
        (Opcode::ADD_I32, ValueType::I32, 0x7fffffff, 1, 0x80000000),
        (Opcode::SUB_U32, ValueType::U32, 0, 1, u32::MAX),
        (Opcode::MUL_I32, ValueType::I32, u32::MAX, 2, (-2i32) as u32),
        (Opcode::DIV_U32, ValueType::U32, u32::MAX, 2, 0x7fffffff),
        (Opcode::REM_U32, ValueType::U32, u32::MAX, 2, 1),
        (Opcode::SHL_I32, ValueType::I32, 1, 31, 0x80000000),
        (Opcode::BIT_AND_I32, ValueType::I32, 0xff, 0x5a, 0x5a),
        (Opcode::BIT_AND_U32, ValueType::U32, 0xff, 0x5a, 0x5a),
        (Opcode::BIT_OR_I32, ValueType::I32, 0x50, 0x0a, 0x5a),
        (Opcode::BIT_OR_U32, ValueType::U32, 0x50, 0x0a, 0x5a),
        (Opcode::BIT_XOR_I32, ValueType::I32, 0xff, 0x5a, 0xa5),
        (Opcode::BIT_XOR_U32, ValueType::U32, 0xff, 0x5a, 0xa5),
    ] {
        compare(
            binary(op, ty, a, b),
            GuestMemory::empty(),
            None,
            1,
            8,
            8,
            &[],
            json!({"status":"Complete","outputs":[result],"executed":5,"padding":3}),
        );
    }
    for (op, ty, a, b, fault) in [
        (Opcode::DIV_I32, ValueType::I32, 1, 0, FAULT_DIV_ZERO),
        (Opcode::REM_U32, ValueType::U32, 1, 0, FAULT_DIV_ZERO),
        (
            Opcode::DIV_I32,
            ValueType::I32,
            0x80000000,
            u32::MAX,
            FAULT_DIV_OVERFLOW,
        ),
        (
            Opcode::REM_I32,
            ValueType::I32,
            0x80000000,
            u32::MAX,
            FAULT_DIV_OVERFLOW,
        ),
        (Opcode::SHL_U32, ValueType::U32, 1, 32, FAULT_SHIFT),
        (Opcode::SHR_I32, ValueType::I32, 1, u32::MAX, FAULT_SHIFT),
    ] {
        compare(
            binary(op, ty, a, b),
            GuestMemory::empty(),
            None,
            1,
            8,
            8,
            &[],
            json!({"status":"Faulted","outputs":null,"executed":4,"padding":4,"faults":[fault]}),
        );
        let mut cpu = CpuSession::new(
            verify(
                binary(op, ty, a, b).finish().unwrap().bytes(),
                binary(op, ty, a, b).finish().unwrap().trusted_digest(),
            )
            .unwrap(),
            LaunchDescriptor {
                lanes: 1,
                workgroup_size: 1,
                workgroups: [1, 1, 1],
                fuel: 8,
                quantum: 8,
                generation: 1,
            },
            GuestMemory::empty(),
            None,
        )
        .unwrap();
        cpu.run().unwrap();
        let s = cpu.lane(0).unwrap();
        assert_eq!(s.fault, fault);
        assert_eq!(s.registers()[2], 0x55);
        assert_eq!(s.zero, 0);
    }
}

#[test]
fn independent_boolean_unary_comparison_and_control_goldens() {
    for (op, kind, a, b, result) in [
        (Opcode::EQ_I32, ValueType::I32, u32::MAX, u32::MAX, 1),
        (Opcode::EQ_U32, ValueType::U32, 2, 3, 0),
        (Opcode::LT_I32, ValueType::I32, u32::MAX, 0, 1),
        (Opcode::LT_U32, ValueType::U32, u32::MAX, 0, 0),
        (Opcode::EQ_Bool, ValueType::Bool, 1, 1, 1),
        (Opcode::AND_Bool, ValueType::Bool, 1, 0, 0),
        (Opcode::OR_Bool, ValueType::Bool, 1, 0, 1),
    ] {
        let mut v = ImageBuilder::default();
        v.register(kind).unwrap();
        v.register(kind).unwrap();
        v.register(ValueType::Bool).unwrap();
        v.output = Some(2);
        v.constant(0, kind, a).unwrap();
        v.constant(1, kind, b).unwrap();
        v.emit(op, 2, 0, 1).unwrap();
        v.emit(Opcode::HALT, 0, 0, 0).unwrap();
        compare(
            v,
            GuestMemory::empty(),
            None,
            1,
            8,
            8,
            &[],
            json!({"status":"Complete","outputs":[result],"executed":4,"padding":4}),
        );
    }
    for (op, kind, input, result) in [
        (Opcode::NEG_I32, ValueType::I32, 0x80000000, 0x80000000),
        (Opcode::NEG_U32, ValueType::U32, 1, u32::MAX),
        (Opcode::BIT_NOT_I32, ValueType::I32, 0, u32::MAX),
        (Opcode::BIT_NOT_U32, ValueType::U32, u32::MAX, 0),
        (Opcode::NOT_Bool, ValueType::Bool, 1, 0),
    ] {
        let mut b = ImageBuilder::default();
        b.register(kind).unwrap();
        b.register(kind).unwrap();
        b.output = Some(1);
        b.constant(0, kind, input).unwrap();
        b.emit(op, 1, 0, 0).unwrap();
        b.emit(Opcode::HALT, 0, 0, 0).unwrap();
        compare(
            b,
            GuestMemory::empty(),
            None,
            1,
            8,
            8,
            &[],
            json!({"status":"Complete","outputs":[result],"executed":3,"padding":5}),
        );
    }
    let mut b = ImageBuilder::default();
    b.register(ValueType::U32).unwrap();
    b.register(ValueType::U32).unwrap();
    b.register(ValueType::Bool).unwrap();
    b.output = Some(1);
    b.stack_limit = 1;
    b.constant(0, ValueType::U32, 9).unwrap();
    b.emit(Opcode::PUSH, 0, 0, 0).unwrap();
    b.emit(Opcode::POP, 1, 0, 0).unwrap();
    b.emit(Opcode::MOV, 0, 1, 0).unwrap();
    b.emit(Opcode::NOP, 0, 0, 0).unwrap();
    b.emit(Opcode::BR_FALSE, 2, 28, 0).unwrap();
    b.emit(Opcode::TRAP, 0, 0, 0).unwrap();
    b.emit(Opcode::JUMP, 32, 0, 0).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    compare(
        b,
        GuestMemory::empty(),
        None,
        1,
        12,
        12,
        &[],
        json!({"status":"Complete","outputs":[9],"executed":8,"padding":4}),
    );
    let mut b = ImageBuilder::default();
    b.emit(Opcode::TRAP, 0, 0, 0).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    compare(
        b,
        GuestMemory::empty(),
        None,
        1,
        4,
        4,
        &[],
        json!({"status":"Faulted","outputs":null,"executed":1,"padding":3,"faults":[FAULT_EXPLICIT_TRAP]}),
    );
}

#[test]
fn independent_lane_partition_atomic_and_fuel_goldens() {
    let mut b = ImageBuilder::default();
    for _ in 0..3 {
        b.register(ValueType::U32).unwrap();
    }
    b.output = Some(0);
    b.regions.push(RegionDescriptor {
        class: RegionClass::ReadOnly,
        kind: ValueType::U32,
        base: 0,
        length: 2,
        stride: 0,
        partitions: 0,
        rights: 1,
    });
    b.regions.push(RegionDescriptor {
        class: RegionClass::LanePartitioned,
        kind: ValueType::U32,
        base: 0,
        length: 2,
        stride: 1,
        partitions: 2,
        rights: 3,
    });
    b.regions.push(RegionDescriptor {
        class: RegionClass::AtomicOnly,
        kind: ValueType::U32,
        base: 0,
        length: 1,
        stride: 0,
        partitions: 0,
        rights: 4,
    });
    b.emit(Opcode::LANE_ID, 1, 0, 0).unwrap();
    b.constant(2, ValueType::U32, 0).unwrap();
    b.emit(Opcode::LOAD_U32, 0, 0, 1).unwrap();
    b.emit(Opcode::STORE_U32, 0, 1, 2).unwrap();
    b.emit(Opcode::ATOMIC_ADD_U32, 0, 2, 2).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    compare(
        b,
        GuestMemory {
            read_only: vec![2, 3],
            lane_partitioned: vec![0, 0],
            atomic: vec![u32::MAX],
        },
        None,
        2,
        12,
        3,
        &[0],
        json!({"status":"Complete","outputs":[2,3],"memory":{"read_only":[2,3],"lane_partitioned":[2,3],"atomic":[4]},"executed":12,"padding":0,"fuel":6}),
    );
    compare(
        binary(Opcode::ADD_U32, ValueType::U32, 2, 3),
        GuestMemory::empty(),
        None,
        1,
        1,
        3,
        &[7, 0],
        json!({"status":"Complete","outputs":[5],"executed":5,"padding":2,"fuel":1}),
    );
    let mut b = ImageBuilder::default();
    for _ in 0..2 {
        b.register(ValueType::I32).unwrap();
    }
    let offset = b.register(ValueType::U32).unwrap();
    b.output = Some(1);
    b.regions.push(RegionDescriptor {
        class: RegionClass::LanePartitioned,
        kind: ValueType::I32,
        base: 0,
        length: 1,
        stride: 1,
        partitions: 1,
        rights: 3,
    });
    b.constant(0, ValueType::I32, u32::MAX).unwrap();
    b.constant(offset, ValueType::U32, 0).unwrap();
    b.emit(Opcode::STORE_I32, 0, 0, offset).unwrap();
    b.emit(Opcode::LOAD_I32, 1, 0, offset).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    compare(
        b,
        GuestMemory {
            lane_partitioned: vec![0],
            ..Default::default()
        },
        None,
        1,
        8,
        8,
        &[],
        json!({"status":"Complete","outputs":[u32::MAX],"executed":5,"padding":3}),
    );
    let mut b = ImageBuilder::default();
    b.register(ValueType::U32).unwrap();
    b.register(ValueType::U32).unwrap();
    b.output = Some(0);
    b.regions.push(RegionDescriptor {
        class: RegionClass::ReadOnly,
        kind: ValueType::U32,
        base: 0,
        length: 1,
        stride: 0,
        partitions: 0,
        rights: 1,
    });
    b.constant(0, ValueType::U32, 85).unwrap();
    b.constant(1, ValueType::U32, 1).unwrap();
    b.emit(Opcode::LOAD_U32, 0, 0, 1).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    compare(
        b,
        GuestMemory {
            read_only: vec![7],
            ..Default::default()
        },
        None,
        1,
        8,
        8,
        &[],
        json!({"status":"Faulted","outputs":null,"executed":3,"padding":5,"faults":[FAULT_BOUNDS]}),
    );
}
