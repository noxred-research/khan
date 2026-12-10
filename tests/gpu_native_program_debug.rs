//! P004-T06: private `native-program-lines-v1` correlation for the native program kernels
//! (histogram, reduce, scan, transpose, softmax, tiled matmul) through the real pinned llc,
//! ptxas and nvdisasm. SASS correlates to lines of the generated, content-addressed kernel LLVM
//! text; the ordinary artifacts stay byte-identical. The ignored hardware test executes the
//! same debug-sealed images on the RTX 5090 and is neither a profiler nor a numeric matrix.
use khan::{
    gpu::{self, LaunchLimits, NvidiaArchitecture},
    gpu_collective_dag as dag, gpu_collective_source as source, gpu_histogram,
    gpu_native_collective::{self as native, CompiledNativeProgram, NativeProgram},
    gpu_native_program_debug::NativeProgramInspection,
    gpu_softmax::{self as softmax, SoftmaxShape},
    gpu_tile, gpu_tile_nvptx, gpu_tile_opt_nvptx,
    gpu_tile_plan::MatmulShape,
    gpu_tile_sched::{CopyKind, MmaInput, MmaSchedule, Padding, Schedule, TiledSchedule},
    gpu_transpose,
};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
};

const SM120: NvidiaArchitecture = NvidiaArchitecture::Sm120;
const HISTOGRAM: &str = include_str!("../examples/gpu-ports/histogram.kh");
const REDUCE: &str = include_str!("fixtures/collective-reduce.kh");
const SCAN: &str = include_str!("fixtures/collective-scan.kh");
const TRANSPOSE: &str = include_str!("fixtures/transpose-f32.kh");
const MATMUL: &str = include_str!("../examples/gpu-ports/tile-matmul.kh");

struct Case {
    name: &'static str,
    /// Exact Khan source text and tensor word, when a checked source produced the program.
    khan: Option<(&'static str, &'static str)>,
    ordinary: NativeProgram,
    debug: NativeProgram,
    ordinary_image: CompiledNativeProgram,
    image: CompiledNativeProgram,
    inspection: NativeProgramInspection,
}

fn tiled() -> Schedule {
    Schedule::Tiled(TiledSchedule {
        bm: 32,
        bn: 32,
        bk: 16,
        tm: 2,
        tn: 2,
        copy: CopyKind::CpAsyncDoubleBuffer,
        padding: Padding::Padded,
    })
}
fn mma() -> Schedule {
    Schedule::Mma(MmaSchedule {
        bm: 32,
        bn: 32,
        bk: 16,
        warps_m: 2,
        warps_n: 2,
        input: MmaInput::F16,
    })
}
type Built = (
    &'static str,
    Option<(&'static str, &'static str)>,
    NativeProgram,
);
fn programs() -> Vec<Built> {
    let launch = LaunchLimits::default();
    let limits = source::Limits::default();
    let histogram = gpu_histogram::compile(HISTOGRAM, 1000, 7, &limits).unwrap();
    let reduce = source::compile(REDUCE, 5000, &limits).unwrap();
    let scan = source::compile(SCAN, 5000, &limits).unwrap();
    let transpose =
        gpu_transpose::compile(TRANSPOSE, 20, 30, &gpu_transpose::SourceLimits::default()).unwrap();
    let tile = gpu_tile::compile(MATMUL, MatmulShape::rank2(40, 50, 60), &limits).unwrap();
    vec![
        (
            "histogram",
            Some((HISTOGRAM, "tensor.histogram")),
            native::from_histogram(&histogram, SM120).unwrap(),
        ),
        (
            "reduce",
            Some((REDUCE, "tensor.reduce.add.wrap")),
            native::from_collective(&reduce, SM120, &launch, &dag::Limits::default()).unwrap(),
        ),
        (
            "scan",
            Some((SCAN, "tensor.scan.exclusive.add.wrap")),
            native::from_collective(&scan, SM120, &launch, &dag::Limits::default()).unwrap(),
        ),
        (
            "transpose",
            Some((TRANSPOSE, "tensor.transpose")),
            native::from_transpose(
                &transpose,
                SM120,
                &launch,
                &gpu_transpose::Limits::default(),
            )
            .unwrap(),
        ),
        (
            "softmax",
            None,
            softmax::lower(SoftmaxShape { rows: 4, cols: 300 }, SM120).unwrap(),
        ),
        (
            "tile-matmul",
            Some((MATMUL, "gpu.tensor.matmul")),
            gpu_tile_nvptx::lower_source(&tile, SM120).unwrap(),
        ),
        (
            "tile-matmul-tiled-cpasync",
            Some((MATMUL, "gpu.tensor.matmul")),
            gpu_tile_opt_nvptx::lower_scheduled_source(&tile, &tiled(), SM120).unwrap(),
        ),
        (
            "tile-matmul-mma-f16",
            Some((MATMUL, "gpu.tensor.matmul")),
            gpu_tile_opt_nvptx::lower_scheduled_source(&tile, &mma(), SM120).unwrap(),
        ),
    ]
}

static CASES: LazyLock<Vec<Case>> = LazyLock::new(|| {
    programs()
        .into_iter()
        .map(|(name, khan, ordinary)| {
            let debug = ordinary.debug_profile().unwrap();
            let ordinary_image = ordinary
                .compile(Path::new("llc"), Path::new("ptxas"))
                .unwrap();
            let image = debug.compile(Path::new("llc"), Path::new("ptxas")).unwrap();
            let inspection = image.inspect_debug(Path::new("nvdisasm")).unwrap();
            Case {
                name,
                khan,
                ordinary,
                debug,
                ordinary_image,
                image,
                inspection,
            }
        })
        .collect()
});
fn cases() -> &'static [Case] {
    &CASES
}
fn case(name: &str) -> &'static Case {
    cases().iter().find(|case| case.name == name).unwrap()
}

struct PrivateDirectory(PathBuf);
impl PrivateDirectory {
    fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        for _ in 0..1000 {
            let path = std::env::temp_dir().join(format!(
                "khan-native-program-debug-tests-{}-{}",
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

fn sha(bytes: &[u8]) -> String {
    khan::digest::sha256_hex(bytes)
}
fn json(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}
/// Addressed SASS instruction text in order, without line annotations or encodings.
fn instructions(sass: &str) -> Vec<String> {
    sass.lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("/*")?;
            let (address, instruction) = rest.split_once("*/")?;
            (address.len() >= 4 && address.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| {
                    instruction
                        .split(';')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_owned()
                })
                .filter(|text| !text.is_empty())
        })
        .collect()
}
fn plain_sass(cubin: &[u8]) -> String {
    let directory = PrivateDirectory::new();
    let path = directory.0.join("kernel.cubin");
    fs::write(&path, cubin).unwrap();
    let output = Command::new("nvdisasm")
        .arg("--print-code")
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap()
}
fn contains(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|window| window == needle)
}

#[test]
fn debug_profile_keeps_ordinary_kernels_unchanged_and_binds_the_virtual_file_roles_and_origin() {
    for case in cases() {
        let ordinary = &case.ordinary;
        assert!(!ordinary.is_debug() && case.debug.is_debug());
        assert!(case.debug.debug_profile().is_err(), "{}", case.name);
        assert_eq!(ordinary.kernels().len(), case.debug.kernels().len());
        for (plain, debug) in ordinary.kernels().iter().zip(case.debug.kernels()) {
            // Ordinary artifacts carry no debug field.
            assert!(plain.debug_source().is_none());
            assert!(!plain.llvm_ir().contains("!dbg") && !plain.llvm_ir().contains("!DI"));
            // The native ABI, contract and tool arguments are the ordinary ones.
            assert_eq!(plain.reflection(), debug.reflection());
            assert_eq!(plain.parameters(), debug.parameters());
            assert_eq!(plain.bindings(), debug.bindings());
            assert_eq!(plain.llc_args(), debug.llc_args());
            assert_eq!(plain.entry_point(), debug.entry_point());
            assert_eq!(plain.workgroup_size(), debug.workgroup_size());
            let sealed = debug.debug_source().unwrap();
            assert_eq!(sealed.profile(), "native-program-lines-v1");
            assert_eq!(
                sealed.filename(),
                format!("khan-{}.ll", sha(plain.llvm_ir().as_bytes()))
            );
            assert!(!sealed.filename().contains('/'));
            assert_eq!(sealed.source(), plain.llvm_ir().as_bytes());
            let ordinary_lines = plain.llvm_ir().lines().collect::<Vec<_>>();
            let debug_lines = debug.llvm_ir().lines().collect::<Vec<_>>();
            assert_eq!(
                debug.llvm_ir().matches(", !dbg !").count(),
                sealed.locations().len()
            );
            let mut previous = 0;
            for location in sealed.locations() {
                assert!(location.line > previous, "lines strictly increase");
                previous = location.line;
                let text = ordinary_lines[location.line as usize - 1];
                assert!(text.starts_with("  ") && !text.trim().is_empty());
                assert_eq!(
                    debug_lines[location.line as usize - 1],
                    format!("{text}, !dbg !{}", location.operation + 10)
                );
                assert_eq!(
                    &plain.llvm_ir()[location.span.start..location.span.end],
                    text.trim_start()
                );
                assert_eq!(
                    location.column as usize,
                    text.len() - text.trim_start().len() + 1
                );
            }
            let map = json(sealed.line_map());
            assert_eq!(map["profile"], "native-program-lines-v1");
            assert_eq!(map["filename"], sealed.filename());
            assert_eq!(map["sourceSha256"], sha(plain.llvm_ir().as_bytes()));
            assert_eq!(map["llvmSha256"], sha(debug.llvm_ir().as_bytes()));
            assert_eq!(map["entryPoint"], plain.entry_point());
            assert_eq!(map["architecture"], "sm_120");
            assert_eq!(
                map["locations"].as_array().unwrap().len(),
                sealed.locations().len()
            );
            let counts = map["roleCounts"].as_object().unwrap();
            assert_eq!(
                counts.values().map(|v| v.as_u64().unwrap()).sum::<u64>() as usize,
                sealed.locations().len()
            );
            // No workstation path or private Khan text enters the debug tables.
            for text in [sealed.line_map(), debug.llvm_ir()] {
                for private in ["/tmp", "/workspace", "/home", "# "] {
                    assert!(!text.contains(private), "{}: {private}", case.name);
                }
            }
            // Roles agree with the generated text.
            let barriers = plain
                .llvm_ir()
                .matches("call void @llvm.nvvm.barrier")
                .count();
            assert_eq!(
                counts.get("barrier").map_or(0, |v| v.as_u64().unwrap()) as usize,
                barriers
            );
            let atomics = plain
                .llvm_ir()
                .lines()
                .filter(|line| line.contains("atomicrmw") && !line.contains("%fault"))
                .count();
            assert_eq!(
                counts.get("atomic").map_or(0, |v| v.as_u64().unwrap()) as usize,
                atomics
            );
            for location in sealed.locations() {
                let text = ordinary_lines[location.line as usize - 1];
                if text.contains("%fault") && text.contains("atomicrmw") {
                    assert_eq!(location.role, "fault-path");
                }
                if text.contains("@llvm.nvvm.barrier") {
                    assert_eq!(location.role, "barrier");
                }
                if text.contains("atomicrmw") && !text.contains("%fault") {
                    assert_eq!(location.role, "atomic");
                }
            }
            match case.khan {
                Some((text, word)) => {
                    let origin = ordinary.origin().unwrap();
                    assert_eq!(origin.source(), text);
                    assert_eq!(origin.word(), word);
                    assert_eq!(origin.source_sha256(), sha(text.as_bytes()));
                    assert_eq!(&text[origin.span().start..origin.span().end], word);
                    assert_eq!(
                        origin.line() as usize,
                        text[..origin.span().start].matches('\n').count() + 1
                    );
                    assert_eq!(map["khanSource"]["word"], word);
                    assert_eq!(map["khanSource"]["line"], origin.line());
                    assert_eq!(map["khanSource"]["sha256"], sha(text.as_bytes()));
                    assert_eq!(map["provenance"], "checked-source-witness");
                    // The Khan text itself never enters the tables, only its hash and span.
                    assert!(!sealed.line_map().contains("Unicode comments"));
                }
                None => {
                    assert!(ordinary.origin().is_none());
                    assert!(map["khanSource"].is_null());
                    assert_eq!(
                        map["provenance"],
                        "fixed-generated-template-without-khan-source-word"
                    );
                }
            }
        }
    }
}

#[test]
fn real_toolchain_correlates_sass_to_sealed_generated_lines_and_preserves_machine_code() {
    for case in cases() {
        // Build the images explicitly so the PTX is observable.
        let images = case
            .debug
            .kernels()
            .iter()
            .map(|kernel| {
                let ptx = kernel.compile_ptx(Path::new("llc")).unwrap();
                let sealed = kernel.debug_source().unwrap();
                assert!(ptx.ptx().contains(".loc"), "{}", case.name);
                assert!(ptx.ptx().contains(sealed.filename()));
                assert!(!ptx.ptx().contains("khan-native-program-debug-tests"));
                ptx.compile_cubin(Path::new("ptxas")).unwrap()
            })
            .collect::<Vec<_>>();
        let rebound = case.debug.bind_images(images.clone()).unwrap();
        for (index, image) in rebound.images().iter().enumerate() {
            // Reproducible: the same sealed input yields the same native image.
            assert_eq!(
                image.cubin_sha256(),
                case.image.images()[index].cubin_sha256(),
                "{}",
                case.name
            );
            let kernel = &case.debug.kernels()[index];
            let sealed = kernel.debug_source().unwrap();
            let entry = kernel.entry_point();
            assert!(contains(image.cubin(), b".debug_line"), "{}", case.name);
            image.validate_deployment_bytes(image.cubin()).unwrap();
            let resources = image.assembler_resources().unwrap();
            assert!(resources.registers > 0);
            let report = image.assembler_report().unwrap();
            assert!(report.contains(&format!("Compiling entry function '{entry}' for 'sm_120'")));
            assert!(report.contains(&format!("Used {} registers", resources.registers)));
            let manifest = json(&image.manifest());
            assert_eq!(manifest["debug"]["profile"], "native-program-lines-v1");
            let plain = &case.ordinary_image.images()[index];
            assert!(!contains(plain.cubin(), b".debug_line"));
            assert_ne!(plain.target_sha256(), image.target_sha256());
            assert_eq!(plain.source_sha256(), image.source_sha256());
            assert_eq!(plain.contract_sha256(), image.contract_sha256());
            assert_ne!(plain.cubin_sha256(), image.cubin_sha256());
            // Source-line annotations name only the sealed file and sealed lines.
            let sass = case.inspection.kernels()[index].sass();
            let sealed_lines = sealed
                .locations()
                .iter()
                .map(|location| location.line)
                .collect::<BTreeSet<_>>();
            let virtual_lines = kernel_text_lines(case, index);
            let mut seen = BTreeSet::new();
            let mut current: Option<u32> = None;
            for line in sass.lines().map(str::trim) {
                if let Some(rest) = line.strip_prefix("//## File ") {
                    let (file, number) = rest
                        .strip_prefix('"')
                        .and_then(|rest| rest.split_once("\", line "))
                        .unwrap();
                    assert_eq!(file.strip_prefix("./").unwrap_or(file), sealed.filename());
                    let number = number.parse::<u32>().unwrap();
                    assert!(
                        sealed_lines.contains(&number) || number <= 1,
                        "{}: unsealed line {number}",
                        case.name
                    );
                    seen.insert(number);
                    current = Some(number);
                } else if let Some((_, instruction)) = line
                    .strip_prefix("/*")
                    .and_then(|rest| rest.split_once("*/"))
                    .filter(|(address, _)| {
                        address.len() >= 4 && address.bytes().all(|b| b.is_ascii_hexdigit())
                    })
                {
                    // The instruction's own source line is the generated LLVM line that
                    // produced it: barriers, atomics, tensor-core and async-copy
                    // instructions stay attributed to their generated instruction.
                    let mnemonic = instruction.split_whitespace().next().unwrap_or("");
                    let expected = [
                        ("BAR.", "barrier"),
                        ("ATOM", "atomicrmw"),
                        ("RED", "atomicrmw"),
                        ("HMMA", "mma"),
                        ("LDGSTS", "cp.async"),
                    ]
                    .into_iter()
                    .find(|(prefix, _)| mnemonic.starts_with(prefix));
                    if let (Some((_, token)), Some(line)) = (expected, current) {
                        assert!(
                            line <= 1 || virtual_lines[line as usize - 1].contains(token),
                            "{}: {mnemonic} attributed to line {line}: {}",
                            case.name,
                            virtual_lines[line as usize - 1]
                        );
                    }
                }
            }
            assert!(
                seen.iter().filter(|line| **line > 1).count() >= 3,
                "{}: SASS keeps several sealed lines",
                case.name
            );
            // Debug must not change machine code: same optimized instruction sequence,
            // hence the same barrier, atomic and branch counts.
            let debug_code = instructions(sass);
            let ordinary_code = instructions(&plain_sass(plain.cubin()));
            assert!(!debug_code.is_empty());
            assert_eq!(
                debug_code, ordinary_code,
                "{} kernel {index}: debug changed machine code",
                case.name
            );
            let count = |prefix: &str| {
                debug_code
                    .iter()
                    .filter(|text| text.starts_with(prefix))
                    .count()
            };
            let llvm_barriers = case.ordinary.kernels()[index]
                .llvm_ir()
                .matches("call void @llvm.nvvm.barrier")
                .count();
            assert_eq!(count("BAR."), llvm_barriers, "{}", case.name);
            println!(
                "{} kernel {index} {entry}: registers={} stack={} spill stores={} spill loads={}; SASS {} instructions, {} BAR, {} ATOM/RED, {} BRA, {} distinct sealed lines",
                case.name,
                resources.registers,
                resources.stack_frame_bytes,
                resources.spill_store_bytes,
                resources.spill_load_bytes,
                debug_code.len(),
                count("BAR."),
                count("ATOM") + count("RED"),
                count("BRA"),
                seen.len()
            );
        }
    }
    // Known fixed barrier counts of the generated kernels survive optimization.
    let barriers = |name: &str, kernel: usize| {
        instructions(case(name).inspection.kernels()[kernel].sass())
            .iter()
            .filter(|text| text.starts_with("BAR."))
            .count()
    };
    assert_eq!(barriers("reduce", 0), 7);
    assert_eq!(barriers("scan", 0), 14);
    assert_eq!(barriers("scan", 1), 14);
    assert_eq!(barriers("transpose", 0), 1);
    assert_eq!(barriers("softmax", 0), 19);
}
fn kernel_text_lines(case: &Case, index: usize) -> Vec<String> {
    case.ordinary.kernels()[index]
        .llvm_ir()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn substituted_sources_maps_images_and_inspections_are_rejected() {
    let scan = case("scan");
    let hist = case("histogram");
    let image = &scan.image.images()[0];
    let sealed = scan.debug.kernels()[0].debug_source().unwrap();
    image
        .validate_debug_inputs(sealed.source(), sealed.line_map().as_bytes())
        .unwrap();
    let other = scan.debug.kernels()[1].debug_source().unwrap();
    let foreign = hist.debug.kernels()[0].debug_source().unwrap();
    let mut forged = vec![
        sealed
            .line_map()
            .replace("\"role\":\"barrier\"", "\"role\":\"atomic\""),
        sealed.line_map().replace("\"line\":", "\"line\":1"),
        sealed.line_map().replace("sm_120", "sm_80"),
        sealed
            .line_map()
            .replace("tensor.scan.exclusive.add.wrap", "tensor.reduce.add.wrap"),
        sealed
            .line_map()
            .replace("\"khanSource\":{", "\"khanSource\":{\"x\":0,"),
        other.line_map().to_owned(),
        foreign.line_map().to_owned(),
    ];
    forged.push(sealed.line_map().replacen(
        scan.debug.origin().unwrap().source_sha256(),
        &"0".repeat(64),
        1,
    ));
    for map in &forged {
        assert!(
            image
                .validate_debug_inputs(sealed.source(), map.as_bytes())
                .is_err()
        );
    }
    let mut source = sealed.source().to_vec();
    source.extend_from_slice(b" ");
    assert!(
        image
            .validate_debug_inputs(&source, sealed.line_map().as_bytes())
            .is_err()
    );
    assert!(
        image
            .validate_debug_inputs(other.source(), sealed.line_map().as_bytes())
            .is_err()
    );
    // Images are bound to the exact kernel text at the exact position and profile.
    let mut swapped = scan.image.images().to_vec();
    swapped.swap(0, 1);
    assert!(scan.debug.bind_images(swapped).is_err());
    assert!(
        scan.debug
            .bind_images(scan.ordinary_image.images().to_vec())
            .is_err()
    );
    assert!(
        scan.ordinary
            .bind_images(scan.image.images().to_vec())
            .is_err()
    );
    assert!(scan.debug.bind_images(vec![]).is_err());
    assert_ne!(scan.image.sha256(), scan.ordinary_image.sha256());
    // Inspections are bound to their own image, line map and cubin.
    let directory = PrivateDirectory::new();
    for (name, wrong) in [
        ("swapped-kernel", &scan.inspection.kernels()[1]),
        ("other-family", &hist.inspection.kernels()[0]),
    ] {
        let output = directory.0.join(name);
        assert!(image.publish_debug_bundle(&output, wrong).is_err());
        assert!(!output.exists());
    }
    // An ordinary program has no debug profile to inspect or publish.
    assert!(
        scan.ordinary_image
            .inspect_debug(Path::new("nvdisasm"))
            .is_err()
    );
    assert!(
        scan.ordinary_image
            .publish_debug_bundle(&directory.0.join("ordinary"), &scan.inspection)
            .is_err()
    );
    assert!(
        scan.ordinary_image.images()[0]
            .publish_debug_bundle(
                &directory.0.join("ordinary-image"),
                &scan.inspection.kernels()[0]
            )
            .is_err()
    );
    assert!(
        scan.image
            .inspect_debug(Path::new("/nonexistent/khan-nvdisasm"))
            .is_err()
    );
    assert!(
        scan.image
            .publish_debug_bundle(&directory.0.join("other"), &hist.inspection)
            .is_err()
    );
    assert!(!directory.0.join("other").exists());
}

#[test]
fn ordinary_native_programs_carry_no_debug_fields_or_line_tables() {
    for case in cases() {
        for (index, image) in case.ordinary_image.images().iter().enumerate() {
            assert!(image.assembler_resources().is_none());
            assert!(image.assembler_report().is_none());
            let manifest = json(&image.manifest());
            assert!(manifest.get("debug").is_none());
            assert!(image.inspect_debug(Path::new("nvdisasm")).is_err());
            assert!(image.validate_debug_inputs(b"", b"{}").is_err());
            let ptx = case.ordinary.kernels()[index]
                .compile_ptx(Path::new("llc"))
                .unwrap();
            assert!(!ptx.ptx().contains(".file") && !ptx.ptx().contains(".loc"));
            assert!(!contains(image.cubin(), b".debug_line"));
            assert!(!contains(image.cubin(), b".nv_debug_ptx_txt"));
            // Reproducible: recompiling the unchanged ordinary kernel gives the same image.
            let again = ptx.compile_cubin(Path::new("ptxas")).unwrap();
            assert_eq!(again.cubin_sha256(), image.cubin_sha256());
        }
        assert!(
            case.ordinary
                .kernels()
                .iter()
                .all(|k| k.debug_source().is_none())
        );
    }
}

#[test]
fn program_bundle_is_new_only_private_and_binds_every_image_digest_and_the_khan_source() {
    for name in ["histogram", "scan", "softmax", "tile-matmul-tiled-cpasync"] {
        let case = case(name);
        let directory = PrivateDirectory::new();
        let output = directory.0.join("bundle");
        case.image
            .publish_debug_bundle(&output, &case.inspection)
            .unwrap();
        let receipt_bytes = fs::read(output.join("program-receipt.json")).unwrap();
        let receipt = json(std::str::from_utf8(&receipt_bytes).unwrap());
        assert_eq!(receipt["profile"], "native-program-lines-v1");
        assert_eq!(receipt["family"], case.debug.family().as_str());
        assert_eq!(receipt["programSha256"], case.image.sha256());
        assert_eq!(receipt["deviceExecution"], false);
        assert_eq!(receipt["profilerQualification"], false);
        match case.debug.origin() {
            Some(origin) => {
                assert_eq!(receipt["provenance"], "checked-source-witness");
                assert_eq!(receipt["khanSource"]["file"], origin.filename());
                assert_eq!(
                    fs::read(output.join(origin.filename())).unwrap(),
                    origin.source().as_bytes()
                );
                assert_eq!(
                    receipt["khanSource"]["sha256"],
                    sha(&fs::read(output.join(origin.filename())).unwrap())
                );
            }
            None => {
                assert!(receipt["khanSource"].is_null());
                assert_eq!(
                    receipt["provenance"],
                    "fixed-generated-template-without-khan-source-word"
                );
            }
        }
        let kernels = receipt["kernels"].as_array().unwrap();
        assert_eq!(kernels.len(), case.image.images().len());
        for (index, row) in kernels.iter().enumerate() {
            let image = &case.image.images()[index];
            let dir = output.join(row["directory"].as_str().unwrap());
            let file = |name: &str| fs::read(dir.join(name)).unwrap();
            assert_eq!(row["entryPoint"], image.artifact().entry_point());
            assert_eq!(row["workgroupSize"], image.artifact().workgroup_size());
            assert_eq!(row["cubinSha256"], image.cubin_sha256());
            assert_eq!(row["cubinSha256"], sha(&file("kernel.cubin")));
            assert_eq!(row["llvmSha256"], sha(&file("kernel.ll")));
            assert_eq!(row["ptxSha256"], sha(&file("kernel.ptx")));
            assert_eq!(row["lineMapSha256"], sha(&file("line-map.json")));
            assert_eq!(row["assemblerReportSha256"], sha(&file("ptxas-report.txt")));
            assert_eq!(row["sassSha256"], sha(&file("kernel.sass")));
            assert_eq!(row["receiptSha256"], sha(&file("receipt.json")));
            assert_eq!(
                row["resources"]["registers"],
                image.assembler_resources().unwrap().registers
            );
            // The sealed virtual file is the ordinary LLVM text, content-addressed.
            let virtual_file = row["virtualFile"].as_str().unwrap();
            assert_eq!(
                virtual_file,
                format!(
                    "khan-{}.ll",
                    sha(case.ordinary.kernels()[index].llvm_ir().as_bytes())
                )
            );
            assert_eq!(
                file(virtual_file),
                case.ordinary.kernels()[index].llvm_ir().as_bytes()
            );
            let per_kernel = json(std::str::from_utf8(&file("receipt.json")).unwrap());
            assert_eq!(per_kernel["profile"], "native-program-lines-v1");
            assert_eq!(per_kernel["image"]["cubinSha256"], image.cubin_sha256());
            assert_eq!(per_kernel["deviceExecution"], false);
        }
        let passes = receipt["passes"].as_array().unwrap();
        assert_eq!(passes.len(), case.debug.passes().len());
        for (row, pass) in passes.iter().zip(case.debug.passes()) {
            assert_eq!(row["kernel"], pass.kernel);
            assert_eq!(row["logicalLength"], pass.logical_length);
            assert_eq!(row["grid"], serde_json::json!(pass.grid));
        }
        assert!(
            case.image
                .publish_debug_bundle(&output, &case.inspection)
                .is_err()
        );
        assert_eq!(
            fs::read(output.join("program-receipt.json")).unwrap(),
            receipt_bytes
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&output), 0o700);
            for entry in fs::read_dir(&output).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    assert_eq!(mode(&path), 0o700);
                    for file in fs::read_dir(&path).unwrap() {
                        assert_eq!(mode(&file.unwrap().path()), 0o600);
                    }
                } else {
                    assert_eq!(mode(&path), 0o600);
                }
            }
            let alias = directory.0.join("alias");
            std::os::unix::fs::symlink(&output, &alias).unwrap();
            assert!(
                case.image
                    .publish_debug_bundle(&alias, &case.inspection)
                    .is_err()
            );
        }
    }
}

// ---------------------------------------------------------------- hardware

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u32
    }
}
fn u32_bytes(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn f32_bytes(values: &[f32]) -> Vec<u8> {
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
fn floats(bytes: &[u8]) -> Vec<f32> {
    words(bytes).into_iter().map(f32::from_bits).collect()
}
fn tile_data(count: usize, seed: u64) -> Vec<f32> {
    let mut rng = Rng(seed | 1);
    (0..count)
        .map(|_| (rng.next() >> 8) as f32 / 16_777_216.0 - 0.5)
        .collect()
}

/// Run one sealed program: inputs then the initialized output; return the output and the
/// cubin digests the runtime reports for the loaded images.
fn execute(
    runtime: &mut khan::cuda::CudaRuntime,
    stream: khan::cuda::Stream,
    compiled: &CompiledNativeProgram,
    inputs: &[(gpu::GpuType, Vec<u8>)],
    output: (gpu::GpuType, Vec<u8>),
) -> (Vec<u8>, Vec<String>) {
    let kernels = runtime.load_native_collective(compiled).unwrap();
    let upload = |runtime: &mut khan::cuda::CudaRuntime, (ty, bytes): &(gpu::GpuType, Vec<u8>)| {
        if *ty == gpu::GpuType::F32 {
            runtime.upload_f32_bit_patterns(bytes).unwrap()
        } else {
            runtime.upload(*ty, bytes).unwrap()
        }
    };
    let buffers = inputs
        .iter()
        .map(|input| upload(runtime, input))
        .collect::<Vec<_>>();
    let out = upload(runtime, &output);
    let report = runtime
        .run_native_program(stream, compiled, &kernels, &buffers, out)
        .unwrap();
    let result = runtime.read(out).unwrap();
    for (buffer, input) in buffers.iter().zip(inputs) {
        assert_eq!(
            runtime.read(*buffer).unwrap(),
            input.1,
            "inputs are read-only"
        );
        runtime.free(*buffer).unwrap();
    }
    runtime.free(out).unwrap();
    (result, report.cubin_sha256)
}

/// Run on an sm_120 NVIDIA GPU with the debug-sealed images the tests above inspect. Missing
/// device/driver or compilation/inspection failure is a hard error. Not a profiler test.
/// ```sh
/// CUDA_DISABLE_PTX_JIT=1 KHAN_NATIVE_PROGRAM_DEBUG_BUNDLE=/new/dir cargo test --test \
///   gpu_native_program_debug sm120 -- --ignored --nocapture
/// ```
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1; not a profiler test"]
fn sm120_debug_sealed_native_programs_match_cpu_references_with_inspected_cubin_digests() {
    use gpu::GpuType::{F32, U32};
    use khan::cuda::{CudaOptions, CudaRuntime};
    assert_eq!(std::env::var("CUDA_DISABLE_PTX_JIT").as_deref(), Ok("1"));
    assert_ne!(std::env::var("CUDA_FORCE_PTX_JIT").as_deref(), Ok("1"));
    let mut runtime =
        unsafe { CudaRuntime::load("libcuda.so.1", CudaOptions::native_aot()) }.unwrap();
    assert_eq!(runtime.snapshot().compute_capability, (12, 0));
    let stream = runtime.create_stream().unwrap();
    let published = std::env::var_os("KHAN_NATIVE_PROGRAM_DEBUG_BUNDLE").map(PathBuf::from);
    if let Some(parent) = &published {
        fs::create_dir_all(parent).unwrap();
    }
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    for case in cases() {
        // The inspected images are the executed images.
        if let Some(parent) = &published {
            case.image
                .publish_debug_bundle(&parent.join(case.name), &case.inspection)
                .unwrap();
        }
        let resources = case.debug.resources();
        let inputs = case.debug.inputs();
        let out_len = resources[inputs].elements as usize;
        let (got, cubins) = match case.name {
            "histogram" => {
                let (length, bins) = (resources[0].elements, resources[1].elements);
                let indices = (0..length).map(|_| rng.next() % bins).collect::<Vec<_>>();
                let mut want = vec![0u32; bins as usize];
                for &index in &indices {
                    want[index as usize] += 1;
                }
                let (got, cubins) = execute(
                    &mut runtime,
                    stream,
                    &case.image,
                    &[(U32, u32_bytes(&indices))],
                    (U32, u32_bytes(&vec![0xDEAD_BEEF; bins as usize])),
                );
                assert_eq!(words(&got), want, "histogram counts are bit-exact");
                (got, cubins)
            }
            "reduce" | "scan" => {
                let input = (0..resources[0].elements)
                    .map(|_| rng.next())
                    .collect::<Vec<_>>();
                let want = if case.name == "reduce" {
                    vec![input.iter().fold(0u32, |a, &b| a.wrapping_add(b))]
                } else {
                    let mut running = 0u32;
                    input
                        .iter()
                        .map(|&v| {
                            let before = running;
                            running = running.wrapping_add(v);
                            before
                        })
                        .collect()
                };
                let (got, cubins) = execute(
                    &mut runtime,
                    stream,
                    &case.image,
                    &[(U32, u32_bytes(&input))],
                    (U32, u32_bytes(&vec![0xDEAD_BEEF; out_len])),
                );
                assert_eq!(words(&got), want, "{} is bit-exact", case.name);
                (got, cubins)
            }
            "transpose" => {
                let (rows, columns) = (20usize, 30usize);
                let input = tile_data(rows * columns, 7);
                let mut want = vec![0.0f32; rows * columns];
                for r in 0..rows {
                    for c in 0..columns {
                        want[c * rows + r] = input[r * columns + c];
                    }
                }
                let (got, cubins) = execute(
                    &mut runtime,
                    stream,
                    &case.image,
                    &[(F32, f32_bytes(&input))],
                    (F32, f32_bytes(&vec![9.0; rows * columns])),
                );
                let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
                assert_eq!(bits(&floats(&got)), bits(&want), "transpose is bit-exact");
                (got, cubins)
            }
            "softmax" => {
                let shape = SoftmaxShape { rows: 4, cols: 300 };
                let x = tile_data(1200, 11)
                    .iter()
                    .map(|v| v * 20.0)
                    .collect::<Vec<_>>();
                let mut want = vec![0.0f32; 1200];
                softmax::evaluate(shape, &x, &mut want).unwrap();
                let (got, cubins) = execute(
                    &mut runtime,
                    stream,
                    &case.image,
                    &[(F32, f32_bytes(&x))],
                    (F32, f32_bytes(&vec![9.0; 1200])),
                );
                let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
                assert_eq!(
                    bits(&floats(&got)),
                    bits(&want),
                    "softmax equals its definition"
                );
                (got, cubins)
            }
            "tile-matmul" | "tile-matmul-tiled-cpasync" => {
                let (m, k, n) = (40usize, 50usize, 60usize);
                let a = tile_data(m * k, 21);
                let b = tile_data(k * n, 22);
                // Independent oracle: separate multiply and add in ascending k.
                let mut want = vec![0.0f32; m * n];
                for i in 0..m {
                    for j in 0..n {
                        let mut sum = 0.0f32;
                        for p in 0..k {
                            let product = a[i * k + p] * b[p * n + j];
                            sum += product;
                        }
                        want[i * n + j] = sum;
                    }
                }
                let (got, cubins) = execute(
                    &mut runtime,
                    stream,
                    &case.image,
                    &[(F32, f32_bytes(&a)), (F32, f32_bytes(&b))],
                    (F32, f32_bytes(&vec![9.0; m * n])),
                );
                let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
                assert_eq!(
                    bits(&floats(&got)),
                    bits(&want),
                    "{} is bit-exact",
                    case.name
                );
                (got, cubins)
            }
            // The tensor-core schedule rounds inputs to f16: compiled and inspected on every
            // host, not executed here.
            _ => continue,
        };
        assert!(!got.is_empty());
        // Same cubin digests as the inspected bundle.
        let sealed = case
            .image
            .images()
            .iter()
            .map(|image| image.cubin_sha256().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(cubins, sealed, "{}", case.name);
        if let Some(parent) = &published {
            let receipt = json(
                &fs::read_to_string(parent.join(case.name).join("program-receipt.json")).unwrap(),
            );
            let bundled = receipt["kernels"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row["cubinSha256"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>();
            assert_eq!(cubins, bundled, "{}", case.name);
        }
        println!(
            "{}: executed {} debug-sealed image(s) {:?}",
            case.name,
            cubins.len(),
            cubins
        );
    }
    runtime.destroy_stream(stream).unwrap();
    runtime.dispose().unwrap();
    assert_eq!(runtime.snapshot().allocated_bytes, 0);
    assert_eq!(runtime.snapshot().pending_jobs, 0);
}
