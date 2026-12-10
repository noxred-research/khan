//! P004-T05: the existing whole-tensor reduction, scan and transpose sources executed
//! on an sm_120 NVIDIA GPU through real llc/ptxas native cubins. Multipass plans come
//! from the existing checked DAG planner; every pass is one real kernel launch. The
//! kernels use workgroup memory and barriers, so racecheck/synccheck are not vacuous.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use khan::{
    cuda::{CudaOptions, CudaRuntime, ErrorKind},
    gpu::{GpuType, LaunchLimits, NvidiaArchitecture, StorageData},
    gpu_collective_dag as dag, gpu_collective_source as source, gpu_native_collective as native,
    gpu_transpose as transpose,
};
use std::path::Path;

const REDUCE: &str = include_str!("fixtures/collective-reduce.kh");
const SCAN: &str = include_str!("fixtures/collective-scan.kh");
const TRANSPOSE: &str = include_str!("fixtures/transpose-f32.kh");
const SM120: NvidiaArchitecture = NvidiaArchitecture::Sm120;

/// Ragged lengths: empty, singleton, around warp/chunk (64) sizes, around the two-,
/// three- and four-pass plan thresholds (4096, 262144) and the largest prime whose
/// checked host reference the unchanged 1e9 reference-work ceiling still admits for scan
/// (408,997; observed admission edge 409,792 for scan; the native target hard cap is
/// 4,194,240, but a source witness needs host semantics). Reduce is admitted a little
/// further (edge 458,688), so it also runs 457,987.
const LENGTHS: [u32; 28] = [
    0, 1, 2, 31, 32, 33, 63, 64, 65, 127, 128, 129, 255, 256, 257, 1025, 4095, 4096, 4097, 4099,
    65_521, 65_536, 262_139, 262_143, 262_144, 262_145, 300_007, 408_997,
];
const MAX_REDUCE_PRIME: u32 = 457_987;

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
fn limits() -> source::Limits {
    let mut limits = source::Limits::default();
    limits.host.max_work = 1_000_000_000;
    limits.host.max_scratch_bytes = 512 * 1024 * 1024;
    limits.host.max_staging_bytes = 512 * 1024 * 1024;
    limits
}
fn launch() -> LaunchLimits {
    LaunchLimits {
        max_total_bytes: 134_217_728,
        ..LaunchLimits::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pattern {
    Random,
    /// Every word 0xFFFFFFFF: every partial sum wraps modulo 2^32.
    AllOnes,
    /// Wrapping ramp, so group boundaries have distinguishable carries.
    Ramp,
}
const PATTERNS: [Pattern; 3] = [Pattern::Random, Pattern::AllOnes, Pattern::Ramp];
fn data(pattern: Pattern, length: u32) -> Vec<u32> {
    let mut rng = Rng(0xD1B5_4A32_D192_ED03 ^ u64::from(length));
    (0..length)
        .map(|i| match pattern {
            Pattern::Random => rng.next(),
            Pattern::AllOnes => u32::MAX,
            Pattern::Ramp => i.wrapping_mul(2_654_435_761).wrapping_add(7),
        })
        .collect()
}
/// Independent oracles; no tree, no chunking, no host evaluator.
fn sum(values: &[u32]) -> u32 {
    values.iter().fold(0u32, |a, &b| a.wrapping_add(b))
}
fn exclusive(values: &[u32]) -> Vec<u32> {
    let mut running = 0u32;
    values
        .iter()
        .map(|&v| {
            let before = running;
            running = running.wrapping_add(v);
            before
        })
        .collect()
}

fn reduce_program(length: u32) -> native::NativeProgram {
    let checked = source::compile(REDUCE, length, &limits()).unwrap();
    native::from_collective(&checked, SM120, &launch(), &dag::Limits::default()).unwrap()
}
fn scan_program(length: u32) -> native::NativeProgram {
    let checked = source::compile(SCAN, length, &limits()).unwrap();
    native::from_collective(&checked, SM120, &launch(), &dag::Limits::default()).unwrap()
}
fn transpose_limits() -> transpose::SourceLimits {
    transpose::SourceLimits {
        host: limits().host,
        ..Default::default()
    }
}
fn transpose_program(rows: u32, columns: u32) -> native::NativeProgram {
    let checked = transpose::compile(TRANSPOSE, rows, columns, &transpose_limits()).unwrap();
    native::from_transpose(&checked, SM120, &launch(), &transpose::Limits::default()).unwrap()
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

#[test]
fn reduce_and_scan_programs_follow_the_checked_dag_plan_pass_for_pass() {
    for length in LENGTHS {
        let checked = source::compile(REDUCE, length, &limits()).unwrap();
        let plan = source::plan(
            &checked,
            &bindings(&checked),
            &launch(),
            &dag::Limits::default(),
        )
        .unwrap();
        let program = reduce_program(length);
        assert_eq!(
            program.passes().len(),
            plan.passes().len(),
            "reduce {length}"
        );
        for (native, planned) in program.passes().iter().zip(plan.passes()) {
            assert_eq!(native.grid, [planned.groups, 1, 1]);
        }
        assert_eq!(program.resources().len(), plan.resources().len());
        let checked = source::compile(SCAN, length, &limits()).unwrap();
        let plan = source::plan(
            &checked,
            &bindings(&checked),
            &launch(),
            &dag::Limits::default(),
        )
        .unwrap();
        let program = scan_program(length);
        assert_eq!(program.passes().len(), plan.passes().len(), "scan {length}");
        assert!(program.fault().is_none());
    }
    // The unchanged host reference-work ceiling is the source-level cap, not this target.
    assert_eq!(
        source::compile(SCAN, 409_793, &limits()).unwrap_err().code,
        "E0510"
    );
    assert_eq!(
        source::compile(REDUCE, 458_689, &limits())
            .unwrap_err()
            .code,
        "E0510"
    );
    assert_eq!(reduce_program(MAX_REDUCE_PRIME).passes().len(), 4);
    assert_eq!(
        reduce_program(0).passes().len(),
        1,
        "empty reduce zero-fills the result"
    );
    assert_eq!(
        scan_program(0).passes().len(),
        0,
        "empty scan dispatches nothing"
    );
    assert_eq!(reduce_program(65).passes().len(), 2);
    assert_eq!(reduce_program(4097).passes().len(), 3);
    assert_eq!(scan_program(4097).passes().len(), 5);
}
fn bindings(checked: &source::CheckedSource) -> Vec<khan::gpu::BindingDescriptor> {
    checked
        .host_semantics()
        .tensors()
        .iter()
        .map(|tensor| khan::gpu::BindingDescriptor {
            identity: tensor.identity,
            element_count: tensor.storage_elements,
            byte_length: tensor.storage_elements * 4,
            byte_offset: 0,
            initialized: true,
        })
        .collect()
}

/// Barrier legality is structural: convergence tokens bind every barrier and no
/// return or branch skips a barrier, so tail/padded lanes always participate.
#[test]
fn barrier_kernels_bind_convergence_tokens_and_keep_every_lane_participating() {
    let cases = [
        ("reduce", reduce_program(1000), 7),
        ("scan", scan_program(1000), 14),
        ("transpose", transpose_program(9, 9), 1),
    ];
    for (name, program, barriers) in cases {
        for kernel in program
            .kernels()
            .iter()
            .filter(|k| k.llvm_ir().contains("barrier.cta.sync"))
        {
            let ir = kernel.llvm_ir();
            assert!(ir.contains("convergent \"nvvm.reqntid\""), "{name}");
            assert!(ir.contains("@llvm.experimental.convergence.entry()"));
            let calls = ir
                .matches("call void @llvm.nvvm.barrier.cta.sync.aligned.all")
                .count();
            assert!(calls >= barriers, "{name}: {calls} barrier calls");
            assert_eq!(
                calls,
                ir.matches("[ \"convergencectrl\"(token %conv) ]").count(),
                "{name}: every barrier binds the entry token"
            );
            assert_eq!(ir.matches("ret void").count(), 1, "{name}: single return");
            let last_barrier = ir.rfind("barrier.cta.sync").unwrap();
            assert!(
                ir.find("ret void").unwrap() > last_barrier,
                "{name}: no return precedes a barrier"
            );
            // Optimized code keeps the exact barrier count.
            let ptx = kernel.compile_ptx(Path::new("llc")).unwrap();
            assert_eq!(
                ptx.ptx().matches("bar.sync").count(),
                barriers,
                "{name}: optimized PTX barrier count\n{}",
                ptx.ptx()
            );
        }
    }
}

struct Outcome {
    result: Result<Vec<u8>, khan::cuda::CudaError>,
    valid_after: bool,
    input_after: Vec<u8>,
    cubins: Vec<String>,
}
fn run(
    runtime: &mut CudaRuntime,
    stream: khan::cuda::Stream,
    program: &native::NativeProgram,
    input: (GpuType, &[u8]),
    output: (GpuType, &[u8]),
) -> Outcome {
    let compiled = compiled(program);
    let kernels = runtime.load_native_collective(&compiled).unwrap();
    let upload = |runtime: &mut CudaRuntime, (ty, bytes): (GpuType, &[u8])| {
        if ty == GpuType::F32 {
            runtime.upload_f32_bit_patterns(bytes).unwrap()
        } else {
            runtime.upload(ty, bytes).unwrap()
        }
    };
    let input_buffer = upload(runtime, input);
    let output_buffer = upload(runtime, output);
    let outcome =
        runtime.run_native_collective(stream, &compiled, &kernels, input_buffer, output_buffer);
    let snapshot = runtime.inspect(output_buffer).unwrap();
    assert!(!snapshot.writer && snapshot.readers == 0);
    assert_eq!(runtime.inspect(input_buffer).unwrap().readers, 0);
    let cubins = outcome
        .as_ref()
        .map(|report| report.cubin_sha256.clone())
        .unwrap_or_default();
    let result = outcome.and_then(|_| runtime.read(output_buffer));
    let input_after = runtime.read(input_buffer).unwrap_or_default();
    runtime.free(input_buffer).unwrap();
    runtime.free(output_buffer).unwrap();
    Outcome {
        result,
        valid_after: snapshot.validity,
        input_after,
        cubins,
    }
}

/// Run only on an sm_120 NVIDIA GPU (compute capability 12.0; the receipt records the device). Missing tools/device are hard failures.
/// ```sh
/// CUDA_DISABLE_PTX_JIT=1 KHAN_GPU_COLLECTIVE_RECEIPT=/new/path.json cargo test -p khan \
///   --test gpu_native_tensors sm120 -- --ignored --nocapture
/// ```
/// `KHAN_GPU_COLLECTIVE_QUICK=1` caps sizes at 4099 (used under compute-sanitizer).
#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_reduce_scan_and_transpose_match_independent_oracles_on_ragged_shapes() {
    assert_eq!(std::env::var("CUDA_DISABLE_PTX_JIT").as_deref(), Ok("1"));
    assert_ne!(std::env::var("CUDA_FORCE_PTX_JIT").as_deref(), Ok("1"));
    let quick = std::env::var("KHAN_GPU_COLLECTIVE_QUICK").as_deref() == Ok("1");
    let mut runtime =
        unsafe { CudaRuntime::load("libcuda.so.1", CudaOptions::native_aot()) }.unwrap();
    let snapshot = runtime.snapshot();
    assert_eq!(snapshot.compute_capability, (12, 0));
    let stream = runtime.create_stream().unwrap();
    let mut cells = Vec::new();

    for length in LENGTHS {
        if quick && length > 4099 {
            continue;
        }
        for pattern in PATTERNS {
            let input = data(pattern, length);
            // Garbage in the initialized output must be fully replaced.
            let reduce = run(
                &mut runtime,
                stream,
                &reduce_program(length),
                (GpuType::U32, &bytes(&input)),
                (GpuType::U32, &bytes(&[0xDEAD_BEEF])),
            );
            assert_eq!(
                words(
                    &reduce
                        .result
                        .unwrap_or_else(|e| panic!("reduce {length} {pattern:?}: {e}"))
                ),
                vec![sum(&input)],
                "reduce {length} {pattern:?}"
            );
            assert!(reduce.valid_after);
            assert_eq!(reduce.input_after, bytes(&input));
            let scan = run(
                &mut runtime,
                stream,
                &scan_program(length),
                (GpuType::U32, &bytes(&input)),
                (GpuType::U32, &bytes(&vec![0xDEAD_BEEF; length as usize])),
            );
            let got = words(
                &scan
                    .result
                    .unwrap_or_else(|e| panic!("scan {length} {pattern:?}: {e}")),
            );
            let expected = exclusive(&input);
            assert_eq!(
                got.iter().zip(&expected).position(|(g, e)| g != e),
                None,
                "scan {length} {pattern:?}"
            );
            assert_eq!(got.len(), expected.len());
            assert!(scan.valid_after);
            assert_eq!(scan.input_after, bytes(&input));
            // The independent oracle agrees with the checked host evaluator.
            if length <= 4099 {
                let checked = source::compile(SCAN, length, &limits()).unwrap();
                let mut buffers = vec![
                    StorageData::U32(input.clone()),
                    StorageData::U32(vec![0; length as usize]),
                ];
                source::evaluate(&checked, &mut buffers).unwrap();
                assert_eq!(buffers[1], StorageData::U32(expected));
            }
            cells.push(serde_json::json!({
                "pattern": format!("{pattern:?}"), "length": length,
                "reducePasses": reduce_program(length).passes().len(),
                "scanPasses": scan_program(length).passes().len(),
                "reduceCubins": reduce.cubins, "scanCubins": scan.cubins,
            }));
        }
    }

    if !quick {
        let input = data(Pattern::Random, MAX_REDUCE_PRIME);
        let reduce = run(
            &mut runtime,
            stream,
            &reduce_program(MAX_REDUCE_PRIME),
            (GpuType::U32, &bytes(&input)),
            (GpuType::U32, &bytes(&[1])),
        );
        assert_eq!(words(&reduce.result.unwrap()), vec![sum(&input)]);
    }

    // Transpose: bit-exact (including -0.0 and subnormals), ragged tile edges.
    let shapes: &[(u32, u32)] = &[
        (0, 0),
        (0, 5),
        (5, 0),
        (1, 1),
        (1, 8),
        (8, 1),
        (7, 9),
        (8, 8),
        (9, 9),
        (8, 16),
        (15, 17),
        (16, 15),
        (5, 7),
        (3, 1000),
        (1000, 3),
        (1, 1024),
        (1024, 1),
        (127, 129),
        (1000, 1001),
        (1024, 1024),
        (2, 524_269),
        (524_269, 1),
        (1, 524_269),
    ];
    let mut transposed = Vec::new();
    for &(rows, columns) in shapes {
        let elements = rows * columns;
        if quick && elements > 4099 * 4 {
            continue;
        }
        let mut rng = Rng(0xABCD_EF01 ^ u64::from(elements) ^ (u64::from(rows) << 32));
        let mut source_words: Vec<u32> = (0..elements)
            .map(|_| {
                let mut bits = rng.next();
                if (bits >> 23) & 0xff == 0xff {
                    bits &= !(1 << 23); // finite: clear one exponent bit
                }
                bits
            })
            .collect();
        for (i, word) in source_words.iter_mut().enumerate() {
            match i % 97 {
                0 => *word = 0x8000_0000, // -0.0
                1 => *word = 0x0000_0001, // smallest subnormal
                2 => *word = 0x7f7f_ffff, // f32::MAX
                _ => {}
            }
        }
        let mut expected = vec![0u32; elements as usize];
        for r in 0..rows {
            for c in 0..columns {
                expected[(c * rows + r) as usize] = source_words[(r * columns + c) as usize];
            }
        }
        let run = run(
            &mut runtime,
            stream,
            &transpose_program(rows, columns),
            (GpuType::F32, &bytes(&source_words)),
            (GpuType::F32, &bytes(&vec![0x3f80_0000; elements as usize])),
        );
        let got = words(
            &run.result
                .unwrap_or_else(|e| panic!("transpose {rows}x{columns}: {e}")),
        );
        assert_eq!(got, expected, "transpose {rows}x{columns}");
        assert!(run.valid_after);
        assert_eq!(run.input_after, bytes(&source_words));
        transposed.push(serde_json::json!({"rows": rows, "columns": columns}));
    }

    // Nonfinite inputs fault the minimum source-linear index; outputs invalid.
    let mut faults = Vec::new();
    for (rows, columns, bad) in [
        (1u32, 1u32, vec![(0usize, 0x7f80_0000u32)]),
        (9, 9, vec![(80, 0x7fc0_0000)]),
        (
            9,
            9,
            vec![(80, 0xff80_0000), (40, 0x7f80_0001), (41, 0x7fff_ffff)],
        ),
        (17, 15, vec![(254, 0xffc0_0000), (100, 0x7f80_0000)]),
        (
            3,
            1000,
            vec![
                (2999, 0x7f80_0000),
                (1500, 0xff80_0000),
                (1499, 0x7f80_0000),
            ],
        ),
    ] {
        let elements = rows * columns;
        let mut source_words: Vec<u32> = (0..elements).map(|i| 0x3f80_0000 + i).collect();
        for &(position, bits) in &bad {
            source_words[position] = bits;
        }
        let minimum = bad.iter().map(|&(p, _)| p).min().unwrap();
        let run = run(
            &mut runtime,
            stream,
            &transpose_program(rows, columns),
            (GpuType::F32, &bytes(&source_words)),
            (GpuType::F32, &bytes(&vec![0x4000_0000; elements as usize])),
        );
        let failure = run.result.unwrap_err();
        assert_eq!(failure.kind, ErrorKind::Numeric, "{failure}");
        assert!(
            failure
                .detail
                .contains(&format!("logical index {minimum};")),
            "{failure}"
        );
        assert!(!run.valid_after, "outputs are invalid after a fault");
        let host = transpose::compile(TRANSPOSE, rows, columns, &transpose_limits()).unwrap();
        let mut host_buffers = vec![
            StorageData::F32(source_words.iter().map(|&w| f32::from_bits(w)).collect()),
            StorageData::F32(vec![0.0; elements as usize]),
        ];
        assert!(
            transpose_host_fails(&host, &mut host_buffers),
            "checked host reference also rejects this nonfinite source"
        );
        faults.push(serde_json::json!({
            "rows": rows, "columns": columns,
            "reportedMinimumSourceIndex": minimum,
        }));
    }
    // A raw bit-pattern buffer cannot feed an elementwise kernel.
    let nan = runtime
        .upload_f32_bit_patterns(&bytes(&[0x7fc0_0000]))
        .unwrap();
    assert_eq!(runtime.read(nan).unwrap_err().kind, ErrorKind::Numeric);
    runtime.free(nan).unwrap();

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
        "sm_120 tensors: {} reduce+scan cells, {} transposes, {} fault cells; final state {final_state:?}",
        cells.len(),
        transposed.len(),
        faults.len()
    );
    if let Ok(path) = std::env::var("KHAN_GPU_COLLECTIVE_RECEIPT") {
        let receipt = serde_json::json!({
            "schemaVersion": 1,
            "kind": "khan-gpu-tensor-hardware-receipt",
            "task": "P004-T05",
            "device": {
                "driverVersion": snapshot.driver_version,
                "computeCapability": [snapshot.compute_capability.0, snapshot.compute_capability.1],
            },
            "execution": "native-aot-sm120-ptx-jit-disabled",
            "quick": quick,
            "sources": {
                "reduce": khan::digest::sha256_hex(REDUCE.as_bytes()),
                "scan": khan::digest::sha256_hex(SCAN.as_bytes()),
                "transpose": khan::digest::sha256_hex(TRANSPOSE.as_bytes()),
            },
            "oracle": "independent wrapping sum, exclusive prefix and bit-exact index transpose",
            "reduceScanCells": cells,
            "transposeShapes": transposed,
            "transposeFaultCells": faults,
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
fn transpose_host_fails(source: &transpose::CheckedSource, buffers: &mut [StorageData]) -> bool {
    transpose::evaluate(source, buffers).is_err()
}
