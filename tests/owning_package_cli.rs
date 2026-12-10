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
            "khan-owning-package-cli-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        let w = Self(p);
        w.write(
            "app/Khan.toml",
            &manifest("app", "main", "geo = \"libs/geo\""),
        );
        w.write("libs/geo/Khan.toml", &manifest("geo", "geometry", ""));
        w.write("app/src/main.kh", APP);
        w.write("libs/geo/src/geometry.kh", GEO);
        w
    }
    fn write(&self, p: &str, s: &str) {
        let p = self.0.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, s).unwrap();
    }
    fn cli(&self, action: &str, options: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg(action)
            .arg(self.0.join("app"))
            .arg("--workspace")
            .arg(&self.0)
            .args(options)
            .output()
            .unwrap()
    }
    fn lock(&self, target: &str) -> PathBuf {
        let p = self.0.join(format!("{target}.lock"));
        let out = self.cli("lock", &["--target", target, "-o", p.to_str().unwrap()]);
        assert!(out.status.success(), "{out:?}");
        p
    }
    fn inputs(&self) -> Vec<Vec<u8>> {
        [
            "app/Khan.toml",
            "app/src/main.kh",
            "libs/geo/Khan.toml",
            "libs/geo/src/geometry.kh",
        ]
        .iter()
        .map(|p| fs::read(self.0.join(p)).unwrap())
        .collect()
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn manifest(n: &str, e: &str, d: &str) -> String {
    format!(
        "schema_version = 4\nname = \"{n}\"\nversion = \"0.1.0\"\nentry = \"{e}\"\npublish = false\nlanguage_profile = \"data-types-experiment-0\"\n[sources]\n{e} = \"src/{e}.kh\"\n[dependencies]\n{d}\n"
    )
}
const GEO: &str = "module geometry; pub record Box generic [T] where [T Copy] {b Buffer<i64>,pub value T} pub word make generic [T] where [T Copy] [T -- Box[T]] effects [allocation trap] {1 buffer.new swap record.new Box[T]} pub word value generic [T] where [T Copy] [Box[T] -- T] effects [] {field.get Box[T] value}";
const APP: &str = "module main; use geo.geometry as g; fn helper()->i64 effects []{77} pub fn answer()->i64 effects [allocation trap]{41 generic.call g.make [i64] generic.call g.value [i64]} pub fn owner(take b g.Box[i64])->g.Box[i64] effects []{b} fn main() effects [allocation trap host-io]{answer println}";
#[test]
fn owning_private_package_wasm_lock_is_semantic_and_executes() {
    let w = Workspace::new();
    let before = w.inputs();
    let lock = w.lock("wasm32-web");
    let bytes = fs::read(&lock).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("artifact-abi\towning-records-wasm-0\n"));
    assert!(String::from_utf8_lossy(&bytes).contains("ownership-contract\towning-records-v1\n"));
    let wasm = w.0.join("owned.wasm");
    let build = w.cli(
        "build",
        &[
            "--locked",
            lock.to_str().unwrap(),
            "--target",
            "wasm32-web",
            "-o",
            wasm.to_str().unwrap(),
        ],
    );
    assert!(build.status.success(), "{build:?}");
    let node = Command::new("node").current_dir(env!("CARGO_MANIFEST_DIR")).args(["--input-type=module","-e",r#"import fs from 'node:fs';import{instantiatePackage}from'./web/wasm-runtime.mjs';import{createWorkerScheduler}from'./web/worker-runtime.mjs';const manifest=JSON.parse(fs.readFileSync(process.argv[2])),bytes=fs.readFileSync(process.argv[1]);if(manifest.schema_version!==3||manifest.abi_version!=='owning-records-wasm-0')throw Error('ABI');if(JSON.stringify(Object.keys(manifest.functions).sort())!==JSON.stringify(['answer','main']))throw Error('privacy');const module=await WebAssembly.compile(bytes);const actual=WebAssembly.Module.exports(module).filter(x=>x.kind==='function').map(x=>x.name).sort(),expected=Object.values(manifest.functions).map(x=>x.export).sort();if(JSON.stringify(actual)!==JSON.stringify(expected))throw Error('physical privacy');const original=JSON.stringify(manifest);for(const change of [{schema_version:2},{abi_version:'copy-records-wasm-0'},{resource_mode:'buffer-i64-v0'}]){let called=false,rejected=false;try{const bad=await instantiatePackage({...manifest,...change},bytes,{output:()=>called=true});bad.dispose();}catch{rejected=true;}if(!rejected||called)throw Error('tamper accepted');}if(JSON.stringify(manifest)!==original)throw Error('manifest changed');let out='';const r=await instantiatePackage(manifest,bytes,{output:x=>out+=x});if(r.call('answer')!==41n)throw Error('answer');r.call('main');if(r.snapshot().resource_handles!==0)throw Error('leak');r.dispose();const s=createWorkerScheduler({platform:'node'});try{let worker='';const result=await s.submit({manifest,bytes,name:'main',output:x=>worker+=x}).result;if(result.status!=='success'||worker!==out)throw Error('worker');}finally{await s.dispose();}process.stdout.write(out);"#]).arg(&wasm).arg(wasm.with_extension("web.json")).output().unwrap();
    assert!(node.status.success(), "{node:?}");
    assert_eq!(node.stdout, b"41\n");
    assert_eq!(w.inputs(), before);
    assert_eq!(fs::read(&lock).unwrap(), bytes);
}
#[test]
fn owning_private_package_reference_and_native_preserve_inputs() {
    let w = Workspace::new();
    let before = w.inputs();
    let lock = w.lock("reference");
    let run = w.cli("run", &["--locked", lock.to_str().unwrap()]);
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"41\n");
    let native_lock = w.lock("native-llvm");
    let native = w.0.join("owned.native");
    let build = w.cli(
        "build",
        &[
            "--locked",
            native_lock.to_str().unwrap(),
            "--experimental-llvm",
            "-o",
            native.to_str().unwrap(),
        ],
    );
    assert!(build.status.success(), "{build:?}");
    let run = Command::new(native).output().unwrap();
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"41\n");
    assert_eq!(w.inputs(), before);
}

#[test]
fn forged_owning_contract_and_stale_sources_reject_before_outputs() {
    let w = Workspace::new();
    let lock = w.lock("wasm32-web");
    let original = fs::read_to_string(&lock).unwrap();
    for (i, forged) in [
        original.replace("owning-records-wasm-0", "copy-records-wasm-0"),
        original.replace("owning-records-v1", "owning-records-v0"),
        original.replace("ground-types-v1", "ground-types-v0"),
        original.replace("compiler\t", "compiler\t0"),
    ]
    .iter()
    .enumerate()
    {
        let lock = w.0.join(format!("forged-{i}.lock"));
        fs::write(&lock, forged).unwrap();
        let wasm = w.0.join(format!("forged-{i}.wasm"));
        let out = w.cli(
            "build",
            &[
                "--target",
                "wasm32-web",
                "--locked",
                lock.to_str().unwrap(),
                "-o",
                wasm.to_str().unwrap(),
            ],
        );
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("P205"),
            "{out:?}"
        );
        assert!(!wasm.exists());
        assert!(!wasm.with_extension("web.json").exists());
    }
    w.write(
        "libs/geo/src/geometry.kh",
        &GEO.replace("pub value", "pub value "),
    );
    let wasm = w.0.join("stale.wasm");
    let out = w.cli(
        "build",
        &[
            "--target",
            "wasm32-web",
            "--locked",
            lock.to_str().unwrap(),
            "-o",
            wasm.to_str().unwrap(),
        ],
    );
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("P205"),
        "{out:?}"
    );
    assert!(!wasm.exists());
}
#[test]
fn owned_or_private_exports_and_unsupported_targets_leave_no_artifacts() {
    let w = Workspace::new();
    let lock = w.lock("wasm32-web");
    for (i, export, code) in [
        (0, "owner=leak", "B008"),
        (1, "helper=leak", "P203"),
        (2, "make=leak", "P203"),
    ] {
        let wasm = w.0.join(format!("export-{i}.wasm"));
        let out = w.cli(
            "build",
            &[
                "--target",
                "wasm32-web",
                "--locked",
                lock.to_str().unwrap(),
                "--export",
                export,
                "-o",
                wasm.to_str().unwrap(),
            ],
        );
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(code),
            "{out:?}"
        );
        assert!(!wasm.exists());
        assert!(!wasm.with_extension("web.json").exists());
    }
    let lock = w.lock("native-mlir");
    let path = w.0.join("unsupported.mlir");
    let out = w.cli(
        "build",
        &[
            "--target",
            "native-mlir",
            "--locked",
            lock.to_str().unwrap(),
            "--emit",
            "mlir",
            "-o",
            path.to_str().unwrap(),
        ],
    );
    assert!(!out.status.success(), "{out:?}");
    assert!(!path.exists());
}

#[test]
fn owning_diagnostics_use_the_semantic_lock_before_report_output() {
    let w = Workspace::new();
    let lock = w.lock("wasm32-web");
    let out = w.cli(
        "check",
        &[
            "--target",
            "wasm32-web",
            "--locked",
            lock.to_str().unwrap(),
            "--diagnostics",
        ],
    );
    assert!(out.status.success(), "{out:?}");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["semantic_checked"], true);
    assert!(report["diagnostics"].as_array().unwrap().is_empty());
    let old = w.0.join("old-copy.lock");
    let bytes = fs::read_to_string(lock)
        .unwrap()
        .replace("owning-records-wasm-0", "copy-records-wasm-0");
    fs::write(&old, bytes).unwrap();
    let out = w.cli(
        "check",
        &[
            "--target",
            "wasm32-web",
            "--locked",
            old.to_str().unwrap(),
            "--diagnostics",
        ],
    );
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("P205"),
        "{out:?}"
    );
}
#[test]
fn invalid_copy_and_owning_sources_keep_capture_locks_for_diagnostics() {
    for source in [
        "module main; record Copy {value i64} fn broken()->i99{} fn main(){}",
        "module main; record Owner {b Buffer<i64>} fn broken()->i99{} fn main(){}",
    ] {
        let w = Workspace::new();
        w.write("app/src/main.kh", source);
        let lock = w.lock("wasm32-web");
        assert!(
            fs::read_to_string(&lock)
                .unwrap()
                .contains("artifact-abi\tcopy-records-wasm-0\n")
        );
        let out = w.cli(
            "check",
            &[
                "--target",
                "wasm32-web",
                "--locked",
                lock.to_str().unwrap(),
                "--diagnostics",
            ],
        );
        assert!(!out.status.success());
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["semantic_checked"], true);
        assert!(
            report["sources"]
                .as_array()
                .unwrap()
                .iter()
                .any(|source| !source["diagnostics"].as_array().unwrap().is_empty())
        );
        let wasm = w.0.join("invalid.wasm");
        let out = w.cli(
            "build",
            &[
                "--target",
                "wasm32-web",
                "--locked",
                lock.to_str().unwrap(),
                "-o",
                wasm.to_str().unwrap(),
            ],
        );
        assert!(!out.status.success());
        assert!(!wasm.exists());
    }
}
