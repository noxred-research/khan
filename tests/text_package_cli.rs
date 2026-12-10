#[path = "common/text_consumer_fixture.rs"]
mod text_consumer_fixture;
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
            "khan-text-package-cli-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        let w = Self(p);
        w.write("app/Khan.toml", MANIFEST);
        w.write("app/src/main.kh", SOURCE);
        w.write("app/src/library.kh", LIBRARY);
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
        let r = self.cli("lock", &["--target", target, "-o", p.to_str().unwrap()]);
        assert!(r.status.success(), "{r:?}");
        p
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
const MANIFEST: &str = "schema_version = 5\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"main\"\npublish = false\nlanguage_profile = \"text-bytes-experiment-0\"\n[sources]\nmain = \"src/main.kh\"\nlibrary = \"src/library.kh\"\n";
const SOURCE: &str = "module main; use library as lib; pub fn answer()->i64 effects [allocation trap]{42 generic.call lib.make[i64] lib.size} fn hidden()->i64 effects[]{7} fn main() effects[allocation trap host-io]{answer println \"\\u{FEFF}İ😀\\0\" text.print}";
const LIBRARY: &str = "module library; pub record R generic[T] where[T Copy]{text Text,value T} record Unused {text Text,bytes Bytes} pub word make generic[T] where[T Copy][T -- R[T]] effects[allocation trap]{\"İ😀\" swap record.new R[T]} pub fn size(take r R[i64])->i64 effects[trap]{r field.take R[i64] text text.len} fn private()->i64 effects[]{99}";
const EXPECTED: &[u8] = b"6\n\xef\xbb\xbf\xc4\xb0\xf0\x9f\x98\x80\0";
#[test]
fn actual_locked_multimodule_generic_package_reference_native_and_schema_five_producer() {
    let w = Workspace::new();
    let reference = w.lock("reference");
    let r = w.cli("run", &["--locked", reference.to_str().unwrap()]);
    assert!(r.status.success(), "{r:?}");
    assert_eq!(r.stdout, EXPECTED);
    let native = w.lock("native-llvm");
    let exe = w.0.join("app.native");
    let r = w.cli(
        "build",
        &[
            "--locked",
            native.to_str().unwrap(),
            "--target",
            "native-llvm",
            "--experimental-llvm",
            "-o",
            exe.to_str().unwrap(),
        ],
    );
    assert!(r.status.success(), "{r:?}");
    let r = Command::new(&exe).output().unwrap();
    assert!(r.status.success(), "{r:?}");
    assert_eq!(r.stdout, EXPECTED);
    let lock = w.lock("wasm32-web");
    let wasm = w.0.join("app.wasm");
    let r = w.cli(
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
    assert!(r.status.success(), "{r:?}");
    let side: serde_json::Value =
        serde_json::from_slice(&fs::read(wasm.with_extension("web.json")).unwrap()).unwrap();
    assert_eq!(side["schema_version"], 5);
    assert_eq!(side["abi_version"], "text-bytes-wasm-0");
    let original = fs::read_to_string(&lock).unwrap();
    assert!(original.starts_with("khan-lock-v6\n"));
    assert!(original.contains(&format!(
            "storage-type-layout\t{}\n",
            side["ownership_contract"]["layout_sha256"]
                .as_str()
                .unwrap()
        )));
    assert_eq!(
        side["functions"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["answer", "main"]
    );
    let consumer = text_consumer_fixture::consumer_web();
    let node=Command::new("node").args(["--input-type=module","-e",r#"import fs from'node:fs';import{pathToFileURL}from'node:url';const{instantiatePackage}=await import(pathToFileURL(process.argv[4]+'/wasm-runtime.mjs'));const{createWorkerScheduler}=await import(pathToFileURL(process.argv[4]+'/worker-runtime.mjs'));const bytes=fs.readFileSync(process.argv[1]),manifest=JSON.parse(fs.readFileSync(process.argv[2]));const module=new WebAssembly.Module(bytes);const actual=WebAssembly.Module.exports(module).filter(e=>e.kind==='function').map(e=>e.name).sort(),expected=Object.values(manifest.functions).map(e=>e.export).sort();if(JSON.stringify(actual)!==JSON.stringify(expected))throw Error('physical exports');let output='';const r=await instantiatePackage(manifest,bytes,{output:s=>output+=s});if(r.call('answer')!==6n)throw Error('answer');r.call('main');let snapshot=r.snapshot();if(snapshot.resource_bytes||snapshot.resource_handles||snapshot.resource_roots)throw Error('resources');r.dispose();let worker='';const scheduler=createWorkerScheduler({platform:'node'});try{const done=await scheduler.submit({manifest,bytes,name:'main',output:s=>worker+=s}).result;if(done.status!=='success'||worker!==output)throw Error('Worker '+JSON.stringify(done));}finally{await scheduler.dispose();}process.stdout.write(output);"#]).arg(&wasm).arg(wasm.with_extension("web.json")).arg(&lock).arg(&consumer).output().unwrap();
    assert!(node.status.success(), "{node:?}");
    assert_eq!(node.stdout, EXPECTED);
    assert_eq!(fs::read_to_string(lock).unwrap(), original);
}

#[test]
fn returned_field_package_lock_build_and_production_consumer_keep_prepared_authority() {
    let w = Workspace::new();
    w.write(
        "app/Khan.toml",
        &MANIFEST
            .replace("schema_version = 5", "schema_version = 6")
            .replace("text-bytes-experiment-0", "returned-loans-experiment-0"),
    );
    w.write("app/src/library.kh", "module library;");
    w.write(
        "app/src/main.kh",
        "module main; record Box {payload Buffer<i64>} fn loan(in p Box)->in p.payload Buffer<i64> effects [] {p field.borrow Box payload in} pub fn answer()->i64 effects [allocation trap] {1 buffer.new record.new Box let p p field.with Box payload inout {0 31 buffer.set} p loan let v v 0 buffer.get let result v drop p drop result} fn main() effects [allocation trap host-io] {answer println}",
    );
    let lock = w.lock("wasm32-web");
    let original = fs::read_to_string(&lock).unwrap();
    let wasm = w.0.join("returned.wasm");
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
    let side: serde_json::Value =
        serde_json::from_slice(&fs::read(wasm.with_extension("web.json")).unwrap()).unwrap();
    assert_eq!(side["abi_version"], "returned-loans-wasm-v2");
    assert_eq!(side["returned_contract"]["version"], 2);
    assert_eq!(
        side["functions"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["answer", "main"]
    );
    for (key, value) in [
        (
            "storage-type-layout",
            &side["ownership_contract"]["layout_sha256"],
        ),
        (
            "returned-relationships-sha256",
            &side["returned_contract"]["relationships_sha256"],
        ),
    ] {
        assert!(original.contains(&format!("{key}\t{}\n", value.as_str().unwrap())));
    }
    let consumer = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web/returned-consumer.mjs");
    let node = Command::new("node")
        .arg(consumer)
        .arg(wasm.with_extension("web.json"))
        .arg(&wasm)
        .arg("main")
        .output()
        .unwrap();
    assert!(node.status.success(), "{node:?}");
    assert_eq!(node.stdout, b"31\n");
    for key in [
        "storage-type-layout",
        "storage-kir-sha256",
        "returned-relationships-sha256",
    ] {
        let prefix = format!("{key}\t");
        let line = original
            .lines()
            .find(|line| line.starts_with(&prefix))
            .unwrap();
        let digest = line.strip_prefix(&prefix).unwrap();
        let replacement = format!(
            "{prefix}{}{}",
            if digest.starts_with('0') { '1' } else { '0' },
            &digest[1..]
        );
        let forged = w.0.join(format!("{key}.lock"));
        fs::write(&forged, original.replacen(line, &replacement, 1)).unwrap();
        let out = w.0.join(format!("{key}.wasm"));
        let rejected = w.cli(
            "build",
            &[
                "--locked",
                forged.to_str().unwrap(),
                "--target",
                "wasm32-web",
                "-o",
                out.to_str().unwrap(),
            ],
        );
        assert!(!rejected.status.success(), "{rejected:?}");
        assert!(
            String::from_utf8_lossy(&rejected.stderr).contains("P205"),
            "{rejected:?}"
        );
        assert!(!out.exists());
        assert!(!out.with_extension("web.json").exists());
    }
    assert_eq!(fs::read_to_string(lock).unwrap(), original);
}
#[test]
fn drift_and_private_exports_install_neither_artifact_nor_sidecar() {
    let w = Workspace::new();
    let lock = w.lock("wasm32-web");
    let original = fs::read_to_string(&lock).unwrap();
    for (i, forged) in [
        original.replace("khan-lock-v6", "khan-lock-v5"),
        original.replace("text-bytes-records-v2", "partial-records-v1"),
        original.replace("text-bytes-wasm-0", "partial-records-wasm-0"),
        original.replace("8388608", "8388609"),
    ]
    .iter()
    .enumerate()
    {
        w.write(&format!("bad{i}.lock"), forged);
        let out = w.0.join(format!("bad{i}.wasm"));
        let r = w.cli(
            "build",
            &[
                "--locked",
                w.0.join(format!("bad{i}.lock")).to_str().unwrap(),
                "--target",
                "wasm32-web",
                "-o",
                out.to_str().unwrap(),
            ],
        );
        assert!(!r.status.success(), "{r:?}");
        assert!(String::from_utf8_lossy(&r.stderr).contains("P205"), "{r:?}");
        assert!(!out.exists());
        assert!(!out.with_extension("web.json").exists());
    }
    for export in ["hidden=exposed", "lib.private=exposed"] {
        let out = w.0.join("private.wasm");
        let r = w.cli(
            "build",
            &[
                "--locked",
                lock.to_str().unwrap(),
                "--target",
                "wasm32-web",
                "--export",
                export,
                "-o",
                out.to_str().unwrap(),
            ],
        );
        assert!(!r.status.success());
        assert!(String::from_utf8_lossy(&r.stderr).contains("P203"), "{r:?}");
        assert!(!out.exists());
        assert!(!out.with_extension("web.json").exists());
    }
    let out = w.0.join("profile.wasm");
    let r = w.cli(
        "build",
        &[
            "--locked",
            lock.to_str().unwrap(),
            "--target",
            "wasm32-web",
            "--language-profile",
            "data-types-experiment-0",
            "-o",
            out.to_str().unwrap(),
        ],
    );
    assert!(!r.status.success());
    assert!(String::from_utf8_lossy(&r.stderr).contains("P104"));
    assert!(!out.exists());
    w.write("app/src/library.kh", &LIBRARY.replace("İ😀", "İ😁"));
    let out = w.0.join("stale.wasm");
    let r = w.cli(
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
    assert!(!r.status.success());
    assert!(String::from_utf8_lossy(&r.stderr).contains("P205"), "{r:?}");
    assert!(!out.exists());
    assert!(!out.with_extension("web.json").exists());
}
#[test]
fn capture_only_invalid_source_diagnostics_never_grant_execution() {
    let w = Workspace::new();
    w.write(
        "app/src/main.kh",
        "module main; fn main() effects[allocation trap]{\"\\u{D800}\" drop}",
    );
    let lock = w.lock("reference");
    let text = fs::read_to_string(&lock).unwrap();
    assert!(text.contains("storage-contract\tcapture-only\n"));
    assert!(!text.contains("artifact-abi\t"));
    let r = w.cli(
        "check",
        &["--diagnostics", "--locked", lock.to_str().unwrap()],
    );
    assert!(!r.status.success());
    let report: serde_json::Value = serde_json::from_slice(&r.stdout).unwrap();
    assert_eq!(report["kind"], "khan-package-diagnostic-report");
    assert!(String::from_utf8_lossy(&r.stdout).contains("TX002"));
    let r = w.cli("run", &["--locked", lock.to_str().unwrap()]);
    assert!(!r.status.success());
    assert!(r.stdout.is_empty());
    let r = w.cli("const", &["--locked", lock.to_str().unwrap()]);
    assert!(!r.status.success());
    assert!(r.stdout.is_empty());
}
#[test]
fn consuming_decode_failure_preserves_prior_nul_output_and_cleans_package_runtime() {
    let w = Workspace::new();
    w.write("app/src/main.kh","module main; fn main() effects[allocation trap host-io]{\"before\\0\" text.print b\"OK\\xff\" bytes.decode drop}");
    let lock = w.lock("reference");
    let r = w.cli("run", &["--locked", lock.to_str().unwrap()]);
    assert!(!r.status.success());
    assert_eq!(r.stdout, b"before\0");
    assert!(String::from_utf8_lossy(&r.stderr).contains("TX102"));
    assert!(String::from_utf8_lossy(&r.stderr).contains("invalid UTF-8 at byte 2"));
    let lock = w.lock("native-llvm");
    let exe = w.0.join("bad.native");
    let r = w.cli(
        "build",
        &[
            "--locked",
            lock.to_str().unwrap(),
            "--target",
            "native-llvm",
            "--experimental-llvm",
            "-o",
            exe.to_str().unwrap(),
        ],
    );
    assert!(r.status.success(), "{r:?}");
    let r = Command::new(exe).output().unwrap();
    assert!(!r.status.success());
    assert_eq!(r.stdout, b"before\0");
    assert!(String::from_utf8_lossy(&r.stderr).contains("TX102: invalid UTF-8 at byte 2"));
    let lock = w.lock("wasm32-web");
    let wasm = w.0.join("bad.wasm");
    let r = w.cli(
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
    assert!(r.status.success(), "{r:?}");
    let consumer = text_consumer_fixture::consumer_web();
    let node=Command::new("node").args(["--input-type=module","-e",r#"import fs from'node:fs';import{pathToFileURL}from'node:url';const{instantiatePackage}=await import(pathToFileURL(process.argv[3]+'/wasm-runtime.mjs'));const{createWorkerScheduler}=await import(pathToFileURL(process.argv[3]+'/worker-runtime.mjs'));const bytes=fs.readFileSync(process.argv[1]),manifest=JSON.parse(fs.readFileSync(process.argv[2]));let out='';const r=await instantiatePackage(manifest,bytes,{output:s=>out+=s});try{r.call('main');throw Error('accepted invalidUTF8');}catch(e){if(e.code!=='TX102'||!e.message.includes('byte 2'))throw e;}const state=r.snapshot();if(state.state!=='poisoned'||state.resource_bytes||state.resource_handles||state.resource_roots)throw Error('cleanup');r.dispose();const scheduler=createWorkerScheduler({platform:'node'});try{let worker='';const done=await scheduler.submit({manifest,bytes,name:'main',output:s=>worker+=s}).result;if(done.status!=='failed'||done.error.code!=='TX102'||!done.error.message.includes('byte 2')||worker!==out)throw Error(JSON.stringify(done));}finally{await scheduler.dispose();}process.stdout.write(out);"#]).arg(&wasm).arg(wasm.with_extension("web.json")).arg(consumer).output().unwrap();
    assert!(node.status.success(), "{node:?}");
    assert_eq!(node.stdout, b"before\0");
}

#[test]
fn text_readonly_backend_inspection_does_not_cross_locked_target_authority() {
    let w = Workspace::new();
    let lock = w.lock("reference");
    let result = w.cli("inspect", &["--locked", lock.to_str().unwrap(), "--llvm"]);
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("P104"));
    let lock = w.lock("wasm32-web");
    let result = w.cli(
        "inspect",
        &[
            "--locked",
            lock.to_str().unwrap(),
            "--target",
            "wasm32-web",
            "--llvm",
        ],
    );
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("P104"));
}

#[test]
fn requested_steps_cannot_expand_pinned_text_reference_ceiling() {
    let w = Workspace::new();
    w.write("app/src/main.kh","module main; fn main() effects [trap nontermination-possible host-io] {0 while {dup 200000 <} {1 +} println}");
    let lock = w.lock("reference");
    let old = fs::read(&lock).unwrap();
    let result = w.cli("run", &["--locked", lock.to_str().unwrap()]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("R100"));
    assert!(result.stdout.is_empty());
    let result = w.cli(
        "run",
        &["--locked", lock.to_str().unwrap(), "--steps", "2000000"],
    );
    assert!(!result.status.success(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stderr).contains("P104"));
    assert!(result.stdout.is_empty());
    assert_eq!(fs::read(&lock).unwrap(), old);
    let w = Workspace::new();
    w.write(
        "app/src/main.kh",
        "module main; fn main() effects[host-io trap]{42 println}",
    );
    let lock = w.lock("reference");
    let result = w.cli(
        "run",
        &["--locked", lock.to_str().unwrap(), "--steps", "100"],
    );
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"42\n");
}
#[test]
fn old_data_runtime_step_override_retains_its_existing_behavior() {
    let w = Workspace::new();
    w.write(
        "app/Khan.toml",
        &MANIFEST
            .replace("schema_version = 5", "schema_version = 4")
            .replace("text-bytes-experiment-0", "data-types-experiment-0"),
    );
    w.write("app/src/library.kh", "module library;");
    w.write("app/src/main.kh","module main; fn main() effects[trap nontermination-possible host-io]{0 while{dup 200000 <}{1 +} println}");
    let lock = w.lock("reference");
    let result = w.cli(
        "run",
        &["--locked", lock.to_str().unwrap(), "--steps", "2000000"],
    );
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"200000\n");
}
