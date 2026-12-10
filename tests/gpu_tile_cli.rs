//! P006-T01: `khan build <tile source> --target nvptx64` reproduces the library-built tile
//! cubins byte for byte, and every non-tile source keeps its existing diagnostics.
//!
//! The positive test needs the pinned `llc` and `ptxas` on `PATH` (like the other native-image
//! tests) and skips with a message when either is missing. Set `KHAN_GPU_TILE_CLI_RECEIPT=/new/
//! path.json` to also write the reproduction receipt.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use khan::gpu::{self, NvidiaArchitecture};
use khan::gpu_collective_source::Limits;
use khan::gpu_tile::{self as tile, RightLayout};
use khan::gpu_tile_nvptx as lowering;
use khan::gpu_tile_plan::MatmulShape;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

const MATMUL: &str = include_str!("../examples/gpu-ports/tile-matmul.kh");
const MATMUL_RELU: &str = include_str!("../examples/gpu-ports/tile-matmul-relu.kh");
const SAXPY_RELU: &str = include_str!("../examples/gpu-ports/saxpy-relu.kh");
const RECEIPT: &str =
    include_str!("../evidence/gpu-ports/rtx5080-tile-matmul-receipt-2026-12-10.json");
const SM120: NvidiaArchitecture = NvidiaArchitecture::Sm120;
const NAMES: [&str; 3] = ["a", "b", "c"];

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.host.max_work = 1_000_000_000;
    limits
}

fn tools_available() -> bool {
    ["llc", "ptxas"].iter().all(|tool| {
        Command::new(tool)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    })
}

/// A private fresh directory per test.
fn scratch(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "khan-gpu-tile-cli-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn khan(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(args)
        .output()
        .unwrap()
}
fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
fn example(name: &str) -> String {
    format!("{}/examples/gpu-ports/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn cubin_of(artifact: &gpu::NvptxArtifact) -> Vec<u8> {
    artifact
        .compile_ptx(Path::new("llc"))
        .unwrap()
        .compile_cubin(Path::new("ptxas"))
        .unwrap()
        .cubin()
        .to_vec()
}
fn sha(bytes: &[u8]) -> String {
    khan::digest::sha256_hex(bytes)
}
fn source_cubin(source: &str, shape: MatmulShape) -> String {
    let checked = tile::compile(source, shape, &limits()).unwrap();
    let program = lowering::lower_source(&checked, SM120).unwrap();
    sha(&cubin_of(&program.kernels()[0]))
}
fn ir_cubin(shape: MatmulShape, relu: bool, right: RightLayout) -> String {
    let checked = tile::verify(tile::matmul_program(shape, relu, right, NAMES)).unwrap();
    let program = lowering::lower_ir(&checked, SM120).unwrap();
    sha(&cubin_of(&program.kernels()[0]))
}
fn receipt_digests() -> Vec<String> {
    let receipt: serde_json::Value = serde_json::from_str(RECEIPT).unwrap();
    receipt["cubinSha256"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d.as_str().unwrap().to_owned())
        .collect()
}

fn cli_cubin(dir: &Path, stem: &str, source: &str) -> (Vec<String>, String) {
    let out = dir.join(format!("{stem}.cubin"));
    let args = [
        "build",
        source,
        "--target",
        "nvptx64",
        "--gpu-arch",
        "sm_120",
        "--emit",
        "cubin",
        "-o",
        out.to_str().unwrap(),
    ];
    let result = khan(&args);
    assert!(result.status.success(), "{}", stderr(&result));
    (
        args.iter().map(|a| (*a).to_owned()).collect(),
        sha(&std::fs::read(&out).unwrap()),
    )
}

#[test]
fn cli_cubins_equal_the_library_cubins_and_receipt_digests() {
    if !tools_available() {
        eprintln!("skipping: pinned llc/ptxas are not on PATH");
        return;
    }
    let dir = scratch("cubin");
    let expected = receipt_digests();
    assert_eq!(expected.len(), 4);
    let small = MatmulShape::rank2(1, 1, 1);
    let ragged = MatmulShape::rank3(3, 17, 9, 10);
    let mut entries = Vec::new();
    let mut matched = std::collections::BTreeSet::new();
    for (stem, relu, text) in [
        ("tile-matmul", false, MATMUL),
        ("tile-matmul-relu", true, MATMUL_RELU),
    ] {
        let source = example(&format!("{stem}.kh"));
        let (command, cli) = cli_cubin(&dir, stem, &source);
        // Shape independence: the library image is identical for any shape.
        let library = source_cubin(text, small);
        assert_eq!(library, source_cubin(text, ragged), "{stem}: shape-free");
        assert_eq!(
            cli, library,
            "{stem}: CLI cubin equals library lower_source"
        );
        assert!(
            expected.contains(&cli),
            "{stem}: cubin {cli} not in receipt"
        );
        matched.insert(cli.clone());
        entries.push((stem, relu, command, cli));
    }
    assert_eq!(matched.len(), 2);

    // Where the other expected digests come from: the IR-only builds.
    let mut library_builds = Vec::new();
    for relu in [false, true] {
        for (right, name) in [
            (RightLayout::Stored, "stored"),
            (RightLayout::Transposed, "transposed"),
        ] {
            library_builds.push((
                relu,
                name,
                ir_cubin(MatmulShape::rank2(9, 9, 9), relu, right),
            ));
        }
    }
    let mut unmatched = Vec::new();
    for digest in expected.iter().filter(|d| !matched.contains(*d)) {
        let origin: Vec<_> = library_builds
            .iter()
            .filter(|(_, _, d)| d == digest)
            .map(|(relu, right, _)| {
                format!(
                    "lower_ir(matmul_program(shape, relu={relu}, RightLayout::{}, names))",
                    if *right == "stored" {
                        "Stored"
                    } else {
                        "Transposed"
                    }
                )
            })
            .collect();
        assert!(!origin.is_empty(), "no library build reproduces {digest}");
        // Source compilation always builds RightLayout::Stored, so a Transposed-only digest has
        // no source spelling.
        assert!(
            library_builds
                .iter()
                .filter(|(_, right, _)| *right == "stored")
                .all(|(_, _, d)| d != digest),
            "{digest} would equal a stored-layout (source expressible) image"
        );
        unmatched.push(serde_json::json!({
            "sha256": digest,
            "reason": "reproduced only by the IR-only transposed-right-layout program; source `tile::compile` always builds RightLayout::Stored, so no `a b c gpu.tensor.matmul[.relu]` source spells it",
            "libraryBuilds": origin,
        }));
    }
    assert_eq!(unmatched.len(), 2);

    if let Ok(path) = std::env::var("KHAN_GPU_TILE_CLI_RECEIPT") {
        let receipt = serde_json::json!({
            "schemaVersion": 1,
            "kind": "khan-gpu-tile-matmul-cli-reproduction",
            "task": "P006-T01",
            "receipt": "rtx5080-tile-matmul-receipt-2026-12-10.json",
            "architecture": "sm_120",
            "workgroupSize": "none (tile images use the fixed 64-lane schedule; other values are rejected, 64 is accepted)",
            "builds": entries.iter().map(|(stem, relu, command, cli)| serde_json::json!({
                "source": format!("khan/examples/gpu-ports/{stem}.kh"),
                "sourceSha256": sha(if *relu { MATMUL_RELU } else { MATMUL }.as_bytes()),
                "command": format!("khan {}", command.join(" ")),
                "cliCubinSha256": cli,
                "libraryLowerSourceCubinSha256": cli,
                "shapeIndependent": "library lower_source cubins for shapes 1x1x1 and 3x17x9x10 are byte-identical",
            })).collect::<Vec<_>>(),
            "expectedCubinSha256": expected,
            "matchedByCli": matched,
            "matchedCount": matched.len(),
            "expectedCount": expected.len(),
            "unmatched": unmatched,
            "libraryIrBuilds9x9x9": library_builds.iter().map(|(relu, right, digest)| serde_json::json!({
                "relu": relu, "rightLayout": right, "cubinSha256": digest,
            })).collect::<Vec<_>>(),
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
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn emit_llvm_for_tile_sources_is_the_library_artifact() {
    let dir = scratch("text");
    for (stem, text) in [("tile-matmul", MATMUL), ("tile-matmul-relu", MATMUL_RELU)] {
        let checked = tile::compile(text, MatmulShape::rank2(1, 1, 1), &limits()).unwrap();
        let program = lowering::lower_source(&checked, SM120).unwrap();
        let artifact = &program.kernels()[0];
        let source = example(&format!("{stem}.kh"));
        let ll = dir.join(format!("{stem}.ll"));
        let result = khan(&[
            "build",
            &source,
            "--target",
            "nvptx64",
            "--gpu-arch",
            "sm_120",
            "--emit",
            "llvm",
            "-o",
            ll.to_str().unwrap(),
        ]);
        assert!(result.status.success(), "{}", stderr(&result));
        assert_eq!(std::fs::read_to_string(&ll).unwrap(), artifact.llvm_ir());
        assert!(dir.join(format!("{stem}.nv.reflect.json")).is_file());
        assert!(dir.join(format!("{stem}.nv.json")).is_file());
        // Explicit 64 equals the fixed schedule and is accepted.
        let ll64 = dir.join(format!("{stem}-64.ll"));
        let result = khan(&[
            "build",
            &source,
            "--target",
            "nvptx64",
            "--gpu-arch",
            "sm_120",
            "--workgroup-size",
            "64",
            "--emit",
            "llvm",
            "-o",
            ll64.to_str().unwrap(),
        ]);
        assert!(result.status.success(), "{}", stderr(&result));
        assert_eq!(
            std::fs::read(&ll).unwrap(),
            std::fs::read(&ll64).unwrap(),
            "explicit 64 is the same image"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn tile_images_reject_workgroup_sizes_other_than_the_fixed_64_lanes() {
    let dir = scratch("workgroup");
    for size in ["1", "256"] {
        let out = dir.join(format!("w{size}.ll"));
        let result = khan(&[
            "build",
            &example("tile-matmul.kh"),
            "--target",
            "nvptx64",
            "--gpu-arch",
            "sm_120",
            "--workgroup-size",
            size,
            "--emit",
            "llvm",
            "-o",
            out.to_str().unwrap(),
        ]);
        assert!(!result.status.success());
        let text = stderr(&result);
        assert!(
            text.contains("fixed 64-lane schedule")
                && text.contains(&format!("--workgroup-size {size} is not supported")),
            "{text}"
        );
        assert!(!out.exists(), "no artifact on refusal");
    }
    let _ = std::fs::remove_dir_all(dir);
}

fn write_source(dir: &Path, name: &str, text: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path.to_str().unwrap().to_owned()
}
fn build_llvm(dir: &Path, source: &str) -> Output {
    let out = dir.join("out.ll");
    let _ = std::fs::remove_file(&out);
    khan(&[
        "build",
        source,
        "--target",
        "nvptx64",
        "--gpu-arch",
        "sm_120",
        "--emit",
        "llvm",
        "-o",
        out.to_str().unwrap(),
    ])
}

#[test]
fn malformed_tile_sources_report_the_tile_diagnostics_and_other_tensor_words_the_old_one() {
    let dir = scratch("negative");
    let head = "kernel k(in a Buffer<f32>, in b Buffer<f32>, inout c Buffer<f32>)";
    let cases: [(&str, String); 4] = [
        (
            "wrong-binding-types.kh",
            "kernel k(in a Buffer<u32>, in b Buffer<f32>, inout c Buffer<f32>) { a b c gpu.tensor.matmul }"
                .into(),
        ),
        (
            "two-tensor-words.kh",
            format!("{head} {{ a b c gpu.tensor.matmul gpu.tensor.matmul }}"),
        ),
        (
            "wrong-operand-order.kh",
            format!("{head} {{ b a c gpu.tensor.matmul.relu }}"),
        ),
        (
            "wrong-binding-count.kh",
            "kernel k(in a Buffer<f32>, inout c Buffer<f32>) { a a c gpu.tensor.matmul }".into(),
        ),
    ];
    for (name, text) in &cases {
        let path = write_source(&dir, name, text);
        let library = tile::compile(text, MatmulShape::rank2(1, 1, 1), &limits())
            .expect_err("library refuses the malformed tile source");
        let result = build_llvm(&dir, &path);
        assert_eq!(result.status.code(), Some(1), "{name}");
        let text = stderr(&result);
        assert!(
            text.contains(&format!("{}: {}", library.code, library.message)),
            "{name}: CLI diagnostic differs from the library's {library:?}: {text}"
        );
        assert!(!dir.join("out.ll").exists(), "{name}: no artifact");
    }
    // Pin the typed codes themselves.
    let codes = |text: &str| {
        tile::compile(text, MatmulShape::rank2(1, 1, 1), &limits())
            .unwrap_err()
            .code
    };
    assert_eq!(codes(&cases[0].1), "E0503");
    assert_eq!(codes(&cases[2].1), "E0501");

    // Any other tensor word keeps the elementwise diagnostic, exactly as before.
    let softmax = format!("{head} {{ a b c gpu.tensor.softmax }}");
    let path = write_source(&dir, "softmax.kh", &softmax);
    let elementwise = gpu::compile(&softmax, &Default::default(), &Default::default())
        .expect_err("elementwise refuses");
    assert_eq!(elementwise.code, "E0503");
    let result = build_llvm(&dir, &path);
    assert_eq!(result.status.code(), Some(1));
    let text = stderr(&result);
    assert!(
        text.contains("E0503: unsupported GPU word/call/collective: gpu.tensor.softmax"),
        "{text}"
    );
    assert!(text.contains(&elementwise.message), "{text}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn webgpu_wgsl_still_refuses_tile_sources_with_the_unchanged_diagnostic() {
    let dir = scratch("wgsl");
    for stem in ["tile-matmul", "tile-matmul-relu"] {
        let text = std::fs::read_to_string(example(&format!("{stem}.kh"))).unwrap();
        let elementwise =
            gpu::compile(&text, &Default::default(), &Default::default()).unwrap_err();
        let out = dir.join(format!("{stem}.wgsl"));
        let result = khan(&[
            "build",
            &example(&format!("{stem}.kh")),
            "--target",
            "webgpu-wgsl",
            "-o",
            out.to_str().unwrap(),
        ]);
        assert_eq!(result.status.code(), Some(1));
        let message = stderr(&result);
        assert!(
            message.contains(&format!("{}: {}", elementwise.code, elementwise.message)),
            "{message}"
        );
        assert!(!out.exists());
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn elementwise_nvptx_builds_are_unchanged() {
    if !tools_available() {
        eprintln!("skipping: pinned llc/ptxas are not on PATH");
        return;
    }
    let dir = scratch("elementwise");
    let source = example("saxpy-relu.kh");
    for size in [None, Some("1"), Some("64"), Some("256")] {
        let out = dir.join(format!("saxpy-{}.cubin", size.unwrap_or("default")));
        let mut args = vec![
            "build",
            &source,
            "--target",
            "nvptx64",
            "--gpu-arch",
            "sm_120",
            "--emit",
            "cubin",
            "-o",
            out.to_str().unwrap(),
        ];
        if let Some(size) = size {
            args.extend(["--workgroup-size", size]);
        }
        let result = khan(&args);
        assert!(result.status.success(), "{}", stderr(&result));
        let schedule = gpu::Schedule {
            workgroup_size: size.map_or(gpu::Schedule::default().workgroup_size, |s| {
                s.parse().unwrap()
            }),
        };
        let kernel = gpu::compile(SAXPY_RELU, &Default::default(), &schedule).unwrap();
        let artifact = gpu::emit_nvptx(
            &kernel,
            &gpu::NvptxOptions {
                architecture: SM120,
            },
        )
        .unwrap();
        assert_eq!(
            sha(&std::fs::read(&out).unwrap()),
            sha(&cubin_of(&artifact)),
            "workgroup {size:?}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}
