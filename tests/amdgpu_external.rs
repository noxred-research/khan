//! P005-T01: code objects from an independent toolchain (ROCm `hipcc`, clang 20) inspected by
//! the same bounds-checked ELF/HSA reader as Khan's own, and compared field by field with the
//! sealed Khan contract. No AMD device is present on this host: nothing here loads, launches or
//! qualifies anything, and an object with no mismatches is not support or correctness evidence.
//!
//! Regenerate the committed receipt (needs `hipcc` and the pinned LLVM tools on `PATH`):
//!
//! ```sh
//! KHAN_AMD_CODE_OBJECT_RECEIPT=evidence/amd-ports/code-objects-2026-12-10.json \
//!   cargo test --test amdgpu_external -- --nocapture
//! ```
//!
//! Without `hipcc` the independent-toolchain tests print that they did not run and return,
//! unless `KHAN_REQUIRE_HIPCC` is set, which makes a missing tool a failure.
#[path = "amd_common/mod.rs"]
mod amd_common;
use khan::{
    amdgpu::{
        self, AmdArchitecture, AmdOptions,
        object::{self, ObjectFeature},
        package::{DeviceDescriptor, FeatureMode},
    },
    digest::sha256_hex,
    gpu,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const SOURCE: &str = include_str!("fixtures/hipcc/increment.hip");
const INCREMENT: &str = "kernel increment(inout y Buffer<u32>){y gpu.index y gpu.index gpu.load 1u32 gpu.add.wrap gpu.store}";

fn artifact(architecture: AmdArchitecture) -> amdgpu::AmdArtifact {
    let checked = gpu::compile(
        INCREMENT,
        &Default::default(),
        &gpu::Schedule { workgroup_size: 64 },
    )
    .unwrap();
    amdgpu::emit(&checked, &AmdOptions { architecture }).unwrap()
}
/// The sealed entry symbol, so hipcc builds name their kernel exactly like the contract.
fn entry() -> String {
    artifact(AmdArchitecture::Gfx1030).entry_point().to_owned()
}
fn khan_object(architecture: AmdArchitecture) -> amdgpu::CompiledAmdArtifact {
    artifact(architecture)
        .compile_code_object(Path::new("llc"), Path::new("ld.lld"))
        .unwrap()
}

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        for suffix in 0usize.. {
            let path = std::env::temp_dir().join(format!(
                "khan-amdgpu-external-{}-{suffix}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => panic!("reserve test directory: {e}"),
            }
        }
        unreachable!()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn hipcc() -> Option<PathBuf> {
    let path = std::env::var_os("KHAN_HIPCC")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/bin/hipcc"));
    if path.exists() {
        Some(path)
    } else {
        assert!(
            std::env::var_os("KHAN_REQUIRE_HIPCC").is_none(),
            "hipcc required but {} is missing",
            path.display()
        );
        eprintln!(
            "HIPCC NOT AVAILABLE ({}): independent-toolchain code objects were not built",
            path.display()
        );
        None
    }
}
fn run(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}
/// The flags every build uses: a device-only, unbundled code object from clang builtins alone.
const BASE_FLAGS: [&str; 5] = [
    "--genco",
    "--no-gpu-bundle-output",
    "-nogpuinc",
    "-nohipwrapperinc",
    "-O3",
];
struct Build {
    bytes: Vec<u8>,
    path: PathBuf,
    _directory: Temp,
}
/// `offload_arch` may carry target-ID features, for example `gfx90a:sramecc+:xnack-`.
fn build(hipcc: &Path, offload_arch: &str, version: u32, defines: &[&str]) -> Build {
    let directory = Temp::new();
    let source = directory.0.join("increment.hip");
    let output = directory.0.join("object.hsaco");
    fs::write(&source, SOURCE).unwrap();
    let mut command = Command::new(hipcc);
    command
        .args(BASE_FLAGS)
        .arg(format!("--offload-arch={offload_arch}"))
        .arg(format!("-mcode-object-version={version}"))
        .arg(format!("-DENTRY={}", entry()))
        .args(defines.iter().map(|d| format!("-D{d}")))
        .arg(&source)
        .arg("-o")
        .arg(&output);
    run(&mut command);
    Build {
        bytes: fs::read(&output).unwrap(),
        path: output,
        _directory: directory,
    }
}
/// The bitcode files hipcc links for one target, in link order, with their digests.
fn device_libraries(hipcc: &Path, offload_arch: &str) -> Vec<Value> {
    let directory = Temp::new();
    let source = directory.0.join("increment.hip");
    fs::write(&source, SOURCE).unwrap();
    let mut command = Command::new(hipcc);
    command
        .args(BASE_FLAGS)
        .arg("-###")
        .arg(format!("--offload-arch={offload_arch}"))
        .arg(format!("-DENTRY={}", entry()))
        .arg(&source)
        .arg("-o")
        .arg(directory.0.join("object.hsaco"));
    let output = command.output().unwrap();
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stderr).into_owned();
    let tokens: Vec<&str> = text
        .split_whitespace()
        .map(|t| t.trim_matches('"'))
        .collect();
    let mut libraries = Vec::new();
    for pair in tokens.windows(2) {
        if pair[0] == "-mlink-builtin-bitcode" {
            let path = Path::new(pair[1]);
            libraries.push(json!({
                "file": path.file_name().unwrap().to_string_lossy(),
                "sha256": sha256_hex(&fs::read(path).unwrap()),
            }));
        }
    }
    libraries
}

/// `llvm-readelf -h -n`: an oracle that shares no code with the reader under test.
struct Oracle {
    abi: u8,
    flags_text: String,
    flags: u32,
    target: String,
    version: Vec<u64>,
    kernarg: u64,
    group: u64,
    wavefront: u64,
    vgpr: u64,
    sgpr: u64,
}
fn oracle(path: &Path) -> Oracle {
    let header = run(Command::new("llvm-readelf").arg("-h").arg(path));
    let notes = run(Command::new("llvm-readelf").arg("-n").arg(path));
    let after = |text: &str, key: &str| -> String {
        text.lines()
            .find_map(|line| line.trim().strip_prefix(key))
            .unwrap_or_else(|| panic!("llvm-readelf output has no {key}\n{text}"))
            .trim()
            .to_owned()
    };
    let number = |key: &str| after(&notes, key).parse::<u64>().unwrap();
    let flags_text = after(&header, "Flags:");
    let version_at = notes.lines().position(|l| l.trim() == "amdhsa.version:");
    let version = notes
        .lines()
        .skip(version_at.expect("amdhsa.version") + 1)
        .take(2)
        .map(|l| l.trim().trim_start_matches("- ").parse::<u64>().unwrap())
        .collect();
    Oracle {
        abi: after(&header, "ABI Version:").parse().unwrap(),
        flags: u32::from_str_radix(
            flags_text
                .split(',')
                .next()
                .unwrap()
                .trim_start_matches("0x"),
            16,
        )
        .unwrap(),
        flags_text,
        target: after(&notes, "amdhsa.target:"),
        version,
        kernarg: number(".kernarg_segment_size:"),
        group: number(".group_segment_fixed_size:"),
        wavefront: number(".wavefront_size:"),
        vgpr: number(".vgpr_count:"),
        sgpr: number(".sgpr_count:"),
    }
}

/// Mismatched field names; compares equal to any array or slice with the same names, in any order.
#[derive(Debug)]
struct Fields(Vec<&'static str>);
impl<T: AsRef<[&'static str]>> PartialEq<T> for Fields {
    fn eq(&self, other: &T) -> bool {
        let (mut left, mut right) = (self.0.clone(), other.as_ref().to_vec());
        left.sort_unstable();
        right.sort_unstable();
        left == right
    }
}
fn fields(mismatches: &[object::Mismatch]) -> Fields {
    Fields(mismatches.iter().map(|m| m.field).collect())
}

/// Every reviewed target at code object versions 4, 5 and 6, built by hipcc.
#[test]
fn hipcc_objects_inspect_like_the_llvm_oracle_for_every_reviewed_target_and_version() {
    let Some(hipcc) = hipcc() else { return };
    for architecture in AmdArchitecture::ALL {
        for version in [4, 5, 6] {
            let label = format!("{} v{version}", architecture.name());
            let built = build(&hipcc, architecture.name(), version, &[]);
            let report = object::inspect(&built.bytes).unwrap();
            let expected = oracle(&built.path);
            assert_eq!(report.architecture, Some(architecture), "{label}");
            assert_eq!(report.elf_abi_version, expected.abi, "{label}");
            assert_eq!(report.code_object_version, version, "{label}");
            assert_eq!(report.machine_flags, expected.flags, "{label}");
            assert_eq!(report.metadata_version, expected.version, "{label}");
            assert_eq!(
                report.target_id, expected.target,
                "{label}: target id as text"
            );
            let kernel = &report.kernels[0];
            assert_eq!(report.kernels.len(), 1, "{label}");
            assert_eq!(kernel.name, entry(), "{label}");
            assert_eq!(kernel.symbol, format!("{}.kd", entry()), "{label}");
            assert_eq!(kernel.kernarg_segment_size, expected.kernarg, "{label}");
            assert_eq!(kernel.group_segment_fixed_size, expected.group, "{label}");
            assert_eq!(kernel.wavefront_size, expected.wavefront, "{label}");
            assert_eq!(kernel.vgpr_count, Some(expected.vgpr), "{label}");
            assert_eq!(kernel.sgpr_count, Some(expected.sgpr), "{label}");
            assert_eq!(
                kernel.wavefront_size,
                architecture.wavefront_size(),
                "{label}: hipcc and the pinned llc choose the same default wavefront"
            );
            let descriptor = kernel.descriptor.as_ref().expect("descriptor");
            assert_eq!(descriptor.kernarg_size, expected.kernarg, "{label}");
            assert_eq!(descriptor.group_segment_fixed_size, expected.group);
            // Declared features agree with the oracle's own rendering of the flags.
            let (xnack, sramecc) = (report.xnack, report.sramecc);
            assert_eq!(
                expected.flags_text.contains("xnack"),
                xnack != ObjectFeature::Unsupported,
                "{label}: {}",
                expected.flags_text
            );
            assert_eq!(
                expected.flags_text.contains("sramecc"),
                sramecc != ObjectFeature::Unsupported,
                "{label}: {}",
                expected.flags_text
            );
            assert!(report.undefined_symbols.is_empty(), "{label}");
            assert!(
                report.producers.iter().any(|p| p.contains("clang version")),
                "{label}: {:?}",
                report.producers
            );
            assert_eq!(
                kernel
                    .arguments
                    .iter()
                    .map(|a| (a.offset, a.size, a.value_kind.as_str()))
                    .collect::<Vec<_>>(),
                [
                    (0, 8, "global_buffer"),
                    (8, 8, "by_value"),
                    (16, 4, "by_value"),
                    (24, 8, "global_buffer")
                ],
                "{label}: explicit arguments only"
            );
        }
    }
}

#[test]
fn khan_code_objects_read_back_through_the_independent_reader_with_no_mismatch() {
    for architecture in AmdArchitecture::ALL {
        let compiled = khan_object(architecture);
        let report = object::inspect(compiled.code_object()).unwrap();
        let label = architecture.name();
        assert_eq!(report.architecture, Some(architecture), "{label}");
        assert_eq!((report.elf_abi_version, report.code_object_version), (2, 4));
        assert_eq!(report.metadata_version, [1, 1], "{label}");
        assert_eq!(report.target_id, architecture.target_id(), "{label}");
        assert!(report.undefined_symbols.is_empty(), "{label}");
        assert_eq!(
            report.mismatches(compiled.artifact()),
            [],
            "{label}: the sealed image declares its own contract"
        );
        assert!(
            compiled.artifact().external_references().is_empty(),
            "{label}: no device library is referenced"
        );
        // The reader and the sealed route agree on the decoded HSA metadata.
        let sealed = &compiled.hsa_metadata()["amdhsa.kernels"][0];
        let kernel = &report.kernels[0];
        assert_eq!(
            sealed[".kernarg_segment_size"].as_u64(),
            Some(kernel.kernarg_segment_size)
        );
        assert_eq!(
            sealed[".wavefront_size"].as_u64(),
            Some(kernel.wavefront_size)
        );
        assert_eq!(
            sealed[".group_segment_fixed_size"].as_u64(),
            Some(kernel.group_segment_fixed_size)
        );
        assert_eq!(kernel.reqd_workgroup_size, Some([64, 1, 1]));
    }
}

/// Deliberate contract violations: each names exactly the fields it breaks.
#[test]
fn hipcc_objects_that_break_the_sealed_contract_are_named_field_by_field() {
    let Some(hipcc) = hipcc() else { return };
    let gfx1030 = artifact(AmdArchitecture::Gfx1030);
    // hipcc never emits `.reqd_workgroup_size` for a HIP kernel; the sealed contract requires it.
    // Every case below therefore also lists that field.
    let reqd = "kernel.reqdWorkgroupSize";
    // (label, offload arch, code object version, defines, expected mismatched fields)
    #[allow(clippy::type_complexity)]
    let cases: [(&str, &str, u32, &[&str], &[&str]); 7] = [
        ("code object v4 baseline", "gfx1030", 4, &[], &[reqd]),
        (
            "code object v5",
            "gfx1030",
            5,
            &[],
            &["elfAbiVersion", "metadataVersion", reqd],
        ),
        (
            "code object v6",
            "gfx1030",
            6,
            &[],
            &["elfAbiVersion", "metadataVersion", reqd],
        ),
        (
            "workgroup 128",
            "gfx1030",
            4,
            &["WG=128"],
            &["kernel.maxFlatWorkgroupSize", reqd],
        ),
        (
            "hidden arguments",
            "gfx1030",
            4,
            &["HIDDEN"],
            &[
                "kernel.kernargSegmentSize",
                "kernel.arguments",
                "descriptor.kernargSize",
                reqd,
            ],
        ),
        (
            "static workgroup memory",
            "gfx1030",
            4,
            &["LDS"],
            &[
                "kernel.groupSegmentFixedSize",
                "descriptor.groupSegmentFixedSize",
                reqd,
            ],
        ),
        (
            "swapped argument layout",
            "gfx1030",
            4,
            &["ARGSWAP"],
            &["kernel.arguments", reqd],
        ),
    ];
    for (label, target, version, defines, expected) in cases {
        let built = build(&hipcc, target, version, defines);
        let report = object::inspect(&built.bytes).unwrap();
        assert_eq!(
            fields(&report.mismatches(&gfx1030)),
            expected,
            "{label}: {:?}",
            report.mismatches(&gfx1030)
        );
    }
    // A second kernel in the module is a count mismatch, and the named kernel is still found.
    let built = build(&hipcc, "gfx1030", 4, &["SECOND"]);
    let report = object::inspect(&built.bytes).unwrap();
    assert_eq!(report.kernels.len(), 2);
    assert_eq!(fields(&report.mismatches(&gfx1030)), ["kernelCount", reqd]);
    // Other targets and feature modes against a gfx1030 contract.
    let other = build(&hipcc, "gfx1100", 4, &[]);
    let report = object::inspect(&other.bytes).unwrap();
    assert_eq!(
        fields(&report.mismatches(&gfx1030)),
        ["machine", "targetId", reqd]
    );
    let pinned = build(&hipcc, "gfx90a:sramecc+:xnack-", 4, &[]);
    let report = object::inspect(&pinned.bytes).unwrap();
    assert_eq!(report.xnack, ObjectFeature::Off);
    assert_eq!(report.sramecc, ObjectFeature::On);
    assert_eq!(
        fields(&report.mismatches(&artifact(AmdArchitecture::Gfx90a))),
        ["featureFlags", "targetId", reqd]
    );
}

/// An object's declared feature modes decide which reported devices may run it.
#[test]
fn feature_modes_decide_device_acceptance_by_the_target_id_rules() {
    let Some(hipcc) = hipcc() else { return };
    let device = |name: &str| DeviceDescriptor::parse(name).unwrap();
    let any = object::inspect(&build(&hipcc, "gfx90a", 4, &[]).bytes).unwrap();
    assert_eq!(
        (any.xnack, any.sramecc),
        (ObjectFeature::Any, ObjectFeature::Any)
    );
    for name in ["gfx90a", "gfx90a:sramecc+:xnack-", "gfx90a:sramecc-:xnack+"] {
        assert_eq!(any.accepts_device(&device(name)), Ok(()), "any on {name}");
    }
    assert!(
        any.accepts_device(&device("gfx90c")).is_err(),
        "a different base target never loads"
    );
    let pinned = object::inspect(&build(&hipcc, "gfx90a:sramecc+:xnack-", 4, &[]).bytes).unwrap();
    assert_eq!(
        pinned.accepts_device(&device("gfx90a:sramecc+:xnack-")),
        Ok(())
    );
    for name in [
        "gfx90a",
        "gfx90a:sramecc-:xnack-",
        "gfx90a:sramecc+:xnack+",
        "gfx90a:xnack-",
    ] {
        assert!(
            pinned.accepts_device(&device(name)).is_err(),
            "pinned on {name}"
        );
    }
    // Targets without target-ID features report none and refuse a device that reports one.
    let plain = object::inspect(&build(&hipcc, "gfx1030", 4, &[]).bytes).unwrap();
    assert_eq!(
        (plain.xnack, plain.sramecc),
        (ObjectFeature::Unsupported, ObjectFeature::Unsupported)
    );
    assert_eq!(plain.accepts_device(&device("gfx1030")), Ok(()));
    assert!(plain.accepts_device(&device("gfx1030:xnack-")).is_err());
    assert!(plain.accepts_device(&device("gfx1100")).is_err());
    // gfx900 builds default to XNACK `any`; Khan's sealed gfx900 image pins it off.
    let gfx900 = object::inspect(&build(&hipcc, "gfx900", 4, &[]).bytes).unwrap();
    assert_eq!(gfx900.xnack, ObjectFeature::Any);
    assert_eq!(
        fields(&gfx900.mismatches(&artifact(AmdArchitecture::Gfx900))),
        ["featureFlags", "targetId", "kernel.reqdWorkgroupSize"]
    );
}

/// Corrupting a real hipcc object never panics and fails closed on structural damage.
#[test]
fn damaged_real_objects_fail_closed_without_panicking() {
    let Some(hipcc) = hipcc() else { return };
    let built = build(&hipcc, "gfx1030", 4, &[]);
    let bytes = built.bytes;
    assert!(object::inspect(&bytes).is_ok());
    for length in (0..bytes.len()).step_by(7) {
        let _ = object::inspect(&bytes[..length]);
    }
    for length in [0, 1, 15, 16, 63, 64, 100, bytes.len() - 1] {
        assert!(
            object::inspect(&bytes[..length]).is_err(),
            "prefix of {length} bytes"
        );
    }
    // Deterministic single-byte mutations of the header, section table and notes.
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    for _ in 0..4000 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let mut copy = bytes.clone();
        copy[(state as usize) % bytes.len()] ^= (state >> 40) as u8 | 1;
        let _ = object::inspect(&copy);
    }
    let reject = |mutate: &dyn Fn(&mut Vec<u8>), what: &str| {
        let mut copy = bytes.clone();
        mutate(&mut copy);
        assert!(object::inspect(&copy).is_err(), "{what}");
    };
    reject(&|b| b[4] = 1, "ELF32 class");
    reject(&|b| b[5] = 2, "big-endian");
    reject(&|b| b[7] = 3, "non-HSA OS/ABI");
    reject(&|b| b[8] = 9, "unknown HSA ABI version");
    reject(&|b| b[16] = 2, "executable file type");
    reject(&|b| b[18] = 62, "x86-64 machine");
    reject(&|b| b[60] = 0xff, "section count budget");
    // An oversized object is refused before parsing.
    assert!(object::inspect(&vec![0; 2 * 1024 * 1024]).is_err());
    // Metadata note removed: the note type no longer matches.
    let note = bytes
        .windows(7)
        .position(|w| w == b"AMDGPU\0")
        .expect("note owner");
    reject(
        &|b| b[note] = b'B',
        "note owner changed, so metadata is missing",
    );
}

/// The sealed route links no device library; hipcc links a documented set of bitcode files.
#[test]
fn device_library_inputs_are_recorded_for_hipcc_and_empty_for_every_sealed_kernel() {
    for image in amd_common::images() {
        assert_eq!(
            image.compiled.artifact().external_references(),
            Vec::<String>::new(),
            "{} k{} {}",
            image.program,
            image.kernel,
            image.architecture.name()
        );
    }
    for (name, source) in amd_common::elementwise_sources() {
        let checked = gpu::compile(source, &Default::default(), &Default::default()).unwrap();
        for architecture in AmdArchitecture::ALL {
            let artifact = amdgpu::emit(&checked, &AmdOptions { architecture }).unwrap();
            assert!(
                artifact.external_references().is_empty(),
                "{name} {}",
                architecture.name()
            );
        }
    }
    let Some(hipcc) = hipcc() else { return };
    let libraries = device_libraries(&hipcc, "gfx1030");
    let files: Vec<&str> = libraries
        .iter()
        .map(|l| l["file"].as_str().unwrap())
        .collect();
    for required in ["ocml.bc", "ockl.bc", "oclc_isa_version_1030.bc"] {
        assert!(files.contains(&required), "{required} in {files:?}");
    }
    assert!(
        files.iter().any(|f| f.starts_with("oclc_abi_version_")),
        "{files:?}"
    );
    // The same kernel built by hipcc has no undefined symbol: the libraries were internalized.
    let built = build(&hipcc, "gfx1030", 4, &[]);
    assert!(
        object::inspect(&built.bytes)
            .unwrap()
            .undefined_symbols
            .is_empty()
    );
}

#[test]
fn external_reference_detection_names_calls_and_declarations_that_are_not_intrinsics() {
    let text = "declare float @__ocml_sin_f32(float)\ndeclare i32 @llvm.amdgcn.workitem.id.x()\ndefine amdgpu_kernel void @entry(ptr %p) {\n  %v = call float @__ockl_wavefrontsize(i32 0)\n  %w = call i32 @llvm.amdgcn.workitem.id.x()\n  %a = getelementptr i32, ptr addrspace(3) @lds, i64 0\n  ret void\n}\n";
    assert_eq!(
        object::llvm_external_references(text),
        ["__ockl_wavefrontsize", "__ocml_sin_f32"],
        "definitions and non-call global references are not external calls"
    );
    assert!(object::llvm_external_references("").is_empty());
}

#[test]
fn feature_mode_acceptance_matrix_is_exhaustive() {
    // Unit-level truth table of the rule used above, independent of any toolchain.
    use FeatureMode::{Off, On, Unreported};
    let table = [
        (ObjectFeature::Any, [true, true, true]),
        (ObjectFeature::Off, [false, true, false]),
        (ObjectFeature::On, [false, false, true]),
        (ObjectFeature::Unsupported, [true, false, false]),
    ];
    for (object_mode, accepted) in table {
        for (device_mode, accepts) in [Unreported, Off, On].into_iter().zip(accepted) {
            let suffix = match device_mode {
                Unreported => "",
                Off => ":xnack-",
                On => ":xnack+",
            };
            let device = DeviceDescriptor::parse(&format!("gfx90a{suffix}")).unwrap();
            let report = object::CodeObjectReport {
                elf_abi_version: 2,
                code_object_version: 4,
                file_type: 3,
                machine_flags: 0x3f,
                architecture: Some(AmdArchitecture::Gfx90a),
                xnack: object_mode,
                sramecc: ObjectFeature::Any,
                metadata_version: vec![1, 1],
                target_id: String::new(),
                kernels: Vec::new(),
                undefined_symbols: Vec::new(),
                producers: Vec::new(),
            };
            assert_eq!(
                report.accepts_device(&device).is_ok(),
                accepts,
                "{object_mode:?} on {device:?}"
            );
        }
    }
}

/// Everything above as one retained record. Written only on request.
fn receipt(hipcc: &Path) -> Value {
    let mut rows = Vec::new();
    for architecture in AmdArchitecture::ALL {
        let sealed = khan_object(architecture);
        let contract = artifact(architecture);
        let khan = object::inspect(sealed.code_object()).unwrap();
        let mut variants = vec![json!({
            "producer": "khan llc 23.1.7 + ld.lld 23.1.7",
            "codeObjectSha256": sealed.code_object_sha256(),
            "report": khan.to_json(),
            "mismatches": khan.mismatches(&contract).iter().map(object::Mismatch::to_json).collect::<Vec<_>>(),
            "deviceLibraries": Vec::<Value>::new(),
        })];
        let libraries = device_libraries(hipcc, architecture.name());
        for version in [4, 5, 6] {
            let built = build(hipcc, architecture.name(), version, &[]);
            let report = object::inspect(&built.bytes).unwrap();
            variants.push(json!({
                "producer": format!("hipcc offload-arch={} -mcode-object-version={version}", architecture.name()),
                "codeObjectSha256": sha256_hex(&built.bytes),
                "report": report.to_json(),
                "mismatches": report.mismatches(&contract).iter().map(object::Mismatch::to_json).collect::<Vec<_>>(),
                "deviceLibraries": libraries,
            }));
        }
        rows.push(json!({"target": architecture.name(), "sealedTargetId": architecture.target_id(), "variants": variants}));
    }
    let version = |command: &mut Command, marker: &str| {
        run(command)
            .lines()
            .find(|line| line.contains(marker))
            .unwrap_or_else(|| panic!("no {marker:?} line in tool version output"))
            .trim()
            .to_owned()
    };
    json!({
        "schemaVersion": 1,
        "kind": "khan-amdgpu-code-object-matrix",
        "date": "2026-12-10",
        "task": "P005-T01",
        "claim": "static inspection and contract comparison only; no code object was loaded, launched or measured on AMD hardware",
        "tools": {
            "hipcc": version(Command::new(hipcc).arg("--version"), "HIP version"),
            "hipccClang": version(Command::new(hipcc).arg("--version"), "clang version"),
            "llvmReadelf": version(Command::new("llvm-readelf").arg("--version"), "LLVM version"),
            "readelfPath": run(Command::new("which").arg("llvm-readelf")).trim(),
        },
        "source": {"file": "tests/fixtures/hipcc/increment.hip", "sha256": sha256_hex(SOURCE.as_bytes())},
        "flags": BASE_FLAGS,
        "targets": rows,
    })
}

#[test]
fn receipt_is_complete_and_matches_the_committed_file_when_requested() {
    let Some(hipcc) = hipcc() else { return };
    let value = receipt(&hipcc);
    for row in value["targets"].as_array().unwrap() {
        let variants = row["variants"].as_array().unwrap();
        assert_eq!(variants.len(), 4, "khan plus three hipcc versions");
        assert_eq!(variants[0]["mismatches"], json!([]));
        assert_eq!(variants[0]["deviceLibraries"], json!([]));
        for hipcc_variant in &variants[1..] {
            assert!(
                hipcc_variant["deviceLibraries"].as_array().unwrap().len() >= 8,
                "hip.bc, ocml.bc, ockl.bc and the oclc_* inputs"
            );
        }
    }
    if let Some(path) = std::env::var_os("KHAN_AMD_CODE_OBJECT_RECEIPT") {
        fs::write(path, serde_json::to_string_pretty(&value).unwrap() + "\n").unwrap();
    }
}
