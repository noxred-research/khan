//! Native production CPU oracle and independently stated manual Wasm goldens.
use khan_common_vm::*;
use serde_json::{Value, json};

#[allow(clippy::too_many_arguments)]
fn case(
    name: &str,
    builder: ImageBuilder,
    memory: GuestMemory,
    initial: Option<Vec<Vec<u32>>>,
    lanes: u32,
    fuel: u32,
    quantum: u32,
    refills: &[u32],
    manual: Value,
) -> Value {
    let image = builder.finish().unwrap();
    let launch = LaunchDescriptor {
        lanes,
        workgroup_size: 1,
        workgroups: [lanes, 1, 1],
        quantum,
        fuel,
        generation: 7,
    };
    let options = json!({"bytecode":image.bytes(),"trustedBytecodeSha256":image.trusted_digest().bytes().iter().map(|b|format!("{b:02x}")).collect::<String>(),
        "launch":{"lanes":lanes,"workgroup_size":1,"workgroups":[lanes,1,1],"quantum":quantum,"fuel":fuel,"generation":7},
        "memory":{"read_only":memory.read_only,"lane_partitioned":memory.lane_partitioned,"atomic":memory.atomic},"initial":initial});
    let mut cpu = CpuSession::new(
        verify(image.bytes(), image.trusted_digest()).unwrap(),
        launch,
        memory,
        initial,
    )
    .unwrap();
    let mut outcome = cpu.run().unwrap();
    let mut history = vec![cpu.observation()];
    for refill in refills {
        outcome = cpu
            .resume(
                outcome.continuation.take().unwrap(),
                &cpu.snapshot(),
                *refill,
            )
            .unwrap();
        history.push(cpu.observation());
    }
    let last = history.last().unwrap();
    for (key, value) in manual.as_object().unwrap() {
        let actual = if key == "faults" {
            json!(
                last["lanes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|l| l["fault"].clone())
                    .collect::<Vec<_>>()
            )
        } else {
            last[key].clone()
        };
        assert_eq!(actual, *value, "manual native oracle {name}: {key}");
    }
    json!({"name":name,"options":options,"refills":refills,"manual":manual,"cpu":history})
}
fn binary(op: Opcode, kind: ValueType, a: u32, b: u32) -> ImageBuilder {
    let mut builder = ImageBuilder::default();
    for _ in 0..3 {
        builder.register(kind).unwrap();
    }
    builder.output = Some(2);
    builder.constant(0, kind, a).unwrap();
    builder.constant(1, kind, b).unwrap();
    builder.emit(op, 2, 0, 1).unwrap();
    builder.emit(Opcode::HALT, 0, 0, 0).unwrap();
    builder
}
/// A deterministic malformed-image corpus with the native verdict of each image, for the Wasm build to reproduce: the shipped
/// per-class fixtures, every single-bit flip of the good image (content digest re-embedded), every truncation and boundary
/// words. The verdict is the verifier class, `accepted`, or `session:<class>` when verification passes but the fixed launch
/// used by the Wasm tests refuses the program.
fn malformed_corpus() -> Value {
    use sha2::{Digest, Sha256};
    let fixtures: Value =
        serde_json::from_str(include_str!("../generated/malformed.json")).unwrap();
    let unhex = |text: &str| -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    };
    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
    let digest = |bytes: &[u8]| -> [u8; 32] { Sha256::digest(bytes).into() };
    let reseal = |raw: &[u8]| -> Vec<u8> {
        let mut bytes = raw.to_vec();
        bytes[64..96].fill(0);
        let content = digest(&bytes);
        bytes[64..96].copy_from_slice(&content);
        bytes
    };
    let verdict = |raw: &[u8], trusted: [u8; 32]| -> String {
        match verify(raw, TrustedDigest::from_trusted_source(trusted)) {
            Err(error) => error.class.to_owned(),
            Ok(program) => {
                let launch = LaunchDescriptor {
                    lanes: 1,
                    workgroup_size: 1,
                    workgroups: [1, 1, 1],
                    quantum: 8,
                    fuel: 8,
                    generation: 7,
                };
                match CpuSession::new(program, launch, GuestMemory::empty(), None) {
                    Ok(_) => "accepted".to_owned(),
                    Err(error) => format!("session:{}", error.class),
                }
            }
        }
    };
    let mut cases = Vec::new();
    let mut add = |family: &str, raw: Vec<u8>, trusted: [u8; 32]| {
        cases.push(json!({"family": family, "image_hex": hex(&raw), "trusted_digest": hex(&trusted), "native": verdict(&raw, trusted)}));
    };
    for f in fixtures["fixtures"].as_array().unwrap() {
        add(
            "fixture",
            unhex(f["image_hex"].as_str().unwrap()),
            unhex(f["trusted_digest"].as_str().unwrap())
                .try_into()
                .unwrap(),
        );
    }
    let good = unhex(fixtures["good_image_hex"].as_str().unwrap());
    for bit in 0..good.len() * 8 {
        let mut raw = good.clone();
        raw[bit / 8] ^= 1 << (bit % 8);
        let raw = reseal(&raw);
        let trusted = digest(&raw);
        add("bit_flip_resealed", raw, trusted);
    }
    for length in 0..good.len() {
        add("truncate", good[..length].to_vec(), digest(&good[..length]));
    }
    for word in 0..good.len() / 4 {
        for value in [0u32, 1, 2, 3, 4, 0x7fff_ffff, 0x8000_0000, 0xffff_ffff] {
            let mut raw = good.clone();
            raw[word * 4..word * 4 + 4].copy_from_slice(&value.to_le_bytes());
            if raw == good {
                continue;
            }
            let raw = reseal(&raw);
            let trusted = digest(&raw);
            add("word_boundary_resealed", raw, trusted);
        }
    }
    json!({"abi": "common32-wasm-v1", "schema_digest": fixtures["schema_digest"], "cases": cases})
}

fn main() {
    let mut cases = Vec::new();
    for (name, op, kind, a, b, result) in [
        ("add", Opcode::ADD_U32, ValueType::U32, 2, 3, 5),
        ("wrap", Opcode::ADD_U32, ValueType::U32, u32::MAX, 1, 0),
        (
            "signed_div",
            Opcode::DIV_I32,
            ValueType::I32,
            (-7i32) as u32,
            3,
            (-2i32) as u32,
        ),
        (
            "shift",
            Opcode::SHR_I32,
            ValueType::I32,
            0x80000000,
            31,
            u32::MAX,
        ),
        ("rotate", Opcode::ROTR_U32, ValueType::U32, 1, 1, 0x80000000),
        ("boolean", Opcode::AND_Bool, ValueType::Bool, 1, 0, 0),
    ] {
        cases.push(case(
            name,
            binary(op, kind, a, b),
            GuestMemory::empty(),
            None,
            1,
            8,
            8,
            &[],
            json!({"status":"Complete","outputs":[result],"executed":4,"padding":4}),
        ));
    }
    for (name, op, kind, a, b, fault) in [
        (
            "div_zero",
            Opcode::DIV_U32,
            ValueType::U32,
            7,
            0,
            FAULT_DIV_ZERO,
        ),
        (
            "div_overflow",
            Opcode::DIV_I32,
            ValueType::I32,
            0x80000000,
            u32::MAX,
            FAULT_DIV_OVERFLOW,
        ),
        (
            "shift_fault",
            Opcode::SHL_U32,
            ValueType::U32,
            1,
            32,
            FAULT_SHIFT,
        ),
    ] {
        cases.push(case(
            name,
            binary(op, kind, a, b),
            GuestMemory::empty(),
            None,
            1,
            8,
            8,
            &[],
            json!({"status":"Faulted","outputs":null,"faults":[fault],"executed":3,"padding":5}),
        ));
    }
    cases.push(case(
        "fuel",
        binary(Opcode::ADD_U32, ValueType::U32, 2, 3),
        GuestMemory::empty(),
        None,
        1,
        1,
        2,
        &[5, 0],
        json!({"status":"Complete","outputs":[5],"executed":4,"padding":1,"fuel":1}),
    ));
    let mut control = ImageBuilder::default();
    control.register(ValueType::U32).unwrap();
    control.register(ValueType::U32).unwrap();
    control.register(ValueType::Bool).unwrap();
    control.output = Some(1);
    control.stack_limit = 1;
    control.constant(0, ValueType::U32, 9).unwrap();
    control.emit(Opcode::PUSH, 0, 0, 0).unwrap();
    control.emit(Opcode::POP, 1, 0, 0).unwrap();
    control.emit(Opcode::BR_FALSE, 2, 20, 0).unwrap();
    control.emit(Opcode::TRAP, 0, 0, 0).unwrap();
    control.emit(Opcode::JUMP, 24, 0, 0).unwrap();
    control.emit(Opcode::HALT, 0, 0, 0).unwrap();
    cases.push(case(
        "control",
        control,
        GuestMemory::empty(),
        None,
        1,
        8,
        8,
        &[],
        json!({"status":"Complete","outputs":[9],"executed":6,"padding":2}),
    ));
    let mut memory = ImageBuilder::default();
    for _ in 0..3 {
        memory.register(ValueType::U32).unwrap();
    }
    memory.output = Some(0);
    memory.regions = vec![
        RegionDescriptor {
            class: RegionClass::ReadOnly,
            kind: ValueType::U32,
            base: 0,
            length: 2,
            stride: 0,
            partitions: 0,
            rights: 1,
        },
        RegionDescriptor {
            class: RegionClass::LanePartitioned,
            kind: ValueType::U32,
            base: 0,
            length: 2,
            stride: 1,
            partitions: 2,
            rights: 3,
        },
        RegionDescriptor {
            class: RegionClass::AtomicOnly,
            kind: ValueType::U32,
            base: 0,
            length: 1,
            stride: 0,
            partitions: 0,
            rights: 4,
        },
    ];
    memory.emit(Opcode::LANE_ID, 1, 0, 0).unwrap();
    memory.constant(2, ValueType::U32, 0).unwrap();
    memory.emit(Opcode::LOAD_U32, 0, 0, 1).unwrap();
    memory.emit(Opcode::STORE_U32, 0, 1, 2).unwrap();
    memory.emit(Opcode::ATOMIC_ADD_U32, 0, 2, 2).unwrap();
    memory.emit(Opcode::HALT, 0, 0, 0).unwrap();
    cases.push(case("memory_lanes", memory, GuestMemory { read_only: vec![2,3], lane_partitioned: vec![0,0], atomic: vec![u32::MAX] }, None, 2, 12, 3, &[0], json!({"status":"Complete","outputs":[2,3],"memory":{"read_only":[2,3],"lane_partitioned":[2,3],"atomic":[4]},"executed":12,"padding":0,"fuel":6})));
    let mut bounds = ImageBuilder::default();
    bounds.register(ValueType::U32).unwrap();
    bounds.register(ValueType::U32).unwrap();
    bounds.output = Some(0);
    bounds.regions.push(RegionDescriptor {
        class: RegionClass::ReadOnly,
        kind: ValueType::U32,
        base: 0,
        length: 1,
        stride: 0,
        partitions: 0,
        rights: 1,
    });
    bounds.constant(1, ValueType::U32, 1).unwrap();
    bounds.emit(Opcode::LOAD_U32, 0, 0, 1).unwrap();
    bounds.emit(Opcode::HALT, 0, 0, 0).unwrap();
    cases.push(case(
        "bounds",
        bounds,
        GuestMemory {
            read_only: vec![7],
            ..GuestMemory::default()
        },
        None,
        1,
        8,
        8,
        &[],
        json!({"status":"Faulted","outputs":null,"faults":[FAULT_BOUNDS],"executed":2,"padding":6}),
    ));
    let mut inputs = ImageBuilder::default();
    inputs.register(ValueType::U32).unwrap();
    inputs.output = Some(0);
    inputs.emit(Opcode::HALT, 0, 0, 0).unwrap();
    cases.push(case(
        "initial",
        inputs,
        GuestMemory::empty(),
        Some(vec![vec![11], vec![22]]),
        2,
        4,
        4,
        &[],
        json!({"status":"Complete","outputs":[11,22],"executed":2,"padding":6}),
    ));
    let mut looping = ImageBuilder::default();
    looping.emit(Opcode::JUMP, 0, 0, 0).unwrap();
    cases.push(case("loop", looping, GuestMemory::empty(), None, 64, u32::MAX, MAX_QUANTUM, &[], json!({"status":"Yielded","outputs":null,"executed":64u64 * u64::from(MAX_QUANTUM),"padding":0})));
    let path = std::env::args().nth(1).expect("output path");
    let malformed = std::path::Path::new(&path).with_file_name("malformed-wasm-corpus.json");
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&json!({"abi":"common32-wasm-v1","cases":cases})).unwrap(),
    )
    .unwrap();
    std::fs::write(malformed, serde_json::to_vec(&malformed_corpus()).unwrap()).unwrap();
}
