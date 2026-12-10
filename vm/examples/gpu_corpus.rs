//! Real verifier/CPU/reference oracle and immutable WGSL packages for browser execution.
#[path = "gpu_qualification_corpus.rs"]
mod qualification;
use khan_common_vm::wgsl::{DispatchForm, emit};
use khan_common_vm::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut result, "{byte:02x}").expect("String write");
    }
    result
}
#[allow(clippy::too_many_arguments)]
fn case(
    root: &Path,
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
    let proof = verify(image.bytes(), image.trusted_digest()).unwrap();
    let verified = proof.reference_view();
    let packages = [
        ("switch", DispatchForm::Switch),
        ("select-chain", DispatchForm::SelectChain),
    ]
    .into_iter()
    .map(|(form, strategy)| {
        let package = emit(&proof, strategy).unwrap();
        let filename = format!("{name}-{form}.vm.json");
        let shader = format!("{name}-{form}.wgsl");
        std::fs::write(root.join(&filename), package.bytes()).unwrap();
        std::fs::write(root.join(&shader), package.wgsl()).unwrap();
        json!({"form":form,"artifact":filename,"shader":shader,"sha256":hex(&package.digest())})
    })
    .collect::<Vec<_>>();
    let launch = LaunchDescriptor {
        lanes,
        workgroup_size: 1,
        workgroups: [lanes, 1, 1],
        fuel,
        quantum,
        generation: 7,
    };
    let options = json!({"launch":{"lanes":lanes,"workgroup_size":1,"workgroups":[lanes,1,1],"fuel":fuel,"quantum":quantum,"generation":7},
        "memory":{"read_only":memory.read_only,"lane_partitioned":memory.lane_partitioned,"atomic":memory.atomic},"initial":initial});
    let request = json!({"verified":verified,"launch":{"lanes":lanes,"fuel":fuel,"quantum":quantum},"memory":options["memory"],"initial":initial,"refills":refills});
    let mut cpu = CpuSession::new(proof, launch, memory, initial).unwrap();
    let mut result = cpu.run().unwrap();
    let mut history = vec![cpu.observation()];
    for refill in refills {
        result = cpu
            .resume(
                result.continuation.take().unwrap(),
                &cpu.snapshot(),
                *refill,
            )
            .unwrap();
        history.push(cpu.observation());
    }
    let actual = history.last().unwrap();
    for (key, value) in manual.as_object().unwrap() {
        let observed = match key.as_str() {
            "faults" => json!(
                actual["lanes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|lane| lane["fault"].clone())
                    .collect::<Vec<_>>()
            ),
            "zero_flags" => json!(
                actual["lanes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|lane| lane["zero"].clone())
                    .collect::<Vec<_>>()
            ),
            _ => actual[key].clone(),
        };
        assert_eq!(&observed, value, "independent manual oracle {name}/{key}");
    }
    let mut reference = Command::new("python3")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("generated/reference.py"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    reference
        .stdin
        .take()
        .unwrap()
        .write_all(serde_json::to_string(&request).unwrap().as_bytes())
        .unwrap();
    let output = reference.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let expected: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(actual, &expected, "independent reference {name}");
    json!({"name":name,"packages":packages,"options":options,"refills":refills,"manual":manual,"cpu":history,"reference":expected,
        "opcodes":verified["instructions"].as_array().unwrap().iter().map(|word|word[0].clone()).collect::<Vec<_>>()})
}
fn arithmetic(op: Opcode, a: u32, b: u32) -> ImageBuilder {
    let spec = instruction_spec(op as u32).unwrap();
    let mut builder = ImageBuilder::default();
    let second = if spec.types[2] == ValueType::Any {
        ValueType::U32
    } else {
        spec.types[2]
    };
    for kind in [spec.types[1], second, spec.types[0]] {
        builder.register(kind).unwrap();
    }
    builder.output = Some(2);
    builder.constant(0, spec.types[1], a).unwrap();
    builder.constant(1, second, b).unwrap();
    builder.constant(2, spec.types[0], 0).unwrap();
    builder
        .emit(
            op,
            2,
            0,
            if spec.operands[2] == OperandKind::Zero {
                0
            } else {
                1
            },
        )
        .unwrap();
    builder.emit(Opcode::HALT, 0, 0, 0).unwrap();
    builder
}
fn main() {
    let root = std::env::args().nth(1).expect("output directory required");
    let root = Path::new(&root);
    std::fs::create_dir_all(root).unwrap();
    let mut cases = Vec::new();
    // These results are stated independently, not generated from WGSL handler expressions.
    for (op, a, b, expected) in [
        (Opcode::ADD_I32, 0x7fffffff, 1, 0x80000000),
        (Opcode::ADD_U32, u32::MAX, 1, 0),
        (Opcode::SUB_I32, 0, 1, u32::MAX),
        (Opcode::SUB_U32, 0, 1, u32::MAX),
        (Opcode::MUL_I32, u32::MAX, 2, u32::MAX - 1),
        (Opcode::MUL_U32, 0x80000000, 2, 0),
        (Opcode::DIV_I32, (-7i32) as u32, 3, (-2i32) as u32),
        (Opcode::DIV_U32, u32::MAX, 2, 0x7fffffff),
        (Opcode::REM_I32, (-7i32) as u32, 3, u32::MAX),
        (Opcode::REM_U32, u32::MAX, 2, 1),
        (Opcode::SHL_I32, 1, 31, 0x80000000),
        (Opcode::SHL_U32, 1, 31, 0x80000000),
        (Opcode::SHR_I32, 0x80000000, 31, u32::MAX),
        (Opcode::SHR_U32, 0x80000000, 31, 1),
        (Opcode::BIT_AND_I32, 0xff, 0x5a, 0x5a),
        (Opcode::BIT_AND_U32, 0xff, 0x5a, 0x5a),
        (Opcode::BIT_OR_I32, 0x50, 0x0a, 0x5a),
        (Opcode::BIT_OR_U32, 0x50, 0x0a, 0x5a),
        (Opcode::BIT_XOR_I32, 0xff, 0x5a, 0xa5),
        (Opcode::BIT_XOR_U32, 0xff, 0x5a, 0xa5),
        (Opcode::EQ_I32, u32::MAX, u32::MAX, 1),
        (Opcode::EQ_U32, 1, 0, 0),
        (Opcode::LT_I32, u32::MAX, 0, 1),
        (Opcode::LT_U32, u32::MAX, 0, 0),
        (Opcode::NEG_I32, 0x80000000, 0, 0x80000000),
        (Opcode::NEG_U32, 1, 0, u32::MAX),
        (Opcode::BIT_NOT_I32, 0, 0, u32::MAX),
        (Opcode::BIT_NOT_U32, u32::MAX, 0, 0),
        (Opcode::AND_Bool, 1, 0, 0),
        (Opcode::OR_Bool, 1, 0, 1),
        (Opcode::EQ_Bool, 1, 1, 1),
        (Opcode::NOT_Bool, 0, 0, 1),
        (Opcode::ROTL_U32, 1, 32, 1),
        (Opcode::ROTR_U32, 1, 1, 0x80000000),
    ] {
        let name = instruction_spec(op as u32).unwrap().name;
        cases.push(case(
            root,
            name,
            arithmetic(op, a, b),
            GuestMemory::empty(),
            None,
            1,
            8,
            8,
            &[],
            json!({"status":"Complete","outputs":[expected],"zero_flags":[u32::from(expected==0)]}),
        ));
    }
    for (name, op, a, b, expected) in [
        ("shift_zero", Opcode::SHL_U32, u32::MAX, 0, u32::MAX),
        ("rotate_zero", Opcode::ROTR_U32, u32::MAX, 0, u32::MAX),
        ("div_one", Opcode::DIV_I32, 0x80000000, 1, 0x80000000),
        ("zero_dividend", Opcode::DIV_U32, 0, u32::MAX, 0),
    ] {
        cases.push(case(
            root,
            name,
            arithmetic(op, a, b),
            GuestMemory::empty(),
            None,
            1,
            8,
            8,
            &[],
            json!({"outputs":[expected]}),
        ));
    }
    for (op, a, b, fault) in [
        (Opcode::DIV_I32, 1, 0, FAULT_DIV_ZERO),
        (Opcode::DIV_U32, 1, 0, FAULT_DIV_ZERO),
        (Opcode::REM_I32, 1, 0, FAULT_DIV_ZERO),
        (Opcode::REM_U32, 1, 0, FAULT_DIV_ZERO),
        (Opcode::DIV_I32, 0x80000000, u32::MAX, FAULT_DIV_OVERFLOW),
        (Opcode::REM_I32, 0x80000000, u32::MAX, FAULT_DIV_OVERFLOW),
        (Opcode::SHL_I32, 1, 32, FAULT_SHIFT),
        (Opcode::SHL_U32, 1, u32::MAX, FAULT_SHIFT),
        (Opcode::SHR_I32, 1, u32::MAX, FAULT_SHIFT),
        (Opcode::SHR_U32, 1, 32, FAULT_SHIFT),
    ] {
        let name = format!(
            "fault-{}-{fault}",
            instruction_spec(op as u32).unwrap().name
        );
        cases.push(case(
            root,
            &name,
            arithmetic(op, a, b),
            GuestMemory::empty(),
            None,
            1,
            8,
            8,
            &[],
            json!({"status":"Faulted","outputs":null,"faults":[fault],"executed":4,"padding":4}),
        ));
    }
    cases.push(case(
        root,
        "fuel-resume",
        arithmetic(Opcode::ADD_U32, 2, 3),
        GuestMemory::empty(),
        None,
        1,
        1,
        2,
        &[5, 0],
        json!({"status":"Complete","outputs":[5],"fuel":1,"executed":5,"padding":0}),
    ));
    cases.push(case(
        root,
        "full-width-fuel",
        arithmetic(Opcode::ADD_U32, 2, 3),
        GuestMemory::empty(),
        None,
        1,
        u32::MAX,
        8,
        &[],
        json!({"status":"Complete","outputs":[5],"fuel":u32::MAX-8}),
    ));
    let mut b = ImageBuilder::default();
    b.register(ValueType::U32).unwrap();
    b.register(ValueType::U32).unwrap();
    b.register(ValueType::Bool).unwrap();
    b.output = Some(1);
    b.stack_limit = 1;
    b.constant(0, ValueType::U32, 9).unwrap();
    b.emit(Opcode::ADD_U32, 1, 1, 1).unwrap();
    b.emit(Opcode::NOP, 0, 0, 0).unwrap();
    b.emit(Opcode::PUSH, 0, 0, 0).unwrap();
    b.emit(Opcode::POP, 1, 0, 0).unwrap();
    b.emit(Opcode::BR_FALSE, 2, 28, 0).unwrap();
    b.emit(Opcode::TRAP, 0, 0, 0).unwrap();
    b.emit(Opcode::JUMP, 32, 0, 0).unwrap();
    b.emit(Opcode::MOV, 0, 1, 0).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    b.emit(Opcode::ADD_U32, 1, 0, 0).unwrap();
    cases.push(case(
        root,
        "control-flags-halted-mask",
        b,
        GuestMemory::empty(),
        None,
        1,
        16,
        16,
        &[],
        json!({"outputs":[9],"zero_flags":[1],"executed":9,"padding":7}),
    ));
    let mut trap = ImageBuilder::default();
    trap.emit(Opcode::TRAP, 0, 0, 0).unwrap();
    cases.push(case(
        root,
        "explicit-trap",
        trap,
        GuestMemory::empty(),
        None,
        1,
        8,
        8,
        &[],
        json!({"status":"Faulted","faults":[FAULT_EXPLICIT_TRAP],"executed":1,"padding":7}),
    ));
    for kind in [ValueType::I32, ValueType::U32] {
        let mut b = ImageBuilder::default();
        for ty in [kind, ValueType::U32, kind] {
            b.register(ty).unwrap();
        }
        b.output = Some(2);
        b.regions = vec![
            RegionDescriptor {
                class: RegionClass::ReadOnly,
                kind,
                base: 0,
                length: 1,
                stride: 0,
                partitions: 0,
                rights: 1,
            },
            RegionDescriptor {
                class: RegionClass::LanePartitioned,
                kind,
                base: 1,
                length: 4,
                stride: 2,
                partitions: 2,
                rights: 3,
            },
        ];
        let load = if kind == ValueType::I32 {
            Opcode::LOAD_I32
        } else {
            Opcode::LOAD_U32
        };
        let store = if kind == ValueType::I32 {
            Opcode::STORE_I32
        } else {
            Opcode::STORE_U32
        };
        b.emit(load, 0, 0, 1).unwrap();
        b.emit(store, 0, 1, 1).unwrap();
        b.emit(load, 2, 1, 1).unwrap();
        b.emit(Opcode::HALT, 0, 0, 0).unwrap();
        let name = format!("memory-{kind:?}");
        cases.push(case(root,&name,b,GuestMemory{read_only:vec![42],lane_partitioned:vec![99,0,99,0,99],atomic:vec![]},None,2,8,8,&[],json!({"outputs":[42,42],"zero_flags":[0,0],"memory":{"read_only":[42],"lane_partitioned":[99,42,99,42,99],"atomic":[]}})));
    }
    for (name, offset) in [
        ("cross-lane-offset", 2),
        ("status-overwrite-offset", u32::MAX),
    ] {
        let mut b = ImageBuilder::default();
        b.register(ValueType::U32).unwrap();
        b.register(ValueType::U32).unwrap();
        b.regions = vec![RegionDescriptor {
            class: RegionClass::LanePartitioned,
            kind: ValueType::U32,
            base: 0,
            length: 4,
            stride: 2,
            partitions: 2,
            rights: 3,
        }];
        b.emit(Opcode::STORE_U32, 0, 0, 1).unwrap();
        b.emit(Opcode::HALT, 0, 0, 0).unwrap();
        cases.push(case(
            root,
            name,
            b,
            GuestMemory {
                lane_partitioned: vec![1, 2, 3, 4],
                ..GuestMemory::empty()
            },
            Some(vec![vec![99, offset]; 2]),
            2,
            8,
            8,
            &[],
            json!({"status":"Faulted","faults":[FAULT_BOUNDS,FAULT_BOUNDS],"outputs":null}),
        ));
    }
    let mut b = ImageBuilder::default();
    b.register(ValueType::U32).unwrap();
    b.register(ValueType::U32).unwrap();
    b.output = Some(0);
    b.regions = vec![RegionDescriptor {
        class: RegionClass::AtomicOnly,
        kind: ValueType::U32,
        base: 0,
        length: 1,
        stride: 0,
        partitions: 0,
        rights: 4,
    }];
    b.emit(Opcode::LANE_ID, 0, 0, 0).unwrap();
    b.emit(Opcode::ATOMIC_ADD_U32, 0, 0, 1).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    cases.push(case(root,"atomic-and-global-lane-id",b,GuestMemory{atomic:vec![1],..GuestMemory::empty()},None,65,8,8,&[],json!({"status":"Complete","executed":195,"padding":325,"memory":{"read_only":[],"lane_partitioned":[],"atomic":[2081]}})));
    // Divergent PCs remain unique per lane, with no barriers or data-chosen writer lane.
    let mut b = ImageBuilder::default();
    b.register(ValueType::U32).unwrap();
    b.register(ValueType::Bool).unwrap();
    b.output = Some(0);
    b.emit(Opcode::BR_FALSE, 1, 12, 0).unwrap();
    b.constant(0, ValueType::U32, 7).unwrap();
    b.emit(Opcode::JUMP, 16, 0, 0).unwrap();
    b.constant(0, ValueType::U32, 9).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    cases.push(case(
        root,
        "divergent-pcs",
        b,
        GuestMemory::empty(),
        Some(vec![vec![0, 0], vec![0, 1]]),
        2,
        8,
        8,
        &[],
        json!({"outputs":[9,7]}),
    ));
    let mut b = ImageBuilder::default();
    for kind in [ValueType::U32, ValueType::U32, ValueType::Bool] {
        b.register(kind).unwrap();
    }
    b.output = Some(1);
    b.emit(Opcode::LANE_ID, 0, 0, 0).unwrap();
    let mut leaves = [0usize; 8];
    for (lane, leaf) in leaves.iter_mut().enumerate() {
        b.constant(1, ValueType::U32, lane as u32).unwrap();
        b.emit(Opcode::EQ_U32, 2, 0, 1).unwrap();
        let branch = b.emit(Opcode::BR_FALSE, 2, 0, 0).unwrap();
        *leaf = b.emit(Opcode::JUMP, 0, 0, 0).unwrap();
        b.instructions[branch].y = b.instructions.len() as u32 * 4;
    }
    b.emit(Opcode::TRAP, 0, 0, 0).unwrap();
    for (lane, leaf) in leaves.iter().enumerate() {
        b.instructions[*leaf].x = b.instructions.len() as u32 * 4;
        b.constant(1, ValueType::U32, lane as u32).unwrap();
        b.emit(Opcode::NOP, 0, 0, 0).unwrap();
        b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    }
    cases.push(case(
        root,
        "pairwise-distinct-pcs",
        b,
        GuestMemory::empty(),
        None,
        8,
        64,
        64,
        &[],
        json!({"status":"Complete","outputs":[0,1,2,3,4,5,6,7]}),
    ));
    let covered = cases
        .iter()
        .flat_map(|case| {
            case["opcodes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|op| op.as_u64().unwrap() as u32)
        })
        .collect::<BTreeSet<_>>();
    for opcode in 0..=u8::MAX as u32 {
        if let Some(spec) = instruction_spec(opcode)
            && spec.gpu_legal
            && spec.implemented
            && spec.flow != Flow::Forbidden
        {
            assert!(
                covered.contains(&opcode),
                "missing legal opcode {}",
                spec.name
            );
        }
    }
    let manifest = json!({"schemaVersion":1,"kind":"khan-gpu-vm-differential-corpus","claimClass":"production-cpu-independent-reference-oracle-not-device-evidence","coveredOpcodes":covered,"cases":cases});
    std::fs::write(
        root.join("gpu-corpus.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    println!("{}", root.join("gpu-corpus.json").display());
    // The multi-lane qualification corpus lives next to the base corpus, where test-gpu-vm.mjs looks for it.
    qualification::generate(&root.with_file_name("gpu-vm-qual"));
}
