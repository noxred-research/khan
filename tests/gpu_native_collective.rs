//! P004-T05: whole-tensor collective programs through real llc/ptxas to native
//! sm_120 cubins, run on an sm_120 NVIDIA GPU against the checked CPU reference.
//! The histogram family is the K008-AC01 collision example: real relaxed device
//! atomics, heavy and uniform collision distributions, ragged lengths and faults.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use khan::{
    cuda::{CudaOptions, CudaRuntime, ErrorKind},
    gpu::{GpuType, NvidiaArchitecture, StorageData},
    gpu_collective_source::Limits,
    gpu_histogram, gpu_native_collective as native,
};
use std::path::Path;

const HISTOGRAM: &str = include_str!("../examples/gpu-ports/histogram.kh");
const LARGE_PRIME: u32 = 1_048_573;
const LENGTHS: [u32; 17] = [
    0,
    1,
    2,
    31,
    32,
    33,
    63,
    64,
    65,
    255,
    256,
    257,
    1025,
    4099,
    65_521,
    262_139,
    LARGE_PRIME,
];

/// Deterministic xorshift64*; no external generator and no host-dependent seeds.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Distribution {
    /// Every index lands in one bin: maximal same-address atomic contention.
    AllOneBin,
    /// 99% of indices land in two hot bins.
    TwoHotBins,
    /// Heavily skewed (u^4) so low bins collide far more than high bins.
    Skewed,
    /// Uniformly random bins: little contention per address.
    Uniform,
    /// `i % bins`: perfectly even, every bin the same count (±1).
    RoundRobin,
}
const DISTRIBUTIONS: [Distribution; 5] = [
    Distribution::AllOneBin,
    Distribution::TwoHotBins,
    Distribution::Skewed,
    Distribution::Uniform,
    Distribution::RoundRobin,
];
fn indices(distribution: Distribution, length: u32, bins: u32, seed: u64) -> Vec<u32> {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ seed ^ (u64::from(length) << 16));
    (0..length)
        .map(|i| match distribution {
            Distribution::AllOneBin => bins - 1,
            Distribution::TwoHotBins => {
                if rng.next().is_multiple_of(100) {
                    rng.next() % bins
                } else {
                    (rng.next() & 1).min(bins - 1)
                }
            }
            Distribution::Skewed => {
                let u = f64::from(rng.next()) / 4_294_967_296.0;
                ((u * u * u * u * f64::from(bins)) as u32).min(bins - 1)
            }
            Distribution::Uniform => rng.next() % bins,
            Distribution::RoundRobin => i % bins,
        })
        .collect()
}
/// Independent oracle: no atomics, no host evaluator.
fn counts(indices: &[u32], bins: u32) -> Vec<u32> {
    let mut counts = vec![0u32; bins as usize];
    for &index in indices {
        counts[index as usize] += 1;
    }
    counts
}
fn bytes(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|w| u32::from_le_bytes(*w))
        .collect()
}
fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.host.max_work = 1_000_000_000;
    limits
}
/// Identical kernels shared by programs that differ only in plan extents compile once
/// through the real llc and ptxas; `bind_images` re-checks every kernel against its image.
fn compiled(program: &native::NativeProgram) -> native::CompiledNativeProgram {
    static CACHE: std::sync::Mutex<Vec<(String, khan::gpu::CompiledCubinArtifact)>> =
        std::sync::Mutex::new(Vec::new());
    let mut cache = CACHE.lock().unwrap();
    let images = program
        .kernels()
        .iter()
        .map(|kernel| {
            if let Some((_, image)) = cache.iter().find(|(text, _)| text == kernel.llvm_ir()) {
                return image.clone();
            }
            let image = kernel
                .compile_ptx(Path::new("llc"))
                .unwrap()
                .compile_cubin(Path::new("ptxas"))
                .unwrap();
            cache.push((kernel.llvm_ir().to_owned(), image.clone()));
            image
        })
        .collect();
    program.bind_images(images).unwrap()
}
fn program(length: u32, bins: u32, architecture: NvidiaArchitecture) -> native::NativeProgram {
    let source = gpu_histogram::compile(HISTOGRAM, length, bins, &limits()).unwrap();
    native::from_histogram(&source, architecture).unwrap()
}

#[test]
fn histogram_source_accepts_only_the_exact_whole_tensor_contract() {
    let ok = |s: &str| gpu_histogram::compile(s, 4, 3, &limits());
    let err = |s: &str| ok(s).unwrap_err();
    assert_eq!(ok(HISTOGRAM).unwrap().length(), 4);
    let words = [
        (
            "kernel h(in a Buffer<u32>, inout b Buffer<u32>) { a b tensor.scan.exclusive.add.wrap }",
            "E0503",
        ),
        (
            "kernel h(in a Buffer<u32>, inout b Buffer<u32>) { b a tensor.histogram }",
            "E0501",
        ),
        (
            "kernel h(in a Buffer<f32>, inout b Buffer<u32>) { a b tensor.histogram }",
            "E0503",
        ),
        (
            "kernel h(in a Buffer<u32>, inout b Buffer<i32>) { a b tensor.histogram }",
            "E0503",
        ),
        (
            "kernel h(inout a Buffer<u32>, inout b Buffer<u32>) { a b tensor.histogram }",
            "E0503",
        ),
        ("kernel h(in a Buffer<u32>) { a tensor.histogram }", "E0503"),
        (
            "kernel h(in a Buffer<u32>, inout b Buffer<u32>) { a b tensor.histogram tensor.histogram }",
            "E0500",
        ),
    ];
    for (source, code) in words {
        assert_eq!(err(source).code, code, "{source}");
    }
    assert_eq!(
        gpu_histogram::compile(HISTOGRAM, 1_048_577, 3, &limits())
            .unwrap_err()
            .code,
        "E0512"
    );
    assert_eq!(
        gpu_histogram::compile(HISTOGRAM, 3, 1_048_577, &limits())
            .unwrap_err()
            .code,
        "E0512"
    );
    // The tensor source accepts only `tensor.histogram`; the scalar atomic word belongs to
    // the elementwise profile (tests/gpu_atomic.rs).
    assert_eq!(
        err("kernel h(in a Buffer<u32>, inout b Buffer<u32>) { a b gpu.atomic.add }").code,
        "E0503"
    );
}

#[test]
fn histogram_lowers_to_real_relaxed_atomics_in_llvm_ptx_and_sass() {
    let program = program(1000, 7, NvidiaArchitecture::Sm120);
    assert_eq!(program.passes().len(), 2);
    assert_eq!(
        program.fault(),
        Some((native::FaultClass::IndexOutOfBounds, 1000))
    );
    let count = &program.kernels()[1];
    assert!(
        count
            .llvm_ir()
            .contains("atomicrmw add ptr addrspace(1) %slot, i32 1 monotonic")
    );
    assert!(
        count
            .llvm_ir()
            .contains("atomicrmw umin ptr addrspace(1) %fault")
    );
    let ptx = count.compile_ptx(Path::new("llc")).unwrap();
    // LLVM 23 prints the memory order and scope of a monotonic, system-scope `atomicrmw`.
    assert!(
        ptx.ptx().contains("atom.relaxed.sys.global.add.u32"),
        "{}",
        ptx.ptx()
    );
    assert!(ptx.ptx().contains("atom.relaxed.sys.global.min.u32"));
    let compiled = program
        .compile(Path::new("llc"), Path::new("ptxas"))
        .unwrap();
    assert_eq!(compiled.images().len(), 2);
    for image in compiled.images() {
        assert!(image.cubin().starts_with(b"\x7fELF"));
    }
    // The native image holds real SASS atomics, not a software emulation.
    let path = std::env::temp_dir().join(format!("khan-histogram-{}.cubin", std::process::id()));
    std::fs::write(&path, compiled.images()[1].cubin()).unwrap();
    let sass = std::process::Command::new("cuobjdump")
        .arg("--dump-sass")
        .arg(&path)
        .output();
    let _ = std::fs::remove_file(&path);
    let sass = String::from_utf8_lossy(&sass.unwrap().stdout).into_owned();
    // An unused-result relaxed atomic add selects the SASS reduction form; LLVM 23's
    // system-scope `atom.relaxed.sys` becomes the system-scope reduction.
    assert!(
        sass.contains("REDG.E.ADD.STRONG.SYS") || sass.contains("ATOMG.E.ADD"),
        "{sass}"
    );
}

#[test]
fn histogram_programs_dispatch_exactly_the_logical_extents() {
    let none = program(0, 0, NvidiaArchitecture::Sm120);
    assert!(none.passes().is_empty() && none.fault().is_none());
    let zero_length = program(0, 5, NvidiaArchitecture::Sm120);
    assert_eq!(zero_length.passes().len(), 1);
    assert!(zero_length.fault().is_none());
    let no_bins = program(5, 0, NvidiaArchitecture::Sm120);
    assert_eq!(no_bins.passes().len(), 1);
    assert_eq!(no_bins.passes()[0].grid, [1, 1, 1]);
    let large = program(LARGE_PRIME, 251, NvidiaArchitecture::Sm120);
    assert_eq!(large.passes()[1].grid, [LARGE_PRIME.div_ceil(64), 1, 1]);
    assert_eq!(large.passes()[0].grid, [4, 1, 1]);
}

#[test]
fn host_reference_agrees_with_the_independent_oracle_on_the_same_cases() {
    for distribution in DISTRIBUTIONS {
        for (length, bins) in [(0, 3), (1, 1), (65, 2), (4099, 7), (65_521, 251)] {
            let input = indices(distribution, length, bins.max(1), 5);
            let source = gpu_histogram::compile(HISTOGRAM, length, bins, &limits()).unwrap();
            let mut buffers = vec![
                StorageData::U32(input.clone()),
                StorageData::U32(vec![0xDEAD_BEEF; bins as usize]),
            ];
            if bins == 0 {
                continue;
            }
            gpu_histogram::evaluate(&source, &mut buffers).unwrap();
            assert_eq!(buffers[1], StorageData::U32(counts(&input, bins)));
        }
    }
}

struct Run {
    result: Result<Vec<u32>, khan::cuda::CudaError>,
    valid_after: bool,
    input_after: Vec<u32>,
    cubins: Vec<String>,
}
fn run(
    runtime: &mut CudaRuntime,
    stream: khan::cuda::Stream,
    input: &[u32],
    bins: u32,
    initial: u32,
) -> Run {
    let compiled = compiled(&program(
        input.len() as u32,
        bins,
        NvidiaArchitecture::Sm120,
    ));
    let kernels = runtime.load_native_collective(&compiled).unwrap();
    let indices = runtime.upload(GpuType::U32, &bytes(input)).unwrap();
    let counts = runtime
        .upload(GpuType::U32, &bytes(&vec![initial; bins as usize]))
        .unwrap();
    let outcome = runtime.run_native_collective(stream, &compiled, &kernels, indices, counts);
    let snapshot = runtime.inspect(counts).unwrap();
    assert!(!snapshot.writer && snapshot.readers == 0);
    assert_eq!(runtime.inspect(indices).unwrap().readers, 0);
    let cubins = outcome
        .as_ref()
        .map(|report| report.cubin_sha256.clone())
        .unwrap_or_default();
    let result = outcome
        .and_then(|_| runtime.read(counts))
        .map(|b| words(&b));
    let input_after = words(&runtime.read(indices).unwrap());
    runtime.free(indices).unwrap();
    runtime.free(counts).unwrap();
    Run {
        result,
        valid_after: snapshot.validity,
        input_after,
        cubins,
    }
}

/// Run only on an sm_120 NVIDIA GPU (compute capability 12.0; the receipt records the device). Missing tools/device are hard failures.
/// ```sh
/// CUDA_DISABLE_PTX_JIT=1 KHAN_GPU_COLLECTIVE_RECEIPT=/new/path.json cargo test -p khan \
///   --test gpu_native_collective sm120_histogram -- --ignored --nocapture
/// ```
/// `KHAN_GPU_COLLECTIVE_QUICK=1` caps lengths at 4099 (used under compute-sanitizer).
#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_histogram_collisions_match_cpu_reference_and_faults_are_exact() {
    assert_eq!(std::env::var("CUDA_DISABLE_PTX_JIT").as_deref(), Ok("1"));
    assert_ne!(std::env::var("CUDA_FORCE_PTX_JIT").as_deref(), Ok("1"));
    let quick = std::env::var("KHAN_GPU_COLLECTIVE_QUICK").as_deref() == Ok("1");
    let mut runtime =
        unsafe { CudaRuntime::load("libcuda.so.1", CudaOptions::native_aot()) }.unwrap();
    let snapshot = runtime.snapshot();
    assert_eq!(snapshot.compute_capability, (12, 0));
    let stream = runtime.create_stream().unwrap();
    let mut cells = Vec::new();
    for distribution in DISTRIBUTIONS {
        for bins in [1u32, 2, 7, 64, 251, 1024] {
            // The distribution at a single bin is the same cell for every shape.
            if distribution != Distribution::AllOneBin
                && bins == 1
                && distribution != Distribution::Uniform
            {
                continue;
            }
            for length in LENGTHS {
                if quick && length > 4099 {
                    continue;
                }
                // Cap work: the largest lengths run for a spread of bin counts, not all.
                if length > 4099 && !matches!(bins, 1 | 7 | 251) {
                    continue;
                }
                let input = indices(distribution, length, bins, u64::from(bins));
                let expected = counts(&input, bins);
                let run = run(&mut runtime, stream, &input, bins, 0xDEAD_BEEF);
                let got = run.result.unwrap_or_else(|e| {
                    panic!("{distribution:?} bins {bins} length {length}: {e}")
                });
                assert_eq!(
                    got, expected,
                    "{distribution:?} bins {bins} length {length}"
                );
                assert!(run.valid_after);
                assert_eq!(run.input_after, input, "indices are read-only");
                assert_eq!(
                    got.iter().map(|&c| u64::from(c)).sum::<u64>(),
                    u64::from(length),
                    "no increment lost or duplicated"
                );
                let hottest = expected.iter().copied().max().unwrap_or(0);
                cells.push(serde_json::json!({
                    "distribution": format!("{distribution:?}"),
                    "bins": bins,
                    "length": length,
                    "hottestBinCount": hottest,
                    "cubinSha256": run.cubins,
                }));
            }
        }
    }
    // Empty and degenerate shapes.
    let run0 = run(&mut runtime, stream, &[], 5, 0xDEAD_BEEF);
    assert_eq!(
        run0.result.unwrap(),
        vec![0; 5],
        "zero indices still zero the counts"
    );
    let run00 = run(&mut runtime, stream, &[], 0, 0);
    assert_eq!(run00.result.unwrap(), Vec::<u32>::new());
    // Faults: the minimum failing logical index is reported, output invalid.
    let mut faults = Vec::new();
    for (length, bins, bad) in [
        (1u32, 0u32, vec![0usize]),
        (5, 0, vec![0, 1, 4]),
        (65, 4, vec![64]),
        (65, 4, vec![64, 33, 7]),
        (4099, 10, vec![4098, 2048, 65, 64, 63]),
        (1000, 1, vec![999]),
        (257, 251, vec![256, 3]),
    ] {
        let mut input: Vec<u32> = (0..length).map(|i| i % bins.max(1)).collect();
        for (n, &position) in bad.iter().enumerate() {
            input[position] = if n == 0 { u32::MAX } else { bins + n as u32 };
        }
        let first = (0..length as usize)
            .find(|&i| input[i] >= bins)
            .expect("a failing index exists");
        let source = gpu_histogram::compile(HISTOGRAM, length, bins, &limits()).unwrap();
        let mut host = vec![
            StorageData::U32(input.clone()),
            StorageData::U32(vec![0xABCD; bins as usize]),
        ];
        let reference = gpu_histogram::evaluate(&source, &mut host).unwrap_err();
        let fault = reference.fault.expect("host reference reports the fault");
        assert_eq!(fault.logical_index, first as u64);
        let run = run(&mut runtime, stream, &input, bins, 0xABCD);
        let failure = run.result.unwrap_err();
        assert_eq!(failure.kind, ErrorKind::Bounds, "{failure}");
        assert!(
            failure.detail.contains(&format!("logical index {first};")),
            "{failure}"
        );
        assert!(
            !run.valid_after,
            "faulted counts are invalid until reinitialized"
        );
        assert_eq!(run.input_after, input);
        faults.push(serde_json::json!({
            "length": length, "bins": bins, "failingIndices": bad,
            "reportedMinimumLogicalIndex": first,
        }));
    }
    // Reinitialization after a fault restores a usable buffer and the same program runs.
    let input = vec![1u32, 1, 0, 2, 2, 2];
    let compiled = compiled(&program(6, 3, NvidiaArchitecture::Sm120));
    let kernels = runtime.load_native_collective(&compiled).unwrap();
    let indices_buffer = runtime.upload(GpuType::U32, &bytes(&input)).unwrap();
    let counts_buffer = runtime.upload(GpuType::U32, &bytes(&[7, 7, 7])).unwrap();
    runtime
        .run_native_collective(stream, &compiled, &kernels, indices_buffer, counts_buffer)
        .unwrap();
    assert_eq!(words(&runtime.read(counts_buffer).unwrap()), vec![1, 2, 3]);
    // Wrong extent/alias/type are refused before any launch.
    let wrong = runtime.upload(GpuType::U32, &bytes(&[0, 0])).unwrap();
    assert_eq!(
        runtime
            .run_native_collective(stream, &compiled, &kernels, indices_buffer, wrong)
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );
    assert_eq!(
        runtime
            .run_native_collective(stream, &compiled, &kernels, indices_buffer, indices_buffer)
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );
    for buffer in [indices_buffer, counts_buffer, wrong] {
        runtime.free(buffer).unwrap();
    }
    runtime.destroy_stream(stream).unwrap();
    runtime.dispose().unwrap();
    let final_state = runtime.snapshot();
    assert_eq!(final_state.allocated_bytes, 0);
    assert_eq!(
        (
            final_state.buffers,
            final_state.streams,
            final_state.pending_jobs,
            final_state.modules
        ),
        (0, 0, 0, 0)
    );
    println!(
        "sm_120 histogram: {} collision cells, {} fault cells passed; final state {final_state:?}",
        cells.len(),
        faults.len()
    );
    if let Ok(path) = std::env::var("KHAN_GPU_COLLECTIVE_RECEIPT") {
        let receipt = serde_json::json!({
            "schemaVersion": 1,
            "kind": "khan-gpu-histogram-hardware-receipt",
            "task": "P004-T05",
            "acceptance": "K008-AC01",
            "device": {
                "driverVersion": snapshot.driver_version,
                "computeCapability": [snapshot.compute_capability.0, snapshot.compute_capability.1],
            },
            "execution": "native-aot-sm120-ptx-jit-disabled",
            "quick": quick,
            "sourceSha256": khan::digest::sha256_hex(HISTOGRAM.as_bytes()),
            "atomics": "atomicrmw add monotonic (relaxed device atomic); faults use atomicrmw umin",
            "oracle": "independent counting loop; every cell also conserves sum(counts)==length",
            "collisionCells": cells,
            "faultCells": faults,
            "finalState": format!("{final_state:?}"),
        });
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        std::io::Write::write_all(
            &mut file,
            (serde_json::to_string_pretty(&receipt).unwrap() + "\n").as_bytes(),
        )
        .unwrap();
    }
}
