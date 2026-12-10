//! One timed process of the preregistered scheduled-matmul benchmark (`tools/gpu_sched_bench.py`).
//!
//! A process is one repetition of one arm: it lowers one schedule through the production entry
//! points, compiles with the pinned `llc` and `ptxas`, loads the native cubins on the actual
//! device (native AOT, no PTX JIT), runs `warmup` untimed invocations, then times one region of
//! `iterations` back-to-back production launches (each launches every pass, waits for completion
//! and reads the private fault word), reads the output once and prints one JSON line. Compilation,
//! upload, load and the output readback are outside the timed region.
//!
//! ```sh
//! CUDA_DISABLE_PTX_JIT=1 gpu_sched_bench <schedule-id|heuristic> <batch> <m> <k> <n> <a.bin> <b.bin> \
//!     <warmup> <iterations> [double] [delay-ns=<n>]
//! gpu_sched_bench decide <batch> <m> <k> <n>
//! ```
//!
//! `double` runs every invocation twice (the 2x-slowdown canary); `delay-ns` busy-waits after
//! every invocation inside the region (the 3% sensitivity canary) and reports the delay actually
//! spent. Inputs are raw little-endian f32 files written by the harness.
use khan::{
    cuda::{CudaOptions, CudaRuntime},
    digest::sha256_hex,
    gpu::{GpuType, NvidiaArchitecture},
    gpu_tile::{self as tile, RightLayout},
    gpu_tile_opt_nvptx::lower_scheduled,
    gpu_tile_plan::MatmulShape,
    gpu_tile_sched::{NumericMode, Request, Schedule, TargetCaps, select},
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

const SM120: NvidiaArchitecture = NvidiaArchitecture::Sm120;

fn number(text: &str) -> u32 {
    text.parse()
        .unwrap_or_else(|_| panic!("number expected: {text}"))
}
fn shape(args: &[String]) -> MatmulShape {
    let batch = number(&args[0]);
    let (m, k, n) = (number(&args[1]), number(&args[2]), number(&args[3]));
    let mut shape = MatmulShape::rank2(m, k, n);
    if batch != 1 {
        shape.rank = 3;
        shape.batch = batch;
    }
    shape
}
fn json_string(text: &str) -> String {
    format!("{text:?}")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    assert_eq!(
        std::env::var("CUDA_DISABLE_PTX_JIT").as_deref(),
        Ok("1"),
        "native AOT only"
    );
    if args[0] == "decide" {
        // Deterministic, hardware-free choice for the device's capabilities.
        let mut runtime =
            unsafe { CudaRuntime::load("libcuda.so.1", CudaOptions::native_aot()) }.unwrap();
        let identity = runtime.device_identity().unwrap();
        let caps = TargetCaps::for_architecture(SM120).with_device(
            identity.multiprocessors,
            identity.max_threads_per_block,
            identity.max_shared_bytes_per_block,
        );
        let request = Request {
            shape: shape(&args[1..]),
            relu: false,
            right_transposed: false,
            mode: NumericMode::ExactF32,
        };
        let decision = select(&request, &caps).unwrap();
        println!(
            "{{\"schedule\":{},\"record\":{}}}",
            json_string(&decision.schedule.id()),
            json_string(&decision.record())
        );
        runtime.dispose().unwrap();
        return;
    }
    let shape = shape(&args[1..5]);
    let a_bytes = std::fs::read(&args[5]).unwrap();
    let b_bytes = std::fs::read(&args[6]).unwrap();
    let (warmup, iterations) = (number(&args[7]), number(&args[8]));
    let double = args[9..].iter().any(|a| a == "double");
    let delay_ns: u64 = args[9..]
        .iter()
        .find_map(|a| a.strip_prefix("delay-ns="))
        .map_or(0, |v| v.parse().unwrap());
    assert!(iterations > 0);

    let mut runtime =
        unsafe { CudaRuntime::load("libcuda.so.1", CudaOptions::native_aot()) }.unwrap();
    assert_eq!(runtime.snapshot().compute_capability, (12, 0));
    let identity = runtime.device_identity().unwrap();
    let caps = TargetCaps::for_architecture(SM120).with_device(
        identity.multiprocessors,
        identity.max_threads_per_block,
        identity.max_shared_bytes_per_block,
    );
    let request = Request {
        shape,
        relu: false,
        right_transposed: false,
        mode: NumericMode::ExactF32,
    };
    let (schedule, decision) = if args[0] == "heuristic" {
        let decision = select(&request, &caps).unwrap();
        (decision.schedule, Some(decision.record()))
    } else {
        (Schedule::parse(&args[0]).expect("schedule id"), None)
    };
    let checked = tile::verify(tile::matmul_program(
        shape,
        false,
        RightLayout::Stored,
        ["a", "b", "c"],
    ))
    .unwrap();
    let program = lower_scheduled(&checked, &schedule, SM120).unwrap();
    let compile_started = Instant::now();
    let compiled = program
        .compile(Path::new("llc"), Path::new("ptxas"))
        .unwrap();
    let compile_ns = compile_started.elapsed().as_nanos() as u64;

    let kernels = runtime.load_native_collective(&compiled).unwrap();
    let stream = runtime.create_stream().unwrap();
    let a = runtime.upload_f32_bit_patterns(&a_bytes).unwrap();
    let b = runtime.upload_f32_bit_patterns(&b_bytes).unwrap();
    let [_, _, c_elements] = shape.elements().unwrap();
    let c = runtime
        .upload(GpuType::F32, &vec![0u8; c_elements as usize * 4])
        .unwrap();
    let invoke = |runtime: &mut CudaRuntime| {
        runtime
            .run_native_program(stream, &compiled, &kernels, &[a, b], c)
            .unwrap();
    };
    for _ in 0..warmup {
        invoke(&mut runtime);
    }
    let mut delay_spent = 0u64;
    let started = Instant::now();
    for _ in 0..iterations {
        invoke(&mut runtime);
        if double {
            invoke(&mut runtime);
        }
        if delay_ns > 0 {
            let spin = Instant::now();
            while spin.elapsed() < Duration::from_nanos(delay_ns) {
                std::hint::spin_loop();
            }
            delay_spent += spin.elapsed().as_nanos() as u64;
        }
    }
    let elapsed_ns = started.elapsed().as_nanos() as u64;
    let output = runtime.read(c).unwrap();
    let cubins = compiled
        .images()
        .iter()
        .map(|image| json_string(image.cubin_sha256()))
        .collect::<Vec<_>>()
        .join(",");
    for buffer in [a, b, c] {
        runtime.free(buffer).unwrap();
    }
    runtime.destroy_stream(stream).unwrap();
    runtime.dispose().unwrap();
    println!(
        "{{\"schedule\":{},\"decision\":{},\"iterations\":{iterations},\"warmup\":{warmup},\"double\":{double},\"delayNs\":{delay_ns},\"delaySpentNs\":{delay_spent},\"elapsedNs\":{elapsed_ns},\"compileNs\":{compile_ns},\"outputSha256\":{},\"cubinSha256\":[{cubins}],\"device\":{}}}",
        json_string(&schedule.id()),
        decision.map_or("null".to_string(), |d| json_string(&d)),
        json_string(&sha256_hex(&output)),
        json_string(&identity.name)
    );
}
