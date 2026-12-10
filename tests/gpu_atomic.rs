//! P004-T05 / K008-AC01: scalar `gpu.atomic.add` (Proposed `elementwise-atomic-add-0`) in the
//! elementwise profile: checked IR, verifier (aliasing, types), CPU reference, NVPTX lowering,
//! typed refusals for every other target, and a hardware run of user-written colliding
//! histogram and scatter-add sources on an sm_120 NVIDIA GPU.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use khan::{
    Span,
    amdgpu::{self, AmdArchitecture, AmdOptions},
    cuda::{CudaOptions, CudaRuntime, ErrorKind},
    gpu::{
        self, Access, CompiledCubinArtifact, GpuLimits, GpuType, KernelIr, NvidiaArchitecture,
        NvptxOptions, Operation, OperationKind, Parameter, ParameterKind, Schedule, StorageData,
    },
};
use std::path::Path;

const HISTOGRAM: &str = include_str!("../examples/gpu-ports/atomic-histogram-u32.kh");
const SCATTER_U32: &str = include_str!("../examples/gpu-ports/atomic-scatter-add-u32.kh");
const SCATTER_I32: &str = include_str!("../examples/gpu-ports/atomic-scatter-add-i32.kh");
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

fn checked(source: &str) -> gpu::CheckedKernel {
    gpu::compile(source, &GpuLimits::default(), &Schedule::default()).unwrap()
}
fn reject(source: &str) -> khan::source::Diagnostic {
    gpu::compile(source, &GpuLimits::default(), &Schedule::default()).unwrap_err()
}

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
    /// Every lane hits one destination: maximal same-address atomic contention.
    AllOneBin,
    /// 99% of lanes land on two hot destinations.
    TwoHotBins,
    /// Heavily skewed (u^4): low destinations collide far more than high ones.
    Skewed,
    Uniform,
    /// `i % bins`: perfectly even.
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

// ---------------------------------------------------------------- CPU-side contract

#[test]
fn atomic_sources_verify_lower_and_evaluate_like_an_independent_oracle() {
    for source in [HISTOGRAM, SCATTER_U32, SCATTER_I32] {
        let kernel = checked(source);
        assert!(kernel.has_atomics());
        assert_eq!(kernel.atomic_bindings().len(), 1);
    }
    // Histogram base accumulation: initial contents are kept, not zeroed.
    let kernel = checked(HISTOGRAM);
    let out = gpu::evaluate(
        &kernel,
        6,
        &[],
        vec![
            StorageData::U32(vec![2, 1, 2, 0, 2, 1]),
            StorageData::U32(vec![10, 20, 30]),
        ],
    )
    .unwrap();
    assert_eq!(out[1], StorageData::U32(vec![11, 22, 33]));
    // The atomic binding may be shorter than the logical length (3 bins, 6 lanes) and empty
    // lengths leave it unchanged.
    let out = gpu::evaluate(
        &kernel,
        0,
        &[],
        vec![StorageData::U32(vec![]), StorageData::U32(vec![7, 8])],
    )
    .unwrap();
    assert_eq!(out[1], StorageData::U32(vec![7, 8]));
    // Signed scatter wraps modulo 2^32.
    let kernel = checked(SCATTER_I32);
    let out = gpu::evaluate(
        &kernel,
        4,
        &[],
        vec![
            StorageData::U32(vec![0, 0, 1, 0]),
            StorageData::I32(vec![i32::MAX, 1, -5, i32::MIN]),
            StorageData::I32(vec![0, 100]),
        ],
    )
    .unwrap();
    assert_eq!(
        out[2],
        StorageData::I32(vec![i32::MAX.wrapping_add(1).wrapping_add(i32::MIN), 95])
    );
}

#[test]
fn reference_faults_report_the_minimum_failing_invocation() {
    let kernel = checked(HISTOGRAM);
    for (indices, expected) in [
        (vec![0u32, 1, 9, 2, 7], 2usize),
        (vec![3, 0, 0], 0),
        (vec![0, 0, u32::MAX], 2),
    ] {
        let length = indices.len() as u32;
        let error = gpu::evaluate(
            &kernel,
            length,
            &[],
            vec![StorageData::U32(indices), StorageData::U32(vec![0; 3])],
        )
        .unwrap_err();
        assert_eq!(error.code, "R005");
        assert!(
            error
                .message
                .contains(&format!("at invocation {expected};")),
            "{}",
            error.message
        );
    }
    // A zero-bin buffer faults every atomic.
    assert_eq!(
        gpu::evaluate(
            &kernel,
            1,
            &[],
            vec![StorageData::U32(vec![0]), StorageData::U32(vec![])]
        )
        .unwrap_err()
        .code,
        "R005"
    );
}

#[test]
fn verifier_rejects_plain_access_to_an_atomically_bound_buffer_and_ill_typed_atomics() {
    let cases = [
        // plain load of the atomic binding
        (
            "kernel k(in v Buffer<u32>, inout b Buffer<u32>){b v gpu.index gpu.load 1u32 gpu.atomic.add b gpu.index b gpu.index gpu.load gpu.store}",
            "E0501",
            "used atomically",
        ),
        // plain store alone, before the atomic
        (
            "kernel k(in v Buffer<u32>, inout b Buffer<u32>){b gpu.index 0u32 gpu.store b v gpu.index gpu.load 1u32 gpu.atomic.add}",
            "E0501",
            "used atomically",
        ),
        // plain load through a local alias of the binding
        (
            "kernel k(in v Buffer<u32>, inout b Buffer<u32>){b dup v gpu.index gpu.load 1u32 gpu.atomic.add gpu.index gpu.load drop}",
            "E0501",
            "used atomically",
        ),
        // read-only binding
        (
            "kernel k(in v Buffer<u32>, inout b Buffer<u32>){v v gpu.index gpu.load 1u32 gpu.atomic.add b gpu.index 0u32 gpu.store}",
            "E0501",
            "inout storage",
        ),
        // f32 atomic
        (
            "kernel k(in v Buffer<u32>, inout b Buffer<f32>){b v gpu.index gpu.load 1f32 gpu.atomic.add}",
            "E0503",
            "numeric contract",
        ),
        // i32 index
        (
            "kernel k(in v Buffer<i32>, inout b Buffer<u32>){b v gpu.index gpu.load 1u32 gpu.atomic.add}",
            "E0501",
            "index must be u32",
        ),
        // value of the wrong type
        (
            "kernel k(in v Buffer<u32>, inout b Buffer<u32>){b v gpu.index gpu.load 1i32 gpu.atomic.add}",
            "E0501",
            "match the binding element type",
        ),
        // stack shape
        (
            "kernel k(in v Buffer<u32>, inout b Buffer<u32>){b gpu.atomic.add}",
            "E0501",
            "scalar value",
        ),
        (
            "kernel k(in v Buffer<u32>, inout b Buffer<u32>){gpu.index 1u32 gpu.atomic.add}",
            "E0501",
            "storage binding",
        ),
        // atomic leaves the stack empty: it produces no result
        (
            "kernel k(in v Buffer<u32>, inout b Buffer<u32>){b v gpu.index gpu.load 1u32 gpu.atomic.add drop}",
            "E0501",
            "underflow",
        ),
    ];
    for (source, code, fragment) in cases {
        let error = reject(source);
        assert_eq!(error.code, code, "{source}");
        assert!(
            error.message.contains(fragment),
            "{source}: {}",
            error.message
        );
    }
    // Aliasing is enforced by verify itself, not only by the source parser.
    let parameters = vec![
        Parameter {
            name: "b".into(),
            kind: ParameterKind::Storage {
                element: GpuType::U32,
                access: Access::InOut,
            },
            span: Span::new(0, 1),
        },
        Parameter {
            name: "v".into(),
            kind: ParameterKind::Storage {
                element: GpuType::U32,
                access: Access::Read,
            },
            span: Span::new(0, 1),
        },
    ];
    let op = |kind| Operation {
        kind,
        span: Span::new(0, 1),
    };
    let ir = |extra: Option<OperationKind>| {
        let mut operations = vec![
            op(OperationKind::Index),
            op(OperationKind::Load {
                binding: 1,
                index: 0,
            }),
            op(OperationKind::AtomicAdd {
                binding: 0,
                index: 1,
                value: 1,
            }),
        ];
        if let Some(kind) = extra {
            operations.push(op(kind));
        }
        KernelIr {
            name: "k".into(),
            parameters: parameters.clone(),
            operations,
            source_bytes: 1,
        }
    };
    gpu::verify(ir(None), &GpuLimits::default(), &Schedule::default()).unwrap();
    for plain in [
        OperationKind::Load {
            binding: 0,
            index: 0,
        },
        OperationKind::Store {
            binding: 0,
            index: 0,
            value: 1,
        },
    ] {
        let error =
            gpu::verify(ir(Some(plain)), &GpuLimits::default(), &Schedule::default()).unwrap_err();
        assert_eq!(error.code, "E0501");
        assert!(
            error.message.contains("used atomically"),
            "{}",
            error.message
        );
    }
    // A forged out-of-range binding operand is a typing error too.
    let mut bad = ir(None);
    bad.operations[2].kind = OperationKind::AtomicAdd {
        binding: 9,
        index: 1,
        value: 1,
    };
    assert!(gpu::verify(bad, &GpuLimits::default(), &Schedule::default()).is_err());
}

#[test]
fn atomic_kernels_lower_to_nvptx_and_amdgpu_and_are_refused_by_the_debug_profile() {
    let kernel = checked(HISTOGRAM);
    let artifact = gpu::emit_nvptx(
        &kernel,
        &NvptxOptions {
            architecture: NvidiaArchitecture::Sm120,
        },
    )
    .unwrap();
    let llvm = artifact.llvm_ir();
    assert!(llvm.contains("atomicrmw add ptr addrspace(1) %atomicaddress"));
    assert!(llvm.contains("monotonic"));
    assert!(
        llvm.contains("icmp uge i64 %atomicindex"),
        "bounds check precedes the update"
    );
    assert!(llvm.contains("atomicrmw umin ptr addrspace(1) %fault"));
    // The atomic binding is exempt from the per-lane shortness guard, the plain one is not.
    assert!(llvm.contains("%short0 = icmp uge i64 %lane, %len0"));
    assert!(!llvm.contains("%short1"));
    assert!(artifact.reflection().contains("\"atomic\":true"));
    assert!(artifact.bindings()[1].atomic && !artifact.bindings()[0].atomic);
    let ptx = artifact.compile_ptx(Path::new("llc")).unwrap();
    // LLVM 23 prints the memory order and scope of a monotonic, system-scope `atomicrmw`.
    assert!(
        ptx.ptx().contains("atom.relaxed.sys.global.add.u32")
            || ptx.ptx().contains("red.relaxed.sys.global.add.u32"),
        "{}",
        ptx.ptx()
    );
    // Ordinary kernels keep byte-identical reflection (no atomic key).
    let saxpy = gpu::emit_nvptx(
        &checked(include_str!("../examples/saxpy.kh")),
        &NvptxOptions {
            architecture: NvidiaArchitecture::Sm120,
        },
    )
    .unwrap();
    assert!(!saxpy.reflection().contains("atomic"));
    // A kernel whose only binding is atomic has no per-lane guard at all.
    let only = gpu::emit_nvptx(
        &checked("kernel k(inout b Buffer<u32>){b 0u32 1u32 gpu.atomic.add}"),
        &NvptxOptions {
            architecture: NvidiaArchitecture::Sm120,
        },
    )
    .unwrap();
    assert!(
        only.llvm_ir()
            .contains("br i1 false, label %faulted, label %body")
    );
    only.compile_ptx(Path::new("llc")).unwrap();

    // WGSL lowers atomics (atomic storage arrays, per-add bounds check); dispatch planning exempts the
    // atomic binding from the logical-length extent rule but keeps every other check.
    let wgsl = gpu::emit(&kernel, "private.kh").unwrap();
    assert!(wgsl.wgsl.contains("array<atomic<u32>>"), "{}", wgsl.wgsl);
    assert!(wgsl.reflection.contains("elementwise-atomic-wgsl-0"));
    let descriptor = |identity, elements: u64| gpu::BindingDescriptor {
        identity,
        element_count: elements,
        byte_length: elements * 4,
        byte_offset: 0,
        initialized: true,
    };
    let plan = gpu::plan_dispatch(
        &kernel,
        1000,
        &[descriptor(1, 1000), descriptor(2, 7)],
        &Default::default(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(plan.workgroups, 16);
    assert!(
        gpu::plan_dispatch(
            &kernel,
            1000,
            &[descriptor(1, 999), descriptor(2, 7)],
            &Default::default()
        )
        .is_err(),
        "a plain binding still needs the logical length"
    );
    assert!(
        gpu::plan_dispatch(
            &kernel,
            1000,
            &[descriptor(1, 1000), descriptor(1, 7)],
            &Default::default()
        )
        .is_err(),
        "aliased bindings are still refused"
    );
    // AMDGPU emits the atomic accumulator (compile-only; no AMD device has executed it): the
    // atomic binding is bounds-checked per atomic add, never per lane, and keeps its
    // `atomic` marker and the not-measured execution status in the sealed reflection.
    let amd = amdgpu::emit(
        &kernel,
        &AmdOptions {
            architecture: AmdArchitecture::Gfx1030,
        },
    )
    .unwrap();
    let ir = amd.llvm_ir();
    assert!(
        ir.contains("atomicrmw add ptr addrspace(1)") && ir.contains("%atomicoob"),
        "{ir}"
    );
    assert!(
        ir.contains("monotonic"),
        "relaxed order, never stronger or weaker: {ir}"
    );
    assert!(amd.bindings().iter().any(|b| b.atomic) && amd.bindings().iter().any(|b| !b.atomic));
    assert!(amd.reflection().contains("\"atomic\":true"));
    assert!(amd.reflection().contains("\"execution\":\"not-measured\""));
    // The native debug profile still refuses atomics with a typed diagnostic.
    let error = gpu::emit_nvptx_debug(
        &kernel,
        &NvptxOptions {
            architecture: NvidiaArchitecture::Sm120,
        },
        HISTOGRAM,
    )
    .unwrap_err();
    assert_eq!(error.code, "E0503", "{}", error.message);
    assert!(error.message.contains("atomic"), "{}", error.message);
}

#[test]
fn production_cli_builds_the_native_image_wgsl_and_an_unexecuted_amdgpu_code_object() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = root.join("examples/gpu-ports/atomic-histogram-u32.kh");
    let temp = std::env::temp_dir().join(format!("khan-atomic-cli-{}", std::process::id()));
    std::fs::create_dir_all(&temp).unwrap();
    let cubin = temp.join("histogram.cubin");
    let built = std::process::Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args([
            "--target",
            "nvptx64",
            "--gpu-arch",
            "sm_120",
            "--emit",
            "cubin",
            "-o",
        ])
        .arg(&cubin)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    assert!(std::fs::read(&cubin).unwrap().starts_with(b"\x7fELF"));
    let wgsl_out = temp.join("histogram.wgsl");
    let lowered = std::process::Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args(["--target", "webgpu-wgsl", "-o"])
        .arg(&wgsl_out)
        .output()
        .unwrap();
    assert!(
        lowered.status.success(),
        "{}",
        String::from_utf8_lossy(&lowered.stderr)
    );
    assert!(
        std::fs::read_to_string(&wgsl_out)
            .unwrap()
            .contains("array<atomic<u32>>")
    );
    // A separate directory: the NVPTX build above already wrote `histogram.reflect.json`.
    let amd_dir = temp.join("amd");
    std::fs::create_dir_all(&amd_dir).unwrap();
    let hsaco = amd_dir.join("histogram.hsaco");
    let built = std::process::Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args(["--target", "amdgpu", "--gpu-arch", "gfx1030", "-o"])
        .arg(&hsaco)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    assert!(std::fs::read(&hsaco).unwrap().starts_with(b"\x7fELF"));
    let receipt = std::fs::read_to_string(amd_dir.join("histogram.amdgpu.json")).unwrap();
    assert!(
        receipt.contains("\"qualification\":\"not-qualified\""),
        "{receipt}"
    );
    let _ = std::fs::remove_dir_all(temp);
}

// ---------------------------------------------------------------- hardware

fn compiled(source: &str) -> CompiledCubinArtifact {
    static CACHE: std::sync::Mutex<Vec<(String, CompiledCubinArtifact)>> =
        std::sync::Mutex::new(Vec::new());
    let artifact = gpu::emit_nvptx(
        &checked(source),
        &NvptxOptions {
            architecture: NvidiaArchitecture::Sm120,
        },
    )
    .unwrap();
    let mut cache = CACHE.lock().unwrap();
    if let Some((_, image)) = cache.iter().find(|(text, _)| text == artifact.llvm_ir()) {
        return image.clone();
    }
    let image = artifact
        .compile_ptx(Path::new("llc"))
        .unwrap()
        .compile_cubin(Path::new("ptxas"))
        .unwrap();
    cache.push((artifact.llvm_ir().to_owned(), image.clone()));
    image
}

struct Run {
    result: Result<Vec<u8>, khan::cuda::CudaError>,
    valid_after: bool,
    cubin_sha256: String,
}
/// One dispatch: upload every binding, submit, wait, read back the last (atomic) binding.
fn dispatch(
    runtime: &mut CudaRuntime,
    stream: khan::cuda::Stream,
    source: &str,
    inputs: &[(GpuType, Vec<u8>)],
    length: u32,
) -> Run {
    let image = compiled(source);
    let kernel = runtime.load_native_kernel(&image).unwrap();
    let buffers: Vec<_> = inputs
        .iter()
        .map(|(ty, data)| runtime.upload(*ty, data).unwrap())
        .collect();
    let job = runtime
        .submit(kernel, stream, &buffers, &[], length, None)
        .unwrap();
    let outcome = runtime.wait(job);
    let target = *buffers.last().unwrap();
    let snapshot = runtime.inspect(target).unwrap();
    assert!(!snapshot.writer && snapshot.readers == 0);
    let result = match outcome {
        Ok(output) => {
            // The atomic binding reports its whole extent (empty for a zero-length launch).
            let reported = &output.outputs.last().unwrap().bytes;
            if length != 0 {
                assert_eq!(reported.len(), inputs.last().unwrap().1.len());
            }
            runtime.read(target).inspect(|read| {
                if length != 0 {
                    assert_eq!(read, reported)
                }
            })
        }
        Err(error) => Err(error),
    };
    for buffer in buffers {
        runtime.free(buffer).unwrap();
    }
    Run {
        result,
        valid_after: snapshot.validity,
        cubin_sha256: image.cubin_sha256().to_owned(),
    }
}

/// Run only on an sm_120 NVIDIA GPU (compute capability 12.0; the receipt records the device). Missing tools/device are hard failures.
/// ```sh
/// CUDA_DISABLE_PTX_JIT=1 KHAN_GPU_ATOMIC_RECEIPT=/new/path.json cargo test -p khan \
///   --test gpu_atomic sm120 -- --ignored --nocapture
/// ```
/// `KHAN_GPU_ATOMIC_QUICK=1` caps lengths at 4099 (used under compute-sanitizer).
#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_user_written_atomic_histogram_and_scatter_match_cpu_reference() {
    assert_eq!(std::env::var("CUDA_DISABLE_PTX_JIT").as_deref(), Ok("1"));
    assert_ne!(std::env::var("CUDA_FORCE_PTX_JIT").as_deref(), Ok("1"));
    let quick = std::env::var("KHAN_GPU_ATOMIC_QUICK").as_deref() == Ok("1");
    let mut runtime =
        unsafe { CudaRuntime::load("libcuda.so.1", CudaOptions::native_aot()) }.unwrap();
    let snapshot = runtime.snapshot();
    assert_eq!(snapshot.compute_capability, (12, 0));
    let stream = runtime.create_stream().unwrap();
    let mut cells = Vec::new();
    let mut cubins = std::collections::BTreeSet::new();
    let histogram_kernel = checked(HISTOGRAM);
    let scatter_u32_kernel = checked(SCATTER_U32);
    let scatter_i32_kernel = checked(SCATTER_I32);

    for distribution in DISTRIBUTIONS {
        for bins in [1u32, 2, 7, 64, 251, 1024] {
            for length in LENGTHS {
                if (quick && length > 4099) || (length > 4099 && !matches!(bins, 1 | 7 | 251)) {
                    continue;
                }
                let values = indices(distribution, length, bins, u64::from(bins));
                // Histogram: nonzero base accumulates; expected by an independent loop and by
                // the checked CPU reference.
                let base: Vec<u32> = (0..bins).map(|b| b.wrapping_mul(0x0101_0101)).collect();
                let mut expected = base.clone();
                for &v in &values {
                    expected[v as usize] = expected[v as usize].wrapping_add(1);
                }
                let reference = gpu::evaluate(
                    &histogram_kernel,
                    length,
                    &[],
                    vec![
                        StorageData::U32(values.clone()),
                        StorageData::U32(base.clone()),
                    ],
                )
                .unwrap();
                assert_eq!(reference[1], StorageData::U32(expected.clone()));
                let run = dispatch(
                    &mut runtime,
                    stream,
                    HISTOGRAM,
                    &[(GpuType::U32, bytes(&values)), (GpuType::U32, bytes(&base))],
                    length,
                );
                let got = words(&run.result.unwrap_or_else(|e| {
                    panic!("histogram {distribution:?} bins {bins} length {length}: {e}")
                }));
                assert_eq!(
                    got, expected,
                    "histogram {distribution:?} bins {bins} length {length}"
                );
                assert!(run.valid_after);
                cubins.insert(run.cubin_sha256.clone());
                let hottest = expected
                    .iter()
                    .zip(&base)
                    .map(|(e, b)| e.wrapping_sub(*b))
                    .max()
                    .unwrap_or(0);
                cells.push(serde_json::json!({
                    "kernel": "atomic-histogram-u32",
                    "distribution": format!("{distribution:?}"),
                    "bins": bins, "length": length, "hottestBinCount": hottest,
                }));

                // Scatter-add u32 (wrapping values) and i32 (negative values) into `bins`
                // destinations that are shorter than the logical length.
                let mut rng = Rng(0xFEED ^ u64::from(length) ^ (u64::from(bins) << 40));
                let payload: Vec<u32> = (0..length)
                    .map(|i| if i % 5 == 0 { u32::MAX - i } else { rng.next() })
                    .collect();
                let mut expected = base.clone();
                for (&at, &v) in values.iter().zip(&payload) {
                    expected[at as usize] = expected[at as usize].wrapping_add(v);
                }
                let reference = gpu::evaluate(
                    &scatter_u32_kernel,
                    length,
                    &[],
                    vec![
                        StorageData::U32(values.clone()),
                        StorageData::U32(payload.clone()),
                        StorageData::U32(base.clone()),
                    ],
                )
                .unwrap();
                assert_eq!(reference[2], StorageData::U32(expected.clone()));
                let run = dispatch(
                    &mut runtime,
                    stream,
                    SCATTER_U32,
                    &[
                        (GpuType::U32, bytes(&values)),
                        (GpuType::U32, bytes(&payload)),
                        (GpuType::U32, bytes(&base)),
                    ],
                    length,
                );
                assert_eq!(
                    words(&run.result.unwrap_or_else(|e| {
                        panic!("scatter u32 {distribution:?} bins {bins} length {length}: {e}")
                    })),
                    expected,
                    "scatter u32 {distribution:?} bins {bins} length {length}"
                );
                cubins.insert(run.cubin_sha256);

                let signed: Vec<i32> = payload.iter().map(|&v| v as i32).collect();
                let signed_base: Vec<i32> = base.iter().map(|&v| v as i32).collect();
                let mut expected = signed_base.clone();
                for (&at, &v) in values.iter().zip(&signed) {
                    expected[at as usize] = expected[at as usize].wrapping_add(v);
                }
                let reference = gpu::evaluate(
                    &scatter_i32_kernel,
                    length,
                    &[],
                    vec![
                        StorageData::U32(values.clone()),
                        StorageData::I32(signed.clone()),
                        StorageData::I32(signed_base.clone()),
                    ],
                )
                .unwrap();
                assert_eq!(reference[2], StorageData::I32(expected.clone()));
                let run = dispatch(
                    &mut runtime,
                    stream,
                    SCATTER_I32,
                    &[
                        (GpuType::U32, bytes(&values)),
                        (
                            GpuType::I32,
                            bytes(&signed.iter().map(|&v| v as u32).collect::<Vec<_>>()),
                        ),
                        (
                            GpuType::I32,
                            bytes(&signed_base.iter().map(|&v| v as u32).collect::<Vec<_>>()),
                        ),
                    ],
                    length,
                );
                let got: Vec<i32> = words(&run.result.unwrap_or_else(|e| {
                    panic!("scatter i32 {distribution:?} bins {bins} length {length}: {e}")
                }))
                .into_iter()
                .map(|w| w as i32)
                .collect();
                assert_eq!(
                    got, expected,
                    "scatter i32 {distribution:?} bins {bins} length {length}"
                );
                cubins.insert(run.cubin_sha256);
            }
        }
    }

    // Zero-length: nothing dispatched, the atomic binding is untouched.
    let run0 = dispatch(
        &mut runtime,
        stream,
        HISTOGRAM,
        &[(GpuType::U32, vec![]), (GpuType::U32, bytes(&[5, 6, 7]))],
        0,
    );
    assert_eq!(words(&run0.result.unwrap()), vec![5, 6, 7]);

    // Faults: OOB data-dependent index (including u32::MAX and an empty bin table) reports the
    // minimum failing invocation, matching the CPU reference, and invalidates the output.
    let mut faults = Vec::new();
    for (length, bins, bad) in [
        (1u32, 0u32, vec![0usize]),
        (5, 0, vec![0, 1, 4]),
        (65, 4, vec![64]),
        (65, 4, vec![64, 33, 7]),
        (4099, 10, vec![4098, 2048, 65, 64, 63]),
        (1000, 1, vec![999]),
        (257, 251, vec![256, 3]),
        (
            LARGE_PRIME,
            251,
            vec![LARGE_PRIME as usize - 1, 700_001, 262_144],
        ),
    ] {
        if quick && length > 4099 {
            continue;
        }
        let mut values: Vec<u32> = (0..length).map(|i| i % bins.max(1)).collect();
        for (n, &position) in bad.iter().enumerate() {
            values[position] = if n == 0 { u32::MAX } else { bins + n as u32 };
        }
        let first = (0..length as usize)
            .find(|&i| values[i] >= bins)
            .expect("a failing invocation exists");
        let reference = gpu::evaluate(
            &histogram_kernel,
            length,
            &[],
            vec![
                StorageData::U32(values.clone()),
                StorageData::U32(vec![0xABCD; bins as usize]),
            ],
        )
        .unwrap_err();
        assert!(
            reference
                .message
                .contains(&format!("at invocation {first};"))
        );
        let run = dispatch(
            &mut runtime,
            stream,
            HISTOGRAM,
            &[
                (GpuType::U32, bytes(&values)),
                (GpuType::U32, bytes(&vec![0xABCD; bins as usize])),
            ],
            length,
        );
        let failure = run.result.unwrap_err();
        assert_eq!(failure.kind, ErrorKind::Bounds, "{failure}");
        assert!(
            failure
                .detail
                .contains(&format!("bounds fault lane {first};")),
            "{failure}"
        );
        assert!(!run.valid_after, "faulted atomic binding is invalid");
        faults.push(serde_json::json!({
            "length": length, "bins": bins, "failingInvocations": bad,
            "reportedMinimumInvocation": first,
        }));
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
        "sm_120 atomics: {} histogram cells (x3 kernels), {} fault cells passed; final state {final_state:?}",
        cells.len(),
        faults.len()
    );
    if let Ok(path) = std::env::var("KHAN_GPU_ATOMIC_RECEIPT") {
        let receipt = serde_json::json!({
            "schemaVersion": 1,
            "kind": "khan-gpu-atomic-add-hardware-receipt",
            "task": "P004-T05",
            "acceptance": "K008-AC01",
            "profile": "elementwise-atomic-add-0 (Proposed)",
            "device": {
                "driverVersion": snapshot.driver_version,
                "computeCapability": [snapshot.compute_capability.0, snapshot.compute_capability.1],
            },
            "execution": "native-aot-sm120-ptx-jit-disabled",
            "quick": quick,
            "sources": {
                "atomic-histogram-u32": khan::digest::sha256_hex(HISTOGRAM.as_bytes()),
                "atomic-scatter-add-u32": khan::digest::sha256_hex(SCATTER_U32.as_bytes()),
                "atomic-scatter-add-i32": khan::digest::sha256_hex(SCATTER_I32.as_bytes()),
            },
            "cubinSha256": cubins,
            "oracle": "independent accumulation loop and the checked CPU reference (gpu::evaluate); nonzero initial base",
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
