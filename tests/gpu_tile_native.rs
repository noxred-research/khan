//! P006-T01 / K008-AC02: the tiled f32 matmul with a fused ReLU epilogue as real native sm_120
//! cubins on an sm_120 NVIDIA GPU, differential against the independent naive oracle, the tile
//! reference evaluator and the checked host reference, over ragged shapes including M=1, N=1,
//! K below the tile and zero extents, with exact-size buffers so masked accesses that stray out
//! of range are caught by compute-sanitizer memcheck.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use khan::{
    cuda::{CudaOptions, CudaRuntime, ErrorKind, FiniteDomain},
    gpu::{self, CompiledCubinArtifact, GpuLimits, GpuType, NvidiaArchitecture, StorageData},
    gpu_collectives as host,
    gpu_native_collective::{CompiledNativeProgram, NativeProgram},
    gpu_tile::{self as tile, RightLayout, TileRunError},
    gpu_tile_nvptx as lowering,
    gpu_tile_plan::MatmulShape,
};
use std::path::Path;

#[path = "common/gpu_tile_reference.rs"]
mod reference;
use reference::{FaultCase, SHAPES, bits, data, first_fault, limits, naive, shape_of};

const MATMUL: &str = include_str!("../examples/gpu-ports/tile-matmul.kh");
const MATMUL_RELU: &str = include_str!("../examples/gpu-ports/tile-matmul-relu.kh");
const NAMES: [&str; 3] = ["a", "b", "c"];
const SM120: NvidiaArchitecture = NvidiaArchitecture::Sm120;
/// Larger shapes the checked host reference's work ceiling would refuse; they run through the
/// IR path against the naive oracle only (K long, M long, N long, batched, many tiles).
const BIG: [(u32, u32, u32, u32); 7] = [
    (1, 200, 199, 197),
    (1, 3, 4099, 2),
    (1, 4099, 3, 5),
    (1, 2, 5, 4099),
    (6, 65, 66, 67),
    (1, 512, 32, 512),
    (1, 1, 20_000, 1),
];

fn bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|w| f32::from_le_bytes(*w))
        .collect()
}

/// Identical kernels shared by programs that differ only in plan extents compile once through
/// the real llc and ptxas; `bind_images` re-checks every kernel against its image.
fn compiled(program: &NativeProgram) -> CompiledNativeProgram {
    static CACHE: std::sync::Mutex<Vec<(String, CompiledCubinArtifact)>> =
        std::sync::Mutex::new(Vec::new());
    let mut cache = CACHE.lock().unwrap();
    let images = program
        .kernels()
        .iter()
        .map(|kernel| {
            // Images are bound to the artifact identity (source bytes or IR structure) as well
            // as the LLVM text.
            let key = format!("{}\0{}", program.source_sha256(), kernel.llvm_ir());
            if let Some((_, image)) = cache.iter().find(|(text, _)| *text == key) {
                return image.clone();
            }
            let image = kernel
                .compile_ptx(Path::new("llc"))
                .unwrap()
                .compile_cubin(Path::new("ptxas"))
                .unwrap();
            cache.push((key, image.clone()));
            image
        })
        .collect();
    program.bind_images(images).unwrap()
}

struct Run {
    result: Result<Vec<f32>, khan::cuda::CudaError>,
    valid_after: bool,
    cubins: Vec<String>,
}
fn dispatch(
    runtime: &mut CudaRuntime,
    stream: khan::cuda::Stream,
    program: &NativeProgram,
    (a, b): (&[f32], &[f32]),
    initial: &[f32],
) -> Run {
    let compiled = compiled(program);
    let kernels = runtime.load_native_collective(&compiled).unwrap();
    // Exact-size allocations: an out-of-range masked access lands outside the allocation.
    let a_buffer = runtime.upload_f32_bit_patterns(&bytes(a)).unwrap();
    let b_buffer = runtime.upload_f32_bit_patterns(&bytes(b)).unwrap();
    let c_buffer = runtime.upload(GpuType::F32, &bytes(initial)).unwrap();
    let outcome =
        runtime.run_native_program(stream, &compiled, &kernels, &[a_buffer, b_buffer], c_buffer);
    let snapshot = runtime.inspect(c_buffer).unwrap();
    assert!(!snapshot.writer && snapshot.readers == 0);
    assert_eq!(runtime.inspect(a_buffer).unwrap().readers, 0);
    let cubins = outcome
        .as_ref()
        .map(|report| report.cubin_sha256.clone())
        .unwrap_or_default();
    let result = outcome
        .and_then(|_| runtime.read(c_buffer))
        .map(|b| floats(&b));
    if a.iter().chain(b).all(|v| v.is_finite()) {
        // Inputs are read-only.
        assert_eq!(runtime.read(a_buffer).unwrap(), bytes(a));
        assert_eq!(runtime.read(b_buffer).unwrap(), bytes(b));
    }
    for buffer in [a_buffer, b_buffer, c_buffer] {
        runtime.free(buffer).unwrap();
    }
    Run {
        result,
        valid_after: snapshot.validity,
        cubins,
    }
}

fn ir_program(
    shape: MatmulShape,
    relu: bool,
    right: RightLayout,
) -> (tile::CheckedTile, NativeProgram) {
    let checked = tile::verify(tile::matmul_program(shape, relu, right, NAMES)).unwrap();
    let program = lowering::lower_ir(&checked, SM120).unwrap();
    (checked, program)
}

/// Run only on an sm_120 NVIDIA GPU (compute capability 12.0; the receipt records the device). Missing tools/device are hard failures.
/// ```sh
/// CUDA_DISABLE_PTX_JIT=1 KHAN_GPU_TILE_RECEIPT=/new/path.json cargo test -p khan \
///   --test gpu_tile_native sm120 -- --ignored --nocapture
/// ```
/// `KHAN_GPU_TILE_QUICK=1` skips the BIG shapes (used under compute-sanitizer racecheck).
#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_tiled_matmul_relu_matches_every_reference_on_ragged_shapes_and_faults_exactly() {
    assert_eq!(std::env::var("CUDA_DISABLE_PTX_JIT").as_deref(), Ok("1"));
    assert_ne!(std::env::var("CUDA_FORCE_PTX_JIT").as_deref(), Ok("1"));
    let quick = std::env::var("KHAN_GPU_TILE_QUICK").as_deref() == Ok("1");
    let mut runtime =
        unsafe { CudaRuntime::load("libcuda.so.1", CudaOptions::native_aot()) }.unwrap();
    let snapshot = runtime.snapshot();
    assert_eq!(snapshot.compute_capability, (12, 0));
    let stream = runtime.create_stream().unwrap();
    let mut cells = Vec::new();
    let mut cubins = std::collections::BTreeSet::new();

    let mut shapes: Vec<((u32, u32, u32, u32), bool)> = SHAPES.iter().map(|&s| (s, true)).collect();
    if !quick {
        shapes.extend(BIG.iter().map(|&s| (s, false)));
    }
    for (dims, host_admitted) in shapes {
        let shape = shape_of(dims);
        let [a_n, b_n, c_n] = shape.elements().unwrap();
        let empty = shape.m == 0 || shape.n == 0 || shape.batch == 0;
        for relu in [false, true] {
            for (right, bt) in [
                (RightLayout::Stored, false),
                (RightLayout::Transposed, true),
            ] {
                let (a, b) = (
                    data(a_n as usize, 17 + u64::from(dims.2)),
                    data(b_n as usize, 29 + u64::from(dims.3)),
                );
                let initial = vec![1.5f32; c_n as usize];
                let want = naive(shape, &a, &b, relu, bt);
                // Source path (bound to the exact source bytes) where the host reference admits
                // the shape; otherwise the verified IR path.
                let (checked, program, source_bound) = if host_admitted && !bt {
                    let source =
                        tile::compile(if relu { MATMUL_RELU } else { MATMUL }, shape, &limits())
                            .unwrap();
                    let program = lowering::lower_source(&source, SM120).unwrap();
                    // Host reference differential (bit-for-bit).
                    let mut buffers = vec![
                        StorageData::F32(a.clone()),
                        StorageData::F32(b.clone()),
                        StorageData::F32(initial.clone()),
                    ];
                    host::evaluate(source.host_semantics(), &mut buffers).unwrap();
                    let StorageData::F32(reference) = &buffers[2] else {
                        unreachable!()
                    };
                    if !empty {
                        assert_eq!(bits(reference), bits(&want), "host vs oracle {dims:?}");
                    }
                    (source.tile().clone(), program, true)
                } else {
                    let (checked, program) = ir_program(shape, relu, right);
                    (checked, program, false)
                };
                assert_eq!(program.passes().len(), usize::from(!empty));
                let device = dispatch(&mut runtime, stream, &program, (&a, &b), &initial);
                let got = device
                    .result
                    .unwrap_or_else(|e| panic!("{dims:?} relu {relu} bt {bt}: {e}"));
                assert!(device.valid_after);
                if empty {
                    assert_eq!(
                        bits(&got),
                        bits(&initial),
                        "empty output stays untouched {dims:?}"
                    );
                } else {
                    assert_eq!(
                        bits(&got),
                        bits(&want),
                        "device vs oracle {dims:?} relu {relu} bt {bt}"
                    );
                    let mut tile_out = initial.clone();
                    tile::evaluate(&checked, [&a, &b], &mut tile_out).unwrap();
                    assert_eq!(
                        bits(&got),
                        bits(&tile_out),
                        "device vs tile evaluator {dims:?}"
                    );
                }
                cubins.extend(device.cubins);
                cells.push(serde_json::json!({
                    "batch": dims.0, "m": dims.1, "k": dims.2, "n": dims.3,
                    "relu": relu, "rightLayout": if bt { "transposed" } else { "stored" },
                    "path": if source_bound { "source" } else { "ir" },
                    "grid": program.passes().first().map(|p| p.grid.to_vec()),
                }));
            }
        }
    }

    // Faults: NaN/infinity operands and overflowing products/sums fault the first consuming
    // output, invalidate C, and the buffer is usable again after reinitialization.
    let big = 1.0e30f32;
    let fault_cases: &[FaultCase] = &[
        ((1, 9, 9, 9), vec![('a', 40, f32::NAN)]),
        ((1, 9, 9, 9), vec![('b', 13, f32::INFINITY)]),
        ((1, 9, 9, 9), vec![('a', 0, big), ('b', 0, big)]),
        (
            (1, 17, 5, 3),
            vec![('b', 7, f32::NEG_INFINITY), ('a', 80, f32::NAN)],
        ),
        ((3, 5, 7, 9), vec![('a', 100, f32::INFINITY)]),
        ((3, 5, 7, 9), vec![('b', 150, f32::NAN)]),
        ((1, 1, 1, 1), vec![('a', 0, f32::NAN)]),
        ((1, 8, 8, 8), vec![('a', 63, big), ('b', 63, big)]),
        (
            (1, 130, 129, 131),
            vec![('a', 130 * 129 - 1, f32::INFINITY), ('b', 5000, f32::NAN)],
        ),
    ];
    let mut faults = Vec::new();
    for (dims, edits) in fault_cases {
        let shape = shape_of(*dims);
        let [a_n, b_n, c_n] = shape.elements().unwrap();
        for (right, bt) in [
            (RightLayout::Stored, false),
            (RightLayout::Transposed, true),
        ] {
            let (mut a, mut b) = (data(a_n as usize, 41), data(b_n as usize, 42));
            for &(which, index, value) in edits {
                if which == 'a' {
                    a[index] = value;
                } else {
                    b[index] = value;
                }
            }
            let expected = first_fault(shape, &a, &b, bt).expect("a fault exists");
            let (checked, program) = ir_program(shape, true, right);
            let mut c = vec![3.5f32; c_n as usize];
            let Err(TileRunError::Fault { output_index }) =
                tile::evaluate(&checked, [&a, &b], &mut c)
            else {
                panic!("tile evaluator must fault {dims:?}")
            };
            assert_eq!(output_index, expected);
            let device = dispatch(
                &mut runtime,
                stream,
                &program,
                (&a, &b),
                &vec![3.5f32; c_n as usize],
            );
            let failure = device.result.unwrap_err();
            assert_eq!(failure.kind, ErrorKind::Numeric, "{failure}");
            assert!(
                failure
                    .detail
                    .contains(&format!("logical index {expected};")),
                "{dims:?} bt {bt}: {failure}"
            );
            assert!(!device.valid_after, "faulted C is invalid");
            faults.push(serde_json::json!({
                "batch": dims.0, "m": dims.1, "k": dims.2, "n": dims.3,
                "rightLayout": if bt { "transposed" } else { "stored" },
                "reportedFirstConsumingOutput": expected,
            }));
        }
    }

    // Device differential for fusion: fused matmul.relu equals matmul followed by a separate
    // elementwise ReLU kernel, bit-for-bit, and the pre-activation exists only in the unfused run.
    let relu_kernel = gpu::emit_nvptx(
        &gpu::compile(
            "kernel relu(in x Buffer<f32>, inout y Buffer<f32>){y gpu.index 0f32 x gpu.index gpu.load dup 0f32 > select gpu.store}",
            &GpuLimits::default(),
            &Default::default(),
        )
        .unwrap(),
        &gpu::NvptxOptions { architecture: SM120 },
    )
    .unwrap()
    .compile_ptx(Path::new("llc"))
    .unwrap()
    .compile_cubin(Path::new("ptxas"))
    .unwrap();
    let relu_module = runtime.load_native_kernel(&relu_kernel).unwrap();
    let mut fused_cells = 0;
    for dims in [
        (1, 17, 9, 10),
        (3, 5, 7, 9),
        (1, 130, 129, 131),
        (1, 1, 5, 1),
        (1, 1, 0, 1),
    ] {
        let shape = shape_of(dims);
        let [a_n, b_n, c_n] = shape.elements().unwrap();
        let (a, b) = (data(a_n as usize, 77), data(b_n as usize, 78));
        let (_, plain) = ir_program(shape, false, RightLayout::Stored);
        let (_, fused) = ir_program(shape, true, RightLayout::Stored);
        let pre = dispatch(
            &mut runtime,
            stream,
            &plain,
            (&a, &b),
            &vec![0.25; c_n as usize],
        )
        .result
        .unwrap();
        let x = runtime.upload(GpuType::F32, &bytes(&pre)).unwrap();
        let y = runtime
            .upload(GpuType::F32, &bytes(&vec![9.0; c_n as usize]))
            .unwrap();
        let job = runtime
            .submit(
                relu_module,
                stream,
                &[x, y],
                &[],
                c_n as u32,
                Some(FiniteDomain::CallerAssumedFinite),
            )
            .unwrap();
        runtime.wait(job).unwrap();
        let separate = floats(&runtime.read(y).unwrap());
        runtime.free(x).unwrap();
        runtime.free(y).unwrap();
        let together = dispatch(
            &mut runtime,
            stream,
            &fused,
            (&a, &b),
            &vec![0.25; c_n as usize],
        )
        .result
        .unwrap();
        assert_eq!(
            bits(&separate),
            bits(&together),
            "fused vs separate relu {dims:?}"
        );
        fused_cells += 1;
    }

    // Refusals before any launch: wrong input count, aliased inputs, wrong extents.
    let (_, program) = ir_program(MatmulShape::rank2(5, 5, 5), false, RightLayout::Stored);
    let compiled_program = compiled(&program);
    let kernels = runtime.load_native_collective(&compiled_program).unwrap();
    let buffers: Vec<_> = (0..3)
        .map(|_| runtime.upload(GpuType::F32, &bytes(&[1.0; 25])).unwrap())
        .collect();
    let too_few = runtime.run_native_program(
        stream,
        &compiled_program,
        &kernels,
        &[buffers[0]],
        buffers[2],
    );
    assert_eq!(too_few.unwrap_err().kind, ErrorKind::Invalid);
    let aliased = runtime.run_native_program(
        stream,
        &compiled_program,
        &kernels,
        &[buffers[0], buffers[0]],
        buffers[2],
    );
    assert_eq!(aliased.unwrap_err().kind, ErrorKind::Invalid);
    let short = runtime.upload(GpuType::F32, &bytes(&[1.0; 24])).unwrap();
    let wrong = runtime.run_native_program(
        stream,
        &compiled_program,
        &kernels,
        &[buffers[0], short],
        buffers[2],
    );
    assert_eq!(wrong.unwrap_err().kind, ErrorKind::Invalid);
    for buffer in buffers.into_iter().chain([short]) {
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
        "sm_120 tile matmul: {} shape cells, {} fault cells, {} fused-vs-separate cells; final state {final_state:?}",
        cells.len(),
        faults.len(),
        fused_cells
    );
    if let Ok(path) = std::env::var("KHAN_GPU_TILE_RECEIPT") {
        let receipt = serde_json::json!({
            "schemaVersion": 1,
            "kind": "khan-gpu-tile-matmul-hardware-receipt",
            "task": "P006-T01",
            "acceptance": "K008-AC02",
            "profile": "tile-matmul-8x8-w64 (Proposed choices in gpu.md)",
            "device": {
                "driverVersion": snapshot.driver_version,
                "computeCapability": [snapshot.compute_capability.0, snapshot.compute_capability.1],
            },
            "execution": "native-aot-sm120-ptx-jit-disabled",
            "quick": quick,
            "sources": {
                "tile-matmul": khan::digest::sha256_hex(MATMUL.as_bytes()),
                "tile-matmul-relu": khan::digest::sha256_hex(MATMUL_RELU.as_bytes()),
            },
            "cubinSha256": cubins,
            "oracle": "independent naive matmul (separate multiply/add, ascending k) bit-for-bit, the tile reference evaluator and, for source-path shapes, the checked host reference",
            "shapeCells": cells,
            "faultCells": faults,
            "fusedVersusSeparateCells": fused_cells,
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
