//! Shared sm_120 hardware harness for the scheduled tiled-matmul tests, the tuner receipt and the
//! benchmark example: tool identity, a compiled-image cache keyed by kernel text, a run helper
//! over exact-size buffers, independent mma oracles and tolerance checking, and the
//! device-backed tuning [`Runner`]. Everything routes through the production entry points
//! (`lower_scheduled`, `CompiledNativeProgram`, `CudaRuntime::run_native_program`).
#![allow(dead_code)]
use khan::{
    cuda::{Buffer, CollectiveKernels, CudaError, CudaOptions, CudaRuntime, Stream},
    gpu::{CompiledCubinArtifact, GpuType, NvidiaArchitecture},
    gpu_native_collective::{CompiledNativeProgram, NativeProgram},
    gpu_tile::{self as tile, RightLayout},
    gpu_tile_opt_nvptx::lower_scheduled,
    gpu_tile_plan::MatmulShape,
    gpu_tile_sched::{
        MmaInput, NumericMode, Request, Schedule, TargetCaps, mma_tolerance, round_input,
    },
    gpu_tile_tune::{Runner, SCHEDULE_REVISION, TuneKey},
};
use std::path::Path;
use std::time::{Duration, Instant};

pub const SM120: NvidiaArchitecture = NvidiaArchitecture::Sm120;
pub const NAMES: [&str; 3] = ["a", "b", "c"];

pub fn bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}
pub fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|w| f32::from_le_bytes(*w))
        .collect()
}
pub fn right_of(transposed: bool) -> RightLayout {
    if transposed {
        RightLayout::Transposed
    } else {
        RightLayout::Stored
    }
}
pub fn checked(shape: MatmulShape, relu: bool, transposed: bool) -> tile::CheckedTile {
    tile::verify(tile::matmul_program(
        shape,
        relu,
        right_of(transposed),
        NAMES,
    ))
    .unwrap()
}

pub struct Run {
    pub result: Result<Vec<f32>, CudaError>,
    pub valid_after: bool,
    pub cubins: Vec<String>,
}

pub struct Staged {
    compiled: CompiledNativeProgram,
    kernels: CollectiveKernels,
    pub a: Buffer,
    pub b: Buffer,
    pub c: Buffer,
}

pub struct Hw {
    pub runtime: CudaRuntime,
    pub stream: Stream,
    pub caps: TargetCaps,
    pub device: khan::cuda::DeviceIdentity,
    images: Vec<(String, CompiledCubinArtifact)>,
    pub compile_time: Duration,
}
impl Hw {
    /// Native AOT on the actual device; missing tools/device are hard failures.
    pub fn open() -> Self {
        assert_eq!(std::env::var("CUDA_DISABLE_PTX_JIT").as_deref(), Ok("1"));
        assert_ne!(std::env::var("CUDA_FORCE_PTX_JIT").as_deref(), Ok("1"));
        let mut runtime =
            unsafe { CudaRuntime::load("libcuda.so.1", CudaOptions::native_aot()) }.unwrap();
        assert_eq!(runtime.snapshot().compute_capability, (12, 0));
        let device = runtime.device_identity().unwrap();
        let stream = runtime.create_stream().unwrap();
        let caps = TargetCaps::for_architecture(SM120).with_device(
            device.multiprocessors,
            device.max_threads_per_block,
            device.max_shared_bytes_per_block,
        );
        Self {
            runtime,
            stream,
            caps,
            device,
            images: Vec::new(),
            compile_time: Duration::ZERO,
        }
    }
    /// The runtime bounds loaded modules (32 by default) and cannot unload one, so a sweep over
    /// hundreds of distinct kernels reopens the runtime before the budget is reached. Buffers
    /// and jobs never outlive one helper call, so nothing is lost by recycling.
    fn recycle_if_full(&mut self) {
        if self.runtime.snapshot().modules < 24 {
            return;
        }
        self.runtime.destroy_stream(self.stream).unwrap();
        self.runtime.dispose().unwrap();
        let mut runtime =
            unsafe { CudaRuntime::load("libcuda.so.1", CudaOptions::native_aot()) }.unwrap();
        self.stream = runtime.create_stream().unwrap();
        self.runtime = runtime;
    }
    pub fn compiled(&mut self, program: &NativeProgram) -> CompiledNativeProgram {
        let started = Instant::now();
        let images = program
            .kernels()
            .iter()
            .map(|kernel| {
                let key = format!("{}\0{}", program.source_sha256(), kernel.llvm_ir());
                if let Some((_, image)) = self.images.iter().find(|(text, _)| *text == key) {
                    return image.clone();
                }
                let image = kernel
                    .compile_ptx(Path::new("llc"))
                    .unwrap()
                    .compile_cubin(Path::new("ptxas"))
                    .unwrap();
                self.images.push((key, image.clone()));
                image
            })
            .collect();
        let compiled = program.bind_images(images).unwrap();
        self.compile_time += started.elapsed();
        compiled
    }
    pub fn lower(
        &self,
        shape: MatmulShape,
        relu: bool,
        transposed: bool,
        schedule: &Schedule,
    ) -> (tile::CheckedTile, NativeProgram) {
        let tile = checked(shape, relu, transposed);
        let program = lower_scheduled(&tile, schedule, SM120).unwrap();
        (tile, program)
    }
    /// One run over exact-size buffers (a masked access that strays lands outside the
    /// allocation, so memcheck catches it).
    pub fn dispatch(
        &mut self,
        program: &NativeProgram,
        a: &[f32],
        b: &[f32],
        initial: &[f32],
    ) -> Run {
        let compiled = self.compiled(program);
        self.recycle_if_full();
        let kernels = self.runtime.load_native_collective(&compiled).unwrap();
        let a_buffer = self.runtime.upload_f32_bit_patterns(&bytes(a)).unwrap();
        let b_buffer = self.runtime.upload_f32_bit_patterns(&bytes(b)).unwrap();
        let c_buffer = self.runtime.upload(GpuType::F32, &bytes(initial)).unwrap();
        let outcome = self.runtime.run_native_program(
            self.stream,
            &compiled,
            &kernels,
            &[a_buffer, b_buffer],
            c_buffer,
        );
        let snapshot = self.runtime.inspect(c_buffer).unwrap();
        assert!(!snapshot.writer && snapshot.readers == 0);
        let cubins = outcome
            .as_ref()
            .map(|report| report.cubin_sha256.clone())
            .unwrap_or_default();
        let result = outcome
            .and_then(|_| self.runtime.read(c_buffer))
            .map(|b| floats(&b));
        if a.iter().chain(b).all(|v| v.is_finite()) {
            assert_eq!(
                self.runtime.read(a_buffer).unwrap(),
                bytes(a),
                "A is read-only"
            );
            assert_eq!(
                self.runtime.read(b_buffer).unwrap(),
                bytes(b),
                "B is read-only"
            );
        }
        for buffer in [a_buffer, b_buffer, c_buffer] {
            self.runtime.free(buffer).unwrap();
        }
        Run {
            result,
            valid_after: snapshot.validity,
            cubins,
        }
    }
    /// Upload operands and load the kernels once so repeated invocations time only the
    /// production launch path (launch, completion wait and private fault-word readback).
    pub fn stage(
        &mut self,
        program: &NativeProgram,
        a: &[f32],
        b: &[f32],
        initial: &[f32],
    ) -> Staged {
        let compiled = self.compiled(program);
        self.recycle_if_full();
        let kernels = self.runtime.load_native_collective(&compiled).unwrap();
        Staged {
            kernels,
            a: self.runtime.upload_f32_bit_patterns(&bytes(a)).unwrap(),
            b: self.runtime.upload_f32_bit_patterns(&bytes(b)).unwrap(),
            c: self.runtime.upload(GpuType::F32, &bytes(initial)).unwrap(),
            compiled,
        }
    }
    pub fn invoke(&mut self, staged: &Staged) -> Result<(), CudaError> {
        self.runtime
            .run_native_program(
                self.stream,
                &staged.compiled,
                &staged.kernels,
                &[staged.a, staged.b],
                staged.c,
            )
            .map(|_| ())
    }
    pub fn read_output(&mut self, staged: &Staged) -> Vec<f32> {
        floats(&self.runtime.read(staged.c).unwrap())
    }
    pub fn unstage(&mut self, staged: Staged) {
        for buffer in [staged.a, staged.b, staged.c] {
            self.runtime.free(buffer).unwrap();
        }
    }
    /// Median wall time per invocation over `batches` batches of `iterations` back-to-back
    /// invocations of an already-staged program (each invocation synchronizes and reads the
    /// private fault word, like every production launch).
    pub fn time(
        &mut self,
        program: &NativeProgram,
        a: &[f32],
        b: &[f32],
        initial: &[f32],
        iterations: u32,
        batches: u32,
    ) -> Duration {
        let staged = self.stage(program, a, b, initial);
        let mut samples = Vec::new();
        for _ in 0..batches {
            let started = Instant::now();
            for _ in 0..iterations {
                self.invoke(&staged).unwrap();
            }
            samples.push(started.elapsed() / iterations);
        }
        self.unstage(staged);
        samples.sort();
        samples[samples.len() / 2]
    }
    pub fn close(mut self) {
        self.runtime.destroy_stream(self.stream).unwrap();
        self.runtime.dispose().unwrap();
        let state = self.runtime.snapshot();
        assert_eq!(state.allocated_bytes, 0);
        assert_eq!(
            (
                state.buffers,
                state.streams,
                state.pending_jobs,
                state.modules
            ),
            (0, 0, 0, 0)
        );
    }
}

// ------------------------------------------------------------------ mma oracle

/// Per-output `(p, sum|a'b'|)` over inputs rounded to the 16-bit type, in f64; `Err(index)` is the
/// first output whose dot product consumes an input that cannot be rounded to a finite value.
pub fn mma_reference(
    shape: MatmulShape,
    a: &[f32],
    b: &[f32],
    transposed: bool,
    input: MmaInput,
) -> Result<Vec<(f64, f64)>, u32> {
    let (batch, m, k, n) = (
        shape.batch as usize,
        shape.m as usize,
        shape.k as usize,
        shape.n as usize,
    );
    let mut out = vec![(0.0, 0.0); batch * m * n];
    for z in 0..batch {
        for i in 0..m {
            for j in 0..n {
                let (mut p, mut abs) = (0.0f64, 0.0f64);
                let mut fault = false;
                for q in 0..k {
                    let left = a[(z * m + i) * k + q];
                    let right = if transposed {
                        b[(z * n + j) * k + q]
                    } else {
                        b[(z * k + q) * n + j]
                    };
                    match (round_input(input, left), round_input(input, right)) {
                        (Some(l), Some(r)) => {
                            p += l * r;
                            abs += (l * r).abs();
                        }
                        _ => fault = true,
                    }
                }
                if fault {
                    return Err(((z * m + i) * n + j) as u32);
                }
                out[(z * m + i) * n + j] = (p, abs);
            }
        }
    }
    Ok(out)
}
/// First output (ascending) that consumes an input which fails to round to a finite 16-bit value.
pub fn first_mma_input_fault(
    shape: MatmulShape,
    a: &[f32],
    b: &[f32],
    transposed: bool,
    input: MmaInput,
) -> Option<u32> {
    let (batch, m, k, n) = (
        shape.batch as usize,
        shape.m as usize,
        shape.k as usize,
        shape.n as usize,
    );
    for z in 0..batch {
        for i in 0..m {
            for j in 0..n {
                for q in 0..k {
                    let left = a[(z * m + i) * k + q];
                    let right = if transposed {
                        b[(z * n + j) * k + q]
                    } else {
                        b[(z * k + q) * n + j]
                    };
                    if round_input(input, left).is_none() || round_input(input, right).is_none() {
                        return Some(((z * m + i) * n + j) as u32);
                    }
                }
            }
        }
    }
    None
}
/// Largest `|c - p| / bound` over the output (the contract holds when it is at most one) and
/// the largest `|c - p| / (2^-24 * sum|a'b'|)` (how many f32 unit roundoffs of the worst-case
/// scale the device error actually reached).
pub fn check_tolerance(got: &[f32], reference: &[(f64, f64)], k: u32, relu: bool) -> (f64, f64) {
    let mut worst_bound = 0.0f64;
    let mut worst_unit = 0.0f64;
    for (index, (&c, &(p, abs))) in got.iter().zip(reference).enumerate() {
        let (c, p) = (f64::from(c), if relu { p.max(0.0) } else { p });
        let c = if relu { c.max(0.0) } else { c };
        let error = (c - p).abs();
        let bound = mma_tolerance(k, abs);
        assert!(
            error <= bound,
            "output {index}: device {c} vs reference {p}, error {error} exceeds tolerance {bound}"
        );
        worst_bound = worst_bound.max(error / bound);
        if abs > 0.0 {
            worst_unit = worst_unit.max(error / (f64::powi(2.0, -24) * abs));
        }
    }
    (worst_bound, worst_unit)
}

// ------------------------------------------------------------------ tuner runner

pub fn tool_identity() -> String {
    let version = |tool: &str, flag: &str| {
        let out = std::process::Command::new(tool).arg(flag).output().unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .last()
            .unwrap_or("")
            .to_string()
    };
    let sha = |tool: &str| {
        let path = String::from_utf8(
            std::process::Command::new("which")
                .arg(tool)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        khan::digest::sha256_hex(&std::fs::read(path.trim()).unwrap())
    };
    format!(
        "khan-{}|llc:{}:{}|ptxas:{}:{}",
        env!("CARGO_PKG_VERSION"),
        version("llc", "--version").trim(),
        sha("llc"),
        version("ptxas", "--version").trim(),
        sha("ptxas")
    )
}
pub fn tune_key(hw: &Hw, tile: &tile::CheckedTile, request: Request, protocol: &str) -> TuneKey {
    TuneKey {
        schedule_revision: SCHEDULE_REVISION.into(),
        program_structure: tile.structure_identity().into(),
        request,
        compiler: tool_identity(),
        caps: hw.caps,
        device_name: hw.device.name.clone(),
        compute_capability: hw.device.compute_capability,
        driver_version: hw.device.driver_version,
        protocol: protocol.into(),
    }
}

/// Device-backed tuning runner: compile through llc/ptxas, validate against the independent
/// oracle (bit-exact for the exact mode, the tolerance contract for the mma modes), time
/// through the production launch path.
pub struct HwRunner<'a> {
    pub hw: &'a mut Hw,
    pub request: Request,
    pub a: Vec<f32>,
    pub b: Vec<f32>,
    pub expected: Vec<f32>,
    pub reference: Option<Vec<(f64, f64)>>,
    pub iterations: u32,
    pub batches: u32,
}
impl Runner for HwRunner<'_> {
    fn requested_bytes(&mut self, _schedule: &Schedule) -> u64 {
        4 * (self.a.len() + self.b.len() + self.expected.len()) as u64
    }
    fn compile(&mut self, schedule: &Schedule) -> Result<Duration, String> {
        let tile = checked(
            self.request.shape,
            self.request.relu,
            self.request.right_transposed,
        );
        let program = lower_scheduled(&tile, schedule, SM120).map_err(|e| e.message)?;
        let started = Instant::now();
        let _ = self.hw.compiled(&program);
        Ok(started.elapsed().max(Duration::from_micros(1)))
    }
    fn validate(&mut self, schedule: &Schedule) -> Result<(), String> {
        let (_, program) = self.hw.lower(
            self.request.shape,
            self.request.relu,
            self.request.right_transposed,
            schedule,
        );
        let initial = vec![1.5f32; self.expected.len()];
        let (a, b) = (self.a.clone(), self.b.clone());
        let got = self
            .hw
            .dispatch(&program, &a, &b, &initial)
            .result
            .map_err(|e| e.to_string())?;
        match (self.request.mode, &self.reference) {
            (NumericMode::ExactF32, _) => {
                if got
                    .iter()
                    .map(|v| v.to_bits())
                    .eq(self.expected.iter().map(|v| v.to_bits()))
                {
                    Ok(())
                } else {
                    Err("result is not bit-identical to the independent oracle".into())
                }
            }
            (_, Some(reference)) => {
                let k = self.request.shape.k;
                let mut worst = 0.0f64;
                for (&c, &(p, abs)) in got.iter().zip(reference) {
                    let (c, p) = (f64::from(c), if self.request.relu { p.max(0.0) } else { p });
                    let c = if self.request.relu { c.max(0.0) } else { c };
                    worst = worst.max((c - p).abs() / mma_tolerance(k, abs));
                }
                if worst <= 1.0 {
                    Ok(())
                } else {
                    Err(format!("tolerance exceeded: {worst}"))
                }
            }
            _ => Err("mma validation needs a reference".into()),
        }
    }
    fn time(&mut self, schedule: &Schedule) -> Result<Duration, String> {
        let (_, program) = self.hw.lower(
            self.request.shape,
            self.request.relu,
            self.request.right_transposed,
            schedule,
        );
        let initial = vec![1.5f32; self.expected.len()];
        let (a, b) = (self.a.clone(), self.b.clone());
        Ok(self
            .hw
            .time(&program, &a, &b, &initial, self.iterations, self.batches))
    }
}
