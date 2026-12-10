//! Web-dist producer: `khan build --target wasm32-web --wasm-feature-sets -o <directory>` writes `khan.web.json`
//! plus content-hashed runtime assets. These tests check the producer's own invariants on real compiler output;
//! strict loader-side validation and mutated fixtures are in `web/test/web-manifest.test.mjs`.
use khan::digest::sha256_hex;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn work(label: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/wasm-tests/web-dist")
        .join(label);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn build(source: &Path, out: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(source)
        .args(["--target", "wasm32-web", "--wasm-feature-sets", "-o"])
        .arg(out)
        .output()
        .unwrap()
}

fn files_on_disk(root: &Path, at: &Path, out: &mut BTreeSet<String>) {
    for entry in fs::read_dir(at).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files_on_disk(root, &path, out);
        } else {
            out.insert(
                path.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
}

/// Relative specifiers that follow `from` in an emitted module.
fn relative_imports(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (at, _) in text.match_indices("from '.") {
        let rest = &text[at + 6..];
        found.push(rest[..rest.find('\'').unwrap()].to_owned());
    }
    found
}

#[test]
fn dist_lists_every_file_with_hashed_names_and_a_reproducible_build_id() {
    let dir = work("lists");
    let source = dir.join("add.kh");
    fs::write(
        &source,
        "fn add(a i64, b i64) -> i64 { a b + } fn main() { 40 2 add println }",
    )
    .unwrap();
    let out = dir.join("add-dist");
    let built = build(&source, &out);
    assert!(built.status.success(), "{built:?}");
    let manifest: Value =
        serde_json::from_slice(&fs::read(out.join("khan.web.json")).unwrap()).unwrap();
    assert_eq!(manifest["schema_version"], 1);
    assert_eq!(manifest["kind"], "khan-web-manifest");
    assert_eq!(manifest["profile"], "release");
    assert_eq!(manifest["build"]["compiler"]["name"], "khan");
    assert_eq!(
        manifest["build"]["compiler"]["version"],
        env!("CARGO_PKG_VERSION")
    );

    let files = manifest["files"].as_array().unwrap();
    let mut listed = BTreeSet::new();
    for file in files {
        let path = file["path"].as_str().unwrap();
        let bytes =
            fs::read(out.join(path)).unwrap_or_else(|_| panic!("listed file {path} is missing"));
        assert_eq!(
            file["size"].as_u64().unwrap() as usize,
            bytes.len(),
            "{path}"
        );
        let digest = sha256_hex(&bytes);
        assert_eq!(file["sha256"], digest, "{path}");
        if file["role"] != "types" {
            assert!(
                path.contains(&format!(".{}.", &digest[..12])),
                "{path} must embed its digest prefix"
            );
        }
        listed.insert(path.to_owned());
    }
    let mut on_disk = BTreeSet::new();
    files_on_disk(&out, &out, &mut on_disk);
    on_disk.remove("khan.web.json");
    assert_eq!(listed, on_disk, "no unlisted file and no missing file");

    // Only the manifest is un-hashed; the loader is unique.
    let loaders: Vec<_> = files.iter().filter(|f| f["role"] == "loader").collect();
    assert_eq!(loaders.len(), 1);
    assert!(
        loaders[0]["path"]
            .as_str()
            .unwrap()
            .starts_with("js/loader.")
    );
    assert_eq!(manifest["package"]["loader"], loaders[0]["path"]);

    // build_id: digest of sorted `path NUL sha256 LF` lines.
    let mut rows: Vec<(&str, &str)> = files
        .iter()
        .map(|f| (f["path"].as_str().unwrap(), f["sha256"].as_str().unwrap()))
        .collect();
    rows.sort();
    let text: String = rows.iter().map(|(p, h)| format!("{p}\0{h}\n")).collect();
    assert_eq!(manifest["build"]["build_id"], sha256_hex(text.as_bytes()));

    // Every relative import of every emitted module resolves to a listed, hashed file; nothing points at an unhashed name.
    for path in &listed {
        if !path.ends_with(".mjs") {
            continue;
        }
        let text = fs::read_to_string(out.join(path)).unwrap();
        let parent = Path::new(path).parent().unwrap();
        for specifier in relative_imports(&text) {
            let target = parent.join(&specifier);
            let normalized = target.components().fold(PathBuf::new(), |mut acc, part| {
                match part {
                    std::path::Component::ParentDir => {
                        acc.pop();
                    }
                    std::path::Component::CurDir => {}
                    other => acc.push(other),
                }
                acc
            });
            assert!(
                listed.contains(normalized.to_str().unwrap()),
                "{path} imports {specifier}, which is not a listed asset"
            );
        }
    }

    // Authorities follow the imports: this program prints, so only output.print is granted; cpu-only target.
    assert_eq!(manifest["authorities"]["target"], "cpu-only");
    assert_eq!(
        manifest["authorities"]["granted"],
        serde_json::json!(["output.print"])
    );
    assert_eq!(manifest["scheduler"]["isolation"]["coep"], "require-corp");
    // A package with a threads module also declares the shared-memory scheduler; every fallback is listed only for
    // the task kinds whose results are identical in both modes (ADR-K025, K025-AC02).
    assert_eq!(manifest["scheduler"]["shared_memory_scheduler"], true);
    let modes: Vec<&str> = manifest["scheduler"]["modes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        modes,
        ["main-realm", "dedicated-worker", "shared-memory-workers"]
    );
    let fallbacks: Vec<(&str, &str)> = manifest["scheduler"]["fallbacks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["from"].as_str().unwrap(), f["to"].as_str().unwrap()))
        .collect();
    assert_eq!(
        fallbacks,
        [
            ("shared-memory-workers", "dedicated-worker"),
            ("shared-memory-workers", "main-realm"),
            ("dedicated-worker", "main-realm")
        ]
    );
    for fallback in manifest["scheduler"]["fallbacks"].as_array().unwrap() {
        assert_eq!(
            fallback["equivalent_for"],
            serde_json::json!(["parallel-map", "ordered-reduce"])
        );
    }
    assert_eq!(
        manifest["fallbacks"]["preference"],
        serde_json::json!(["threads", "simd128", "mvp"])
    );
    assert_eq!(
        manifest["resources"]["memory"]["profiles"][0]["max_memory_bytes"],
        16777216
    );

    // The same source builds to the same manifest and the same asset digests.
    let again = dir.join("add-dist-again");
    assert!(build(&source, &again).status.success());
    assert_eq!(
        fs::read(out.join("khan.web.json")).unwrap(),
        fs::read(again.join("khan.web.json")).unwrap()
    );
}

#[test]
fn resource_program_grants_host_buffers_and_pure_program_grants_nothing() {
    let dir = work("resource");
    let resource = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/buffers.kh");
    let out = dir.join("buffers-dist");
    assert!(build(&resource, &out).status.success());
    let manifest: Value =
        serde_json::from_slice(&fs::read(out.join("khan.web.json")).unwrap()).unwrap();
    assert_eq!(manifest["package"]["abi_version"], "resource-wasm-0");
    let granted: BTreeSet<&str> = manifest["authorities"]["granted"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        granted,
        BTreeSet::from(["output.print", "resource.host-buffers"])
    );
    assert_eq!(
        manifest["resources"]["resource_ceilings"]["max_resource_bytes"],
        16777216
    );
    let sets: Vec<&str> = manifest["features"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["feature_set"].as_str().unwrap())
        .collect();
    assert_eq!(
        sets,
        ["mvp", "simd128"],
        "resource programs have no threads module"
    );
    assert!(manifest["scheduler"]["isolation"].is_null());
    assert_eq!(manifest["scheduler"]["shared_memory_scheduler"], false);
    assert_eq!(
        manifest["scheduler"]["fallbacks"],
        serde_json::json!([{"from": "dedicated-worker", "to": "main-realm",
            "reasons": ["worker-create-failed", "worker-csp-denied"],
            "equivalent_for": ["parallel-map", "ordered-reduce"]}])
    );

    let pure = dir.join("pure.kh");
    fs::write(&pure, "fn add(a i64, b i64) -> i64 { a b + }").unwrap();
    let pure_out = dir.join("pure-dist");
    assert!(build(&pure, &pure_out).status.success());
    let manifest: Value =
        serde_json::from_slice(&fs::read(pure_out.join("khan.web.json")).unwrap()).unwrap();
    assert_eq!(manifest["authorities"]["granted"], serde_json::json!([]));
}

#[test]
fn producer_refuses_existing_outputs_and_bad_package_names() {
    let dir = work("refuse");
    let source = dir.join("add.kh");
    fs::write(&source, "fn add(a i64, b i64) -> i64 { a b + }").unwrap();
    let out = dir.join("taken");
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("keep"), "x").unwrap();
    let refused = build(&source, &out);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("WD004"));
    assert_eq!(
        fs::read(out.join("keep")).unwrap(),
        b"x",
        "an existing directory is left untouched"
    );

    let bad = dir.join("9bad.kh");
    fs::write(&bad, "fn add(a i64, b i64) -> i64 { a b + }").unwrap();
    let refused = build(&bad, &dir.join("bad-dist"));
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("WD003"));
    assert!(
        !dir.join("bad-dist").exists(),
        "a refused build leaves no partial directory"
    );
}
