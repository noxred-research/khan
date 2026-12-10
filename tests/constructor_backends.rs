use khan::{Limits, check::LanguageProfile};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

const SOURCE: &str = r#"record Box generic [T] where [T Copy] { value T }
record Pair generic [T U] where [T Copy U Copy] { first T, second U }
record Phantom generic [T] where [T Copy] {}
word box generic [T] where [T Copy] [T -- Box[T]] effects [] { record.new Box[T] }
word unbox generic [T] where [T Copy] [Box[T] -- T] effects [] { field.get Box[T] value }
fn aggregate() -> Box[i64] effects [] { 41 record.new Box[i64] }
fn answer() -> i64 effects [] { 41 generic.call box [i64] generic.call unbox [i64] 1 + }
fn truth() -> bool effects [] { true generic.call box [bool] generic.call unbox [bool] }
fn nested() -> i64 effects [] { 13 generic.call box [i64] generic.call box [Box[i64]] generic.call unbox [Box[i64]] generic.call unbox [i64] }
fn pair_first() -> i64 effects [] { 9 true record.new Pair[i64 bool] field.get Pair[i64 bool] first }
fn pair_second() -> bool effects [] { 9 true record.new Pair[i64 bool] field.get Pair[i64 bool] second }
fn phantom() -> i64 effects [] { record.new Phantom[i64] drop record.new Phantom[bool] drop 2 }
fn scalar(x i64) -> i64 effects [] { x record.new Box[i64] field.get Box[i64] value }
fn counted() -> i64 effects [nontermination-possible] {
  0 record.new Box[i64] while { dup field.get Box[i64] value 5 < } {
    field.get Box[i64] value 1 + record.new Box[i64]
  } field.get Box[i64] value
}
fn spin() effects [host-io trap nontermination-possible] {
  1 println 0 record.new Box[i64] while { true } {
    field.get Box[i64] value 1 + record.new Box[i64]
  } drop
}
fn main() effects [host-io trap] { answer println truth println nested println }
"#;
const EXPECTED: &[u8] = b"42\ntrue\n13\n";

fn fresh(label: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/wasm-constructor-tests");
    fs::create_dir_all(&root).unwrap();
    let dir = root.join(format!(
        "{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    dir
}
fn cli(action: &str, source: &PathBuf, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg(action)
        .arg(source)
        .args(["--language-profile", "data-types-experiment-0"])
        .args(extra)
        .output()
        .unwrap()
}
fn success(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn actual_cli_generates_fresh_constructor_reference_native_and_wasm_artifacts() {
    let dir = fresh("production");
    let source = dir.join("constructors.kh");
    fs::write(&source, SOURCE).unwrap();
    success(&cli("check", &source, &[]));
    let reference = cli("run", &source, &[]);
    success(&reference);
    assert_eq!(reference.stdout, EXPECTED);
    let native = dir.join("constructors.native");
    success(&cli(
        "build",
        &source,
        &["--experimental-llvm", "-o", native.to_str().unwrap()],
    ));
    let actual = Command::new(&native).output().unwrap();
    success(&actual);
    assert_eq!(actual.stdout, EXPECTED);
    let wasm = dir.join("constructors.wasm");
    success(&cli(
        "build",
        &source,
        &["--target", "wasm32-web", "-o", wasm.to_str().unwrap()],
    ));
    let manifest_path = wasm.with_extension("web.json");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    assert_eq!(manifest["abi_version"], "copy-records-wasm-0");
    assert!(manifest["functions"].get("aggregate").is_none());
    let records = manifest["types"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"] == "record")
        .collect::<Vec<_>>();
    assert_eq!(records.len(), 6);
    let phantom = records
        .iter()
        .filter(|r| r["identity"]["declaration"] == "Phantom")
        .collect::<Vec<_>>();
    assert_eq!(phantom.len(), 2);
    assert_ne!(phantom[0]["id"], phantom[1]["id"]);
    assert!(
        phantom
            .iter()
            .all(|r| r["fields"].as_array().unwrap().is_empty())
    );
    let actual=Command::new("node").current_dir(env!("CARGO_MANIFEST_DIR"))
      .args(["--input-type=module","-e",r#"import fs from 'node:fs';import{instantiatePackage}from'./web/wasm-runtime.mjs';const m=JSON.parse(fs.readFileSync(process.argv[2]));let out='';const r=await instantiatePackage(m,fs.readFileSync(process.argv[1]),{output:s=>out+=s});r.call('main');if(r.call('counted')!==5n||r.call('pair_first')!==9n||r.call('pair_second')!==true||r.call('phantom')!==2n)throw Error('constructor scalar projections');r.dispose();process.stdout.write(out);"#])
      .arg(&wasm).arg(&manifest_path).output().unwrap();
    success(&actual);
    assert_eq!(actual.stdout, EXPECTED);
    let compiler = PathBuf::from(env!("CARGO_BIN_EXE_khan"));
    let locator = serde_json::json!({"schema_version":1,"module":wasm,"manifest":manifest_path,"source":source,"source_sha256":khan::digest::sha256_hex(SOURCE.as_bytes()),"compiler":compiler,"compiler_sha256":khan::digest::sha256_hex(&fs::read(&compiler).unwrap()),"expected_output":String::from_utf8_lossy(EXPECTED)});
    fs::write(
        dir.parent().unwrap().join("inputs.json"),
        serde_json::to_vec_pretty(&locator).unwrap(),
    )
    .unwrap();
}

#[test]
fn explicit_constructor_aggregate_export_rejects_without_output_installation() {
    let dir = fresh("export-rejection");
    let source = dir.join("constructors.kh");
    fs::write(&source, SOURCE).unwrap();
    let output = dir.join("hidden.wasm");
    let sidecar = output.with_extension("web.json");
    fs::write(&output, b"preserved wasm").unwrap();
    fs::write(&sidecar, b"preserved metadata").unwrap();
    let result = cli(
        "build",
        &source,
        &[
            "--target",
            "wasm32-web",
            "--export",
            "aggregate=leak",
            "-o",
            output.to_str().unwrap(),
        ],
    );
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("B008"),
        "{result:?}"
    );
    assert_eq!(fs::read(output).unwrap(), b"preserved wasm");
    assert_eq!(fs::read(sidecar).unwrap(), b"preserved metadata");
}

#[test]
fn constructor_source_does_not_enable_c_mlir_or_leaf_jit_backends() {
    let dir = fresh("backend-rejection");
    let source = dir.join("constructors.kh");
    fs::write(&source, SOURCE).unwrap();
    for (emit, code) in [("c-header", "C001"), ("mlir", "B008")] {
        let output = dir.join(format!("rejected.{emit}"));
        let result = cli(
            "build",
            &source,
            &["--emit", emit, "-o", output.to_str().unwrap()],
        );
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(code),
            "{emit}: {result:?}"
        );
        assert!(!output.exists());
    }
    let checked = khan::compile_with_profile(
        SOURCE,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    let jit = khan::jit::LeafJit::load_pinned_local_llvm().unwrap();
    let diagnostic = match jit.compile_pure_i64_leaf(&checked, "answer") {
        Ok(_) => panic!("Data constructor admitted to leaf JIT"),
        Err(e) => e,
    };
    assert!(
        diagnostic
            .message
            .contains("does not yet admit nominal data")
    );
    assert_eq!(jit.live_generations(), 0);
}
