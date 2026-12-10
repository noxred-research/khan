//! P004-T04: asynchronous native collective/tile jobs on an sm_120 NVIDIA GPU under the
//! elementwise lease contract. A submitted multi-pass job owns its private scratch and fault
//! word and leases its inputs (read) and output (exclusive, invalid) until it is collected; a
//! forgotten job keeps all of that; overlapping streams need the first job collected before the
//! second may touch its output; a faulted or canceled output never becomes valid. Retained
//! resources are asserted as exact counts, not just success.
//!
//! ```sh
//! CUDA_DISABLE_PTX_JIT=1 cargo test -p khan --test gpu_native_async -- --ignored --nocapture
//! ```
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use khan::{
    cuda::{CudaOptions, CudaRuntime, ErrorKind, Stream},
    gpu::{GpuType, LaunchLimits, NvidiaArchitecture},
    gpu_collective_dag as dag, gpu_collective_source as source, gpu_native_collective as native,
    gpu_transpose as transpose,
};
use std::path::Path;

const SCAN: &str = include_str!("fixtures/collective-scan.kh");
const TRANSPOSE: &str = include_str!("fixtures/transpose-f32.kh");
const SM120: NvidiaArchitecture = NvidiaArchitecture::Sm120;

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
fn data(length: u32, seed: u32) -> Vec<u32> {
    (0..length)
        .map(|i| i.wrapping_mul(2_654_435_761).wrapping_add(seed))
        .collect()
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
fn limits() -> source::Limits {
    let mut limits = source::Limits::default();
    limits.host.max_work = 1_000_000_000;
    limits
}
fn launch() -> LaunchLimits {
    LaunchLimits {
        max_total_bytes: 134_217_728,
        ..LaunchLimits::default()
    }
}
fn scan_program(length: u32) -> native::NativeProgram {
    let checked = source::compile(SCAN, length, &limits()).unwrap();
    native::from_collective(&checked, SM120, &launch(), &dag::Limits::default()).unwrap()
}
fn compiled(program: &native::NativeProgram) -> native::CompiledNativeProgram {
    program
        .compile(Path::new("llc"), Path::new("ptxas"))
        .unwrap()
}
fn open() -> (CudaRuntime, Stream) {
    assert_eq!(std::env::var("CUDA_DISABLE_PTX_JIT").as_deref(), Ok("1"));
    let mut runtime =
        unsafe { CudaRuntime::load("libcuda.so.1", CudaOptions::native_aot()) }.unwrap();
    assert_eq!(runtime.snapshot().compute_capability, (12, 0));
    let stream = runtime.create_stream().unwrap();
    (runtime, stream)
}

#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_multipass_native_jobs_hold_exact_leases_scratch_and_streams_until_collected() {
    let (mut runtime, s1) = open();
    let s2 = runtime.create_stream().unwrap();
    let length = 300_007u32;
    let program = scan_program(length);
    let passes = program.passes().len();
    assert!(passes >= 4, "a genuinely multi-pass plan: {passes}");
    // Private scratch resources plus the fault word.
    let private = program.resources().len() - 2 + 1;
    let private_bytes: usize = program.resources()[2..]
        .iter()
        .map(|r| r.elements as usize * 4)
        .sum::<usize>()
        + 4;
    let compiled = compiled(&program);
    let kernels = runtime.load_native_collective(&compiled).unwrap();
    let modules = runtime.snapshot().modules;

    let x = data(length, 7);
    let a = runtime.upload(GpuType::U32, &bytes(&x)).unwrap();
    let c1 = runtime
        .upload(GpuType::U32, &bytes(&vec![0; length as usize]))
        .unwrap();
    let c2 = runtime
        .upload(GpuType::U32, &bytes(&vec![0; length as usize]))
        .unwrap();
    let base = runtime.snapshot();
    assert_eq!((base.buffers, base.streams, base.pending_jobs), (3, 2, 0));

    let job1 = runtime
        .submit_native_program(s1, &compiled, &kernels, &[a], c1)
        .unwrap();
    let held = runtime.snapshot();
    assert_eq!(held.pending_jobs, 1);
    assert_eq!(
        held.buffers,
        base.buffers + private,
        "scratch and fault word are owned by the job"
    );
    assert_eq!(held.allocated_bytes, base.allocated_bytes + private_bytes);
    assert_eq!(held.modules, modules);
    // The output is exclusively leased and invalid; the input is read-leased; the stream is held.
    let out = runtime.inspect(c1).unwrap();
    assert!(out.writer && !out.validity, "{out:?}");
    assert_eq!(runtime.inspect(a).unwrap().readers, 1);
    assert_eq!(runtime.free(c1).unwrap_err().kind, ErrorKind::Lease);
    assert_eq!(runtime.free(a).unwrap_err().kind, ErrorKind::Lease);
    assert_eq!(runtime.read(c1).unwrap_err().kind, ErrorKind::Lease);
    assert_eq!(
        runtime.destroy_stream(s1).unwrap_err().kind,
        ErrorKind::Lease
    );
    // Overlapping streams: the same output on another stream is refused until job1 is
    // collected (an explicit dependency); a distinct output sharing the read-only input is fine.
    let again = runtime.submit_native_program(s2, &compiled, &kernels, &[a], c1);
    assert_eq!(again.unwrap_err().kind, ErrorKind::Lease);
    let as_input = runtime.submit_native_program(s2, &compiled, &kernels, &[c1], c2);
    assert_eq!(
        as_input.unwrap_err().kind,
        ErrorKind::Lease,
        "an in-flight output cannot be read"
    );
    assert_eq!(
        runtime.snapshot().buffers,
        held.buffers,
        "refusals allocate nothing"
    );
    let job2 = runtime
        .submit_native_program(s2, &compiled, &kernels, &[a], c2)
        .unwrap();
    assert_eq!(runtime.inspect(a).unwrap().readers, 2);
    assert_eq!(runtime.snapshot().pending_jobs, 2);
    assert_eq!(runtime.snapshot().buffers, base.buffers + 2 * private);

    // Collect job1 by polling to completion; its resources are released exactly.
    let report = loop {
        if let Some(done) = runtime.poll(job1).unwrap() {
            break done;
        }
    };
    assert_eq!(report.collective.as_ref().unwrap().passes, passes);
    assert!(report.outputs.is_empty() && report.cubin_sha256.is_none());
    let after1 = runtime.snapshot();
    assert_eq!(
        (after1.pending_jobs, after1.buffers),
        (1, base.buffers + private)
    );
    assert_eq!(runtime.inspect(a).unwrap().readers, 1);
    let want = exclusive(&x);
    assert_eq!(words(&runtime.read(c1).unwrap()), want);
    // Collected job is stale.
    assert_eq!(runtime.poll(job1).unwrap_err().kind, ErrorKind::Invalid);
    // Chain: job1's output is now a valid input for a new job (dependency satisfied).
    let c3 = runtime
        .upload(GpuType::U32, &bytes(&vec![0; length as usize]))
        .unwrap();
    runtime.wait(job2).unwrap();
    assert_eq!(words(&runtime.read(c2).unwrap()), want);
    let job3 = runtime
        .submit_native_program(s1, &compiled, &kernels, &[c1], c3)
        .unwrap();
    runtime.wait(job3).unwrap();
    assert_eq!(words(&runtime.read(c3).unwrap()), exclusive(&want));
    let done = runtime.snapshot();
    assert_eq!(
        (done.buffers, done.pending_jobs, done.allocated_bytes),
        (4, 0, base.allocated_bytes + 4 * length as usize)
    );
    for buffer in [a, c1, c2, c3] {
        runtime.free(buffer).unwrap();
    }

    // Forgotten job: nothing is collected; everything stays retained until teardown, and the
    // runtime disposes cleanly.
    let a = runtime.upload(GpuType::U32, &bytes(&x)).unwrap();
    let c = runtime
        .upload(GpuType::U32, &bytes(&vec![0; length as usize]))
        .unwrap();
    let before = runtime.snapshot();
    let forgotten = runtime
        .submit_native_program(s1, &compiled, &kernels, &[a], c)
        .unwrap();
    let _ = forgotten;
    let retained = runtime.snapshot();
    assert_eq!(retained.pending_jobs, 1);
    assert_eq!(retained.buffers, before.buffers + private);
    assert_eq!(runtime.free(c).unwrap_err().kind, ErrorKind::Lease);
    assert_eq!(
        runtime.destroy_stream(s1).unwrap_err().kind,
        ErrorKind::Lease
    );
    runtime.dispose().unwrap();
    // Teardown frees every device allocation itself (compute-sanitizer --leak-check full agrees);
    // it does not leave the retained jobs' buffers to context destruction.
    let (allocations, frees) = runtime.device_ledger();
    assert!(
        allocations > 0 && allocations == frees,
        "{allocations} allocations, {frees} frees"
    );
    let end = runtime.snapshot();
    assert_eq!(
        (
            end.buffers,
            end.streams,
            end.pending_jobs,
            end.modules,
            end.allocated_bytes
        ),
        (0, 0, 0, 0, 0)
    );
}

#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_canceled_and_faulted_native_jobs_never_validate_their_output_and_release_everything() {
    let (mut runtime, stream) = open();
    // Cancellation is collected after proven completion: output invalid, resources released.
    let length = 4099u32;
    let program = scan_program(length);
    let compiled = compiled(&program);
    let kernels = runtime.load_native_collective(&compiled).unwrap();
    let x = data(length, 3);
    let a = runtime.upload(GpuType::U32, &bytes(&x)).unwrap();
    let c = runtime
        .upload(GpuType::U32, &bytes(&vec![0; length as usize]))
        .unwrap();
    let base = runtime.snapshot();
    let job = runtime
        .submit_native_program(stream, &compiled, &kernels, &[a], c)
        .unwrap();
    runtime.cancel(job).unwrap();
    let failure = runtime.wait(job).unwrap_err();
    assert_eq!(failure.kind, ErrorKind::Canceled);
    let after = runtime.snapshot();
    assert_eq!(
        (after.buffers, after.pending_jobs, after.allocated_bytes),
        (base.buffers, 0, base.allocated_bytes)
    );
    assert!(!runtime.inspect(c).unwrap().validity);
    assert_eq!(runtime.read(c).unwrap_err().kind, ErrorKind::Invalid);
    assert_eq!(runtime.inspect(a).unwrap().readers, 0);
    // An invalid output cannot be an input; reinitialization makes the buffer usable again.
    let d = runtime
        .upload(GpuType::U32, &bytes(&vec![0; length as usize]))
        .unwrap();
    assert_eq!(
        runtime
            .submit_native_program(stream, &compiled, &kernels, &[c], d)
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );
    // Faulted transpose: a NaN source element is reported at its source index; the output
    // stays invalid and every private allocation is released.
    let checked = transpose::compile(
        TRANSPOSE,
        5,
        7,
        &transpose::SourceLimits {
            host: limits().host,
            ..Default::default()
        },
    )
    .unwrap();
    let t =
        native::from_transpose(&checked, SM120, &launch(), &transpose::Limits::default()).unwrap();
    let tc = compiled_t(&t);
    let tk = runtime.load_native_collective(&tc).unwrap();
    let mut values: Vec<f32> = (0..35).map(|i| i as f32).collect();
    values[17] = f32::NAN;
    let src = runtime
        .upload_f32_bit_patterns(
            &values
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<u8>>(),
        )
        .unwrap();
    let dst = runtime.upload(GpuType::F32, &[0u8; 35 * 4]).unwrap();
    let base = runtime.snapshot();
    let job = runtime
        .submit_native_program(stream, &tc, &tk, &[src], dst)
        .unwrap();
    let failure = runtime.wait(job).unwrap_err();
    assert_eq!(failure.kind, ErrorKind::Numeric, "{failure}");
    assert!(failure.detail.contains("logical index 17;"), "{failure}");
    let after = runtime.snapshot();
    assert_eq!(
        (after.buffers, after.pending_jobs, after.allocated_bytes),
        (base.buffers, 0, base.allocated_bytes)
    );
    assert!(!runtime.inspect(dst).unwrap().validity);
    // Sync wrapper agrees (same path): second fault run through run_native_program.
    let again = runtime.run_native_program(stream, &tc, &tk, &[src], dst);
    assert_eq!(
        again.unwrap_err().kind,
        ErrorKind::Invalid,
        "an invalid output is not a valid binding"
    );
    runtime.dispose().unwrap();
    // Teardown frees every device allocation itself (compute-sanitizer --leak-check full agrees);
    // it does not leave the retained jobs' buffers to context destruction.
    let (allocations, frees) = runtime.device_ledger();
    assert!(
        allocations > 0 && allocations == frees,
        "{allocations} allocations, {frees} frees"
    );
}
fn compiled_t(program: &native::NativeProgram) -> native::CompiledNativeProgram {
    compiled(program)
}
