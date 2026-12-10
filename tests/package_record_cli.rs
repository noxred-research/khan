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
            "khan-package-record-cli-{}-{}",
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
const GEO: &str = "module geometry; pub record Point { pub x i64, y i64 } pub fn point()->Point effects []{2 3 record.new Point} pub fn sum(p Point)->i64 effects []{p field.get Point x p field.get Point y +} pub word identity generic [T] where [T Copy] [T -- T] effects [] {}";
const APP: &str = "module main; use geo.geometry as g; fn private_helper()->i64 effects []{77} pub fn answer()->i64 effects []{g.point generic.call g.identity [g.Point] g.sum} pub fn aggregate()->g.Point effects []{g.point} pub fn resource(take b Buffer<i64>)->Buffer<i64> effects []{b} pub fn pair()->(i64,i64) effects []{1 2} fn main() effects [trap host-io]{g.point field.get g.Point x println answer println}";
#[test]
fn actual_locked_data_cli_reference_profile_assertion_and_inspection() {
    let w = Workspace::new();
    let before = w.inputs();
    let lock = w.lock("reference");
    let lock_bytes = fs::read(&lock).unwrap();
    for action in ["check", "run"] {
        let out = w.cli(
            action,
            &[
                "--locked",
                lock.to_str().unwrap(),
                "--language-profile",
                "data-types-experiment-0",
            ],
        );
        assert!(out.status.success(), "{out:?}");
        if action == "run" {
            assert_eq!(out.stdout, b"2\n5\n");
        }
    }
    let out = w.cli(
        "run",
        &[
            "--locked",
            lock.to_str().unwrap(),
            "--language-profile",
            "legacy",
        ],
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("P104"));
    let constant = w.cli(
        "const",
        &["--locked", lock.to_str().unwrap(), "--function", "answer"],
    );
    assert!(constant.status.success(), "{constant:?}");
    assert_eq!(constant.stdout, b"5\n");
    let inspect = w.cli("inspect", &["--locked", lock.to_str().unwrap(), "--kir"]);
    assert!(inspect.status.success(), "{inspect:?}");
    assert!(String::from_utf8_lossy(&inspect.stdout).contains("Record"));
    assert_eq!(w.inputs(), before);
    assert_eq!(fs::read(lock).unwrap(), lock_bytes);
}
#[test]
fn actual_locked_data_native_executes_internal_records_without_c_adapter() {
    let w = Workspace::new();
    let before = w.inputs();
    let lock = w.lock("native-llvm");
    let bytes = fs::read(&lock).unwrap();
    let output = w.0.join("program.native");
    let build = w.cli(
        "build",
        &[
            "--locked",
            lock.to_str().unwrap(),
            "--experimental-llvm",
            "-o",
            output.to_str().unwrap(),
        ],
    );
    assert!(build.status.success(), "{build:?}");
    let run = Command::new(&output).output().unwrap();
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"2\n5\n");
    assert_eq!(w.inputs(), before);
    assert_eq!(fs::read(lock).unwrap(), bytes);
}
#[test]
fn actual_locked_data_wasm_production_loader_and_worker_hide_helpers() {
    let w = Workspace::new();
    let before = w.inputs();
    let lock = w.lock("wasm32-web");
    let lock_bytes = fs::read(&lock).unwrap();
    let wasm = w.0.join("program.wasm");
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
    let node=Command::new("node").current_dir(env!("CARGO_MANIFEST_DIR")).args(["--input-type=module","-e",r#"import fs from 'node:fs';import{Worker}from'node:worker_threads';import{instantiatePackage}from'./web/wasm-runtime.mjs';const bytes=fs.readFileSync(process.argv[1]),manifest=JSON.parse(fs.readFileSync(process.argv[2]));if(manifest.schema_version!==2||manifest.abi_version!=='copy-records-wasm-0'||manifest.language_profile!=='data-types-experiment-0')throw Error('wrong profile');if(JSON.stringify(Object.keys(manifest.functions).sort())!==JSON.stringify(['answer','main']))throw Error('wrong public functions');const module=await WebAssembly.compile(bytes);const actual=WebAssembly.Module.exports(module).filter(x=>x.kind==='function').map(x=>x.name).sort(),expected=Object.values(manifest.functions).map(x=>x.export).sort();if(JSON.stringify(actual)!==JSON.stringify(expected))throw Error('physical helpers exposed');let out='';const runtime=await instantiatePackage(manifest,bytes,{output:x=>out+=x});if(runtime.call('answer')!==5n)throw Error('answer');runtime.call('main');runtime.dispose();if(out!=='2\n5\n')throw Error(out);let workerOut='';const result=await new Promise((resolve,reject)=>{const worker=new Worker(new URL('./web/scalar-worker.mjs',import.meta.url),{execArgv:[]});worker.on('error',reject);worker.on('message',m=>{if(m.type==='output')workerOut+=m.text;if(m.type==='result'){worker.terminate();resolve(m);}});worker.postMessage({type:'execute',manifest,bytes,name:'main',args:[],outputEnabled:true,maxOutputBytes:1024});});if(result.status!=='success'||workerOut!==out)throw Error('Worker failed '+JSON.stringify(result));process.stdout.write(out);"#]).arg(&wasm).arg(wasm.with_extension("web.json")).output().unwrap();
    assert!(node.status.success(), "{node:?}");
    assert_eq!(node.stdout, b"2\n5\n");
    assert_eq!(w.inputs(), before);
    assert_eq!(fs::read(lock).unwrap(), lock_bytes);
}
#[test]
fn explicit_aggregate_or_private_wasm_export_fails_without_artifacts() {
    let w = Workspace::new();
    let lock = w.lock("wasm32-web");
    let before = w.inputs();
    for (i, export, code) in [
        (0, "aggregate=aggregate", "B008"),
        (1, "resource=resource", "B008"),
        (2, "pair=pair", "B008"),
        (3, "private_helper=private", "P203"),
        (4, "point=point", "P203"),
        (5, "missing=missing", "P203"),
    ] {
        let wasm = w.0.join(format!("rejected-{i}.wasm"));
        let out = w.cli(
            "build",
            &[
                "--locked",
                lock.to_str().unwrap(),
                "--target",
                "wasm32-web",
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
    assert_eq!(w.inputs(), before);
}
#[test]
fn explicit_data_scalar_wasm_alias_selects_only_root_public_function() {
    let w = Workspace::new();
    let lock = w.lock("wasm32-web");
    let wasm = w.0.join("selected.wasm");
    let build = w.cli(
        "build",
        &[
            "--locked",
            lock.to_str().unwrap(),
            "--target",
            "wasm32-web",
            "--export",
            "answer=surface",
            "-o",
            wasm.to_str().unwrap(),
        ],
    );
    assert!(build.status.success(), "{build:?}");
    let m: serde_json::Value =
        serde_json::from_slice(&fs::read(wasm.with_extension("web.json")).unwrap()).unwrap();
    assert_eq!(m["functions"].as_object().unwrap().len(), 1);
    assert!(m["functions"]["surface"].is_object());
    let n=Command::new("node").current_dir(env!("CARGO_MANIFEST_DIR")).args(["--input-type=module","-e","import fs from 'node:fs';import{instantiatePackage}from'./web/wasm-runtime.mjs';const bytes=fs.readFileSync(process.argv[1]),m=JSON.parse(fs.readFileSync(process.argv[2]));const mod=await WebAssembly.compile(bytes);const funcs=WebAssembly.Module.exports(mod).filter(x=>x.kind==='function');if(funcs.length!==1||funcs[0].name!==m.functions.surface.export)throw Error('extra export');const r=await instantiatePackage(m,bytes);if(r.call('surface')!==5n)throw Error('result');r.dispose();"]).arg(&wasm).arg(wasm.with_extension("web.json")).output().unwrap();
    assert!(n.status.success(), "{n:?}");
}
#[test]
fn unsupported_data_foreign_and_mlir_paths_preserve_existing_outputs_and_inputs() {
    let w = Workspace::new();
    let llvm = w.lock("native-llvm");
    let mlir = w.lock("native-mlir");
    let before = w.inputs();
    for (i, kind, lock, code) in [(0, "c-header", &llvm, "C001"), (2, "mlir", &mlir, "B008")] {
        let output = w.0.join(format!("unsupported-{i}.txt"));
        let out = w.cli(
            "build",
            &[
                "--locked",
                lock.to_str().unwrap(),
                "--target",
                if kind == "mlir" {
                    "native-mlir"
                } else {
                    "native-llvm"
                },
                "--emit",
                kind,
                "-o",
                output.to_str().unwrap(),
            ],
        );
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(code),
            "{out:?}"
        );
        assert!(!output.exists());
    }
    // The package declares only a Copy record and calls no C function. Copy
    // records are admitted by the C boundary (tests/c_abi_aggregates.rs), so the
    // import header is now generated: it declares nothing, because no import is
    // called, and defines no record, because no import mentions one. Programs
    // with owning records are still refused (tests/record_backend_gates.rs).
    let header = w.0.join("imports.h");
    let out = w.cli(
        "build",
        &[
            "--locked",
            llvm.to_str().unwrap(),
            "--target",
            "native-llvm",
            "--emit",
            "c-imports",
            "-o",
            header.to_str().unwrap(),
        ],
    );
    assert!(out.status.success(), "{out:?}");
    let text = fs::read_to_string(&header).unwrap();
    assert!(text.contains("Unsafe imports: the linked implementation must obey these prototypes."));
    assert!(!text.contains("khan_c_"), "{text}");
    assert!(!text.contains("KHAN_C_IMPORT_"), "{text}");
    let existing = w.0.join("existing.native");
    fs::write(&existing, b"preserved").unwrap();
    let out = w.cli(
        "build",
        &[
            "--locked",
            llvm.to_str().unwrap(),
            "--experimental-llvm",
            "-o",
            existing.to_str().unwrap(),
        ],
    );
    assert!(!out.status.success());
    assert_eq!(fs::read(existing).unwrap(), b"preserved");
    assert_eq!(w.inputs(), before);
}

#[test]
fn data_wasm_duplicate_export_mappings_and_sidecar_collision_preserve_inputs() {
    let w = Workspace::new();
    let lock = w.lock("wasm32-web");
    let before = w.inputs();
    for (index, options) in [
        (
            0,
            vec!["--export", "answer=first", "--export", "answer=second"],
        ),
        (1, vec!["--export", "answer=same", "--export", "main=same"]),
        (2, vec!["--export", "answer=bad-name"]),
    ] {
        let wasm = w.0.join(format!("duplicate-{index}.wasm"));
        let mut args = vec![
            "--locked",
            lock.to_str().unwrap(),
            "--target",
            "wasm32-web",
            "-o",
            wasm.to_str().unwrap(),
        ];
        args.extend(options);
        let out = w.cli("build", &args);
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("B008"),
            "{out:?}"
        );
        assert!(!wasm.exists());
        assert!(!wasm.with_extension("web.json").exists());
    }
    let wasm = w.0.join("sidecar.wasm");
    let sidecar = wasm.with_extension("web.json");
    fs::write(&sidecar, b"preserved-sidecar").unwrap();
    let result = w.cli(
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
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("P205"),
        "{result:?}"
    );
    assert!(!wasm.exists());
    assert_eq!(fs::read(sidecar).unwrap(), b"preserved-sidecar");
    assert_eq!(w.inputs(), before);
}
