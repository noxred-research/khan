use khan::{compile, kir, mlir};
#[cfg(target_os = "linux")]
#[path = "common/exec_fixture.rs"]
mod exec_fixture;
#[test]
fn mlir_emits_real_cfg_calls_multiple_results_and_defined_failure_helpers() {
    let checked=compile("fn pair(x i64) -> (i64, bool) { x true } fn main() { 0 while { dup 3 < } { 1 + } pair drop 2 / println }").unwrap();
    let ir = kir::lower(&checked).unwrap();
    let text = mlir::emit(&ir).unwrap();
    assert!(text.contains("func.func @khan_"));
    assert!(text.contains("cf.cond_br"));
    assert!(text.contains("^b"));
    assert!(text.contains("@khan_checked_div_i64"));
    assert!(text.contains("@khan_fail"));
    assert!(text.contains("func.return"));
    assert!(!text.contains("llvm.nsw"));
}
#[test]
fn unavailable_toolchain_is_a_failure_not_a_validation_result() {
    let checked = compile("fn main() { 42 println }").unwrap();
    let ir = kir::lower(&checked).unwrap();
    let text = mlir::emit(&ir).unwrap();
    let driver = mlir::Driver {
        opt: "/nonexistent/khan/mlir-opt".into(),
        translate: "/nonexistent/khan/mlir-translate".into(),
    };
    assert_eq!(
        driver.validate_and_translate(&text).unwrap_err().code,
        "B100"
    );
}

#[test]
fn checked_conversions_and_native_entry_are_emitted_without_unqualified_flags() {
    let checked=compile("fn main() { 1.5f64 i32.cast println 1.5f32 i64.cast println 1.5f64 f32.cast println 7i64 i32.cast println 1i32 2i32 << println }").unwrap();
    let ir = kir::lower(&checked).unwrap();
    let text = mlir::emit_with_entry(&ir, Some("main")).unwrap();
    for helper in [
        "khan_cast_f64_i32",
        "khan_cast_f32_i64",
        "khan_cast_f64_f32",
        "khan_cast_i64_i32",
        "khan_checked_shl_i32",
    ] {
        assert!(
            text.contains(&format!("func.func private @{helper}")),
            "{helper}"
        );
    }
    assert!(text.contains("math.trunc"));
    assert!(text.contains("math.absf"));
    assert!(text.contains("func.func @main() -> i32"));
    assert!(!text.contains("fastmath") && !text.contains("overflow<"));
    let arg = kir::lower(&compile("fn f(x i64) -> i64 { x }").unwrap()).unwrap();
    assert_eq!(
        mlir::emit_with_entry(&arg, Some("f")).unwrap_err().code,
        "B001"
    );
}

#[test]
fn resource_mlir_uses_verified_ir_and_explicit_buffer_runtime_calls() {
    let checked=compile("fn echo(take b Buffer<i64>)->Buffer<i64>{b} fn main(){1 buffer.new let b b 0 42 buffer.set b echo let c c 0 buffer.get println}").unwrap();
    let ir = kir::lower(&checked).unwrap();
    let text = mlir::emit_with_entry(&ir, Some("main")).unwrap();
    for name in [
        "khan_buffer_new",
        "khan_buffer_move",
        "khan_buffer_get",
        "khan_buffer_set",
        "khan_buffer_drop",
    ] {
        assert!(
            text.contains(&format!("func.call @{name}")),
            "missing {name}"
        );
    }
    assert!(text.contains("func.func @main() -> i32"));
}

#[cfg(target_os = "linux")]
mod tool_supervision {
    use super::*;
    use std::{
        fs,
        os::unix::process::CommandExt,
        path::{Path, PathBuf},
        process::{Command, Stdio},
        time::{Duration, Instant},
    };

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            for suffix in 0usize.. {
                let path = std::env::temp_dir()
                    .join(format!("khan-mlir-test-{}-{suffix}", std::process::id()));
                let mut builder = fs::DirBuilder::new();
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
                match builder.create(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => panic!("reserve MLIR test directory: {e}"),
                }
            }
            unreachable!()
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            if let Ok(stat) = fs::read_to_string(self.0.join("owned.stat")) {
                let (pid, _, birth) = process_identity(&stat);
                if let Ok(current) = fs::read_to_string(format!("/proc/{pid}/stat")) {
                    let (_, state, current_birth) = process_identity(&current);
                    if current_birth == birth && state != "Z" && state != "X" {
                        unsafe { libc::kill(pid, libc::SIGKILL) };
                    }
                }
            }
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn process_identity(stat: &str) -> (i32, &str, &str) {
        let pid = stat.split_once(' ').unwrap().0.parse().unwrap();
        let fields: Vec<_> = stat
            .rsplit_once(") ")
            .unwrap()
            .1
            .split_whitespace()
            .collect();
        (pid, fields[0], fields[19])
    }

    fn stop_tree(pid: u32) {
        if let Ok(children) = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")) {
            for child in children.split_whitespace() {
                stop_tree(child.parse().unwrap());
            }
        }
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    }

    fn run_case(case: &str) {
        let temp = Temp::new();
        let log = temp.0.join("worker.log");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tool_supervision::actor_case",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("KHAN_MLIR_PROCESS_CASE", case)
            .env("KHAN_MLIR_PROCESS_ROOT", &temp.0)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(fs::File::create(&log).unwrap())
            .stderr(fs::File::create(temp.0.join("worker.stderr")).unwrap())
            .spawn()
            .unwrap();
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if start.elapsed() > Duration::from_secs(10) {
                stop_tree(child.id());
                let _ = child.wait();
                panic!("{case}: isolated MLIR actor exceeded watchdog");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(
            status.success(),
            "{case}: {}\n{}",
            fs::read_to_string(log).unwrap(),
            fs::read_to_string(temp.0.join("worker.stderr")).unwrap()
        );
    }

    fn actor(path: &Path, body: &str) -> PathBuf {
        exec_fixture::install_executable(
            path,
            format!("#!/bin/sh\nset -eu\n{body}\n").as_bytes(),
            0o700,
        );
        path.to_path_buf()
    }

    fn descendants_stopped(root: &Path) {
        let stat = fs::read_to_string(root.join("owned.stat")).unwrap();
        let (pid, original_state, birth) = process_identity(&stat);
        assert!(pid > 1 && original_state != "Z" && original_state != "X");
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match fs::read_to_string(format!("/proc/{pid}/stat")) {
                Err(e)
                    if e.kind() == std::io::ErrorKind::NotFound
                        || e.raw_os_error() == Some(libc::ESRCH) =>
                {
                    // The process can exit between opening and reading its stat file.
                    return;
                }
                Ok(current) => {
                    let (_, state, current_birth) = process_identity(&current);
                    if current_birth != birth || state == "Z" || state == "X" {
                        return;
                    }
                }
                Err(e) => panic!("observe owned descendant: {e}"),
            }
            assert!(
                Instant::now() < deadline,
                "owned descendant {pid} still runs"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    #[ignore = "isolated negative OS actor; invoked by regression tests"]
    fn actor_case() {
        let case = std::env::var("KHAN_MLIR_PROCESS_CASE").unwrap();
        let root = PathBuf::from(std::env::var_os("KHAN_MLIR_PROCESS_ROOT").unwrap());
        // These actors exercise rejected process behavior, not compiler output.
        let prefix = "if [ \"$1\" = --version ]; then printf 'LLVM version 23.1.7\\n'; exit 0; fi\nfor out in \"$@\"; do :; done\n";
        let mut opt_body = format!("{prefix}printf 'negative fixture\\n' > \"$out\"");
        let mut translate_body = format!("{prefix}exit 7");
        let expected = match case.as_str() {
            "early_failure" | "early_success" => {
                let exit = if case == "early_failure" { 7 } else { 0 };
                opt_body = format!(
                    "if [ \"$1\" = --version ]; then\nsleep 60 &\ndescendant=$!\ncat /proc/$descendant/stat > '{}'\nprintf 'LLVM version 23.1.7\\n'\nexit {exit}\nfi\nexit 7",
                    root.join("owned.stat").display()
                );
                translate_body = format!("{prefix}exit 7");
                "B103"
            }
            "quota" => {
                translate_body = format!(
                    "{prefix}printf 'not accepted\\n' > \"$out\"\nln \"$out\" '{}'\nexec head -c 67108865 /dev/zero > \"$out\"",
                    root.join("quota-artifact").display()
                );
                "B900"
            }
            "invalid_diagnostic" => {
                opt_body = format!("{prefix}printf '\\377tool failure\\n' >&2\nexit 7");
                "B103"
            }
            "diagnostic_ceiling" => {
                opt_body = format!("{prefix}head -c 65537 /dev/zero >&2\nexit 7");
                "B900"
            }
            "multibyte_prefix" => {
                opt_body = format!(
                    "{prefix}head -c 65535 /dev/zero >&2\nprintf '\\342\\202\\254' >&2\nexit 7"
                );
                "B900"
            }
            "fifo_lowered" | "fifo_llvm" | "directory_llvm" | "symlink_llvm" => {
                let body = match case.as_str() {
                    "directory_llvm" => "mkdir \"$out\"",
                    "symlink_llvm" => "ln -s /dev/zero \"$out\"",
                    _ => "mkfifo \"$out\"",
                };
                if case == "fifo_lowered" {
                    opt_body = format!("{prefix}{body}");
                } else {
                    translate_body = format!("{prefix}{body}");
                }
                "B102"
            }
            _ => panic!("unknown MLIR actor case: {case}"),
        };
        let driver = mlir::Driver {
            opt: actor(&root.join("opt"), &opt_body),
            translate: actor(&root.join("translate"), &translate_body),
        };
        let error = driver.validate_and_translate("module {}").unwrap_err();
        assert_eq!(error.code, expected);
        if case.starts_with("early_") {
            descendants_stopped(&root);
        }
        if case == "quota" {
            let length = fs::metadata(root.join("quota-artifact")).unwrap().len();
            assert!(
                length > 0 && length <= 67_108_864,
                "quota artifact grew to {length}"
            );
        }
    }

    #[test]
    fn unreviewed_missing_ambiguous_or_non_utf8_versions_reject_before_lowering() {
        for version in [
            "",
            "LLVM version 22.1.8\\n",
            "LLVM version 23.1.70\\n",
            "LLVM version 23.1.7git\\n",
            "LLVM version 23.1.7\\nLLVM version 22.1.8\\n",
            "LLVM version 23.1.7\\nLLVM version 23.1.7\\n",
            "\\377LLVM version 23.1.7\\n",
        ] {
            for invalid_opt in [true, false] {
                let temp = Temp::new();
                let marker = temp.0.join("lowering-entered");
                let body = |reported: &str| {
                    format!(
                        "if [ \"$1\" = --version ]; then printf '%b' '{reported}'; exit 0; fi\n: > '{}'\nexit 7",
                        marker.display()
                    )
                };
                let valid = "LLVM version 23.1.7\\n";
                let driver = mlir::Driver {
                    opt: actor(
                        &temp.0.join("opt"),
                        &body(if invalid_opt { version } else { valid }),
                    ),
                    translate: actor(
                        &temp.0.join("translate"),
                        &body(if invalid_opt { valid } else { version }),
                    ),
                };
                assert_eq!(
                    driver.validate_and_translate("module {}").unwrap_err().code,
                    "B105"
                );
                assert!(!marker.exists(), "unsupported version reached lowering");
            }
        }
    }

    #[test]
    fn version_output_over_budget_rejects_before_lowering() {
        let temp = Temp::new();
        let marker = temp.0.join("lowering-entered");
        let oversized = actor(
            &temp.0.join("opt"),
            &format!(
                "if [ \"$1\" = --version ]; then head -c 65537 /dev/zero; exit 0; fi\n: > '{}'\nexit 7",
                marker.display()
            ),
        );
        let driver = mlir::Driver {
            opt: oversized,
            translate: temp.0.join("never-invoked"),
        };
        assert_eq!(
            driver.validate_and_translate("module {}").unwrap_err().code,
            "B900"
        );
        assert!(!marker.exists());
    }

    #[test]
    fn early_tool_failure_terminates_actual_owned_descendant() {
        run_case("early_failure");
    }

    #[test]
    fn early_tool_success_terminates_actual_owned_descendant() {
        run_case("early_success");
    }

    #[test]
    fn child_file_quota_prevents_artifact_acceptance() {
        run_case("quota");
    }

    #[test]
    fn invalid_diagnostic_bytes_preserve_tool_failure() {
        run_case("invalid_diagnostic");
    }

    #[test]
    fn diagnostics_obey_observation_ceiling_without_utf8_read_errors() {
        run_case("diagnostic_ceiling");
        run_case("multibyte_prefix");
    }

    #[test]
    fn nonregular_generated_artifacts_fail_without_blocking() {
        for case in [
            "fifo_lowered",
            "fifo_llvm",
            "directory_llvm",
            "symlink_llvm",
        ] {
            run_case(case);
        }
    }
}
