//! Real-input assertions for GPU backend spec rules (gpu.md, gpu-native-debug.md,
//! ADR-K007..K016 GPU obligations). Everything here is compile/emit/verify
//! evidence: no test launches a device kernel, and none depends on a device.
#[path = "common/exec_fixture.rs"]
mod exec_fixture;
#[path = "common/pinned_tools.rs"]
mod pinned_tools;
use khan::digest::sha256_hex;
use khan::gpu::{self, GpuLimits, Scalar, Schedule, StorageData};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const SAXPY: &str = include_str!("../examples/saxpy.kh");

/// Unique per-process directory, removed on drop even when an assertion fails.
struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "khan-spec-gpu-backends-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.path(name);
        fs::write(&path, text).unwrap();
        path
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn khan(args: &[&dyn AsRef<std::ffi::OsStr>]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_khan"));
    for arg in args {
        command.arg(arg.as_ref());
    }
    command.output().expect("khan CLI must be runnable")
}
fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}
fn json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}
fn compile(source: &str) -> gpu::CheckedKernel {
    gpu::compile(source, &GpuLimits::default(), &Schedule::default()).unwrap()
}
fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}
fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join(name)
}

const KERNEL_A: &str = "kernel a(in x Buffer<f32>, inout y Buffer<f32>) { y gpu.index x gpu.index gpu.load gpu.store }";
const KERNEL_B: &str = "kernel b(in x Buffer<f32>, inout y Buffer<f32>) { y gpu.index x gpu.index gpu.load gpu.store }";

// ---------------------------------------------------------------- GPU-003
#[test]
fn gpu_003_exactly_one_kernel_declaration_per_source() {
    // One declaration is the accepted unit.
    compile(KERNEL_A);
    // Two declarations are rejected by the independent kernel parser with the
    // exact baseline code, located at the second declaration.
    let two = format!("{KERNEL_A}\n{KERNEL_B}\n");
    let diagnostic = gpu::compile(&two, &GpuLimits::default(), &Schedule::default()).unwrap_err();
    assert_eq!(diagnostic.code, "E0501");
    assert_eq!(
        diagnostic.message,
        "GPU baseline requires one kernel and an empty final stack"
    );
    assert_eq!(diagnostic.span.start, two.rfind("kernel b").unwrap());

    // The same rejection through the real CLI; no artifact is created.
    let dir = Scratch::new("gpu003");
    let source = dir.write("two.kh", &two);
    let out = dir.path("two.wgsl");
    let result = khan(&[&"build", &source, &"--target", &"webgpu-wgsl", &"-o", &out]);
    assert_eq!(result.status.code(), Some(1));
    assert!(
        stderr(&result)
            .contains("2:1: E0501: GPU baseline requires one kernel and an empty final stack"),
        "{}",
        stderr(&result)
    );
    assert!(!out.exists());
    assert!(!dir.path("two.reflect.json").exists());

    // The scalar parser retains its own contract: a scalar program is not a
    // kernel and is rejected by the GPU parser rather than silently accepted.
    let scalar = gpu::compile("fn main() {}", &GpuLimits::default(), &Schedule::default());
    assert!(scalar.is_err());
}

// ---------------------------------------------------------------- GPU-014
#[test]
fn gpu_014_local_booleans_support_eq_ne_and_or_and_select_conditions() {
    // Result is `cond ? 1u32 : 0u32`; select order is `otherwise selected condition`.
    type BoolCase = (&'static str, &'static str, fn(bool, bool) -> bool);
    let cases: [BoolCase; 4] = [
        ("==", "==", |p, q| p == q),
        ("!=", "!=", |p, q| p != q),
        ("and", "&&", |p, q| p && q),
        ("or", "||", |p, q| p || q),
    ];
    for (word, wgsl_operator, oracle) in cases {
        let source = format!(
            "kernel k(inout y Buffer<u32>, p bool, q bool) {{ y gpu.index 0u32 1u32 p q {word} select gpu.store }}"
        );
        let kernel = compile(&source);
        let artifact = gpu::emit(&kernel, "bool.kh").unwrap();
        assert!(
            artifact.wgsl.contains(&format!(" {wgsl_operator} ")),
            "{word}: {}",
            artifact.wgsl
        );
        for p in [false, true] {
            for q in [false, true] {
                let out = gpu::evaluate(
                    &kernel,
                    1,
                    &[Scalar::Bool(p), Scalar::Bool(q)],
                    vec![StorageData::U32(vec![7])],
                )
                .unwrap();
                assert_eq!(
                    out[0],
                    StorageData::U32(vec![u32::from(oracle(p, q))]),
                    "{word} {p} {q}"
                );
            }
        }
    }
    // A local boolean produced by a comparison feeds and/or and select.
    let kernel = compile(
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { y gpu.index 0u32 1u32 x gpu.index gpu.load 3u32 > x gpu.index gpu.load 9u32 < and select gpu.store }",
    );
    let xs = [0u32, 3, 4, 8, 9, 10];
    let out = gpu::evaluate(
        &kernel,
        6,
        &[],
        vec![StorageData::U32(xs.to_vec()), StorageData::U32(vec![5; 6])],
    )
    .unwrap();
    assert_eq!(out[1], StorageData::U32(vec![0, 0, 1, 1, 0, 0]));
}

// ------------------------------------------------- GPU-033 / GPU-036 / GPU-022
fn saxpy_cli(dir: &Scratch) -> (PathBuf, PathBuf) {
    let source = example("saxpy.kh");
    let wgsl = dir.path("saxpy.wgsl");
    let result = khan(&[
        &"build",
        &source,
        &"--target",
        &"webgpu-wgsl",
        &"--workgroup-size",
        &"64",
        &"-o",
        &wgsl,
    ]);
    assert!(result.status.success(), "{}", stderr(&result));
    (wgsl, dir.path("saxpy.reflect.json"))
}

#[test]
fn gpu_033_binding_layout_is_data_then_params_then_fault_in_group_zero_with_exact_usages() {
    let dir = Scratch::new("gpu033");
    let (wgsl, reflection) = saxpy_cli(&dir);
    let reflect = json(&reflection);
    let bindings = reflect["bindings"].as_array().unwrap();
    let rows: Vec<(u64, u64, &str, &str, u64)> = bindings
        .iter()
        .map(|b| {
            (
                b["group"].as_u64().unwrap(),
                b["binding"].as_u64().unwrap(),
                b["name"].as_str().unwrap(),
                b["role"].as_str().unwrap(),
                b["usage"].as_u64().unwrap(),
            )
        })
        .collect();
    // N = 2 data bindings: x, y at 0 and 1, uniform Params at N, fault at N+1.
    assert_eq!(
        rows,
        vec![
            (0, 0, "x", "storage", 140),
            (0, 1, "y", "storage", 140),
            (0, 2, "params", "uniform", 72),
            (0, 3, "fault", "fault", 140),
        ]
    );
    // 140 = STORAGE(128)|COPY_SRC(4)|COPY_DST(8); 72 = UNIFORM(64)|COPY_DST(8).
    assert_eq!(140, 128 | 4 | 8);
    assert_eq!(72, 64 | 8);
    let text = fs::read_to_string(&wgsl).unwrap();
    for declaration in [
        "@group(0) @binding(0) var<storage, read> b0: array<f32>;",
        "@group(0) @binding(1) var<storage, read_write> b1: array<f32>;",
        "@group(0) @binding(2) var<uniform> params: Params;",
        "@group(0) @binding(3) var<storage, read_write> fault: atomic<u32>;",
    ] {
        assert!(text.contains(declaration), "{declaration}\n{text}");
    }

    // The offsets follow N for a kernel with three data bindings.
    let kernel = compile(
        "kernel three(in a Buffer<u32>, in b Buffer<u32>, inout c Buffer<u32>) { c gpu.index a gpu.index gpu.load b gpu.index gpu.load gpu.add.wrap gpu.store }",
    );
    let artifact = gpu::emit(&kernel, "three.kh").unwrap();
    let reflect: Value = serde_json::from_str(&artifact.reflection).unwrap();
    let rows: Vec<(u64, u64, &str, u64)> = reflect["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            (
                b["group"].as_u64().unwrap(),
                b["binding"].as_u64().unwrap(),
                b["role"].as_str().unwrap(),
                b["usage"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            (0, 0, "storage", 140),
            (0, 1, "storage", 140),
            (0, 2, "storage", 140),
            (0, 3, "uniform", 72),
            (0, 4, "fault", 140),
        ]
    );
}

#[test]
fn gpu_036_final_wgsl_embeds_exactly_one_abi_comment_equal_to_the_reflection() {
    let dir = Scratch::new("gpu036");
    let (wgsl, reflection) = saxpy_cli(&dir);
    let text = fs::read_to_string(&wgsl).unwrap();
    assert_eq!(text.matches("// khan.abi ").count(), 1);
    let line = text
        .lines()
        .find(|line| line.starts_with("// khan.abi "))
        .unwrap();
    let abi: Value = serde_json::from_str(&line["// khan.abi ".len()..]).unwrap();
    let object = abi.as_object().unwrap();
    assert_eq!(object.len(), 3);
    assert_eq!(abi["schemaVersion"], 1);
    assert_eq!(abi["kind"], "khan-wgsl-abi");
    let reflect = json(&reflection);
    assert_eq!(abi["reflection"], reflect);
    // The float-domain flag is derived from checked value types.
    assert_eq!(reflect["numericContract"]["requiresFloatDomain"], true);

    // Integer-only artifact: the same derivation yields false, and a float
    // temporary under integer outputs yields true.
    let integer = gpu::emit(
        &compile("kernel k(in x Buffer<u32>, inout y Buffer<u32>) { y gpu.index x gpu.index gpu.load 1u32 gpu.add.wrap gpu.store }"),
        "int.kh",
    )
    .unwrap();
    let reflect: Value = serde_json::from_str(&integer.reflection).unwrap();
    assert_eq!(reflect["numericContract"]["requiresFloatDomain"], false);
    let line = integer
        .wgsl
        .lines()
        .find(|line| line.starts_with("// khan.abi "))
        .unwrap();
    let abi: Value = serde_json::from_str(&line["// khan.abi ".len()..]).unwrap();
    assert_eq!(abi["reflection"], reflect);
    let temporary = gpu::emit(
        &compile("kernel k(in x Buffer<f32>, inout y Buffer<u32>) { y gpu.index 0u32 1u32 x gpu.index gpu.load 0f32 > select gpu.store }"),
        "tmp.kh",
    )
    .unwrap();
    let reflect: Value = serde_json::from_str(&temporary.reflection).unwrap();
    assert_eq!(reflect["numericContract"]["requiresFloatDomain"], true);

    // The external receipt records the independently computed hashes without
    // referring to itself.
    let receipt = json(&dir.path("saxpy.gpu.json"));
    assert_eq!(
        receipt["wgsl"]["sha256"],
        sha256_hex(text.as_bytes()).as_str()
    );
    assert_eq!(
        receipt["reflection"]["sha256"],
        sha256_hex(&fs::read(&reflection).unwrap()).as_str()
    );
}

#[test]
fn gpu_022_bounds_min_lane_fault_abi_is_emitted_with_sentinel_atomic_min_and_ordered_guards() {
    let kernel = compile(SAXPY);
    let artifact = gpu::emit(&kernel, "saxpy.kh").unwrap();
    let reflect: Value = serde_json::from_str(&artifact.reflection).unwrap();
    assert_eq!(
        reflect["faultProtocol"],
        serde_json::json!({
            "kind": "bounds-min-lane-v0",
            "binding": 3,
            "initialValue": 4294967295u64,
            "faultCode": "R005",
            "completion": "queue-and-fault-readback",
            "failedOutputs": "invalid"
        })
    );
    assert_eq!(
        reflect["numericContract"]["shaderFaultCoverage"],
        "bounds-only"
    );
    assert_eq!(reflect["numericContract"]["domainProof"], "not-proved");
    // Logical padded tail first, then every storage arrayLength, then the access;
    // a short binding records the failing lane with atomicMin and returns.
    let wgsl = &artifact.wgsl;
    let tail = wgsl.find("if (i >= params.length) { return; }").unwrap();
    let physical = wgsl
        .find("if (i >= arrayLength(&b0) || i >= arrayLength(&b1)) {")
        .unwrap();
    let fault = wgsl.find("_ = atomicMin(&fault, i);").unwrap();
    let first_load = wgsl.find("= b0[").unwrap();
    assert!(tail < physical && physical < fault && fault < first_load);
    // The guard is a real conditional with an early return, never a select
    // over an access that already happened.
    let guarded = &wgsl[physical..first_load];
    assert!(guarded.contains("return;"));
    assert!(!wgsl.contains("select("));
    // Mutated-sentinel check: the sentinel value is u32 maximum and the fault
    // binding is the last binding, one past the Params uniform.
    assert_eq!(
        u32::MAX as u64,
        reflect["faultProtocol"]["initialValue"].as_u64().unwrap()
    );
}

// ------------------------------------------------------ canonical packages
/// Keys of the JSON object that starts at byte `start` (which must be `{`), in
/// document order. `serde_json::Value` sorts keys, so insertion order is read
/// from the bytes themselves.
fn object_keys(text: &str, start: usize) -> Vec<String> {
    let bytes = text.as_bytes();
    assert_eq!(bytes[start], b'{');
    let (mut depth, mut i, mut keys) = (0usize, start, Vec::new());
    let mut expect_key = false;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let begin = i + 1;
                i += 1;
                while bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                if depth == 1 && expect_key {
                    keys.push(text[begin..i].to_string());
                    expect_key = false;
                }
            }
            b'{' | b'[' => {
                depth += 1;
                if depth == 1 {
                    expect_key = true;
                }
            }
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return keys;
                }
            }
            b',' if depth == 1 => expect_key = true,
            _ => {}
        }
        i += 1;
    }
    panic!("unterminated object")
}
fn member_start(text: &str, key: &str) -> usize {
    let needle = format!("\"{key}\":");
    text.find(&needle).unwrap() + needle.len()
}
fn build_package(dir: &Scratch, args: &[&str], name: &str) -> (String, Vec<u8>) {
    let out = dir.path(name);
    let mut all: Vec<&dyn AsRef<std::ffi::OsStr>> = vec![&"build"];
    all.extend(args.iter().map(|a| a as &dyn AsRef<std::ffi::OsStr>));
    all.push(&"-o");
    all.push(&out);
    let result = khan(&all);
    assert!(result.status.success(), "{}", stderr(&result));
    (stdout(&result), fs::read(&out).unwrap())
}

// ---------------------------------------------------------------- GPU-100
#[test]
fn gpu_100_dag_package_is_canonical_closed_json_with_ordered_modules_and_sentinel_only_faults() {
    let dir = Scratch::new("gpu100");
    let reduce = fixture("collective-reduce.kh");
    let reduce = reduce.to_str().unwrap();
    for (source, length, operation) in [
        (reduce, "65", "reduce"),
        (
            fixture("collective-scan.kh").to_str().unwrap(),
            "4097",
            "scan",
        ),
    ] {
        let (message, bytes) = build_package(
            &dir,
            &[
                source,
                "--target",
                "webgpu-collective-dag",
                "--logical-length",
                length,
            ],
            &format!("{operation}.json"),
        );
        // Exactly one trailing newline and no other.
        assert_eq!(*bytes.last().unwrap(), b'\n');
        assert_eq!(bytes.iter().filter(|b| **b == b'\n').count(), 1);
        let text = String::from_utf8(bytes.clone()).unwrap();
        // The CLI reports the SHA-256 of every package byte.
        assert!(
            message.contains(&format!("sha256 {};", sha256_hex(&bytes))),
            "{message}"
        );
        // Closed top-level shape, in insertion order.
        assert_eq!(
            object_keys(&text, 0),
            ["schemaVersion", "kind", "reflection", "wgsl"]
        );
        assert!(text.starts_with(
            "{\"schemaVersion\":2,\"kind\":\"khan-collective-dag-package\",\"reflection\":{\"schemaVersion\":2,\"kind\":\"khan-wgsl-collective-dag\","
        ));
        // Module keys are ordered reduce, scan, scanTop, offset, fill.
        assert_eq!(
            object_keys(&text, member_start(&text, "wgsl")),
            ["reduce", "scan", "scanTop", "offset", "fill"]
        );
        let package: Value = serde_json::from_str(&text).unwrap();
        let reflection = &package["reflection"];
        assert_eq!(reflection["profile"], "tensor-modulo-add-u32-w64-dag-0");
        assert_eq!(reflection["operation"], operation);
        assert_eq!(reflection["workgroupSize"], serde_json::json!([64, 1, 1]));
        // Sentinel-only handoff: no sites, no keys, initial value u32MAX.
        let fault = &reflection["faultProtocol"];
        assert_eq!(fault["kind"], "collective-fault-min-site-0");
        assert_eq!(fault["initialValue"], 4294967295u64);
        assert_eq!(fault["sites"], serde_json::json!([]));
        assert_eq!(fault["keyCount"], 0);
        assert_eq!(fault["completion"], "queue-then-fault-readback");
        assert_eq!(fault["failedOutputs"], "all-invalid");
        // Compact serialization of the metadata: no pretty-printing whitespace
        // before the embedded shader strings begin.
        let metadata = &text[..member_start(&text, "wgsl")];
        assert!(!metadata.contains(": ") && !metadata.contains(", ") && !metadata.contains('\n'));
    }

    // Plan accounting stated by the spec for nonzero input.
    let (_, bytes) = build_package(
        &dir,
        &[
            reduce,
            "--target",
            "webgpu-collective-dag",
            "--logical-length",
            "65",
        ],
        "r65.json",
    );
    let package: Value = serde_json::from_slice(&bytes).unwrap();
    let r = &package["reflection"];
    let scratch_buffers = r["resources"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|resource| resource["role"] == "scratch")
        .count() as u64;
    assert_eq!(r["outputLength"], 1);
    assert_eq!(
        r["privateBytes"].as_u64().unwrap(),
        r["scratchBytes"].as_u64().unwrap() + 24 + 4
    );
    assert_eq!(r["privateResources"].as_u64().unwrap(), scratch_buffers + 4);
    // Input/output ids are zero/one; scratch follows allocation order.
    let ids: Vec<(u64, &str)> = r["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| (x["id"].as_u64().unwrap(), x["role"].as_str().unwrap()))
        .collect();
    assert_eq!(ids, [(0, "input"), (1, "output"), (2, "scratch")]);
    // Empty reduce: sentinel and two readbacks, 12 bytes, three resources.
    let (_, bytes) = build_package(
        &dir,
        &[
            reduce,
            "--target",
            "webgpu-collective-dag",
            "--logical-length",
            "0",
        ],
        "r0.json",
    );
    let package: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(package["reflection"]["privateBytes"], 12);
    assert_eq!(package["reflection"]["privateResources"], 3);
    // Empty scan reports zero for both.
    let (_, bytes) = build_package(
        &dir,
        &[
            fixture("collective-scan.kh").to_str().unwrap(),
            "--target",
            "webgpu-collective-dag",
            "--logical-length",
            "0",
        ],
        "s0.json",
    );
    let package: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(package["reflection"]["privateBytes"], 0);
    assert_eq!(package["reflection"]["privateResources"], 0);
}

// ---------------------------------------------------------------- GPU-110
#[test]
fn gpu_110_transpose_package_has_ordered_reflection_roles_uniform_words_and_limits() {
    let dir = Scratch::new("gpu110");
    let source = fixture("transpose-f32.kh");
    let source = source.to_str().unwrap();
    let expected_keys = [
        "profile",
        "elementType",
        "shape",
        "outputShape",
        "logicalLength",
        "entryPoint",
        "workgroupSize",
        "dispatch",
        "sharedBytes",
        "bindings",
        "uniformWords",
        "fault",
        "physicalWork",
        "privatePeakBytes",
        "privateResources",
        "totalPhysicalBytes",
        "requiredLimits",
    ];
    // (rows, columns, dispatch, work, private peak, resources, total, buffer bytes, dispatch max)
    type LaunchCase = (u32, u32, [u64; 3], u64, u64, u64, u64, u64, u64);
    let cases: [LaunchCase; 3] = [
        (2, 3, [1, 1, 1], 64, 48, 4, 96, 24, 1),
        (9, 17, [3, 2, 1], 384, 636, 4, 1860, 612, 3),
        (0, 5, [0, 0, 0], 0, 0, 0, 0, 0, 1),
    ];
    for (rows, columns, dispatch, work, private, resources, total, bytes, per_dimension) in cases {
        let (message, package) = build_package(
            &dir,
            &[
                source,
                "--target",
                "webgpu-transpose",
                "--rows",
                &rows.to_string(),
                "--columns",
                &columns.to_string(),
                "--gpu-reference-work",
                "1000000000",
            ],
            &format!("t{rows}x{columns}.json"),
        );
        assert_eq!(*package.last().unwrap(), b'\n');
        assert_eq!(package.iter().filter(|b| **b == b'\n').count(), 1);
        assert!(message.contains(&format!("sha256 {};", sha256_hex(&package))));
        let text = String::from_utf8(package).unwrap();
        assert!(text.starts_with(
            "{\"schemaVersion\":1,\"kind\":\"khan-transpose-package\",\"reflection\":{\"profile\":\"transpose-f32-bits-w8-0\","
        ));
        assert_eq!(
            object_keys(&text, 0),
            ["schemaVersion", "kind", "reflection", "wgsl"]
        );
        assert_eq!(
            object_keys(&text, member_start(&text, "reflection")),
            expected_keys
        );
        let value: Value = serde_json::from_str(&text).unwrap();
        let r = &value["reflection"];
        let length = u64::from(rows) * u64::from(columns);
        assert_eq!(r["shape"], serde_json::json!([rows, columns]));
        assert_eq!(r["outputShape"], serde_json::json!([columns, rows]));
        assert_eq!(r["logicalLength"], length);
        assert_eq!(r["entryPoint"], "khan_transpose");
        assert_eq!(r["workgroupSize"], serde_json::json!([8, 8, 1]));
        assert_eq!(r["sharedBytes"], 544);
        assert_eq!(r["dispatch"], serde_json::json!(dispatch));
        assert_eq!(r["physicalWork"], work);
        assert_eq!(r["privatePeakBytes"], private);
        assert_eq!(r["privateResources"], resources);
        assert_eq!(r["totalPhysicalBytes"], total);
        if length > 0 {
            // Public buffers cost 4L each; the complete plan is 8L + private peak.
            assert_eq!(private, 4 * length + 24);
            assert_eq!(total, 8 * length + private);
        }
        // input/read 0, output/read_write 1, fault/read_write 2, params/uniform 3.
        assert_eq!(
            r["bindings"],
            serde_json::json!([
                {"binding": 0, "role": "input", "access": "read"},
                {"binding": 1, "role": "output", "access": "read_write"},
                {"binding": 2, "role": "fault", "access": "read_write"},
                {"binding": 3, "role": "params", "access": "uniform"},
            ])
        );
        assert_eq!(r["uniformWords"], serde_json::json!([rows, columns, 0, 0]));
        assert_eq!(
            r["fault"],
            serde_json::json!({
                "kind": "collective-fault-min-site-0",
                "initialValue": 4294967295u64,
                "sites": [{"id": 0, "phase": "transpose_input", "kind": "non-finite"}],
                "keyCount": length,
                "decoder": "key=logical-source-index",
                "completion": "queue-then-fault-readback",
                "failedOutputs": "all-invalid"
            })
        );
        assert_eq!(
            r["requiredLimits"],
            serde_json::json!({
                "maxComputeWorkgroupSizeX": 8,
                "maxComputeWorkgroupSizeY": 8,
                "maxComputeWorkgroupSizeZ": 1,
                "maxComputeInvocationsPerWorkgroup": 64,
                "maxComputeWorkgroupStorageSize": 544,
                "maxStorageBuffersPerShaderStage": 3,
                "maxUniformBuffersPerShaderStage": 1,
                "maxUniformBufferBindingSize": 16,
                "maxBindingsPerBindGroup": 4,
                "maxBufferSize": bytes.max(16),
                "maxStorageBufferBindingSize": bytes.max(4),
                "maxComputeWorkgroupsPerDimension": per_dimension,
            })
        );
    }
}

// ------------------------------------------------- fixed WGSL shader helpers
/// Raw literal exported by one of the `web/shaders/*.mjs` modules.
fn shader_literal(file: &str, export: &str) -> String {
    let module = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("web/shaders")
            .join(file),
    )
    .unwrap();
    let marker = format!("export const {export} = String.raw`");
    let (_, body) = module.split_once(&marker).unwrap();
    body.split_once("`;").unwrap().0.to_string()
}
/// For each occurrence of `needle`, the headers of the enclosing `{}` blocks.
fn enclosing_headers(text: &str, needle: &str) -> Vec<Vec<String>> {
    let mut stack: Vec<String> = Vec::new();
    let mut statement = 0usize;
    let mut found = Vec::new();
    let mut i = 0usize;
    while i < text.len() {
        if text[i..].starts_with(needle) {
            found.push(stack.clone());
        }
        match text.as_bytes()[i] {
            b'{' => {
                stack.push(text[statement..i].trim().to_string());
                statement = i + 1;
            }
            b'}' => {
                stack.pop();
                statement = i + 1;
            }
            b';' => statement = i + 1,
            _ => {}
        }
        i += 1;
    }
    found
}
fn any_conditional(headers: &[String]) -> bool {
    headers
        .iter()
        .any(|h| h.starts_with("if") || h.starts_with("} else") || h.starts_with("else"))
}
/// The pinned offline validator named by the spec; absence is a loud failure.
fn naga_validates(dir: &Scratch, name: &str, wgsl: &str) {
    let path = dir.write(name, wgsl);
    let version = Command::new("naga").arg("--version").output().expect(
        "Naga executable unavailable: install the Naga CLI pinned in ci/policy.json on PATH",
    );
    assert_eq!(
        String::from_utf8_lossy(&version.stdout).trim(),
        pinned_tools::pinned_naga_version()
    );
    let result = Command::new("naga")
        .args(["--capabilities", "none"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}\n{wgsl}",
        String::from_utf8_lossy(&result.stderr)
    );
}

// ---------------------------------------------------------------- GPU-109
#[test]
fn gpu_109_transpose_shader_is_u32_bits_with_padded_tiles_one_barrier_and_guarded_publication() {
    let dir = Scratch::new("gpu109");
    let literal = shader_literal("transpose-f32-w8.mjs", "TRANSPOSE_F32_W8");
    // The package embeds exactly the shared literal.
    let (_, bytes) = build_package(
        &dir,
        &[
            fixture("transpose-f32.kh").to_str().unwrap(),
            "--target",
            "webgpu-transpose",
            "--rows",
            "3",
            "--columns",
            "10",
        ],
        "t.json",
    );
    let package: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(package["wgsl"].as_str().unwrap(), literal);
    let wgsl = literal.as_str();

    // u32 bits only: no f32 load, store, arithmetic or type appears.
    assert!(!wgsl.contains("f32"), "{wgsl}");
    assert!(wgsl.contains("struct Words { data: array<u32>, }"));
    // Padded tile (8 rows x 9 columns) and validity (8 x 8) workgroup storage.
    assert!(wgsl.contains("var<workgroup> tile_bits: array<u32, 72>;"));
    assert!(wgsl.contains("var<workgroup> tile_valid: array<u32, 64>;"));
    assert!(wgsl.contains("@compute @workgroup_size(8, 8, 1)"));
    assert!(wgsl.contains("fn khan_transpose("));
    assert!(wgsl.contains("tile_bits[local.y * 9u + local.x] = bits;"));
    assert!(wgsl.contains("tile_valid[local.y * 8u + local.x] = valid;"));
    // Every physical lane initializes both tiles (unconditional statements at
    // function scope) and reaches the single barrier, which is not conditional.
    for store in [
        "tile_bits[local.y * 9u + local.x] = bits;",
        "tile_valid[local.y * 8u + local.x] = valid;",
        "workgroupBarrier();",
    ] {
        let headers = enclosing_headers(wgsl, store);
        assert_eq!(headers.len(), 1, "{store}");
        assert_eq!(
            headers[0].len(),
            1,
            "{store}: only the entry function encloses it"
        );
    }
    assert_eq!(wgsl.matches("workgroupBarrier()").count(), 1);
    let barrier = wgsl.find("workgroupBarrier();").unwrap();
    assert!(wgsl.find("tile_bits[local.y * 9u").unwrap() < barrier);
    assert!(wgsl.find("tile_valid[local.y * 8u").unwrap() < barrier);
    // Padded lanes never touch global data: every global access is guarded.
    let load = enclosing_headers(wgsl, "src.data[");
    assert_eq!(load.len(), 1);
    assert!(
        load[0]
            .iter()
            .any(|h| h == "if (source_y < params.rows && source_x < params.columns)"),
        "{load:?}"
    );
    let store = enclosing_headers(wgsl, "dst.data[");
    assert_eq!(store.len(), 1);
    assert!(
        store[0]
            .iter()
            .any(|h| h == "if (tile_valid[local.x * 8u + local.y] != 0u)"),
        "{store:?}"
    );
    assert!(wgsl.find("src.data[").unwrap() < barrier && barrier < wgsl.find("dst.data[").unwrap());
    // Exponent 0xff (every infinity and NaN) is invalid; the lane minimizes
    // its source-linear index and publishes nothing, otherwise bits are kept.
    assert!(wgsl.contains("if ((loaded & 0x7f800000u) == 0x7f800000u) {"));
    assert!(wgsl.contains("atomicMin(&faults.key, source_index);"));
    assert!(wgsl.contains("let source_index = source_y * params.columns + source_x;"));
    assert!(wgsl.contains("bits = loaded;"));
    assert!(wgsl.contains(
        "dst.data[output_y * params.rows + output_x] = tile_bits[local.x * 9u + local.y];"
    ));
    // The shader text validates offline as written.
    naga_validates(&dir, "transpose.wgsl", wgsl);
}

// ------------------------------------------------ GPU-082 / GPU-083 / GPU-085
mod collective_w64 {
    use khan::gpu::{Access, GpuType};
    use khan::gpu_collective_wgsl::{CollectiveArtifact, Limits, emit};
    use khan::gpu_collectives::{
        self as host, Guard, Operation, Program, Reduction, Shape, Step, TensorDesc, TileShape,
    };

    pub fn artifact(length: u64) -> CollectiveArtifact {
        let program = Program {
            tensors: (0..4)
                .map(|i| {
                    TensorDesc::contiguous(
                        i + 1,
                        GpuType::U32,
                        if i < 2 { Access::Read } else { Access::InOut },
                        Shape::new(&[length]).unwrap(),
                        true,
                    )
                })
                .collect(),
            steps: vec![Step {
                operation: Operation::WorkgroupReduce {
                    input: 0,
                    valid: 1,
                    output: 2,
                    output_valid: 3,
                    width: 64,
                    kind: Reduction::ModuloAdd,
                },
                tile: TileShape::new(&[64]).unwrap(),
                guard: Guard::Bounds,
                span: khan::source::Span::default(),
            }],
        };
        let checked = host::verify(program, &host::Limits::default()).unwrap();
        emit(&checked, &Limits::default()).unwrap()
    }
}

#[test]
fn gpu_082_collective_shader_initializes_all_lanes_and_never_gates_barriers_on_data() {
    let dir = Scratch::new("gpu082");
    let literal = shader_literal("collective-u32-w64.mjs", "COLLECTIVE_WGSL");
    let artifact = collective_w64::artifact(37);
    // Rust embeds the same literal.
    assert_eq!(artifact.wgsl(), literal);
    let wgsl = artifact.wgsl();
    assert!(wgsl.contains("@compute @workgroup_size(64, 1, 1)"));
    assert!(wgsl.contains("var<workgroup> values: array<u32, 64>;"));
    assert!(wgsl.contains("var<workgroup> validity: array<u32, 64>;"));
    assert!(!wgsl.contains("f32"));
    // All 64 invocations initialize both scratch slots outside any conditional.
    for store in ["values[lane] = value;", "validity[lane] = valid;"] {
        let headers = enclosing_headers(wgsl, store);
        assert_eq!(headers.len(), 1);
        assert_eq!(
            headers[0].len(),
            1,
            "{store} must sit directly in the entry function"
        );
    }
    // Every barrier is reached by every lane: none is inside an `if`.
    let barriers = enclosing_headers(wgsl, "workgroupBarrier();");
    assert_eq!(barriers.len(), 2);
    for headers in &barriers {
        assert!(!any_conditional(headers), "{headers:?}");
    }
    // The tree loop is the only construct that encloses the second barrier
    // and its exit depends on the constant stride, not on any data or mask.
    assert!(barriers[1].iter().any(|h| h == "loop"));
    assert!(wgsl.contains("if (stride >= 64u) { break; }"));
    // Bounds and invalid masks neutralize data: the lane keeps value/valid 0.
    assert!(wgsl.contains("var value = 0u;\n  var valid = 0u;"));
    let mask_gate = enclosing_headers(wgsl, "value = input_values[lane];");
    assert_eq!(mask_gate.len(), 1);
    assert!(
        mask_gate[0]
            .iter()
            .any(|h| h == "if (lane < params.length)")
    );
    assert!(
        mask_gate[0]
            .iter()
            .any(|h| h.ends_with("else if (mask == 1u)") || h.contains("mask == 1u"))
    );
    // A mask above one minimizes the private fault word with the logical index.
    let fault = enclosing_headers(wgsl, "atomicMin(&fault, lane);");
    assert_eq!(fault.len(), 1);
    assert!(fault[0].iter().any(|h| h == "if (mask > 1u)"));
    // Fixed adjacent left/right modulo-u32 tree.
    assert!(wgsl.contains("let left = lane * (stride * 2u);"));
    assert!(wgsl.contains("let right = left + stride;"));
    assert!(wgsl.contains("values[left] = values[left] + values[right];"));
    assert!(wgsl.contains("validity[left] = validity[left] | validity[right];"));
    // Every logical caller (valid or not) receives the aggregate and its
    // validity: the output stores depend only on the logical-length bound.
    for store in [
        "output_values[lane] = values[0];",
        "output_valid[lane] = validity[0];",
    ] {
        let headers = enclosing_headers(wgsl, store);
        assert_eq!(headers.len(), 1);
        assert_eq!(headers[0].last().unwrap(), "if (lane < params.length)");
        assert_eq!(headers[0].len(), 2);
    }
    // The text validates offline as written.
    naga_validates(&dir, "collective.wgsl", wgsl);
}

#[test]
fn gpu_083_and_085_collective_package_is_canonical_and_fixes_the_fault_abi() {
    for length in [0u64, 1, 37, 64] {
        let artifact = collective_w64::artifact(length);
        let bytes = artifact.package_bytes();
        let text = std::str::from_utf8(bytes).unwrap();
        // Canonical UTF-8 JSON followed by exactly one newline; SHA-256 covers all bytes.
        assert!(text.ends_with("}\n") && !text.ends_with("\n\n"));
        assert_eq!(text.matches('\n').count(), 1);
        assert_eq!(artifact.sha256(), sha256_hex(bytes));
        assert_eq!(artifact.logical_length() as u64, length);
        assert_eq!(
            object_keys(text, 0),
            ["schemaVersion", "kind", "reflection", "wgsl"]
        );
        let package: Value = serde_json::from_str(text).unwrap();
        assert_eq!(package["schemaVersion"], 1);
        assert_eq!(package["kind"], "khan-collective-package");
        assert_eq!(package["wgsl"].as_str().unwrap(), artifact.wgsl());
        let reflection: Value = serde_json::from_str(artifact.reflection()).unwrap();
        assert_eq!(package["reflection"], reflection);
        // Reflection fixes profile, extent, ordered roles, entry, workgroup,
        // single pass and the fault formula.
        assert_eq!(reflection["profile"], "modulo-add-u32-w64-0");
        assert_eq!(reflection["entryPoint"], "khan_collective_u32_w64");
        assert_eq!(reflection["logicalLength"], length);
        assert_eq!(reflection["workgroupSize"], serde_json::json!([64, 1, 1]));
        assert_eq!(reflection["passes"], 1);
        assert_eq!(reflection["scratchBytes"], 512);
        assert_eq!(
            reflection["bindings"],
            serde_json::json!([
                "input-u32-read",
                "mask-u32-read",
                "aggregate-u32-read-write",
                "aggregate-valid-u32-read-write",
                "private-uniform-16",
                "private-atomic-fault-4"
            ])
        );
        // collective-fault-min-site-0: one pass, one site, class NonCanonicalMask,
        // key = logical index in [0, len), word initialised to u32MAX.
        assert_eq!(
            reflection["faultProtocol"],
            serde_json::json!({
                "kind": "collective-fault-min-site-0",
                "binding": 5,
                "initialValue": 4294967295u64,
                "pass": 0,
                "site": 0,
                "class": "NonCanonicalMask",
                "key": "logical-index",
                "keyCount": length,
                "completion": "queue-then-fault-readback",
                "failedOutputs": "all-invalid"
            })
        );
    }
}

// ----------------------------------------------- GNDBG-020 / native debug CLI
const BUNDLE_GATE: &str = "--gpu-debug-bundle requires standalone --target nvptx64, explicit --gpu-arch and no -o/--emit/--experimental-llvm";

fn bundle_build(extra: &[&str], bundle: &Path) -> Output {
    let source = example("saxpy.kh");
    let mut args: Vec<&dyn AsRef<std::ffi::OsStr>> = vec![&"build", &source];
    args.extend(extra.iter().map(|a| a as &dyn AsRef<std::ffi::OsStr>));
    args.push(&"--gpu-debug-bundle");
    args.push(&bundle);
    khan(&args)
}

#[test]
fn gndbg_020_debug_bundle_cli_requires_standalone_nvptx_with_explicit_arch_and_rejects_the_listed_options()
 {
    let dir = Scratch::new("gndbg020");
    // (extra arguments, exact diagnostic)
    let rejected: [(&[&str], &str); 8] = [
        (
            &["--target", "nvptx64", "--gpu-arch", "sm_80", "-o", "x.ptx"],
            BUNDLE_GATE,
        ),
        (
            &[
                "--target",
                "nvptx64",
                "--gpu-arch",
                "sm_80",
                "--emit",
                "llvm",
            ],
            BUNDLE_GATE,
        ),
        (
            &[
                "--target",
                "nvptx64",
                "--gpu-arch",
                "sm_80",
                "--emit",
                "mlir",
            ],
            BUNDLE_GATE,
        ),
        (
            &[
                "--target",
                "nvptx64",
                "--gpu-arch",
                "sm_80",
                "--experimental-llvm",
            ],
            BUNDLE_GATE,
        ),
        (&["--target", "webgpu-wgsl"], BUNDLE_GATE),
        (
            &["--target", "amdgpu", "--gpu-arch", "gfx1030"],
            BUNDLE_GATE,
        ),
        // Scalar profiles select a different checked contract.
        (
            &[
                "--target",
                "nvptx64",
                "--gpu-arch",
                "sm_80",
                "--language-profile",
                "row-effects-experiment-0",
            ],
            "--language-profile selects a scalar language profile; kernel targets use their separate checked profile",
        ),
        // Missing explicit architecture.
        (
            &["--target", "nvptx64"],
            "native GPU inspection requires explicit --gpu-arch",
        ),
    ];
    for (index, (extra, message)) in rejected.iter().enumerate() {
        let bundle = dir.path(&format!("rejected-{index}"));
        let mut extra: Vec<String> = extra.iter().map(|s| s.to_string()).collect();
        // `-o` needs a path inside the scratch directory.
        if let Some(position) = extra.iter().position(|a| a == "-o") {
            extra[position + 1] = dir.path("x.ptx").to_string_lossy().into_owned();
        }
        let refs: Vec<&str> = extra.iter().map(String::as_str).collect();
        let result = bundle_build(&refs, &bundle);
        assert_eq!(result.status.code(), Some(1), "{extra:?}");
        assert!(
            stderr(&result).contains(message),
            "{extra:?}: {}",
            stderr(&result)
        );
        assert!(!bundle.exists(), "{extra:?} must not create a bundle");
    }
    assert!(!dir.path("x.ptx").exists());

    // C inputs are not kernel sources.
    let c_source = dir.write("c.c", "int add(int a, int b) { return a + b; }\n");
    let bundle = dir.path("c-bundle");
    let result = khan(&[
        &"build",
        &c_source,
        &"--target",
        &"nvptx64",
        &"--gpu-arch",
        &"sm_80",
        &"--gpu-debug-bundle",
        &bundle,
    ]);
    assert_eq!(result.status.code(), Some(1));
    assert!(stderr(&result).contains("E0500: expected experimental kernel declaration"));
    assert!(!bundle.exists());
    // --link-c belongs to native executables only.
    let result = bundle_build(
        &[
            "--target",
            "nvptx64",
            "--gpu-arch",
            "sm_80",
            "--link-c",
            c_source.to_str().unwrap(),
        ],
        &dir.path("link-bundle"),
    );
    assert_eq!(result.status.code(), Some(1));
    assert!(
        stderr(&result).contains("--link-c requires a native --experimental-llvm executable build")
    );

    // Accepted: nvptx64 + explicit arch + optional --workgroup-size.
    let bundle = dir.path("accepted");
    let result = bundle_build(
        &[
            "--target",
            "nvptx64",
            "--gpu-arch",
            "sm_80",
            "--workgroup-size",
            "32",
        ],
        &bundle,
    );
    assert!(result.status.success(), "{}", stderr(&result));
    assert!(stdout(&result).contains(&format!(
        "built private native GPU inspection {} (device and profiler qualification pending)",
        bundle.display()
    )));
    let mut files: Vec<String> = fs::read_dir(&bundle)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    let source_name = format!("khan-{}.kh", sha256_hex(SAXPY.as_bytes()));
    let mut expected = vec![
        "kernel.cubin".to_string(),
        "kernel.ll".into(),
        "kernel.ptx".into(),
        "kernel.sass".into(),
        source_name,
        "line-map.json".into(),
        "ptxas-report.txt".into(),
        "receipt.json".into(),
        "reflection.json".into(),
    ];
    expected.sort();
    assert_eq!(files, expected);
    assert_eq!(
        json(&bundle.join("reflection.json"))["block"],
        serde_json::json!([32, 1, 1])
    );
    // The directory must be new: a second build into it is refused and keeps the files.
    let before = fs::read(bundle.join("receipt.json")).unwrap();
    let again = bundle_build(&["--target", "nvptx64", "--gpu-arch", "sm_80"], &bundle);
    assert_eq!(again.status.code(), Some(1));
    assert!(stderr(&again).contains("native GPU inspection directory must be new"));
    assert_eq!(fs::read(bundle.join("receipt.json")).unwrap(), before);
}

fn sha_of_file(path: &Path) -> String {
    sha256_hex(&fs::read(path).unwrap())
}

/// One real private bundle per architecture is shared by the receipt tests.
fn build_bundle(dir: &Scratch, name: &str, arch: &str) -> PathBuf {
    let bundle = dir.path(name);
    let result = bundle_build(&["--target", "nvptx64", "--gpu-arch", arch], &bundle);
    assert!(result.status.success(), "{arch}: {}", stderr(&result));
    bundle
}

#[test]
fn gndbg_024_and_adr_k010_ac04_receipt_is_a_build_record_with_no_profiler_success_flag() {
    let dir = Scratch::new("gndbg024");
    let mut previous_target = None;
    for arch in ["sm_70", "sm_80", "sm_90", "sm_120"] {
        let bundle = build_bundle(&dir, arch, arch);
        let receipt = json(&bundle.join("receipt.json"));
        let image = &receipt["image"];
        assert_eq!(receipt["kind"], "khan-private-native-debug-bundle");
        assert_eq!(image["architecture"], arch);
        assert_eq!(image["tier"], "base");
        // Build record: cache key (source/contract/target identities), generated
        // PTX and native image, each bound to the bytes actually published.
        let source = bundle.join(format!("khan-{}.kh", sha256_hex(SAXPY.as_bytes())));
        assert_eq!(image["sourceSha256"], sha256_hex(SAXPY.as_bytes()).as_str());
        assert_eq!(
            sha_of_file(&source),
            image["sourceSha256"].as_str().unwrap()
        );
        for (field, file) in [
            ("llvmSha256", "kernel.ll"),
            ("ptxSha256", "kernel.ptx"),
            ("cubinSha256", "kernel.cubin"),
        ] {
            assert_eq!(
                image[field].as_str().unwrap(),
                sha_of_file(&bundle.join(file)),
                "{arch} {field}"
            );
        }
        assert_eq!(
            receipt["lineMapSha256"].as_str().unwrap(),
            sha_of_file(&bundle.join("line-map.json"))
        );
        assert_eq!(
            receipt["assemblerReportSha256"].as_str().unwrap(),
            sha_of_file(&bundle.join("ptxas-report.txt"))
        );
        assert_eq!(
            receipt["sassSha256"].as_str().unwrap(),
            sha_of_file(&bundle.join("kernel.sass"))
        );
        assert_eq!(
            image["reflectionSha256"].as_str().unwrap(),
            sha_of_file(&bundle.join("reflection.json"))
        );
        for field in ["contractSha256", "targetSha256"] {
            assert_eq!(image[field].as_str().unwrap().len(), 64);
        }
        // Compiler/assembler/disassembler identities: path, observed version, binary hash.
        for (tool, needle) in [
            (&image["llvmTool"], "LLVM version 23.1.7"),
            (&image["assembler"], "release 12.9"),
            (&receipt["inspectionTool"], "release 12.9"),
        ] {
            let version = tool["version"].as_str().unwrap();
            assert!(version.contains(needle), "{arch}: {version}");
            let path = Path::new(tool["path"].as_str().unwrap());
            assert!(path.is_absolute());
            assert_eq!(tool["sha256"].as_str().unwrap(), sha_of_file(path));
        }
        // The device target differs per architecture.
        let target = image["targetSha256"].as_str().unwrap().to_string();
        assert_ne!(previous_target.replace(target.clone()), Some(target));
        // Publication is not a runtime or profiler certificate; no profiler
        // success flag exists anywhere in the receipt.
        assert_eq!(receipt["deviceExecution"], false);
        assert_eq!(receipt["profilerQualification"], false);
        let text = fs::read_to_string(bundle.join("receipt.json")).unwrap();
        for forbidden in [
            "ncu",
            "nsight",
            "Nsight",
            "ERR_NVGPUCTRPERM",
            "profilerSuccess",
            "profilerCorrelated",
        ] {
            assert!(
                !text.contains(forbidden),
                "{arch}: receipt mentions {forbidden}"
            );
        }
    }
}

#[test]
fn adr_k007_ac03_ir_assembly_target_and_source_maps_are_inspectable_and_rebuilds_reproduce_them() {
    let dir = Scratch::new("k007ac03");
    let first = build_bundle(&dir, "first", "sm_80");
    let second = build_bundle(&dir, "second", "sm_80");
    // Generated LLVM IR, PTX, cubin, SASS and the source map are bit-identical
    // across two independent builds of the same source and target.
    for file in [
        "kernel.ll",
        "kernel.ptx",
        "kernel.cubin",
        "kernel.sass",
        "line-map.json",
        "reflection.json",
    ] {
        assert_eq!(
            fs::read(first.join(file)).unwrap(),
            fs::read(second.join(file)).unwrap(),
            "{file} must reproduce"
        );
    }
    // Each stage is inspectable text/structured data naming the target features.
    let ll = fs::read_to_string(first.join("kernel.ll")).unwrap();
    assert!(
        ll.contains("target triple = \"nvptx64-nvidia-cuda\""),
        "{ll}"
    );
    let ptx = fs::read_to_string(first.join("kernel.ptx")).unwrap();
    assert!(ptx.contains(".target sm_80"), "{ptx}");
    assert!(ptx.contains(".version 7.0"), "{ptx}");
    let sass = fs::read_to_string(first.join("kernel.sass")).unwrap();
    assert!(sass.contains("EF_CUDA_SM80"), "{sass}");
    let cubin = fs::read(first.join("kernel.cubin")).unwrap();
    assert_eq!(&cubin[..4], b"\x7fELF");
    let map = json(&first.join("line-map.json"));
    assert_eq!(map["kind"], "khan-private-nvptx-line-map");
    assert_eq!(map["sourceSha256"], sha256_hex(SAXPY.as_bytes()).as_str());
    assert!(!map["locations"].as_array().unwrap().is_empty());

    // Generic paths: LLVM and MLIR text are inspectable through the CLI.
    let square = example("square.kh");
    for (flag, marker) in [
        ("--hir", "square"),
        ("--kir", "Binary { output:"),
        ("--mlir", "func.func @khan_"),
        ("--llvm", "define "),
    ] {
        let result = khan(&[&"inspect", &square, &flag]);
        assert!(result.status.success(), "{flag}: {}", stderr(&result));
        assert!(
            stdout(&result).contains(marker),
            "{flag}: {}",
            stdout(&result)
        );
    }
}

// ---------------------------------------------------------------- GPU-093
#[test]
fn gpu_093_only_the_dag_target_accepts_logical_length_and_reference_work_and_it_rejects_other_families()
 {
    let dir = Scratch::new("gpu093");
    let source = fixture("collective-reduce.kh");
    let out = dir.path("package.json");
    let run = |args: &[&str]| -> Output {
        let mut all: Vec<&dyn AsRef<std::ffi::OsStr>> = vec![&"build", &source];
        all.extend(args.iter().map(|a| a as &dyn AsRef<std::ffi::OsStr>));
        all.push(&"-o");
        all.push(&out);
        khan(&all)
    };
    let dag = [
        "--target",
        "webgpu-collective-dag",
        "--logical-length",
        "65",
    ];
    // Accepted shape, with and without the optional reference-work allowance
    // (at most 1,000,000,000): identical package bytes and hash.
    let plain = run(&dag);
    assert!(plain.status.success(), "{}", stderr(&plain));
    let bytes = fs::read(&out).unwrap();
    fs::remove_file(&out).unwrap();
    let mut with_work = dag.to_vec();
    with_work.extend(["--gpu-reference-work", "1000000000"]);
    let accepted = run(&with_work);
    assert!(accepted.status.success(), "{}", stderr(&accepted));
    assert_eq!(fs::read(&out).unwrap(), bytes);
    assert!(stdout(&accepted).contains(&format!("sha256 {};", sha256_hex(&bytes))));
    fs::remove_file(&out).unwrap();

    let reject = |args: &[&str], message: &str| {
        let result = run(args);
        assert_eq!(result.status.code(), Some(1), "{args:?}");
        assert!(
            stderr(&result).contains(message),
            "{args:?}: {}",
            stderr(&result)
        );
        assert!(!out.exists(), "{args:?} must not create output");
    };
    // The target requires the explicit length; the ceiling on reference work is exact.
    reject(
        &["--target", "webgpu-collective-dag"],
        "webgpu-collective-dag requires --logical-length",
    );
    let mut over = dag.to_vec();
    over.extend(["--gpu-reference-work", "1000000001"]);
    reject(
        &over,
        "--gpu-reference-work exceeds the bounded source admission ceiling",
    );
    // Only this target accepts the flags.
    reject(
        &["--target", "webgpu-wgsl", "--logical-length", "65"],
        "logical-length requires --target webgpu-collective-dag",
    );
    reject(
        &["--target", "webgpu-wgsl", "--gpu-reference-work", "5"],
        "gpu-reference-work requires --target webgpu-collective-dag, webgpu-transpose or webgpu-histogram",
    );
    reject(
        &["--logical-length", "65"],
        "logical-length requires --target webgpu-collective-dag",
    );
    // The fixed W64 path rejects schedule, architecture, debug, scalar-profile,
    // native, C, Wasm and MLIR options.
    let cases: [(&[&str], &str); 11] = [
        (
            &["--workgroup-size", "32"],
            "workgroup options require --target webgpu-wgsl, nvptx64 or amdgpu",
        ),
        (
            &["--gpu-arch", "sm_80"],
            "--gpu-arch requires --target nvptx64 or amdgpu",
        ),
        (
            &["--debug-source-map", "map.json"],
            "private source-map options require --target webgpu-wgsl",
        ),
        (&["--gpu-debug-bundle", "bundle"], BUNDLE_GATE),
        (
            &["--emit", "llvm"],
            "webgpu-collective-dag cannot combine --emit or --experimental-llvm",
        ),
        (
            &["--emit", "mlir"],
            "webgpu-collective-dag cannot combine --emit or --experimental-llvm",
        ),
        (
            &["--experimental-llvm"],
            "webgpu-collective-dag cannot combine --emit or --experimental-llvm",
        ),
        (
            &["--emit", "c-header"],
            "C wrapper emission cannot combine --target or --experimental-llvm",
        ),
        (
            &["--target", "wasm32-web"],
            "logical-length requires --target webgpu-collective-dag",
        ),
        (
            &["--mlir-opt", "/bin/true"],
            "MLIR tool selection requires an inspect --mlir or native MLIR build path",
        ),
        (
            &["--language-profile", "row-effects-experiment-0"],
            "--language-profile selects a scalar language profile; kernel targets use their separate checked profile",
        ),
    ];
    for (extra, message) in cases {
        let mut args = dag.to_vec();
        args.extend(extra);
        reject(&args, message);
    }
    // --link-c needs a readable input, so give it a real C file.
    let c_file = dir.write("x.c", "int x;\n");
    let mut args = dag.to_vec();
    args.extend(["--link-c", c_file.to_str().unwrap()]);
    reject(
        &args,
        "--link-c requires a native --experimental-llvm executable build",
    );
}

// ---------------------------------------------------------------- GPU-060
#[test]
fn gpu_060_hip_abi_version_and_pinned_rocm_layout_are_recorded_and_enforced_by_the_fixture() {
    assert_eq!(khan::hip::ABI_VERSION, "elementwise-hip-1");
    let pins = json(&Path::new(env!("CARGO_MANIFEST_DIR")).join("hip-abi-inputs.json"));
    assert_eq!(pins["abiVersion"], khan::hip::ABI_VERSION);
    assert_eq!(pins["upstreamTag"], "rocm-7.1.1");
    let inputs = pins["inputs"].as_array().unwrap();
    assert_eq!(inputs.len(), 4);
    let mut urls = Vec::new();
    for input in inputs {
        let url = input["url"].as_str().unwrap();
        // Official upstream source pinned to the tag, with a SHA-256.
        assert!(
            url.starts_with("https://raw.githubusercontent.com/ROCm/HIP/rocm-7.1.1/")
                || url.starts_with("https://raw.githubusercontent.com/ROCm/clr/rocm-7.1.1/"),
            "{url}"
        );
        let sha = input["sha256"].as_str().unwrap();
        assert_eq!(sha.len(), 64);
        assert!(
            sha.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        urls.push(url.rsplit('/').next().unwrap().to_string());
    }
    urls.sort();
    assert_eq!(
        urls,
        [
            "driver_types.h",
            "hip_context.cpp",
            "hip_device_runtime.cpp",
            "hip_runtime_api.h"
        ]
    );
    let layout = &pins["deviceProperties"];
    assert_eq!(layout["symbol"], "hipGetDevicePropertiesR0600");
    assert_eq!(layout["sizeBytes"], 1472);
    assert_eq!(layout["alignmentBytes"], 8);
    assert_eq!(layout["gcnArchNameOffsetBytes"], 1160);
    // The C model used for the real FFI tests asserts the same pinned layout.
    let driver = fs::read_to_string(fixture("hip_driver.c")).unwrap();
    assert!(driver.contains("_Static_assert(sizeof(Props)==1472, \"pinned HIP R0600 ABI\");"));
    assert!(driver.contains("_Static_assert(offsetof(Props,gcnArchName)==1160,"));
    assert!(driver.contains("typedef void* H;"));

    // The Rust consumer reads the 256-byte gcnArchName from byte 1160 of the
    // pinned structure: a driver that reports a different architecture string
    // at that offset is observed as that architecture, not the default.
    let dir = Scratch::new("gpu060");
    for (arch, patched) in [
        ("gfx1030", driver.clone()),
        (
            "gfx1100",
            driver.replace(":\"gfx1030\");", ":\"gfx1100\");"),
        ),
    ] {
        let source = dir.write(&format!("{arch}.c"), &patched);
        let library = dir.path(&format!("{arch}.so"));
        let compiled = Command::new("clang")
            .args(["-shared", "-fPIC", "-std=c11", "-Wall", "-Werror"])
            .arg(&source)
            .arg("-o")
            .arg(&library)
            .output()
            .expect("clang must be available to build the pinned-layout HIP model");
        assert!(compiled.status.success(), "{}", stderr(&compiled));
        let mut runtime = unsafe {
            khan::hip::HipRuntime::load(
                library.to_str().unwrap(),
                khan::hip::HipOptions::experimental_code_object(),
            )
        }
        .unwrap();
        assert_eq!(runtime.snapshot().device_target, arch);
        runtime.dispose().unwrap();
    }
}

// ------------------------------------------------ reference-model collectives
mod model {
    pub use khan::gpu::{Access, GpuType, Scalar, StorageData};
    pub use khan::gpu_collectives::{
        self as host, CheckedProgram, Guard, Limits, Operation, Program, Reduction, Scan, Shape,
        Step, TensorDesc, TileShape,
    };
    use khan::source::{Diagnostic, Span};

    pub fn desc(id: u64, ty: GpuType, extents: &[u64], output: bool) -> TensorDesc {
        TensorDesc::contiguous(
            id,
            ty,
            if output { Access::InOut } else { Access::Read },
            Shape::new(extents).unwrap(),
            true,
        )
    }
    pub fn us(values: &[u32]) -> StorageData {
        StorageData::U32(values.to_vec())
    }
    pub fn program(
        tensors: Vec<TensorDesc>,
        operation: Operation,
        width: u64,
        guard: Guard,
    ) -> Result<CheckedProgram, Diagnostic> {
        let tile = TileShape::new(&[width])?;
        host::verify(
            Program {
                tensors,
                steps: vec![Step {
                    operation,
                    tile,
                    guard,
                    span: Span::new(3, 11),
                }],
            },
            &Limits::default(),
        )
    }
    /// Scoped reduction (`scan == false`) or exclusive scan over u32 with validity.
    pub fn scoped(
        n: u64,
        width: u32,
        scan: bool,
        guard: Guard,
    ) -> Result<CheckedProgram, Diagnostic> {
        let tensors = vec![
            desc(1, GpuType::U32, &[n], false),
            desc(2, GpuType::U32, &[n], false),
            desc(3, GpuType::U32, &[n], true),
            desc(4, GpuType::U32, &[n], true),
        ];
        let operation = if scan {
            Operation::WorkgroupScan {
                input: 0,
                valid: 1,
                output: 2,
                output_valid: 3,
                width,
                kind: Scan::ModuloAdd,
            }
        } else {
            Operation::WorkgroupReduce {
                input: 0,
                valid: 1,
                output: 2,
                output_valid: 3,
                width,
                kind: Reduction::ModuloAdd,
            }
        };
        program(tensors, operation, u64::from(width), guard)
    }
}

// ------------------------------------------------------ ADR-K009-AC01 matrix
#[test]
fn adr_k009_ac01_reduction_and_scan_match_an_independent_oracle_over_the_width_and_size_matrix() {
    use model::*;
    let mut seed = 0x9e37_79b9u32;
    let mut next = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        seed
    };
    let mut cases = 0;
    for width in [1u32, 4, 8, 16, 32, 64] {
        let mut sizes = vec![
            1,
            width.saturating_sub(1),
            width,
            width + 1,
            2 * width,
            3 * width + 5,
        ];
        sizes.retain(|&n| n > 0 && n <= 1024);
        sizes.sort_unstable();
        sizes.dedup();
        for &n in &sizes {
            for pattern in 0..3 {
                let values: Vec<u32> = (0..n).map(|_| next()).collect();
                let valid: Vec<u32> = (0..n)
                    .map(|i| match pattern {
                        0 => 1,
                        1 => u32::from(i % 3 != 1),
                        _ => 0, // every caller invalid: neutral result
                    })
                    .collect();
                for scan in [false, true] {
                    let p = scoped(u64::from(n), width, scan, Guard::Bounds).unwrap();
                    let mut buffers = vec![
                        us(&values),
                        us(&valid),
                        us(&vec![0xdead_beef; n as usize]),
                        us(&vec![0xdead_beef; n as usize]),
                    ];
                    host::evaluate(&p, &mut buffers).unwrap();
                    // Independent oracle: per group of `width` callers; the masked tail
                    // of a partial group never contributes.
                    let mut expected_values = vec![0u32; n as usize];
                    let mut expected_valid = vec![0u32; n as usize];
                    for start in (0..n as usize).step_by(width as usize) {
                        let end = (start + width as usize).min(n as usize);
                        if scan {
                            let mut running = 0u32;
                            for i in start..end {
                                if valid[i] == 1 {
                                    expected_values[i] = running;
                                    expected_valid[i] = 1;
                                    running = running.wrapping_add(values[i]);
                                }
                            }
                        } else {
                            let mut sum = 0u32;
                            let mut any = 0u32;
                            for i in start..end {
                                if valid[i] == 1 {
                                    sum = sum.wrapping_add(values[i]);
                                    any = 1;
                                }
                            }
                            for i in start..end {
                                expected_values[i] = sum;
                                expected_valid[i] = any;
                            }
                        }
                    }
                    assert_eq!(
                        buffers[2],
                        us(&expected_values),
                        "w={width} n={n} scan={scan} pattern={pattern}"
                    );
                    assert_eq!(
                        buffers[3],
                        us(&expected_valid),
                        "w={width} n={n} scan={scan} pattern={pattern}"
                    );
                    cases += 1;
                }
            }
        }
    }
    assert!(cases >= 6 * 3 * 2 * 4, "matrix too small: {cases}");

    // Zero and oversized launch configurations have separate rejection tests.
    for scan in [false, true] {
        for bad_width in [0u32, 1025, 4096] {
            let error = scoped(8, bad_width, scan, Guard::Bounds).unwrap_err();
            assert_eq!(error.code, "E0510", "width {bad_width}: {}", error.message);
        }
    }
    // Zero-element work is a host no-op, never a zero-sized workgroup.
    let empty = scoped(0, 4, false, Guard::Bounds).unwrap();
    let mut buffers = vec![us(&[]), us(&[]), us(&[]), us(&[])];
    host::evaluate(&empty, &mut buffers).unwrap();
    assert_eq!(buffers[2], us(&[]));
}

// --------------------------------------------------------- ADR-K009-002 masks
#[test]
fn adr_k009_002_masks_inactive_lanes_ballot_shuffle_and_full_participation_are_defined() {
    use model::*;
    // Ballot: lane i is bit i%32 of word i/32; width 37 needs two words.
    let n = 37u64;
    let tensors = vec![
        desc(1, GpuType::U32, &[n], false),
        desc(2, GpuType::U32, &[n], false),
        desc(3, GpuType::U32, &[n, 2], true),
    ];
    let ballot = program(
        tensors,
        Operation::SubgroupBallot {
            predicates: 0,
            valid: 1,
            output: 2,
            width: 37,
        },
        37,
        Guard::Bounds,
    )
    .unwrap();
    let mut predicates = vec![0u32; 37];
    for lane in [0, 5, 31, 32, 36] {
        predicates[lane] = 1;
    }
    let mut valid = vec![1u32; 37];
    valid[5] = 0; // predicate true but data-invalid: its bit is excluded
    valid[17] = 0; // predicate false anyway
    let mut buffers = vec![us(&predicates), us(&valid), us(&vec![u32::MAX; 74])];
    host::evaluate(&ballot, &mut buffers).unwrap();
    // word0 = lanes 0 and 31; word1 = lanes 32 and 36 (bits 0 and 4); high bits zero.
    let expected: Vec<u32> = (0..37).flat_map(|_| [0x8000_0001, 0x0000_0011]).collect();
    assert_eq!(buffers[2], us(&expected));

    // Partial/divergent participation is rejected, never silently masked.
    let partial = program(
        vec![
            desc(1, GpuType::U32, &[5], false),
            desc(2, GpuType::U32, &[5], false),
            desc(3, GpuType::U32, &[5, 1], true),
        ],
        Operation::SubgroupBallot {
            predicates: 0,
            valid: 1,
            output: 2,
            width: 4,
        },
        4,
        Guard::Bounds,
    )
    .unwrap_err();
    assert_eq!(
        (partial.code, partial.message.as_str()),
        ("E0510", "subgroup requires full launched mask")
    );
    let varying = scoped(4, 4, false, Guard::Varying).unwrap_err();
    assert_eq!(varying.code, "E0510");

    // Shuffle: explicit typed fill and false validity when the source is
    // out of width or source-invalid; a data-invalid caller still reads a valid source.
    let shuffle = |fill: Scalar| {
        program(
            vec![
                desc(1, GpuType::U32, &[4], false),
                desc(2, GpuType::U32, &[4], false),
                desc(3, GpuType::U32, &[4], false),
                desc(4, GpuType::U32, &[4], true),
                desc(5, GpuType::U32, &[4], true),
            ],
            Operation::SubgroupShuffle {
                input: 0,
                indices: 1,
                valid: 2,
                output: 3,
                output_valid: 4,
                width: 4,
                fill,
            },
            4,
            Guard::Bounds,
        )
    };
    let p = shuffle(Scalar::U32(777)).unwrap();
    let mut buffers = vec![
        us(&[10, 11, 12, 13]),
        // lane0 -> lane3 (valid), lane1 -> lane0 (valid source, caller invalid),
        // lane2 -> lane1 (source invalid), lane3 -> lane 4 (outside width)
        us(&[3, 0, 1, 4]),
        us(&[1, 0, 1, 1]),
        us(&[99; 4]),
        us(&[9; 4]),
    ];
    // Lane 1 is both a data-invalid caller and an invalid source.
    host::evaluate(&p, &mut buffers).unwrap();
    assert_eq!(buffers[3], us(&[13, 10, 777, 777]));
    assert_eq!(buffers[4], us(&[1, 1, 0, 0]));
    // The fill must carry the element type; a mismatched or non-finite fill is rejected.
    assert_eq!(
        shuffle(Scalar::I32(0)).unwrap_err().message,
        "shuffle fill must match scalar type and finite domain"
    );
    assert_eq!(shuffle(Scalar::F32(0.0)).unwrap_err().code, "E0510");

    // Participation versus validity: a workgroup reduction gives data-invalid
    // callers the aggregate too, and all-invalid groups neutral zero/false.
    let reduce = scoped(4, 4, false, Guard::Bounds).unwrap();
    let mut buffers = vec![
        us(&[1, 2, 3, 4]),
        us(&[1, 0, 1, 0]),
        us(&[9; 4]),
        us(&[9; 4]),
    ];
    host::evaluate(&reduce, &mut buffers).unwrap();
    assert_eq!(buffers[2], us(&[4; 4]));
    assert_eq!(buffers[3], us(&[1; 4]));
    let mut buffers = vec![us(&[1, 2, 3, 4]), us(&[0; 4]), us(&[9; 4]), us(&[9; 4])];
    host::evaluate(&reduce, &mut buffers).unwrap();
    assert_eq!(buffers[2], us(&[0; 4]));
    assert_eq!(buffers[3], us(&[0; 4]));
}

// ---------------------------------------------------------- ADR-K014-AC02
#[test]
fn adr_k014_ac02_uniform_and_bounds_guarded_collectives_pass_while_varying_control_is_refused() {
    use model::*;
    for guard in [Guard::Uniform, Guard::Bounds] {
        for scan in [false, true] {
            let p = scoped(8, 4, scan, guard).unwrap();
            let mut buffers = vec![
                us(&[1, 2, 3, 4, 5, 6, 7, 8]),
                us(&[1; 8]),
                us(&[0; 8]),
                us(&[0; 8]),
            ];
            host::evaluate(&p, &mut buffers).unwrap();
            let expected: &[u32] = if scan {
                &[0, 1, 3, 6, 0, 5, 11, 18]
            } else {
                &[10, 10, 10, 10, 26, 26, 26, 26]
            };
            assert_eq!(buffers[2], us(expected), "{guard:?} scan={scan}");
            assert_eq!(buffers[3], us(&[1; 8]));
            // Convergence metadata: collective loops enumerate exact groups.
            assert_eq!(p.loops()[0].iterations, 2);
            assert!(p.loops()[0].collective);
        }
    }
    // A varying guard is refused at verification, before any evaluation.
    let refused = scoped(8, 4, false, Guard::Varying).unwrap_err();
    assert_eq!(refused.code, "E0510");
    assert_eq!(
        refused.message,
        "varying structured control is not admitted"
    );
}

// ---------------------------------------------------------------- ADR-K007-001
#[test]
fn adr_k007_001_explicit_layers_isolated_pinned_adapter_and_ordinary_platform_objects() {
    let dir = Scratch::new("k007001");
    let square = example("square.kh");
    // Each layer is separately inspectable and distinct: concatenative HIR,
    // typed SSA KIR-Core, MLIR text and LLVM text.
    let mut layers = Vec::new();
    for flag in ["--hir", "--kir", "--mlir", "--llvm"] {
        let result = khan(&[&"inspect", &square, &flag]);
        assert!(result.status.success(), "{flag}: {}", stderr(&result));
        layers.push(stdout(&result));
    }
    for (i, a) in layers.iter().enumerate() {
        for b in &layers[i + 1..] {
            assert_ne!(a, b);
        }
    }
    assert!(layers[1].contains("Binary { output:") && layers[1].contains("BlockId(0)"));
    assert!(layers[2].starts_with("// Khan verified scalar/resource KIR-Core."));
    assert!(layers[3].contains("define "));
    // The MLIR adapter is isolated behind a pinned toolchain: a tool reporting
    // any other LLVM version is refused before lowering, and with no tools the
    // build fails with B100 and creates nothing (no silent LLVM fallback).
    let fake = dir.path("fake-mlir-opt");
    exec_fixture::install_executable(
        &fake,
        b"#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then printf 'LLVM (http://llvm.org/):\\n  LLVM version 23.1.6\\n  Optimized build.\\n'; exit 0; fi\nexit 3\n",
        0o755,
    );
    let out = dir.path("sq-fake");
    let result = khan(&[&"build", &square, &"--mlir-opt", &fake, &"-o", &out]);
    assert_eq!(result.status.code(), Some(1));
    assert!(
        stderr(&result).contains("B105: MLIR tools require exact LLVM version 23.1.7"),
        "{}",
        stderr(&result)
    );
    assert!(!out.exists());
    let out = dir.path("sq-none");
    let mut command = Command::new(env!("CARGO_BIN_EXE_khan"));
    command
        .args(["build"])
        .arg(&square)
        .arg("-o")
        .arg(&out)
        .env("PATH", "/usr/bin:/bin")
        .env_remove("KHAN_MLIR_PREFIX");
    let result = command.output().unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(
        stderr(&result).contains("B100: MLIR tool mlir-opt unavailable"),
        "{}",
        stderr(&result)
    );
    assert!(!out.exists());
    // CPU lowering produces an ordinary platform object: the direct LLVM route
    // yields a native ELF executable that runs and prints the reference value.
    let executable = dir.path("sq-llvm");
    let result = khan(&[
        &"build",
        &square,
        &"--experimental-llvm",
        &"-o",
        &executable,
    ]);
    assert!(result.status.success(), "{}", stderr(&result));
    assert_eq!(&fs::read(&executable).unwrap()[..4], b"\x7fELF");
    let run = Command::new(&executable).output().unwrap();
    assert_eq!(stdout(&run), "288\n");
    // KIR-Tensor and KIR-GPU are not layers of the scalar KIR: a GPU kernel is
    // not accepted by the scalar HIR/KIR pipeline but by its separate checked IR.
    let result = khan(&[&"inspect", &example("saxpy.kh"), &"--kir"]);
    assert_eq!(result.status.code(), Some(1));
    assert!(
        stderr(&result).contains("E0100: expected fn or word declaration"),
        "{}",
        stderr(&result)
    );
}

// ---------------------------------------------------------------- ADR-K008-003
#[test]
fn adr_k008_003_unsupported_operation_dtype_target_combinations_fail_before_any_artifact_exists() {
    let dir = Scratch::new("k008003");
    // (kernel source, diagnostic common to every target)
    let kernels: [(&str, &str); 5] = [
        (
            "kernel k(inout y Buffer<u32>) { y gpu.index 0u32 gpu.subgroup.barrier gpu.store }",
            "E0503: unsupported GPU word/call/collective: gpu.subgroup.barrier",
        ),
        (
            "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { y gpu.index x gpu.index gpu.load gpu.subgroup.reduce gpu.store }",
            "E0503: unsupported GPU word/call/collective: gpu.subgroup.reduce",
        ),
        (
            "kernel k(in x Buffer<f64>, inout y Buffer<f64>) { y gpu.index x gpu.index gpu.load gpu.store }",
            "E0503: GPU storage supports only Buffer<f32/i32/u32>",
        ),
        (
            "kernel k(in x Buffer<f32>, inout y Buffer<f32>) { y gpu.index x gpu.index gpu.load 2f32 / gpu.store }",
            "E0503: unsupported GPU word/call/collective: /",
        ),
        (
            "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { y gpu.index x gpu.index 1u32 gpu.add.wrap gpu.load gpu.store }",
            "E0503: GPU accesses require the proved gpu.index; arbitrary/scatter indexing is unsupported",
        ),
    ];
    let targets: [(&str, &[&str], &str); 3] = [
        ("webgpu-wgsl", &[], "out.wgsl"),
        ("nvptx64", &["--gpu-arch", "sm_80"], "out.ptx"),
        ("amdgpu", &["--gpu-arch", "gfx1030"], "out.hsaco"),
    ];
    for (index, (source, message)) in kernels.iter().enumerate() {
        let path = dir.write(&format!("k{index}.kh"), source);
        for (target, extra, output) in targets {
            let out = dir.path(&format!("{index}-{output}"));
            let mut args: Vec<&dyn AsRef<std::ffi::OsStr>> =
                vec![&"build", &path, &"--target", &target];
            args.extend(extra.iter().map(|a| a as &dyn AsRef<std::ffi::OsStr>));
            args.extend::<[&dyn AsRef<std::ffi::OsStr>; 2]>([&"-o", &out]);
            let result = khan(&args);
            assert_eq!(result.status.code(), Some(1), "{target}: {source}");
            assert!(
                stderr(&result).contains(message),
                "{target}: {}",
                stderr(&result)
            );
            // Rejected before launch: neither the output nor any sidecar exists.
            let leftovers: Vec<_> = fs::read_dir(&dir.0)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with(&format!("{index}-")))
                .collect();
            assert!(leftovers.is_empty(), "{target}: {leftovers:?}");
        }
    }
    // Per-target capability status is stated explicitly: the
    // atomic accumulator lowers to WGSL atomic storage (a distinct ABI) as well as NVPTX and AMDGPU
    // (AMDGPU emission is compile-only; no AMD device has executed an atomic).
    let atomic = dir.write(
        "atomic.kh",
        "kernel k(inout y Buffer<u32>) { y gpu.index 1u32 gpu.atomic.add }",
    );
    let wgsl = dir.path("atomic-wgsl.wgsl");
    let result = khan(&[&"build", &atomic, &"--target", &"webgpu-wgsl", &"-o", &wgsl]);
    assert!(result.status.success(), "{}", stderr(&result));
    let wgsl_text = fs::read_to_string(&wgsl).unwrap();
    assert!(wgsl_text.contains("atomic<u32>"), "{wgsl_text}");
    assert!(
        wgsl_text.contains("atomicAdd") && wgsl_text.contains("arrayLength"),
        "{wgsl_text}"
    );
    let wgsl_reflection = fs::read_to_string(dir.path("atomic-wgsl.reflect.json")).unwrap();
    assert!(
        wgsl_reflection.contains("\"abiVersion\":\"elementwise-atomic-wgsl-0\""),
        "{wgsl_reflection}"
    );
    let amd = dir.path("atomic.hsaco");
    let result = khan(&[
        &"build",
        &atomic,
        &"--target",
        &"amdgpu",
        &"--gpu-arch",
        &"gfx1030",
        &"-o",
        &amd,
    ]);
    assert!(result.status.success(), "{}", stderr(&result));
    assert_eq!(&fs::read(&amd).unwrap()[..4], b"\x7fELF");
    let amd_reflection = fs::read_to_string(dir.path("atomic.reflect.json")).unwrap();
    assert!(
        amd_reflection.contains("\"execution\":\"not-measured\""),
        "{amd_reflection}"
    );
    assert!(
        amd_reflection.contains("\"atomic\":true"),
        "{amd_reflection}"
    );
    let ptx = dir.path("atomic.ptx");
    let result = khan(&[
        &"build",
        &atomic,
        &"--target",
        &"nvptx64",
        &"--gpu-arch",
        &"sm_80",
        &"-o",
        &ptx,
    ]);
    assert!(result.status.success(), "{}", stderr(&result));
    assert!(fs::read_to_string(&ptx).unwrap().contains("atom"));
    // The fixed collective and transpose targets admit only their own
    // operation and dtype: a mismatch is refused before a package exists.
    let wrong_dtype = dir.write(
        "reduce-f32.kh",
        "kernel k(in x Buffer<f32>, inout y Buffer<f32>) { x y tensor.reduce.add.wrap }",
    );
    let package = dir.path("wrong.json");
    let result = khan(&[
        &"build",
        &wrong_dtype,
        &"--target",
        &"webgpu-collective-dag",
        &"--logical-length",
        &"8",
        &"-o",
        &package,
    ]);
    assert_eq!(result.status.code(), Some(1), "{}", stderr(&result));
    assert!(!package.exists());
    let result = khan(&[
        &"build",
        &fixture("collective-reduce.kh"),
        &"--target",
        &"webgpu-transpose",
        &"--rows",
        &"2",
        &"--columns",
        &"2",
        &"-o",
        &package,
    ]);
    assert_eq!(result.status.code(), Some(1), "{}", stderr(&result));
    assert!(!package.exists());
    let result = khan(&[
        &"build",
        &fixture("transpose-f32.kh"),
        &"--target",
        &"webgpu-collective-dag",
        &"--logical-length",
        &"4",
        &"-o",
        &package,
    ]);
    assert_eq!(result.status.code(), Some(1), "{}", stderr(&result));
    assert!(!package.exists());
}

// ---------------------------------------------------------------- ADR-K008-004
#[test]
fn adr_k008_004_fault_protocol_only_where_the_compiler_controls_communication_and_fills_are_explicit()
 {
    // Source cannot introduce inter-thread communication: barriers, subgroup
    // operations and arbitrary addressing are rejected on every target (see
    // the K008-003 test); the only communicating shaders are the compiler's
    // fixed modules, which carry the exact fault protocol.
    let transpose = khan::gpu_transpose::compile(
        &fs::read_to_string(fixture("transpose-f32.kh")).unwrap(),
        2,
        3,
        &Default::default(),
    )
    .unwrap();
    let artifact = khan::gpu_transpose::emit(&transpose, &Default::default()).unwrap();
    let plan = artifact.plan();
    // u32MAX is the sentinel: no fault. Keys in [0,L) decode to the source index.
    assert_eq!(plan.decode_fault(u32::MAX).unwrap(), None);
    for key in 0..6u32 {
        let fault = plan.decode_fault(key).unwrap().unwrap();
        assert_eq!(fault.logical_index, u64::from(key));
        assert_eq!(fault.phase, "transpose_input");
        assert_eq!(fault.kind, khan::gpu_collectives::FaultKind::NonFinite);
    }
    // Any other key is a protocol error, never an invented fault.
    for key in [6u32, 7, 1000, u32::MAX - 1] {
        assert!(plan.decode_fault(key).is_err(), "key {key}");
    }
    // Masked lanes use an explicit neutral fill in every fixed module; the
    // collective shader never reads a masked element.
    let collective = collective_w64::artifact(5);
    assert!(
        collective
            .wgsl()
            .contains("var value = 0u;\n  var valid = 0u;")
    );
    let tile = shader_literal("transpose-f32-w8.mjs", "TRANSPOSE_F32_W8");
    assert!(tile.contains("var bits = 0u;\n  var valid = 0u;"));
    // A reference shuffle without a matching typed fill cannot be verified
    // (exercised in the K009-002 test); the fill is part of the operation.
    let no_fill = model::program(
        vec![
            model::desc(1, model::GpuType::F32, &[2], false),
            model::desc(2, model::GpuType::U32, &[2], false),
            model::desc(3, model::GpuType::U32, &[2], false),
            model::desc(4, model::GpuType::F32, &[2], true),
            model::desc(5, model::GpuType::U32, &[2], true),
        ],
        model::Operation::SubgroupShuffle {
            input: 0,
            indices: 1,
            valid: 2,
            output: 3,
            output_valid: 4,
            width: 2,
            fill: model::Scalar::F32(f32::NAN),
        },
        2,
        model::Guard::Bounds,
    )
    .unwrap_err();
    assert_eq!(
        no_fill.message,
        "shuffle fill must match scalar type and finite domain"
    );
}

// ---------------------------------------------------------------- ADR-K009-001
#[test]
fn adr_k009_001_portable_gpu_artifacts_and_diagnostics_use_launch_not_grid() {
    let dir = Scratch::new("k009001");
    let (wgsl, reflection) = saxpy_cli(&dir);
    let mut texts = vec![
        fs::read_to_string(&wgsl).unwrap(),
        fs::read_to_string(&reflection).unwrap(),
        fs::read_to_string(dir.path("saxpy.gpu.json")).unwrap(),
    ];
    let (_, dag) = build_package(
        &dir,
        &[
            fixture("collective-reduce.kh").to_str().unwrap(),
            "--target",
            "webgpu-collective-dag",
            "--logical-length",
            "65",
        ],
        "dag.json",
    );
    let (_, transpose) = build_package(
        &dir,
        &[
            fixture("transpose-f32.kh").to_str().unwrap(),
            "--target",
            "webgpu-transpose",
            "--rows",
            "3",
            "--columns",
            "5",
        ],
        "transpose.json",
    );
    texts.push(String::from_utf8(dag).unwrap());
    texts.push(String::from_utf8(transpose).unwrap());
    texts.push(collective_w64::artifact(10).reflection().to_string());
    // Diagnostics of the portable profile.
    let bad = dir.write("bad.kh", &format!("{KERNEL_A}\n{KERNEL_B}\n"));
    let result = khan(&[
        &"build",
        &bad,
        &"--target",
        &"webgpu-wgsl",
        &"-o",
        &dir.path("bad.wgsl"),
    ]);
    texts.push(stderr(&result));
    for (index, text) in texts.iter().enumerate() {
        let lower = text.to_ascii_lowercase();
        assert!(
            !lower
                .split(|c: char| !c.is_ascii_alphabetic())
                .any(|word| word == "grid"),
            "portable artifact {index} uses the word grid"
        );
    }
    // The launch contract is stated with the portable vocabulary.
    let reflect: Value = serde_json::from_str(&texts[1]).unwrap();
    assert_eq!(
        reflect["dispatchContract"]["workgroupsX"],
        "ceil(logicalLength/workgroupSizeX)"
    );
}

// ---------------------------------------------------------------- ADR-K009-004 / AC02
#[test]
fn adr_k009_004_and_ac02_workgroup_baseline_declares_its_width_and_dispatch_validates_it() {
    use khan::gpu_collective_dag as dag;
    let source = fs::read_to_string(fixture("collective-reduce.kh")).unwrap();
    let mut limits = khan::gpu_collective_source::Limits::default();
    limits.host.max_work = 1_000_000_000;
    let checked = khan::gpu_collective_source::compile(&source, 262_145, &limits).unwrap();
    // The artifact declares the width-64 specialization it requires.
    let artifact = khan::gpu_collective_source::emit(&checked, &dag::Limits::default()).unwrap();
    let reflection: Value = serde_json::from_str(artifact.reflection()).unwrap();
    assert_eq!(reflection["workgroupSize"], serde_json::json!([64, 1, 1]));
    assert_eq!(reflection["requiredLimits"]["maxComputeWorkgroupSizeX"], 64);
    assert_eq!(
        reflection["requiredLimits"]["maxComputeInvocationsPerWorkgroup"],
        64
    );
    assert_eq!(
        reflection["requiredLimits"]["maxComputeWorkgroupStorageSize"],
        256
    );
    // Dispatch validates the declared requirement: smaller scratch or fewer
    // groups than the 64-wide schedule needs are rejected before an artifact.
    let groups = 262_145u32.div_ceil(64);
    assert_eq!(groups, 4097);
    let tight = |edit: &dyn Fn(&mut dag::Limits)| {
        let mut l = dag::Limits::default();
        edit(&mut l);
        khan::gpu_collective_source::emit(&checked, &l)
    };
    assert!(tight(&|l| l.max_workgroups_per_dimension = groups - 1).is_err());
    assert!(tight(&|l| l.max_workgroups_per_dimension = groups).is_ok());
    assert!(tight(&|l| l.max_workgroup_storage_bytes = 255).is_err());
    assert!(tight(&|l| l.max_workgroup_storage_bytes = 256).is_ok());
    // A shared-memory/workgroup algorithm is the baseline: no emitted module
    // uses subgroup operations, extensions or builtins.
    for (index, shader) in artifact.shaders().iter().enumerate() {
        for forbidden in ["subgroup", "enable ", "wave", "warp", "shfl"] {
            assert!(!shader.contains(forbidden), "{forbidden} in\n{shader}");
        }
        // Every module but the single-lane `fill` module synchronizes through
        // shared workgroup memory.
        assert_eq!(
            shader.contains("workgroupBarrier()"),
            index < 3,
            "module {index}"
        );
        assert_eq!(
            shader.contains("var<workgroup>"),
            index < 3,
            "module {index}"
        );
    }
    // K009-AC02: hard-coded widths are confined to declared specialized
    // profiles. The W64 target refuses every other width, tile or operation
    // rather than silently reusing 64.
    use khan::gpu_collective_wgsl::{Limits, emit};
    for width in [1u32, 4, 8, 16, 32, 63, 65, 128] {
        let p =
            model::scoped(u64::from(width.min(64)), width, false, model::Guard::Bounds).unwrap();
        let error = emit(&p, &Limits::default()).unwrap_err();
        assert_eq!(error.code, "E0511", "width {width}");
        assert_eq!(
            error.message,
            "unsupported collective target operation, roles, guard or tile"
        );
    }
    let scan = model::scoped(8, 64, true, model::Guard::Bounds).unwrap();
    assert!(emit(&scan, &Limits::default()).is_err());
    // The elementwise profile has no width at all: no subgroup/warp/wave
    // token reaches its WGSL, and the only schedule input is the checked
    // workgroup size, declared in reflection.
    let artifact = gpu::emit(&compile(SAXPY), "saxpy.kh").unwrap();
    for forbidden in ["subgroup", "warp", "wave", "ballot", "shuffle"] {
        assert!(!artifact.wgsl.to_ascii_lowercase().contains(forbidden));
    }
    let reflect: Value = serde_json::from_str(&artifact.reflection).unwrap();
    assert_eq!(reflect["workgroupSize"], serde_json::json!([64, 1, 1]));
}

// ---------------------------------------------------------------- ADR-K016-001
#[test]
fn adr_k016_001_baseline_schedule_is_deterministic_bounded_and_has_no_implicit_tuning() {
    // Deterministic heuristic: the default schedule is 64 and the artifact is
    // byte-identical across independent compilations.
    assert_eq!(Schedule::default().workgroup_size, 64);
    let first = gpu::emit(&compile(SAXPY), "a.kh").unwrap();
    let second = gpu::emit(&compile(SAXPY), "b.kh").unwrap();
    assert_eq!(first.wgsl, second.wgsl);
    assert_eq!(first.reflection, second.reflection);
    assert_eq!(first.build_id, second.build_id);
    // Explicit schedules are bounded 1..=256 and fail with the exact code.
    for size in [1u32, 2, 63, 64, 128, 255, 256] {
        let kernel = gpu::compile(
            SAXPY,
            &GpuLimits::default(),
            &Schedule {
                workgroup_size: size,
            },
        )
        .unwrap();
        let artifact = gpu::emit(&kernel, "s.kh").unwrap();
        let reflect: Value = serde_json::from_str(&artifact.reflection).unwrap();
        assert_eq!(reflect["workgroupSize"], serde_json::json!([size, 1, 1]));
        assert_eq!(reflect["requiredLimits"]["maxComputeWorkgroupSizeX"], size);
        assert!(
            artifact
                .wgsl
                .contains(&format!("@workgroup_size({size}, 1, 1)"))
        );
    }
    for size in [0u32, 257, 1024, u32::MAX] {
        let error = gpu::compile(
            SAXPY,
            &GpuLimits::default(),
            &Schedule {
                workgroup_size: size,
            },
        )
        .unwrap_err();
        assert_eq!(
            (error.code, error.message.as_str()),
            (
                "E0502",
                "workgroup size must be 1..256 in the portable baseline"
            )
        );
    }
    // The CLI exposes only the explicit manual schedule: omitted means 64, and
    // no tuning/search option exists.
    let dir = Scratch::new("k016001");
    let source = example("saxpy.kh");
    let default = dir.path("default.wgsl");
    let result = khan(&[
        &"build",
        &source,
        &"--target",
        &"webgpu-wgsl",
        &"-o",
        &default,
    ]);
    assert!(result.status.success());
    assert_eq!(
        json(&dir.path("default.reflect.json"))["workgroupSize"],
        serde_json::json!([64, 1, 1])
    );
    let explicit = dir.path("explicit.wgsl");
    let result = khan(&[
        &"build",
        &source,
        &"--target",
        &"webgpu-wgsl",
        &"--workgroup-size",
        &"64",
        &"-o",
        &explicit,
    ]);
    assert!(result.status.success());
    assert_eq!(fs::read(&default).unwrap(), fs::read(&explicit).unwrap());
    for option in ["--autotune", "--tune", "--search"] {
        let result = khan(&[
            &"build",
            &source,
            &"--target",
            &"webgpu-wgsl",
            &option,
            &dir.path("x.wgsl"),
        ]);
        assert_eq!(result.status.code(), Some(1));
        assert!(
            stderr(&result).contains(&format!("unknown option {option} for build")),
            "{}",
            stderr(&result)
        );
    }
    let result = khan(&[
        &"build",
        &source,
        &"--target",
        &"webgpu-wgsl",
        &"--workgroup-size",
        &"257",
        &"-o",
        &dir.path("x.wgsl"),
    ]);
    assert_eq!(result.status.code(), Some(1));
    assert!(
        stderr(&result).contains("E0502: workgroup size must be 1..256 in the portable baseline")
    );
    // Native targets use the same deterministic baseline: two builds, same bytes.
    let a = dir.path("a.ptx");
    let b = dir.path("b.ptx");
    for out in [&a, &b] {
        let result = khan(&[
            &"build",
            &source,
            &"--target",
            &"nvptx64",
            &"--gpu-arch",
            &"sm_80",
            &"-o",
            out,
        ]);
        assert!(result.status.success(), "{}", stderr(&result));
    }
    assert_eq!(fs::read(&a).unwrap(), fs::read(&b).unwrap());
    assert_eq!(
        fs::read(dir.path("a.nv.reflect.json")).unwrap(),
        fs::read(dir.path("b.nv.reflect.json")).unwrap()
    );
}

// ------------------------------------------------------- fake CUDA driver (FFI)
// Protocol model of the CUDA Driver API (never executes PTX). The tests below
// drive the real `khan::cuda` adapter through real dynamic loading against it.
mod fake_cuda {
    use khan::cuda::{CudaOptions, CudaRuntime};
    use std::{
        ffi::{CString, c_char, c_void},
        path::PathBuf,
        process::Command,
        sync::atomic::{AtomicU64, Ordering},
    };

    pub const DRIVER: &str = r#"

#include <stdint.h>
#include <stdlib.h>
#include <string.h>
typedef void* H; typedef uint64_t P;
static int config[32],calls[32],next_handle=1; static H current; static H stack[128];static int depth;
static P allocations[8192];static size_t sizes[8192];static int allocation_count;
void fixture_set(int index,int value){config[index]=value;}
int fixture_get(int index){return index==30?depth:calls[index];}
int cuInit(unsigned x){calls[0]++;return config[1];}
int cuDriverGetVersion(int*x){*x=12080;return 0;}
int cuDeviceGetCount(int*x){*x=config[17]?0:1;return 0;}
int cuDeviceGet(int*x,int ordinal){*x=ordinal;return 0;}
int cuDeviceGetAttribute(int*x,int attribute,int dev){*x=attribute==75?8:attribute==76?0:attribute==5?(config[25]?config[25]:2147483647):(config[24]?config[24]:1024);return 0;}
int cuCtxGetCurrent(H*x){*x=current;return 0;}
int cuCtxSetCurrent(H x){if(x){if(depth)stack[depth-1]=x;else stack[depth++]=x;}else if(depth)depth--;current=depth?stack[depth-1]:0;return 0;}
int cuCtxPopCurrent_v2(H*x){if(!depth)return 201;*x=stack[--depth];current=depth?stack[depth-1]:0;return config[23];}
int cuCtxCreate_v2(H*x,unsigned flags,int dev){*x=(H)(uintptr_t)next_handle++;stack[depth++]=*x;current=*x;calls[1]++;calls[17]=flags;return 0;}
int cuCtxDestroy_v2(H x){calls[2]++;if(config[2])return config[2];for(int i=0;i<allocation_count;i++){if(allocations[i])free((void*)(uintptr_t)allocations[i]);allocations[i]=0;}allocation_count=0;if(depth&&stack[depth-1]==x)depth--;current=depth?stack[depth-1]:0;return 0;}
int cuModuleLoadData(H*x,const void*image){calls[3]++;if(config[3])return config[3];if(!strstr(image,".version"))return 200;*x=(H)(uintptr_t)next_handle++;return 0;}
int cuModuleGetFunction(H*x,H module,const char*name){*x=(H)(uintptr_t)next_handle++;return 0;}
int cuModuleUnload(H module){calls[4]++;return 0;}
int cuMemAlloc_v2(P*x,size_t bytes){calls[5]++;if(config[4])return config[4];if(config[5]&&allocation_count){*x=allocations[0]+(config[5]==2?4:0);return 0;}*x=(P)(uintptr_t)calloc(1,bytes);allocations[allocation_count]=*x;sizes[allocation_count++]=bytes;return 0;}
int cuMemFree_v2(P x){calls[6]++;if(config[13])return config[13];for(int i=0;i<allocation_count;i++)if(allocations[i]==x){free((void*)(uintptr_t)x);allocations[i]=0;return 0;}return 1;}
int cuMemcpyHtoD_v2(P dst,const void*src,size_t bytes){calls[7]++;if(config[6])return config[6];memcpy((void*)(uintptr_t)dst,src,bytes);return 0;}
int cuMemcpyDtoH_v2(void*dst,P src,size_t bytes){calls[8]++;if(config[12])return config[12];memcpy(dst,(void*)(uintptr_t)src,bytes);return 0;}
int cuStreamCreate(H*x,unsigned flags){calls[9]++;if(config[16])return config[16];*x=(H)(uintptr_t)next_handle++;return 0;}
int cuStreamDestroy_v2(H x){calls[10]++;return 0;}
int cuEventCreate(H*x,unsigned flags){calls[11]++;if(config[21])return config[21];*x=(H)(uintptr_t)next_handle++;return 0;}
int cuEventRecord(H event,H stream){calls[12]++;return config[8];}
int cuEventQuery(H event){calls[13]++;return config[9]?config[9]:config[15]?600:0;}
int cuEventSynchronize(H event){calls[14]++;return config[10];}
int cuEventDestroy_v2(H event){calls[15]++;return config[14];}
int cuLaunchKernel(H function,unsigned gx,unsigned gy,unsigned gz,unsigned bx,unsigned by,unsigned bz,unsigned shared,H stream,void**args,void**extra){
calls[16]++;if(gy!=1||gz!=1||by!=1||bz!=1||shared||extra)return 1;
// Independent increment source model, configured with known binding count/write mask. Never interprets PTX.
int bindings=config[18]?config[18]:1;int mask=config[19]?config[19]:1;int scalars=config[22];
calls[18]=gx;calls[19]=bx;if(scalars)calls[21]=*(uint32_t*)args[2*bindings];
uint32_t logical=*(uint32_t*)args[2*bindings+scalars];P fault=*(P*)args[2*bindings+scalars+1];calls[20]=logical;
if(config[11]){*(uint32_t*)(uintptr_t)fault=(uint32_t)(config[11]-1);}else for(int b=0;b<bindings;b++){
P data=*(P*)args[2*b];uint64_t physical=*(uint64_t*)args[2*b+1];
if(physical<logical){*(uint32_t*)(uintptr_t)fault=(uint32_t)physical;break;}
if(mask&(1<<b))for(uint32_t i=0;i<logical;i++){if(config[20])((uint32_t*)(uintptr_t)data)[i]=0x7f800000;else ((uint32_t*)(uintptr_t)data)[i]++;}}
return config[7];}
"#;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    #[link(name = "dl")]
    unsafe extern "C" {
        fn dlopen(path: *const c_char, flags: i32) -> *mut c_void;
        fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
        fn dlclose(library: *mut c_void) -> i32;
    }
    pub struct Fixture {
        directory: PathBuf,
        pub path: PathBuf,
        library: *mut c_void,
        set: unsafe extern "C" fn(i32, i32),
        get: unsafe extern "C" fn(i32) -> i32,
    }
    impl Fixture {
        pub fn new() -> Self {
            let directory = std::env::temp_dir().join(format!(
                "khan-spec-gpu-backends-cuda-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&directory).unwrap();
            let source = directory.join("driver.c");
            let path = directory.join("driver.so");
            std::fs::write(&source, DRIVER).unwrap();
            let result = Command::new("clang")
                .args(["-shared", "-fPIC", "-std=c11", "-Wall", "-Werror"])
                .arg(source)
                .arg("-o")
                .arg(&path)
                .output()
                .expect("clang must be available to build the CUDA driver model");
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
            Self {
                directory,
                path,
                library,
                set,
                get,
            }
        }
        pub fn configure(&self, index: i32, value: i32) {
            unsafe { (self.set)(index, value) }
        }
        pub fn calls(&self, index: i32) -> i32 {
            unsafe { (self.get)(index) }
        }
        pub fn runtime(&self) -> CudaRuntime {
            self.runtime_with(CudaOptions::experimental_ptx_jit())
        }
        pub fn runtime_with(&self, options: CudaOptions) -> CudaRuntime {
            unsafe { CudaRuntime::load(self.path.to_str().unwrap(), options) }.unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            unsafe {
                dlclose(self.library);
            }
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }
}

fn ptx_artifact(
    source: &str,
    arch: khan::gpu::NvidiaArchitecture,
) -> khan::gpu::CompiledPtxArtifact {
    let kernel = gpu::compile(
        source,
        &GpuLimits::default(),
        &Schedule { workgroup_size: 64 },
    )
    .unwrap();
    gpu::emit_nvptx(&kernel, &khan::gpu::NvptxOptions { architecture: arch })
        .unwrap()
        .compile_ptx(Path::new("llc"))
        .expect("llc must be on PATH")
}
const INCREMENT: &str = "kernel increment(inout y Buffer<u32>){y gpu.index y gpu.index gpu.load 1u32 gpu.add.wrap gpu.store}";

// ---------------------------------------------------------------- ADR-K010-003
#[test]
fn adr_k010_003_environment_snapshot_and_every_named_failure_mode_are_explicit_and_typed() {
    use fake_cuda::Fixture;
    use khan::cuda::{CudaOptions, CudaRuntime, ErrorKind, RuntimeState};
    use khan::gpu::NvidiaArchitecture;
    // The loading route and driver floor are explicit options, not ambient state.
    let options = CudaOptions::experimental_ptx_jit();
    assert!(options.allow_driver_jit && !options.allow_native_images);
    assert_eq!(
        (options.device_ordinal, options.minimum_driver_version),
        (0, 12080)
    );
    let native = CudaOptions::native_aot();
    assert!(!native.allow_driver_jit && native.allow_native_images);
    assert_eq!(native.minimum_driver_version, 12090);

    // Missing driver: explicit Unavailable with no driver code (never called).
    let error = unsafe { CudaRuntime::load("/nonexistent/khan-cuda-driver.so", options.clone()) }
        .err()
        .unwrap();
    assert_eq!(
        (error.kind, error.driver_code),
        (ErrorKind::Unavailable, None)
    );

    let fixture = Fixture::new();
    // Driver older than the profile minimum: refused before any context exists.
    let mut old = CudaOptions::experimental_ptx_jit();
    old.minimum_driver_version = 13000;
    let error = unsafe { CudaRuntime::load(fixture.path.to_str().unwrap(), old) }
        .err()
        .unwrap();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert_eq!(fixture.calls(1), 0, "no context was created");

    // The environment profile observed from the driver.
    let mut runtime = fixture.runtime();
    let snapshot = runtime.snapshot();
    assert_eq!(snapshot.driver_version, 12080);
    assert_eq!(snapshot.compute_capability, (8, 0));
    assert_eq!(snapshot.state, RuntimeState::Active);

    // Incompatible image: a newer-architecture PTX is refused before module load.
    let newer = ptx_artifact(INCREMENT, NvidiaArchitecture::Sm90);
    let error = runtime.load_kernel(&newer).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert_eq!(error.driver_code, None);
    assert_eq!(fixture.calls(3), 0);
    // A compatible (older-architecture) PTX loads through the explicit PTX route.
    let kernel = runtime
        .load_kernel(&ptx_artifact(INCREMENT, NvidiaArchitecture::Sm70))
        .unwrap();
    assert_eq!(fixture.calls(3), 1);

    // Launch failure: the original driver code is preserved and the runtime
    // quarantines its resources (it cannot know the launch did not start).
    let stream = runtime.create_stream().unwrap();
    let data = runtime
        .upload(khan::gpu::GpuType::U32, &7u32.to_le_bytes())
        .unwrap();
    let allocated = runtime.snapshot().allocated_bytes;
    assert!(allocated >= 4);
    fixture.configure(7, 719);
    let error = runtime
        .submit(kernel, stream, &[data], &[], 1, None)
        .unwrap_err();
    assert_eq!(
        (error.kind, error.driver_code),
        (ErrorKind::Driver, Some(719))
    );
    assert_eq!(runtime.snapshot().state, RuntimeState::Quarantined);
    // The data allocation and the private fault word stay retained.
    let retained = runtime.snapshot().allocated_bytes;
    assert!(retained > allocated);
    // Context teardown failure keeps everything and retries explicitly.
    fixture.configure(2, 700);
    assert_eq!(runtime.dispose().unwrap_err().driver_code, Some(700));
    assert_eq!(runtime.snapshot().allocated_bytes, retained);
    fixture.configure(2, 0);
    runtime.dispose().unwrap();
    assert_eq!(runtime.snapshot().state, RuntimeState::Disposed);
    assert_eq!(runtime.snapshot().allocated_bytes, 0);

    // Completion uncertainty (event query error) quarantines, preserving code 700.
    let fixture = Fixture::new();
    let mut runtime = fixture.runtime();
    let kernel = runtime
        .load_kernel(&ptx_artifact(INCREMENT, NvidiaArchitecture::Sm70))
        .unwrap();
    let stream = runtime.create_stream().unwrap();
    let data = runtime
        .upload(khan::gpu::GpuType::U32, &7u32.to_le_bytes())
        .unwrap();
    fixture.configure(9, 700);
    let job = runtime
        .submit(kernel, stream, &[data], &[], 1, None)
        .unwrap();
    let error = runtime.poll(job).unwrap_err();
    assert_eq!(
        (error.kind, error.driver_code),
        (ErrorKind::Driver, Some(700))
    );
    assert_eq!(runtime.snapshot().state, RuntimeState::Quarantined);
    runtime.dispose().unwrap();
}

// ---------------------------------------------------------------- ADR-K010-004
#[test]
fn adr_k010_004_target_requirements_are_modeled_and_ptx_is_only_used_when_explicitly_selected() {
    use fake_cuda::Fixture;
    use khan::cuda::{CudaOptions, ErrorKind};
    use khan::gpu::NvidiaArchitecture;
    // Only base targets exist; architecture-/family-specific tiers are
    // explicitly rejected with N001 rather than mapped to a base target.
    for name in ["sm_70", "sm_80", "sm_90", "sm_120"] {
        assert_eq!(NvidiaArchitecture::parse(name).unwrap().name(), name);
    }
    for name in [
        "sm_80a",
        "sm_90a",
        "sm_100a",
        "sm_100f",
        "sm_120a",
        "sm_120f",
        "sm_121",
        "sm_121a",
        "sm_75",
        "sm_50",
        "compute_80",
        "",
    ] {
        let error = NvidiaArchitecture::parse(name).unwrap_err();
        assert_eq!(error.code, "N001", "{name}");
        assert_eq!(
            error.message,
            "unsupported NVIDIA base architecture; expected sm_70, sm_80, sm_90 or sm_120; f/a tiers require separate profiles"
        );
    }
    // PTX ISA depends on the target, recorded in the artifact and in the PTX itself.
    let dir = Scratch::new("k010004");
    for (arch, isa) in [
        ("sm_70", "6.0"),
        ("sm_80", "7.0"),
        ("sm_90", "7.8"),
        ("sm_120", "8.7"),
    ] {
        let out = dir.path(&format!("{arch}.ptx"));
        let result = khan(&[
            &"build",
            &example("saxpy.kh"),
            &"--target",
            &"nvptx64",
            &"--gpu-arch",
            &arch,
            &"-o",
            &out,
        ]);
        assert!(result.status.success(), "{}", stderr(&result));
        let ptx = fs::read_to_string(&out).unwrap();
        assert!(
            ptx.contains(&format!(".version {isa}\n.target {arch}\n")),
            "{arch}: {ptx}"
        );
        assert_eq!(
            json(&dir.path(&format!("{arch}.nv.reflect.json")))["ptxIsa"],
            isa
        );
    }
    // PTX fallback is tested by explicit PTX-artifact selection: the PTX-JIT
    // grant loads PTX only, the native grant loads native images only, and
    // neither substitutes the other.
    let fixture = Fixture::new();
    let mut jit = fixture.runtime();
    let ptx = ptx_artifact(INCREMENT, NvidiaArchitecture::Sm70);
    jit.load_kernel(&ptx).unwrap();
    assert_eq!(fixture.calls(3), 1);
    let cubin = ptx
        .compile_cubin(Path::new("ptxas"))
        .expect("ptxas must be on PATH");
    let error = jit.load_native_kernel(&cubin).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert_eq!(
        fixture.calls(3),
        1,
        "a native image never reaches the driver on the JIT grant"
    );
    jit.dispose().unwrap();
    let fixture = Fixture::new();
    let mut native_only = CudaOptions::native_aot();
    native_only.minimum_driver_version = 12080; // the fake driver reports 12.8
    let mut native = fixture.runtime_with(native_only);
    let error = native.load_kernel(&ptx).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert_eq!(
        fixture.calls(3),
        0,
        "PTX never reaches the driver on the native-only grant"
    );
    native.dispose().unwrap();
    // Native package selection never falls back to PTX and refuses newer majors.
    let package = khan::gpu::CudaImagePackage::new(vec![cubin]).unwrap();
    let kernel = gpu::compile(
        INCREMENT,
        &GpuLimits::default(),
        &Schedule { workgroup_size: 64 },
    )
    .unwrap();
    let expected = gpu::emit_nvptx(
        &kernel,
        &khan::gpu::NvptxOptions {
            architecture: NvidiaArchitecture::Sm70,
        },
    )
    .unwrap();
    assert!(package.select((7, 5), &expected).is_ok());
    assert!(package.select((7, 0), &expected).is_ok());
    for device in [(8, 0), (6, 1), (12, 0)] {
        let error = package.select(device, &expected).unwrap_err();
        assert_eq!(error.code, "N005", "{device:?}");
        assert_eq!(
            error.message,
            format!(
                "no compatible native CUDA image; PTX fallback forbidden; requested device sm_{}{}; available native images [sm_70]; driver not called",
                device.0, device.1
            ),
            "{device:?}"
        );
    }
}

// ---------------------------------------------------------------- ADR-K013-002 / 004
#[test]
fn adr_k013_004_every_state_table_row_has_a_fake_adapter_transition_and_leases_follow_completion() {
    use fake_cuda::Fixture;
    use khan::cuda::{ErrorKind, RuntimeState};
    use khan::gpu::{GpuType, NvidiaArchitecture, Scalar};
    let artifact = ptx_artifact(INCREMENT, NvidiaArchitecture::Sm70);
    let word = |v: u32| v.to_le_bytes();

    // ---- prepared: validated descriptors only; a rejected preparation never enqueues.
    {
        let fixture = Fixture::new();
        let mut runtime = fixture.runtime();
        let kernel = runtime.load_kernel(&artifact).unwrap();
        let stream = runtime.create_stream().unwrap();
        let data = runtime.upload(GpuType::U32, &word(1)).unwrap();
        for result in [
            runtime.submit(kernel, stream, &[], &[], 1, None),
            runtime.submit(kernel, stream, &[data], &[], 2, None),
            runtime.submit(kernel, stream, &[data], &[Scalar::U32(1)], 1, None),
        ] {
            assert_eq!(result.unwrap_err().kind, ErrorKind::Invalid);
        }
        assert_eq!(fixture.calls(16), 0, "no launch for a rejected preparation");
        assert_eq!(runtime.snapshot().pending_jobs, 0);
        let snapshot = runtime.inspect(data).unwrap();
        assert!(
            !snapshot.writer && snapshot.readers == 0,
            "no lease was taken"
        );
        runtime.free(data).unwrap();
        runtime.dispose().unwrap();
    }

    // ---- submitted -> cancel-requested (lease unchanged) -> failed (Canceled).
    {
        let fixture = Fixture::new();
        let mut runtime = fixture.runtime();
        let kernel = runtime.load_kernel(&artifact).unwrap();
        let stream = runtime.create_stream().unwrap();
        let data = runtime.upload(GpuType::U32, &word(7)).unwrap();
        fixture.configure(15, 1); // the completion event reports "not ready"
        let job = runtime
            .submit(kernel, stream, &[data], &[], 1, None)
            .unwrap();
        // submitted: the exclusive lease and the allocation are retained.
        assert!(runtime.poll(job).unwrap().is_none());
        assert_eq!(runtime.snapshot().pending_jobs, 1);
        assert!(runtime.inspect(data).unwrap().writer);
        for denied in [
            runtime.read(data).map(|_| ()),
            runtime.write(data, &word(0)),
            runtime.free(data),
        ] {
            assert_eq!(denied.unwrap_err().kind, ErrorKind::Lease);
        }
        assert_eq!(
            runtime.destroy_stream(stream).unwrap_err().kind,
            ErrorKind::Lease
        );
        // cancel-requested: the request does not imply completion.
        runtime.cancel(job).unwrap();
        assert!(runtime.poll(job).unwrap().is_none());
        assert_eq!(runtime.snapshot().pending_jobs, 1);
        assert!(
            runtime.inspect(data).unwrap().writer,
            "lease unchanged by a cancel request"
        );
        assert_eq!(runtime.free(data).unwrap_err().kind, ErrorKind::Lease);
        fixture.configure(15, 0); // completion is now observed
        assert_eq!(runtime.wait(job).unwrap_err().kind, ErrorKind::Canceled);
        assert_eq!(runtime.snapshot().pending_jobs, 0);
        let after = runtime.inspect(data).unwrap();
        assert!(
            !after.writer && !after.validity,
            "output invalid until reinitialized"
        );
        assert_eq!(runtime.read(data).unwrap_err().kind, ErrorKind::Invalid);
        runtime.write(data, &word(7)).unwrap();
        runtime.dispose().unwrap();
    }

    // ---- completed: the lease ends only at observed completion; output is valid.
    {
        let fixture = Fixture::new();
        let mut runtime = fixture.runtime();
        let kernel = runtime.load_kernel(&artifact).unwrap();
        let stream = runtime.create_stream().unwrap();
        let data = runtime.upload(GpuType::U32, &word(41)).unwrap();
        fixture.configure(15, 1);
        let job = runtime
            .submit(kernel, stream, &[data], &[], 1, None)
            .unwrap();
        assert!(runtime.poll(job).unwrap().is_none());
        fixture.configure(15, 0);
        let done = runtime.wait(job).unwrap();
        assert_eq!(done.outputs[0].bytes, word(42));
        let after = runtime.inspect(data).unwrap();
        assert!(!after.writer && after.validity);
        assert_eq!(runtime.read(data).unwrap(), word(42));
        runtime.free(data).unwrap();
        runtime.dispose().unwrap();
    }

    // ---- failed (completed with a bounds fault): outputs invalid, explicit reinitialization.
    {
        let fixture = Fixture::new();
        let mut runtime = fixture.runtime();
        let kernel = runtime.load_kernel(&artifact).unwrap();
        let stream = runtime.create_stream().unwrap();
        let data = runtime.upload(GpuType::U32, &word(5)).unwrap();
        fixture.configure(11, 1);
        let job = runtime
            .submit(kernel, stream, &[data], &[], 1, None)
            .unwrap();
        let error = runtime.wait(job).unwrap_err();
        assert_eq!((error.kind, error.driver_code), (ErrorKind::Bounds, None));
        assert!(!runtime.inspect(data).unwrap().validity);
        assert_eq!(runtime.read(data).unwrap_err().kind, ErrorKind::Invalid);
        runtime.write(data, &word(5)).unwrap();
        fixture.configure(11, 0);
        let job = runtime
            .submit(kernel, stream, &[data], &[], 1, None)
            .unwrap();
        assert_eq!(runtime.wait(job).unwrap().outputs[0].bytes, word(6));
        runtime.dispose().unwrap();
    }

    // ---- enqueue-failed and completion-unknown: quarantine until reset policy.
    for (index, code, at_submit) in [
        (7, 719, true),
        (8, 700, true),
        (9, 700, false),
        (10, 700, false),
        (12, 700, false),
    ] {
        let fixture = Fixture::new();
        let mut runtime = fixture.runtime();
        let kernel = runtime.load_kernel(&artifact).unwrap();
        let stream = runtime.create_stream().unwrap();
        let data = runtime.upload(GpuType::U32, &word(7)).unwrap();
        let allocated = runtime.snapshot().allocated_bytes;
        assert!(allocated >= 4);
        fixture.configure(index, code);
        let result = runtime.submit(kernel, stream, &[data], &[], 1, None);
        let error = if at_submit {
            result.unwrap_err()
        } else {
            let job = result.unwrap();
            if index == 9 {
                runtime.poll(job).unwrap_err()
            } else {
                runtime.wait(job).unwrap_err()
            }
        };
        assert_eq!(error.driver_code, Some(code), "fault {index}");
        assert_eq!(
            runtime.snapshot().state,
            RuntimeState::Quarantined,
            "fault {index}"
        );
        // owner of the memory: the quarantined runtime; nobody may read/write/free.
        assert_eq!(runtime.snapshot().pending_jobs, 1);
        let retained = runtime.snapshot().allocated_bytes;
        assert!(
            retained > allocated,
            "data and private fault allocations are retained"
        );
        assert!(
            runtime.read(data).is_err()
                && runtime.write(data, &word(0)).is_err()
                && runtime.free(data).is_err()
        );
        // Reset policy: context teardown must succeed before allocations are released.
        fixture.configure(2, 700);
        assert_eq!(runtime.dispose().unwrap_err().driver_code, Some(700));
        assert_eq!(
            (
                runtime.snapshot().allocated_bytes,
                runtime.snapshot().pending_jobs
            ),
            (retained, 1)
        );
        fixture.configure(2, 0);
        runtime.dispose().unwrap();
        assert_eq!(
            (
                runtime.snapshot().allocated_bytes,
                runtime.snapshot().pending_jobs
            ),
            (0, 0)
        );
    }

    // ---- forgotten handle, lexical-scope exit and allocator reuse (K013-002).
    {
        let fixture = Fixture::new();
        let mut runtime = fixture.runtime();
        let kernel = runtime.load_kernel(&artifact).unwrap();
        let stream = runtime.create_stream().unwrap();
        let data = runtime.upload(GpuType::U32, &word(7)).unwrap();
        fixture.configure(15, 1);
        {
            // The only public job token goes out of scope while work is outstanding.
            let _scoped = runtime
                .submit(kernel, stream, &[data], &[], 1, None)
                .unwrap();
        }
        assert_eq!(
            runtime.snapshot().pending_jobs,
            1,
            "the runtime still owns the submission"
        );
        assert_eq!(runtime.free(data).unwrap_err().kind, ErrorKind::Lease);
        assert_eq!(
            runtime.write(data, &word(0)).unwrap_err().kind,
            ErrorKind::Lease
        );
        assert_eq!(runtime.read(data).unwrap_err().kind, ErrorKind::Lease);
        // Allocator reuse while outstanding: an allocation aliasing the leased
        // address is refused without reaching the driver or freeing anything.
        fixture.configure(5, 1);
        assert_eq!(
            runtime.upload(GpuType::U32, &word(1)).unwrap_err().kind,
            ErrorKind::Invalid
        );
        fixture.configure(5, 0);
        assert_eq!(fixture.calls(6), 0);
        assert!(runtime.inspect(data).unwrap().writer);
        // Completion is observed only through the runtime, then the lease ends.
        fixture.configure(15, 0);
        let _ = runtime.dispose();
    }
    {
        let fixture = Fixture::new();
        let mut runtime = fixture.runtime();
        let first = runtime.upload(GpuType::U32, &word(1)).unwrap();
        runtime.free(first).unwrap();
        // A stale handle can never name the allocator's next owner of the address.
        let second = runtime.upload(GpuType::U32, &word(2)).unwrap();
        assert_ne!(first, second);
        assert!(runtime.read(first).is_err());
        assert_eq!(runtime.read(second).unwrap(), word(2));
        assert!(runtime.free(first).is_err());
        runtime.free(second).unwrap();
        runtime.dispose().unwrap();
    }
}

// ---------------------------------------------------------------- ADR-K011-003
#[test]
fn adr_k011_003_no_device_is_an_explicit_typed_statement_and_loader_rejection_preserves_the_code() {
    use khan::hip::{ErrorKind, HipOptions, HipRuntime};
    let dir = Scratch::new("k011003");
    // No library at all.
    let error = unsafe {
        HipRuntime::load(
            "/nonexistent/khan-hip-driver.so",
            HipOptions::experimental_code_object(),
        )
    }
    .err()
    .unwrap();
    assert_eq!(
        (error.kind, error.driver_code),
        (ErrorKind::Unavailable, None)
    );
    // The real installed runtime on this host: never a CPU fallback. Either it
    // loads (a device exists and is recorded) or it states why it did not.
    let system = "/usr/lib64/libamdhip64.so.7";
    match unsafe { HipRuntime::load(system, HipOptions::experimental_code_object()) } {
        Ok(mut runtime) => {
            let snapshot = runtime.snapshot();
            assert!(!snapshot.device_target.is_empty());
            runtime.dispose().unwrap();
        }
        Err(error) => {
            assert!(
                matches!(error.kind, ErrorKind::Unavailable | ErrorKind::Unsupported),
                "{error}"
            );
            assert!(!error.to_string().is_empty());
        }
    }
    // A driver model that reports zero devices: Unavailable with the original code.
    let driver = fs::read_to_string(fixture("hip_driver.c")).unwrap();
    let build = |name: &str, source: String| -> PathBuf {
        let c = dir.write(&format!("{name}.c"), &source);
        let so = dir.path(&format!("{name}.so"));
        let result = Command::new("clang")
            .args(["-shared", "-fPIC", "-std=c11", "-Wall", "-Werror"])
            .arg(&c)
            .arg("-o")
            .arg(&so)
            .output()
            .expect("clang must be available");
        assert!(result.status.success(), "{}", stderr(&result));
        so
    };
    let configured = |index: usize, value: i32| {
        // Initialize one entry of the fixture's `config` table in its declaration, whatever
        // the table size is: the fixture declares it as `static int config[<n>], calls[`.
        let declaration = "static int config[";
        let start = driver
            .find(declaration)
            .expect("fixture declares its config table");
        let size_end =
            start + declaration.len() + driver[start + declaration.len()..].find(']').unwrap();
        let size: usize = driver[start + declaration.len()..size_end].parse().unwrap();
        assert!(
            index < size,
            "config index {index} outside the fixture table of {size}"
        );
        assert!(
            driver[size_end..].starts_with("], calls["),
            "fixture declaration changed"
        );
        format!(
            "{}={{[{index}]={value}}}{}",
            &driver[..=size_end],
            &driver[size_end + 1..]
        )
    };
    let none = build("no-device", configured(17, 1));
    let error = unsafe {
        HipRuntime::load(
            none.to_str().unwrap(),
            HipOptions::experimental_code_object(),
        )
    }
    .err()
    .unwrap();
    assert_eq!(
        (error.kind, error.driver_code),
        (ErrorKind::Unavailable, Some(100))
    );
    // Loader rejection of the linked device object: the original HIP code is
    // preserved, nothing is retained, and no fallback runs.
    let rejecting = build("loader-rejects", configured(3, 209));
    let mut runtime = unsafe {
        HipRuntime::load(
            rejecting.to_str().unwrap(),
            HipOptions::experimental_code_object(),
        )
    }
    .unwrap();
    let kernel = khan::gpu::compile(
        INCREMENT,
        &GpuLimits::default(),
        &Schedule { workgroup_size: 64 },
    )
    .unwrap();
    let compiled = khan::amdgpu::emit(
        &kernel,
        &khan::amdgpu::AmdOptions {
            architecture: khan::amdgpu::AmdArchitecture::Gfx1030,
        },
    )
    .unwrap()
    .compile_code_object(Path::new("llc"), Path::new("ld.lld"))
    .expect("llc and ld.lld must be on PATH");
    let error = runtime.load_kernel(&compiled).unwrap_err();
    assert_eq!(error.driver_code, Some(209));
    assert_eq!(runtime.snapshot().modules, 0);
    runtime.dispose().unwrap();
}

// ------------------------------------------ browser adapter suites under Node
/// Run real `web/test` files with Node's TAP reporter. The suites are the
/// executable assertions for the JS adapter/loader sides of the rules below;
/// a missing `node`, a failing test or a skipped required test fails here.
fn node_suite(files: &[&str], required: &[&str]) {
    let web = Path::new(env!("CARGO_MANIFEST_DIR")).join("web");
    let mut passed: Vec<String> = Vec::new();
    // One node process per file: each suite alone is fast, whereas one combined
    // process shares heap pressure across the large DAG/transpose fixtures.
    for file in files {
        let output = Command::new("node")
            .current_dir(&web)
            .args([
                "--test",
                "--test-isolation=none",
                "--test-reporter=tap",
                "--test-timeout=600000",
            ])
            .arg(format!("test/{file}"))
            .output()
            .expect("node must be on PATH to run web/test");
        let tap = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(
            output.status.success(),
            "node --test {file} failed:\n{}\n{}",
            tap.lines()
                .filter(|l| l.trim_start().starts_with("not ok"))
                .collect::<Vec<_>>()
                .join("\n"),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !tap.lines().any(|l| l.trim_start().starts_with("not ok")),
            "{tap}"
        );
        passed.extend(
            tap.lines()
                .filter_map(|line| line.trim_start().strip_prefix("ok "))
                .filter(|rest| !rest.contains(" # SKIP"))
                .filter_map(|rest| rest.split_once(" - ").map(|(_, name)| name.to_string())),
        );
    }
    for name in required {
        assert!(
            passed.iter().any(|p| p == name),
            "required web test did not run and pass: {name}\n{passed:#?}"
        );
    }
}

#[test]
fn gpu_022_027_031_036_browser_adapter_enforces_fault_handoff_ownership_grants_and_abi_binding() {
    node_suite(
        &["runtime.test.mjs"],
        &[
            // GPU-022: completion, owned fault readback, no output unless the sentinel is unchanged.
            "queue completion with a validation error is failure, not valid output",
            "compiler kernel bounds fault invalidates every output and never replays",
            "no CPU replay after submitted GPU failure",
            "unknown compiler completion and unmap cleanup retain leases and private budgets",
            "compiler readback failures and finite output violations invalidate all written storage",
            // GPU-027: identity/device/generation from the owned table, fresh disjoint buffers, mapping states, leases.
            "allocator rejects physical data/aux/staging aliases before acquiring cleanup authority",
            "actual descriptor usages separate storage, uniform and readback resources",
            "pending readback retains access lease until mapping and copy finish",
            "unknown completion quarantines buffers and retains leases",
            "device loss invalidates handles and rejects all dependent jobs",
            "cross-runtime and disposed handles are rejected before use",
            "compiler handles are device-local and zero-size metadata also has a bound",
            // GPU-031: explicit finite-domain grant for float artifacts, none for integer artifacts.
            "typed resources, numeric grants, packing and live admission reject invalid kernels",
            "integer compiler packages need no float grant and preserve explicit wrapping model values",
            "closed compiler reflection rejects forged grants, widths, dispatch and private layouts",
            // GPU-036: loader validates the closed ABI and binds final WGSL bytes to an explicit digest.
            "actual compiler package is copied, hash-pinned and semantically bound",
            "checked WGSL/reflection fixture matches the browser-importable module",
        ],
    );
}

#[test]
fn gpu_083_084_085_086_collective_loader_and_runtime_follow_the_package_and_fault_contract() {
    node_suite(
        &["collective-runtime.test.mjs"],
        &[
            // GPU-083: canonical package bytes, explicit digest, closed schema.
            "collective package owns bytes before await and exposes no mutable authority",
            "package admission rejects spoofed byte lengths and typed-array impostors before materialization",
            "canonical collective package rejects UTF-8 BOM even with a matching trusted digest",
            "closed package rejects malformed shader, schema, roles, fault keys and resource limits",
            // GPU-084: typed u32 resources, jobs, leases, budgets, empty extents.
            "admission rejects uninitialized, alias, foreign, disposed and mismatched extent resources",
            "granted scratch limits and complete peak reservations fail before dispatch",
            "leases survive abandonment and fault readback gaps; completion releases them",
            "zero extent performs full admission without shader, private allocation or dispatch",
            "cancellation before submit releases leases without writing outputs",
            // GPU-085: minimum-key fault ordering before any readback.
            "real protocol faults select minimum key and invalidate every output before any result readback",
            "fault protocol, compilation, submission, scope and mapping failures cannot authorize outputs",
            "unknown completion and unmap retain private budgets, output invalidity and all leases",
            "device loss during private readback never exposes outputs or recycles unresolved resources",
            // GPU-086: successful job values and neutral aggregates.
            "one-pass protocol model returns independent exact modular results at every supported boundary",
            "invalid callers receive aggregate while an all-invalid group receives initialized neutral values",
        ],
    );
}

#[test]
fn gpu_094_100_102_dag_loader_and_runtime_cover_every_fixture_length_and_the_lifecycle() {
    let mut required: Vec<String> = Vec::new();
    for operation in ["reduce", "scan"] {
        for length in [0u32, 1, 63, 64, 65, 4095, 4096, 4097, 262145] {
            required.push(format!(
                "actual compiler {operation}/{length} plan preserves public shape and independent modular oracle"
            ));
        }
    }
    let names: Vec<&str> = [
        // GPU-100: canonical package, explicit digest, closed schema.
        "compiler boundary packages admit exact deterministic schedules and full reserved peaks",
        "loader owns input before hashing and exposes deeply frozen private-branded data",
        "digest authority is explicit, external and exact",
        "byte ceiling and byte ownership reject spoofing before materialization",
        "canonical bytes reject alternate schemas, authorities, algorithms and forged fault sites",
        "structural source and old-package labels never gain DAG authority",
        // GPU-102: preflight peaks, KERNEL_BUDGET slots, cancellation, abandonment, quarantine.
        "whole-job private bytes and handles stay reserved through first fault-readback gap",
        "complete peak preflight rejects bytes and handles before device writes or dispatch",
        "lower granted one-dimensional limits admit 64 and reject 65 before submission",
        "sentinel corruption and readback failures suppress descendants and invalidate output",
        "cancel between passes drains current fault gate then suppresses descendants and releases safe leases",
        "abandon drains owned work but publishes no output authority",
        "forgotten handle does not release work, leases or peak before scheduler drains",
        "unknown readback cleanup quarantines all retained resources and budgets",
        "device loss during a fault readback never admits descendants or recycles unresolved resources",
        "empty scan validates exact descriptors but creates no compute state",
    ]
    .to_vec();
    let mut all: Vec<&str> = required.iter().map(String::as_str).collect();
    all.extend(names);
    node_suite(
        &[
            "collective-dag-package.test.mjs",
            "collective-dag-runtime.test.mjs",
        ],
        &all,
    );
}

#[test]
fn gpu_110_and_113_transpose_loader_and_runtime_follow_the_package_contract() {
    let mut required: Vec<String> = [
        (0u32, 0u32),
        (1, 1),
        (1, 17),
        (17, 1),
        (8, 8),
        (16, 24),
        (2, 3),
        (9, 17),
    ]
    .iter()
    .map(|(r, c)| {
        format!("source-produced transpose {r}x{c} preserves independent exact-bit permutation")
    })
    .collect();
    required.extend(
        [
            "forged public metadata cannot mint executable package authority",
            "digest, canonical UTF-8 and closed compiler interface reject alternate representations",
            "intrinsic byte admission forbids proxies, subclasses, shared storage and forged extent hooks",
            "closed family, exact typed extents, initialized output and foreign identities remain mandatory",
            "minimum nonfinite fault uses source index, not output traversal; numeric failure invalidates whole output",
            "out-of-range fault 6 is protocol failure, never invented data diagnostic",
            "full private bytes and four resource handles reserve before asynchronous compilation and through both maps",
            "granted workgroup storage stays 544 even for empty and dimensions recheck at admission",
            "completion uncertainty retains every lease and private budget in quarantine",
            "forgotten handle remains scheduler-rooted through unresolved completion",
            "physical allocator reuse never transfers cleanup authority for public or private storage",
        ]
        .map(String::from),
    );
    let all: Vec<&str> = required.iter().map(String::as_str).collect();
    node_suite(
        &["transpose-package.test.mjs", "transpose-runtime.test.mjs"],
        &all,
    );
}

// ---------------------------------------------------------------- GNDBG-021
#[test]
fn gndbg_021_example_writes_one_inspection_bundle_per_base_arch_into_fresh_directories() {
    let build = Command::new(env!("CARGO"))
        .args([
            "build",
            "--example",
            "native_gpu_debug",
            "--message-format=json",
            "--manifest-path",
        ])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
        .output()
        .expect("cargo must be runnable");
    assert!(build.status.success(), "{}", stderr(&build));
    // Cargo reports the artifact path itself; its location differs between build-directory layouts.
    let example_binary = String::from_utf8_lossy(&build.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|message| {
            message["reason"] == "compiler-artifact"
                && message["target"]["name"] == "native_gpu_debug"
        })
        .find_map(|message| message["executable"].as_str().map(PathBuf::from))
        .expect("cargo reports the native_gpu_debug executable");
    assert!(example_binary.exists(), "{}", example_binary.display());
    let dir = Scratch::new("gndbg021");
    let source = example("saxpy.kh");
    let mut targets = std::collections::BTreeSet::new();
    for arch in ["sm_70", "sm_80", "sm_90", "sm_120"] {
        let bundle = dir.path(arch);
        let result = Command::new(&example_binary)
            .arg(&source)
            .arg(arch)
            .arg(&bundle)
            .output()
            .unwrap();
        assert!(result.status.success(), "{arch}: {}", stderr(&result));
        let line = stdout(&result);
        assert!(
            line.starts_with(&format!(
                "private native inspection: {}; architecture={arch}; registers=",
                bundle.display()
            )),
            "{line}"
        );
        assert!(line.contains("no device/profiler qualification"), "{line}");
        let receipt = json(&bundle.join("receipt.json"));
        assert_eq!(receipt["image"]["architecture"], arch);
        assert_eq!(receipt["deviceExecution"], false);
        assert_eq!(receipt["profilerQualification"], false);
        assert_eq!(
            receipt["image"]["sourceSha256"],
            sha256_hex(SAXPY.as_bytes()).as_str()
        );
        assert_eq!(
            receipt["image"]["cubinSha256"].as_str().unwrap(),
            sha_of_file(&bundle.join("kernel.cubin"))
        );
        targets.insert(
            receipt["image"]["targetSha256"]
                .as_str()
                .unwrap()
                .to_string(),
        );
        // A bundle directory must be fresh: a second run refuses it and keeps the files.
        let before = fs::read(bundle.join("receipt.json")).unwrap();
        let again = Command::new(&example_binary)
            .arg(&source)
            .arg(arch)
            .arg(&bundle)
            .output()
            .unwrap();
        assert!(
            !again.status.success(),
            "{arch}: existing bundle was overwritten"
        );
        assert_eq!(fs::read(bundle.join("receipt.json")).unwrap(), before);
    }
    assert_eq!(targets.len(), 4, "each base target has its own identity");
    // Wrong arity and unknown arch fail without creating the destination.
    let none = dir.path("none");
    let result = Command::new(&example_binary)
        .arg(&source)
        .arg("sm_121")
        .arg(&none)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(!none.exists());
}

// ---------------------------------------------------------------- ADR-K010-AC02
#[test]
fn adr_k010_ac02_selection_matrix_outcomes_equal_the_recorded_expectations_and_never_reach_launch()
{
    use fake_cuda::Fixture;
    use khan::cuda::{CudaOptions, CudaRuntime, ErrorKind};
    use khan::gpu::{CudaImagePackage, NvidiaArchitecture, NvptxOptions};
    let fixture = Fixture::new(); // fake driver 12.8, device capability 8.0
    let sm70_ptx = ptx_artifact(INCREMENT, NvidiaArchitecture::Sm70);
    let sm90_ptx = ptx_artifact(INCREMENT, NvidiaArchitecture::Sm90);
    let kernel = gpu::compile(
        INCREMENT,
        &GpuLimits::default(),
        &Schedule { workgroup_size: 64 },
    )
    .unwrap();
    let expected = |arch| gpu::emit_nvptx(&kernel, &NvptxOptions { architecture: arch }).unwrap();

    // 1. Native image for the device: exact-major package selection picks the
    //    newest image whose minor does not exceed the device's.
    let sm70 = sm70_ptx
        .compile_cubin(Path::new("ptxas"))
        .expect("ptxas must be on PATH");
    let sm80 = ptx_artifact(INCREMENT, NvidiaArchitecture::Sm80)
        .compile_cubin(Path::new("ptxas"))
        .unwrap();
    let package = CudaImagePackage::new(vec![sm70.clone(), sm80.clone()]).unwrap();
    let chosen = package
        .select((8, 6), &expected(NvidiaArchitecture::Sm80))
        .unwrap();
    assert_eq!(chosen.artifact().architecture(), NvidiaArchitecture::Sm80);
    assert_eq!(chosen.cubin_sha256(), sm80.cubin_sha256());
    assert_eq!(
        package
            .select((7, 5), &expected(NvidiaArchitecture::Sm80))
            .unwrap()
            .artifact()
            .architecture(),
        NvidiaArchitecture::Sm70
    );

    // 2. PTX-only image on a newer architecture: the driver-JIT route accepts
    //    PTX for an older base target and refuses PTX for a newer one, before
    //    any module load. A native image never crosses a major architecture.
    let mut jit = fixture.runtime();
    jit.load_kernel(&sm70_ptx).unwrap();
    assert_eq!(fixture.calls(3), 1);
    let error = jit.load_kernel(&sm90_ptx).unwrap_err();
    assert_eq!(
        (error.kind, error.operation, error.driver_code),
        (ErrorKind::Unsupported, "architecture", None)
    );
    assert_eq!(fixture.calls(3), 1, "refused before the driver module load");
    for device in [(9, 0), (6, 1), (12, 0)] {
        assert!(
            package
                .select(device, &expected(NvidiaArchitecture::Sm80))
                .is_err(),
            "{device:?}"
        );
    }

    // 3. a-tier / family-specific image: not modelled, refused as N001 at selection.
    for tier in ["sm_80a", "sm_90a", "sm_120a", "sm_120f"] {
        assert_eq!(
            NvidiaArchitecture::parse(tier).unwrap_err().code,
            "N001",
            "{tier}"
        );
    }
    // 4. PTX from a newer toolkit on an older driver: the recorded driver floor
    //    refuses before any context exists.
    let contexts = fixture.calls(1);
    let mut floor = CudaOptions::experimental_ptx_jit();
    floor.minimum_driver_version = 12090;
    let error = unsafe { CudaRuntime::load(fixture.path.to_str().unwrap(), floor) }
        .err()
        .unwrap();
    assert_eq!(
        (error.kind, error.driver_code),
        (ErrorKind::Unsupported, None)
    );
    assert_eq!(
        fixture.calls(1),
        contexts,
        "no context was created for the refused profile"
    );
    // 5. Unsupported architecture.
    for name in ["sm_50", "sm_75", "sm_100", "sm_121", "sm_999", "gfx1030"] {
        assert_eq!(
            NvidiaArchitecture::parse(name).unwrap_err().code,
            "N001",
            "{name}"
        );
    }
    // 6. No driver: typed Unavailable, the driver was never called.
    let error = unsafe {
        CudaRuntime::load(
            "/nonexistent/khan-cuda-driver.so",
            CudaOptions::native_aot(),
        )
    }
    .err()
    .unwrap();
    assert_eq!(
        (error.kind, error.driver_code),
        (ErrorKind::Unavailable, None)
    );
    // 7. Driver older than the profile minimum (native profile floor is 12.9 > 12.8).
    let error =
        unsafe { CudaRuntime::load(fixture.path.to_str().unwrap(), CudaOptions::native_aot()) }
            .err()
            .unwrap();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    // Every refusal above stayed before kernel launch.
    assert_eq!(fixture.calls(16), 0);
    jit.dispose().unwrap();
}

// -------------------------------------------------------- GNDBG-023 / GNDBG-024
#[test]
fn gndbg_024_profiler_command_is_explicit_kernel_replay_without_overwrite_or_fallback() {
    let spec = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/spec/gpu-native-debug.md"),
    )
    .unwrap();
    let start = spec
        .find("CUDA_DISABLE_PTX_JIT=1 KHAN_NATIVE_DEBUG_BUNDLE=\"$evidence/profile-sm120\"")
        .unwrap();
    let block = &spec[start..spec[start..].find("```").unwrap() + start];
    for required in [
        "ncu --target-processes all --set basic --kernel-name 'regex:^khan_kernel_'",
        "--import-source yes --source-folders \"$evidence/profile-sm120\"",
        "--export \"$evidence/native-debug-profile\"",
        "sm120_debug_native_aot_executes_same_sealed_image_without_ptx_jit -- --ignored --nocapture",
    ] {
        assert!(block.contains(required), "{required}\n{block}");
    }
    assert!(!block.contains("--force-overwrite") && !block.contains("--replay-mode application"));
    // The compiler bundle deliberately has no profiler-success flag; a profile can
    // only be established by actual correlated profiler output.
    assert!(spec.contains("The compiler bundle deliberately records no profiler-success flag."));
    let dir = Scratch::new("gndbg024b");
    let bundle = build_bundle(&dir, "sm_80", "sm_80");
    let receipt = json(&bundle.join("receipt.json"));
    assert_eq!(receipt["profilerQualification"], false);
    assert_eq!(receipt["deviceExecution"], false);
}
