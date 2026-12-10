use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};
struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "partial-package-cli-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        let w = Self(p);
        w.write("app/Khan.toml", MANIFEST);
        w.write("app/src/main.kh", SOURCE);
        w
    }
    fn write(&self, p: &str, s: &str) {
        let p = self.0.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, s).unwrap();
    }
    fn cli(&self, action: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg(action)
            .arg(self.0.join("app"))
            .arg("--workspace")
            .arg(&self.0)
            .args(args)
            .output()
            .unwrap()
    }
    fn lock(&self, target: &str) -> PathBuf {
        let p = self.0.join(format!("{target}.lock"));
        let o = self.cli("lock", &["--target", target, "-o", p.to_str().unwrap()]);
        assert!(o.status.success(), "{o:?}");
        p
    }
    fn build(&self, lock: &std::path::Path, target: &str, name: &str, extra: &[&str]) -> PathBuf {
        let p = self.0.join(name);
        let mut args = vec![
            "--locked",
            lock.to_str().unwrap(),
            "--target",
            target,
            "-o",
            p.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        let o = self.cli("build", &args);
        assert!(o.status.success(), "{o:?}");
        p
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
const MANIFEST: &str = "schema_version = 4\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"main\"\npublish = false\nlanguage_profile = \"data-types-experiment-0\"\n[sources]\nmain = \"src/main.kh\"\n";
const SOURCE: &str = "module main; pub record Pair {left Buffer<i64>,right Buffer<i64>} fn private_helper()->i64 effects []{77} pub fn owner(take p Pair)->Pair effects []{p} pub fn answer()->i64 effects [allocation trap]{1 buffer.new 2 buffer.new record.new Pair let p p field.take Pair left buffer.drop p field.with Pair right in {buffer.len}} fn main() effects [allocation trap host-io]{answer println}";
#[test]
fn locked_partial_native_reference_and_wasm_worker_execute_exact_original_schema() {
    let w = Workspace::new();
    let input = fs::read(w.0.join("app/src/main.kh")).unwrap();
    let m = fs::read(w.0.join("app/Khan.toml")).unwrap();
    let reference = w.lock("reference");
    let o = w.cli("run", &["--locked", reference.to_str().unwrap()]);
    assert!(o.status.success(), "{o:?}");
    assert_eq!(o.stdout, b"2\n");
    let native = w.lock("native-llvm");
    assert!(
        fs::read_to_string(&native)
            .unwrap()
            .contains("artifact-abi\tpartial-records-native-0\n")
    );
    let exe = w.build(
        &native,
        "native-llvm",
        "partial.native",
        &["--experimental-llvm"],
    );
    let o = Command::new(exe).output().unwrap();
    assert!(o.status.success(), "{o:?}");
    assert_eq!(o.stdout, b"2\n");
    let lock = w.lock("wasm32-web");
    let old = fs::read(&lock).unwrap();
    let wasm = w.build(&lock, "wasm32-web", "partial.wasm", &[]);
    let node=Command::new("node").current_dir(env!("CARGO_MANIFEST_DIR")).args(["--input-type=module","-e",r#"
import fs from 'node:fs';import{instantiatePackage}from './web/wasm-runtime.mjs';import{createWorkerScheduler}from './web/worker-runtime.mjs';
const bytes=fs.readFileSync(process.argv[1]),manifest=JSON.parse(fs.readFileSync(process.argv[2])),lock=fs.readFileSync(process.argv[3],'utf8');
if(manifest.schema_version!==4||manifest.abi_version!=='partial-records-wasm-0'||manifest.resource_mode!=='buffer-i64-partial-records-v1')throw Error('schema meaning changed');
const text=lock.match(/partial-type-layout\t([0-9a-f]{64})\n/);if(!text||!JSON.stringify(manifest).includes(text[1]))throw Error('lock/layout mismatch');
if(JSON.stringify(Object.keys(manifest.functions).sort())!==JSON.stringify(['answer','main']))throw Error('source privacy');
const module=await WebAssembly.compile(bytes),actual=WebAssembly.Module.exports(module).filter(x=>x.kind==='function').map(x=>x.name).sort(),expected=Object.values(manifest.functions).map(x=>x.export).sort();if(JSON.stringify(actual)!==JSON.stringify(expected))throw Error('physical privacy');
let output='';const r=await instantiatePackage(manifest,bytes,{output:x=>output+=x});if(r.call('answer')!==2n)throw Error('answer');r.call('main');const state=r.snapshot();if(state.resource_handles!==0)throw Error('leaf leak');r.dispose();
const scheduler=createWorkerScheduler({platform:'node'});try{let out='';const done=await scheduler.submit({manifest,bytes,name:'main',output:x=>out+=x}).result;if(done.status!=='success'||out!==output)throw Error('Worker');}finally{await scheduler.dispose();}process.stdout.write(output);
"#]).arg(&wasm).arg(wasm.with_extension("web.json")).arg(&lock).output().unwrap();
    assert!(node.status.success(), "{node:?}");
    assert_eq!(node.stdout, b"2\n");
    assert_eq!(fs::read(lock).unwrap(), old);
    assert_eq!(fs::read(w.0.join("app/src/main.kh")).unwrap(), input);
    assert_eq!(fs::read(w.0.join("app/Khan.toml")).unwrap(), m);
}
#[test]
fn locked_partial_tampering_stale_inputs_profiles_and_targets_install_no_outputs() {
    let w = Workspace::new();
    let lock = w.lock("wasm32-web");
    let original = fs::read_to_string(&lock).unwrap();
    for (i, forged) in [
        original.replace("khan-lock-v5", "khan-lock-v4"),
        original.replace("partial-records-wasm-0", "copy-records-wasm-0"),
        original.replace("partial-records-v1", "owning-records-v1"),
        original.replace("partial-type-layout\t", "partial-type-layout\t0"),
        original.replace("compiler\t", "compiler\t0"),
        original.replace(
            "target\twasm-scalar-resource-0",
            "target\tnative-llvm-experimental-0",
        ),
    ]
    .iter()
    .enumerate()
    {
        let bad = w.0.join(format!("bad-{i}.lock"));
        fs::write(&bad, forged).unwrap();
        let out = w.0.join(format!("bad-{i}.wasm"));
        let o = w.cli(
            "build",
            &[
                "--locked",
                bad.to_str().unwrap(),
                "--target",
                "wasm32-web",
                "-o",
                out.to_str().unwrap(),
            ],
        );
        assert!(!o.status.success());
        assert!(String::from_utf8_lossy(&o.stderr).contains("P205"), "{o:?}");
        assert!(!out.exists());
        assert!(!out.with_extension("web.json").exists());
    }
    let native = w.0.join("wrong.native");
    let o = w.cli(
        "build",
        &[
            "--locked",
            lock.to_str().unwrap(),
            "--target",
            "native-llvm",
            "--experimental-llvm",
            "-o",
            native.to_str().unwrap(),
        ],
    );
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("P205"));
    assert!(!native.exists());
    let out = w.0.join("profile.wasm");
    let o = w.cli(
        "build",
        &[
            "--locked",
            lock.to_str().unwrap(),
            "--target",
            "wasm32-web",
            "--language-profile",
            "legacy",
            "-o",
            out.to_str().unwrap(),
        ],
    );
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("P104"));
    assert!(!out.exists());
    for (i, source) in [
        SOURCE.replace("2 buffer.new", "3 buffer.new"),
        SOURCE.replace("pub fn answer", "fn answer"),
        SOURCE.replace(
            "left Buffer<i64>,right Buffer<i64>",
            "right Buffer<i64>,left Buffer<i64>",
        ),
    ]
    .iter()
    .enumerate()
    {
        w.write("app/src/main.kh", source);
        let out = w.0.join(format!("stale-{i}.wasm"));
        let o = w.cli(
            "build",
            &[
                "--locked",
                lock.to_str().unwrap(),
                "--target",
                "wasm32-web",
                "-o",
                out.to_str().unwrap(),
            ],
        );
        assert!(!o.status.success());
        assert!(String::from_utf8_lossy(&o.stderr).contains("P205"), "{o:?}");
        assert!(!out.exists());
    }
}
#[test]
fn partial_mlir_and_c_abi_and_private_aggregate_exports_remain_explicit_gates() {
    let w = Workspace::new();
    let wasm = w.lock("wasm32-web");
    for (i, export, code) in [
        (0, "owner=leak", "B008"),
        (1, "private_helper=leak", "P203"),
        (2, "missing=leak", "P203"),
    ] {
        let out = w.0.join(format!("export-{i}.wasm"));
        let o = w.cli(
            "build",
            &[
                "--locked",
                wasm.to_str().unwrap(),
                "--target",
                "wasm32-web",
                "--export",
                export,
                "-o",
                out.to_str().unwrap(),
            ],
        );
        assert!(!o.status.success());
        assert!(String::from_utf8_lossy(&o.stderr).contains(code), "{o:?}");
        assert!(!out.exists());
    }
    let mlir = w.lock("native-mlir");
    assert!(
        fs::read_to_string(&mlir)
            .unwrap()
            .contains("unsupported-partial-mlir-0")
    );
    let out = w.0.join("unsupported.mlir");
    let o = w.cli(
        "build",
        &[
            "--locked",
            mlir.to_str().unwrap(),
            "--target",
            "native-mlir",
            "--emit",
            "mlir",
            "-o",
            out.to_str().unwrap(),
        ],
    );
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("B008"), "{o:?}");
    assert!(!out.exists());
    let native = w.lock("native-llvm");
    for kind in ["c-header", "c-llvm"] {
        let out = w.0.join(format!("unsupported-{kind}"));
        let o = w.cli(
            "build",
            &[
                "--locked",
                native.to_str().unwrap(),
                "--target",
                "native-llvm",
                "--emit",
                kind,
                "--export",
                "answer=answer",
                "-o",
                out.to_str().unwrap(),
            ],
        );
        assert!(!o.status.success());
        assert!(String::from_utf8_lossy(&o.stderr).contains("C003"), "{o:?}");
        assert!(!out.exists());
    }
}
#[test]
fn partial_explicit_export_changes_only_artifact_surface_and_keeps_lock_exact() {
    let w = Workspace::new();
    let lock = w.lock("wasm32-web");
    let old = fs::read(&lock).unwrap();
    let wasm = w.build(
        &lock,
        "wasm32-web",
        "renamed.wasm",
        &["--export", "answer=surface"],
    );
    let node=Command::new("node").current_dir(env!("CARGO_MANIFEST_DIR")).args(["--input-type=module","-e",r#"import fs from 'node:fs';import{instantiatePackage}from'./web/wasm-runtime.mjs';const bytes=fs.readFileSync(process.argv[1]),m=JSON.parse(fs.readFileSync(process.argv[2]));if(JSON.stringify(Object.keys(m.functions))!==JSON.stringify(['surface']))throw Error('surface');if(WebAssembly.Module.exports(await WebAssembly.compile(bytes)).filter(x=>x.kind==='function').length!==1)throw Error('physical');const r=await instantiatePackage(m,bytes);if(r.call('surface')!==2n)throw Error('answer');r.dispose();"#]).arg(&wasm).arg(wasm.with_extension("web.json")).output().unwrap();
    assert!(node.status.success(), "{node:?}");
    assert_eq!(fs::read(lock).unwrap(), old);
}
#[test]
fn invalid_partial_source_capture_diagnostics_do_not_create_artifact_authority() {
    let w = Workspace::new();
    w.write(
        "app/src/main.kh",
        &SOURCE.replace("2 buffer.new", "missing buffer.new"),
    );
    let lock = w.lock("wasm32-web");
    let bytes = fs::read_to_string(&lock).unwrap();
    assert!(bytes.starts_with("khan-lock-v4\n"));
    assert!(bytes.contains("copy-records-wasm-0"));
    let o = w.cli(
        "check",
        &[
            "--locked",
            lock.to_str().unwrap(),
            "--target",
            "wasm32-web",
            "--diagnostics",
        ],
    );
    assert!(!o.status.success());
    let r: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(r["semantic_checked"], true);
    let out = w.0.join("invalid.wasm");
    let o = w.cli(
        "build",
        &[
            "--locked",
            lock.to_str().unwrap(),
            "--target",
            "wasm32-web",
            "-o",
            out.to_str().unwrap(),
        ],
    );
    assert!(!o.status.success());
    assert!(!out.exists());
    assert!(!out.with_extension("web.json").exists());
}
