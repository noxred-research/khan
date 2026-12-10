#[path = "common/exec_fixture.rs"]
mod exec_fixture;
use std::{
    fs,
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

const SOURCE: &str = "record Pair {left Buffer<i64>,right Buffer<i64>,marker i64}
fn main() effects [allocation trap host-io] {
    1 buffer.new 2 buffer.new 99 record.new Pair let p
    p field.with Pair left inout {
        p field.get Pair marker println
        p field.with Pair right inout {buffer.len println}
        0 7 buffer.set
    }
    p field.with Pair left in {0 buffer.get println}
}";

fn fixture(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/disjoint-backends/{name}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    fs::create_dir_all(&dir).unwrap();
    let compiler = dir.join("compiler");
    let staged = dir.join("compiler.partial");
    exec_fixture::install_executable(
        &staged,
        &fs::read(env!("CARGO_BIN_EXE_khan")).unwrap(),
        std::os::unix::fs::PermissionsExt::mode(
            &fs::metadata(env!("CARGO_BIN_EXE_khan"))
                .unwrap()
                .permissions(),
        ) & 0o777,
    );
    fs::rename(&staged, &compiler).unwrap();
    let source = dir.join("siblings.kh");
    fs::write(&source, SOURCE).unwrap();
    (dir, compiler, source)
}

#[test]
fn actual_native_sibling_loans_keep_each_field_usable() {
    let (dir, compiler, source) = fixture("native");
    let output = dir.join("siblings");
    let built = Command::new(&compiler)
        .arg("build")
        .arg(&source)
        .args([
            "--language-profile",
            "data-types-experiment-0",
            "--experimental-llvm",
            "-o",
        ])
        .arg(&output)
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    let run = Command::new(&output).output().unwrap();
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"99\n2\n7\n");
}

#[test]
fn actual_wasm_and_worker_sibling_loans_release_all_resources() {
    let (dir, compiler, source) = fixture("wasm");
    let output = dir.join("siblings.wasm");
    let built = Command::new(&compiler)
        .arg("build")
        .arg(&source)
        .args([
            "--language-profile",
            "data-types-experiment-0",
            "--target",
            "wasm32-web",
            "-o",
        ])
        .arg(&output)
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    let run = Command::new("node").current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["--input-type=module", "-e", r#"
import fs from 'node:fs';
import {instantiatePackage} from './web/wasm-runtime.mjs';
import {createWorkerScheduler} from './web/worker-runtime.mjs';
const manifest=JSON.parse(fs.readFileSync(process.argv[2]));
const bytes=fs.readFileSync(process.argv[1]);
if(manifest.schema_version!==3||manifest.abi_version!=='owning-records-wasm-0')throw Error('unexpected ABI change');
let output='';
const runtime=await instantiatePackage(manifest,bytes,{output:s=>output+=s});
try {
  runtime.call('main');
  const state=runtime.snapshot();
  if(state.resource_bytes!==0||state.resource_handles!==0)throw Error('resource leak');
} finally {runtime.dispose();}
if(output!=='99\n2\n7\n')throw Error('incorrect direct result');
const scheduler=createWorkerScheduler({platform:'node'});
try {
  let worker='';
  const result=await scheduler.submit({manifest,bytes,name:'main',output:s=>worker+=s}).result;
  if(result.status!=='success'||worker!=='99\n2\n7\n')throw Error('incorrect Worker result');
} finally {await scheduler.dispose();}
process.stdout.write(output);
"#]).arg(&output).arg(output.with_extension("web.json")).output().unwrap();
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"99\n2\n7\n");
}
