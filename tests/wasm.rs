use std::{fs, path::PathBuf, process::Command};
#[test]
fn production_cli_emits_wasm_that_the_host_actually_executes() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/wasm-tests");
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("scalar.kh");
    let wasm = dir.join("scalar.wasm");
    fs::write(
        &source,
        "fn square(x i64) -> i64 { x x * } fn fail() { 7 println 1 0 / drop } fn both(a bool, b bool) -> bool { a b and } fn either(a bool, b bool) -> bool { a b or } fn main() { 12 square println }",
    )
    .unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args(["--target", "wasm32-web", "-o"])
        .arg(&wasm)
        .output()
        .unwrap();
    assert!(build.status.success(), "{:?}", build);
    let output=Command::new("node").args(["--input-type=module","-e", "import {readFile} from 'node:fs/promises'; const bytes=await readFile(process.argv[1]);let out='';const {instance}=await WebAssembly.instantiate(bytes,{env:{khan_print_i64:(v,n)=>{out+=String(v)+(n?'\\n':'')},khan_fail:c=>{throw Error('R'+c)}}});if(instance.exports.khan_737175617265(7n)!==49n)throw Error('incorrect square');for(const a of [0,1])for(const b of [0,1]){if(instance.exports.khan_626f7468(a,b)!==(a&b))throw Error('incorrect boolean and');if(instance.exports.khan_656974686572(a,b)!==(a|b))throw Error('incorrect boolean or');}instance.exports.khan_6d61696e();process.stdout.write(out);"]).arg(&wasm).output().unwrap();
    assert!(output.status.success(), "{:?}", output);
    assert_eq!(output.stdout, b"144\n");
}

#[test]
fn production_resource_fixture_is_compiled_and_executed_by_the_real_binding() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/wasm-tests");
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("resource.kh");
    let wasm = dir.join("resource.wasm");
    let program = format!(
        "{}\n{}",
        include_str!("../examples/buffers.kh"),
        "fn bounds(){1 buffer.new let b b 1 buffer.get println} fn negative_length(){-1 buffer.new drop} fn overflow_length(){9223372036854775807 buffer.new drop} fn trap_with_live(){7 println 1 buffer.new let b b -1 buffer.get println} fn passthrough(take b Buffer<i64>)->Buffer<i64>{b} fn ownership()->i64{1 buffer.new let b b 0 42 buffer.set b passthrough let c c 0 buffer.get} fn length(in b Buffer<i64>)->i64{b buffer.len} fn loop_cleanup(){100 while{dup 0 >}{1 buffer.new length drop 1 -} drop 2097152 buffer.new buffer.len println}"
    );
    fs::write(&source, program).unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args(["--target", "wasm32-web", "-o"])
        .arg(&wasm)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let manifest = wasm.with_extension("web.json");
    let metadata = fs::read_to_string(&manifest).unwrap();
    assert!(metadata.contains("resource-wasm-0") && metadata.contains("max_resource_bytes"));
    let loader = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web/wasm-runtime.mjs");
    let node=Command::new("node").args(["--input-type=module","-e", "import {readFile} from 'node:fs/promises';import {pathToFileURL} from 'node:url';const {instantiatePackage}=await import(pathToFileURL(process.argv[1]));const manifest=JSON.parse(await readFile(process.argv[3],'utf8'));const bytes=await readFile(process.argv[2]);let stdout='';const runtime=await instantiatePackage(manifest,bytes,{output:t=>stdout+=t});if(runtime.call('ownership')!==42n)throw Error('incorrect owner transfer');runtime.call('main');process.stdout.write(stdout);runtime.dispose();"]).arg(loader).arg(&wasm).arg(manifest).output().unwrap();
    assert!(node.status.success(), "{node:?}");
    assert_eq!(node.stdout, b"10\n4\n4\n");
}
