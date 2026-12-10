//! Actual HIP dynamic-loader FFI tests. C fixtures are E-model only, never AMD execution.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use khan::hip::{ErrorKind, HipOptions, HipRuntime};
use std::{
    ffi::{CString, c_char, c_void},
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

const DRIVER: &str = include_str!("fixtures/hip_driver.c");
static NEXT: AtomicU64 = AtomicU64::new(0);
#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(path: *const c_char, flags: i32) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlclose(library: *mut c_void) -> i32;
}
struct Fixture {
    directory: PathBuf,
    path: PathBuf,
    library: *mut c_void,
    set: unsafe extern "C" fn(i32, i32),
    get: unsafe extern "C" fn(i32) -> i32,
    launch: Option<unsafe extern "C" fn(i32, i32) -> i32>,
}
impl Fixture {
    fn new() -> Self {
        Self::new_with_driver(DRIVER)
    }
    fn new_with_driver(driver: &str) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "khan-hip-protocol-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&directory).unwrap();
        let source = directory.join("driver.c");
        let path = directory.join("driver.so");
        std::fs::write(&source, driver).unwrap();
        let result = Command::new("clang")
            .args(["-shared", "-fPIC", "-std=c11", "-Wall", "-Werror"])
            .arg(source)
            .arg("-o")
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let cpath = CString::new(path.to_str().unwrap()).unwrap();
        let library = unsafe { dlopen(cpath.as_ptr(), 2) };
        assert!(!library.is_null());
        let set = unsafe {
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(i32, i32)>(dlsym(
                library,
                c"fixture_set".as_ptr(),
            ))
        };
        let get = unsafe {
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(i32) -> i32>(dlsym(
                library,
                c"fixture_get".as_ptr(),
            ))
        };
        let launch = unsafe {
            std::mem::transmute::<*mut c_void, Option<unsafe extern "C" fn(i32, i32) -> i32>>(
                dlsym(library, c"fixture_launch".as_ptr()),
            )
        };
        Self {
            directory,
            path,
            library,
            set,
            get,
            launch,
        }
    }
    fn configure(&self, index: i32, value: i32) {
        unsafe {
            (self.set)(index, value);
        }
    }
    fn calls(&self, index: i32) -> i32 {
        unsafe { (self.get)(index) }
    }
    /// Field `field` (grid x, y, z, block x, bindings, scalars) of launch `ordinal`.
    fn launch(&self, ordinal: i32, field: i32) -> i32 {
        unsafe { self.launch.expect("fixture driver has no launch log")(ordinal, field) }
    }
    fn runtime(&self) -> HipRuntime {
        unsafe {
            HipRuntime::load(
                self.path.to_str().unwrap(),
                HipOptions::experimental_code_object(),
            )
        }
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        unsafe {
            dlclose(self.library);
        }
        std::fs::remove_dir_all(&self.directory).unwrap();
    }
}

#[test]
fn pathname_replacement_cannot_publish_new_disk_bytes_as_old_loaded_runtime_identity() {
    let fixture = Fixture::new();
    let original_bytes = std::fs::read(&fixture.path).unwrap();
    let original_hash = khan::digest::sha256_hex(&original_bytes);
    let mut original_runtime = fixture.runtime();
    let original_identity = original_runtime.snapshot().library;
    assert_eq!(original_identity.sha256, original_hash);

    // Build a different trusted fixture and atomically replace the pathname while A stays loaded.
    let replacement_source = fixture.directory.join("replacement.c");
    let replacement = fixture.directory.join("replacement.so");
    let mut source = DRIVER.to_owned();
    source.push_str("\nint replacement_build_identity(void){return 42;}\n");
    std::fs::write(&replacement_source, source).unwrap();
    let result = Command::new("clang")
        .args(["-shared", "-fPIC", "-std=c11", "-Wall", "-Werror"])
        .arg(&replacement_source)
        .arg("-o")
        .arg(&replacement)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let replacement_hash = khan::digest::sha256_hex(&std::fs::read(&replacement).unwrap());
    assert_ne!(replacement_hash, original_hash);
    std::fs::rename(&replacement, &fixture.path).unwrap();

    // glibc reuses A for this already-loaded spelling; inode verification must reject B's hash.
    let init_calls = fixture.calls(0);
    let rejected = unsafe {
        HipRuntime::load(
            fixture.path.to_str().unwrap(),
            HipOptions::experimental_code_object(),
        )
    }
    .err()
    .expect("loaded A must not be attributed to replacement B");
    assert_eq!(rejected.kind, ErrorKind::Invalid);
    assert_eq!(rejected.operation, "library-identity");
    assert_eq!(rejected.driver_code, None);
    assert_eq!(fixture.calls(0), init_calls);
    assert_eq!(original_runtime.snapshot().library, original_identity);
    let buffer = original_runtime
        .upload(khan::gpu::GpuType::U32, &7u32.to_le_bytes())
        .unwrap();
    assert_eq!(original_runtime.read(buffer).unwrap(), 7u32.to_le_bytes());
    original_runtime.free(buffer).unwrap();
    original_runtime.dispose().unwrap();
}

#[test]
fn library_identity_requires_one_explicit_filesystem_input_not_soname_selection() {
    let rejected =
        unsafe { HipRuntime::load("libamdhip64.so.7", HipOptions::experimental_code_object()) }
            .err()
            .unwrap();
    assert_eq!(rejected.kind, ErrorKind::Invalid);
    assert_eq!(rejected.operation, "library-identity");
    assert_eq!(rejected.driver_code, None);
}

fn artifact_for(
    source: &str,
    architecture: khan::amdgpu::AmdArchitecture,
    workgroup_size: u32,
) -> khan::amdgpu::AmdArtifact {
    let checked = khan::gpu::compile(
        source,
        &Default::default(),
        &khan::gpu::Schedule { workgroup_size },
    )
    .unwrap();
    khan::amdgpu::emit(&checked, &khan::amdgpu::AmdOptions { architecture }).unwrap()
}
fn compiled_for(
    source: &str,
    architecture: khan::amdgpu::AmdArchitecture,
) -> khan::amdgpu::CompiledAmdArtifact {
    artifact_for(source, architecture, 64)
        .compile_code_object(std::path::Path::new("llc"), std::path::Path::new("ld.lld"))
        .unwrap()
}
fn compiled(source: &str) -> khan::amdgpu::CompiledAmdArtifact {
    compiled_for(source, khan::amdgpu::AmdArchitecture::Gfx1030)
}
const INCREMENT: &str = "kernel increment(inout y Buffer<u32>){y gpu.index y gpu.index gpu.load 1u32 gpu.add.wrap gpu.store}";
#[test]
fn aot_package_selects_exact_device_image_and_reuses_single_artifact_cache() {
    use khan::{
        amdgpu::{AmdArchitecture, AmdCodeObjectPackage},
        gpu::GpuType,
        hip::RuntimeState,
    };
    // Real LLVM/LLD images, modeled native ABI execution; not physical AMD evidence.
    let package = AmdCodeObjectPackage::new(vec![
        compiled_for(INCREMENT, AmdArchitecture::Gfx1100),
        compiled_for(INCREMENT, AmdArchitecture::Gfx900),
        compiled_for(INCREMENT, AmdArchitecture::Gfx1030),
    ])
    .unwrap();
    let expected = package.images()[0].artifact();
    let driver = DRIVER
        .replace("\"gfx1030\"", "\"gfx1030:xnack-:sramecc+\"")
        .replace("\"gfx900:xnack-\"", "\"gfx900:xnack-:sramecc-\"")
        .replace("\"gfx1100\"", "\"gfx1100:sramecc+:xnack-\"");
    for (target, architecture) in [
        (0, AmdArchitecture::Gfx1030),
        (2, AmdArchitecture::Gfx900),
        (3, AmdArchitecture::Gfx1100),
    ] {
        let fixture = Fixture::new_with_driver(&driver);
        fixture.configure(28, target);
        let mut runtime = fixture.runtime();
        let member = package.select(architecture, expected).unwrap();
        assert_eq!(
            runtime.snapshot().device_target.split(':').next(),
            Some(architecture.name())
        );
        let kernel = runtime.load_package(&package, expected).unwrap();
        assert_eq!(runtime.load_package(&package, expected).unwrap(), kernel);
        assert_eq!(runtime.load_kernel(member).unwrap(), kernel);
        assert_eq!(fixture.calls(3), 1);
        assert_eq!(runtime.snapshot().modules, 1);
        let stream = runtime.create_stream().unwrap();
        let data = runtime.upload(GpuType::U32, &7u32.to_le_bytes()).unwrap();
        let job = runtime
            .submit(kernel, stream, &[data], &[], 1, None)
            .unwrap();
        let output = runtime.wait(job).unwrap();
        assert_eq!(output.outputs[0].bytes, 8u32.to_le_bytes());
        assert_eq!(output.code_object_sha256, member.code_object_sha256());
        assert_eq!(output.artifact_certificate, member.certificate());
        runtime.free(data).unwrap();
        runtime.destroy_stream(stream).unwrap();
        runtime.unload_kernel(kernel).unwrap();
        assert_eq!(fixture.calls(4), 1);
        runtime.dispose().unwrap();
        let snapshot = runtime.snapshot();
        assert_eq!(snapshot.state, RuntimeState::Disposed);
        assert_eq!(
            (
                snapshot.buffers,
                snapshot.streams,
                snapshot.modules,
                snapshot.pending_jobs
            ),
            (0, 0, 0, 0)
        );
        assert_eq!(fixture.calls(30), 7);
        assert_eq!(
            runtime.load_package(&package, expected).unwrap_err().kind,
            ErrorKind::Quarantined
        );
        assert_eq!(fixture.calls(3), 1);
    }
}

#[test]
fn aot_package_rejects_missing_target_or_expected_contract_before_native_module_load() {
    use khan::amdgpu::{AmdArchitecture, AmdCodeObjectPackage};
    // This fixture proves ABI call boundaries, never hardware qualification.
    let package =
        AmdCodeObjectPackage::new(vec![compiled_for(INCREMENT, AmdArchitecture::Gfx1100)]).unwrap();
    let expected = package.images()[0].artifact();
    let fixture = Fixture::new();
    let mut runtime = fixture.runtime();
    let error = runtime.load_package(&package, expected).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert_eq!(error.driver_code, None);
    assert_eq!(fixture.calls(3), 0);
    assert_eq!(runtime.snapshot().modules, 0);
    runtime.dispose().unwrap();

    fixture.configure(28, 3);
    let mut runtime = fixture.runtime();
    for mismatch in [
        artifact_for(INCREMENT, AmdArchitecture::Gfx1030, 128),
        artifact_for(
            &INCREMENT.replace("1u32", "2u32"),
            AmdArchitecture::Gfx1030,
            64,
        ),
    ] {
        let error = runtime.load_package(&package, &mismatch).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Invalid);
        assert_eq!(error.driver_code, None);
        assert_eq!(fixture.calls(3), 0);
        assert_eq!(runtime.snapshot().modules, 0);
    }
    let kernel = runtime.load_package(&package, expected).unwrap();
    assert_eq!(fixture.calls(3), 1);
    runtime.unload_kernel(kernel).unwrap();
    runtime.dispose().unwrap();
    assert_eq!(fixture.calls(4), 1);
    assert_eq!(fixture.calls(30), 7);
}

#[test]
fn aot_package_device_features_do_not_bypass_existing_fail_closed_target_checks() {
    // Sealed package images do not license unsupported or repeated device features.
    // These are modeled HIP targets, not observations from physical AMD hardware.
    for driver in [
        DRIVER.to_owned(),
        DRIVER.replace("\"gfx1030:xnack-:xnack+\"", "\"gfx1030:xnack-:unknown+\""),
        DRIVER.replace("\"gfx1030:xnack-:xnack+\"", "\"gfx1030:sramecc+:sramecc+\""),
    ] {
        let fixture = Fixture::new_with_driver(&driver);
        for target in [1, 4] {
            fixture.configure(28, target);
            let error = unsafe {
                HipRuntime::load(
                    fixture.path.to_str().unwrap(),
                    HipOptions::experimental_code_object(),
                )
            }
            .err()
            .unwrap();
            assert_eq!(error.kind, ErrorKind::Unsupported);
            assert_eq!(error.driver_code, None);
            assert_eq!(fixture.calls(3), 0);
        }
    }
}

#[test]
fn missing_driver_is_explicit_and_never_becomes_cpu_execution() {
    let error = unsafe {
        HipRuntime::load(
            "/nonexistent/khan-hip-driver.so",
            HipOptions::experimental_code_object(),
        )
    }
    .err()
    .expect("missing driver must fail");
    assert_eq!(error.kind, ErrorKind::Unavailable);
    assert_eq!(error.driver_code, None);
}

#[test]
fn typed_owned_allocations_transfers_and_physical_aliases_use_real_ffi() {
    use khan::gpu::GpuType;
    let fixture = Fixture::new();
    let mut runtime = fixture.runtime();
    let buffer = runtime
        .upload(
            GpuType::U32,
            &[7u32.to_le_bytes(), 9u32.to_le_bytes()].concat(),
        )
        .unwrap();
    assert_eq!(
        runtime.read(buffer).unwrap(),
        [7u32.to_le_bytes(), 9u32.to_le_bytes()].concat()
    );
    fixture.configure(5, 1);
    let error = runtime
        .upload(GpuType::U32, &1u32.to_le_bytes())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Invalid);
    assert_eq!(fixture.calls(6), 0);
    fixture.configure(5, 2);
    assert_eq!(
        runtime
            .upload(GpuType::U32, &1u32.to_le_bytes())
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );
    assert_eq!(fixture.calls(6), 0);
    fixture.configure(5, 0);
    assert_eq!(
        runtime.read(buffer).unwrap(),
        [7u32.to_le_bytes(), 9u32.to_le_bytes()].concat()
    );
    runtime.free(buffer).unwrap();
    assert_eq!(fixture.calls(6), 1);
    assert!(runtime.read(buffer).is_err());
    assert_eq!(
        runtime
            .upload(GpuType::F32, &f32::NAN.to_le_bytes())
            .unwrap_err()
            .kind,
        ErrorKind::Numeric
    );
    assert_eq!(
        runtime
            .upload(GpuType::Bool, &0u32.to_le_bytes())
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );
    let zero = runtime.upload(GpuType::I32, &[]).unwrap();
    assert!(runtime.read(zero).unwrap().is_empty());
    runtime.free(zero).unwrap();
    assert_eq!(runtime.snapshot().allocated_bytes, 0);
    runtime.dispose().unwrap();
}

#[test]
fn sealed_amd_descriptor_launches_via_ffi_with_persistent_cross_stream_leases() {
    let fixture = Fixture::new();
    let mut runtime = fixture.runtime();
    let artifact = compiled(INCREMENT);
    let kernel = runtime.load_kernel(&artifact).unwrap();
    let first = runtime.create_stream().unwrap();
    let second = runtime.create_stream().unwrap();
    let data = runtime
        .upload(
            khan::gpu::GpuType::U32,
            &[u32::MAX.to_le_bytes(), 7u32.to_le_bytes()].concat(),
        )
        .unwrap();
    fixture.configure(15, 1);
    let job = runtime
        .submit(kernel, first, &[data], &[], 2, None)
        .unwrap();
    assert!(runtime.poll(job).unwrap().is_none());
    assert_eq!(runtime.snapshot().pending_jobs, 1);
    assert_eq!(
        runtime.write(data, &[0; 8]).unwrap_err().kind,
        ErrorKind::Lease
    );
    assert_eq!(runtime.read(data).unwrap_err().kind, ErrorKind::Lease);
    assert_eq!(runtime.free(data).unwrap_err().kind, ErrorKind::Lease);
    assert_eq!(
        runtime
            .submit(kernel, second, &[data], &[], 2, None)
            .unwrap_err()
            .kind,
        ErrorKind::Lease
    );
    assert_eq!(
        runtime.destroy_stream(first).unwrap_err().kind,
        ErrorKind::Lease
    );
    let output = runtime.wait(job).unwrap();
    assert_eq!(
        output.outputs[0].bytes,
        [0u32.to_le_bytes(), 8u32.to_le_bytes()].concat()
    );
    assert_eq!(runtime.snapshot().pending_jobs, 0);
    assert_eq!(runtime.snapshot().allocated_bytes, 8);
    assert!(!runtime.inspect(data).unwrap().writer);
    assert_eq!(fixture.calls(16), 1);
    runtime.destroy_stream(first).unwrap();
    runtime.destroy_stream(second).unwrap();
    runtime.free(data).unwrap();
    runtime.dispose().unwrap();
}

#[test]
fn forgotten_handles_and_cancel_requests_preserve_native_work_until_observed_completion() {
    let artifact = compiled(INCREMENT);
    let fixture = Fixture::new();
    let mut runtime = fixture.runtime();
    let kernel = runtime.load_kernel(&artifact).unwrap();
    let stream = runtime.create_stream().unwrap();
    let data = runtime
        .upload(khan::gpu::GpuType::U32, &7u32.to_le_bytes())
        .unwrap();
    let forgotten = runtime
        .submit(kernel, stream, &[data], &[], 1, None)
        .unwrap();
    let _discarded = forgotten;
    assert_eq!(runtime.free(data).unwrap_err().kind, ErrorKind::Lease);
    assert_eq!(runtime.snapshot().pending_jobs, 1);
    runtime.cancel(forgotten).unwrap();
    fixture.configure(15, 1);
    assert!(runtime.poll(forgotten).unwrap().is_none());
    assert!(runtime.inspect(data).unwrap().writer);
    assert_eq!(
        runtime.wait(forgotten).unwrap_err().kind,
        ErrorKind::Canceled
    );
    assert!(!runtime.inspect(data).unwrap().validity);
    assert!(!runtime.inspect(data).unwrap().writer);
    runtime.write(data, &7u32.to_le_bytes()).unwrap();
    assert!(runtime.wait(forgotten).is_err());
    // Lose every public job token; the runtime still owns the native submission.
    let _ = runtime
        .submit(kernel, stream, &[data], &[], 1, None)
        .unwrap();
    assert_eq!(runtime.snapshot().pending_jobs, 1);
    assert_eq!(runtime.free(data).unwrap_err().kind, ErrorKind::Lease);
    assert_eq!(
        runtime.write(data, &0u32.to_le_bytes()).unwrap_err().kind,
        ErrorKind::Lease
    );
    runtime.dispose().unwrap();
}

#[test]
fn shared_input_leases_allow_reads_but_forbid_mutation_across_two_native_streams() {
    let artifact = compiled(
        "kernel reader(in x Buffer<u32>,inout y Buffer<u32>){x gpu.index gpu.load drop y gpu.index y gpu.index gpu.load 1u32 gpu.add.wrap gpu.store}",
    );
    let fixture = Fixture::new();
    fixture.configure(18, 2);
    fixture.configure(19, 2);
    let mut runtime = fixture.runtime();
    let kernel = runtime.load_kernel(&artifact).unwrap();
    let first = runtime.create_stream().unwrap();
    let second = runtime.create_stream().unwrap();
    let input = runtime
        .upload(khan::gpu::GpuType::U32, &1u32.to_le_bytes())
        .unwrap();
    let a = runtime
        .upload(khan::gpu::GpuType::U32, &2u32.to_le_bytes())
        .unwrap();
    let b = runtime
        .upload(khan::gpu::GpuType::U32, &3u32.to_le_bytes())
        .unwrap();
    let one = runtime
        .submit(kernel, first, &[input, a], &[], 1, None)
        .unwrap();
    let two = runtime
        .submit(kernel, second, &[input, b], &[], 1, None)
        .unwrap();
    assert_eq!(runtime.inspect(input).unwrap().readers, 2);
    assert_eq!(runtime.read(input).unwrap(), 1u32.to_le_bytes());
    assert_eq!(
        runtime.write(input, &0u32.to_le_bytes()).unwrap_err().kind,
        ErrorKind::Lease
    );
    assert_eq!(runtime.free(input).unwrap_err().kind, ErrorKind::Lease);
    runtime.wait(one).unwrap();
    assert_eq!(runtime.inspect(input).unwrap().readers, 1);
    runtime.wait(two).unwrap();
    assert_eq!(runtime.inspect(input).unwrap().readers, 0);
    runtime.dispose().unwrap();
}

#[test]
fn explicit_profile_architecture_and_library_identity_are_not_silently_substituted() {
    use khan::{amdgpu::AmdArchitecture, hip::RuntimeState};
    let fixture = Fixture::new();
    let mut options = HipOptions::experimental_code_object();
    options.allow_code_object_loading = false;
    assert_eq!(
        unsafe { HipRuntime::load(fixture.path.to_str().unwrap(), options) }
            .err()
            .unwrap()
            .kind,
        ErrorKind::Unsupported
    );
    assert_eq!(fixture.calls(0), 0);
    fixture.configure(27, 70200000);
    assert_eq!(
        unsafe {
            HipRuntime::load(
                fixture.path.to_str().unwrap(),
                HipOptions::experimental_code_object(),
            )
        }
        .err()
        .unwrap()
        .kind,
        ErrorKind::Unsupported
    );
    fixture.configure(27, 0);
    fixture.configure(17, 1);
    let absent = unsafe {
        HipRuntime::load(
            fixture.path.to_str().unwrap(),
            HipOptions::experimental_code_object(),
        )
    }
    .err()
    .unwrap();
    assert_eq!(absent.kind, ErrorKind::Unavailable);
    assert_eq!(absent.driver_code, Some(100));
    fixture.configure(17, 0);
    for target in [1, 4] {
        fixture.configure(28, target);
        assert_eq!(
            unsafe {
                HipRuntime::load(
                    fixture.path.to_str().unwrap(),
                    HipOptions::experimental_code_object(),
                )
            }
            .err()
            .unwrap()
            .kind,
            ErrorKind::Unsupported
        );
    }
    fixture.configure(28, 0);
    let mut runtime = fixture.runtime();
    let snapshot = runtime.snapshot();
    assert_eq!(snapshot.runtime_version, 70152802);
    assert_eq!(snapshot.device_target, "gfx1030");
    assert_eq!(snapshot.library.path, fixture.path.to_str().unwrap());
    assert_eq!(
        snapshot.library.resolved_path,
        std::fs::canonicalize(&fixture.path)
            .unwrap()
            .to_str()
            .unwrap()
    );
    assert_eq!(
        snapshot.library.sha256,
        khan::digest::sha256_hex(&std::fs::read(&fixture.path).unwrap())
    );
    let wrong = compiled_for(INCREMENT, AmdArchitecture::Gfx1100);
    assert_eq!(
        runtime.load_kernel(&wrong).unwrap_err().kind,
        ErrorKind::Unsupported
    );
    assert_eq!(fixture.calls(3), 0);
    let artifact = compiled(INCREMENT);
    let kernel = runtime.load_kernel(&artifact).unwrap();
    assert_eq!(runtime.load_kernel(&artifact).unwrap(), kernel);
    assert_eq!(fixture.calls(3), 1);
    runtime.unload_kernel(kernel).unwrap();
    let stream = runtime.create_stream().unwrap();
    assert!(runtime.submit(kernel, stream, &[], &[], 0, None).is_err());
    assert_eq!(
        fixture.calls(30),
        7,
        "every operation restores the caller's current device"
    );
    runtime.dispose().unwrap();
    assert_eq!(runtime.snapshot().state, RuntimeState::Disposed);
    assert_eq!(fixture.calls(30), 7);
}

#[test]
fn attempted_dispatch_readback_and_cleanup_errors_preserve_resources_until_explicit_teardown() {
    use khan::{gpu::GpuType, hip::RuntimeState};
    let artifact = compiled(INCREMENT);
    for (failure, code, at_submit) in [
        (7, 719, true),
        (8, 700, true),
        (9, 700, false),
        (10, 700, false),
        (12, 700, false),
        (13, 700, false),
        (14, 700, false),
    ] {
        let fixture = Fixture::new();
        let mut runtime = fixture.runtime();
        let kernel = runtime.load_kernel(&artifact).unwrap();
        let stream = runtime.create_stream().unwrap();
        let data = runtime.upload(GpuType::U32, &7u32.to_le_bytes()).unwrap();
        fixture.configure(failure, code);
        let submission = runtime.submit(kernel, stream, &[data], &[], 1, None);
        let error = if at_submit {
            submission.unwrap_err()
        } else {
            let job = submission.unwrap();
            if failure == 9 {
                runtime.poll(job).unwrap_err()
            } else {
                runtime.wait(job).unwrap_err()
            }
        };
        assert_eq!(error.driver_code, Some(code));
        assert_eq!(runtime.snapshot().state, RuntimeState::Quarantined);
        assert_eq!(runtime.snapshot().pending_jobs, 1);
        assert_eq!(runtime.snapshot().allocated_bytes, 8);
        assert!(runtime.inspect(data).unwrap().writer);
        assert!(!runtime.inspect(data).unwrap().validity);
        assert_eq!(runtime.read(data).unwrap_err().kind, ErrorKind::Quarantined);
        fixture.configure(29, 701);
        let frees = fixture.calls(6);
        assert_eq!(
            runtime.dispose().unwrap_err().operation,
            "hipStreamSynchronize"
        );
        assert_eq!(
            fixture.calls(6),
            frees,
            "sync failure must not free possibly-live resources"
        );
        assert_eq!(runtime.snapshot().pending_jobs, 1);
        fixture.configure(29, 0);
        fixture.configure(failure, 0);
        runtime.dispose().unwrap();
        let snapshot = runtime.snapshot();
        assert_eq!(snapshot.state, RuntimeState::Disposed);
        assert_eq!(
            (
                snapshot.allocated_bytes,
                snapshot.buffers,
                snapshot.streams,
                snapshot.modules,
                snapshot.pending_jobs
            ),
            (0, 0, 0, 0, 0)
        );
        assert_eq!(fixture.calls(30), 7);
    }
}

#[test]
fn partial_native_teardown_never_double_frees_successfully_released_records() {
    let fixture = Fixture::new();
    let mut runtime = fixture.runtime();
    let artifact = compiled(INCREMENT);
    runtime.load_kernel(&artifact).unwrap();
    runtime.create_stream().unwrap();
    runtime
        .upload(khan::gpu::GpuType::U32, &7u32.to_le_bytes())
        .unwrap();
    fixture.configure(26, 700);
    assert_eq!(runtime.dispose().unwrap_err().operation, "hipModuleUnload");
    assert_eq!(runtime.snapshot().allocated_bytes, 0);
    assert_eq!(runtime.snapshot().buffers, 0);
    assert_eq!(runtime.snapshot().modules, 1);
    assert_eq!(runtime.snapshot().streams, 1);
    assert_eq!(fixture.calls(6), 1);
    fixture.configure(26, 0);
    runtime.dispose().unwrap();
    assert_eq!(fixture.calls(6), 1);
    assert_eq!(fixture.calls(4), 2);
    runtime.dispose().unwrap();
    assert_eq!(fixture.calls(4), 2);
}

#[test]
fn bounds_numeric_and_canceled_results_require_full_output_reinitialization() {
    use khan::{gpu::GpuType, hip::FiniteDomain};
    let integer = compiled(INCREMENT);
    let float = compiled(
        "kernel floating(inout y Buffer<f32>){y gpu.index y gpu.index gpu.load 1f32 + gpu.store}",
    );
    for (float_case, fault) in [(false, 1), (false, 5), (true, 0)] {
        let fixture = Fixture::new();
        let mut runtime = fixture.runtime();
        let artifact = if float_case { &float } else { &integer };
        let kernel = runtime.load_kernel(artifact).unwrap();
        let stream = runtime.create_stream().unwrap();
        let data = runtime
            .upload(
                if float_case {
                    GpuType::F32
                } else {
                    GpuType::U32
                },
                &0u32.to_le_bytes(),
            )
            .unwrap();
        let domain = float_case.then_some(FiniteDomain::CallerAssumedFinite);
        if float_case {
            assert_eq!(
                runtime
                    .submit(kernel, stream, &[data], &[], 1, None)
                    .unwrap_err()
                    .kind,
                ErrorKind::Numeric
            );
            fixture.configure(20, 1);
        } else {
            fixture.configure(11, fault);
        }
        let job = runtime
            .submit(kernel, stream, &[data], &[], 1, domain)
            .unwrap();
        let failure = runtime.wait(job).unwrap_err();
        assert_eq!(
            failure.kind,
            if float_case {
                ErrorKind::Numeric
            } else if fault == 1 {
                ErrorKind::Bounds
            } else {
                ErrorKind::Invalid
            }
        );
        assert!(!runtime.inspect(data).unwrap().validity);
        assert!(!runtime.inspect(data).unwrap().writer);
        assert_eq!(runtime.read(data).unwrap_err().kind, ErrorKind::Invalid);
        runtime.write(data, &0u32.to_le_bytes()).unwrap();
        assert!(runtime.inspect(data).unwrap().validity);
        runtime.dispose().unwrap();
    }
}

#[test]
fn reflected_scalars_extent_types_budgets_zero_jobs_and_module_leases_are_enforced() {
    use khan::gpu::{GpuType, Scalar};
    let fixture = Fixture::new();
    fixture.configure(22, 1);
    let mut runtime = fixture.runtime();
    let artifact = compiled(
        "kernel scalar(inout y Buffer<u32>,v u32){y gpu.index y gpu.index gpu.load v gpu.add.wrap gpu.store}",
    );
    let kernel = runtime.load_kernel(&artifact).unwrap();
    let stream = runtime.create_stream().unwrap();
    let data = runtime.upload(GpuType::U32, &7u32.to_le_bytes()).unwrap();
    for (bindings, scalars, length) in [
        (vec![], vec![Scalar::U32(1)], 1),
        (vec![data], vec![], 1),
        (vec![data], vec![Scalar::I32(1)], 1),
        (vec![data], vec![Scalar::U32(1)], 2),
    ] {
        assert_eq!(
            runtime
                .submit(kernel, stream, &bindings, &scalars, length, None)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
    }
    assert_eq!(
        runtime
            .submit(kernel, stream, &[data], &[Scalar::U32(1)], 1_048_577, None)
            .unwrap_err()
            .kind,
        ErrorKind::Budget
    );
    assert_eq!(fixture.calls(16), 0);
    let job = runtime
        .submit(kernel, stream, &[data], &[Scalar::U32(1)], 1, None)
        .unwrap();
    assert_eq!(fixture.calls(21), 1);
    assert_eq!(
        runtime.unload_kernel(kernel).unwrap_err().kind,
        ErrorKind::Lease
    );
    assert_eq!(
        runtime.wait(job).unwrap().outputs[0].bytes,
        8u32.to_le_bytes()
    );
    let launches = fixture.calls(16);
    let allocations = fixture.calls(5);
    let zero = runtime
        .submit(kernel, stream, &[data], &[Scalar::U32(1)], 0, None)
        .unwrap();
    assert!(runtime.wait(zero).unwrap().outputs[0].bytes.is_empty());
    assert_eq!(fixture.calls(16), launches);
    assert_eq!(fixture.calls(5), allocations);
    runtime.free(data).unwrap();
    runtime.destroy_stream(stream).unwrap();
    runtime.unload_kernel(kernel).unwrap();
    runtime.dispose().unwrap();
    let mut options = HipOptions::experimental_code_object();
    options.budget_bytes = 4;
    let mut bounded = unsafe { HipRuntime::load(fixture.path.to_str().unwrap(), options) }.unwrap();
    let kernel = bounded.load_kernel(&artifact).unwrap();
    let stream = bounded.create_stream().unwrap();
    let data = bounded.upload(GpuType::U32, &7u32.to_le_bytes()).unwrap();
    assert_eq!(
        bounded
            .submit(kernel, stream, &[data], &[Scalar::U32(1)], 1, None)
            .unwrap_err()
            .kind,
        ErrorKind::Budget
    );
    bounded.dispose().unwrap();
}

#[test]
fn real_system_runtime_probe_and_supported_device_dispatch() {
    use khan::{amdgpu::AmdArchitecture, gpu::GpuType};
    let path =
        std::env::var("KHAN_HIP_LIBRARY").unwrap_or_else(|_| "/usr/lib64/libamdhip64.so.7".into());
    let required = std::env::var_os("KHAN_REQUIRE_HIP_DEVICE").is_some();
    let mut runtime = match unsafe {
        HipRuntime::load(&path, HipOptions::experimental_code_object())
    } {
        Ok(runtime) => runtime,
        Err(error) => {
            assert!(
                !required,
                "required AMD device/runtime unavailable: {error}"
            );
            assert!(
                matches!(error.kind, ErrorKind::Unavailable | ErrorKind::Unsupported),
                "unexpected HIP runtime failure: {error}"
            );
            eprintln!(
                "HIP SYSTEM PROBE: no supported AMD dispatch; {error}; hardware qualification remains absent"
            );
            return;
        }
    };
    let snapshot = runtime.snapshot();
    eprintln!(
        "HIP SYSTEM PROBE: runtime={} target={} library={:?}",
        snapshot.runtime_version, snapshot.device_target, snapshot.library
    );
    let architecture =
        AmdArchitecture::parse(snapshot.device_target.split(':').next().unwrap()).unwrap();
    let artifact = compiled_for(INCREMENT, architecture);
    let kernel = runtime.load_kernel(&artifact).unwrap();
    let stream = runtime.create_stream().unwrap();
    for length in [1u32, 65, 257] {
        let input: Vec<u8> = (0..length).flat_map(u32::to_le_bytes).collect();
        let buffer = runtime.upload(GpuType::U32, &input).unwrap();
        let job = runtime
            .submit(kernel, stream, &[buffer], &[], length, None)
            .unwrap();
        assert_eq!(runtime.free(buffer).unwrap_err().kind, ErrorKind::Lease);
        let output = runtime.wait(job).unwrap();
        let expected: Vec<u8> = (1..=length).flat_map(u32::to_le_bytes).collect();
        assert_eq!(output.outputs[0].bytes, expected);
        assert_eq!(runtime.read(buffer).unwrap(), expected);
        runtime.free(buffer).unwrap();
        eprintln!(
            "HIP REAL AMD DISPATCH: length={length} codeObjectSha256={}",
            output.code_object_sha256
        );
    }
    runtime.destroy_stream(stream).unwrap();
    runtime.unload_kernel(kernel).unwrap();
    runtime.dispose().unwrap();
    let snapshot = runtime.snapshot();
    assert_eq!(
        (
            snapshot.allocated_bytes,
            snapshot.buffers,
            snapshot.streams,
            snapshot.modules,
            snapshot.pending_jobs
        ),
        (0, 0, 0, 0, 0)
    );
}

// ---------------------------------------------------------------------------------------
// P005-T02: sealed multi-pass programs through the HIP adapter. The fake driver executes only
// the known histogram model (and otherwise records launches); nothing here runs on AMD silicon.
// ---------------------------------------------------------------------------------------
#[path = "amd_common/mod.rs"]
mod amd_common;
use khan::{
    amdgpu::{AmdArchitecture, AmdParameterKind, corpus as amd_corpus},
    gpu::GpuType,
    gpu_native_collective::FaultClass,
    hip::RuntimeState,
};

fn program(name: &str) -> amd_corpus::CompiledAmdProgram {
    let (_, nvptx) = amd_common::corpus()
        .into_iter()
        .find(|(candidate, _)| *candidate == name)
        .unwrap();
    amd_corpus::port(&nvptx, AmdArchitecture::Gfx1030)
        .unwrap()
        .compile(amd_common::llc(), amd_common::lld())
        .unwrap()
}
fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn unwords(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|w| u32::from_le_bytes(*w))
        .collect()
}
/// Tell the fixture each launch ordinal's binding and scalar counts and the program mode
/// (1 records launches, 2 also models the histogram).
fn configure_program(fixture: &Fixture, program: &amd_corpus::CompiledAmdProgram, mode: i32) {
    fixture.configure(31, mode);
    fixture.configure(36, program.program().passes().len() as i32);
    for (ordinal, pass) in program.program().passes().iter().enumerate() {
        let artifact = &program.program().kernels()[pass.kernel].artifact;
        let scalars = artifact
            .parameters()
            .iter()
            .filter(|p| matches!(p.kind, AmdParameterKind::Scalar { .. }))
            .count();
        fixture.configure(40 + ordinal as i32, artifact.bindings().len() as i32);
        fixture.configure(56 + ordinal as i32, scalars as i32);
    }
}
/// (buffers, allocated bytes, streams, modules, pending jobs)
fn counts(runtime: &HipRuntime) -> (usize, usize, usize, usize, usize) {
    let s = runtime.snapshot();
    (
        s.buffers,
        s.allocated_bytes,
        s.streams,
        s.modules,
        s.pending_jobs,
    )
}
/// Private scratch resources plus the fault word: count and bytes a job owns.
fn private_of(program: &amd_corpus::CompiledAmdProgram) -> (usize, usize) {
    let plan = program.program();
    let scratch = &plan.resources()[plan.inputs() + 1..];
    (
        scratch.len() + 1,
        scratch
            .iter()
            .map(|r| r.elements as usize * 4)
            .sum::<usize>()
            + 4,
    )
}
fn distinct_images(program: &amd_corpus::CompiledAmdProgram) -> usize {
    let mut digests: Vec<_> = program
        .images()
        .iter()
        .map(|image| image.code_object_sha256())
        .collect();
    digests.sort_unstable();
    digests.dedup();
    digests.len()
}

#[test]
fn sealed_histogram_program_runs_every_pass_through_the_hip_adapter_and_faults_keep_the_minimum_index()
 {
    let compiled = program("histogram-1000x17");
    let fixture = Fixture::new();
    configure_program(&fixture, &compiled, 2);
    let mut runtime = fixture.runtime();
    let kernels = runtime.load_program(&compiled).unwrap();
    assert_eq!(runtime.snapshot().modules, distinct_images(&compiled));
    let stream = runtime.create_stream().unwrap();
    let indices: Vec<u32> = (0..1000u32)
        .map(|i| i.wrapping_mul(2_654_435_761) % 17)
        .collect();
    let input = runtime.upload(GpuType::U32, &words(&indices)).unwrap();
    // Pre-filled output: the fill pass, not the caller, establishes the zero.
    let bins = runtime.upload(GpuType::U32, &words(&[9; 17])).unwrap();
    let before = counts(&runtime);
    let report = runtime
        .run_program(stream, &compiled, &kernels, &[input], bins)
        .unwrap();
    let plan = compiled.program();
    assert_eq!(report.program_sha256, compiled.sha256());
    assert_eq!(report.passes, plan.passes().len());
    assert_eq!(
        report.code_object_sha256,
        compiled
            .images()
            .iter()
            .map(|image| image.code_object_sha256().to_owned())
            .collect::<Vec<_>>()
    );
    let mut expected = [0u32; 17];
    for bin in &indices {
        expected[*bin as usize] += 1;
    }
    assert_eq!(unwords(&runtime.read(bins).unwrap()), expected);
    assert_eq!(fixture.calls(16) as usize, plan.passes().len());
    for (ordinal, pass) in plan.passes().iter().enumerate() {
        for axis in 0..3 {
            assert_eq!(
                fixture.launch(ordinal as i32, axis) as u32,
                pass.grid[axis as usize],
                "pass {ordinal} axis {axis}"
            );
        }
        assert_eq!(fixture.launch(ordinal as i32, 3), 64);
    }
    assert_eq!(counts(&runtime), before, "private fault word released");
    assert_eq!(
        fixture.calls(5),
        3,
        "two uploads and one private fault word"
    );
    assert_eq!(fixture.calls(6), 1, "exactly the fault word was freed");

    // Two out-of-range bins: the report names the minimum failing logical index, the output
    // is invalid and everything private is released with the runtime still active.
    let mut bad = indices.clone();
    bad[700] = 17;
    bad[3] = 500;
    runtime.write(input, &words(&bad)).unwrap();
    runtime.write(bins, &words(&[0; 17])).unwrap();
    let failure = runtime
        .run_program(stream, &compiled, &kernels, &[input], bins)
        .unwrap_err();
    assert_eq!(failure.kind, ErrorKind::Bounds, "{failure}");
    assert!(failure.detail.contains("logical index 3;"), "{failure}");
    let snapshot = runtime.inspect(bins).unwrap();
    assert!(!snapshot.validity && !snapshot.writer && snapshot.readers == 0);
    assert_eq!(runtime.inspect(input).unwrap().readers, 0);
    assert_eq!(runtime.snapshot().state, RuntimeState::Active);
    assert_eq!(counts(&runtime), before);
    assert_eq!(runtime.read(bins).unwrap_err().kind, ErrorKind::Invalid);
    // Reinitialization makes the output usable again and the corrected input succeeds.
    runtime.write(input, &words(&indices)).unwrap();
    runtime.write(bins, &words(&[0; 17])).unwrap();
    runtime
        .run_program(stream, &compiled, &kernels, &[input], bins)
        .unwrap();
    assert_eq!(unwords(&runtime.read(bins).unwrap()), expected);
    runtime.free(input).unwrap();
    runtime.free(bins).unwrap();
    runtime.destroy_stream(stream).unwrap();
    runtime.dispose().unwrap();
    assert_eq!(counts(&runtime), (0, 0, 0, 0, 0));
}

#[test]
fn multipass_program_jobs_hold_exact_leases_scratch_and_streams_until_collected() {
    let compiled = program("scan-5000");
    let plan = compiled.program();
    let passes = plan.passes().len();
    assert!(passes >= 4, "a genuinely multi-pass plan: {passes}");
    let (private, private_bytes) = private_of(&compiled);
    assert!(private >= 3, "scratch plus the fault word: {private}");
    let fixture = Fixture::new();
    configure_program(&fixture, &compiled, 1);
    let mut runtime = fixture.runtime();
    let kernels = runtime.load_program(&compiled).unwrap();
    let s1 = runtime.create_stream().unwrap();
    let s2 = runtime.create_stream().unwrap();
    let zero = words(&vec![0; 5000]);
    let a = runtime
        .upload(GpuType::U32, &words(&(0..5000).collect::<Vec<_>>()))
        .unwrap();
    let c1 = runtime.upload(GpuType::U32, &zero).unwrap();
    let c2 = runtime.upload(GpuType::U32, &zero).unwrap();
    let base = counts(&runtime);
    assert_eq!((base.0, base.2, base.4), (3, 2, 0));

    // Not-ready events keep every lease until the job is collected.
    fixture.configure(15, 1);
    let job1 = runtime
        .submit_program(s1, &compiled, &kernels, &[a], c1)
        .unwrap();
    let held = counts(&runtime);
    assert_eq!(held.4, 1);
    assert_eq!(held.0, base.0 + private, "scratch and fault word are owned");
    assert_eq!(held.1, base.1 + private_bytes);
    assert_eq!(held.3, base.3, "no module is loaded or unloaded by a job");
    assert_eq!(fixture.calls(16) as usize, passes);
    let out = runtime.inspect(c1).unwrap();
    assert!(out.writer && !out.validity, "{out:?}");
    assert_eq!(runtime.inspect(a).unwrap().readers, 1);
    for refusal in [
        runtime.free(c1).unwrap_err(),
        runtime.free(a).unwrap_err(),
        runtime.read(c1).unwrap_err(),
        runtime.write(a, &zero).unwrap_err(),
        runtime.destroy_stream(s1).unwrap_err(),
    ] {
        assert_eq!(refusal.kind, ErrorKind::Lease, "{refusal}");
    }
    // Overlapping streams: the same output, or the in-flight output as an input, is refused
    // until the first job is collected; a distinct output sharing the read-only input is fine.
    assert_eq!(
        runtime
            .submit_program(s2, &compiled, &kernels, &[a], c1)
            .unwrap_err()
            .kind,
        ErrorKind::Lease
    );
    assert_eq!(
        runtime
            .submit_program(s2, &compiled, &kernels, &[c1], c2)
            .unwrap_err()
            .kind,
        ErrorKind::Lease
    );
    assert_eq!(counts(&runtime), held, "refusals allocate nothing");
    let job2 = runtime
        .submit_program(s2, &compiled, &kernels, &[a], c2)
        .unwrap();
    assert_eq!(runtime.inspect(a).unwrap().readers, 2);
    assert_eq!(counts(&runtime).0, base.0 + 2 * private);
    assert!(runtime.poll(job1).unwrap().is_none());
    assert_eq!(counts(&runtime).4, 2);

    fixture.configure(15, 0);
    let done = runtime.poll(job1).unwrap().expect("completed");
    let report = done.program.expect("program report");
    assert_eq!((report.passes, done.outputs.len()), (passes, 0));
    assert_eq!(report.program_sha256, compiled.sha256());
    let after1 = counts(&runtime);
    assert_eq!((after1.4, after1.0), (1, base.0 + private));
    assert_eq!(runtime.inspect(a).unwrap().readers, 1);
    assert!(runtime.inspect(c1).unwrap().validity);
    assert_eq!(runtime.poll(job1).unwrap_err().kind, ErrorKind::Invalid);
    runtime.wait(job2).unwrap();
    // Dependency satisfied: job1's output is now a valid input for a new job.
    let c3 = runtime.upload(GpuType::U32, &zero).unwrap();
    runtime
        .run_program(s1, &compiled, &kernels, &[c1], c3)
        .unwrap();
    assert_eq!(
        counts(&runtime),
        (base.0 + 1, base.1 + 20_000, 2, base.3, 0)
    );
    for buffer in [a, c1, c2, c3] {
        runtime.free(buffer).unwrap();
    }

    // Canceled: collected after proven completion; output invalid, resources released.
    let a = runtime
        .upload(GpuType::U32, &words(&(0..5000).collect::<Vec<_>>()))
        .unwrap();
    let c = runtime.upload(GpuType::U32, &zero).unwrap();
    let base = counts(&runtime);
    let job = runtime
        .submit_program(s1, &compiled, &kernels, &[a], c)
        .unwrap();
    runtime.cancel(job).unwrap();
    assert_eq!(runtime.wait(job).unwrap_err().kind, ErrorKind::Canceled);
    assert_eq!(counts(&runtime), base);
    assert!(!runtime.inspect(c).unwrap().validity);
    assert_eq!(runtime.read(c).unwrap_err().kind, ErrorKind::Invalid);
    assert_eq!(runtime.inspect(a).unwrap().readers, 0);
    // An invalid output is not a valid binding; reinitialization fixes it.
    let d = runtime.upload(GpuType::U32, &zero).unwrap();
    assert_eq!(
        runtime
            .submit_program(s1, &compiled, &kernels, &[c], d)
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );
    runtime.free(d).unwrap();
    runtime.write(c, &zero).unwrap();

    // A program with no fault protocol never legitimately sets the fault word: a device
    // report anyway is an invalid report that still invalidates the output and releases.
    assert_eq!(plan.fault(), None, "scan has no fault protocol");
    fixture.configure(32, 1);
    fixture.configure(11, 1235);
    let failure = runtime
        .run_program(s1, &compiled, &kernels, &[a], c)
        .unwrap_err();
    assert_eq!(failure.kind, ErrorKind::Invalid, "{failure}");
    assert!(failure.detail.contains("no fault protocol"), "{failure}");
    assert_eq!(counts(&runtime), base);
    assert!(!runtime.inspect(c).unwrap().validity);
    runtime.write(c, &zero).unwrap();
    fixture.configure(11, 0);

    // A forgotten job keeps everything, and the stream, until teardown.
    let before = counts(&runtime);
    let forgotten = runtime
        .submit_program(s1, &compiled, &kernels, &[a], c)
        .unwrap();
    let _ = forgotten;
    let retained = counts(&runtime);
    assert_eq!(
        (retained.0, retained.1, retained.4),
        (before.0 + private, before.1 + private_bytes, 1)
    );
    assert_eq!(runtime.free(c).unwrap_err().kind, ErrorKind::Lease);
    assert_eq!(
        runtime.destroy_stream(s1).unwrap_err().kind,
        ErrorKind::Lease
    );
    assert_eq!(
        runtime
            .unload_kernel(kernels.kernels()[0])
            .unwrap_err()
            .kind,
        ErrorKind::Lease
    );
    runtime.dispose().unwrap();
    assert_eq!(counts(&runtime), (0, 0, 0, 0, 0));
}

#[test]
fn driver_failures_while_submitting_a_program_quarantine_and_retain_exact_resources_until_teardown()
{
    let compiled = program("scan-5000");
    let passes = compiled.program().passes().len();
    let (private, private_bytes) = private_of(&compiled);
    let scratch_sizes: Vec<usize> = compiled.program().resources()
        [compiled.program().inputs() + 1..]
        .iter()
        .map(|r| r.elements as usize * 4)
        .collect();
    assert!(scratch_sizes.len() >= 2);
    // (fixture index, driver code, malloc ordinal, retained private buffers, bytes, job kept)
    let cases: Vec<(i32, i32, i32, usize, usize, bool)> = vec![
        (35, 701, 1, 0, 0, false),
        (35, 701, 2, 1, scratch_sizes[0], false),
        (
            35,
            701,
            scratch_sizes.len() as i32 + 1,
            scratch_sizes.len(),
            scratch_sizes.iter().sum(),
            false,
        ),
        (6, 702, 0, private, private_bytes, false),
        (21, 703, 0, private, private_bytes, false),
        (7, 719, 0, private, private_bytes, true),
        (8, 700, 0, private, private_bytes, true),
    ];
    for (index, code, ordinal, kept, kept_bytes, job_kept) in cases {
        let fixture = Fixture::new();
        configure_program(&fixture, &compiled, 1);
        let mut runtime = fixture.runtime();
        let kernels = runtime.load_program(&compiled).unwrap();
        let stream = runtime.create_stream().unwrap();
        let zero = words(&vec![0; 5000]);
        let a = runtime.upload(GpuType::U32, &zero).unwrap();
        let c = runtime.upload(GpuType::U32, &zero).unwrap();
        let base = counts(&runtime);
        if index == 35 {
            fixture.configure(35, fixture.calls(5) + ordinal);
        } else {
            fixture.configure(index, code);
        }
        let failure = runtime
            .submit_program(stream, &compiled, &kernels, &[a], c)
            .unwrap_err();
        assert_eq!(failure.kind, ErrorKind::Driver, "{index}: {failure}");
        assert_eq!(failure.driver_code, Some(code), "{index}");
        assert_eq!(runtime.snapshot().state, RuntimeState::Quarantined);
        let held = counts(&runtime);
        // A failure before any launch keeps what was already created (the driver state is
        // uncertain) but releases the access leases; a failure after the job exists keeps the
        // leases too. The output never becomes valid.
        assert_eq!(
            (held.0, held.1, held.4),
            (base.0 + kept, base.1 + kept_bytes, usize::from(job_kept)),
            "case {index}/{ordinal}"
        );
        let output = runtime.inspect(c).unwrap();
        assert_eq!((output.writer, output.validity), (job_kept, false));
        assert_eq!(runtime.inspect(a).unwrap().readers, usize::from(job_kept));
        // Launch failures: the first launch fails alone; an event-record failure follows every
        // pass; every earlier failure happens before any launch.
        let launched = match index {
            7 => 1,
            8 => passes as i32,
            _ => 0,
        };
        assert_eq!(fixture.calls(16), launched, "case {index}/{ordinal}");
        assert_eq!(
            runtime
                .submit_program(stream, &compiled, &kernels, &[a], c)
                .unwrap_err()
                .kind,
            ErrorKind::Quarantined
        );
        assert_eq!(runtime.read(c).unwrap_err().kind, ErrorKind::Quarantined);
        if job_kept {
            let job_failure = runtime.snapshot().pending_jobs;
            assert_eq!(job_failure, 1);
        }
        fixture.configure(index, 0);
        let frees = fixture.calls(6);
        runtime.dispose().unwrap();
        assert_eq!(
            fixture.calls(6) - frees,
            held.0 as i32,
            "teardown frees exactly every retained buffer once"
        );
        assert_eq!(counts(&runtime), (0, 0, 0, 0, 0));
        assert_eq!(
            fixture.calls(15),
            i32::from(job_kept),
            "job event destroyed"
        );
        assert_eq!(runtime.snapshot().state, RuntimeState::Disposed);
    }
}

#[test]
fn driver_failures_while_collecting_a_program_keep_the_job_until_explicit_teardown() {
    let compiled = program("scan-5000");
    let (private, private_bytes) = private_of(&compiled);
    for (index, code) in [(10, 700), (12, 701), (14, 702), (13, 703)] {
        let fixture = Fixture::new();
        configure_program(&fixture, &compiled, 1);
        let mut runtime = fixture.runtime();
        let kernels = runtime.load_program(&compiled).unwrap();
        let stream = runtime.create_stream().unwrap();
        let zero = words(&vec![0; 5000]);
        let a = runtime.upload(GpuType::U32, &zero).unwrap();
        let c = runtime.upload(GpuType::U32, &zero).unwrap();
        let base = counts(&runtime);
        let job = runtime
            .submit_program(stream, &compiled, &kernels, &[a], c)
            .unwrap();
        fixture.configure(index, code);
        let failure = runtime.wait(job).unwrap_err();
        assert_eq!(failure.driver_code, Some(code), "{index}: {failure}");
        assert_eq!(runtime.snapshot().state, RuntimeState::Quarantined);
        let held = counts(&runtime);
        // Nothing freed what may still be live; the whole job is still retained.
        assert_eq!(
            (held.0, held.1, held.4),
            (base.0 + private, base.1 + private_bytes, 1),
            "{index}"
        );
        let output = runtime.inspect(c).unwrap();
        assert!(output.writer && !output.validity, "{index}");
        assert_eq!(runtime.inspect(a).unwrap().readers, 1);
        // The quarantined job reports its original failure again and never completes.
        assert_eq!(runtime.poll(job).unwrap_err().driver_code, Some(code));
        fixture.configure(index, 0);
        let frees = fixture.calls(6);
        runtime.dispose().unwrap();
        assert!(fixture.calls(6) - frees >= 1);
        assert_eq!(counts(&runtime), (0, 0, 0, 0, 0));
    }
}

#[test]
fn nondriver_refusals_release_everything_and_leave_the_runtime_active() {
    let compiled = program("scan-5000");
    let (private, _) = private_of(&compiled);
    let zero = words(&vec![0; 5000]);

    // The grid exceeds the device X limit: private allocations are created, found unusable
    // and released; the runtime stays active and the output stays invalid.
    let fixture = Fixture::new();
    configure_program(&fixture, &compiled, 1);
    fixture.configure(25, 1);
    let mut runtime = fixture.runtime();
    let kernels = runtime.load_program(&compiled).unwrap();
    let stream = runtime.create_stream().unwrap();
    let a = runtime.upload(GpuType::U32, &zero).unwrap();
    let c = runtime.upload(GpuType::U32, &zero).unwrap();
    let base = counts(&runtime);
    let frees = fixture.calls(6);
    let failure = runtime
        .submit_program(stream, &compiled, &kernels, &[a], c)
        .unwrap_err();
    assert_eq!(failure.kind, ErrorKind::Unsupported, "{failure}");
    assert_eq!(failure.operation, "schedule");
    assert_eq!(runtime.snapshot().state, RuntimeState::Active);
    assert_eq!(counts(&runtime), base);
    assert_eq!(fixture.calls(6) - frees, private as i32);
    assert_eq!(fixture.calls(16), 0, "nothing was launched");
    let output = runtime.inspect(c).unwrap();
    assert!(!output.writer && !output.validity);
    assert_eq!(runtime.inspect(a).unwrap().readers, 0);
    runtime.dispose().unwrap();

    // Admission refusals happen before any allocation and change no state.
    let fixture = Fixture::new();
    configure_program(&fixture, &compiled, 1);
    let mut runtime = fixture.runtime();
    let kernels = runtime.load_program(&compiled).unwrap();
    let stream = runtime.create_stream().unwrap();
    let a = runtime.upload(GpuType::U32, &zero).unwrap();
    let c = runtime.upload(GpuType::U32, &zero).unwrap();
    let wrong_type = runtime.upload(GpuType::F32, &zero).unwrap();
    let short = runtime.upload(GpuType::U32, &words(&[0; 4999])).unwrap();
    let base = counts(&runtime);
    let allocations = fixture.calls(5);
    for (inputs, output, what) in [
        (vec![a, a], c, "input count"),
        (vec![c], c, "alias"),
        (vec![wrong_type], c, "element type"),
        (vec![a], wrong_type, "output element type"),
        (vec![short], c, "short input"),
        (vec![a], short, "short output"),
    ] {
        let failure = runtime
            .submit_program(stream, &compiled, &kernels, &inputs, output)
            .unwrap_err();
        assert_eq!(failure.kind, ErrorKind::Invalid, "{what}: {failure}");
        assert_eq!(counts(&runtime), base, "{what}");
    }
    assert_eq!(fixture.calls(5), allocations, "refusals allocate nothing");
    assert_eq!(fixture.calls(16), 0);
    // Foreign module identities: another program's kernels, another runtime's kernels.
    let other = program("histogram-1000x17");
    let other_kernels = runtime.load_program(&other).unwrap();
    assert_eq!(
        runtime
            .submit_program(stream, &compiled, &other_kernels, &[a], c)
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );
    let second_fixture = Fixture::new();
    configure_program(&second_fixture, &compiled, 1);
    let mut second = second_fixture.runtime();
    let foreign = second.load_program(&compiled).unwrap();
    assert_eq!(
        runtime
            .submit_program(stream, &compiled, &foreign, &[a], c)
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );
    // Unloading a pass kernel makes the loaded set stale; an in-flight job blocks unloading.
    let job = runtime
        .submit_program(stream, &compiled, &kernels, &[a], c)
        .unwrap();
    assert_eq!(
        runtime
            .unload_kernel(kernels.kernels()[0])
            .unwrap_err()
            .kind,
        ErrorKind::Lease
    );
    runtime.wait(job).unwrap();
    runtime.unload_kernel(kernels.kernels()[0]).unwrap();
    assert_eq!(
        runtime
            .submit_program(stream, &compiled, &kernels, &[a], c)
            .unwrap_err()
            .kind,
        ErrorKind::Invalid,
        "stale module"
    );
    second.dispose().unwrap();
    runtime.dispose().unwrap();

    // The retained-submission budget refuses before anything is allocated.
    let fixture = Fixture::new();
    configure_program(&fixture, &compiled, 1);
    let mut runtime = unsafe {
        HipRuntime::load(
            fixture.path.to_str().unwrap(),
            HipOptions {
                max_jobs: 1,
                ..HipOptions::experimental_code_object()
            },
        )
    }
    .unwrap();
    let kernels = runtime.load_program(&compiled).unwrap();
    let stream = runtime.create_stream().unwrap();
    let a = runtime.upload(GpuType::U32, &zero).unwrap();
    let c1 = runtime.upload(GpuType::U32, &zero).unwrap();
    let c2 = runtime.upload(GpuType::U32, &zero).unwrap();
    let first = runtime
        .submit_program(stream, &compiled, &kernels, &[a], c1)
        .unwrap();
    let held = counts(&runtime);
    let refused = runtime
        .submit_program(stream, &compiled, &kernels, &[a], c2)
        .unwrap_err();
    assert_eq!(
        (refused.kind, refused.operation),
        (ErrorKind::Budget, "submit")
    );
    assert_eq!(counts(&runtime), held);
    runtime.wait(first).unwrap();
    runtime.dispose().unwrap();
}

#[test]
fn a_failed_function_lookup_unloads_the_module_and_leaves_no_half_loaded_record() {
    let fixture = Fixture::new();
    let mut runtime = fixture.runtime();
    let artifact = compiled(INCREMENT);
    fixture.configure(34, 700);
    let failure = runtime.load_kernel(&artifact).unwrap_err();
    assert_eq!(failure.driver_code, Some(700));
    assert_eq!(failure.operation, "hipModuleGetFunction");
    assert_eq!(runtime.snapshot().state, RuntimeState::Quarantined);
    assert_eq!(
        runtime.snapshot().modules,
        0,
        "the unusable module was unloaded"
    );
    assert_eq!(fixture.calls(4), 1);
    runtime.dispose().unwrap();
    assert_eq!(
        fixture.calls(4),
        1,
        "no second unload of a forgotten module"
    );

    // The same lookup failure inside a program load keeps nothing for the failed kernel.
    let compiled = program("histogram-1000x17");
    let fixture = Fixture::new();
    let mut runtime = fixture.runtime();
    fixture.configure(34, 700);
    assert_eq!(
        runtime.load_program(&compiled).unwrap_err().driver_code,
        Some(700)
    );
    assert_eq!(runtime.snapshot().modules, 0);
    runtime.dispose().unwrap();

    // If the unload itself fails, the module stays tracked and teardown retries it once.
    let fixture = Fixture::new();
    let mut runtime = fixture.runtime();
    fixture.configure(34, 700);
    fixture.configure(26, 701);
    let failure = runtime.load_kernel(&artifact).unwrap_err();
    assert_eq!(failure.driver_code, Some(700));
    assert_eq!(runtime.snapshot().modules, 1);
    assert_eq!(runtime.dispose().unwrap_err().operation, "hipModuleUnload");
    fixture.configure(26, 0);
    runtime.dispose().unwrap();
    assert_eq!(runtime.snapshot().modules, 0);
}

#[test]
fn real_system_runtime_probe_and_supported_device_program_dispatch() {
    let path =
        std::env::var("KHAN_HIP_LIBRARY").unwrap_or_else(|_| "/usr/lib64/libamdhip64.so.7".into());
    let required = std::env::var_os("KHAN_REQUIRE_HIP_DEVICE").is_some();
    let mut runtime = match unsafe {
        HipRuntime::load(&path, HipOptions::experimental_code_object())
    } {
        Ok(runtime) => runtime,
        Err(error) => {
            assert!(
                !required,
                "required AMD device/runtime unavailable: {error}"
            );
            assert!(
                matches!(error.kind, ErrorKind::Unavailable | ErrorKind::Unsupported),
                "unexpected HIP runtime failure: {error}"
            );
            eprintln!(
                "HIP PROGRAM PROBE: no supported AMD dispatch; {error}; no program ran on AMD hardware"
            );
            return;
        }
    };
    let snapshot = runtime.snapshot();
    let architecture =
        AmdArchitecture::parse(snapshot.device_target.split(':').next().unwrap()).unwrap();
    let (_, nvptx) = amd_common::corpus()
        .into_iter()
        .find(|(name, _)| *name == "histogram-1000x17")
        .unwrap();
    let compiled = amd_corpus::port(&nvptx, architecture)
        .unwrap()
        .compile(amd_common::llc(), amd_common::lld())
        .unwrap();
    let kernels = runtime.load_program(&compiled).unwrap();
    let stream = runtime.create_stream().unwrap();
    let indices: Vec<u32> = (0..1000u32)
        .map(|i| i.wrapping_mul(2_654_435_761) % 17)
        .collect();
    let input = runtime.upload(GpuType::U32, &words(&indices)).unwrap();
    let bins = runtime.upload(GpuType::U32, &words(&[9; 17])).unwrap();
    runtime
        .run_program(stream, &compiled, &kernels, &[input], bins)
        .unwrap();
    let mut expected = [0u32; 17];
    for bin in &indices {
        expected[*bin as usize] += 1;
    }
    assert_eq!(unwords(&runtime.read(bins).unwrap()), expected);
    eprintln!(
        "HIP REAL AMD PROGRAM DISPATCH: target={} programSha256={}",
        snapshot.device_target,
        compiled.sha256()
    );
    runtime.free(input).unwrap();
    runtime.free(bins).unwrap();
    runtime.destroy_stream(stream).unwrap();
    runtime.dispose().unwrap();
    assert_eq!(counts(&runtime), (0, 0, 0, 0, 0));
}

#[test]
fn device_fault_keys_decode_by_fault_class_and_logical_key_space() {
    // Histogram: index faults over the logical lanes. Transpose: nonfinite source elements.
    // A key outside the key space, or any key from a program with no protocol, is an invalid
    // report. Every outcome invalidates the output and releases the job's private resources.
    for (name, element, input_len, output_len, class) in [
        (
            "histogram-1000x17",
            GpuType::U32,
            1000usize,
            17usize,
            FaultClass::IndexOutOfBounds,
        ),
        (
            "transpose-13x29",
            GpuType::F32,
            13 * 29,
            13 * 29,
            FaultClass::NonFinite,
        ),
    ] {
        let compiled = program(name);
        let (observed, keys) = compiled.program().fault().expect(name);
        assert_eq!(observed, class, "{name}");
        let fixture = Fixture::new();
        configure_program(&fixture, &compiled, 1);
        let mut runtime = fixture.runtime();
        let kernels = runtime.load_program(&compiled).unwrap();
        let stream = runtime.create_stream().unwrap();
        let input = runtime
            .upload(element, &words(&vec![0; input_len]))
            .unwrap();
        let output = runtime
            .upload(element, &words(&vec![0; output_len]))
            .unwrap();
        let base = counts(&runtime);
        for (key, kind, text) in [
            (
                keys - 1,
                if class == FaultClass::NonFinite {
                    ErrorKind::Numeric
                } else {
                    ErrorKind::Bounds
                },
                format!("logical index {};", keys - 1),
            ),
            (
                keys,
                ErrorKind::Invalid,
                "outside the logical key space".to_string(),
            ),
        ] {
            fixture.configure(32, 0);
            fixture.configure(11, key as i32 + 1);
            let failure = runtime
                .run_program(stream, &compiled, &kernels, &[input], output)
                .unwrap_err();
            assert_eq!(failure.kind, kind, "{name}: {failure}");
            assert!(failure.detail.contains(&text), "{name}: {failure}");
            assert_eq!(counts(&runtime), base, "{name}");
            assert!(!runtime.inspect(output).unwrap().validity);
            assert_eq!(runtime.snapshot().state, RuntimeState::Active);
            runtime.write(output, &words(&vec![0; output_len])).unwrap();
        }
        fixture.configure(11, 0);
        runtime
            .run_program(stream, &compiled, &kernels, &[input], output)
            .unwrap();
        runtime.dispose().unwrap();
        assert_eq!(counts(&runtime), (0, 0, 0, 0, 0));
    }
}
