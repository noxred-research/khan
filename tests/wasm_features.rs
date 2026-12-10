//! Progressive CPU feature sets: real compiler artifacts, byte-level inspection
//! and mutated baselines. The Node loader tests (`web/test/wasm-features.test.mjs`)
//! consume the artifacts and mutants written under `target/wasm-tests/features`.
use khan::wasm_features::{FeatureSet, inspect, probe_modules, verify, verify_module};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::LazyLock,
};

const SCALAR: &str = "fn add(a i64, b i64) -> i64 { a b + } fn main() { 40 2 add println }";

fn directory() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/wasm-tests/features")
}

fn khan(source: &Path, output: &Path, flags: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(source)
        .args(flags)
        .arg("-o")
        .arg(output)
        .output()
        .unwrap()
}

/// Build the scalar and the resource bundles once for every test in this file.
fn fixtures() -> &'static PathBuf {
    static BUILT: LazyLock<PathBuf> = LazyLock::new(|| {
        let dir = directory();
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("add.kh"), SCALAR).unwrap();
        let resource = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/buffers.kh");
        for (source, name) in [(dir.join("add.kh"), "add"), (resource, "buffers")] {
            let built = khan(
                &source,
                &dir.join(format!("{name}-dist")),
                &["--target", "wasm32-web", "--wasm-feature-sets"],
            );
            assert!(built.status.success(), "{built:?}");
        }
        write_mutants(&dir);
        dir
    });
    &BUILT
}

fn manifest_in(root: &Path, name: &str) -> Value {
    serde_json::from_slice(&fs::read(root.join(format!("{name}-dist/khan.web.json"))).unwrap())
        .unwrap()
}

fn manifest(name: &str) -> Value {
    manifest_in(fixtures(), name)
}

/// Module bytes of one feature set, found through the web manifest like a loader would.
fn module_bytes(name: &str, set: FeatureSet) -> Vec<u8> {
    module_bytes_in(fixtures(), name, set)
}

/// The same lookup for a directory that is still being built (no re-entry into `fixtures`).
fn module_bytes_in(root: &Path, name: &str, set: FeatureSet) -> Vec<u8> {
    let manifest = manifest_in(root, name);
    let file = manifest["package"]["modules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|module| module["feature_set"] == set.name())
        .unwrap()["file"]
        .as_str()
        .unwrap();
    fs::read(root.join(format!("{name}-dist")).join(file)).unwrap()
}

fn leb(mut value: usize) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return out;
        }
        out.push(byte | 0x80);
    }
}

fn read_leb(bytes: &[u8], at: &mut usize) -> usize {
    let mut value = 0;
    let mut shift = 0;
    loop {
        let byte = bytes[*at];
        *at += 1;
        value |= usize::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return value;
        }
        shift += 7;
    }
}

/// `(id, id offset, payload start, payload end)` of every section.
fn sections(bytes: &[u8]) -> Vec<(u8, usize, usize, usize)> {
    let mut at = 8;
    let mut found = Vec::new();
    while at < bytes.len() {
        let offset = at;
        let id = bytes[at];
        at += 1;
        let size = read_leb(bytes, &mut at);
        found.push((id, offset, at, at + size));
        at += size;
    }
    found
}

/// Insert stack-neutral instructions before the final `end` of the first function body.
fn splice_code(bytes: &[u8], insert: &[u8]) -> Vec<u8> {
    let (_, offset, start, end) = *sections(bytes).iter().find(|s| s.0 == 10).unwrap();
    let mut at = start;
    let count = read_leb(bytes, &mut at);
    let length = read_leb(bytes, &mut at);
    let mut changed = bytes[at..at + length - 1].to_vec();
    changed.extend_from_slice(insert);
    changed.push(0x0b);
    let mut payload = leb(count);
    payload.extend(leb(changed.len()));
    payload.extend(changed);
    payload.extend_from_slice(&bytes[at + length..end]);
    let mut out = bytes[..offset].to_vec();
    out.push(10);
    out.extend(leb(payload.len()));
    out.extend(payload);
    out.extend_from_slice(&bytes[end..]);
    out
}

/// Replace the limits flags byte of the (single) defined memory.
fn memory_flags(bytes: &[u8], flags: u8) -> Vec<u8> {
    let (_, _, start, _) = *sections(bytes).iter().find(|s| s.0 == 5).unwrap();
    let mut out = bytes.to_vec();
    assert_eq!(out[start], 1, "one defined memory");
    out[start + 1] = flags;
    out
}

fn custom_section(bytes: &[u8], name: &str, payload: &[u8]) -> Vec<u8> {
    let mut body = leb(name.len());
    body.extend_from_slice(name.as_bytes());
    body.extend_from_slice(payload);
    let mut out = bytes.to_vec();
    out.push(0);
    out.extend(leb(body.len()));
    out.extend(body);
    out
}

fn target_features(bytes: &[u8], names: &[&str]) -> Vec<u8> {
    let mut payload = leb(names.len());
    for name in names {
        payload.push(b'+');
        payload.extend(leb(name.len()));
        payload.extend_from_slice(name.as_bytes());
    }
    custom_section(bytes, "target_features", &payload)
}

/// `v128.const 0; drop`
const V128_DROP: [u8; 19] = [
    0xfd, 0x0c, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x1a,
];

type Mutation = (&'static str, Vec<u8>, &'static [&'static str]);

fn mutations(baseline: &[u8]) -> Vec<Mutation> {
    vec![
        (
            "simd-opcode",
            splice_code(baseline, &V128_DROP),
            &["simd128"],
        ),
        (
            "atomic-opcode",
            splice_code(baseline, &[0x41, 0, 0xfe, 0x10, 2, 0, 0x1a]),
            &["atomics"],
        ),
        (
            "bulk-memory-opcode",
            splice_code(baseline, &[0x41, 0, 0x41, 0, 0x41, 0, 0xfc, 0x0b, 0]),
            &["bulk-memory"],
        ),
        (
            "shared-memory-flag",
            memory_flags(baseline, 3),
            &["shared-memory"],
        ),
        ("memory64-flag", memory_flags(baseline, 5), &["memory64"]),
        (
            "sign-extension-opcode",
            splice_code(baseline, &[0x41, 0, 0xc0, 0x1a]),
            &["sign-extension"],
        ),
    ]
}

fn write_mutants(dir: &Path) {
    let baseline = module_bytes_in(dir, "add", FeatureSet::Mvp);
    let mut expected = serde_json::Map::new();
    fs::create_dir_all(dir.join("mutants")).unwrap();
    for (name, bytes, features) in mutations(&baseline) {
        fs::write(dir.join("mutants").join(format!("{name}.wasm")), bytes).unwrap();
        expected.insert(name.into(), json!(features));
    }
    fs::write(
        dir.join("mutants/expected.json"),
        Value::Object(expected).to_string(),
    )
    .unwrap();
}

#[test]
fn compiler_bundle_artifacts_pass_inspection_and_declare_their_sets() {
    let _ = fixtures();
    let manifest = manifest("add");
    assert_eq!(manifest["kind"], "khan-web-manifest");
    assert_eq!(manifest["features"]["baseline"], "mvp");
    let entries = manifest["features"]["entries"].as_array().unwrap();
    let names: Vec<&str> = entries
        .iter()
        .map(|entry| entry["feature_set"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["mvp", "simd128", "threads"]);
    let modules = manifest["package"]["modules"].as_array().unwrap();
    for ((entry, module), set) in entries.iter().zip(modules).zip(FeatureSet::ALL) {
        let bytes = module_bytes("add", set);
        let inspection = verify_module(&bytes, set).unwrap();
        assert_eq!(entry["observed_features"], json!(inspection.features));
        assert_eq!(entry["requires"], json!(set.requires()));
        assert_eq!(module["abi"]["feature_set"], set.name());
        assert_eq!(entry["module"], module["file"]);
        let file = module["file"].as_str().unwrap();
        assert_eq!(
            module["abi"]["module"]["path"].as_str().unwrap(),
            file.rsplit('/').next().unwrap()
        );
        assert!(!inspection.has_start);
    }
    let baseline = inspect(&module_bytes("add", FeatureSet::Mvp)).unwrap();
    assert!(baseline.features.is_empty() && baseline.target_features.is_empty());
    assert!(baseline.memories.iter().all(|m| !m.shared && !m.memory64));
    let simd = inspect(&module_bytes("add", FeatureSet::Simd128)).unwrap();
    assert_eq!(simd.target_features, ["+simd128"]);
    let threads = inspect(&module_bytes("add", FeatureSet::Threads)).unwrap();
    assert_eq!(
        threads.features,
        BTreeSet::from(["shared-memory".to_string()])
    );
    let memory = &threads.memories[0];
    assert!(memory.imported && memory.shared && !memory.memory64);
    assert_eq!((memory.minimum, memory.maximum), (32, Some(256)));
}

#[test]
fn a_module_is_rejected_by_every_set_that_does_not_permit_it() {
    let _ = fixtures();
    let simd = module_bytes("add", FeatureSet::Simd128);
    let threads = module_bytes("add", FeatureSet::Threads);
    let baseline = module_bytes("add", FeatureSet::Mvp);
    let error = verify_module(&threads, FeatureSet::Mvp).unwrap_err();
    assert!(
        error.contains("F001") && error.contains("shared-memory"),
        "{error}"
    );
    assert!(
        verify_module(&threads, FeatureSet::Simd128)
            .unwrap_err()
            .contains("F001")
    );
    assert!(
        verify_module(&baseline, FeatureSet::Threads)
            .unwrap_err()
            .contains("lacks required")
    );
    assert!(verify_module(&simd, FeatureSet::Simd128).is_ok());
    let error = verify_module(&simd, FeatureSet::Mvp).unwrap_err();
    assert!(
        error.contains("F002") && error.contains("target_features"),
        "{error}"
    );
    let claimed = target_features(&baseline, &["simd128"]);
    assert!(verify_module(&claimed, FeatureSet::Mvp).is_err());
    let atomics = target_features(&baseline, &["atomics"]);
    let error = verify_module(&atomics, FeatureSet::Simd128).unwrap_err();
    assert!(error.contains("+atomics"), "{error}");
    let other = custom_section(&baseline, "producers", &[0]);
    assert!(
        verify_module(&other, FeatureSet::Mvp)
            .unwrap_err()
            .contains("allowlist")
    );
}

#[test]
fn mutated_baselines_with_optional_constructs_are_rejected() {
    let _ = fixtures();
    let baseline = module_bytes("add", FeatureSet::Mvp);
    assert!(verify_module(&baseline, FeatureSet::Mvp).is_ok());
    for (name, bytes, features) in mutations(&baseline) {
        let observed = inspect(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            observed.features,
            features.iter().map(|f| f.to_string()).collect(),
            "{name}"
        );
        let error = verify(&observed, FeatureSet::Mvp).unwrap_err();
        assert!(
            error.contains("F001") && error.contains(features[0]),
            "{name}: {error}"
        );
    }
    // The mutated SIMD baseline is legal in the simd128 set and only there.
    let simd = inspect(&splice_code(&baseline, &V128_DROP)).unwrap();
    assert!(verify(&simd, FeatureSet::Simd128).is_ok());
    assert!(verify(&simd, FeatureSet::Threads).is_err());
    // The decoder follows immediates, not byte values: 0xfd inside an i64.const is no SIMD opcode.
    let constant = [0x42, 0xfd, 0x7e, 0x1a];
    assert!(
        inspect(&splice_code(&baseline, &constant))
            .unwrap()
            .features
            .is_empty()
    );
}

#[test]
fn probe_modules_use_exactly_the_feature_they_probe() {
    let probes = probe_modules();
    assert_eq!(
        probes.keys().map(String::as_str).collect::<Vec<_>>(),
        [
            "atomics",
            "bulk-memory",
            "memory64",
            "shared-memory",
            "simd128"
        ]
    );
    for (feature, bytes) in probes {
        let observed = inspect(bytes).unwrap_or_else(|e| panic!("{feature}: {e}"));
        assert_eq!(
            observed.features,
            BTreeSet::from([feature.clone()]),
            "{feature}"
        );
    }
}

#[test]
fn inspector_refuses_malformed_and_unrecognized_input() {
    let _ = fixtures();
    let baseline = module_bytes("add", FeatureSet::Mvp);
    assert!(inspect(&baseline[..baseline.len() - 3]).is_err());
    assert!(inspect(&baseline[..7]).is_err());
    let mut header = baseline.clone();
    header[4] = 2;
    assert!(inspect(&header).unwrap_err().contains("header"));
    // 0x27 and the GC prefix 0xfb are in no table row.
    let error = inspect(&splice_code(&baseline, &[0x27])).unwrap_err();
    assert!(error.contains("F010"), "{error}");
    let error = inspect(&splice_code(&baseline, &[0xfb, 0x00])).unwrap_err();
    assert!(error.contains("F010"), "{error}");
    // A start section is part of no feature set.
    let mut start = baseline.clone();
    start.extend([8, 1, 0]);
    let error = verify_module(&start, FeatureSet::Mvp).unwrap_err();
    assert!(error.contains("F005"), "{error}");
}

#[test]
fn vector_code_emitted_by_clang_is_detected_and_baseline_lowering_stays_scalar() {
    let work = fixtures().join("vector");
    fs::create_dir_all(&work).unwrap();
    let ir = work.join("vector.ll");
    fs::write(
        &ir,
        "target triple = \"wasm32-unknown-unknown\"\n\
         define <4 x i32> @vadd(<4 x i32> %a, <4 x i32> %b) {\n  %r = add <4 x i32> %a, %b\n  ret <4 x i32> %r\n}\n",
    )
    .unwrap();
    let link = |flags: &[&str], out: &str| {
        let status = Command::new("clang")
            .args([
                "--target=wasm32-unknown-unknown",
                "-mcpu=mvp",
                "-O2",
                "--no-wasm-opt",
                "-nostdlib",
                "-Wl,--no-entry",
                "-Wl,--export=vadd",
            ])
            .args(flags)
            .arg(&ir)
            .arg("-o")
            .arg(work.join(out))
            .status()
            .unwrap();
        assert!(status.success());
        fs::read(work.join(out)).unwrap()
    };
    let observed = inspect(&link(&["-msimd128"], "simd.wasm")).unwrap();
    assert!(observed.features.contains("simd128"));
    assert!(
        verify(&observed, FeatureSet::Mvp)
            .unwrap_err()
            .contains("simd128")
    );
    assert!(verify(&observed, FeatureSet::Simd128).is_ok());
    // Without -msimd128 the same IR lowers to MVP instructions only.
    assert!(verify_module(&link(&[], "scalar.wasm"), FeatureSet::Mvp).is_ok());
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn cli_single_set_builds_refusals_and_resource_bundle() {
    let dir = fixtures();
    let source = dir.join("add.kh");
    let single = khan(
        &source,
        &dir.join("one.wasm"),
        &["--target", "wasm32-web", "--wasm-feature-set", "simd128"],
    );
    assert!(single.status.success(), "{single:?}");
    let package: Value =
        serde_json::from_slice(&fs::read(dir.join("one.web.json")).unwrap()).unwrap();
    assert_eq!(package["feature_set"], "simd128");
    verify_module(
        &fs::read(dir.join("one.wasm")).unwrap(),
        FeatureSet::Simd128,
    )
    .unwrap();

    let refused = khan(
        &source,
        &dir.join("m64.wasm"),
        &["--target", "wasm32-web", "--wasm-feature-set", "memory64"],
    );
    assert!(!refused.status.success());
    assert!(stderr(&refused).contains("F004: feature set memory64 is refused"));
    assert!(!dir.join("m64.wasm").exists());

    let unknown = khan(
        &source,
        &dir.join("u.wasm"),
        &["--target", "wasm32-web", "--wasm-feature-set", "gc"],
    );
    assert!(stderr(&unknown).contains("F004: unknown Wasm feature set gc"));

    let native = khan(
        &source,
        &dir.join("n.out"),
        &["--wasm-feature-set", "simd128"],
    );
    assert!(stderr(&native).contains("WF006"));

    let resource = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/buffers.kh");
    let threads = khan(
        &resource,
        &dir.join("rt.wasm"),
        &["--target", "wasm32-web", "--wasm-feature-set", "threads"],
    );
    assert!(stderr(&threads).contains("scalar-wasm-0 ABI"));
    assert!(!dir.join("rt.wasm").exists());

    // The resource bundle has no threads artifact or manifest entry.
    let bundle = manifest("buffers");
    let sets: Vec<&str> = bundle["features"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["feature_set"].as_str().unwrap())
        .collect();
    assert_eq!(sets, ["mvp", "simd128"]);
    for set in [FeatureSet::Mvp, FeatureSet::Simd128] {
        verify_module(&module_bytes("buffers", set), set).unwrap();
    }
}
