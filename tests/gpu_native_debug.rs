//! Actual generated LLVM -> PTX -> cubin -> SASS source correlation.
//! The ignored hardware test is separate from tool-only evidence.
use khan::gpu::{self, NvidiaArchitecture, NvptxOptions};
use std::{fs, path::Path};

const SOURCE: &str = "# private-debug-source-marker\nkernel debug_add(inout y Buffer<u32>, a u32) {\n    y gpu.index\n    y gpu.index gpu.load\n    a gpu.add.wrap\n    gpu.store\n}\n";
fn checked() -> gpu::CheckedKernel {
    gpu::compile(SOURCE, &Default::default(), &Default::default()).unwrap()
}
fn artifact(architecture: NvidiaArchitecture) -> gpu::NvptxArtifact {
    gpu::emit_nvptx_debug(&checked(), &NvptxOptions { architecture }, SOURCE).unwrap()
}
fn image(architecture: NvidiaArchitecture) -> gpu::CompiledCubinArtifact {
    artifact(architecture)
        .compile_ptx(Path::new("llc"))
        .unwrap()
        .compile_cubin(Path::new("ptxas"))
        .unwrap()
}
struct PrivateDirectory(std::path::PathBuf);
impl PrivateDirectory {
    fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        for _ in 0..1000 {
            let path = std::env::temp_dir().join(format!(
                "khan-native-debug-tests-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("reserve test directory: {error}"),
            }
        }
        panic!("test directory collision budget");
    }
}
impl Drop for PrivateDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn checked_spans_bind_exact_source_llvm_target_and_unchanged_native_contract() {
    let checked = checked();
    let options = NvptxOptions {
        architecture: NvidiaArchitecture::Sm120,
    };
    let normal = gpu::emit_nvptx(&checked, &options).unwrap();
    let debug = gpu::emit_nvptx_debug(&checked, &options, SOURCE).unwrap();
    assert_eq!(normal.reflection(), debug.reflection());
    assert_eq!(normal.parameters(), debug.parameters());
    assert_eq!(normal.llc_args(), debug.llc_args());
    assert!(normal.debug_source().is_none());
    assert!(!normal.llvm_ir().contains("!DI"));
    assert!(!normal.llvm_ir().contains("private-debug-source-marker"));
    let source = debug.debug_source().unwrap();
    assert!(!source.filename().contains('/'));
    assert_eq!(source.source(), SOURCE.as_bytes());
    assert_eq!(source.locations().len(), checked.ir().operations.len());
    let map: serde_json::Value = serde_json::from_str(source.line_map()).unwrap();
    assert_eq!(
        map["sourceSha256"],
        khan::digest::sha256_hex(SOURCE.as_bytes())
    );
    assert_eq!(
        map["llvmSha256"],
        khan::digest::sha256_hex(debug.llvm_ir().as_bytes())
    );
    assert_eq!(map["architecture"], "sm_120");
    assert_eq!(map["ptxIsa"], "8.7");
    for location in source.locations() {
        assert_eq!(
            location.span,
            checked.ir().operations[location.operation].span
        );
        let prefix = &SOURCE[..location.span.start];
        assert_eq!(
            location.line as usize,
            prefix.bytes().filter(|b| *b == b'\n').count() + 1
        );
        assert_eq!(
            location.column as usize,
            prefix.rsplit('\n').next().unwrap().len() + 1
        );
        assert!(
            debug
                .llvm_ir()
                .contains(&format!("!dbg !{}", location.operation + 10))
        );
    }
    assert!(gpu::emit_nvptx_debug(&checked, &options, &format!("{SOURCE} ")).is_err());
    let direct_ir = gpu::verify(
        checked.ir().clone(),
        &Default::default(),
        &Default::default(),
    )
    .unwrap();
    assert!(gpu::emit_nvptx_debug(&direct_ir, &options, SOURCE).is_err());
}

#[test]
fn real_toolchain_preserves_private_lines_and_reports_actual_resources_on_all_base_targets() {
    for architecture in [
        NvidiaArchitecture::Sm70,
        NvidiaArchitecture::Sm80,
        NvidiaArchitecture::Sm90,
        NvidiaArchitecture::Sm120,
    ] {
        let artifact = artifact(architecture);
        let ptx = artifact.compile_ptx(Path::new("llc")).unwrap();
        assert!(
            ptx.ptx()
                .contains(artifact.debug_source().unwrap().filename())
        );
        assert!(ptx.ptx().contains(".loc"));
        assert!(ptx.tool_identity().version.contains("LLVM version 23.1.7"));
        let image = ptx.compile_cubin(Path::new("ptxas")).unwrap();
        image.validate_deployment_bytes(image.cubin()).unwrap();
        let resources = image.assembler_resources().unwrap();
        assert!(resources.registers > 0);
        assert!(
            image
                .assembler_report()
                .unwrap()
                .contains(&format!("Used {} registers", resources.registers))
        );
        let inspection = image.inspect_debug(Path::new("nvdisasm")).unwrap();
        assert!(
            inspection
                .sass()
                .contains(artifact.debug_source().unwrap().filename())
        );
        assert!(inspection.sass().contains("line "));
        let native: serde_json::Value = serde_json::from_str(&image.manifest()).unwrap();
        assert_eq!(native["debug"]["profile"], "native-lines-v1");
        assert_eq!(
            native["sourceSha256"],
            khan::digest::sha256_hex(SOURCE.as_bytes())
        );
        assert_eq!(native["llvmSha256"], ptx.llvm_sha256());
        println!(
            "{}: registers={}, stack={}, spill stores={}, spill loads={}",
            architecture.name(),
            resources.registers,
            resources.stack_frame_bytes,
            resources.spill_store_bytes,
            resources.spill_load_bytes
        );
    }
}

#[test]
fn source_map_preserves_crlf_tabs_and_utf8_byte_spans() {
    let source = "# private UTF-8 source: λ\r\nkernel debug_store(inout y Buffer<u32>) {\r\n\ty gpu.index\t1u32 gpu.store\r\n}\r\n";
    let checked = gpu::compile(source, &Default::default(), &Default::default()).unwrap();
    let artifact = gpu::emit_nvptx_debug(
        &checked,
        &NvptxOptions {
            architecture: NvidiaArchitecture::Sm120,
        },
        source,
    )
    .unwrap();
    let debug = artifact.debug_source().unwrap();
    assert_eq!(debug.source(), source.as_bytes());
    for location in debug.locations() {
        assert!(source.get(location.span.start..location.span.end).is_some());
        let prefix = &source[..location.span.start];
        assert_eq!(
            location.line as usize,
            prefix.bytes().filter(|byte| *byte == b'\n').count() + 1
        );
        assert_eq!(
            location.column as usize,
            prefix.rsplit('\n').next().unwrap().len() + 1
        );
    }
}

#[test]
fn native_private_bundles_reject_substituted_source_maps_target_schedule_and_inspection() {
    let image = image(NvidiaArchitecture::Sm120);
    let source = image.artifact().debug_source().unwrap();
    image
        .validate_debug_inputs(SOURCE.as_bytes(), source.line_map().as_bytes())
        .unwrap();
    for map in [
        source.line_map().replace("sm_120", "sm_80"),
        source.line_map().replace("\"start\":", "\"start\":1"),
        source
            .line_map()
            .replace("\"sourceSha256\":", "\"substitutedSourceSha256\":"),
    ] {
        assert!(
            image
                .validate_debug_inputs(SOURCE.as_bytes(), map.as_bytes())
                .is_err()
        );
    }
    assert!(
        image
            .validate_debug_inputs(
                format!("{SOURCE} ").as_bytes(),
                source.line_map().as_bytes()
            )
            .is_err()
    );
    let other_target = artifact(NvidiaArchitecture::Sm80);
    assert!(
        image
            .validate_debug_inputs(
                SOURCE.as_bytes(),
                other_target.debug_source().unwrap().line_map().as_bytes()
            )
            .is_err()
    );
    let different_schedule = gpu::compile(
        SOURCE,
        &Default::default(),
        &gpu::Schedule {
            workgroup_size: 128,
        },
    )
    .unwrap();
    let other_schedule = gpu::emit_nvptx_debug(
        &different_schedule,
        &NvptxOptions {
            architecture: NvidiaArchitecture::Sm120,
        },
        SOURCE,
    )
    .unwrap();
    assert!(
        image
            .validate_debug_inputs(
                SOURCE.as_bytes(),
                other_schedule.debug_source().unwrap().line_map().as_bytes()
            )
            .is_err()
    );
    let wrong_inspection = self::image(NvidiaArchitecture::Sm80)
        .inspect_debug(Path::new("nvdisasm"))
        .unwrap();
    let directory = PrivateDirectory::new();
    let output = directory.0.join("bundle");
    assert!(
        image
            .publish_debug_bundle(&output, &wrong_inspection)
            .is_err()
    );
    assert!(!output.exists());
    assert!(
        image
            .inspect_debug(Path::new("/nonexistent/khan-nvdisasm"))
            .is_err()
    );
}

#[test]
fn real_bundle_publication_is_new_only_private_and_hashes_every_evidence_stage() {
    let image = image(NvidiaArchitecture::Sm120);
    let inspection = image.inspect_debug(Path::new("nvdisasm")).unwrap();
    let directory = PrivateDirectory::new();
    let output = directory.0.join("bundle");
    image.publish_debug_bundle(&output, &inspection).unwrap();
    let receipt_bytes = fs::read(output.join("receipt.json")).unwrap();
    let receipt: serde_json::Value = serde_json::from_slice(&receipt_bytes).unwrap();
    for (field, file) in [
        ("lineMapSha256", "line-map.json"),
        ("sassSha256", "kernel.sass"),
        ("assemblerReportSha256", "ptxas-report.txt"),
    ] {
        assert_eq!(
            receipt[field],
            khan::digest::sha256_hex(&fs::read(output.join(file)).unwrap())
        );
    }
    for (field, file) in [
        ("llvmSha256", "kernel.ll"),
        ("ptxSha256", "kernel.ptx"),
        ("cubinSha256", "kernel.cubin"),
        ("reflectionSha256", "reflection.json"),
    ] {
        assert_eq!(
            receipt["image"][field],
            khan::digest::sha256_hex(&fs::read(output.join(file)).unwrap())
        );
    }
    let source = image.artifact().debug_source().unwrap();
    assert_eq!(
        fs::read(output.join(source.filename())).unwrap(),
        SOURCE.as_bytes()
    );
    assert_eq!(receipt["deviceExecution"], false);
    assert_eq!(receipt["profilerQualification"], false);
    assert!(image.publish_debug_bundle(&output, &inspection).is_err());
    assert_eq!(
        fs::read(output.join("receipt.json")).unwrap(),
        receipt_bytes
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&output).unwrap().permissions().mode() & 0o777,
            0o700
        );
        for entry in fs::read_dir(&output).unwrap() {
            assert_eq!(
                entry.unwrap().metadata().unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let alias = directory.0.join("alias");
        std::os::unix::fs::symlink(&output, &alias).unwrap();
        assert!(image.publish_debug_bundle(&alias, &inspection).is_err());
        assert_eq!(
            fs::read(output.join("receipt.json")).unwrap(),
            receipt_bytes
        );
    }
}

#[test]
fn ordinary_native_artifacts_do_not_emit_private_source_tables_or_debug_reports() {
    let normal = gpu::emit_nvptx(
        &checked(),
        &NvptxOptions {
            architecture: NvidiaArchitecture::Sm120,
        },
    )
    .unwrap();
    let ptx = normal.compile_ptx(Path::new("llc")).unwrap();
    assert!(!ptx.ptx().contains(".file\t") && !ptx.ptx().contains(".file "));
    assert!(!ptx.ptx().contains("private-debug-source-marker"));
    assert!(!ptx.ptx().contains("khan-native-debug-tests"));
    let image = ptx.compile_cubin(Path::new("ptxas")).unwrap();
    assert!(image.assembler_resources().is_none());
    assert!(image.assembler_report().is_none());
    let manifest: serde_json::Value = serde_json::from_str(&image.manifest()).unwrap();
    assert!(manifest.get("debug").is_none());
    assert!(image.inspect_debug(Path::new("nvdisasm")).is_err());
    assert!(
        image
            .validate_debug_inputs(SOURCE.as_bytes(), b"{}")
            .is_err()
    );
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1; not a profiler test"]
fn sm120_debug_native_aot_executes_same_sealed_image_without_ptx_jit() {
    use khan::cuda::{CudaOptions, CudaRuntime};
    assert_eq!(std::env::var("CUDA_DISABLE_PTX_JIT").as_deref(), Ok("1"));
    assert_ne!(std::env::var("CUDA_FORCE_PTX_JIT").as_deref(), Ok("1"));
    let image = image(NvidiaArchitecture::Sm120);
    let inspection = image.inspect_debug(Path::new("nvdisasm")).unwrap();
    if let Some(destination) = std::env::var_os("KHAN_NATIVE_DEBUG_BUNDLE") {
        image
            .publish_debug_bundle(Path::new(&destination), &inspection)
            .unwrap();
    }
    let mut runtime =
        unsafe { CudaRuntime::load("libcuda.so.1", CudaOptions::native_aot()) }.unwrap();
    assert_eq!(runtime.snapshot().compute_capability, (12, 0));
    let kernel = runtime.load_native_kernel(&image).unwrap();
    let stream = runtime.create_stream().unwrap();
    let input = (0..257u32)
        .flat_map(|value| value.to_le_bytes())
        .collect::<Vec<_>>();
    let buffer = runtime.upload(gpu::GpuType::U32, &input).unwrap();
    let job = runtime
        .submit(kernel, stream, &[buffer], &[gpu::Scalar::U32(7)], 257, None)
        .unwrap();
    let result = runtime.wait(job).unwrap();
    assert_eq!(result.cubin_sha256.as_deref(), Some(image.cubin_sha256()));
    assert_eq!(
        result.outputs[0].bytes,
        (0..257u32)
            .flat_map(|value| (value + 7).to_le_bytes())
            .collect::<Vec<_>>()
    );
    assert!(
        inspection
            .sass()
            .contains(image.artifact().debug_source().unwrap().filename())
    );
    runtime.free(buffer).unwrap();
    runtime.destroy_stream(stream).unwrap();
    runtime.dispose().unwrap();
    assert_eq!(runtime.snapshot().allocated_bytes, 0);
    assert_eq!(runtime.snapshot().pending_jobs, 0);
    println!("debug native-only image: {}", image.manifest());
}
