#[path = "common/exec_fixture.rs"]
mod exec_fixture;
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

const SOURCE: &str = "record Pair { left Buffer<i64>, right Buffer<i64> } record Outer { pair Pair, marker i64 } fn fill(inout b Buffer<i64>) effects [trap] { b 0 7 buffer.set } fn first(in b Buffer<i64>) -> i64 effects [trap] { b 0 buffer.get } fn pass(take x Outer) -> Outer effects [] { x } fn main() effects [allocation trap host-io] { 1 buffer.new 2 buffer.new record.new Pair 99 record.new Outer let original original field.with Outer pair inout { field.with Pair left inout { fill } } original pass let moved moved field.with Outer pair in { field.with Pair left in { first } } println moved field.get Outer marker println } fn trap_owned() effects [allocation trap host-io] { 2 buffer.new 1 buffer.new record.new Pair let p 17 println trap } fn spin() effects [allocation trap host-io nontermination-possible] { 1 buffer.new 2 buffer.new record.new Pair let p 1 println while { true } { p field.with Pair left in { buffer.len drop } } }";

fn fresh(label: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/owning-wasm-tests");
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
fn snapshot_compiler(dir: &std::path::Path) -> PathBuf {
    // Every artifact uses and records this exact executable, even while another
    // specialist rebuilds Cargo's shared target/debug/khan pathname.
    let compiler = dir.join("compiler");
    let temporary = dir.join("compiler.partial");
    exec_fixture::install_executable(
        &temporary,
        &fs::read(env!("CARGO_BIN_EXE_khan")).unwrap(),
        std::os::unix::fs::PermissionsExt::mode(
            &fs::metadata(env!("CARGO_BIN_EXE_khan"))
                .unwrap()
                .permissions(),
        ) & 0o777,
    );
    fs::rename(temporary, &compiler).unwrap();
    compiler
}
fn cli(compiler: &PathBuf, source: &PathBuf, extra: &[&str]) -> Output {
    Command::new(compiler)
        .arg("build")
        .arg(source)
        .args([
            "--language-profile",
            "data-types-experiment-0",
            "--target",
            "wasm32-web",
        ])
        .args(extra)
        .output()
        .unwrap()
}
fn success(out: &Output) {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn production_owning_wasm_has_closed_schema_and_runs_actual_loader_and_worker() {
    let dir = fresh("production");
    let compiler = snapshot_compiler(&dir);
    let source = dir.join("owning.kh");
    let wasm = dir.join("owning.wasm");
    fs::write(&source, SOURCE).unwrap();
    success(&cli(&compiler, &source, &["-o", wasm.to_str().unwrap()]));
    let manifest_path = wasm.with_extension("web.json");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    assert_eq!(manifest["schema_version"], 3);
    assert_eq!(manifest["abi_version"], "owning-records-wasm-0");
    assert_eq!(manifest["resource_mode"], "buffer-i64-owned-records-v1");
    assert!(manifest["functions"].get("pass").is_none());
    assert!(manifest["functions"].get("first").is_none());
    let actual=Command::new("node").current_dir(env!("CARGO_MANIFEST_DIR"))
      .args(["--input-type=module","-e",r#"import fs from 'node:fs';import{instantiatePackage}from'./web/wasm-runtime.mjs';import{createWorkerScheduler}from'./web/worker-runtime.mjs';const manifest=JSON.parse(fs.readFileSync(process.argv[2]));const bytes=fs.readFileSync(process.argv[1]);let out='';const r=await instantiatePackage(manifest,bytes,{output:s=>out+=s});r.call('main');if(r.snapshot().resource_bytes!==0||r.snapshot().resource_handles!==0)throw Error('live owning leaves');r.dispose();const scheduler=createWorkerScheduler({platform:'node'});let worker='';try{const result=await scheduler.submit({manifest,bytes,name:'main',output:s=>worker+=s}).result;if(result.status!=='success'||worker!==out)throw Error(JSON.stringify(result));}finally{await scheduler.dispose();}process.stdout.write(out);"#])
      .arg(&wasm).arg(&manifest_path).output().unwrap();
    success(&actual);
    assert_eq!(actual.stdout, b"7\n99\n");
    let locator = serde_json::json!({"schema_version":1,"source":source,"source_sha256":khan::digest::sha256_hex(SOURCE.as_bytes()),"compiler":compiler,"compiler_sha256":khan::digest::sha256_hex(&fs::read(&compiler).unwrap()),"manifest":manifest_path,"module":wasm});
    fs::write(
        dir.parent().unwrap().join("inputs.json"),
        serde_json::to_vec_pretty(&locator).unwrap(),
    )
    .unwrap();
}

#[test]
fn explicit_owned_aggregate_export_rejects_before_artifact_installation() {
    let dir = fresh("export-reject");
    let compiler = snapshot_compiler(&dir);
    let source = dir.join("owning.kh");
    let wasm = dir.join("owned.wasm");
    fs::write(&source, SOURCE).unwrap();
    fs::write(&wasm, b"preserved module").unwrap();
    let sidecar = wasm.with_extension("web.json");
    fs::write(&sidecar, b"preserved sidecar").unwrap();
    let out = cli(
        &compiler,
        &source,
        &["--export", "pass=leak", "-o", wasm.to_str().unwrap()],
    );
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("B008"),
        "{out:?}"
    );
    assert_eq!(fs::read(wasm).unwrap(), b"preserved module");
    assert_eq!(fs::read(sidecar).unwrap(), b"preserved sidecar");
}
