//! Multi-lane qualification scenarios for the production GPU VM host (P012-T04): same-PC lockstep workloads,
//! distinct-PC divergent workloads and continuation-fault workloads. Every scenario is verified by the production
//! verifier, executed by the CPU VM, cross-checked against the independent Python reference and (where stated) a manual
//! oracle written here; both WGSL dispatch forms are emitted as immutable packages. No GPU is involved.
//! Usage: cargo run --example gpu_qualification_corpus -- <output directory>
use khan_common_vm::wgsl::{DispatchForm, emit};
use khan_common_vm::*;
use serde_json::{Value, json};
use std::{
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
struct Spec<'a> {
    name: &'a str,
    family: &'a str,
    note: &'a str,
    builder: ImageBuilder,
    memory: GuestMemory,
    initial: Option<Vec<Vec<u32>>>,
    lanes: u32,
    fuel: u32,
    quantum: u32,
    /// Refill supplied when the session reports FuelExhausted; Yielded always resumes with a zero refill.
    refill: u32,
    manual: Value,
}
fn scenario(root: &Path, spec: Spec) -> Value {
    let Spec {
        name,
        family,
        note,
        builder,
        memory,
        initial,
        lanes,
        fuel,
        quantum,
        refill,
        manual,
    } = spec;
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
    let mut cpu = CpuSession::new(proof, launch, memory, initial.clone()).unwrap();
    let mut result = cpu.run().unwrap();
    let mut history = vec![cpu.observation()];
    let mut refills = Vec::new();
    // The resume schedule is derived from the CPU VM's own status, then replayed identically on the reference and GPU.
    while let Some(ticket) = result.continuation.take() {
        let grant = if result.status == RunStatus::FuelExhausted {
            refill
        } else {
            0
        };
        refills.push(grant);
        assert!(
            refills.len() < 4096,
            "{name}: resume schedule did not terminate"
        );
        result = cpu.resume(ticket, &cpu.snapshot(), grant).unwrap();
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
            "lane_executed" => json!(
                actual["lanes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|lane| lane["executed"].clone())
                    .collect::<Vec<_>>()
            ),
            _ => actual[key].clone(),
        };
        assert_eq!(&observed, value, "independent manual oracle {name}/{key}");
    }
    let request = json!({"verified":verified,"launch":{"lanes":lanes,"fuel":fuel,"quantum":quantum},"memory":options["memory"],"initial":initial,"refills":refills});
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
    // Divergence evidence for the scenario families: the final per-lane PC set and executed counts.
    let distinct_final_pcs = actual["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|lane| lane["pc"].as_u64().unwrap())
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let distinct_executed = actual["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|lane| lane["executed"].as_u64().unwrap())
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    json!({"name":name,"family":family,"note":note,"lanes":lanes,"packages":packages,"options":options,"refills":refills,"manual":manual,
        "cpu":history,"reference":expected,"distinctFinalPcs":distinct_final_pcs,"distinctExecutedCounts":distinct_executed})
}
fn u32_register(b: &mut ImageBuilder, count: usize, kind: ValueType) -> Vec<u32> {
    (0..count).map(|_| b.register(kind).unwrap()).collect()
}
/// Lockstep: every lane executes the same instruction sequence; only data (the lane id) differs.
fn same_pc_affine(lanes: u32) -> (ImageBuilder, Value) {
    let mut b = ImageBuilder::default();
    u32_register(&mut b, 4, ValueType::U32);
    b.output = Some(3);
    b.emit(Opcode::LANE_ID, 0, 0, 0).unwrap();
    b.constant(1, ValueType::U32, 3).unwrap();
    b.emit(Opcode::MUL_U32, 3, 0, 1).unwrap();
    b.constant(2, ValueType::U32, 0x9e37_79b9).unwrap();
    b.emit(Opcode::ADD_U32, 3, 3, 2).unwrap();
    b.emit(Opcode::BIT_XOR_U32, 3, 3, 0).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    let outputs = (0..lanes)
        .map(|lane| lane.wrapping_mul(3).wrapping_add(0x9e37_79b9) ^ lane)
        .collect::<Vec<_>>();
    let slots = 16u64;
    (
        b,
        json!({"status":"Complete","outputs":outputs,"executed":7 * u64::from(lanes),"padding":(slots - 7) * u64::from(lanes),
        "lane_executed":vec![7; lanes as usize]}),
    )
}
/// Lockstep memory traffic: each lane loads a shared word and stores into only its own two-word partition.
fn same_pc_memory(lanes: u32) -> (ImageBuilder, GuestMemory, Value) {
    let mut b = ImageBuilder::default();
    u32_register(&mut b, 4, ValueType::U32);
    b.output = Some(3);
    b.regions = vec![
        RegionDescriptor {
            class: RegionClass::ReadOnly,
            kind: ValueType::U32,
            base: 0,
            length: 1,
            stride: 0,
            partitions: 0,
            rights: 1,
        },
        RegionDescriptor {
            class: RegionClass::LanePartitioned,
            kind: ValueType::U32,
            base: 0,
            length: lanes * 2,
            stride: 2,
            partitions: lanes,
            rights: 3,
        },
    ];
    b.emit(Opcode::LANE_ID, 0, 0, 0).unwrap();
    b.constant(1, ValueType::U32, 0).unwrap();
    b.constant(2, ValueType::U32, 1).unwrap();
    b.emit(Opcode::LOAD_U32, 3, 0, 1).unwrap();
    b.emit(Opcode::ADD_U32, 3, 3, 0).unwrap();
    b.emit(Opcode::STORE_U32, 3, 1, 1).unwrap();
    b.emit(Opcode::STORE_U32, 0, 1, 2).unwrap();
    b.emit(Opcode::LOAD_U32, 3, 1, 1).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    let key = 1000u32;
    let memory = GuestMemory {
        read_only: vec![key],
        lane_partitioned: vec![0xdead_beef; (lanes * 2) as usize],
        atomic: vec![],
    };
    let lane_words = (0..lanes)
        .flat_map(|lane| [key + lane, lane])
        .collect::<Vec<_>>();
    let manual = json!({"status":"Complete","outputs":(0..lanes).map(|lane| key + lane).collect::<Vec<_>>(),
        "memory":{"read_only":[key],"lane_partitioned":lane_words,"atomic":[]},"lane_executed":vec![9; lanes as usize]});
    (b, memory, manual)
}
/// Lockstep contention: every lane adds to the same atomic word; the sum is order independent.
fn same_pc_atomic(lanes: u32) -> (ImageBuilder, GuestMemory, Value) {
    let mut b = ImageBuilder::default();
    u32_register(&mut b, 2, ValueType::U32);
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
    let sum = (0..lanes).fold(5u32, |total, lane| total.wrapping_add(lane));
    let manual = json!({"status":"Complete","outputs":(0..lanes).collect::<Vec<_>>(),"memory":{"read_only":[],"lane_partitioned":[],"atomic":[sum]},
        "lane_executed":vec![3; lanes as usize]});
    (
        b,
        GuestMemory {
            atomic: vec![5],
            ..GuestMemory::empty()
        },
        manual,
    )
}
/// Divergent: each lane picks a branch from its own boolean input, so lanes occupy different PCs at the same tick.
fn distinct_branch(lanes: u32) -> (ImageBuilder, Vec<Vec<u32>>, Value) {
    let mut b = ImageBuilder::default();
    b.register(ValueType::U32).unwrap();
    b.register(ValueType::Bool).unwrap();
    b.output = Some(0);
    b.emit(Opcode::BR_FALSE, 1, 12, 0).unwrap();
    b.constant(0, ValueType::U32, 7).unwrap();
    b.emit(Opcode::JUMP, 16, 0, 0).unwrap();
    b.constant(0, ValueType::U32, 9).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    let select = |lane: u32| (lane.wrapping_mul(2_654_435_761) >> 7) & 1;
    let initial = (0..lanes)
        .map(|lane| vec![0, select(lane)])
        .collect::<Vec<_>>();
    let outputs = (0..lanes)
        .map(|lane| if select(lane) == 1 { 7 } else { 9 })
        .collect::<Vec<_>>();
    // true lane: BR_FALSE, CONST, JUMP, HALT = 4; false lane: BR_FALSE, CONST, HALT = 3.
    let lane_executed = (0..lanes)
        .map(|lane| if select(lane) == 1 { 4 } else { 3 })
        .collect::<Vec<_>>();
    (
        b,
        initial,
        json!({"status":"Complete","outputs":outputs,"lane_executed":lane_executed}),
    )
}
/// Divergent loop: lane i runs i iterations, so trip counts, PCs and finish ticks all differ across lanes.
fn countdown(fault_odd: bool) -> ImageBuilder {
    let mut b = ImageBuilder::default();
    // r0 counter, r1 acc, r2 one, r3 cond, r4 zero, r5 three, r6 lane copy, r7 parity, r8 divisor, r9 quotient.
    for kind in [
        ValueType::U32,
        ValueType::U32,
        ValueType::U32,
        ValueType::Bool,
        ValueType::U32,
        ValueType::U32,
        ValueType::U32,
        ValueType::U32,
        ValueType::U32,
        ValueType::U32,
    ] {
        b.register(kind).unwrap();
    }
    b.output = Some(if fault_odd { 9 } else { 1 });
    b.emit(Opcode::LANE_ID, 0, 0, 0).unwrap();
    b.emit(Opcode::MOV, 6, 0, 0).unwrap();
    b.constant(1, ValueType::U32, 0).unwrap();
    b.constant(2, ValueType::U32, 1).unwrap();
    b.constant(4, ValueType::U32, 0).unwrap();
    b.constant(5, ValueType::U32, 3).unwrap();
    let head = b.instructions.len() as u32 * 4;
    b.emit(Opcode::EQ_U32, 3, 0, 4).unwrap();
    let branch = b.emit(Opcode::BR_FALSE, 3, 0, 0).unwrap();
    let exit = b.emit(Opcode::JUMP, 0, 0, 0).unwrap();
    b.instructions[branch].y = b.instructions.len() as u32 * 4;
    b.emit(Opcode::SUB_U32, 0, 0, 2).unwrap();
    b.emit(Opcode::ADD_U32, 1, 1, 5).unwrap();
    b.emit(Opcode::JUMP, head, 0, 0).unwrap();
    b.instructions[exit].x = b.instructions.len() as u32 * 4;
    if fault_odd {
        // Odd lanes divide by zero after their loop: the fault appears at a lane-dependent tick, i.e. in a later quantum.
        b.emit(Opcode::BIT_AND_U32, 7, 6, 2).unwrap();
        b.emit(Opcode::SUB_U32, 8, 2, 7).unwrap();
        b.emit(Opcode::DIV_U32, 9, 5, 8).unwrap();
    }
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    b
}
#[allow(dead_code)] // standalone entry point; gpu_corpus.rs includes this file as a module and calls `generate`
fn main() {
    let root = std::env::args().nth(1).expect("output directory required");
    generate(Path::new(&root));
}

/// Writes the qualification corpus (cases, packages and the manifest) into `root`.
pub fn generate(root: &Path) {
    std::fs::create_dir_all(root).unwrap();
    let mut cases = Vec::new();
    // ---- Family 1: same-PC ------------------------------------------------------------------------------------------
    for lanes in [2u32, 64, 257, 4096] {
        let (builder, manual) = same_pc_affine(lanes);
        cases.push(scenario(root, Spec { name: &format!("same-pc-affine-{lanes}"), family: "same-pc", note: "all lanes execute one instruction sequence; lane id is the only data difference",
            builder, memory: GuestMemory::empty(), initial: None, lanes, fuel: 16, quantum: 16, refill: 0, manual }));
    }
    for lanes in [64u32, 1024] {
        let (builder, memory, manual) = same_pc_memory(lanes);
        cases.push(scenario(root, Spec { name: &format!("same-pc-memory-{lanes}"), family: "same-pc", note: "lockstep lane-partitioned stores/loads, each lane confined to its own partition",
            builder, memory, initial: None, lanes, fuel: 16, quantum: 16, refill: 0, manual }));
    }
    for lanes in [65u32, 1024] {
        let (builder, memory, manual) = same_pc_atomic(lanes);
        cases.push(scenario(
            root,
            Spec {
                name: &format!("same-pc-atomic-{lanes}"),
                family: "same-pc",
                note: "lockstep contention on one atomic word",
                builder,
                memory,
                initial: None,
                lanes,
                fuel: 8,
                quantum: 8,
                refill: 0,
                manual,
            },
        ));
    }
    // ---- Family 2: distinct-PC -------------------------------------------------------------------------------------
    for lanes in [2u32, 64, 1000] {
        let (builder, initial, manual) = distinct_branch(lanes);
        cases.push(scenario(
            root,
            Spec {
                name: &format!("distinct-pc-branch-{lanes}"),
                family: "distinct-pc",
                note: "per-lane BR_FALSE/JUMP divergence from per-lane boolean inputs",
                builder,
                memory: GuestMemory::empty(),
                initial: Some(initial),
                lanes,
                fuel: 8,
                quantum: 8,
                refill: 0,
                manual,
            },
        ));
    }
    for (lanes, fuel, quantum, refill, label) in [
        (64u32, 512u32, 512u32, 0u32, "single-quantum"),
        (64, 4096, 40, 0, "resumed-yielded"),
        (64, 100, 40, 1000, "fuel-exhausted-refill"),
        (256, 4096, 96, 0, "resumed-wide"),
    ] {
        let outputs = (0..lanes).map(|lane| 3 * lane).collect::<Vec<_>>();
        let executed = (0..lanes)
            .map(|lane| 5 + 1 + 5 * lane + 4)
            .collect::<Vec<_>>();
        let manual = json!({"status":"Complete","outputs":outputs,"lane_executed":executed});
        cases.push(scenario(root, Spec { name: &format!("distinct-pc-countdown-{lanes}-{label}"), family: "distinct-pc",
            note: "lane i loops i times: trip counts, PCs and completion ticks all differ; resumed variants carry divergent PCs through checkpoints",
            builder: countdown(false), memory: GuestMemory::empty(), initial: None, lanes, fuel, quantum, refill, manual }));
    }
    {
        let lanes = 64u32;
        let mut b = ImageBuilder::default();
        for kind in [ValueType::U32, ValueType::U32, ValueType::Bool] {
            b.register(kind).unwrap();
        }
        b.output = Some(1);
        b.emit(Opcode::LANE_ID, 0, 0, 0).unwrap();
        let mut leaves = Vec::new();
        for lane in 0..lanes {
            b.constant(1, ValueType::U32, lane).unwrap();
            b.emit(Opcode::EQ_U32, 2, 0, 1).unwrap();
            let branch = b.emit(Opcode::BR_FALSE, 2, 0, 0).unwrap();
            leaves.push(b.emit(Opcode::JUMP, 0, 0, 0).unwrap());
            b.instructions[branch].y = b.instructions.len() as u32 * 4;
        }
        b.emit(Opcode::TRAP, 0, 0, 0).unwrap();
        for (lane, leaf) in leaves.iter().enumerate() {
            b.instructions[*leaf].x = b.instructions.len() as u32 * 4;
            b.constant(1, ValueType::U32, lane as u32).unwrap();
            b.emit(Opcode::NOP, 0, 0, 0).unwrap();
            b.emit(Opcode::HALT, 0, 0, 0).unwrap();
        }
        cases.push(scenario(root, Spec { name: "distinct-pc-pairwise-64", family: "distinct-pc", note: "every lane exits a lane-id compare ladder at a different depth: 64 pairwise-distinct PCs",
            builder: b, memory: GuestMemory::empty(), initial: None, lanes, fuel: 512, quantum: 512, refill: 0,
            manual: json!({"status":"Complete","outputs":(0..lanes).collect::<Vec<_>>(),
                "lane_executed":(0..lanes).map(|lane| 8 + 3 * lane).collect::<Vec<_>>()}) }));
    }
    // ---- Family 3: continuation faults ------------------------------------------------------------------------------
    {
        // One lane per reachable verified fault code, plus clean lanes; lane k selects its leaf through a compare ladder.
        let mut b = ImageBuilder::default();
        for kind in [
            ValueType::U32,
            ValueType::U32,
            ValueType::Bool,
            ValueType::U32,
            ValueType::U32,
            ValueType::U32,
            ValueType::I32,
            ValueType::I32,
            ValueType::I32,
            ValueType::U32,
        ] {
            b.register(kind).unwrap();
        }
        b.output = Some(5);
        b.regions = vec![RegionDescriptor {
            class: RegionClass::ReadOnly,
            kind: ValueType::U32,
            base: 0,
            length: 1,
            stride: 0,
            partitions: 0,
            rights: 1,
        }];
        b.emit(Opcode::LANE_ID, 0, 0, 0).unwrap();
        let mut leaves = Vec::new();
        for lane in 0..8u32 {
            b.constant(1, ValueType::U32, lane).unwrap();
            b.emit(Opcode::EQ_U32, 2, 0, 1).unwrap();
            let branch = b.emit(Opcode::BR_FALSE, 2, 0, 0).unwrap();
            leaves.push(b.emit(Opcode::JUMP, 0, 0, 0).unwrap());
            b.instructions[branch].y = b.instructions.len() as u32 * 4;
        }
        b.emit(Opcode::TRAP, 0, 0, 0).unwrap();
        let start = |b: &mut ImageBuilder, lane: usize| {
            b.instructions[leaves[lane]].x = b.instructions.len() as u32 * 4
        };
        start(&mut b, 0);
        b.constant(3, ValueType::U32, 1).unwrap();
        b.constant(4, ValueType::U32, 0).unwrap();
        b.emit(Opcode::DIV_U32, 5, 3, 4).unwrap();
        b.emit(Opcode::HALT, 0, 0, 0).unwrap();
        start(&mut b, 1);
        b.constant(6, ValueType::I32, 0x8000_0000).unwrap();
        b.constant(7, ValueType::I32, u32::MAX).unwrap();
        b.emit(Opcode::DIV_I32, 8, 6, 7).unwrap();
        b.emit(Opcode::HALT, 0, 0, 0).unwrap();
        start(&mut b, 2);
        b.constant(3, ValueType::U32, 1).unwrap();
        b.constant(4, ValueType::U32, 32).unwrap();
        b.emit(Opcode::SHL_U32, 5, 3, 4).unwrap();
        b.emit(Opcode::HALT, 0, 0, 0).unwrap();
        start(&mut b, 3);
        b.constant(9, ValueType::U32, 5).unwrap();
        b.emit(Opcode::LOAD_U32, 5, 0, 9).unwrap();
        b.emit(Opcode::HALT, 0, 0, 0).unwrap();
        start(&mut b, 4);
        b.emit(Opcode::TRAP, 0, 0, 0).unwrap();
        for lane in 5..8usize {
            start(&mut b, lane);
            b.constant(5, ValueType::U32, 55 + 11 * (lane as u32 - 5))
                .unwrap();
            b.emit(Opcode::HALT, 0, 0, 0).unwrap();
        }
        cases.push(scenario(root, Spec { name: "fault-mixed-lanes-8", family: "continuation-fault",
            note: "five lanes fault with five different codes (DIV_ZERO, DIV_OVERFLOW, SHIFT, BOUNDS, EXPLICIT_TRAP) in one dispatch; three lanes stay clean; fault codes survive padding ticks",
            builder: b, memory: GuestMemory { read_only: vec![42], ..GuestMemory::empty() }, initial: None, lanes: 8, fuel: 64, quantum: 64, refill: 0,
            manual: json!({"status":"Faulted","outputs":null,"faults":[FAULT_DIV_ZERO, FAULT_DIV_OVERFLOW, FAULT_SHIFT, FAULT_BOUNDS, FAULT_EXPLICIT_TRAP, 0, 0, 0]}) }));
    }
    for (lanes, quantum, label) in [(16u32, 16u32, "q16"), (16, 7, "q7"), (64, 8, "q8")] {
        // Odd lane i faults only after its i-iteration loop: the first fault lands in a later quantum than the first dispatch.
        // Odd lane i executes its DIV on its (12 + 5i)-th tick; the session stops after the first quantum containing any fault,
        // so only odd lanes faulting in that same quantum report a code and the rest remain running.
        let quantum_of = |lane: u32| (12 + 5 * lane).div_ceil(quantum);
        let faults = (0..lanes)
            .map(|lane| {
                if lane % 2 == 1 && quantum_of(lane) == quantum_of(1) {
                    FAULT_DIV_ZERO
                } else {
                    0
                }
            })
            .collect::<Vec<_>>();
        cases.push(scenario(root, Spec { name: &format!("fault-after-resume-{lanes}-{label}"), family: "continuation-fault",
            note: "odd lanes divide by zero after a lane-dependent loop, so the first fault is observed after one or more resumes while even lanes are still running or complete",
            builder: countdown(true), memory: GuestMemory::empty(), initial: None, lanes, fuel: 8192, quantum, refill: 0,
            manual: json!({"status":"Faulted","outputs":null,"faults":faults}) }));
    }
    {
        // Faulting lanes' guest stores are suppressed while their peers' stores land; no status word enters guest memory.
        let lanes = 16u32;
        let mut b = ImageBuilder::default();
        b.register(ValueType::U32).unwrap();
        b.register(ValueType::U32).unwrap();
        b.regions = vec![RegionDescriptor {
            class: RegionClass::LanePartitioned,
            kind: ValueType::U32,
            base: 0,
            length: lanes * 2,
            stride: 2,
            partitions: lanes,
            rights: 3,
        }];
        b.emit(Opcode::STORE_U32, 0, 0, 1).unwrap();
        b.emit(Opcode::HALT, 0, 0, 0).unwrap();
        let offset = |lane: u32| match lane % 4 {
            3 => u32::MAX,
            2 => 2,
            other => other,
        };
        let initial = (0..lanes)
            .map(|lane| vec![100 + lane, offset(lane)])
            .collect::<Vec<_>>();
        let mut words = vec![0xfeed_f00du32; (lanes * 2) as usize];
        let mut faults = Vec::new();
        for lane in 0..lanes {
            if offset(lane) < 2 {
                words[(lane * 2 + offset(lane)) as usize] = 100 + lane;
                faults.push(0);
            } else {
                faults.push(FAULT_BOUNDS);
            }
        }
        cases.push(scenario(root, Spec { name: "fault-store-suppression-16", family: "continuation-fault",
            note: "lanes with out-of-partition offsets fault with BOUNDS and write nothing; in-partition peers' stores land; guest memory carries no status/fault words",
            builder: b, memory: GuestMemory { lane_partitioned: vec![0xfeed_f00d; (lanes * 2) as usize], ..GuestMemory::empty() }, initial: Some(initial), lanes, fuel: 8, quantum: 8, refill: 0,
            manual: json!({"status":"Faulted","outputs":null,"faults":faults,"memory":{"read_only":[],"lane_partitioned":words,"atomic":[]}}) }));
    }
    let manifest = json!({"schemaVersion":1,"kind":"khan-gpu-vm-qualification-corpus","claimClass":"production-cpu-independent-reference-oracle-not-device-evidence","cases":cases});
    std::fs::write(
        root.join("gpu-qualification-corpus.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    println!("{}", root.join("gpu-qualification-corpus.json").display());
}
