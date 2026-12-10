//! WGSL target for the whole-tensor u32 histogram (`tensor.histogram`): source-checked, package-emitting,
//! offline-validated by the installed Naga. Browser/device execution is exercised separately
//! (`web/test/histogram-runtime.test.mjs`, `web/qualification/run-webgpu.mjs`).
use khan::gpu::{Access, GpuType};
use khan::gpu_collective_source::Limits;
use khan::gpu_collective_wgsl::{
    HISTOGRAM_MAX_EXTENT, HISTOGRAM_PROFILE, Limits as TargetLimits, emit_histogram,
};
use khan::gpu_collectives::{
    self as host, Guard, Operation, Program, Scan, Shape, Step, TensorDesc, TileShape,
};
use khan::gpu_histogram;
use khan::source::Span;
use serde_json::Value;
use std::{fs, path::PathBuf, process::Command};

const SOURCE: &str = include_str!("../examples/gpu-ports/histogram.kh");

fn checked(length: u32, bins: u32) -> gpu_histogram::CheckedSource {
    // The largest extents need the stress-ceiling host work admission; smaller ones fit the default.
    let mut limits = Limits::default();
    limits.host.max_work = khan::gpu_collective_source::MAX_REFERENCE_WORK;
    gpu_histogram::compile(SOURCE, length, bins, &limits).unwrap()
}

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("khan-hist-wgsl-{label}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn package_is_canonical_exact_and_bound_to_its_extents() {
    for (length, bins) in [
        (0, 0),
        (0, 5),
        (7, 0),
        (1, 1),
        (64, 3),
        (65, 251),
        (1_048_576, 1_048_576),
    ] {
        let source = checked(length, bins);
        let artifact = emit_histogram(source.host_semantics(), &TargetLimits::default()).unwrap();
        assert_eq!(artifact.length(), length);
        assert_eq!(artifact.bins(), bins);
        let package: Value = serde_json::from_slice(artifact.package_bytes()).unwrap();
        assert_eq!(package["kind"], "khan-histogram-package");
        assert_eq!(package["wgsl"], artifact.wgsl());
        let reflection = &package["reflection"];
        assert_eq!(reflection["profile"], HISTOGRAM_PROFILE);
        assert_eq!(reflection["logicalLength"], length);
        assert_eq!(reflection["binCount"], bins);
        assert_eq!(
            reflection["dispatch"]["groupsX"],
            u64::from(length).div_ceil(64)
        );
        assert_eq!(reflection["faultProtocol"]["kind"], "histogram-min-index-0");
        assert_eq!(reflection["faultProtocol"]["keyCount"], length);
        assert_eq!(
            artifact.sha256(),
            khan::digest::sha256_hex(artifact.package_bytes())
        );
        assert_eq!(*artifact.package_bytes().last().unwrap(), b'\n');
        // Deterministic: the same checked source emits identical bytes.
        let again = emit_histogram(
            checked(length, bins).host_semantics(),
            &TargetLimits::default(),
        )
        .unwrap();
        assert_eq!(again.package_bytes(), artifact.package_bytes());
    }
}

#[test]
fn emitted_shader_is_the_fixed_web_literal_and_naga_validates_it() {
    let artifact =
        emit_histogram(checked(9, 4).host_semantics(), &TargetLimits::default()).unwrap();
    let module = include_str!("../web/shaders/histogram-u32-w64.mjs");
    assert!(
        module.contains(artifact.wgsl()),
        "Rust and web must embed the same literal"
    );
    let version = Command::new("naga")
        .arg("--version")
        .output()
        .expect("Naga executable unavailable");
    assert_eq!(String::from_utf8(version.stdout).unwrap().trim(), "31.0.1");
    let dir = scratch("naga");
    let path = dir.join("histogram.wgsl");
    fs::write(&path, artifact.wgsl()).unwrap();
    let result = Command::new("naga")
        .args(["--capabilities", "none"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stderr),
        artifact.wgsl()
    );
    // Control: a mutant that stores through a read-only binding is rejected, so the validator can fail.
    let bad = artifact
        .wgsl()
        .replace("array<atomic<u32>>", "array<u32>")
        .replace("atomicAdd(&counts[bin], 1u)", "counts[bin] = 1u");
    let mutant = dir.join("mutant.wgsl");
    fs::write(
        &mutant,
        bad.replace(
            "var<storage, read_write> counts",
            "var<storage, read> counts",
        ),
    )
    .unwrap();
    assert!(
        !Command::new("naga")
            .args(["--capabilities", "none"])
            .arg(&mutant)
            .output()
            .unwrap()
            .status
            .success()
    );
    fs::remove_dir_all(dir).unwrap();
}

fn try_program(
    operation: Operation,
    tensors: Vec<TensorDesc>,
) -> Result<host::CheckedProgram, khan::source::Diagnostic> {
    host::verify(
        Program {
            tensors,
            steps: vec![Step {
                operation,
                tile: TileShape::new(&[1]).unwrap(),
                guard: Guard::Uniform,
                span: Span::default(),
            }],
        },
        &host::Limits::default(),
    )
}
fn program(operation: Operation, tensors: Vec<TensorDesc>) -> host::CheckedProgram {
    try_program(operation, tensors).unwrap()
}
fn tensor(id: u64, element: GpuType, access: Access, length: u64) -> TensorDesc {
    TensorDesc::contiguous(id, element, access, Shape::new(&[length]).unwrap(), true)
}

#[test]
fn cpu_witness_for_other_operations_roles_or_types_is_not_a_histogram_target() {
    let limits = TargetLimits::default();
    // A different operation over the same roles.
    let other = program(
        Operation::ExclusiveScan {
            input: 0,
            output: 1,
            axis: 0,
            kind: Scan::ModuloAdd,
        },
        vec![
            tensor(1, GpuType::U32, Access::Read, 4),
            tensor(2, GpuType::U32, Access::InOut, 4),
        ],
    );
    assert!(emit_histogram(&other, &limits).is_err());
    // i32 counts are not admitted (only u32).
    assert!(
        try_program(
            Operation::Histogram {
                input: 0,
                output: 1
            },
            vec![
                tensor(1, GpuType::U32, Access::Read, 4),
                tensor(2, GpuType::I32, Access::InOut, 4)
            ],
        )
        .is_err()
    );
    // Roles with swapped access are refused.
    assert!(
        try_program(
            Operation::Histogram {
                input: 0,
                output: 1
            },
            vec![
                tensor(1, GpuType::U32, Access::InOut, 4),
                tensor(2, GpuType::U32, Access::Read, 4)
            ],
        )
        .is_err()
    );
    // An inout index tensor passes the host witness but is not the admitted role layout.
    let writable_indices = program(
        Operation::Histogram {
            input: 0,
            output: 1,
        },
        vec![
            tensor(1, GpuType::U32, Access::InOut, 4),
            tensor(2, GpuType::U32, Access::InOut, 4),
        ],
    );
    assert!(emit_histogram(&writable_indices, &limits).is_err());
    // Control: the genuine program passes.
    let good = program(
        Operation::Histogram {
            input: 0,
            output: 1,
        },
        vec![
            tensor(1, GpuType::U32, Access::Read, 4),
            tensor(2, GpuType::U32, Access::InOut, 4),
        ],
    );
    assert!(emit_histogram(&good, &limits).is_ok());
    // The source front end already refuses extents beyond the target cap.
    assert!(
        gpu_histogram::compile(
            SOURCE,
            (HISTOGRAM_MAX_EXTENT + 1) as u32,
            1,
            &Limits::default()
        )
        .is_err()
    );
}

#[test]
fn cli_emits_the_same_package_and_refuses_inconsistent_options() {
    let dir = scratch("cli");
    let kernel = dir.join("histogram.kh");
    fs::write(&kernel, SOURCE).unwrap();
    let out = dir.join("histogram.json");
    let built = Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(["build"])
        .arg(&kernel)
        .args([
            "--target",
            "webgpu-histogram",
            "--logical-length",
            "13",
            "--bins",
            "5",
            "-o",
        ])
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let expected =
        emit_histogram(checked(13, 5).host_semantics(), &TargetLimits::default()).unwrap();
    assert_eq!(fs::read(&out).unwrap(), expected.package_bytes());
    let stdout = String::from_utf8_lossy(&built.stdout);
    assert!(stdout.contains(expected.sha256()), "{stdout}");
    for args in [
        vec!["--target", "webgpu-histogram", "--logical-length", "13"],
        vec!["--target", "webgpu-histogram", "--bins", "5"],
        vec!["--target", "webgpu-wgsl", "--bins", "5"],
    ] {
        let refused = Command::new(env!("CARGO_BIN_EXE_khan"))
            .args(["build"])
            .arg(&kernel)
            .args(&args)
            .arg("-o")
            .arg(dir.join("x.json"))
            .output()
            .unwrap();
        assert!(!refused.status.success(), "{args:?}");
    }
    assert!(!dir.join("x.json").exists());
    fs::remove_dir_all(dir).unwrap();
}
