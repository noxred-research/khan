//! Real-input assertions for the MLIR boundary (mlir.md), typed KIR (kir.md),
//! synchronous buffer backends (buffer-backends.md) and the matching ADR-K007
//! obligations. Everything runs the production CLI/library against the pinned
//! LLVM 23.1.7 private SDK selected through `KHAN_MLIR_PREFIX`/`PATH`; a missing
//! SDK, node or tool fails loudly, never silently passes.
#[path = "common/exec_fixture.rs"]
mod exec_fixture;
use khan::{
    Limits,
    ast::{self, Type},
    check::LanguageProfile,
    digest::sha256_hex,
    kir::{self, Instruction, InstructionKind, Program, Terminator, VerificationLimits},
    type_context::{RawTypeTable, TypeContextError},
};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

/// Unique per-process directory, removed on drop even when an assertion fails.
struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("khan-spec-mlir-kir-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.path(name);
        fs::write(&path, text).unwrap();
        path
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn khan(args: &[&dyn AsRef<std::ffi::OsStr>]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_khan"));
    for arg in args {
        command.arg(arg.as_ref());
    }
    command.output().expect("khan CLI must be runnable")
}
fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}
fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}
fn example(name: &str) -> PathBuf {
    manifest_dir().join("examples").join(name)
}
fn sdk_prefix() -> PathBuf {
    PathBuf::from(
        std::env::var_os("KHAN_MLIR_PREFIX")
            .expect("KHAN_MLIR_PREFIX must select the pinned private LLVM 23.1.7 SDK"),
    )
}
fn json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

/// Which backend route compiles a program.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Route {
    /// The ordinary CLI route: MLIR text, pinned `mlir-opt`/`mlir-translate`, LLVM, link.
    Mlir,
    /// The separately tested direct LLVM backend.
    DirectLlvm,
}
fn build_native(dir: &Scratch, name: &str, source: &Path, route: Route, extra: &[&str]) -> Output {
    let out = dir.path(name);
    let mut args: Vec<&dyn AsRef<std::ffi::OsStr>> = vec![&"build", &source];
    if route == Route::DirectLlvm {
        args.push(&"--experimental-llvm");
    }
    args.extend(extra.iter().map(|a| a as &dyn AsRef<std::ffi::OsStr>));
    args.push(&"-o");
    args.push(&out);
    khan(&args)
}

// ================================================================ MLIR-010
#[test]
fn mlir_010_unchanged_buffers_example_compiles_links_and_runs_through_the_ordinary_mlir_cli() {
    let dir = Scratch::new("mlir010");
    let source = example("buffers.kh");
    // Reference result, then the ordinary MLIR route, then the direct LLVM route.
    let reference = khan(&[&"run", &source]);
    assert!(reference.status.success(), "{}", stderr(&reference));
    assert_eq!(stdout(&reference), "10\n4\n4\n");
    for (name, route) in [
        ("buffers-mlir", Route::Mlir),
        ("buffers-llvm", Route::DirectLlvm),
    ] {
        let built = build_native(&dir, name, &source, route, &[]);
        assert!(built.status.success(), "{route:?}: {}", stderr(&built));
        let run = Command::new(dir.path(name)).output().unwrap();
        assert!(run.status.success());
        assert_eq!(stdout(&run), "10\n4\n4\n", "{route:?}");
    }
    // The emitted MLIR renders the six verified resource operations as calls to
    // the declared opaque-token runtime functions, with conditional cleanup.
    let emitted = dir.path("buffers.mlir");
    let result = khan(&[&"build", &source, &"--emit", &"mlir", &"-o", &emitted]);
    assert!(result.status.success(), "{}", stderr(&result));
    let mlir = fs::read_to_string(&emitted).unwrap();
    for declaration in [
        "func.func private @khan_buffer_new(i64) -> i64",
        "func.func private @khan_buffer_move(i64) -> i64",
        "func.func private @khan_buffer_len(i64) -> i64",
        "func.func private @khan_buffer_get(i64, i64) -> i64",
        "func.func private @khan_buffer_set(i64, i64, i64)",
        "func.func private @khan_buffer_drop(i64, i8)",
    ] {
        assert!(mlir.contains(declaration), "{declaration}\n{mlir}");
    }
    assert!(mlir.contains("func.call @khan_buffer_new"));
    assert!(mlir.contains("func.call @khan_buffer_move"));
    assert!(mlir.contains("func.call @khan_buffer_drop"));
    assert!(
        mlir.contains("cf.cond_br"),
        "loops lower to conditional branches"
    );
    // Borrowed results and nominal records are not admitted by this route.
    let records = khan(&[
        &"inspect",
        &example("records.kh"),
        &"--language-profile",
        &"data-types-experiment-0",
        &"--mlir",
    ]);
    assert_eq!(records.status.code(), Some(1));
    assert!(
        stderr(&records)
            .contains("B008: MLIR emission does not yet admit nominal data descriptors"),
        "{}",
        stderr(&records)
    );
}

// ======================================================= MLIR-014 / K007-005
#[test]
fn mlir_014_and_adr_k007_005_pinned_text_tools_execute_square_and_pins_name_the_source_built_sdk() {
    let dir = Scratch::new("mlir014");
    let square = example("square.kh");
    // Both tools selected by the per-process PATH report exactly LLVM 23.1.7.
    for tool in ["mlir-opt", "mlir-translate"] {
        let result = Command::new(tool)
            .arg("--version")
            .output()
            .expect("pinned MLIR tool on PATH");
        let text = stdout(&result);
        assert_eq!(
            text.matches("LLVM version 23.1.7").count(),
            1,
            "{tool}: {text}"
        );
    }
    let built = build_native(&dir, "square-mlir", &square, Route::Mlir, &[]);
    assert!(built.status.success(), "{}", stderr(&built));
    let run = Command::new(dir.path("square-mlir")).output().unwrap();
    assert_eq!(stdout(&run), "288\n");
    // The reference route computes the same independent value.
    assert_eq!(stdout(&khan(&[&"run", &square])), "288\n");

    // Pins record the owner-selected boundary and the pinned source-built SDK; the 22.1.8
    // distribution (RPM) experiment is history, not part of the 23.1.7 pin.
    let pins = json(&manifest_dir().join("bootstrap/pins.json"));
    assert_eq!(pins["selected_boundary"], "rust-frontend-pinned-text-tools");
    assert_eq!(pins["selection_authority"], "owner-conversation-2026-10-14");
    assert_eq!(pins["publication_authorized"], false);
    assert_eq!(pins["architecture_selected"], true);
    assert!(pins.get("distribution_sdk").is_none());
    assert_eq!(
        pins["compatibility"]["baseline_toolchain"],
        "llvm-23.1.7-source-x86_64"
    );
}

// ============================================================== ADR-K007-004
#[test]
fn adr_k007_004_pin_is_exact_and_toolchain_version_and_pass_names_are_versioned_api() {
    let pins = json(&manifest_dir().join("bootstrap/pins.json"));
    let upstream = &pins["upstream"];
    assert_eq!(upstream["tag"], "llvmorg-23.1.7");
    assert_eq!(
        upstream["tag_object"],
        "93e9f48a188da98f9a6d28aeed459da11f8a7c3f"
    );
    assert_eq!(
        upstream["commit"],
        "6532c21545b74e8dbc62183785d397da73e2442e"
    );
    assert_eq!(
        upstream["source_archive_url"],
        "https://github.com/llvm/llvm-project/releases/download/llvmorg-23.1.7/llvm-project-23.1.7.src.tar.xz"
    );
    assert_eq!(upstream["source_archive_bytes"], 179_158_188u64);
    assert_eq!(
        upstream["source_archive_sha256"],
        "dad1251bcc0b96000c6dc68097b571b7de9794cb77c30c0adbd35d297de6923c"
    );
    // Signature verification ran locally; only a human confirmation of the key fingerprints is open.
    assert_eq!(
        upstream["independent_local_tag_signature_verification"],
        false
    );
    assert!(
        upstream["status"]
            .as_str()
            .unwrap()
            .contains("human-key-confirmation-open")
    );
    // A release branch or newer release is never substituted into the pin.
    assert!(!upstream["tag"].as_str().unwrap().contains("release/"));

    // Both tools must report exactly one `LLVM version 23.1.7` line. Every other
    // report is rejected as B105 *before* lowering, with no output created.
    let dir = Scratch::new("k007004");
    let source = example("square.kh");
    let real_opt = sdk_prefix().join("bin/mlir-opt");
    let real_translate = sdk_prefix().join("bin/mlir-translate");
    let marker = dir.path("lowering-ran");
    let make_tool = |name: &str, version_stdout: &str, real: &Path| -> PathBuf {
        // Version probes print the scripted report; any other call is recorded
        // and forwarded to the real tool.
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then printf '{version_stdout}'; exit 0; fi\n: > '{}'\nexec '{}' \"$@\"\n",
            marker.display(),
            real.display()
        );
        let path = dir.path(name);
        exec_fixture::install_executable(&path, script.as_bytes(), 0o755);
        path
    };
    let good = "LLVM (http://llvm.org/):\\n  LLVM version 23.1.7\\n  Optimized build.\\n";
    let reports: [(&str, &str, &str); 6] = [
        (
            "older patch",
            "LLVM (http://llvm.org/):\\n  LLVM version 23.1.6\\n  Optimized build.\\n",
            "B105: MLIR tools require exact LLVM version 23.1.7",
        ),
        (
            "newer release",
            "LLVM (http://llvm.org/):\\n  LLVM version 24.1.0\\n  Optimized build.\\n",
            "B105: MLIR tools require exact LLVM version 23.1.7",
        ),
        (
            "suffixed",
            "LLVM (http://llvm.org/):\\n  LLVM version 23.1.7git\\n  Optimized build.\\n",
            "B105: MLIR tools require exact LLVM version 23.1.7",
        ),
        (
            "duplicate",
            "LLVM version 23.1.7\\n  LLVM version 23.1.7\\n",
            "B105: MLIR tools require exact LLVM version 23.1.7",
        ),
        (
            "missing",
            "no version here\\n",
            "B105: MLIR tools require exact LLVM version 23.1.7",
        ),
        (
            "non-utf8",
            "\\377\\376 LLVM version 23.1.7\\n",
            "B105: MLIR version output must be UTF-8",
        ),
    ];
    for (label, report, message) in reports {
        for wrong_tool in ["mlir-opt", "mlir-translate"] {
            let opt = make_tool(
                "opt",
                if wrong_tool == "mlir-opt" {
                    report
                } else {
                    good
                },
                &real_opt,
            );
            let translate = make_tool(
                "translate",
                if wrong_tool == "mlir-translate" {
                    report
                } else {
                    good
                },
                &real_translate,
            );
            let out = dir.path("square-out");
            let result = khan(&[
                &"build",
                &source,
                &"--mlir-opt",
                &opt,
                &"--mlir-translate",
                &translate,
                &"-o",
                &out,
            ]);
            assert_eq!(result.status.code(), Some(1), "{label}/{wrong_tool}");
            assert!(
                stderr(&result).contains(message),
                "{label}/{wrong_tool}: {}",
                stderr(&result)
            );
            assert!(
                !out.exists(),
                "{label}/{wrong_tool}: no output on rejection"
            );
            assert!(
                !marker.exists(),
                "{label}/{wrong_tool}: lowering started after a bad version"
            );
        }
    }
    // With exact reports the real pipeline runs, and the pass pipeline is the
    // pinned, versioned argument vector.
    let log = dir.path("argv.log");
    let logging_opt = dir.path("logging-opt");
    exec_fixture::install_executable(
        &logging_opt,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then exec '{real}' --version; fi\nprintf '%s\\n' \"$@\" >> '{log}'\nexec '{real}' \"$@\"\n",
            real = real_opt.display(),
            log = log.display()
        )
        .as_bytes(),
        0o755,
    );
    let out = dir.path("square-logged");
    let result = khan(&[&"build", &source, &"--mlir-opt", &logging_opt, &"-o", &out]);
    assert!(result.status.success(), "{}", stderr(&result));
    let argv = fs::read_to_string(&log).unwrap();
    let pipeline = "builtin.module(convert-math-to-llvm,convert-arith-to-llvm,convert-cf-to-llvm,convert-func-to-llvm,reconcile-unrealized-casts)";
    assert!(argv.lines().any(|line| line == "--verify-each"), "{argv}");
    assert!(
        argv.lines()
            .any(|line| line == format!("--pass-pipeline={pipeline}")),
        "{argv}"
    );
    // The same pipeline string is recorded in the spec and in the bootstrap runner.
    let runner = fs::read_to_string(manifest_dir().join("bootstrap/run.py")).unwrap();
    assert!(runner.contains(&format!("PIPELINE = \"{pipeline}\"")));
    let spec = fs::read_to_string(manifest_dir().join("docs/spec/mlir.md")).unwrap();
    assert!(spec.contains(&format!("--pass-pipeline={pipeline}")));
    assert_eq!(stdout(&Command::new(&out).output().unwrap()), "288\n");
}

// ================================ MLIR-015..019, ADR-K007-004/005: bootstrap
struct Bootstrap {
    root: PathBuf,
    receipt: Value,
    runner_stdout: String,
}
impl Drop for Bootstrap {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn run_bootstrap() -> Bootstrap {
    let root = std::env::temp_dir().join(format!(
        "khan-spec-mlir-kir-{}-bootstrap",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let out = root.join("comparison");
    fs::create_dir_all(&root).unwrap();
    let prefix = sdk_prefix();
    // MLIR-016/019: the runner must ignore an inherited foreign CARGO_BUILD_TARGET
    // and must not need the SDK on LD_LIBRARY_PATH.
    let result = Command::new("python3")
        .arg(manifest_dir().join("bootstrap/run.py"))
        .arg("--khan")
        .arg(env!("CARGO_BIN_EXE_khan"))
        .arg("--mlir-prefix")
        .arg(&prefix)
        .arg("--out")
        .arg(&out)
        .env("CARGO_BUILD_TARGET", "aarch64-unknown-linux-gnu")
        .env("LD_LIBRARY_PATH", "")
        .env("CARGO_INCREMENTAL", "0")
        .env_remove("CARGO_TARGET_DIR")
        .output()
        .expect("python3 must be available");
    assert!(
        result.status.success(),
        "bootstrap runner failed:\n{}\n{}",
        stdout(&result),
        stderr(&result)
    );
    Bootstrap {
        receipt: json(&out.join("receipt.json")),
        runner_stdout: stdout(&result),
        root,
    }
}

#[test]
fn mlir_015_to_019_source_built_comparison_runs_three_arms_with_pinned_inputs_probes_and_limits() {
    let bootstrap = run_bootstrap();
    let out = bootstrap.root.join("comparison");
    let r = &bootstrap.receipt;
    let _ = &bootstrap.runner_stdout;
    // ---- MLIR-015 / ADR-K007-005: three executable arms over one shared input.
    assert_eq!(r["kind"], "khan-private-bootstrap-comparison");
    assert_eq!(r["qualification"], "not-qualified");
    assert_eq!(r["publication_authorized"], false);
    assert_eq!(r["architecture_selected"], true);
    assert_eq!(r["selected_boundary"], "rust-frontend-pinned-text-tools");
    assert_eq!(r["comparison_status"], "three-arms-executed");
    assert_eq!(r["capability_status"], "passed");
    let expected_stdout_hash = sha256_hex(b"288\n");
    let mut arms: Vec<&str> = r["arms"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    arms.sort_unstable();
    assert_eq!(arms, ["cpp", "rust-capi", "text"]);
    for arm in arms {
        let entry = &r["arms"][arm];
        assert_eq!(entry["expected_stdout"], "288\n", "{arm}");
        assert_eq!(entry["execution"]["exit_code"], 0, "{arm}");
        assert_eq!(entry["execution"]["termination"], "exited", "{arm}");
        assert_eq!(
            entry["execution"]["stdout_sha256"],
            expected_stdout_hash.as_str(),
            "{arm}"
        );
        // Each arm produced its own LLVM IR from the same MLIR input, bound by hash.
        let ll = out.join(entry["llvm"]["path"].as_str().unwrap());
        assert_eq!(
            entry["llvm"]["sha256"].as_str().unwrap(),
            sha256_hex(&fs::read(&ll).unwrap())
        );
        assert!(fs::read_to_string(&ll).unwrap().contains("define "));
    }
    // The shared input is a snapshot of the real example, hashed in the receipt.
    let square = fs::read(example("square.kh")).unwrap();
    assert_eq!(r["source"]["sha256"].as_str().unwrap(), sha256_hex(&square));
    assert_eq!(r["source"]["bytes"], square.len());
    assert_eq!(fs::read(out.join("inputs/square.kh")).unwrap(), square);
    assert_eq!(
        r["consumed_snapshots"]["inputs/pins.json"]
            .as_str()
            .unwrap(),
        sha256_hex(&fs::read(manifest_dir().join("bootstrap/pins.json")).unwrap())
    );
    // Pins bind the exact upstream tag/commit/archive (also asserted in K007-004).
    let pins = json(&manifest_dir().join("bootstrap/pins.json"));
    assert_eq!(pins["upstream"]["tag"], "llvmorg-23.1.7");
    assert_eq!(
        pins["upstream"]["commit"],
        "6532c21545b74e8dbc62183785d397da73e2442e"
    );
    assert_eq!(pins["mlir_sys"]["version"], "230.0.2");

    // ---- MLIR-016: rustup shims are resolved to the actual compiler and Cargo
    // and the build targets the compiler's own host triple despite an inherited
    // CARGO_BUILD_TARGET=aarch64-unknown-linux-gnu.
    let rustc = Command::new("rustc").arg("-vV").output().unwrap();
    let host = stdout(&rustc)
        .lines()
        .find_map(|line| line.strip_prefix("host: ").map(str::to_owned))
        .unwrap();
    assert_eq!(r["rust_host"], host.as_str());
    assert_ne!(host, "aarch64-unknown-linux-gnu");
    for tool in ["rustc", "cargo"] {
        let resolved = r["tools"][tool]["resolved_path"].as_str().unwrap();
        assert!(
            resolved.contains("/toolchains/") && resolved.ends_with(&format!("/bin/{tool}")),
            "{resolved}"
        );
    }
    assert!(
        out.join(format!("rust-target/{host}/release/bootstrap-rust"))
            .is_file()
    );
    assert!(!out.join("rust-target/aarch64-unknown-linux-gnu").exists());
    // Pinned SDK files are recorded with identities and the llvm-config
    // metadata queries were recorded and rechecked.
    let lookups = r["lookup_identities"].as_object().unwrap();
    for suffix in [
        "lib64/libMLIR.so",
        "lib64/libMLIR-C.so",
        "lib64/libLLVM-23.so",
        "bin/llvm-config",
    ] {
        assert!(
            lookups.keys().any(|k| k.ends_with(suffix)),
            "{suffix} not pinned"
        );
    }
    let labels: Vec<&str> = r["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["label"].as_str().unwrap())
        .collect();
    for label in [
        "config-version",
        "config-includedir",
        "config-libdir",
        "config-libnames",
        "config-final-version",
        "build-cpp",
        "build-rust-capi",
        "lower-text",
        "translate-text",
    ] {
        assert!(
            labels.contains(&label),
            "missing command {label}: {labels:?}"
        );
    }

    // ---- MLIR-018: 60 s / 4 MiB per process group, every command exited 0.
    for command in r["commands"].as_array().unwrap() {
        assert!(
            command["timeout_seconds"].as_u64().unwrap() <= 60,
            "{command}"
        );
        assert_eq!(command["output_limit_bytes"], 4_194_304u64, "{command}");
        assert_eq!(command["termination"], "exited", "{command}");
        assert_eq!(command["exit_code"], 0, "{command}");
    }
    // ---- MLIR-019: the SDK is never prepended to the host compiler's library
    // path; only the SDK's own tool probes use the SDK environment.
    for command in r["commands"].as_array().unwrap() {
        let label = command["label"].as_str().unwrap();
        let expected = if matches!(label, "version-mlir-opt" | "version-mlir-translate") {
            "sdk"
        } else {
            "host"
        };
        if label.starts_with("build-") {
            assert_eq!(command["library_environment"], "host", "{label}");
        }
        if label.starts_with("version-")
            && label != "version-mlir-opt"
            && label != "version-mlir-translate"
        {
            assert_eq!(command["library_environment"], expected, "{label}");
        }
    }

    // ---- MLIR-017: actual C API probes.
    let log = |name: &str| fs::read_to_string(out.join("logs").join(name)).unwrap();
    assert_eq!(
        log("probe-external-pass.stdout").trim(),
        "external-pass: success_runs=1 failure_runs=1 constructs=2 clones=0 destructs=2; intentional failure rejected"
    );
    assert_eq!(
        log("probe-external-pass.stderr").trim(),
        "intentional external-pass failure probe"
    );
    assert_eq!(
        log("probe-irdl.stdout").trim(),
        "irdl: dialect registered; i32 accepted; i64 rejected with real verifier diagnostic"
    );
    assert!(log("probe-irdl.stderr").contains("expected 'i32' but got 'i64'"));
    let gpu_line = log("probe-gpu.stdout");
    assert!(
        gpu_line.starts_with(
            "gpu: native ELF cubin; 2728 bytes; sm_80/+ptx70/nvptx64-nvidia-cuda; toolkit="
        ),
        "{gpu_line}"
    );
    let cubin = fs::read(out.join("probe-gpu.cubin")).unwrap();
    assert_eq!(cubin.len(), 2728);
    assert_eq!(&cubin[..4], b"\x7fELF");
    assert_eq!(u16::from_le_bytes([cubin[18], cubin[19]]), 190, "EM_CUDA");
    assert!(
        !String::from_utf8_lossy(&cubin).contains(".version"),
        "a cubin, not PTX text"
    );
    for capability in ["external-pass", "irdl", "gpu"] {
        assert_eq!(
            r["capabilities"][capability]["status"], "passed",
            "{capability}"
        );
    }
    assert!(
        r["limitations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l.as_str().unwrap().contains("not a performance comparison"))
    );

    // ---- MLIR-018 consumers: the six behavioral regressions pass against the
    // built native consumers (FIFO/hardlink/symlink output safety, output
    // quotas, invalid IR never installs an artifact, 64 KiB C++ diagnostics).
    let consumers = Command::new("python3")
        .arg(manifest_dir().join("bootstrap/test_consumers.py"))
        .arg("--cpp")
        .arg(out.join("bootstrap-cpp"))
        .arg("--rust")
        .arg(out.join(format!("rust-target/{host}/release/bootstrap-rust")))
        .arg("--mlir-prefix")
        .arg(sdk_prefix())
        .arg("--receipt")
        .arg(bootstrap.root.join("security.json"))
        .env("LD_LIBRARY_PATH", "")
        .output()
        .unwrap();
    let text = stderr(&consumers);
    assert!(consumers.status.success(), "{text}");
    assert!(text.contains("Ran 6 tests"), "{text}");
    assert!(text.trim_end().ends_with("OK"), "{text}");
    for case in [
        "test_compact_alias_diagnostics_obey_native_cpp_quota",
        "test_existing_outputs_and_input_hardlinks_keep_original_bytes",
        "test_expanded_llvm_output_exhaustion_removes_owned_partials",
        "test_fifo_without_writer_is_rejected_not_blocked",
        "test_invalid_ir_never_installs_an_artifact",
        "test_rust_printer_respects_inherited_file_limit",
    ] {
        assert!(text.contains(case), "{case}\n{text}");
    }
}

#[test]
fn mlir_019_bootstrap_is_a_separate_opt_in_make_target_run_with_an_empty_library_path() {
    let makefile = fs::read_to_string(manifest_dir().join("Makefile")).unwrap();
    let lines: Vec<&str> = makefile.lines().collect();
    assert!(
        lines[0].starts_with(".PHONY:") && lines[0].split_whitespace().any(|w| w == "bootstrap")
    );
    let check = lines
        .iter()
        .position(|l| l.starts_with("check:"))
        .expect("check target");
    assert!(
        !lines[check].contains("bootstrap"),
        "make check must not depend on bootstrap: {}",
        lines[check]
    );
    let start = lines
        .iter()
        .position(|l| l.starts_with("bootstrap:"))
        .expect("bootstrap target");
    assert_eq!(lines[start].trim_end(), "bootstrap:");
    let recipe: String = lines[start + 1..]
        .iter()
        .take_while(|l| l.starts_with('\t'))
        .map(|l| format!("{l}\n"))
        .collect();
    assert!(recipe.contains("KHAN_MLIR_PREFIX"), "{recipe}");
    assert!(recipe.contains("${KHAN_MLIR_PREFIX}") || recipe.contains("$${KHAN_MLIR_PREFIX}"));
    assert!(recipe.contains("LD_LIBRARY_PATH="), "{recipe}");
    assert!(
        !recipe.contains("LD_LIBRARY_PATH=$"),
        "the SDK must not be prepended: {recipe}"
    );
    assert!(recipe.contains("python3 bootstrap/run.py"));
    assert!(recipe.contains("python3 bootstrap/test_consumers.py"));
    // `make check` recipe never runs the bootstrap runner.
    let check_recipe: String = lines[check + 1..]
        .iter()
        .take_while(|l| l.starts_with('\t'))
        .map(|l| format!("{l}\n"))
        .collect();
    assert!(!check_recipe.contains("bootstrap/run.py"));
    // The documented command matches.
    let spec = fs::read_to_string(manifest_dir().join("docs/spec/mlir.md")).unwrap();
    assert!(spec.contains(
        "KHAN_MLIR_PREFIX=/absolute/private/llvm23-source-sdk LD_LIBRARY_PATH= make bootstrap"
    ));
}

// ================================================================== Node/Wasm
const WASM_CALL: &str = r#"
import {readFile} from 'node:fs/promises';
import {pathToFileURL} from 'node:url';
const [loader, wasm, manifestPath, script] = process.argv.slice(2);
const {instantiatePackage} = await import(pathToFileURL(loader));
const base = JSON.parse(await readFile(manifestPath, 'utf8'));
const bytes = await readFile(wasm);
const results = [];
async function attempt(label, patch, fn, args) {
  let out = '';
  let runtime;
  try { runtime = await instantiatePackage({...base, ...patch}, bytes, {output: t => out += t}); }
  catch (e) { results.push({label, instantiate: 'rejected:' + e.message}); return; }
  let first, again;
  try { first = 'ok:' + String(runtime.call(fn, args)); } catch (e) { first = 'threw:' + e.message; }
  try { runtime.call('alloc', [1n]); again = 'ok'; } catch (e) { again = 'threw:' + e.message; }
  results.push({label, first, again, state: runtime.snapshot().state, out});
  try { runtime.dispose(); } catch (e) { results[results.length - 1].dispose = e.message; }
}
for (const step of JSON.parse(script)) await attempt(step.label, step.patch ?? {}, step.fn, (step.args ?? []).map(BigInt));
console.log(JSON.stringify(results));
"#;
fn node(args: &[&dyn AsRef<std::ffi::OsStr>]) -> Output {
    let mut command = Command::new("node");
    for arg in args {
        command.arg(arg.as_ref());
    }
    command.output().expect("node must be on PATH")
}
fn wasm_attempts(dir: &Scratch, wasm: &Path, manifest: &Path, steps: Value) -> Vec<Value> {
    let script = dir.write("call.mjs", WASM_CALL);
    let loader = manifest_dir().join("web/wasm-runtime.mjs");
    let output = node(&[&script, &loader, &wasm, &manifest, &steps.to_string()]);
    assert!(output.status.success(), "{}", stderr(&output));
    serde_json::from_str::<Vec<Value>>(stdout(&output).trim()).unwrap()
}
fn build_wasm(dir: &Scratch, name: &str, source: &Path, extra: &[&str]) -> (PathBuf, PathBuf) {
    let wasm = dir.path(&format!("{name}.wasm"));
    let mut args: Vec<&dyn AsRef<std::ffi::OsStr>> =
        vec![&"build", &source, &"--target", &"wasm32-web"];
    args.extend(extra.iter().map(|a| a as &dyn AsRef<std::ffi::OsStr>));
    args.push(&"-o");
    args.push(&wasm);
    let result = khan(&args);
    assert!(result.status.success(), "{}", stderr(&result));
    let manifest = wasm.with_extension("web.json");
    (wasm, manifest)
}
const RESOURCE_ENTRIES: &str = "fn alloc(n i64) -> i64 { n buffer.new let b b buffer.len } fn two() -> i64 { 1 buffer.new let a 1 buffer.new let b a buffer.len b buffer.len + } fn bounds() -> i64 { 1 buffer.new let b b 1 buffer.get } fn passthrough(take b Buffer<i64>)->Buffer<i64>{b} fn length(in b Buffer<i64>)->i64{b buffer.len} fn scalar(x i64)->i64{x x *} fn trapping() { 7 println 1 buffer.new let b b 5 buffer.get println }";

// ================================================================= BUFFER-007
#[test]
fn buffer_007_resource_wasm_profile_has_ceilings_exact_imports_and_no_javascript_buffer_entries() {
    let dir = Scratch::new("buffer007");
    let program = format!(
        "{}\n{RESOURCE_ENTRIES}",
        fs::read_to_string(example("buffers.kh")).unwrap()
    );
    let source = dir.write("resource.kh", &program);
    let (wasm, manifest_path) = build_wasm(&dir, "resource", &source, &[]);
    let manifest = json(&manifest_path);
    assert_eq!(manifest["abi_version"], "resource-wasm-0");
    assert_eq!(manifest["max_resource_bytes"], 16_777_216);
    assert_eq!(manifest["max_resource_handles"], 4096);
    assert_eq!(manifest["feature_set"], "mvp");
    // Entries whose inputs or outputs contain Buffer<i64> are not callable from JS.
    for (name, callable) in [
        ("passthrough", false),
        ("length", false),
        ("fill", false),
        ("sum", false),
        ("transfer", false),
        ("scalar", true),
        ("alloc", true),
        ("main", true),
    ] {
        assert_eq!(manifest["functions"][name]["callable"], callable, "{name}");
    }
    assert_eq!(
        manifest["functions"]["passthrough"]["inputs"],
        serde_json::json!(["Buffer<i64>"])
    );
    assert_eq!(
        manifest["functions"]["passthrough"]["outputs"],
        serde_json::json!(["Buffer<i64>"])
    );
    // Exact host import list: the six resource functions plus the one print import; traps are
    // Wasm `unreachable`, so no failure import is linked.
    let bytes = fs::read(&wasm).unwrap();
    let imports = wasm_imports(&bytes);
    let mut names: Vec<&str> = imports.iter().map(|(_, n)| n.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "khan_buffer_drop",
            "khan_buffer_get",
            "khan_buffer_len",
            "khan_buffer_move",
            "khan_buffer_new",
            "khan_buffer_set",
            "khan_print_i64",
        ]
    );
    assert!(imports.iter().all(|(module, _)| module == "env"));
    // The module table owns positive, instance-specific BigInt tokens: two
    // separately instantiated runtimes issue disjoint token sequences, and a
    // JS caller can never call a Buffer export or fabricate a token.
    let script = dir.write("tokens.mjs", TOKEN_SCRIPT);
    let loader = manifest_dir().join("web/wasm-runtime.mjs");
    let output = node(&[&script, &loader, &wasm, &manifest_path]);
    assert!(
        output.status.success(),
        "{}{}",
        stdout(&output),
        stderr(&output)
    );
    let report: Value = serde_json::from_str(stdout(&output).trim()).unwrap();
    assert_eq!(report["scalar"], "49");
    for name in [
        "passthrough",
        "length",
        "fill",
        "sum",
        "transfer",
        "nonexistent",
    ] {
        assert_eq!(
            report["calls"][name], "threw:unknown or unsupported function result ABI",
            "{name}"
        );
    }
    assert_eq!(report["main"], "10\n4\n4\n");
    assert_eq!(report["snapshot"]["resource_handles"], 0);
    assert_eq!(report["snapshot"]["resource_bytes"], 0);
    assert_eq!(report["snapshot"]["abi_version"], "resource-wasm-0");
    node_suite(
        &["buffer-runtime.test.mjs"],
        &[
            "private buffer binding zero initializes and checks BigInt indexing before conversion",
            "buffer move rekeys ownership without allocating or retaining the previous token",
            "DropIfLive ignores only previously issued stale tokens from the owning table",
            "resource metadata explicitly gates Buffer signatures and rejects forged callable flags",
            "noncallable Buffer exports still require exact physical Wasm signatures",
            "resource host imports reject wrong physical inputs and outputs before instantiation",
            "a resource host import cannot be aliased as a scalar public function",
            "actual compiler resource signatures cannot be relabeled to expose a raw handle",
            "embedded resource profile cannot be downgraded even when no resource imports remain",
        ],
    );
}
const TOKEN_SCRIPT: &str = r#"
import {readFile} from 'node:fs/promises';
import {pathToFileURL} from 'node:url';
const [loader, wasm, manifestPath] = process.argv.slice(2);
const {instantiatePackage} = await import(pathToFileURL(loader));
const manifest = JSON.parse(await readFile(manifestPath, 'utf8'));
const bytes = await readFile(wasm);
let out = '';
const runtime = await instantiatePackage(manifest, bytes, {output: t => out += t});
const report = {scalar: String(runtime.call('scalar', [7n])), calls: {}};
for (const name of ['passthrough', 'length', 'fill', 'sum', 'transfer', 'nonexistent']) {
  try { runtime.call(name, name === 'nonexistent' ? [] : [1n]); report.calls[name] = 'CALLED'; }
  catch (e) { report.calls[name] = 'threw:' + e.message; }
}
report.snapshot = runtime.snapshot();
runtime.call('main');
report.main = out;
runtime.dispose();
console.log(JSON.stringify(report));
"#;

/// Minimal Wasm import-section reader: (module, name) pairs, function imports only.
fn wasm_imports(bytes: &[u8]) -> Vec<(String, String)> {
    fn leb(bytes: &[u8], at: &mut usize) -> usize {
        let (mut value, mut shift) = (0usize, 0);
        loop {
            let byte = bytes[*at];
            *at += 1;
            value |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return value;
            }
            shift += 7;
        }
    }
    assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
    let mut at = 8;
    while at < bytes.len() {
        let id = bytes[at];
        at += 1;
        let size = leb(bytes, &mut at);
        if id == 2 {
            let end = at + size;
            let count = leb(bytes, &mut at);
            let mut imports = Vec::new();
            for _ in 0..count {
                let module_len = leb(bytes, &mut at);
                let module = String::from_utf8(bytes[at..at + module_len].to_vec()).unwrap();
                at += module_len;
                let name_len = leb(bytes, &mut at);
                let name = String::from_utf8(bytes[at..at + name_len].to_vec()).unwrap();
                at += name_len;
                let kind = bytes[at];
                at += 1;
                assert_eq!(kind, 0, "only function imports are expected");
                leb(bytes, &mut at); // type index
                imports.push((module, name));
            }
            assert_eq!(at, end);
            return imports;
        }
        at += size;
    }
    panic!("no import section")
}

/// Prepare the wasm fixtures that some web suites consume.
/// `web/test/buffer-runtime.test.mjs` and `worker-runtime.test.mjs` read
/// `target/wasm-tests/{resource,scalar}.*`, which `tests/wasm.rs` writes. Produce them
/// through those exact tests so no ordering between test binaries is assumed.
fn ensure_wasm_fixtures() {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = manifest_dir().join("target/wasm-tests");
    let needed = [
        "resource.web.json",
        "resource.wasm",
        "scalar.web.json",
        "scalar.wasm",
    ];
    if needed.iter().all(|name| dir.join(name).exists()) {
        return;
    }
    let out = Command::new(env!("CARGO"))
        .args(["test", "--test", "wasm", "production_", "--manifest-path"])
        .arg(manifest_dir().join("Cargo.toml"))
        .output()
        .expect("cargo must be runnable");
    assert!(out.status.success(), "{}", stderr(&out));
    for name in needed {
        assert!(
            dir.join(name).exists(),
            "tests/wasm.rs did not produce {name}"
        );
    }
}

/// Run real `web/test` files with Node's TAP reporter and require named tests to pass.
fn node_suite(files: &[&str], required: &[&str]) {
    ensure_wasm_fixtures();
    let web = Path::new(env!("CARGO_MANIFEST_DIR")).join("web");
    let mut passed: Vec<String> = Vec::new();
    // One node process per file: each suite alone is fast, whereas one combined
    // process shares heap pressure across the large DAG/transpose fixtures.
    for file in files {
        let output = Command::new("node")
            .current_dir(&web)
            .args([
                "--test",
                "--test-isolation=none",
                "--test-reporter=tap",
                "--test-timeout=600000",
            ])
            .arg(format!("test/{file}"))
            .output()
            .expect("node must be on PATH to run web/test");
        let tap = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(
            output.status.success(),
            "node --test {file} failed:\n{}\n{}",
            tap.lines()
                .filter(|l| l.trim_start().starts_with("not ok"))
                .collect::<Vec<_>>()
                .join("\n"),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !tap.lines().any(|l| l.trim_start().starts_with("not ok")),
            "{tap}"
        );
        passed.extend(
            tap.lines()
                .filter_map(|line| line.trim_start().strip_prefix("ok "))
                .filter(|rest| !rest.contains(" # SKIP"))
                .filter_map(|rest| rest.split_once(" - ").map(|(_, name)| name.to_string())),
        );
    }
    for name in required {
        assert!(
            passed.iter().any(|p| p == name),
            "required web test did not run and pass: {name}\n{passed:#?}"
        );
    }
}

// ================================================================= BUFFER-010
#[test]
fn buffer_010_production_wasm_enforces_ceilings_invalid_arguments_poison_and_worker_loading() {
    let dir = Scratch::new("buffer010");
    let program = format!(
        "{}\n{RESOURCE_ENTRIES}",
        fs::read_to_string(example("buffers.kh")).unwrap()
    );
    let source = dir.write("resource.kh", &program);
    let (wasm, manifest) = build_wasm(&dir, "resource", &source, &[]);
    let steps = serde_json::json!([
        {"label": "alloc2", "fn": "alloc", "args": [2]},
        {"label": "negative length", "fn": "alloc", "args": [-1]},
        {"label": "bytes16 alloc2", "patch": {"max_resource_bytes": 16}, "fn": "alloc", "args": [2]},
        {"label": "bytes16 alloc3", "patch": {"max_resource_bytes": 16}, "fn": "alloc", "args": [3]},
        {"label": "handles1 two", "patch": {"max_resource_handles": 1}, "fn": "two"},
        {"label": "handles2 two", "patch": {"max_resource_handles": 2}, "fn": "two"},
        {"label": "bounds", "fn": "bounds"},
        {"label": "trap after output", "fn": "trapping"},
        {"label": "zero bytes", "patch": {"max_resource_bytes": 0}, "fn": "alloc", "args": [1]},
        {"label": "huge bytes", "patch": {"max_resource_bytes": 1073741824u64}, "fn": "alloc", "args": [1]},
        {"label": "zero handles", "patch": {"max_resource_handles": 0}, "fn": "alloc", "args": [1]},
        {"label": "huge handles", "patch": {"max_resource_handles": 1048576}, "fn": "alloc", "args": [1]}
    ]);
    let results = wasm_attempts(&dir, &wasm, &manifest, steps);
    let by = |label: &str| {
        results
            .iter()
            .find(|r| r["label"] == label)
            .unwrap_or_else(|| panic!("{label}"))
    };
    let ok = |label: &str, value: &str| {
        let r = by(label);
        assert_eq!(r["first"], format!("ok:{value}"), "{label}");
        assert_eq!(r["again"], "ok", "{label}");
        assert_eq!(r["state"], "ready", "{label}");
    };
    // After a trap the instance is poisoned: later calls refuse and the private
    // table was cleared, while earlier output survives the later trap.
    let trapped = |label: &str, message: &str, output: &str| {
        let r = by(label);
        assert_eq!(r["first"], format!("threw:{message}"), "{label}");
        assert_eq!(r["again"], "threw:Wasm instance is poisoned", "{label}");
        assert_eq!(r["state"], "poisoned", "{label}");
        assert_eq!(r["out"], output, "{label}");
    };
    ok("alloc2", "2");
    ok("bytes16 alloc2", "2");
    ok("handles2 two", "2");
    trapped(
        "negative length",
        "R105: buffer length exceeds resource byte budget",
        "",
    );
    trapped(
        "bytes16 alloc3",
        "R105: buffer length exceeds resource byte budget",
        "",
    );
    trapped(
        "handles1 two",
        "R105: resource allocation budget exhausted",
        "",
    );
    trapped("bounds", "R005: buffer index is out of bounds", "");
    trapped(
        "trap after output",
        "R005: buffer index is out of bounds",
        "7\n",
    );
    // Out-of-range sidecar ceilings are rejected at load.
    for (label, message) in [
        ("zero bytes", "invalid resource byte budget"),
        ("huge bytes", "invalid resource byte budget"),
        ("zero handles", "invalid resource handle budget"),
        ("huge handles", "invalid resource handle budget"),
    ] {
        assert_eq!(
            by(label)["instantiate"],
            format!("rejected:{message}"),
            "{label}"
        );
    }
    // The example itself, the real direct binding and Node workers.
    node_suite(
        &["buffer-runtime.test.mjs", "worker-runtime.test.mjs"],
        &[
            "compiler-produced resource Wasm executes borrowed calls, moves and returned owners",
            "compiler-produced lexical and loop cleanup recover resource budgets across calls",
            "compiler-produced bounds and length traps poison entry and clear retained resources",
            "compiler-produced resource allocation enforces the manifest ceiling and immutable copy",
            "compiler-produced live-resource callback guards retain ownership and release it on failure",
            "actual Node workers load the same compiler-produced private resource binding",
            "terminal disposal releases reverse current ownership order and exposes only bounded byte sizes",
            "real compiler nested trap releases callee then terminal caller owners through production bindings",
        ],
    );
}

// ================================================================= BUFFER-009
fn build_runtime_library(dir: &Scratch) -> PathBuf {
    let lib = dir.path("libkhan_runtime.a");
    let result = Command::new("rustc")
        .arg(manifest_dir().join("runtime/native.rs"))
        .args([
            "--crate-type=staticlib",
            "--edition=2024",
            "-C",
            "panic=abort",
            "-C",
            "opt-level=1",
            "-o",
        ])
        .arg(&lib)
        .output()
        .expect("rustc must be on PATH");
    assert!(result.status.success(), "{}", stderr(&result));
    lib
}
fn c_runtime_program(dir: &Scratch, runtime: &Path, name: &str, body: &str) -> Output {
    let source = dir.write(
        &format!("{name}.c"),
        &format!(
            "#include <stdint.h>\nextern int64_t khan_buffer_new(int64_t);\nextern int64_t khan_buffer_move(int64_t);\nextern int64_t khan_buffer_len(int64_t);\nextern int64_t khan_buffer_get(int64_t,int64_t);\nextern void khan_buffer_set(int64_t,int64_t,int64_t);\nextern void khan_buffer_drop(int64_t,uint8_t);\nextern void khan_print_i64(int64_t,uint8_t);\nint main(void){{{body}}}\n"
        ),
    );
    let exe = dir.path(name);
    let built = Command::new("clang")
        .args(["-O1", "-std=c11"])
        .arg(&source)
        .arg(runtime)
        .args(["-ldl", "-lpthread", "-lm", "-o"])
        .arg(&exe)
        .output()
        .expect("clang must be available");
    assert!(built.status.success(), "{}", stderr(&built));
    Command::new(&exe).output().unwrap()
}

#[test]
fn buffer_009_source_reference_and_both_compiled_routes_agree_and_failures_are_defined() {
    let dir = Scratch::new("buffer009");
    // (name, source, expected stdout) covering borrowed mutation, ownership
    // through calls/returns, buffer+scalar results, same-owner branch phis,
    // owner-carrying loops and full-payload allocation after temporary cleanup.
    let programs: [(&str, &str, &str); 8] = [
        (
            "borrowed",
            "fn fill(inout b Buffer<i64>){b 0 7 buffer.set b 1 9 buffer.set} fn main(){2 buffer.new let b b fill b 0 buffer.get println b 1 buffer.get println}",
            "7\n9\n",
        ),
        (
            "returns",
            "fn echo(take b Buffer<i64>)->Buffer<i64>{b} fn main(){1 buffer.new let b b 0 42 buffer.set b echo let c c 0 buffer.get println}",
            "42\n",
        ),
        (
            "pair",
            "fn pair(take b Buffer<i64>)->(Buffer<i64>,i64){b 7} fn main(){1 buffer.new pair println buffer.len println}",
            "7\n1\n",
        ),
        (
            "branch-phi",
            "fn choose(take b Buffer<i64>, flag bool)->Buffer<i64>{flag if{b let c c}else{b let d d}} fn main(){1 buffer.new true choose buffer.len println 1 buffer.new false choose buffer.len println}",
            "1\n1\n",
        ),
        (
            "owner-loop",
            "word keep [Buffer<i64> i64 -- Buffer<i64>] {while{dup 0 >}{1 -} drop} fn main(){1 buffer.new 3 keep buffer.len println}",
            "1\n",
        ),
        (
            "temporaries",
            "fn length(in b Buffer<i64>)->i64{b buffer.len} fn main(){100 while{dup 0 >}{1 buffer.new length drop 1 -} drop 2097152 buffer.new buffer.len println}",
            "2097152\n",
        ),
        (
            "branch-drop",
            "fn main(){1 buffer.new let b true if{b buffer.drop}else{b buffer.drop} 2097152 buffer.new buffer.len println}",
            "2097152\n",
        ),
        (
            "example",
            &fs::read_to_string(example("buffers.kh")).unwrap(),
            "10\n4\n4\n",
        ),
    ];
    for (name, source, expected) in programs {
        let path = dir.write(&format!("{name}.kh"), source);
        let reference = khan(&[&"run", &path]);
        assert!(reference.status.success(), "{name}: {}", stderr(&reference));
        assert_eq!(stdout(&reference), expected, "{name} reference");
        for route in [Route::DirectLlvm, Route::Mlir] {
            let built = build_native(&dir, &format!("{name}-{route:?}"), &path, route, &[]);
            assert!(
                built.status.success(),
                "{name}/{route:?}: {}",
                stderr(&built)
            );
            let run = Command::new(dir.path(&format!("{name}-{route:?}")))
                .output()
                .unwrap();
            assert!(run.status.success(), "{name}/{route:?}: {}", stderr(&run));
            assert_eq!(stdout(&run), expected, "{name}/{route:?}");
        }
    }
    // Defined failures keep earlier output and report the exact code on every route.
    let failures: [(&str, &str, &str); 4] = [
        (
            "bounds",
            "fn main(){7 println 1 buffer.new let b b 5 buffer.get println}",
            "R005",
        ),
        (
            "negative",
            "fn main(){7 println -1 buffer.new drop}",
            "R105",
        ),
        (
            "overflow",
            "fn main(){7 println 9223372036854775807 buffer.new drop}",
            "R105",
        ),
        (
            "quota",
            "fn main(){7 println 2097152 buffer.new let a 1 buffer.new drop}",
            "R105",
        ),
    ];
    for (name, source, code) in failures {
        let path = dir.write(&format!("fail-{name}.kh"), source);
        let reference = khan(&[&"run", &path]);
        assert!(!reference.status.success(), "{name}");
        assert!(
            stderr(&reference).contains(code),
            "{name}: {}",
            stderr(&reference)
        );
        for route in [Route::DirectLlvm, Route::Mlir] {
            let built = build_native(&dir, &format!("fail-{name}-{route:?}"), &path, route, &[]);
            assert!(
                built.status.success(),
                "{name}/{route:?}: {}",
                stderr(&built)
            );
            let run = Command::new(dir.path(&format!("fail-{name}-{route:?}")))
                .output()
                .unwrap();
            assert!(!run.status.success(), "{name}/{route:?}");
            assert_eq!(
                stdout(&run),
                "7\n",
                "{name}/{route:?}: earlier output survives"
            );
            assert!(
                stderr(&run).contains(code),
                "{name}/{route:?}: {}",
                stderr(&run)
            );
        }
    }
    // Standalone runtime ABI: all 4,096 slot indices, slot reuse and side-effect-free rejection.
    let runtime = build_runtime_library(&dir);
    let all_slots = c_runtime_program(
        &dir,
        &runtime,
        "slots",
        "int64_t h[4096];int seen[4096]={0};\
         for(int i=0;i<4096;i++){h[i]=khan_buffer_new(0);if(h[i]<=0)return 2;seen[h[i]&4095]++;}\
         for(int i=0;i<4096;i++)if(seen[i]!=1)return 3;\
         khan_print_i64(khan_buffer_len(h[4095]),1);\
         for(int i=0;i<4096;i++)khan_buffer_drop(h[i],0);\
         for(int i=0;i<4096;i++){int64_t f=khan_buffer_new(1);if(f==h[i])return 4;khan_buffer_set(f,0,i);khan_buffer_drop(h[i],1);if(khan_buffer_get(f,0)!=i)return 5;h[i]=f;}\
         for(int i=0;i<4096;i++)khan_buffer_drop(h[i],0);\
         khan_print_i64(1,1);return 0;",
    );
    assert!(all_slots.status.success(), "{all_slots:?}");
    assert_eq!(stdout(&all_slots), "0\n1\n");
    let overfull = c_runtime_program(
        &dir,
        &runtime,
        "overfull",
        "int64_t keep=khan_buffer_new(2);khan_buffer_set(keep,1,99);\
         for(int i=0;i<4095;i++)khan_buffer_new(0);khan_print_i64(khan_buffer_get(keep,1),1);khan_buffer_new(0);return 0;",
    );
    assert!(!overfull.status.success());
    assert_eq!(stdout(&overfull), "99\n");
    assert!(stderr(&overfull).contains("R105"), "{}", stderr(&overfull));
    let rejected_alloc = c_runtime_program(
        &dir,
        &runtime,
        "rejected-alloc",
        "int64_t keep=khan_buffer_new(2);khan_buffer_set(keep,1,99);khan_print_i64(khan_buffer_get(keep,1),1);khan_buffer_new(2097152);return 0;",
    );
    assert!(!rejected_alloc.status.success());
    assert_eq!(stdout(&rejected_alloc), "99\n");
    assert!(stderr(&rejected_alloc).contains("R105"));
}

// ===================================================================== KIR
fn lower_source(source: &str, profile: LanguageProfile) -> kir::VerifiedProgram {
    let checked = khan::compile_with_profile(source, &Limits::default(), profile).unwrap();
    kir::lower(&checked).unwrap()
}
fn instruction_kinds(program: &Program) -> std::collections::BTreeSet<String> {
    let mut kinds = std::collections::BTreeSet::new();
    for function in &program.functions {
        for block in &function.blocks {
            for instruction in &block.instructions {
                let text = format!("{:?}", instruction.kind);
                kinds.insert(text.split([' ', '{', '(']).next().unwrap().to_string());
            }
        }
    }
    kinds
}
fn run_reference(path: &Path, profile: &str) -> String {
    let result = khan(&[&"run", &path, &"--language-profile", &profile]);
    assert!(result.status.success(), "{}", stderr(&result));
    stdout(&result)
}
const WASM_MAIN: &str = r#"
import {readFile} from 'node:fs/promises';
import {pathToFileURL} from 'node:url';
const [loader, wasm, manifestPath] = process.argv.slice(2);
const {instantiatePackage} = await import(pathToFileURL(loader));
const manifest = JSON.parse(await readFile(manifestPath, 'utf8'));
let out = '';
const runtime = await instantiatePackage(manifest, await readFile(wasm), {output: t => out += t});
runtime.call('main');
process.stdout.write(out);
runtime.dispose();
"#;
fn run_wasm_main(dir: &Scratch, wasm: &Path, manifest: &Path) -> String {
    let script = dir.write("main.mjs", WASM_MAIN);
    let loader = manifest_dir().join("web/wasm-runtime.mjs");
    let output = node(&[&script, &loader, &wasm, &manifest]);
    assert!(output.status.success(), "{}", stderr(&output));
    stdout(&output)
}

// ================================================================= KIR-001
#[test]
fn kir_001_nominal_copy_records_flow_through_reference_native_llvm_and_internal_wasm_schema2() {
    let dir = Scratch::new("kir001");
    let source = example("records.kh");
    let profile = "data-types-experiment-0";
    // KIR carries RecordConstruct and RecordField over a defined nominal type.
    let verified = lower_source(
        &fs::read_to_string(&source).unwrap(),
        LanguageProfile::DataTypesExperiment0,
    );
    let kinds = instruction_kinds(verified.program());
    assert!(
        kinds.contains("RecordConstruct") && kinds.contains("RecordField"),
        "{kinds:?}"
    );
    assert_eq!(
        verified.program().types.types.len(),
        7,
        "six primitives plus Point"
    );
    // Reference, native LLVM and Wasm schema 2 all print 2.
    assert_eq!(run_reference(&source, profile), "2\n");
    let built = build_native(
        &dir,
        "records-native",
        &source,
        Route::DirectLlvm,
        &["--language-profile", profile],
    );
    assert!(built.status.success(), "{}", stderr(&built));
    assert_eq!(
        stdout(&Command::new(dir.path("records-native")).output().unwrap()),
        "2\n"
    );
    let (wasm, manifest_path) =
        build_wasm(&dir, "records", &source, &["--language-profile", profile]);
    let manifest = json(&manifest_path);
    assert_eq!(manifest["schema_version"], 2);
    assert_eq!(manifest["abi_version"], "copy-records-wasm-0");
    assert_eq!(manifest["language_profile"], profile);
    assert_eq!(run_wasm_main(&dir, &wasm, &manifest_path), "2\n");
    // The MLIR route rejects the data profile before emission.
    let mlir = khan(&[
        &"inspect",
        &source,
        &"--language-profile",
        &profile,
        &"--mlir",
    ]);
    assert_eq!(mlir.status.code(), Some(1));
    assert!(
        stderr(&mlir).contains("B008: MLIR emission does not yet admit nominal data descriptors")
    );
    // The default (legacy) profile does not admit the record declaration at all.
    let legacy = khan(&[&"run", &source]);
    assert_eq!(legacy.status.code(), Some(1));
    assert!(stderr(&legacy).contains("E0100: expected fn or word declaration"));
}

// ================================================================= KIR-002
#[test]
fn kir_002_raw_programs_own_validated_type_tables_and_every_defined_reference_is_checked() {
    let source = fs::read_to_string(example("records.kh")).unwrap();
    let program = lower_source(&source, LanguageProfile::DataTypesExperiment0).into_program();
    // The honest table verifies.
    kir::verify(program.clone(), &VerificationLimits::default()).unwrap();
    let rejected = |program: Program| {
        let error = kir::verify(program, &VerificationLimits::default()).unwrap_err();
        (error.code, error.message)
    };
    // An instruction whose output type disagrees with the defined reference.
    let mut mutated = program.clone();
    let mut changed = 0;
    for function in &mut mutated.functions {
        for block in &mut function.blocks {
            for instruction in &mut block.instructions {
                if let InstructionKind::RecordConstruct { output, .. } = &mut instruction.kind {
                    output.ty = Type::I64.into();
                    changed += 1;
                }
            }
        }
    }
    assert_eq!(changed, 1);
    assert_eq!(
        rejected(mutated),
        ("K006", "KIR operation type/interface mismatch".to_string())
    );
    // A table that no longer contains the defined entry (legacy table, truncated table).
    let mut legacy_table = program.clone();
    legacy_table.types = RawTypeTable::legacy();
    assert_eq!(
        rejected(legacy_table),
        ("K006", "type 6 has invalid reference 6".to_string())
    );
    let mut truncated = program.clone();
    truncated.types.types.truncate(5);
    assert_eq!(
        rejected(truncated),
        ("K006", "type 6 has invalid reference 6".to_string())
    );
    // A descriptor in a program whose profile does not admit it.
    let scalar = lower_source("fn main() { 1 println }", LanguageProfile::Legacy).into_program();
    let mut with_text = scalar.clone();
    with_text
        .types
        .types
        .push(khan::type_context::TypeDefinition::OwnedText);
    assert_eq!(
        rejected(with_text),
        (
            "K006",
            "Text/Bytes descriptors require the text-bytes experiment".to_string()
        )
    );
    // The type-table budget is part of verification: exhausting it is K900.
    let mut tight = VerificationLimits {
        max_metadata_bytes: 20,
        ..VerificationLimits::default()
    };
    let error = kir::verify(program.clone(), &tight).unwrap_err();
    assert_eq!(error.code, "K900");
    assert!(
        error
            .message
            .contains("ground type context metadata budget exceeded"),
        "{}",
        error.message
    );
    tight.max_metadata_bytes = 0;
    assert_eq!(kir::verify(program, &tight).unwrap_err().code, "K900");
}

// ================================================================= KIR-003 / KIR-012
#[test]
fn kir_003_and_012_profile_matrix_executes_through_reference_and_only_admitted_profiles_have_native_and_wasm()
 {
    let dir = Scratch::new("kir003");
    let partial = dir.write(
        "partial.kh",
        "record R { data Buffer<i64>, marker i64 }\nfn main() effects [allocation trap host-io] {\n    1 buffer.new 77 record.new R let parent\n    parent field.take R marker println\n    99 parent field.init R marker\n    2 buffer.new parent field.replace R data\n    parent field.get R marker println\n    parent field.with R data in { buffer.len println }\n}\n",
    );
    // (file, profile, reference stdout, expected KIR instruction kinds)
    let admitted: [(PathBuf, &str, &str, &[&str]); 3] = [
        (
            example("owning-records.kh"),
            "data-types-experiment-0",
            "7\n99\n",
            &[
                "OwnerRecordConstruct",
                "OwnerMove",
                "OwnerDrop",
                "FieldProjectBegin",
                "FieldProjectEnd",
                "OwnerRecordField",
            ],
        ),
        (
            partial,
            "data-types-experiment-0",
            "77\n99\n2\n",
            &[
                "OwnerFieldTake",
                "OwnerFieldInit",
                "OwnerFieldReplace",
                "OwnerMove",
                "OwnerDrop",
            ],
        ),
        (
            example("text-bytes.kh"),
            "text-bytes-experiment-0",
            "9\n4\n128512\n😀\nİ\n",
            &["OctetLiteral", "OctetOperation", "OwnerMove", "OwnerDrop"],
        ),
    ];
    for (path, profile, expected, kinds) in &admitted {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let source = fs::read_to_string(path).unwrap();
        let profile_enum = match *profile {
            "data-types-experiment-0" => LanguageProfile::DataTypesExperiment0,
            _ => LanguageProfile::TextBytesExperiment0,
        };
        let verified = lower_source(&source, profile_enum);
        let found = instruction_kinds(verified.program());
        for kind in *kinds {
            assert!(
                found.contains(*kind),
                "{name}: {kind} missing from {found:?}"
            );
        }
        assert_eq!(run_reference(path, profile), *expected, "{name} reference");
        // Owning records, partial fields and Text/Bytes have native LLVM and internal Wasm contracts.
        let native = build_native(
            &dir,
            &format!("{name}-native"),
            path,
            Route::DirectLlvm,
            &["--language-profile", profile],
        );
        assert!(native.status.success(), "{name}: {}", stderr(&native));
        assert_eq!(
            stdout(
                &Command::new(dir.path(&format!("{name}-native")))
                    .output()
                    .unwrap()
            ),
            *expected,
            "{name} native"
        );
        let (wasm, manifest) = build_wasm(&dir, &name, path, &["--language-profile", profile]);
        assert_eq!(
            run_wasm_main(&dir, &wasm, &manifest),
            *expected,
            "{name} wasm"
        );
        // MLIR rejects these data profiles instead of lowering them.
        let mlir = khan(&[&"inspect", path, &"--language-profile", profile, &"--mlir"]);
        assert_eq!(mlir.status.code(), Some(1), "{name}");
        assert!(
            stderr(&mlir)
                .contains("B008: MLIR emission does not yet admit nominal data descriptors")
                || stderr(&mlir)
                    .contains("TX900: text-bytes profile requires a new MLIR storage contract"),
            "{name}: {}",
            stderr(&mlir)
        );
    }
    // Active variants and lexical views execute through the reference runtime only.
    let variants = example("text-variants.kh");
    let views = example("text-views.kh");
    assert_eq!(
        run_reference(&variants, "text-variants-experiment-0"),
        "42\n"
    );
    assert_eq!(run_reference(&views, "text-views-experiment-0"), "8\n");
    let found = instruction_kinds(
        lower_source(
            &fs::read_to_string(&variants).unwrap(),
            LanguageProfile::TextVariantsExperiment0,
        )
        .program(),
    );
    for kind in [
        "VariantConstruct",
        "VariantPayload",
        "OctetLiteral",
        "OwnerRecordConstruct",
    ] {
        assert!(found.contains(kind), "{kind} in {found:?}");
    }
    let found = instruction_kinds(
        lower_source(
            &fs::read_to_string(&views).unwrap(),
            LanguageProfile::TextViewsExperiment0,
        )
        .program(),
    );
    for kind in [
        "OctetProjectBegin",
        "OctetProjectEnd",
        "OctetLiteral",
        "OctetOperation",
    ] {
        assert!(found.contains(kind), "{kind} in {found:?}");
    }
    for (path, profile, native_message, wasm_message) in [
        (
            &variants,
            "text-variants-experiment-0",
            "B001: active-variants-reference-v1 requires a distinct reviewed native/Wasm tag and payload storage contract",
            "TX900 at 0..0: Text/Bytes Wasm requires the exact text-bytes profile",
        ),
        (
            &views,
            "text-views-experiment-0",
            "TX900: lexical octet views have no admitted native/Wasm contract",
            "TX900 at 0..0: Text/Bytes Wasm requires the exact text-bytes profile",
        ),
    ] {
        let native = build_native(
            &dir,
            "no-native",
            path,
            Route::DirectLlvm,
            &["--language-profile", profile],
        );
        assert_eq!(native.status.code(), Some(1));
        assert!(
            stderr(&native).contains(native_message),
            "{}",
            stderr(&native)
        );
        let wasm = dir.path("no.wasm");
        let result = khan(&[
            &"build",
            path,
            &"--language-profile",
            &profile,
            &"--target",
            &"wasm32-web",
            &"-o",
            &wasm,
        ]);
        assert_eq!(result.status.code(), Some(1));
        assert!(
            stderr(&result).contains(wasm_message),
            "{}",
            stderr(&result)
        );
        assert!(!wasm.exists());
        assert!(!dir.path("no-native").exists());
    }
    // Borrowed returned loans introduce view instructions in KIR (KIR-012 view profile).
    let loans = lower_source(
        &fs::read_to_string(example("returned-loans.kh")).unwrap(),
        LanguageProfile::ReturnedLoansExperiment0,
    );
    let found = instruction_kinds(loans.program());
    for kind in [
        "ViewBorrow",
        "ViewMove",
        "ViewEnd",
        "BufferNew",
        "BufferMove",
    ] {
        assert!(found.contains(kind), "{kind} in {found:?}");
    }
}

// ================================================================= KIR-010
#[test]
fn kir_010_context_local_ids_survive_cloning_and_are_rejected_after_independent_reverification() {
    let source = fs::read_to_string(example("records.kh")).unwrap();
    let verified = lower_source(&source, LanguageProfile::DataTypesExperiment0);
    let context = verified.type_context().clone();
    let id = context.type_id(6).unwrap();
    assert_eq!(context.ground_type_of(&id), Ok(Type::Defined(6)));
    // Cloning the certificate preserves the context identity.
    let cloned = verified.clone();
    assert_eq!(
        cloned.type_context().ground_type_of(&id),
        Ok(Type::Defined(6))
    );
    assert_eq!(cloned.type_context(), &context);
    // Independent raw reverification creates a fresh context; the old ID is foreign.
    let reverified = kir::verify(
        verified.clone().into_program(),
        &VerificationLimits::default(),
    )
    .unwrap();
    assert_eq!(
        reverified.type_context().ground_type_of(&id),
        Err(TypeContextError::ForeignTypeId)
    );
    assert_eq!(
        reverified.type_context().ground_type(6),
        Ok(Type::Defined(6))
    );
    // The primitive capability contract comes from the immutable context.
    for ty in [Type::I64, Type::I32, Type::Bool, Type::F32, Type::F64] {
        assert!(context.capabilities_of(ty).unwrap().copy, "{ty:?}");
    }
    assert!(!context.capabilities_of(Type::BufferI64).unwrap().copy);
    // A descriptor table alone cannot admit executable types or grant scalar
    // operations: the same program relabelled with another profile is rejected, and a
    // scalar Add over record values is a type/interface mismatch.
    let mut relabelled = verified.program().clone();
    relabelled.profile = LanguageProfile::Legacy;
    let error = kir::verify(relabelled, &VerificationLimits::default()).unwrap_err();
    assert_eq!(
        (error.code, error.message.as_str()),
        (
            "K006",
            "defined executable types require data-types-experiment-0"
        )
    );
    let mut forged = verified.program().clone();
    let record = forged
        .functions
        .iter()
        .flat_map(|f| f.blocks.iter().flat_map(|b| b.instructions.iter()))
        .find_map(|i| match &i.kind {
            InstructionKind::RecordConstruct { output, .. } => Some(*output),
            _ => None,
        })
        .unwrap();
    'insert: for function in &mut forged.functions {
        for block in &mut function.blocks {
            if let Some(at) = block
                .instructions
                .iter()
                .position(|i| matches!(i.kind, InstructionKind::RecordConstruct { .. }))
            {
                block.instructions.insert(
                    at + 1,
                    Instruction {
                        kind: InstructionKind::Binary {
                            output: kir::Value {
                                id: kir::ValueId(77),
                                ty: record.ty,
                            },
                            op: kir::BinaryOp::Add,
                            left: record,
                            right: record,
                        },
                        span: Default::default(),
                    },
                );
                break 'insert;
            }
        }
    }
    let error = kir::verify(forged, &VerificationLimits::default()).unwrap_err();
    assert_eq!(
        (error.code, error.message.as_str()),
        ("K006", "KIR operation type/interface mismatch")
    );
}

// ================================================================= KIR-020
#[test]
fn kir_020_source_interface_table_is_complete_charged_and_effects_are_derived_independently() {
    let source = "fn choose(flag bool) -> i64 effects [trap] { flag if { trap } else { 42 } }\nfn main() effects [trap host-io] { true choose println }";
    let verified = lower_source(source, LanguageProfile::RowEffectsExperiment0);
    let program = verified.program().clone();
    // One row per function: origin, optional effect upper bound, export policy.
    assert_eq!(program.source_interfaces.len(), program.functions.len());
    for (name, interface) in &program.source_interfaces {
        assert_eq!(
            interface.signature_origin,
            ast::SignatureOrigin::Explicit,
            "{name}"
        );
        assert!(interface.declared_effects.is_some(), "{name}");
        assert!(interface.export_allowed, "{name}");
    }
    kir::verify(program.clone(), &VerificationLimits::default()).unwrap();
    let rejected = |program: Program| {
        let error = kir::verify(program, &VerificationLimits::default()).unwrap_err();
        (error.code, error.message)
    };
    // Missing or extra rows are incomplete provenance.
    let mut missing = program.clone();
    missing.source_interfaces.remove("main");
    assert_eq!(rejected(missing).0, "K001");
    let mut extra = program.clone();
    let row = extra.source_interfaces["main"].clone();
    extra.source_interfaces.insert("ghost".into(), row);
    assert_eq!(
        rejected(extra),
        (
            "K001",
            "experimental KIR requires complete source-interface provenance".to_string()
        )
    );
    // Legacy KIR must carry an empty table; an experimental one cannot omit it.
    let mut legacy = program.clone();
    legacy.profile = LanguageProfile::Legacy;
    assert_eq!(rejected(legacy).0, "K001");
    let mut empty = program.clone();
    empty.source_interfaces.clear();
    assert_eq!(rejected(empty).0, "K001");
    let legacy_program =
        lower_source("fn main() { 1 println }", LanguageProfile::Legacy).into_program();
    assert!(legacy_program.source_interfaces.is_empty());
    let mut legacy_with_table = legacy_program;
    legacy_with_table
        .source_interfaces
        .insert("main".into(), program.source_interfaces["main"].clone());
    assert_eq!(
        rejected(legacy_with_table),
        (
            "K001",
            "legacy KIR cannot carry experimental source interfaces".to_string()
        )
    );
    // Understated declarations are rejected from the independently derived effects.
    let mut understated = program.clone();
    understated
        .source_interfaces
        .get_mut("choose")
        .unwrap()
        .declared_effects = Some(khan::effects::EffectSet::empty());
    assert_eq!(
        rejected(understated),
        (
            "EF002",
            "choose body effects exceed its declared upper bound".to_string()
        )
    );
    // Specialized signatures require the generic profile, a declared bound and a private export mask.
    let mut specialized = program.clone();
    specialized
        .source_interfaces
        .get_mut("choose")
        .unwrap()
        .signature_origin = ast::SignatureOrigin::Specialized;
    assert_eq!(rejected(specialized).0, "K001");
    // Explicit declared-effect interfaces are export eligible; an unknown name never is.
    assert!(verified.export_eligible("main") && verified.export_eligible("choose"));
    assert!(!verified.export_eligible("ghost"));
}

// ================================================================= KIR-021
#[test]
fn kir_021_explicit_trap_has_no_operands_or_edges_keeps_its_span_and_dead_paths_allocate_nothing() {
    let source = "fn choose(flag bool) -> i64 effects [trap] { flag if { trap } else { 42 } }\nfn both(flag bool) -> i64 effects [trap] { flag if { trap } else { trap } }\nfn consume(take b Buffer<i64>) effects [] {}\nfn owner() effects [allocation trap] { 1 buffer.new let b trap b consume }\nfn dead_loop() -> i64 effects [trap] { trap while { true } { } 5 }\nfn main() effects [allocation trap host-io] { false choose println true choose println }";
    let verified = lower_source(source, LanguageProfile::RowEffectsExperiment0);
    let program = verified.program();
    let function = |name: &str| program.functions.iter().find(|f| f.name == name).unwrap();
    let trap_spans = |name: &str| -> Vec<(usize, usize)> {
        function(name)
            .blocks
            .iter()
            .filter_map(|b| match &b.terminator {
                Terminator::Trap { span } => Some((span.start, span.end)),
                _ => None,
            })
            .collect()
    };
    // Each trap keeps the byte span of the written `trap` word.
    let choose_start = source.find("fn choose(").unwrap();
    let first_trap = choose_start + source[choose_start..].find("{ trap }").unwrap() + 2;
    assert_eq!(trap_spans("choose"), vec![(first_trap, first_trap + 4)]);
    assert_eq!(trap_spans("both").len(), 2);
    for (start, end) in trap_spans("both") {
        assert_eq!(&source[start..end], "trap");
    }
    // Trap has no operands and no CFG edges: the terminator's successor list is empty
    // and no join block (block argument) is fabricated for two terminal arms.
    for name in ["choose", "both", "owner", "dead_loop"] {
        for block in &function(name).blocks {
            if let Terminator::Trap { .. } = block.terminator {
                assert!(block.terminator.edges().is_empty(), "{name}");
            }
        }
    }
    assert_eq!(
        function("both").blocks.len(),
        3,
        "entry plus two terminal arms, no join"
    );
    assert!(
        function("both")
            .blocks
            .iter()
            .all(|b| b.parameters.is_empty() || b.id == function("both").blocks[0].id)
    );
    // A terminal loop condition produces no executable body or normal exit.
    assert_eq!(function("dead_loop").blocks.len(), 1);
    assert!(matches!(
        function("dead_loop").blocks[0].terminator,
        Terminator::Trap { .. }
    ));
    assert!(function("dead_loop").blocks[0].instructions.is_empty());
    // Cleanup of a live owner is emitted and checked before the terminal exit.
    let owner = function("owner");
    assert_eq!(owner.blocks.len(), 1);
    let kinds: Vec<String> = owner.blocks[0]
        .instructions
        .iter()
        .map(|i: &Instruction| {
            format!("{:?}", i.kind)
                .split([' ', '{'])
                .next()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(kinds, ["Constant", "BufferNew", "BufferMove", "BufferDrop"]);
    assert!(matches!(
        owner.blocks[0].terminator,
        Terminator::Trap { .. }
    ));
    // Reference behavior: the live arm returns, the trapping arm reports R012.
    let dir = Scratch::new("kir021");
    let path = dir.write("trap.kh", source);
    let run = khan(&[
        &"run",
        &path,
        &"--language-profile",
        &"row-effects-experiment-0",
    ]);
    assert_eq!(run.status.code(), Some(1));
    assert_eq!(stdout(&run), "42\n");
    assert!(
        stderr(&run).contains("R012: explicit trap"),
        "{}",
        stderr(&run)
    );
    // A malformed trap span is a verification error, not a certificate.
    let mut broken = program.clone();
    for f in &mut broken.functions {
        for block in &mut f.blocks {
            if let Terminator::Trap { span } = &mut block.terminator {
                span.start = 9;
                span.end = 3;
            }
        }
    }
    let error = kir::verify(broken, &VerificationLimits::default()).unwrap_err();
    assert_eq!(
        (error.code, error.message.as_str()),
        ("K001", "invalid trap source span")
    );
    // The legacy profile retains the ordinary word interpretation: trap is not a terminator.
    let mut legacy = program.clone();
    legacy.profile = LanguageProfile::Legacy;
    legacy.source_interfaces.clear();
    assert_eq!(
        kir::verify(legacy, &VerificationLimits::default())
            .unwrap_err()
            .message,
        "trap requires an experimental language profile"
    );
}

// ============================================================== ADR-K007-AC01
#[test]
fn adr_k007_ac01_every_ir_stage_is_verified_and_differentially_agrees_with_the_reference_runtime() {
    let dir = Scratch::new("k007ac01");
    let mut seed = 0x4b37_u64;
    for case in 0..5 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let input = (seed >> 33) as i32 as i64;
        let multiplier = ((seed >> 8) % 11) as i64 - 5;
        let offset = (seed % 23) as i64 - 11;
        let source = format!(
            "fn transform(x i64) -> i64 {{ x {multiplier} * {offset} + }} fn main() {{ {input} transform dup 0 < if {{ neg }} else {{ 3 + }} println 0 while {{ dup 7 < }} {{ 1 + }} println 1 buffer.new let b b 0 {input} buffer.set b 0 buffer.get println }}"
        );
        let number = input.wrapping_mul(multiplier).wrapping_add(offset);
        let number = if number < 0 {
            number.wrapping_neg()
        } else {
            number.wrapping_add(3)
        };
        let expected = format!("{number}\n7\n{input}\n");
        // Stage 1: lowering yields a verified certificate; re-verifying the raw
        // program independently succeeds; constant folding yields a second verified program.
        let checked = khan::compile(&source).unwrap();
        let lowered = kir::lower(&checked).unwrap();
        let raw = lowered.clone().into_program();
        kir::verify(raw, &VerificationLimits::default()).unwrap();
        let folded = kir::fold_constants(&lowered).unwrap();
        kir::verify(folded.program().clone(), &VerificationLimits::default()).unwrap();
        // Stage 2: the reference runtime, direct LLVM and the MLIR route all agree with
        // the independent arithmetic oracle.
        let path = dir.write(&format!("case{case}.kh"), &source);
        let reference = khan(&[&"run", &path]);
        assert!(
            reference.status.success(),
            "case {case}: {}",
            stderr(&reference)
        );
        assert_eq!(stdout(&reference), expected, "case {case} reference");
        for route in [Route::DirectLlvm, Route::Mlir] {
            let name = format!("case{case}-{route:?}");
            let built = build_native(&dir, &name, &path, route, &[]);
            assert!(
                built.status.success(),
                "case {case}/{route:?}: {}",
                stderr(&built)
            );
            assert_eq!(
                stdout(&Command::new(dir.path(&name)).output().unwrap()),
                expected,
                "case {case}/{route:?}"
            );
        }
    }
    // Structural verifiers reject mutated IR at the pass boundary: an undefined value.
    let program = kir::lower(&khan::compile("fn main() { 1 2 + println }").unwrap())
        .unwrap()
        .into_program();
    let mut broken = program.clone();
    for instruction in &mut broken.functions[0].blocks[0].instructions {
        if let InstructionKind::Binary { left, .. } = &mut instruction.kind {
            left.id = kir::ValueId(9999);
        }
    }
    assert!(kir::verify(broken, &VerificationLimits::default()).is_err());
}

// ============================================ MLIR bool constants (MLIR-010)
#[test]
fn mlir_bool_constants_and_not_are_accepted_by_the_real_parser_and_match_the_reference() {
    let dir = Scratch::new("mlirbool");
    let source = dir.write(
        "bool.kh",
        "fn flip(x bool) -> bool { x not } fn main() { true println false println true flip println false flip println 1 2 < println true false or println }",
    );
    let expected = "true\nfalse\nfalse\ntrue\ntrue\ntrue\n";
    let reference = khan(&[&"run", &source]);
    assert!(reference.status.success(), "{}", stderr(&reference));
    assert_eq!(stdout(&reference), expected);
    // The emitted text uses MLIR's bare i1 constant form, never `: i1`.
    let emitted = dir.path("bool.mlir");
    assert!(
        khan(&[&"build", &source, &"--emit", &"mlir", &"-o", &emitted])
            .status
            .success()
    );
    let text = fs::read_to_string(&emitted).unwrap();
    assert!(
        text.contains("= arith.constant true\n") && text.contains("= arith.constant false\n"),
        "{text}"
    );
    assert!(
        !text.contains("arith.constant true : i1") && !text.contains("arith.constant false : i1"),
        "{text}"
    );
    // The real mlir-opt/mlir-translate toolchain parses, lowers, links and runs it.
    let built = build_native(&dir, "bool-mlir", &source, Route::Mlir, &[]);
    assert!(built.status.success(), "{}", stderr(&built));
    assert_eq!(
        stdout(&Command::new(dir.path("bool-mlir")).output().unwrap()),
        expected
    );
}
