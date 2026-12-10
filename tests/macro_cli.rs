#![cfg(all(target_os = "linux", target_env = "gnu"))]
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/macro-cli-tests");
        fs::create_dir_all(&root).unwrap();
        let path = root.join(format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }
    fn review(&self) -> PathBuf {
        let path = self.0.join("identity.json");
        let output = self.run(&[
            "macro-identity",
            env!("CARGO_BIN_EXE_khan-macro-worker"),
            "-o",
            path.to_str().unwrap(),
        ]);
        assert!(output.status.success(), "{output:?}");
        path
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn source() -> &'static str {
    "comptime { fn six() -> i64 {6} } macro add { ($n:int) => {$n $eval(six) +} } fn main() {add!(36) println}"
}
fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
fn check_bundle(output: &Path, original: &[u8]) {
    let receipt: serde_json::Value =
        serde_json::from_slice(&fs::read(output.with_extension("macro.json")).unwrap()).unwrap();
    let expanded = fs::read(output).unwrap();
    let map = fs::read(output.with_extension("macro.map.bin")).unwrap();
    let request = fs::read(output.with_extension("macro.request.bin")).unwrap();
    let manifest = fs::read(output.with_extension("macro.manifest.txt")).unwrap();
    assert_eq!(receipt["source_sha256"], sha(original));
    assert_eq!(receipt["expanded_sha256"], sha(&expanded));
    assert_eq!(receipt["span_map_sha256"], sha(&map));
    assert_eq!(receipt["request_sha256"], sha(&request));
    assert_eq!(receipt["manifest_sha256"], sha(&manifest));
    let mut digest = Sha256::new();
    digest.update(b"KMXBND\x01\0");
    for bytes in [&request, &expanded, &map, &manifest] {
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    }
    assert_eq!(
        receipt["derived_source_bundle_sha256"],
        digest
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    assert_eq!(receipt["compiler_checked"], true);
    assert_eq!(receipt["publication_authorized"], false);
}
#[test]
fn isolated_cli_runs_real_expansion_and_preserves_derivation_bundle_and_source() {
    let fixture = Fixture::new();
    let review = fixture.review();
    let input = fixture.0.join("source.kh");
    let output = fixture.0.join("expanded.kh");
    fs::write(&input, source()).unwrap();
    let actual = fixture.run(&[
        "expand",
        input.to_str().unwrap(),
        "--review",
        review.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--run",
    ]);
    assert!(actual.status.success(), "{actual:?}");
    assert_eq!(actual.stdout, b"42\n");
    assert_eq!(fs::read(&input).unwrap(), source().as_bytes());
    check_bundle(&output, source().as_bytes());
    let replay = fixture.run(&["run", output.to_str().unwrap()]);
    assert!(replay.status.success(), "{replay:?}");
    assert_eq!(replay.stdout, b"42\n");
}
#[test]
fn failed_worker_pin_and_duplicate_review_fields_publish_no_source() {
    for duplicate in [false, true] {
        let fixture = Fixture::new();
        let review = fixture.review();
        let original: serde_json::Value =
            serde_json::from_slice(&fs::read(&review).unwrap()).unwrap();
        let mut modified = original.clone();
        modified["worker"]["binary"]["sha256"] = serde_json::Value::String("0".repeat(64));
        let content = if duplicate {
            let encoded = serde_json::to_string(&original).unwrap();
            format!("{{\"kind\":\"khan-macro-review-input\",{}", &encoded[1..])
        } else {
            serde_json::to_string(&modified).unwrap()
        };
        fs::write(&review, content).unwrap();
        let input = fixture.0.join("source.kh");
        let output = fixture.0.join("expanded.kh");
        fs::write(&input, source()).unwrap();
        let actual = fixture.run(&[
            "expand",
            input.to_str().unwrap(),
            "--review",
            review.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--run",
        ]);
        assert!(!actual.status.success());
        assert!(actual.stdout.is_empty());
        for extension in [
            "kh",
            "macro.map.bin",
            "macro.request.bin",
            "macro.manifest.txt",
            "macro.json",
        ] {
            assert!(!output.with_extension(extension).exists());
        }
        assert_eq!(fs::read(&input).unwrap(), source().as_bytes());
    }
}
#[test]
fn source_and_existing_sidecar_are_preserved_before_execution() {
    let fixture = Fixture::new();
    let review = fixture.review();
    let input = fixture.0.join("source.kh");
    fs::write(&input, source()).unwrap();
    let same = fixture.run(&[
        "expand",
        input.to_str().unwrap(),
        "--review",
        review.to_str().unwrap(),
        "-o",
        input.to_str().unwrap(),
        "--run",
    ]);
    assert!(!same.status.success());
    assert!(same.stdout.is_empty());
    assert_eq!(fs::read(&input).unwrap(), source().as_bytes());
    let output = fixture.0.join("expanded.kh");
    let protected = output.with_extension("macro.map.bin");
    fs::write(&protected, b"retained-private-data").unwrap();
    let collision = fixture.run(&[
        "expand",
        input.to_str().unwrap(),
        "--review",
        review.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--run",
    ]);
    assert!(!collision.status.success());
    assert!(collision.stdout.is_empty());
    assert!(!output.exists());
    assert_eq!(fs::read(&protected).unwrap(), b"retained-private-data");
}
