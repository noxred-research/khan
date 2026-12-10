//! P012-T06 frozen workloads: real Khan sources become verified common32 images,
//! both WGSL dispatch forms and native CPU-VM reference observations.
//!
//! The expected values below are computed here by plain Rust loops/closed forms that
//! share no code with the VM, the Wasm backend or the WGSL emitters. The native
//! CPU observation only supplies instruction counts and a status gate; a program
//! that does not complete with the independent expected value aborts generation.
use khan_common_vm::wgsl::{DispatchForm, emit};
use khan_common_vm::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, path::Path};

/// Frozen problem sizes; every workload result fits `i32`. Triangular lanes run n iterations,
/// so its size keeps slots x lanes inside the 16,777,216 dispatch work ceiling.
const N_SQUARE: u32 = 1000;
const N_GCD: u32 = 1000;
const N_TRIANGULAR: u32 = 500;
const GCD_MODULUS: u32 = 12345;
const SERIAL_FUEL: u32 = 1 << 31;
const SERIAL_QUANTUM: u32 = 65_536;
/// Probe launches run many lanes, so their quantum stays below DISPATCH_WORK / lanes.
const PROBE_QUANTUM: u32 = 8_192;
const PROBE_FUEL: u32 = 60_000;
/// Dispatch work ceiling: slots × lanes must not exceed this (see common-vm.md).
const DISPATCH_WORK: u64 = 16_777_216;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn euclid(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}
fn square_of(i: u32) -> u32 {
    i * i
}
fn gcd_of(i: u32) -> u32 {
    euclid(i, GCD_MODULUS)
}
fn triangular_of(i: u32) -> u32 {
    (1..=i).sum()
}

struct Source {
    text: String,
    relative: String,
}
fn read_source(relative: &str) -> Source {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../benchmarks/vm-promotion");
    Source {
        text: fs::read_to_string(root.join(relative)).expect("frozen source"),
        relative: relative.to_owned(),
    }
}

struct Run {
    observation: Value,
    resumes: u32,
}
fn run_native(
    program: VerifiedProgram,
    launch: LaunchDescriptor,
    memory: GuestMemory,
    initial: Option<Vec<Vec<u32>>>,
) -> Run {
    let mut session = CpuSession::new(program, launch, memory, initial).expect("native session");
    let mut outcome = session.run().expect("native run");
    let mut resumes = 0;
    while let Some(ticket) = outcome.continuation.take() {
        outcome = session
            .resume(ticket, &session.snapshot(), 0)
            .expect("native resume");
        resumes += 1;
    }
    assert_eq!(
        outcome.status,
        RunStatus::Complete,
        "native CPU VM must complete"
    );
    Run {
        observation: session.observation(),
        resumes,
    }
}

fn lane_counts(observation: &Value) -> Vec<u64> {
    observation["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|lane| lane["executed"].as_u64().unwrap())
        .collect()
}
fn count_profile(observation: &Value) -> Value {
    let counts = lane_counts(observation);
    let distinct: BTreeSet<u64> = counts.iter().copied().collect();
    json!({
        "executed_total": counts.iter().sum::<u64>(),
        "executed_max_lane": counts.iter().max().unwrap(),
        "executed_min_lane": counts.iter().min().unwrap(),
        "distinct_lane_instruction_counts": distinct.len(),
        "lanes": counts.len(),
    })
}

fn lower(source: &Source) -> (ProducedImage, khan::kir::VerifiedProgram) {
    let checked = khan::compile(&source.text).expect("frozen source checks");
    let kir = khan::kir::lower(&checked).expect("frozen source lowers");
    (
        source::from_kir(&kir, "main").expect("common32 adapter"),
        kir,
    )
}

fn registers(program: &VerifiedProgram) -> usize {
    program.register_types().len()
}

fn write_packages(root: &Path, stem: &str, proof: &VerifiedProgram) -> Value {
    Value::Array(
        [
            ("switch", DispatchForm::Switch),
            ("select-chain", DispatchForm::SelectChain),
        ]
        .into_iter()
        .map(|(form, strategy)| {
            let package = emit(proof, strategy).expect("GPU-legal program");
            let artifact = format!("{stem}-{form}.vm.json");
            let shader = format!("{stem}-{form}.wgsl");
            fs::write(root.join(&artifact), package.bytes()).unwrap();
            fs::write(root.join(&shader), package.wgsl()).unwrap();
            json!({"form":form,"artifact":artifact,"shader":shader,"sha256":hex(&package.digest()),
                   "package_bytes":package.bytes().len()})
        })
        .collect(),
    )
}

fn json_memory(memory: &GuestMemory) -> Value {
    json!({"read_only":memory.read_only,"lane_partitioned":memory.lane_partitioned,"atomic":memory.atomic})
}
fn launch_json(launch: &LaunchDescriptor) -> Value {
    json!({"lanes":launch.lanes,"workgroup_size":launch.workgroup_size,"workgroups":launch.workgroups,
           "fuel":launch.fuel,"quantum":launch.quantum,"generation":launch.generation})
}

/// One lane runs the whole algorithm; the single input is the problem size.
fn serial(root: &Path, workload: &str, source: &str, n: u32, expected: u32) -> Value {
    let source = read_source(source);
    let (image, _kir) = lower(&source);
    let program = verify(image.bytes(), image.trusted_digest()).unwrap();
    let inputs = image.source_inputs().to_vec();
    assert_eq!(inputs.len(), 1, "serial form takes only the problem size");
    let mut row = vec![0u32; registers(&program)];
    row[inputs[0] as usize] = n;
    let launch = LaunchDescriptor {
        lanes: 1,
        workgroup_size: 1,
        workgroups: [1, 1, 1],
        fuel: SERIAL_FUEL,
        quantum: SERIAL_QUANTUM,
        generation: 1,
    };
    let initial = Some(vec![row.clone()]);
    let run = run_native(program, launch, GuestMemory::empty(), initial.clone());
    let outputs = run.observation["outputs"].as_array().unwrap();
    assert_eq!(
        outputs,
        &vec![json!(expected)],
        "{workload}: serial VM disagrees with independent oracle"
    );
    let stem = format!("{workload}-serial");
    fs::write(root.join(format!("{stem}.kvm")), image.bytes()).unwrap();
    json!({"workload":workload,"shape":"serial","source":source.relative,"source_sha256":sha256_hex(source.text.as_bytes()),
        "image":format!("{stem}.kvm"),"image_sha256":sha256_hex(image.bytes()),"image_bytes":image.bytes().len(),
        "input_registers":inputs,"launch":launch_json(&launch),"memory":json_memory(&GuestMemory::empty()),
        "initial":initial,"expected_sum":expected,
        "reference":{"status":"Complete","outputs":outputs,"resumes":run.resumes,"counts":count_profile(&run.observation),
                      "padding_total":run.observation["padding"]}})
}

/// One lane per element: lane `i + 1` computes its own value; the host sums outputs.
fn lanes(root: &Path, workload: &str, source: &str, n: u32, per_lane: fn(u32) -> u32) -> Value {
    let source = read_source(source);
    let (image, _kir) = lower(&source);
    let program = verify(image.bytes(), image.trusted_digest()).unwrap();
    let inputs = image.source_inputs().to_vec();
    assert_eq!(
        inputs.len(),
        1,
        "lane form takes only the lane's own element"
    );
    let width = registers(&program);
    let initial: Vec<Vec<u32>> = (1..=n)
        .map(|element| {
            let mut row = vec![0u32; width];
            row[inputs[0] as usize] = element;
            row
        })
        .collect();
    let expected_outputs: Vec<u32> = (1..=n).map(per_lane).collect();
    let expected_sum: u32 = expected_outputs.iter().sum();
    // Size the per-quantum slot count from the native run so every lane halts in one
    // dispatch; this is a work bound chosen before any timing, not a tuning knob.
    let probe_launch = LaunchDescriptor {
        lanes: n,
        workgroup_size: 1,
        workgroups: [n, 1, 1],
        fuel: PROBE_FUEL,
        quantum: PROBE_QUANTUM,
        generation: 1,
    };
    let probe = run_native(
        program,
        probe_launch,
        GuestMemory::empty(),
        Some(initial.clone()),
    );
    let profile = count_profile(&probe.observation);
    let slots = profile["executed_max_lane"].as_u64().unwrap() as u32;
    assert!(
        u64::from(slots) * u64::from(n) <= DISPATCH_WORK,
        "{workload}: exceeds dispatch work ceiling"
    );
    let program = verify(image.bytes(), image.trusted_digest()).unwrap();
    let launch = LaunchDescriptor {
        lanes: n,
        workgroup_size: 1,
        workgroups: [n, 1, 1],
        fuel: slots,
        quantum: slots,
        generation: 1,
    };
    let run = run_native(program, launch, GuestMemory::empty(), Some(initial.clone()));
    assert_eq!(
        run.resumes, 0,
        "{workload}: lane program must halt inside one quantum"
    );
    let outputs: Vec<u32> = run.observation["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u32)
        .collect();
    assert_eq!(
        outputs, expected_outputs,
        "{workload}: lane VM disagrees with independent oracle"
    );
    let proof = verify(image.bytes(), image.trusted_digest()).unwrap();
    let stem = format!("{workload}-lanes");
    fs::write(root.join(format!("{stem}.kvm")), image.bytes()).unwrap();
    json!({"workload":workload,"shape":"lanes","source":source.relative,"source_sha256":sha256_hex(source.text.as_bytes()),
        "image":format!("{stem}.kvm"),"image_sha256":sha256_hex(image.bytes()),"image_bytes":image.bytes().len(),
        "input_registers":inputs,"launch":launch_json(&launch),"memory":json_memory(&GuestMemory::empty()),
        "initial":initial,"expected_sum":expected_sum,"expected_outputs_sha256":sha256_hex(&outputs.iter().flat_map(|v|v.to_le_bytes()).collect::<Vec<_>>()),
        "reference":{"status":"Complete","resumes":0,"counts":count_profile(&run.observation),"padding_total":run.observation["padding"]},
        "gpu_packages":write_packages(root,&stem,&proof)})
}

/// The same kernel source the compiled-WGSL arm builds: y[i] = x[i] * x[i] (wrapping u32).
fn kernel(root: &Path, workload: &str, source: &str, n: u32, expected_sum: u32) -> Value {
    let source = read_source(source);
    let checked = khan::gpu::compile(&source.text, &Default::default(), &Default::default())
        .expect("frozen kernel checks");
    let adapter = source::from_kernel(&checked, n).expect("kernel adapter");
    let image = adapter.image();
    let program = verify(image.bytes(), image.trusted_digest()).unwrap();
    let x: Vec<u32> = (1..=n).collect();
    let memory = GuestMemory {
        read_only: x.clone(),
        lane_partitioned: vec![0; n as usize],
        atomic: vec![],
    };
    let initial = adapter
        .initial_registers(&[])
        .expect("no scalar parameters");
    let probe_launch = LaunchDescriptor {
        lanes: n,
        workgroup_size: 1,
        workgroups: [n, 1, 1],
        fuel: PROBE_FUEL,
        quantum: PROBE_QUANTUM,
        generation: 1,
    };
    let probe = run_native(program, probe_launch, memory.clone(), Some(initial.clone()));
    let slots = count_profile(&probe.observation)["executed_max_lane"]
        .as_u64()
        .unwrap() as u32;
    let program = verify(image.bytes(), image.trusted_digest()).unwrap();
    let launch = LaunchDescriptor {
        lanes: n,
        workgroup_size: 1,
        workgroups: [n, 1, 1],
        fuel: slots,
        quantum: slots,
        generation: 1,
    };
    let run = run_native(program, launch, memory.clone(), Some(initial.clone()));
    assert_eq!(run.resumes, 0);
    let squares: Vec<u32> = run.observation["memory"]["lane_partitioned"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u32)
        .collect();
    let expected: Vec<u32> = (1..=n).map(square_of).collect();
    assert_eq!(
        squares, expected,
        "kernel VM disagrees with independent oracle"
    );
    assert_eq!(expected.iter().sum::<u32>(), expected_sum);
    let proof = verify(image.bytes(), image.trusted_digest()).unwrap();
    let stem = format!("{workload}-kernel");
    fs::write(root.join(format!("{stem}.kvm")), image.bytes()).unwrap();
    json!({"workload":workload,"shape":"kernel","source":source.relative,"source_sha256":sha256_hex(source.text.as_bytes()),
        "image":format!("{stem}.kvm"),"image_sha256":sha256_hex(image.bytes()),"image_bytes":image.bytes().len(),
        "bindings":adapter.bindings().iter().map(|(i,class,base)|json!([i,format!("{class:?}"),base])).collect::<Vec<_>>(),
        "launch":launch_json(&launch),"memory":json_memory(&memory),"initial":initial,"expected_sum":expected_sum,
        "reference":{"status":"Complete","resumes":0,"counts":count_profile(&run.observation),"padding_total":run.observation["padding"]},
        "gpu_packages":write_packages(root,&stem,&proof)})
}

fn main() {
    let root = std::env::args().nth(1).expect("output directory required");
    let root = Path::new(&root);
    fs::create_dir_all(root).unwrap();
    let square_sum: u32 = (1..=N_SQUARE).map(square_of).sum();
    let gcd_sum: u32 = (1..=N_GCD).map(gcd_of).sum();
    let triangular_sum: u32 = (1..=N_TRIANGULAR).map(triangular_of).sum();
    // Closed forms cross-check the loops above.
    let (a, b) = (u64::from(N_SQUARE), u64::from(N_TRIANGULAR));
    assert_eq!(u64::from(square_sum), a * (a + 1) * (2 * a + 1) / 6);
    assert_eq!(u64::from(triangular_sum), b * (b + 1) * (b + 2) / 6);
    let programs = vec![
        serial(
            root,
            "square-sum",
            "cases/square-sum-serial.kh",
            N_SQUARE,
            square_sum,
        ),
        serial(root, "gcd-sum", "cases/gcd-sum-serial.kh", N_GCD, gcd_sum),
        serial(
            root,
            "triangular-sum",
            "cases/triangular-sum-serial.kh",
            N_TRIANGULAR,
            triangular_sum,
        ),
        kernel(
            root,
            "square-sum",
            "cases/square-sum-kernel.kh",
            N_SQUARE,
            square_sum,
        ),
        lanes(root, "gcd-sum", "cases/gcd-sum-lane.kh", N_GCD, gcd_of),
        lanes(
            root,
            "triangular-sum",
            "cases/triangular-sum-lane.kh",
            N_TRIANGULAR,
            triangular_of,
        ),
    ];
    let manifest = json!({
        "kind": "khan-vm-promotion-corpus", "schema_version": 1, "gcd_modulus": GCD_MODULUS,
        "workloads": [
            {"id":"square-sum","n":N_SQUARE,"expected":square_sum,"description":"sum of i*i for i in 1..=n; every lane executes the same instruction count"},
            {"id":"gcd-sum","n":N_GCD,"expected":gcd_sum,"description":"sum of gcd(i,12345) for i in 1..=n; data-dependent Euclid trip counts"},
            {"id":"triangular-sum","n":N_TRIANGULAR,"expected":triangular_sum,"description":"sum over i of 1+..+i; lane i loops i times so lane instruction counts are pairwise distinct"}
        ],
        "programs": programs,
    });
    fs::write(
        root.join("promotion-corpus.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
}
