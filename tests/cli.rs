#[cfg(unix)]
#[path = "common/exec_fixture.rs"]
mod exec_fixture;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
#[cfg(unix)]
use std::time::{Duration, Instant};
fn fixture(source: &str) -> PathBuf {
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/cli-tests");
    fs::create_dir_all(&parent).unwrap();
    // PIDs repeat after restarts; reserve rather than reuse an earlier test's
    // package locks or output paths. Existing fixtures stay untouched.
    let dir = (0..10_000)
        .find_map(|suffix| {
            let path = parent.join(format!("{}-{suffix}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => Some(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(error) => panic!("reserve CLI test directory: {error}"),
            }
        })
        .expect("CLI fixture directory reservation exhausted");
    let path = dir.join(format!(
        "{}.kh",
        std::thread::current().name().unwrap().replace(':', "-")
    ));
    fs::write(&path, source).unwrap();
    path
}

#[cfg(unix)]
#[test]
fn cli_rejects_fifo_inputs_without_opening_a_blocking_stream() {
    let source = fixture("fn main() {}");
    let fifo = source.with_extension("fifo.c");
    if fifo.exists() {
        fs::remove_file(&fifo).unwrap();
    }
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    for action in ["check", "c-link"] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_khan"));
        if action == "check" {
            command.arg("check").arg(&fifo);
        } else {
            command
                .arg("build")
                .arg(&source)
                .args(["--experimental-llvm", "--link-c"])
                .arg(&fifo)
                .arg("-o")
                .arg(source.with_extension("native"));
        }
        let mut child = command
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                let _ = child.wait();
                fs::remove_file(&fifo).unwrap();
                panic!("CLI blocked opening a FIFO for {action}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("regular file"),
            "{output:?}"
        );
    }
    fs::remove_file(fifo).unwrap();
}

#[cfg(unix)]
#[test]
fn c_source_replaced_by_fifo_after_linking_is_rejected_without_installing_output() {
    let source =
        fixture("extern c fn foreign_value()->i64; fn main(){unsafe.call foreign_value println}");
    let foreign = source.with_extension("c");
    if foreign.exists() {
        fs::remove_file(&foreign).unwrap();
    }
    fs::write(
        &foreign,
        "#include <stdint.h>\nint64_t foreign_value(void){return 7;}\n",
    )
    .unwrap();
    let output = source.with_extension("native");
    fs::write(&output, b"keep-existing-output").unwrap();
    let marker = source.with_extension("linked");
    if marker.exists() {
        fs::remove_file(&marker).unwrap();
    }
    let wrappers = source.with_extension("tools");
    fs::create_dir_all(&wrappers).unwrap();
    let original_path = std::env::var_os("PATH").unwrap();
    let real_clang = std::env::split_paths(&original_path)
        .map(|p| p.join("clang"))
        .find(|p| p.is_file())
        .unwrap()
        .canonicalize()
        .unwrap();
    let wrapper = wrappers.join("clang");
    exec_fixture::install_executable(
        &wrapper,
        br#"#!/usr/bin/env python3
import os, subprocess, sys
result = subprocess.run([os.environ['KHAN_TEST_REAL_CLANG'], *sys.argv[1:]])
if result.returncode == 0 and '-c' not in sys.argv[1:]:
    original = os.environ['KHAN_TEST_C_SOURCE']
    os.unlink(original)
    os.mkfifo(original)
    with open(os.environ['KHAN_TEST_LINK_MARKER'], 'w') as marker:
        marker.write('actual link completed; source replaced')
sys.exit(result.returncode)
"#,
        0o700,
    );
    let paths = std::iter::once(wrappers)
        .chain(std::env::split_paths(&original_path))
        .collect::<Vec<_>>();
    let mut child = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args(["--experimental-llvm", "--link-c"])
        .arg(&foreign)
        .arg("-o")
        .arg(&output)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("KHAN_TEST_REAL_CLANG", real_clang)
        .env("KHAN_TEST_C_SOURCE", &foreign)
        .env("KHAN_TEST_LINK_MARKER", &marker)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let compile_deadline = Instant::now() + Duration::from_secs(30);
    let mut reread_deadline = None;
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if marker.exists() && reread_deadline.is_none() {
            reread_deadline = Some(Instant::now() + Duration::from_secs(2));
        }
        if Instant::now() >= reread_deadline.unwrap_or(compile_deadline) {
            child.kill().unwrap();
            let _ = child.wait();
            fs::remove_file(&foreign).unwrap();
            panic!(
                "CLI blocked after linked C source was replaced by FIFO; link marker={}",
                marker.exists()
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let result = child.wait_with_output().unwrap();
    fs::remove_file(&foreign).unwrap();
    assert!(
        marker.exists(),
        "actual C/native link did not finish: {result:?}"
    );
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("regular file"),
        "{result:?}"
    );
    assert_eq!(fs::read(&output).unwrap(), b"keep-existing-output");
}
#[test]
fn cli_checks_and_runs_real_source() {
    let path = fixture("fn square(x i64) -> i64 { x x * } fn main() { 12 square println }");
    let check = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("check")
        .arg(&path)
        .output()
        .unwrap();
    assert!(check.status.success());
    let run = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("run")
        .arg(&path)
        .output()
        .unwrap();
    assert!(run.status.success());
    assert_eq!(run.stdout, b"144\n");
}

#[test]
fn cli_constant_evaluation_rejects_effects_and_executes_pure_calls() {
    let path = fixture("fn entry(x i64) -> i64 { x x * } fn main() { 7 println }");
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("const")
        .arg(&path)
        .args(["--function", "entry", "--arg", "12"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"144\n");
    let effect = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("const")
        .arg(&path)
        .output()
        .unwrap();
    assert!(!effect.status.success());
    assert!(effect.stdout.is_empty());
    assert!(String::from_utf8_lossy(&effect.stderr).contains("CE003"));
}

#[test]
fn cli_gpu_emission_is_explicit_with_private_debug_opt_in() {
    let path = fixture(
        "kernel copy(in x Buffer<f32>, inout y Buffer<f32>) { y gpu.index x gpu.index gpu.load gpu.store }",
    );
    let output = path.with_extension("wgsl");
    let debug = path.with_extension("private-map.json");
    if debug.exists() {
        fs::remove_file(&debug).unwrap();
    }
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&path)
        .args(["--target", "webgpu-wgsl", "-o"])
        .arg(&output)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(fs::read_to_string(&output).unwrap().contains("@compute"));
    assert!(
        fs::read_to_string(output.with_extension("reflect.json"))
            .unwrap()
            .contains("elementwise-wgsl-0")
    );
    assert!(!debug.exists());
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&path)
        .args(["--target", "webgpu-wgsl", "--debug-source-map"])
        .arg(&debug)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(fs::read_to_string(debug).unwrap().contains("buildId"));
}

#[test]
fn gpu_package_receipt_pins_final_shader_and_reflection_bytes() {
    let path = fixture(
        "kernel copy(in x Buffer<f32>,inout y Buffer<f32>){y gpu.index x gpu.index gpu.load gpu.store}",
    );
    let out = path.with_extension("wgsl");
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&path)
        .args(["--target", "webgpu-wgsl", "-o"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let receipt = out.with_extension("gpu.json");
    assert!(receipt.is_file());
    let check = Command::new("node")
        .args([
            "--input-type=module",
            "-e",
            r#"
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {dirname,join,basename} from 'node:path';
const p=JSON.parse(await readFile(process.argv[1],'utf8'));
assert.equal(p.kind,'khan-gpu-package');assert.equal(p.schema_version,1);
assert.equal(p.experimental,true);assert.equal(p.abi_version,'elementwise-wgsl-0');
for (const key of ['wgsl','reflection']) {
 assert.equal(p[key].path,basename(p[key].path));
 const bytes=await readFile(join(dirname(process.argv[1]),p[key].path));
 assert.equal(createHash('sha256').update(bytes).digest('hex'),p[key].sha256);
}

"#,
        ])
        .arg(&receipt)
        .output()
        .unwrap();
    assert!(check.status.success(), "{check:?}");
}

#[test]
fn cli_native_links_type_checked_c_imports_and_rejects_other_profiles() {
    let source = "extern c fn foreign_add(a i64,b i64)->i64; fn entry(x i64)->i64{x 2 unsafe.call foreign_add} fn main(){40 entry println}";
    let path = fixture(source);
    let foreign = path.with_extension("c");
    fs::write(
        &foreign,
        "#include <stdint.h>\nint64_t foreign_add(int64_t a,int64_t b){return a+b;}\n",
    )
    .unwrap();
    let executable = path.with_extension("native");
    let build = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&path)
        .args(["--experimental-llvm", "--link-c"])
        .arg(&foreign)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let output = Command::new(&executable).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"42\n");
    let header = path.with_extension("imports.h");
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&path)
        .args(["--emit", "c-imports", "-o"])
        .arg(&header)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(
        fs::read_to_string(&header)
            .unwrap()
            .contains("int64_t foreign_add(int64_t k_arg0, int64_t k_arg1)")
    );
    let wasm = path.with_extension("wasm");
    fs::write(&wasm, "old-wasm").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&path)
        .args(["--target", "wasm32-web", "-o"])
        .arg(&wasm)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(fs::read_to_string(&wasm).unwrap(), "old-wasm");
    let old = fs::read(&executable).unwrap();
    fs::write(
        &foreign,
        "float foreign_add(float a,float b){return a+b;}\n",
    )
    .unwrap();
    let invalid = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&path)
        .args(["--experimental-llvm", "--link-c"])
        .arg(&foreign)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert_eq!(fs::read(&executable).unwrap(), old);
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("conflicting types"));
}

#[test]
fn gpu_rejections_preserve_all_source_and_artifact_inputs() {
    let text = "kernel copy(in x Buffer<f32>, inout y Buffer<f32>) { y gpu.index x gpu.index gpu.load gpu.store }";
    let path = fixture(text);
    let output = path.with_extension("wgsl");
    let reflection = output.with_extension("reflect.json");
    fs::write(&output, "old-shader").unwrap();
    fs::write(&reflection, "old-reflection").unwrap();
    let reflection_name = reflection.to_str().unwrap();
    let source_name = path.to_str().unwrap();
    for extra in [
        vec!["--workgroup-size", "0"],
        vec!["--workgroup-size", "257"],
        vec!["--emit", "llvm"],
        vec!["--experimental-llvm"],
        vec!["--debug-source-map", reflection_name],
        vec!["--debug-source-map", source_name],
        vec!["--export", "copy=api_copy"],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("build")
            .arg(&path)
            .args(["--target", "webgpu-wgsl"])
            .args(extra)
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        assert!(!result.status.success(), "{result:?}");
        assert!(result.stdout.is_empty());
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        assert_eq!(fs::read_to_string(&output).unwrap(), "old-shader");
        assert_eq!(fs::read_to_string(&reflection).unwrap(), "old-reflection");
    }
    #[cfg(unix)]
    {
        let alias = path.with_extension("private-hardlink.json");
        let _ = fs::remove_file(&alias);
        fs::hard_link(&reflection, &alias).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("build")
            .arg(&path)
            .args(["--target", "webgpu-wgsl", "--debug-source-map"])
            .arg(&alias)
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert_eq!(fs::read_to_string(&output).unwrap(), "old-shader");
        assert_eq!(fs::read_to_string(&reflection).unwrap(), "old-reflection");
    }
}

#[test]
fn cli_c_exports_require_explicit_interface_and_emit_compilable_artifacts() {
    let path =
        fixture("fn pair() -> (i64, bool) { 42 true } fn scalar(x i32) -> i32 { x } fn main() {}");
    let header = path.with_extension("h");
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&path)
        .args([
            "--emit",
            "c-header",
            "--export",
            "pair=example_pair",
            "--export",
            "scalar=example_scalar",
            "-o",
        ])
        .arg(&header)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let text = fs::read_to_string(&header).unwrap();
    assert!(text.contains("example_pair") && text.contains("example_scalar"));
    let syntax = Command::new("clang")
        .args(["-std=c11", "-x", "c", "-fsyntax-only"])
        .arg(&header)
        .output()
        .unwrap();
    assert!(syntax.status.success(), "{syntax:?}");
    let llvm = path.with_extension("c.ll");
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&path)
        .args(["--emit", "c-llvm", "--export", "pair=example_pair", "-o"])
        .arg(&llvm)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let syntax = Command::new("llvm-as")
        .arg(&llvm)
        .arg("-o")
        .arg(path.with_extension("c.bc"))
        .output()
        .unwrap();
    assert!(syntax.status.success(), "{syntax:?}");
    for args in [
        vec!["--emit", "c-header"],
        vec!["--emit", "llvm", "--export", "pair=example_pair"],
        vec!["--emit", "c-header", "--export", "missing=invalid"],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("build")
            .arg(&path)
            .args(args)
            .arg("-o")
            .arg(&header)
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert_eq!(fs::read_to_string(&header).unwrap(), text);
    }
}
#[test]
fn cli_reports_source_diagnostics_and_forbids_publication() {
    let path = fixture("fn main() { 1 true + drop }");
    let check = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("check")
        .arg(&path)
        .output()
        .unwrap();
    assert!(!check.status.success());
    assert!(String::from_utf8_lossy(&check.stderr).contains("before:"));
    let publish = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("publish")
        .output()
        .unwrap();
    assert!(!publish.status.success());
    assert!(String::from_utf8_lossy(&publish.stderr).contains("local-only"));
}
#[test]
fn cli_emits_llvm_and_builds_explicit_local_native_pilot() {
    let path = fixture("fn main() { 42 println }");
    let ll = path.with_extension("ll");
    let exe = path.with_extension("native");
    let emit = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&path)
        .args(["--emit", "llvm", "-o"])
        .arg(&ll)
        .output()
        .unwrap();
    assert!(emit.status.success(), "{:?}", emit);
    assert!(fs::read_to_string(ll).unwrap().contains("define i32 @main"));
    let build = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&path)
        .args(["--experimental-llvm", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    assert!(build.status.success(), "{:?}", build);
    let result = Command::new(exe).output().unwrap();
    assert_eq!(result.stdout, b"42\n");
}

#[test]
fn build_output_hard_link_cannot_destroy_source() {
    let original = "fn main() { 42 println }";
    let path = fixture(original);
    let alias = path.with_extension("hardlink.ll");
    if alias.exists() {
        fs::remove_file(&alias).unwrap();
    }
    fs::hard_link(&path, &alias).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&path)
        .args(["--emit", "llvm", "-o"])
        .arg(&alias)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
}

#[test]
fn wasm_producer_rejects_names_its_loader_cannot_accept() {
    let source = fixture("fn main() { 42 println }");
    let output = source.parent().unwrap().join("space name.wasm");
    if output.exists() {
        fs::remove_file(&output).unwrap();
    }
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args(["--target", "wasm32-web", "-o"])
        .arg(&output)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(!output.exists());
}

#[test]
fn local_developer_commands_execute_and_compare_actual_results() {
    let path = fixture("fn main(){42 println}");
    let original = fs::read(&path).unwrap();
    let fmt = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("fmt")
        .arg(&path)
        .output()
        .unwrap();
    assert!(fmt.status.success(), "{:?}", fmt);
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(String::from_utf8_lossy(&fmt.stdout).contains("    42 println"));
    let unformatted = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("fmt")
        .arg(&path)
        .arg("--check")
        .output()
        .unwrap();
    assert!(!unformatted.status.success());
    fs::write(&path, fmt.stdout).unwrap();
    assert!(
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("fmt")
            .arg(&path)
            .arg("--check")
            .status()
            .unwrap()
            .success()
    );
    let expected = path.with_extension("out");
    fs::write(&expected, "42\n").unwrap();
    let test = |expected: &PathBuf| {
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("test")
            .arg(&path)
            .arg("--expect")
            .arg(expected)
            .output()
            .unwrap()
    };
    assert!(test(&expected).status.success());
    fs::write(&expected, "43\n").unwrap();
    assert!(!test(&expected).status.success());
    let docs = path.with_extension("md");
    fs::write(
        &docs,
        "```khan\nfn main() { 42 println }\n```\n\n```output\n42\n```\n",
    )
    .unwrap();
    assert!(
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("test")
            .arg(&docs)
            .arg("--doc")
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn new_creates_a_private_package_without_replacing_existing_files() {
    let path = fixture("fn main() {}").with_extension("package");
    if path.exists() {
        fs::remove_dir_all(&path).unwrap();
    }
    let create = || {
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("new")
            .arg(&path)
            .args(["--name", "cli_example"])
            .output()
            .unwrap()
    };
    assert!(create().status.success());
    let manifest = fs::read_to_string(path.join("Khan.toml")).unwrap();
    assert!(manifest.contains("publish = false"));
    assert!(!path.join(".git").exists());
    assert!(!create().status.success());
    assert_eq!(
        fs::read_to_string(path.join("Khan.toml")).unwrap(),
        manifest
    );
}

#[test]
fn cli_exposes_typed_ir_and_mlir_without_claiming_tool_validation() {
    let path = fixture("fn main() { 42 println }");
    for (option, token) in [("--kir", "Constant"), ("--mlir", "func.func")] {
        let out = Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("inspect")
            .arg(&path)
            .arg(option)
            .output()
            .unwrap();
        assert!(out.status.success(), "{:?}", out);
        assert!(String::from_utf8_lossy(&out.stdout).contains(token));
    }
    let out = path.with_extension("mlir");
    assert!(
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("build")
            .arg(&path)
            .args(["--emit", "mlir", "-o"])
            .arg(&out)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        fs::read_to_string(out)
            .unwrap()
            .contains("Target validation requires actual MLIR tools")
    );
}

#[test]
fn missing_mlir_never_silently_selects_experimental_backend_or_overwrites_output() {
    let path = fixture("fn main() { 42 println }");
    let output = path.with_extension("unqualified.native");
    fs::write(&output, "existing artifact").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .env("PATH", "")
        .arg("build")
        .arg(&path)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        error.contains("B100") && error.contains("mlir-opt"),
        "{error}"
    );
    assert_eq!(fs::read_to_string(output).unwrap(), "existing artifact");
}

#[test]
fn wasm_output_with_leading_dash_has_a_valid_bound_package() {
    let source = fixture("fn main() { 42 println }");
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .current_dir(source.parent().unwrap())
        .arg("build")
        .arg(&source)
        .args(["--target", "wasm32-web", "-o", "-module.wasm"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let wasm = source.parent().unwrap().join("-module.wasm");
    let manifest = source.parent().unwrap().join("-module.web.json");
    assert!(wasm.is_file() && manifest.is_file());
    let inspect=Command::new("node").args(["--input-type=module","-e","import {readFile} from 'node:fs/promises';const bytes=await readFile(process.argv[1]);const module=await WebAssembly.compile(bytes);const records=WebAssembly.Module.customSections(module,'khan.abi');if(records.length!==1)throw Error('missing bound ABI');const record=JSON.parse(new TextDecoder().decode(records[0]));if(record.kind!=='khan-wasm-abi'||record.functions.main.callable!==true)throw Error('invalid source ABI');"]).arg(wasm).output().unwrap();
    assert!(inspect.status.success(), "{inspect:?}");
}

#[test]
fn cli_native_gpu_requires_explicit_architecture_and_emits_actual_ptx() {
    let source = fixture(
        "kernel add(in x Buffer<f32>, inout y Buffer<f32>, a f32) { y gpu.index x gpu.index gpu.load a + gpu.store }",
    );
    let output = source.with_extension("ptx");
    fs::write(&output, b"old module").unwrap();
    let missing = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args(["--target", "nvptx64", "-o"])
        .arg(&output)
        .output()
        .unwrap();
    assert!(!missing.status.success());
    assert_eq!(fs::read(&output).unwrap(), b"old module");
    let bad = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args(["--target", "nvptx64", "--gpu-arch", "sm_90a", "-o"])
        .arg(&output)
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert_eq!(fs::read(&output).unwrap(), b"old module");
    let build = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args([
            "--target",
            "nvptx64",
            "--gpu-arch",
            "sm_80",
            "--workgroup-size",
            "64",
            "-o",
        ])
        .arg(&output)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let ptx = fs::read_to_string(&output).unwrap();
    assert!(
        ptx.contains(".version 7.0")
            && ptx.contains(".target sm_80")
            && ptx.contains(".visible .entry")
    );
    assert!(ptx.contains(".reqntid 64, 1, 1") && ptx.contains("atom.relaxed.sys.global.min.u32"));
    let receipt = source.with_extension("nv.json");
    assert!(receipt.is_file());
    let verify=Command::new("node").args(["--input-type=module", "-e", "import fs from 'node:fs';import crypto from 'node:crypto';const p=process.argv[1];const r=JSON.parse(fs.readFileSync(process.argv[2]));const hash=x=>crypto.createHash('sha256').update(fs.readFileSync(x)).digest('hex');if(r.artifact.sha256!==hash(p)||r.reflection.sha256!==hash(process.argv[3])||r.qualified!==false||r.architecture!=='sm_80'||!r.tool.sha256)process.exit(1);"]).arg(&output).arg(&receipt).arg(source.with_extension("nv.reflect.json")).output().unwrap();
    assert!(verify.status.success(), "{verify:?}");
    let llvm = source.with_extension("nv.ll");
    let emitted = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args([
            "--target",
            "nvptx64",
            "--gpu-arch",
            "sm_70",
            "--emit",
            "llvm",
            "-o",
        ])
        .arg(&llvm)
        .output()
        .unwrap();
    assert!(emitted.status.success(), "{emitted:?}");
    assert!(
        Command::new("llvm-as")
            .arg(&llvm)
            .arg("-o")
            .arg(source.with_extension("nv.bc"))
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn cli_locked_packages_execute_modules_and_keep_private_wasm_functions_unexported() {
    let root = fixture("fn main() {}")
        .parent()
        .unwrap()
        .join("package-workspace");
    fs::create_dir_all(root.join("app/src")).unwrap();
    fs::create_dir_all(root.join("libs/math/src")).unwrap();
    fs::write(root.join("app/Khan.toml"), "schema_version = 2\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"main\"\npublish = false\n[sources]\nmain = \"src/main.kh\"\n[dependencies]\nmath = \"libs/math\"\n").unwrap();
    fs::write(root.join("libs/math/Khan.toml"), "schema_version = 2\nname = \"math\"\nversion = \"0.1.0\"\nentry = \"math\"\npublish = false\n[sources]\nmath = \"src/math.kh\"\n").unwrap();
    fs::write(root.join("app/src/main.kh"), "module main; use math.math as m; fn main() { m.answer println } pub fn api() -> i64 { m.answer } fn hidden() -> i64 { 999 }").unwrap();
    fs::write(
        root.join("libs/math/src/math.kh"),
        "module math; pub fn answer() -> i64 { helper } fn helper() -> i64 { 42 }",
    )
    .unwrap();
    let package = root.join("app");
    let invoke = |arguments: Vec<String>| {
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .args(arguments)
            .output()
            .unwrap()
    };
    let lock = |target: &str, path: &PathBuf| {
        let output = invoke(vec![
            "lock".into(),
            package.display().to_string(),
            "--workspace".into(),
            root.display().to_string(),
            "--target".into(),
            target.into(),
            "-o".into(),
            path.display().to_string(),
        ]);
        assert!(output.status.success(), "{output:?}");
    };
    let reference = root.join("reference.lock");
    lock("reference", &reference);
    let run = invoke(vec![
        "run".into(),
        package.display().to_string(),
        "--workspace".into(),
        root.display().to_string(),
        "--locked".into(),
        reference.display().to_string(),
    ]);
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"42\n");
    let denied = invoke(vec![
        "run".into(),
        package.display().to_string(),
        "--workspace".into(),
        root.display().to_string(),
        "--locked".into(),
        reference.display().to_string(),
        "--function".into(),
        "hidden".into(),
    ]);
    assert!(!denied.status.success());
    assert!(denied.stdout.is_empty());
    let native_lock = root.join("native.lock");
    lock("native-llvm", &native_lock);
    let native = root.join("program.native");
    let build = invoke(vec![
        "build".into(),
        package.display().to_string(),
        "--workspace".into(),
        root.display().to_string(),
        "--locked".into(),
        native_lock.display().to_string(),
        "--experimental-llvm".into(),
        "-o".into(),
        native.display().to_string(),
    ]);
    assert!(build.status.success(), "{build:?}");
    assert_eq!(Command::new(&native).output().unwrap().stdout, b"42\n");
    let wasm_lock = root.join("wasm.lock");
    lock("wasm32-web", &wasm_lock);
    let wasm = root.join("program.wasm");
    let build = invoke(vec![
        "build".into(),
        package.display().to_string(),
        "--workspace".into(),
        root.display().to_string(),
        "--locked".into(),
        wasm_lock.display().to_string(),
        "--target".into(),
        "wasm32-web".into(),
        "-o".into(),
        wasm.display().to_string(),
    ]);
    assert!(build.status.success(), "{build:?}");
    let script = r#"import fs from 'node:fs';import {instantiatePackage} from './web/wasm-runtime.mjs';const bytes=fs.readFileSync(process.argv[1]);const manifest=JSON.parse(fs.readFileSync(process.argv[2]));if(JSON.stringify(Object.keys(manifest.functions).sort())!==JSON.stringify(['api','main']))throw Error('private function in public surface');const module=await WebAssembly.compile(bytes);const names=WebAssembly.Module.exports(module).filter(e=>e.kind==='function').map(e=>e.name).sort();const allowed=Object.values(manifest.functions).map(f=>f.export).sort();if(JSON.stringify(names)!==JSON.stringify(allowed))throw Error('private actual Wasm export');const pkg=await instantiatePackage(manifest,bytes,{output(){}});if(pkg.call('api')!==42n)throw Error('wrong module result');pkg.dispose();"#;
    let node = Command::new("node")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["--input-type=module", "-e", script])
        .arg(&wasm)
        .arg(wasm.with_extension("web.json"))
        .output()
        .unwrap();
    assert!(node.status.success(), "{node:?}");
    let previous = fs::read(&native).unwrap();
    fs::write(
        root.join("libs/math/src/math.kh"),
        "module math; pub fn answer() -> i64 { 41 }",
    )
    .unwrap();
    let stale = invoke(vec![
        "build".into(),
        package.display().to_string(),
        "--workspace".into(),
        root.display().to_string(),
        "--locked".into(),
        native_lock.display().to_string(),
        "--experimental-llvm".into(),
        "-o".into(),
        native.display().to_string(),
    ]);
    assert!(!stale.status.success());
    assert_eq!(fs::read(&native).unwrap(), previous);
}

#[test]
fn cli_package_lock_target_and_export_flags_cannot_be_silently_reinterpreted() {
    let root = fixture("fn main() {}")
        .parent()
        .unwrap()
        .join("target-policy-workspace");
    let package = root.join("app");
    fs::create_dir_all(package.join("src")).unwrap();
    fs::write(package.join("Khan.toml"), "schema_version = 1\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.kh\"\npublish = false\n").unwrap();
    fs::write(package.join("src/main.kh"), "fn main() { 42 println }").unwrap();
    let lock = root.join("reference.lock");
    let generated = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("lock")
        .arg(&package)
        .arg("--workspace")
        .arg(&root)
        .args(["--target", "reference", "-o"])
        .arg(&lock)
        .output()
        .unwrap();
    assert!(generated.status.success(), "{generated:?}");
    let output = root.join("unqualified.ll");
    let wrong = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&package)
        .arg("--workspace")
        .arg(&root)
        .arg("--locked")
        .arg(&lock)
        .args(["--target", "reference", "--emit", "llvm", "-o"])
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        !wrong.status.success(),
        "reference lock cannot produce native artifact: {wrong:?}"
    );
    assert!(!output.exists());
    let native_lock = root.join("native.lock");
    let generated = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("lock")
        .arg(&package)
        .arg("--workspace")
        .arg(&root)
        .args(["--target", "native-llvm", "-o"])
        .arg(&native_lock)
        .output()
        .unwrap();
    assert!(generated.status.success(), "{generated:?}");
    let ignored = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&package)
        .arg("--workspace")
        .arg(&root)
        .arg("--locked")
        .arg(&native_lock)
        .args(["--emit", "llvm", "--export", "main=foreign", "-o"])
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        !ignored.status.success(),
        "export flag must never be ignored: {ignored:?}"
    );
    assert!(!output.exists());
}

#[test]
fn cli_package_constant_evaluation_keeps_the_same_default_budgets() {
    let root = fixture("fn main() {}")
        .parent()
        .unwrap()
        .join("constant-budget-workspace");
    let package = root.join("app");
    fs::create_dir_all(package.join("src")).unwrap();
    fs::write(package.join("Khan.toml"),"schema_version = 2\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"main\"\npublish = false\n[sources]\nmain = \"src/main.kh\"\n").unwrap();
    fs::write(
        package.join("src/main.kh"),
        "module main; fn main() {} pub fn costly() -> i64 { 0 while { dup 40000 < } { 1 + } }",
    )
    .unwrap();
    let lock = root.join("constant.lock");
    let generated = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("lock")
        .arg(&package)
        .arg("--workspace")
        .arg(&root)
        .arg("-o")
        .arg(&lock)
        .output()
        .unwrap();
    assert!(generated.status.success(), "{generated:?}");
    let limited = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("const")
        .arg(&package)
        .arg("--workspace")
        .arg(&root)
        .arg("--locked")
        .arg(&lock)
        .args(["--function", "costly"])
        .output()
        .unwrap();
    assert!(
        !limited.status.success(),
        "package constant must keep100k fuel default: {limited:?}"
    );
    assert!(limited.stdout.is_empty());
    let explicit = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("const")
        .arg(&package)
        .arg("--workspace")
        .arg(&root)
        .arg("--locked")
        .arg(&lock)
        .args(["--function", "costly", "--steps", "1000000"])
        .output()
        .unwrap();
    assert!(explicit.status.success(), "{explicit:?}");
    assert_eq!(explicit.stdout, b"40000\n");
}

#[test]
fn cli_language_server_uses_framed_stdio_and_actual_compiler_diagnostics() {
    use std::io::Write;
    use std::process::Stdio;
    let messages = [
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"rootUri":"file:///workspace"}}),
        serde_json::json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
        serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///workspace/main.kh","languageId":"khan","version":1,"text":"fn main() { + }"}}}),
        serde_json::json!({"jsonrpc":"2.0","id":2,"method":"textDocument/documentSymbol","params":{"textDocument":{"uri":"file:///workspace/main.kh"}}}),
        serde_json::json!({"jsonrpc":"2.0","id":3,"method":"shutdown","params":null}),
        serde_json::json!({"jsonrpc":"2.0","method":"exit","params":null}),
    ];
    let mut bytes = Vec::new();
    for message in messages {
        let body = serde_json::to_vec(&message).unwrap();
        write!(&mut bytes, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
        bytes.extend(body);
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(["lsp", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&bytes).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let mut cursor = output.stdout.as_slice();
    let mut frames = Vec::new();
    while !cursor.is_empty() {
        let split = cursor.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let header = std::str::from_utf8(&cursor[..split]).unwrap();
        let length = header
            .strip_prefix("Content-Length: ")
            .unwrap()
            .parse::<usize>()
            .unwrap();
        frames.push(
            serde_json::from_slice::<serde_json::Value>(&cursor[split + 4..split + 4 + length])
                .unwrap(),
        );
        cursor = &cursor[split + 4 + length..];
    }
    let initialized = frames.iter().find(|v| v["id"] == 1).unwrap();
    assert!(
        initialized["result"]["capabilities"]["definitionProvider"]
            .as_bool()
            .unwrap()
    );
    let diagnostic = frames
        .iter()
        .find(|v| v["method"] == "textDocument/publishDiagnostics")
        .unwrap();
    assert_eq!(
        diagnostic["params"]["diagnostics"][0]["code"],
        khan::compile("fn main() { + }").unwrap_err().code
    );
    assert_eq!(
        frames.iter().find(|v| v["id"] == 3).unwrap()["result"],
        serde_json::Value::Null
    );
}

#[test]
fn cli_repl_commits_replacements_and_preserves_last_good_source() {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(["repl", "--steps", "1000"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(
        b"fn answer()->i64{41}\nfn main(){answer println}\n:commit\n:run main\nfn answer()->i64{42}\n:commit\n:run main\nfn answer()->i64{true}\n:commit\n:run main\n:quit\n"
    ).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let numbers = stdout
        .lines()
        .filter(|line| *line == "41" || *line == "42")
        .collect::<Vec<_>>();
    assert_eq!(numbers, ["41", "42", "42"], "{stdout}");
    assert!(
        stdout.contains(khan::compile("fn answer()->i64{true}").unwrap_err().code),
        "{stdout}"
    );
    assert!(stdout.contains("<repl-input>"), "{stdout}");
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_khan"))
            .args(["repl", "--steps", "bad"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn cli_language_profile_requires_opt_in_and_executes_real_inferred_source() {
    let source =
        fixture("word plus_one infer {1 +} fn main() effects [host-io trap]{41 plus_one println}");
    let default = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("check")
        .arg(&source)
        .output()
        .unwrap();
    assert!(!default.status.success(), "{default:?}");
    let run = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("run")
        .arg(&source)
        .args(["--language-profile", "row-effects-experiment-0"])
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"42\n");
    let invalid = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("run")
        .arg(&source)
        .args(["--language-profile", "unknown-profile"])
        .output()
        .unwrap();
    assert!(!invalid.status.success(), "{invalid:?}");
    assert!(
        String::from_utf8_lossy(&invalid.stderr).contains("unknown language profile"),
        "{invalid:?}"
    );
    let native = source.with_extension("row-native");
    let built = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args([
            "--language-profile",
            "row-effects-experiment-0",
            "--experimental-llvm",
            "-o",
        ])
        .arg(&native)
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    assert_eq!(Command::new(native).output().unwrap().stdout, b"42\n");
}

#[test]
fn row_wasm_exports_only_declared_interfaces_and_runs_an_actual_wrapper() {
    let source = fixture(
        "word hidden infer{1 +} fn private()->i64{7} fn answer()->i64 effects []{41 hidden} fn main() effects []{answer drop}",
    );
    let module = source.with_extension("row.wasm");
    let built = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args([
            "--language-profile",
            "row-effects-experiment-0",
            "--target",
            "wasm32-web",
            "-o",
        ])
        .arg(&module)
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    let contract: serde_json::Value =
        serde_json::from_slice(&fs::read(module.with_extension("web.json")).unwrap()).unwrap();
    assert!(contract["functions"].get("hidden").is_none(), "{contract}");
    assert!(contract["functions"].get("private").is_none(), "{contract}");
    assert!(contract["functions"].get("answer").is_some(), "{contract}");
    let node = Command::new("node")
        .args([
            "--input-type=module",
            "-e",
            r#"
import fs from 'node:fs';
const module=new WebAssembly.Module(fs.readFileSync(process.argv[1]));
const names=WebAssembly.Module.exports(module).map(x=>x.name);
for(const forbidden of ['khan_68696464656e','khan_70726976617465']) {
 if(names.includes(forbidden)) throw Error('private physical export '+forbidden);
}
const instance=new WebAssembly.Instance(module,{});
console.log(instance.exports.khan_616e73776572().toString());
"#,
        ])
        .arg(&module)
        .output()
        .unwrap();
    assert!(node.status.success(), "{node:?}");
    assert_eq!(node.stdout, b"42\n");
}
