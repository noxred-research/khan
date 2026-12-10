#![cfg(unix)]
#[path = "common/exec_fixture.rs"]
mod exec_fixture;
use khan::{Limits, check, compile, native};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

const SOURCE: &str = "# λ original UTF-8 source\nfn square(x i64) -> i64 {\n  x\u{2003}x * let squared\n  squared let alias\n  alias identity\n}\nfn identity(value i64) -> i64 { value }\nfn main() {\n  12 square\n  12 square\n  + println\n}\n";

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/native-debug-tests");
        fs::create_dir_all(&root).unwrap();
        let path = root.join(format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(fs::canonicalize(path).unwrap())
    }
    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ResultOutput {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}
fn terminate(child: &mut std::process::Child) {
    #[cfg(target_os = "linux")]
    {
        // GDB can give its inferior a distinct process group. Capture only this
        // child's /proc descendant chain; do not scan or signal unrelated PIDs.
        let mut pending = vec![child.id()];
        let mut descendants = Vec::new();
        while let Some(pid) = pending.pop() {
            let path = format!("/proc/{pid}/task/{pid}/children");
            let mut text = String::new();
            if let Ok(file) = fs::File::open(path) {
                let _ = file.take(8192).read_to_string(&mut text);
                for pid in text
                    .split_whitespace()
                    .filter_map(|pid| pid.parse::<u32>().ok())
                {
                    if pid > 1 && descendants.len() < 128 && !descendants.contains(&pid) {
                        descendants.push(pid);
                        pending.push(pid);
                    }
                }
            }
        }
        for pid in descendants.into_iter().rev() {
            unsafe {
                libc::kill(pid as i32, libc::SIGKILL);
            }
        }
        // Let GDB/tool parents reap their own killed inferior/compiler first.
        let grace = Instant::now() + Duration::from_secs(1);
        while Instant::now() < grace {
            if child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}
fn read_bounded(path: &Path) -> String {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .unwrap()
        .take(1_048_577)
        .read_to_end(&mut bytes)
        .unwrap();
    assert!(bytes.len() <= 1_048_576, "test tool output budget exceeded");
    String::from_utf8_lossy(&bytes).into_owned()
}
fn run(command: &mut Command, directory: &Directory, stage: &str) -> ResultOutput {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let stdout = directory.join(&format!("stdout-{n}"));
    let stderr = directory.join(&format!("stderr-{n}"));
    // Bound actual processes, including GDB's fixed nonforking inferior.
    command
        .current_dir(&directory.0)
        .process_group(0)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(fs::File::create(&stdout).unwrap())
        .stderr(fs::File::create(&stderr).unwrap());
    let mut child = command
        .spawn()
        .unwrap_or_else(|e| panic!("{stage} prerequisite/start: {e}"));
    let deadline = Instant::now() + Duration::from_secs(90);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(error) => {
                terminate(&mut child);
                panic!("{stage} wait failed: {error}");
            }
        }
        if Instant::now() >= deadline {
            terminate(&mut child);
            panic!("{stage} timed out; descendants/group killed and spawned child reaped");
        }
        if [&stdout, &stderr]
            .iter()
            .any(|path| fs::metadata(path).unwrap().len() > 1_048_576)
        {
            terminate(&mut child);
            panic!("{stage} tool output budget exceeded; child terminated and reaped");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    ResultOutput {
        status,
        stdout: read_bounded(&stdout),
        stderr: read_bounded(&stderr),
    }
}
fn success(command: &mut Command, directory: &Directory, stage: &str) -> ResultOutput {
    let output = run(command, directory, stage);
    assert!(
        output.status.success(),
        "{stage}: {}\n{}",
        output.stdout,
        output.stderr
    );
    output
}
fn cli(source: &Path, output: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_khan"));
    command
        .arg("build")
        .arg(source)
        .args([
            "--experimental-llvm",
            "--native-debug",
            "scalar-dwarf-native-v1",
            "-o",
        ])
        .arg(output);
    command
}

#[test]
fn original_witness_is_required_and_raw_ast_rechecking_drops_debug_authority() {
    let checked = compile(SOURCE).unwrap();
    assert_eq!(
        native::emit_debug_llvm(&checked, "main", &SOURCE.replace("12", "13"), "fixture.kh")
            .unwrap_err()
            .code,
        "ND001"
    );
    let raw_checked = check::check(checked.program().clone(), &Limits::default()).unwrap();
    assert_eq!(
        native::emit_debug_llvm(&raw_checked, "main", SOURCE, "fixture.kh")
            .unwrap_err()
            .code,
        "ND001"
    );
    for basename in [
        "",
        "/host/fixture.kh",
        "../fixture.kh",
        ".",
        "..",
        "fixture\n.kh",
    ] {
        assert_eq!(
            native::emit_debug_llvm(&checked, "main", SOURCE, basename)
                .unwrap_err()
                .code,
            "ND001"
        );
    }
    assert_eq!(
        native::emit_debug_llvm(&checked, "main", SOURCE, &"a".repeat(256))
            .unwrap_err()
            .code,
        "ND001"
    );
    let root = "module app; use math as m; fn main() { 12 m.square println }";
    let sources = [
        khan::modules::ModuleSource {
            id: "app".into(),
            name: "app".into(),
            text: root.into(),
            imports: [("math".into(), "math".into())].into(),
        },
        khan::modules::ModuleSource {
            id: "math".into(),
            name: "math".into(),
            text: "module math; pub fn square(x i64) -> i64 { x x * }".into(),
            imports: Default::default(),
        },
    ];
    let package = khan::modules::compile_package("app", &sources, &Default::default()).unwrap();
    assert_eq!(
        native::emit_debug_llvm(package.program(), "main", root, "app.kh")
            .unwrap_err()
            .code,
        "ND001"
    );
}

#[test]
fn resources_foreign_sources_profiles_and_budget_exhaustion_are_rejected() {
    let resource = "fn main() { 2 buffer.new buffer.drop }";
    let checked = compile(resource).unwrap();
    assert_eq!(
        native::emit_debug_llvm(&checked, "main", resource, "resource.kh")
            .unwrap_err()
            .code,
        "ND001"
    );
    let foreign = "extern c fn twice(x i64) -> i64; fn main() { 12 unsafe.call twice println }";
    let checked = compile(foreign).unwrap();
    assert_eq!(
        native::emit_debug_llvm(&checked, "main", foreign, "foreign.kh")
            .unwrap_err()
            .code,
        "ND001"
    );
    let profiled = khan::compile_with_profile(
        "fn main() effects [] {}",
        &Limits::default(),
        check::LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap();
    assert_eq!(
        native::emit_debug_llvm(&profiled, "main", "fn main() effects [] {}", "profile.kh")
            .unwrap_err()
            .code,
        "ND001"
    );
    let source = "\n".repeat(131_072) + "fn main() {}";
    let checked = compile(&source).unwrap();
    assert_eq!(
        native::emit_debug_llvm(&checked, "main", &source, "lines.kh")
            .unwrap_err()
            .code,
        "ND900"
    );
}

#[test]
fn multi_output_debug_abi_is_rejected_without_changing_plain_native_emission() {
    let directory = Directory::new();
    let source_text =
        "fn pair(x i64) -> (i64, bool) { x true } fn main() { 12 pair println println }";
    let checked = compile(source_text).unwrap();
    let refused = native::emit_debug_llvm(&checked, "main", source_text, "pair.kh").unwrap_err();
    assert_eq!(refused.code, "ND001");
    assert!(refused.message.contains("zero or one scalar return"));
    let source = directory.join("pair.kh");
    let plain_ir = directory.join("plain-pair.ll");
    let debug_output = directory.join("private-pair");
    fs::write(&source, source_text).unwrap();
    let mut ordinary = Command::new(env!("CARGO_BIN_EXE_khan"));
    ordinary
        .arg("build")
        .arg(&source)
        .args(["--emit", "llvm", "-o"])
        .arg(&plain_ir);
    success(
        &mut ordinary,
        &directory,
        "ordinary multi-output native LLVM emission",
    );
    success(
        Command::new("llvm-as")
            .arg(&plain_ir)
            .arg("-o")
            .arg(directory.join("plain-pair.bc")),
        &directory,
        "ordinary multi-output real assembler",
    );
    for emit in [None, Some("llvm")] {
        let mut debug = cli(&source, &debug_output);
        if let Some(emit) = emit {
            debug.args(["--emit", emit]);
        }
        let refused = run(&mut debug, &directory, "multi-output debug CLI rejection");
        assert!(!refused.status.success() && refused.stderr.contains("ND001"));
        assert!(!debug_output.exists());
    }
    fs::write(&debug_output, "operator-owned sentinel").unwrap();
    let refused = run(
        &mut cli(&source, &debug_output),
        &directory,
        "multi-output debug must not overwrite",
    );
    assert!(!refused.status.success());
    assert_eq!(
        fs::read_to_string(&debug_output).unwrap(),
        "operator-owned sentinel"
    );
}

#[test]
fn debug_cli_rejects_other_routes_and_never_overwrites_existing_output() {
    let directory = Directory::new();
    let source = directory.join("fixture.kh");
    let output = directory.join("private.ll");
    fs::write(&source, SOURCE).unwrap();
    fs::write(&output, b"operator-owned sentinel").unwrap();
    for extra in [
        vec![],
        vec!["--emit", "llvm"],
        vec!["--emit", "mlir"],
        vec!["--target", "wasm32-web"],
        vec!["--target", "webgpu-wgsl"],
        vec!["--target", "nvptx64"],
        vec!["--language-profile", "row-effects-experiment-0"],
        vec!["--native-contract", "lexical-octets-native-v1"],
        vec!["--export", "square=square"],
        vec!["--native-debug", "scalar-dwarf-native-v1"],
    ] {
        let result = run(
            cli(&source, &output).args(extra),
            &directory,
            "rejected debug route",
        );
        assert!(!result.status.success(), "{}", result.stdout);
        assert_eq!(fs::read(&output).unwrap(), b"operator-owned sentinel");
    }
    let absent = directory.join("absent.ll");
    let mut command = Command::new(env!("CARGO_BIN_EXE_khan"));
    command
        .arg("build")
        .arg(&source)
        .args([
            "--native-debug",
            "scalar-dwarf-native-v1",
            "--emit",
            "llvm",
            "-o",
        ])
        .arg(&absent);
    assert!(
        !run(&mut command, &directory, "missing explicit LLVM backend")
            .status
            .success()
    );
    assert!(!absent.exists());
    let mut command = cli(&source, &absent);
    command.args(["--native-debug", "not-a-contract"]);
    assert!(
        !run(&mut command, &directory, "unknown/duplicate contract")
            .status
            .success()
    );
    assert!(!absent.exists());
    let foreign = directory.join("foreign.c");
    fs::write(&foreign, "int twice(int x) { return x * 2; }").unwrap();
    assert!(
        !run(
            cli(&source, &absent).arg("--link-c").arg(&foreign),
            &directory,
            "rejected C link"
        )
        .status
        .success()
    );
    assert!(!absent.exists());
    let mut command = cli(&directory.0, &absent);
    command.args(["--workspace", directory.0.to_str().unwrap()]);
    assert!(
        !run(&mut command, &directory, "rejected package route")
            .status
            .success()
    );
    assert!(!absent.exists());
    let resource = directory.join("resource.kh");
    fs::write(&resource, "fn main() { 2 buffer.new buffer.drop }").unwrap();
    assert!(
        !run(
            cli(&resource, &absent).args(["--emit", "llvm"]),
            &directory,
            "rejected resource source"
        )
        .status
        .success()
    );
    assert!(!absent.exists());
    let lines = directory.join("line-budget.kh");
    fs::write(&lines, "\n".repeat(131_072) + "fn main() {}").unwrap();
    let exhausted = run(
        cli(&lines, &absent).args(["--emit", "llvm"]),
        &directory,
        "debug line-index quota",
    );
    assert!(!exhausted.status.success() && exhausted.stderr.contains("ND900"));
    assert!(!absent.exists());
}

#[test]
fn source_tampering_during_real_native_compilation_refuses_installation() {
    let directory = Directory::new();
    let source = directory.join("fixture.kh");
    let output = directory.join("must-not-install");
    fs::write(&source, SOURCE).unwrap();
    let original_path = std::env::var_os("PATH").unwrap();
    let clang = std::env::split_paths(&original_path)
        .map(|directory| directory.join("clang"))
        .find(|path| path.is_file())
        .map(|path| fs::canonicalize(path).unwrap())
        .expect("Clang prerequisite");
    let tools = directory.join("tools");
    fs::create_dir(&tools).unwrap();
    let wrapper = tools.join("clang");
    // Fixed test-only wrapper mutates only this generated fixture, then invokes
    // the pinned existing Clang. No target evaluation or user command text.
    exec_fixture::install_executable(&wrapper, b"#!/bin/sh\nprintf '%s\\n' 'fn main() { 999 println }' > \"$KHAN_DEBUG_TEST_SOURCE\"\nexec \"$KHAN_DEBUG_TEST_CLANG\" \"$@\"\n", 0o700);
    let search =
        std::env::join_paths(std::iter::once(tools).chain(std::env::split_paths(&original_path)))
            .unwrap();
    let refused = run(
        cli(&source, &output)
            .env("PATH", search)
            .env("KHAN_DEBUG_TEST_SOURCE", &source)
            .env("KHAN_DEBUG_TEST_CLANG", clang),
        &directory,
        "real source-byte tamper refusal",
    );
    assert!(
        !refused.status.success() && refused.stderr.contains("source changed during compilation"),
        "{}\n{}",
        refused.stdout,
        refused.stderr
    );
    assert!(!output.exists());
    assert_eq!(
        fs::read_to_string(&source).unwrap(),
        "fn main() { 999 println }\n"
    );
}

#[test]
fn all_five_scalars_execute_identically_in_plain_and_debug_native_routes() {
    let directory = Directory::new();
    let source = directory.join("scalars.kh");
    fs::write(&source, "fn integer(x i32) -> i32 { x 2i32 * }\nfn truth(flag bool) -> bool { flag not }\nfn single(value f32) -> f32 { value 2.0f32 * }\nfn double(value f64) -> f64 { value 2.0f64 * }\nfn main() { 6i32 integer println false truth println 1.5f32 single println 1.25f64 double println 12 12 * println }\n").unwrap();
    let debug = directory.join("debug-scalars");
    let plain = directory.join("plain-scalars");
    success(
        &mut cli(&source, &debug),
        &directory,
        "five scalar debug native route",
    );
    let mut ordinary = Command::new(env!("CARGO_BIN_EXE_khan"));
    ordinary
        .arg("build")
        .arg(&source)
        .args(["--experimental-llvm", "-o"])
        .arg(&plain);
    success(&mut ordinary, &directory, "unchanged plain native route");
    let debug_output = success(
        &mut Command::new(&debug),
        &directory,
        "actual five-scalar debug target",
    )
    .stdout;
    let plain_output = success(
        &mut Command::new(&plain),
        &directory,
        "actual five-scalar plain target",
    )
    .stdout;
    assert_eq!(debug_output, "12\ntrue\n3\n2.5\n144\n");
    assert_eq!(plain_output, debug_output);
}

#[test]
fn an_actual_nonterminating_debug_target_is_killed_and_reaped() {
    let directory = Directory::new();
    let source = directory.join("bounded-loop.kh");
    let executable = directory.join("bounded-loop");
    fs::write(&source, "fn main() { while { true } {} }\n").unwrap();
    success(
        &mut cli(&source, &executable),
        &directory,
        "actual nonterminating native fixture build",
    );
    let mut child = Command::new(&executable)
        .current_dir(&directory.0)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    let deadline = Instant::now() + Duration::from_millis(100);
    while Instant::now() < deadline {
        assert!(
            child.try_wait().unwrap().is_none(),
            "nonterminating fixture unexpectedly exited"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    terminate(&mut child);
    let status = child
        .try_wait()
        .unwrap()
        .expect("actual target was not reaped");
    assert!(
        !status.success(),
        "killed target must not claim normal completion"
    );
    #[cfg(target_os = "linux")]
    assert!(
        !Path::new(&format!("/proc/{pid}")).exists(),
        "actual target PID remains after reap"
    );
}

#[test]
fn real_assembler_dwarf_and_gdb_observe_source_identity_scalars_and_stepping() {
    let directory = Directory::new();
    // Native debug tools are explicit local prerequisites, never downloaded.
    for tool in [
        "llvm-as",
        "clang",
        "llvm-dwarfdump",
        "llvm-objcopy",
        "readelf",
        "gdb",
        "md5sum",
    ] {
        success(Command::new(tool).arg("--version"), &directory, tool);
    }
    let source = directory.join("fixture.kh");
    let llvm = directory.join("fixture.ll");
    let executable = directory.join("fixture-native");
    fs::write(&source, SOURCE).unwrap();
    success(
        cli(&source, &llvm).args(["--emit", "llvm"]),
        &directory,
        "private debug IR CLI",
    );
    assert_eq!(
        fs::metadata(&llvm).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let ir = fs::read_to_string(&llvm).unwrap();
    assert!(
        !ir.contains(directory.0.to_str().unwrap()),
        "host path leaked into debug IR"
    );
    success(
        Command::new("llvm-as")
            .arg(&llvm)
            .arg("-o")
            .arg(directory.join("fixture.bc")),
        &directory,
        "LLVM23 real assembler",
    );
    let object = directory.join("fixture-khan.o");
    success(
        Command::new("clang")
            .args(["-O0", "-g", "-Wno-override-module", "-c"])
            .arg(&llvm)
            .arg("-o")
            .arg(&object),
        &directory,
        "standalone Khan debug object",
    );
    success(
        Command::new("llvm-dwarfdump").arg("--verify").arg(&object),
        &directory,
        "Khan object DWARF structural verification",
    );
    success(
        &mut cli(&source, &executable),
        &directory,
        "Clang O0 debug native build",
    );
    assert_eq!(
        fs::metadata(&executable).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        success(
            &mut Command::new(&executable),
            &directory,
            "actual debug executable"
        )
        .stdout,
        "288\n"
    );
    success(
        Command::new("llvm-dwarfdump")
            .arg("--verify")
            .arg(&executable),
        &directory,
        "DWARF structural verification",
    );
    let dwarf = success(
        Command::new("llvm-dwarfdump")
            .args(["--debug-info", "--debug-line"])
            .arg(&executable),
        &directory,
        "DWARF source/function/line dump",
    )
    .stdout;
    assert!(
        dwarf.contains("fixture.kh")
            && dwarf.contains("square")
            && dwarf.contains("khan_737175617265"),
        "{dwarf}"
    );
    assert!(
        dwarf.contains("DW_AT_language")
            && dwarf.contains("DW_LANG_C_plus_plus")
            && dwarf.contains("sourceLanguage:Khan debugNameCarrier:C++"),
        "{dwarf}"
    );
    let checksum = Sha256::digest(SOURCE.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    assert!(
        dwarf.to_ascii_lowercase().contains(&checksum),
        "missing actual compilation-unit SHA-256 source record: {dwarf}"
    );
    let md5 = success(
        Command::new("md5sum").arg(&source),
        &directory,
        "independent DWARF checksum oracle",
    )
    .stdout;
    let md5 = md5.split_whitespace().next().unwrap();
    assert!(
        dwarf.to_ascii_lowercase().contains(md5),
        "missing actual line-table MD5 checksum: {dwarf}"
    );
    let column = SOURCE.lines().nth(2).unwrap().find('*').unwrap() + 1;
    assert!(
        dwarf.lines().any(|line| {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            fields.first().is_some_and(|field| field.starts_with("0x"))
                && fields.get(1) == Some(&"3")
                && fields
                    .get(2)
                    .is_some_and(|field| field.parse::<usize>() == Ok(column))
        }),
        "missing UTF-8 byte-column {column}: {dwarf}"
    );
    let sections = success(
        Command::new("readelf").arg("-S").arg(&executable),
        &directory,
        "ELF debug sections",
    )
    .stdout;
    assert!(
        sections.contains(".debug_info") && sections.contains(".debug_line"),
        "{sections}"
    );
    let commands = directory.join("trusted.gdb");
    // First next reaches line 3 BEFORE assignment. The second executes the
    // multiplication and reaches line 5, where both original bindings exist.
    fs::write(&commands, "set pagination off\nset confirm off\nset auto-load off\nset auto-load safe-path /nonexistent-khan-debug-auto-load\nset debuginfod enabled off\nset language c++\nprintf \"KHAN_NAMES_BEGIN\\n\"\ninfo functions square\nprintf \"KHAN_NAMES_END\\n\"\nbreak square\nrun\nprintf \"KHAN_ARGS_BEGIN\\n\"\ninfo args\nprintf \"KHAN_ARGS_END\\n\"\nframe 0\ninfo source\nnext\nnext\nprintf \"KHAN_LOCALS_BEGIN\\n\"\nframe 0\ninfo locals\nprintf \"KHAN_LOCALS_END\\n\"\nbt\nfinish\ndelete breakpoints\nnext\nstep\nprintf \"KHAN_STEP_BEGIN\\n\"\nframe 0\ninfo args\nbt\nprintf \"KHAN_STEP_END\\n\"\ncontinue\n").unwrap();
    // Only this freshly built fixed fixture is target authority. No .gdbinit,
    // auto-loaded scripts, target calls, user expressions, or user command text.
    let debugger = success(
        Command::new("gdb")
            .args([
                "-nx",
                "-nh",
                "--batch",
                "-iex",
                "set auto-load off",
                "-iex",
                "set debuginfod enabled off",
                "-iex",
                "set startup-with-shell off",
                "-x",
            ])
            .arg(&commands)
            .arg("--args")
            .arg(&executable)
            .env("DEBUGINFOD_URLS", ""),
        &directory,
        "GDB named breakpoint/next/step/frame/locals",
    );
    let names = debugger
        .stdout
        .split("KHAN_NAMES_BEGIN")
        .nth(1)
        .unwrap()
        .split("KHAN_NAMES_END")
        .next()
        .unwrap();
    assert!(
        names.contains("fixture.kh") && names.contains("square"),
        "{}\n{}",
        debugger.stdout,
        debugger.stderr
    );
    let args = debugger
        .stdout
        .split("KHAN_ARGS_BEGIN")
        .nth(1)
        .unwrap()
        .split("KHAN_ARGS_END")
        .next()
        .unwrap();
    assert!(
        args.contains("x = 12"),
        "{}\n{}",
        debugger.stdout,
        debugger.stderr
    );
    let locals = debugger
        .stdout
        .split("KHAN_LOCALS_BEGIN")
        .nth(1)
        .unwrap()
        .split("KHAN_LOCALS_END")
        .next()
        .unwrap();
    assert!(
        locals.contains("fixture.kh:5")
            && locals.contains("squared = 144")
            && locals.contains("alias = 144"),
        "{}\n{}",
        debugger.stdout,
        debugger.stderr
    );
    let step = debugger
        .stdout
        .split("KHAN_STEP_BEGIN")
        .nth(1)
        .unwrap()
        .split("KHAN_STEP_END")
        .next()
        .unwrap();
    assert!(
        step.contains("square") && step.contains("x = 12") && step.contains("#1"),
        "{}\n{}",
        debugger.stdout,
        debugger.stderr
    );
    assert!(
        debugger.stdout.contains("fixture.kh")
            && debugger.stdout.contains("288")
            && debugger.stdout.contains("exited normally"),
        "{}\n{}",
        debugger.stdout,
        debugger.stderr
    );
}
