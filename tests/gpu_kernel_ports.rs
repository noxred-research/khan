//! P004-T05: staged GPU kernel ports through the real Khan NVIDIA backend.
//!
//! Ported (elementwise source profile): vector add (f32/u32/i32), SAXPY and the fused
//! SAXPY+ReLU activation. Reduction, scan, transpose, histogram/scatter-with-atomics,
//! barrier reductions, softmax and tiled matmul are NOT expressible on NVPTX today; the
//! exact compiler diagnostics are pinned here as unsupported gates rather than worked
//! around. The hardware test needs a local sm_120 NVIDIA GPU and never falls back to the CPU.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use khan::{
    cuda::{CudaOptions, CudaRuntime, ErrorKind, FiniteDomain},
    gpu::{
        self, CompiledCubinArtifact, GpuLimits, GpuType, NvidiaArchitecture, NvptxOptions, Scalar,
        Schedule, StorageData,
    },
};
use std::path::Path;

const VECTOR_ADD_F32: &str = include_str!("../examples/gpu-ports/vector-add-f32.kh");
const VECTOR_ADD_U32: &str = include_str!("../examples/gpu-ports/vector-add-u32.kh");
const VECTOR_ADD_I32: &str = include_str!("../examples/gpu-ports/vector-add-i32.kh");
const SAXPY: &str = include_str!("../examples/saxpy.kh");
const SAXPY_RELU: &str = include_str!("../examples/gpu-ports/saxpy-relu.kh");

/// Ragged logical lengths: empty, singleton, around the warp and block sizes, and the
/// largest prime not above the runtime's 1,048,576 logical-length cap.
const LENGTHS: [u32; 18] = [
    0, 1, 2, 31, 32, 33, 63, 64, 65, 255, 256, 257, 1025, 4099, 65537, 65_521, 262_139, 1_048_573,
];
const LARGE_PRIME: u32 = 1_048_573;
const SENTINEL_PAD: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Port {
    AddF32,
    AddU32,
    AddI32,
    Saxpy,
    SaxpyRelu,
}
const PORTS: [Port; 5] = [
    Port::AddF32,
    Port::AddU32,
    Port::AddI32,
    Port::Saxpy,
    Port::SaxpyRelu,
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
    /// Finite f32 with magnitude in roughly 2^-30..2^30; sums/products never overflow.
    fn finite(&mut self) -> f32 {
        let bits = self.next();
        let exponent = 97 + (bits >> 24) % 61; // biased 97..=157
        f32::from_bits((bits & 0x8000_0000) | (exponent << 23) | (bits & 0x007f_ffff))
    }
}

impl Port {
    fn name(self) -> &'static str {
        match self {
            Port::AddF32 => "vector-add-f32",
            Port::AddU32 => "vector-add-u32",
            Port::AddI32 => "vector-add-i32",
            Port::Saxpy => "saxpy",
            Port::SaxpyRelu => "saxpy-relu",
        }
    }
    fn source(self) -> &'static str {
        match self {
            Port::AddF32 => VECTOR_ADD_F32,
            Port::AddU32 => VECTOR_ADD_U32,
            Port::AddI32 => VECTOR_ADD_I32,
            Port::Saxpy => SAXPY,
            Port::SaxpyRelu => SAXPY_RELU,
        }
    }
    fn element(self) -> GpuType {
        match self {
            Port::AddU32 => GpuType::U32,
            Port::AddI32 => GpuType::I32,
            _ => GpuType::F32,
        }
    }
    fn scalars(self) -> Vec<Scalar> {
        match self {
            Port::Saxpy => vec![Scalar::F32(-1.75)],
            Port::SaxpyRelu => vec![Scalar::F32(0.625)],
            _ => vec![],
        }
    }
    fn domain(self) -> Option<FiniteDomain> {
        (self.element() == GpuType::F32).then_some(FiniteDomain::CallerAssumedFinite)
    }
    /// Storage bindings in declaration order. The final binding is the initialized output.
    fn inputs(self, length: usize) -> Vec<StorageData> {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ (length as u64) << 8 ^ self as u64);
        match self {
            Port::AddU32 => {
                let a = (0..length).map(|_| rng.next()).collect();
                // Biased high so a large share of sums wraps modulo 2^32.
                let b = (0..length).map(|_| rng.next() | 0x8000_0000).collect();
                vec![
                    StorageData::U32(a),
                    StorageData::U32(b),
                    StorageData::U32(vec![0xDEAD_BEEF; length]),
                ]
            }
            Port::AddI32 => {
                let a = (0..length).map(|_| rng.next() as i32).collect();
                let b = (0..length).map(|_| rng.next() as i32).collect();
                let mut a: Vec<i32> = a;
                let mut b: Vec<i32> = b;
                for (i, (x, y)) in a.iter_mut().zip(b.iter_mut()).enumerate() {
                    match i % 61 {
                        0 => (*x, *y) = (i32::MAX, 1),
                        1 => (*x, *y) = (i32::MIN, -1),
                        2 => (*x, *y) = (i32::MIN, i32::MIN),
                        _ => {}
                    }
                }
                vec![
                    StorageData::I32(a),
                    StorageData::I32(b),
                    StorageData::I32(vec![-1; length]),
                ]
            }
            Port::AddF32 => {
                let mut a: Vec<f32> = (0..length).map(|_| rng.finite()).collect();
                let mut b: Vec<f32> = (0..length).map(|_| rng.finite()).collect();
                for i in 0..length {
                    match i % 89 {
                        0 => (a[i], b[i]) = (f32::MAX, 0.0),
                        1 => (a[i], b[i]) = (-0.0, -0.0),
                        2 => (a[i], b[i]) = (f32::MIN_POSITIVE / 2.0, f32::MIN_POSITIVE / 4.0),
                        3 => (a[i], b[i]) = (1.0, -1.0),
                        _ => {}
                    }
                }
                vec![
                    StorageData::F32(a),
                    StorageData::F32(b),
                    StorageData::F32(vec![7.0; length]),
                ]
            }
            Port::Saxpy | Port::SaxpyRelu => {
                let mut x: Vec<f32> = (0..length).map(|_| rng.finite()).collect();
                let y: Vec<f32> = (0..length).map(|_| rng.finite()).collect();
                for (i, v) in x.iter_mut().enumerate() {
                    match i % 53 {
                        0 => *v = 0.0,
                        1 => *v = -0.0,
                        2 => *v = f32::MIN_POSITIVE / 2.0,
                        _ => {}
                    }
                }
                vec![StorageData::F32(x), StorageData::F32(y)]
            }
        }
    }
    /// Independent Rust arithmetic, not the checked-IR evaluator. Khan's NVPTX contract
    /// disables FMA contraction (`-fp-contract=off`, `fmad=false`), so these are exact.
    fn expected(self, inputs: &[StorageData]) -> StorageData {
        match (self, inputs) {
            (Port::AddF32, [StorageData::F32(a), StorageData::F32(b), _]) => {
                StorageData::F32(a.iter().zip(b).map(|(a, b)| a + b).collect())
            }
            (Port::AddU32, [StorageData::U32(a), StorageData::U32(b), _]) => {
                StorageData::U32(a.iter().zip(b).map(|(a, b)| a.wrapping_add(*b)).collect())
            }
            (Port::AddI32, [StorageData::I32(a), StorageData::I32(b), _]) => {
                StorageData::I32(a.iter().zip(b).map(|(a, b)| a.wrapping_add(*b)).collect())
            }
            (Port::Saxpy, [StorageData::F32(x), StorageData::F32(y)]) => {
                let Scalar::F32(a) = self.scalars()[0] else {
                    unreachable!()
                };
                StorageData::F32(x.iter().zip(y).map(|(x, y)| a * x + y).collect())
            }
            (Port::SaxpyRelu, [StorageData::F32(x), StorageData::F32(y)]) => {
                let Scalar::F32(a) = self.scalars()[0] else {
                    unreachable!()
                };
                StorageData::F32(
                    x.iter()
                        .zip(y)
                        .map(|(x, y)| {
                            let v = a * x + y;
                            if v > 0.0 { v } else { 0.0 }
                        })
                        .collect(),
                )
            }
            _ => unreachable!("input shape belongs to the same port"),
        }
    }
}

fn to_bytes(data: &StorageData) -> Vec<u8> {
    match data {
        StorageData::F32(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        StorageData::I32(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
        StorageData::U32(v) => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
    }
}
/// 0x5A5A_5A5A is a finite f32 (about 1.5e16), so f32 uploads accept the guard pattern.
fn sentinel_bytes(words: usize) -> Vec<u8> {
    vec![0x5A; words * 4]
}
fn checked(source: &str, block: u32) -> gpu::CheckedKernel {
    gpu::compile(
        source,
        &GpuLimits::default(),
        &Schedule {
            workgroup_size: block,
        },
    )
    .unwrap()
}
fn artifact(source: &str, architecture: NvidiaArchitecture, block: u32) -> gpu::NvptxArtifact {
    gpu::emit_nvptx(&checked(source, block), &NvptxOptions { architecture }).unwrap()
}
fn cubin(source: &str, architecture: NvidiaArchitecture, block: u32) -> CompiledCubinArtifact {
    artifact(source, architecture, block)
        .compile_ptx(Path::new("llc"))
        .unwrap()
        .compile_cubin(Path::new("ptxas"))
        .unwrap()
}

#[test]
fn ported_sources_compile_through_wgsl_and_real_nvptx_native_images() {
    for port in PORTS {
        for block in [1, 64, 256] {
            let kernel = checked(port.source(), block);
            let wgsl = gpu::emit(&kernel, port.name()).unwrap();
            assert!(
                wgsl.wgsl
                    .contains(&format!("@workgroup_size({block}, 1, 1)"))
            );
        }
        for architecture in [NvidiaArchitecture::Sm80, NvidiaArchitecture::Sm120] {
            let image = cubin(port.source(), architecture, 64);
            assert!(image.cubin().starts_with(b"\x7fELF"), "{}", port.name());
            assert_eq!(image.artifact().architecture(), architecture);
        }
    }
}

#[test]
fn checked_ir_oracle_matches_independent_arithmetic_on_ragged_sizes() {
    let limits = GpuLimits {
        // Test-local oracle admission for the 1,048,573-element case only.
        max_reference_steps: 100_000_000,
        ..GpuLimits::default()
    };
    for port in PORTS {
        let kernel = gpu::compile(port.source(), &limits, &Schedule::default()).unwrap();
        for length in LENGTHS {
            let inputs = port.inputs(length as usize);
            let expected = port.expected(&inputs);
            let result = gpu::evaluate(&kernel, length, &port.scalars(), inputs).unwrap();
            assert_eq!(
                to_bytes(result.last().unwrap()),
                to_bytes(&expected),
                "{} length {length}",
                port.name()
            );
        }
    }
}

/// Exact diagnostics for sources the NVIDIA/elementwise profile cannot express.
/// `(path, source, message, offending span text)`; all are E0503. Nothing is rewritten
/// into raw PTX/LLVM and no CPU fallback exists.
fn unsupported_gates() -> Vec<(&'static str, &'static str, &'static str, &'static str)> {
    vec![
        (
            "examples/gpu-ports/unsupported/scatter-add.kh",
            include_str!("../examples/gpu-ports/unsupported/scatter-add.kh"),
            "GPU accesses require the proved gpu.index; arbitrary/scatter indexing is unsupported",
            "gpu.load",
        ),
        (
            "examples/gpu-ports/unsupported/block-reduce-barrier.kh",
            include_str!("../examples/gpu-ports/unsupported/block-reduce-barrier.kh"),
            "unsupported GPU word/call/collective: gpu.workgroup.barrier",
            "gpu.workgroup.barrier",
        ),
        (
            "examples/gpu-ports/unsupported/softmax.kh",
            include_str!("../examples/gpu-ports/unsupported/softmax.kh"),
            "unsupported GPU word/call/collective: gpu.exp",
            "gpu.exp",
        ),
        (
            "examples/gpu-ports/unsupported/matmul-tiled.kh",
            include_str!("../examples/gpu-ports/unsupported/matmul-tiled.kh"),
            "unsupported GPU word/call/collective: gpu.tile.load",
            "gpu.tile.load",
        ),
        (
            "tests/fixtures/collective-reduce.kh",
            include_str!("fixtures/collective-reduce.kh"),
            "unsupported GPU word/call/collective: tensor.reduce.add.wrap",
            "tensor.reduce.add.wrap",
        ),
        (
            "tests/fixtures/collective-scan.kh",
            include_str!("fixtures/collective-scan.kh"),
            "unsupported GPU word/call/collective: tensor.scan.exclusive.add.wrap",
            "tensor.scan.exclusive.add.wrap",
        ),
        (
            "tests/fixtures/transpose-f32.kh",
            include_str!("fixtures/transpose-f32.kh"),
            "unsupported GPU word/call/collective: tensor.transpose",
            "tensor.transpose",
        ),
    ]
}

#[test]
fn unsupported_kernels_stop_at_exact_source_profile_diagnostics_for_every_target() {
    for (path, source, message, word) in unsupported_gates() {
        let error =
            gpu::compile(source, &GpuLimits::default(), &Schedule::default()).expect_err(path);
        assert_eq!(error.code, "E0503", "{path}");
        assert_eq!(error.message, message, "{path}");
        assert_eq!(&source[error.span.start..error.span.end], word, "{path}");
    }
}

#[test]
fn production_cli_reports_the_same_unsupported_nvptx_diagnostics() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (path, _, library_message, _) in unsupported_gates() {
        // The library elementwise front end still refuses the barrier word. The production CLI
        // selects the Proposed structured workgroup profile for any source that uses a word of
        // that profile; the f32 barrier reduction gate is then refused because the profile
        // admits only u32/i32 (an honest, different diagnostic).
        let message = if path.ends_with("block-reduce-barrier.kh") {
            "f32 is not admitted in the structured workgroup profile"
        } else {
            library_message
        };
        let temp = std::env::temp_dir().join(format!(
            "khan-gpu-ports-{}-{}.cubin",
            std::process::id(),
            path.replace('/', "_")
        ));
        let _ = std::fs::remove_file(&temp);
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("build")
            .arg(root.join(path))
            .args([
                "--target",
                "nvptx64",
                "--gpu-arch",
                "sm_120",
                "--emit",
                "cubin",
                "-o",
            ])
            .arg(&temp)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{path}");
        assert!(
            stderr.contains(&format!("E0503: {message}")),
            "{path}: {stderr}"
        );
        assert!(!temp.exists(), "{path} must not create a cubin");
    }
}

/// Run only on an sm_120 NVIDIA GPU (compute capability 12.0; the receipt records the device). Missing tools/device are hard failures.
/// ```sh
/// CUDA_DISABLE_PTX_JIT=1 KHAN_GPU_PORTS_RECEIPT=/new/path.json cargo test -p khan \
///   --test gpu_kernel_ports sm120 -- --ignored --nocapture
/// ```
/// Set `KHAN_GPU_PORTS_QUICK=1` to cap lengths at 4099 (used under compute-sanitizer).
#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_native_aot_ports_match_cpu_reference_on_ragged_sizes() {
    assert_eq!(std::env::var("CUDA_DISABLE_PTX_JIT").as_deref(), Ok("1"));
    assert_ne!(std::env::var("CUDA_FORCE_PTX_JIT").as_deref(), Ok("1"));
    let quick = std::env::var("KHAN_GPU_PORTS_QUICK").as_deref() == Ok("1");
    let mut runtime =
        unsafe { CudaRuntime::load("libcuda.so.1", CudaOptions::native_aot()) }.unwrap();
    let snapshot = runtime.snapshot();
    assert_eq!(snapshot.compute_capability, (12, 0));
    let stream = runtime.create_stream().unwrap();
    let mut rows = Vec::new();
    let mut images = Vec::new();
    let mut cells = 0usize;
    for port in PORTS {
        for block in [1u32, 64, 256] {
            let image = cubin(port.source(), NvidiaArchitecture::Sm120, block);
            let kernel = runtime.load_native_kernel(&image).unwrap();
            let mut lengths_run = Vec::new();
            for length in LENGTHS {
                // One-thread workgroups would launch up to a million blocks; ragged
                // coverage for them stays at small lengths.
                if (block == 1 && length > 4099) || (quick && length > 4099) {
                    continue;
                }
                for pad in [0usize, SENTINEL_PAD] {
                    let inputs = port.inputs(length as usize);
                    let expected = to_bytes(&port.expected(&inputs));
                    let mut buffers = Vec::new();
                    for data in &inputs {
                        let mut bytes = to_bytes(data);
                        bytes.extend(sentinel_bytes(pad));
                        buffers.push(runtime.upload(port.element(), &bytes).unwrap());
                    }
                    let job = runtime
                        .submit(
                            kernel,
                            stream,
                            &buffers,
                            &port.scalars(),
                            length,
                            port.domain(),
                        )
                        .unwrap();
                    let output = runtime.wait(job).unwrap();
                    assert_eq!(
                        output.cubin_sha256.as_deref(),
                        Some(image.cubin_sha256()),
                        "native-only execution identity"
                    );
                    let width = length as usize * 4;
                    let result = runtime.read(*buffers.last().unwrap()).unwrap();
                    assert_eq!(
                        &result[..width],
                        &expected[..],
                        "{} block {block} length {length}: first mismatch word {:?}",
                        port.name(),
                        result[..width]
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .zip(expected.as_chunks::<4>().0)
                            .position(|(g, e)| g != e)
                    );
                    assert_eq!(
                        &result[width..],
                        &sentinel_bytes(pad)[..],
                        "{} block {block} length {length}: logical tail was written",
                        port.name()
                    );
                    // Inputs are read-only: every input binding is unchanged.
                    for (buffer, data) in buffers.iter().zip(&inputs).take(inputs.len() - 1) {
                        assert_eq!(runtime.read(*buffer).unwrap()[..width], to_bytes(data)[..]);
                    }
                    for buffer in buffers {
                        runtime.free(buffer).unwrap();
                    }
                    cells += 1;
                }
                lengths_run.push(length);
            }
            images.push((port, block, image.cubin_sha256().to_string(), lengths_run));
            rows.push(kernel);
        }
    }
    // Logical-length cap is a checked budget, never truncation.
    let kernel = rows[0];
    let probe = runtime.upload(GpuType::F32, &[0u8; 4]).unwrap();
    let probes = [probe, probe, probe];
    assert_eq!(
        runtime
            .submit(
                kernel,
                stream,
                &probes,
                &[],
                1_048_577,
                Some(FiniteDomain::CallerAssumedFinite)
            )
            .unwrap_err()
            .kind,
        ErrorKind::Budget
    );
    runtime.free(probe).unwrap();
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
    println!("sm_120 ports: {cells} cells passed; final state {final_state:?}");
    if let Ok(path) = std::env::var("KHAN_GPU_PORTS_RECEIPT") {
        let kernels: Vec<_> = images
            .iter()
            .map(|(port, block, cubin_sha256, lengths)| {
                serde_json::json!({
                    "port": port.name(),
                    "sourceSha256": khan::digest::sha256_hex(port.source().as_bytes()),
                    "workgroupSize": block,
                    "cubinSha256": cubin_sha256,
                    "lengths": lengths,
                })
            })
            .collect();
        let receipt = serde_json::json!({
            "schemaVersion": 1,
            "kind": "khan-gpu-port-hardware-receipt",
            "task": "P004-T05",
            "device": {
                "driverVersion": snapshot.driver_version,
                "computeCapability": [snapshot.compute_capability.0, snapshot.compute_capability.1],
            },
            "execution": "native-aot-sm120-ptx-jit-disabled",
            "quick": quick,
            "paddings": [0, SENTINEL_PAD],
            "largePrime": LARGE_PRIME,
            "cellsPassed": cells,
            "oracle": "independent Rust arithmetic, bit-exact; tail sentinel and input immutability checked",
            "kernels": kernels,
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
