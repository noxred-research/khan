//! Real LLVM/ptxas images; no fixture driver or copied kernel evaluator.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use khan::{
    cuda::{CudaOptions, CudaRuntime, ErrorKind, FiniteDomain},
    gpu::{self, CudaImagePackage, NvidiaArchitecture, NvptxOptions},
};
use std::path::Path;
const INTEGER: &str = include_str!("native_images/integer.khan");
const FLOAT: &str = include_str!("native_images/float.khan");
fn artifact(source: &str, architecture: NvidiaArchitecture, block: u32) -> gpu::NvptxArtifact {
    let checked = gpu::compile(
        source,
        &Default::default(),
        &gpu::Schedule {
            workgroup_size: block,
        },
    )
    .unwrap();
    gpu::emit_nvptx(&checked, &NvptxOptions { architecture }).unwrap()
}
fn compile(source: &str, architecture: NvidiaArchitecture) -> gpu::CompiledCubinArtifact {
    artifact(source, architecture, 64)
        .compile_ptx(Path::new("llc"))
        .unwrap()
        .compile_cubin(Path::new("ptxas"))
        .unwrap()
}
#[test]
fn actual_native_images_reject_changed_deployment_bytes_and_contracts() {
    let image = compile(INTEGER, NvidiaArchitecture::Sm120);
    image.validate_deployment_bytes(image.cubin()).unwrap();
    let mut changed = image.cubin().to_vec();
    let last = changed.len() - 1;
    changed[last] ^= 1;
    assert!(image.validate_deployment_bytes(&changed).is_err());
    assert!(
        image
            .validate_deployment_bytes(&image.cubin()[..63])
            .is_err()
    );
    let package = CudaImagePackage::new(vec![image]).unwrap();
    let expected = artifact(INTEGER, NvidiaArchitecture::Sm120, 64);
    assert_eq!(
        package
            .select((12, 0), &expected)
            .unwrap()
            .artifact()
            .architecture(),
        NvidiaArchitecture::Sm120
    );
    assert!(
        package.select((13, 0), &expected).is_err(),
        "native images cannot cross major architectures"
    );
    assert!(package.select((9, 0), &expected).is_err());
    assert!(
        package
            .select(
                (12, 0),
                &artifact(&format!("{INTEGER} "), NvidiaArchitecture::Sm120, 64)
            )
            .is_err(),
        "exact source identity survives optimized byte equivalence"
    );
    assert!(
        package
            .select((12, 0), &artifact(INTEGER, NvidiaArchitecture::Sm120, 128))
            .is_err(),
        "schedule mismatch must fail before load"
    );
    assert!(
        package
            .select((12, 0), &artifact(FLOAT, NvidiaArchitecture::Sm120, 64))
            .is_err()
    );
    for name in ["sm_120a", "sm_120f", "sm_121a", "sm_121f"] {
        assert!(
            NvidiaArchitecture::parse(name).is_err(),
            "feature tiers must not map to base: {name}"
        );
    }
}
#[test]
fn real_native_package_selection_is_order_independent_and_has_no_jit_fallback() {
    let sm80 = compile(INTEGER, NvidiaArchitecture::Sm80);
    let sm120 = compile(INTEGER, NvidiaArchitecture::Sm120);
    let first = CudaImagePackage::new(vec![sm120.clone(), sm80.clone()]).unwrap();
    let second = CudaImagePackage::new(vec![sm80.clone(), sm120.clone()]).unwrap();
    let expected = artifact(INTEGER, NvidiaArchitecture::Sm120, 64);
    assert_eq!(
        first.select((12, 0), &expected).unwrap().cubin_sha256(),
        second.select((12, 0), &expected).unwrap().cubin_sha256()
    );
    assert_eq!(
        first
            .select((8, 6), &expected)
            .unwrap()
            .artifact()
            .architecture(),
        NvidiaArchitecture::Sm80
    );
    assert!(first.select((8, 0), &expected).is_ok());
    assert!(first.select((9, 0), &expected).is_err());
    assert!(CudaImagePackage::new(vec![sm120.clone(), sm120]).is_err());
    assert!(CudaImagePackage::new(vec![]).is_err());
    assert!(CudaImagePackage::new(vec![sm80, compile(FLOAT, NvidiaArchitecture::Sm120)]).is_err());
}
#[test]
fn byte_identical_native_code_does_not_erase_type_and_domain_identity() {
    let integer = compile(
        "kernel copy(inout y Buffer<u32>){y gpu.index y gpu.index gpu.load gpu.store}",
        NvidiaArchitecture::Sm120,
    );
    let float = compile(
        "kernel copy(inout y Buffer<f32>){y gpu.index y gpu.index gpu.load gpu.store}",
        NvidiaArchitecture::Sm120,
    );
    assert_eq!(integer.ptx_sha256(), float.ptx_sha256());
    assert_ne!(integer.contract_sha256(), float.contract_sha256());
    assert!(CudaImagePackage::new(vec![integer, float]).is_err());
}
#[test]
fn native_aot_option_reaches_driver_without_requesting_jit() {
    let error = unsafe {
        CudaRuntime::load(
            "/nonexistent/khan-native-cuda-driver.so",
            CudaOptions::native_aot(),
        )
    }
    .err()
    .unwrap();
    assert_eq!(error.kind, ErrorKind::Unavailable);
}

/// Run only on an sm_120 NVIDIA GPU (compute capability 12.0; the receipt records the device). Missing tools/device are hard failures.
/// Parent command: CUDA_DISABLE_PTX_JIT=1 cargo test -p khan --test cuda_native_images sm120_native_aot_integer_and_float -- --ignored --nocapture
#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_native_aot_integer_and_float() {
    assert_eq!(std::env::var("CUDA_DISABLE_PTX_JIT").as_deref(), Ok("1"));
    assert_ne!(std::env::var("CUDA_FORCE_PTX_JIT").as_deref(), Ok("1"));
    let mut runtime =
        unsafe { CudaRuntime::load("libcuda.so.1", CudaOptions::native_aot()) }.unwrap();
    assert_eq!(runtime.snapshot().compute_capability, (12, 0));
    let wrong_major = compile(INTEGER, NvidiaArchitecture::Sm80);
    assert_eq!(
        runtime.load_native_kernel(&wrong_major).unwrap_err().kind,
        ErrorKind::Unsupported
    );
    assert_eq!(runtime.snapshot().modules, 0);
    let integer = compile(INTEGER, NvidiaArchitecture::Sm120);
    let float = compile(FLOAT, NvidiaArchitecture::Sm120);
    let ptx = artifact(INTEGER, NvidiaArchitecture::Sm120, 64)
        .compile_ptx(Path::new("llc"))
        .unwrap();
    assert_eq!(
        runtime.load_kernel(&ptx).unwrap_err().kind,
        ErrorKind::Unsupported
    );
    let package = CudaImagePackage::new(vec![integer.clone()]).unwrap();
    let integer_kernel = runtime
        .load_native_package(&package, integer.artifact())
        .unwrap();
    let float_kernel = runtime.load_native_kernel(&float).unwrap();
    let stream = runtime.create_stream().unwrap();
    for length in [1u32, 65, 257] {
        let input: Vec<u32> = (0..length).map(|i| u32::MAX.wrapping_sub(i * 3)).collect();
        let bytes: Vec<u8> = input.iter().flat_map(|v| v.to_le_bytes()).collect();
        let buffer = runtime.upload(gpu::GpuType::U32, &bytes).unwrap();
        let job = runtime
            .submit(
                integer_kernel,
                stream,
                &[buffer],
                &[gpu::Scalar::U32(7)],
                length,
                None,
            )
            .unwrap();
        assert_eq!(runtime.free(buffer).unwrap_err().kind, ErrorKind::Lease);
        assert_eq!(
            runtime.write(buffer, &bytes).unwrap_err().kind,
            ErrorKind::Lease
        );
        let output = runtime.wait(job).unwrap();
        assert_eq!(output.cubin_sha256.as_deref(), Some(integer.cubin_sha256()));
        assert_eq!(output.ptx_sha256, integer.ptx_sha256());
        let expected: Vec<u8> = input
            .iter()
            .flat_map(|v| v.wrapping_add(7).to_le_bytes())
            .collect();
        assert_eq!(output.outputs[0].bytes, expected);
        assert_eq!(runtime.read(buffer).unwrap(), expected);
        runtime.free(buffer).unwrap();

        let x: Vec<f32> = (0..length).map(|i| i as f32 * 0.25 - 16.0).collect();
        let y: Vec<f32> = (0..length).map(|i| i as f32 * 0.5 + 2.0).collect();
        let x_bytes: Vec<u8> = x.iter().flat_map(|v| v.to_le_bytes()).collect();
        let y_bytes: Vec<u8> = y.iter().flat_map(|v| v.to_le_bytes()).collect();
        let xb = runtime.upload(gpu::GpuType::F32, &x_bytes).unwrap();
        let yb = runtime.upload(gpu::GpuType::F32, &y_bytes).unwrap();
        assert_eq!(
            runtime
                .submit(
                    float_kernel,
                    stream,
                    &[xb, yb],
                    &[gpu::Scalar::F32(2.0)],
                    length,
                    None
                )
                .unwrap_err()
                .kind,
            ErrorKind::Numeric
        );
        let job = runtime
            .submit(
                float_kernel,
                stream,
                &[xb, yb],
                &[gpu::Scalar::F32(2.0)],
                length,
                Some(FiniteDomain::CallerAssumedFinite),
            )
            .unwrap();
        assert_eq!(runtime.free(xb).unwrap_err().kind, ErrorKind::Lease);
        assert_eq!(runtime.free(yb).unwrap_err().kind, ErrorKind::Lease);
        let output = runtime.wait(job).unwrap();
        let expected: Vec<u8> = x
            .iter()
            .zip(&y)
            .flat_map(|(x, y)| (2.0 * x + y).to_le_bytes())
            .collect();
        assert_eq!(output.outputs[0].bytes, expected);
        assert_eq!(runtime.read(yb).unwrap(), expected);
        assert_eq!(output.cubin_sha256.as_deref(), Some(float.cubin_sha256()));
        runtime.free(xb).unwrap();
        runtime.free(yb).unwrap();
    }
    runtime.destroy_stream(stream).unwrap();
    println!("native integer: {}", integer.manifest());
    println!("native float: {}", float.manifest());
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
    println!("sm_120 native-only completion: {final_state:?}");
}

struct NativeCliTemp(std::path::PathBuf);
impl NativeCliTemp {
    fn new() -> Self {
        use std::os::unix::fs::DirBuilderExt;
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "khan-native-cuda-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .unwrap();
        Self(path)
    }
    fn build(&self, source: &Path, output: &Path, emission: &str) -> std::process::Output {
        std::process::Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("build")
            .arg(source)
            .args([
                "--target",
                "nvptx64",
                "--gpu-arch",
                "sm_120",
                "--emit",
                emission,
                "-o",
            ])
            .arg(output)
            .output()
            .unwrap()
    }
}
impl Drop for NativeCliTemp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
#[test]
fn actual_cli_same_stem_ptx_and_llvm_cannot_replace_native_contract_or_receipt() {
    use std::fs;
    let temp = NativeCliTemp::new();
    let source_a = temp.0.join("source-a.kh");
    let source_b = temp.0.join("source-b.kh");
    fs::write(&source_a, INTEGER).unwrap();
    fs::write(&source_b, FLOAT).unwrap();
    let output = temp.0.join("shared.cubin");
    let built = temp.build(&source_a, &output, "cubin");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let native = fs::read(&output).unwrap();
    let reflection_path = output.with_extension("nv.cubin.reflect.json");
    let receipt_path = output.with_extension("nv.cubin.json");
    let reflection = fs::read(&reflection_path).unwrap();
    let receipt = fs::read(&receipt_path).unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(&receipt).unwrap();
    let native_contract: serde_json::Value = serde_json::from_slice(&reflection).unwrap();
    assert_eq!(manifest["cubinSha256"], khan::digest::sha256_hex(&native));
    assert_eq!(
        manifest["sourceSha256"],
        khan::digest::sha256_hex(INTEGER.as_bytes())
    );
    assert_eq!(
        manifest["reflectionSha256"],
        khan::digest::sha256_hex(&reflection)
    );
    assert_eq!(manifest["reflection"], native_contract);
    for (emission, extension) in [("ptx", "ptx"), ("llvm", "ll")] {
        let built = temp.build(&source_b, &output.with_extension(extension), emission);
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let other_contract: serde_json::Value =
            serde_json::from_slice(&fs::read(output.with_extension("nv.reflect.json")).unwrap())
                .unwrap();
        assert_ne!(
            other_contract, native_contract,
            "different source must have different checked bindings"
        );
        assert_eq!(fs::read(&output).unwrap(), native);
        assert_eq!(fs::read(&reflection_path).unwrap(), reflection);
        assert_eq!(fs::read(&receipt_path).unwrap(), receipt);
    }
    let rejected = temp.build(&source_a, &output, "cubin");
    assert!(!rejected.status.success());
    assert_eq!(fs::read(&output).unwrap(), native);
    assert_eq!(fs::read(&reflection_path).unwrap(), reflection);
    assert_eq!(fs::read(&receipt_path).unwrap(), receipt);
}
#[test]
fn actual_native_cli_denies_source_and_hardlinked_sidecar_outputs_without_mutation() {
    use std::fs;
    let temp = NativeCliTemp::new();
    let source = temp.0.join("source.kh");
    fs::write(&source, INTEGER).unwrap();
    let source_alias = temp.0.join("source-alias.cubin");
    fs::hard_link(&source, &source_alias).unwrap();
    let denied = temp.build(&source, &source_alias, "cubin");
    assert!(!denied.status.success());
    assert_eq!(fs::read(&source_alias).unwrap(), INTEGER.as_bytes());
    for (stem, suffix) in [
        ("reflection", "nv.cubin.reflect.json"),
        ("receipt", "nv.cubin.json"),
    ] {
        let output = temp.0.join(format!("{stem}.cubin"));
        let sidecar = output.with_extension(suffix);
        fs::hard_link(&source, &sidecar).unwrap();
        let denied = temp.build(&source, &output, "cubin");
        assert!(!denied.status.success());
        assert!(!output.exists());
        assert_eq!(fs::read(&sidecar).unwrap(), INTEGER.as_bytes());
    }
    assert_eq!(fs::read(&source).unwrap(), INTEGER.as_bytes());
}
