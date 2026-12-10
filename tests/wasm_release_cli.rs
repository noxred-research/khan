//! `khan build --target wasm32-web` refuses an artifact that breaks its pinned profile (P009-T02). A `clang` shim runs the real
//! link and then injects one named defect (web/abi/inject-defect.mjs) into the linker output, so the production compiler is
//! exercised on a genuinely defective artifact; `write_web_dist` is also called directly with a defective module.
#[path = "common/exec_fixture.rs"]
mod exec_fixture;
use khan::wasm_features::FeatureSet;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const SCALAR: &str = "fn square(x i64) -> i64 { x x * } fn main() { 12 square println }";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn scratch(label: &str) -> PathBuf {
    let dir = root().join(format!(
        "target/wasm-release-cli-tests/{label}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A directory with a `clang` shim: it runs the real clang, then, when `KHAN_INJECT` is set, defects the linked `.wasm`.
fn shim(dir: &Path) -> PathBuf {
    let real = String::from_utf8(
        Command::new("sh")
            .args(["-c", "command -v clang"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned();
    assert!(!real.is_empty(), "clang is required");
    let bin = dir.join("shim");
    fs::create_dir_all(&bin).unwrap();
    let script = format!(
        "#!/bin/sh\n{real} \"$@\" || exit $?\nprev=\nout=\nfor a in \"$@\"; do if [ \"$prev\" = \"-o\" ]; then out=$a; fi; prev=$a; done\ncase \"$out\" in *.wasm) if [ -n \"$KHAN_INJECT\" ]; then node {} \"$out\" \"$KHAN_INJECT\" || exit 97; fi;; esac\n",
        root().join("web/abi/inject-defect.mjs").display()
    );
    let path = bin.join("clang");
    exec_fixture::install_executable(&path, script.as_bytes(), 0o755);
    bin
}

fn build(dir: &Path, name: &str, flags: &[&str], defect: Option<&str>) -> (Output, PathBuf) {
    let source = dir.join(format!("{name}.kh"));
    fs::write(&source, SCALAR).unwrap();
    let out = dir.join(format!("{name}.wasm"));
    let path = format!(
        "{}:{}",
        shim(dir).display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut command = Command::new(env!("CARGO_BIN_EXE_khan"));
    command
        .arg("build")
        .arg(&source)
        .args(["--target", "wasm32-web"])
        .args(flags)
        .arg("-o")
        .arg(&out)
        .env("PATH", path);
    if let Some(defect) = defect {
        command.env("KHAN_INJECT", defect);
    }
    (command.output().unwrap(), out)
}

#[test]
fn a_clean_build_passes_the_release_gate_and_every_defect_is_refused_before_anything_is_written() {
    let dir = scratch("single");
    let (clean, out) = build(&dir, "clean", &[], None);
    assert!(clean.status.success(), "{clean:?}");
    assert!(out.exists() && out.with_extension("web.json").exists());
    // The feature-set check of the link step runs first and names its own code for custom sections and start sections; the
    // pinned-profile scan names the rest (and both agree that nothing is written).
    for (defect, codes) in [
        ("debug-info-section", vec!["F002", "F021"]),
        ("source-map-url", vec!["F002", "F021"]),
        ("linking-section", vec!["F002", "F021"]),
        ("host-path-in-custom-section", vec!["F022"]),
        ("unlisted-custom-section", vec!["F002", "F025"]),
        ("start-section", vec!["F005", "F026"]),
        ("memory-maximum-above-ceiling", vec!["F023"]),
        ("memory-maximum-absent", vec!["F023"]),
        ("import-unpinned-env-function", vec!["F024"]),
        ("import-outside-env", vec!["F024"]),
        ("extra-function-export", vec!["F020"]),
        ("extra-global-export", vec!["F001", "F020"]),
    ] {
        let (built, out) = build(&dir, defect, &[], Some(defect));
        assert!(!built.status.success(), "{defect}: build succeeded");
        let stderr = String::from_utf8_lossy(&built.stderr);
        assert!(
            codes
                .iter()
                .any(|code| stderr.contains(&format!("{code}:"))),
            "{defect}: expected one of {codes:?}, got {stderr}"
        );
        assert!(!out.exists(), "{defect}: an artifact was written");
        assert!(
            !out.with_extension("web.json").exists(),
            "{defect}: a manifest was written"
        );
    }
}

#[test]
fn a_web_dist_build_is_refused_for_every_feature_set_when_the_link_is_defective() {
    let dir = scratch("dist");
    let (clean, _) = build(&dir, "clean-dist", &["--wasm-feature-sets"], None);
    assert!(clean.status.success(), "{clean:?}");
    assert!(dir.join("clean-dist.wasm/khan.web.json").exists());
    let (built, out) = build(
        &dir,
        "bad-dist",
        &["--wasm-feature-sets"],
        Some("extra-function-export"),
    );
    assert!(!built.status.success(), "{built:?}");
    let stderr = String::from_utf8_lossy(&built.stderr);
    assert!(stderr.contains("F020:"), "{stderr}");
    assert!(!out.join("khan.web.json").exists());
}

#[test]
fn write_web_dist_applies_the_release_scan_after_its_own_checks() {
    let dir = scratch("direct");
    let (clean, out) = build(&dir, "module", &[], None);
    assert!(clean.status.success(), "{clean:?}");
    let bytes = fs::read(&out).unwrap();
    let abi: Value =
        serde_json::from_slice(&fs::read(out.with_extension("web.json")).unwrap()).unwrap();
    let write = |name: &str, bytes: Vec<u8>| {
        khan::web_dist::write_web_dist(
            &dir.join(name),
            &khan::web_dist::DistRequest {
                name: "module",
                modules: vec![khan::web_dist::DistModule {
                    feature_set: FeatureSet::Mvp,
                    bytes,
                    abi: abi.clone(),
                }],
                shaders: Vec::new(),
                clang_version: "test".into(),
            },
        )
    };
    write("ok", bytes.clone()).unwrap_or_else(|e| panic!("clean module refused: {e}"));
    // A `name` custom section is on the allowlist (so WD007 passes) but may not carry an absolute host path (F022).
    let mut pathy = bytes;
    let payload = [&[4u8][..], b"name", b"/home/builder/khan"].concat();
    pathy.push(0);
    pathy.push(payload.len() as u8);
    pathy.extend_from_slice(&payload);
    let error = write("bad", pathy).unwrap_err();
    assert!(error.starts_with("F022:"), "{error}");
    assert!(!dir.join("bad/khan.web.json").exists());
}

#[test]
fn produced_web_dist_manifests_conform_to_their_pins_and_every_drift_is_refused() {
    let dir = scratch("pins");
    let kernel = root().join("examples/gpu-ports/vector-add-u32.kh");
    let kernel_arg = format!("{}:square", kernel.display());
    for (label, extra) in [
        ("cpu", Vec::new()),
        ("gpu", vec!["--gpu-kernel", kernel_arg.as_str()]),
    ] {
        let mut flags = vec!["--wasm-feature-sets"];
        flags.extend(extra.iter().copied());
        let (built, out) = build(&dir, label, &flags, None);
        assert!(built.status.success(), "{label}: {built:?}");
        let manifest: Value =
            serde_json::from_slice(&fs::read(out.join("khan.web.json")).unwrap()).unwrap();
        khan::web_dist::check_manifest_pins(&manifest).unwrap_or_else(|e| panic!("{label}: {e}"));
        if label == "cpu" {
            continue;
        }
        type Mutant = (&'static str, Box<dyn Fn(&mut Value)>);
        let mutants: Vec<Mutant> = vec![
            (
                "extra top-level key",
                Box::new(|m| m["debug_symbols"] = Value::Bool(true)),
            ),
            (
                "unknown authority",
                Box::new(|m| m["authorities"]["granted"] = serde_json::json!(["fetch.get"])),
            ),
            (
                "approved host import",
                Box::new(|m| {
                    m["authorities"]["approved_imports"] =
                        serde_json::json!([{"module": "khan_host", "name": "fetch_start"}])
                }),
            ),
            (
                "target without gpu",
                Box::new(|m| m["authorities"]["target"] = Value::from("cpu-only")),
            ),
            (
                "unpinned target",
                Box::new(|m| m["authorities"]["target"] = Value::from("webgl")),
            ),
            (
                "gpu shader key",
                Box::new(|m| m["gpu"]["shaders"][0]["adapter_info"] = Value::from("x")),
            ),
            (
                "gpu workgroup",
                Box::new(|m| m["gpu"]["shaders"][0]["workgroup_size"] = serde_json::json!([64, 1])),
            ),
            (
                "allowlist widened",
                Box::new(|m| {
                    m["custom_sections"]["allowlist"] =
                        serde_json::json!(["khan.abi", "name", "producers", "target_features"])
                }),
            ),
            (
                "file media type",
                Box::new(|m| m["files"][0]["media_type"] = Value::from("text/html")),
            ),
            (
                "schema version",
                Box::new(|m| m["schema_version"] = Value::from(2)),
            ),
            (
                "world",
                Box::new(|m| m["package"]["world"] = Value::from("wasi")),
            ),
            (
                "package key",
                Box::new(|m| m["package"]["host_path"] = Value::from("/home/x")),
            ),
        ];
        for (name, mutate) in mutants {
            let mut broken = manifest.clone();
            mutate(&mut broken);
            let error = khan::web_dist::check_manifest_pins(&broken)
                .err()
                .unwrap_or_else(|| panic!("{name}: accepted"));
            assert!(error.starts_with("WD020:"), "{name}: {error}");
        }
    }
}
