//! PF08: a foreign implementation that unwinds, leaves Khan frames by `longjmp`,
//! re-enters without bound or changes Khan's buffer accounting must stop the
//! process deterministically (SIGABRT after an `R13x` line), never resume with
//! skipped Khan cleanups. The foreign side is real C and C++ built by clang,
//! gcc, clang++ and g++ through the shared C ABI harness; the Khan side is the
//! actual generated LLVM linked with the actual runtime.
#[path = "common/c_abi_harness.rs"]
mod harness;
use harness::*;
use khan::c_abi::{Artifact, generate};
use std::{os::unix::process::ExitStatusExt, process::Command, sync::LazyLock};

const EFFECTS: &str =
    "effects [allocation trap nontermination-possible host-io device-launch unsafe-contract]";

fn source() -> String {
    format!(
        "record Cnt {{ n i64 }}\nextern c fn c_value() -> i64;\nextern c fn c_inc(v Cnt) -> Cnt;\n\
fn bridge() -> i64 {EFFECTS} {{ 17 println unsafe.call c_value }}\n\
fn rbridge() -> i64 {EFFECTS} {{ 0 record.new Cnt unsafe.call c_inc field.get Cnt n }}\n"
    )
}
static ARTIFACT: LazyLock<Artifact> = LazyLock::new(|| {
    generate(
        &checked(&source()),
        &[
            export("bridge", "api_bridge"),
            export("rbridge", "api_rbridge"),
        ],
    )
    .unwrap()
});

const SIGABRT: i32 = 6;

struct Outcome {
    tool: Toolchain,
    stdout: String,
    stderr: String,
    signal: Option<i32>,
    code: Option<i32>,
}

/// Builds `program` with every selected caller toolchain and runs it.
fn outcomes(program: &str, only: impl Fn(&Toolchain) -> bool) -> Vec<Outcome> {
    let dir = directory();
    write_library(&ARTIFACT, &dir);
    CALLERS
        .iter()
        .filter(|tool| only(tool))
        .map(|tool| {
            let executable = build_caller(&dir, program, *tool).unwrap_or_else(|failure| {
                panic!(
                    "{} {} {}:\n{}",
                    tool.compiler,
                    tool.standard,
                    tool.optimization,
                    String::from_utf8_lossy(&failure.stderr)
                )
            });
            let output = Command::new(executable).output().unwrap();
            Outcome {
                tool: *tool,
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                signal: output.status.signal(),
                code: output.status.code(),
            }
        })
        .collect()
}

fn assert_aborted(results: &[Outcome], code: &str, forbidden_stdout: &str) {
    assert!(!results.is_empty());
    for r in results {
        let label = format!(
            "{} {} {}",
            r.tool.compiler, r.tool.standard, r.tool.optimization
        );
        assert_eq!(
            r.signal,
            Some(SIGABRT),
            "{label}: not aborted: code {:?}\n{}",
            r.code,
            r.stderr
        );
        assert!(
            r.stderr.contains(&format!("{code}: ")),
            "{label}: {}",
            r.stderr
        );
        assert!(
            !r.stdout.contains(forbidden_stdout),
            "{label}: continued after the violation: {}",
            r.stdout
        );
    }
}

fn cpp(tool: &Toolchain) -> bool {
    tool.cpp
}

#[test]
fn a_cpp_exception_thrown_by_a_scalar_import_aborts_with_r130_instead_of_reaching_the_catching_caller()
 {
    let program = "extern \"C\" int64_t c_value(void) { throw 7; }\n\
extern \"C\" khan_c_Cnt c_inc(khan_c_Cnt v) { return v; }\n\
int main(void) {\n  try { api_bridge(); puts(\"returned\"); }\n  catch (...) { puts(\"caught foreign exception after Khan frames\"); return 3; }\n  return 0;\n}\n";
    let results = outcomes(program, cpp);
    assert_eq!(results.len(), 2, "clang++ and g++");
    assert_aborted(&results, "R130", "caught");
}

#[test]
fn a_cpp_exception_thrown_by_a_record_import_aborts_with_r130() {
    let program = "extern \"C\" int64_t c_value(void) { return 1; }\n\
extern \"C\" khan_c_Cnt c_inc(khan_c_Cnt v) { (void)v; throw 7; }\n\
int main(void) {\n  try { api_rbridge(); puts(\"returned\"); }\n  catch (...) { puts(\"caught foreign exception after Khan frames\"); return 3; }\n  return 0;\n}\n";
    let results = outcomes(program, cpp);
    assert_eq!(results.len(), 2);
    assert_aborted(&results, "R130", "caught");
}

#[test]
fn an_uncaught_cpp_exception_still_stops_the_process() {
    let program = "extern \"C\" int64_t c_value(void) { throw 7; }\n\
extern \"C\" khan_c_Cnt c_inc(khan_c_Cnt v) { return v; }\n\
int main(void) { api_bridge(); puts(\"returned\"); return 0; }\n";
    for r in outcomes(program, cpp) {
        assert_eq!(r.signal, Some(SIGABRT), "{}", r.stderr);
        assert!(!r.stdout.contains("returned"));
    }
}

/// A foreign function that `longjmp`s back over the Khan frames, then either
/// resumes (and exits) or re-enters Khan.
fn longjmp_program(reenter: bool, scalar: bool) -> String {
    let (import, call) = if scalar {
        (
            "int64_t c_value(void) { if (mode == 1) longjmp(env, 1); return 5; }\nkhan_c_Cnt c_inc(khan_c_Cnt v) { return v; }\n",
            "api_bridge",
        )
    } else {
        (
            "int64_t c_value(void) { return 1; }\nkhan_c_Cnt c_inc(khan_c_Cnt v) { if (mode == 1) longjmp(env, 1); return v; }\n",
            "api_rbridge",
        )
    };
    format!(
        "#include <setjmp.h>\n#include <stdlib.h>\nstatic jmp_buf env;\nstatic volatile int mode = 1;\n{import}\
int main(void) {{\n  if (setjmp(env) == 0) {{ {call}(); puts(\"returned\"); }}\n  else {{\n    puts(\"resumed after longjmp\");\n    {reenter_call}\n  }}\n  fflush(stdout);\n  return 0;\n}}\n",
        reenter_call = if reenter {
            format!("mode = 0; {call}(); puts(\"second call returned\");")
        } else {
            String::new()
        }
    )
}

#[test]
fn a_longjmp_over_khan_frames_aborts_with_r131_when_the_process_exits_or_re_enters() {
    for scalar in [true, false] {
        for reenter in [false, true] {
            let results = outcomes(&longjmp_program(reenter, scalar), |_| true);
            assert_eq!(results.len(), CALLERS.len());
            for r in &results {
                let label = format!(
                    "{} {} scalar={scalar} reenter={reenter}",
                    r.tool.compiler, r.tool.optimization
                );
                assert_eq!(
                    r.signal,
                    Some(SIGABRT),
                    "{label}: {:?} {}",
                    r.code,
                    r.stderr
                );
                assert!(r.stderr.contains("R131: "), "{label}: {}", r.stderr);
                assert!(!r.stdout.contains("returned"), "{label}: {}", r.stdout);
                assert!(!r.stdout.contains("second call"), "{label}: {}", r.stdout);
            }
        }
    }
}

#[test]
fn foreign_code_that_changes_buffer_accounting_aborts_with_r133() {
    let program = "extern \"C\" { int64_t khan_buffer_new(int64_t); }\n\
extern \"C\" int64_t c_value(void) { khan_buffer_new(8); return 5; }\n\
extern \"C\" khan_c_Cnt c_inc(khan_c_Cnt v) { return v; }\n\
int main(void) { api_bridge(); puts(\"returned\"); return 0; }\n";
    assert_aborted(&outcomes(program, cpp), "R133", "returned");
    let c_program = "int64_t khan_buffer_new(int64_t);\n\
int64_t c_value(void) { return 1; }\n\
khan_c_Cnt c_inc(khan_c_Cnt v) { khan_buffer_new(8); return v; }\n\
int main(void) { api_rbridge(); puts(\"returned\"); return 0; }\n";
    assert_aborted(&outcomes(c_program, |t| !t.cpp), "R133", "returned");
}

#[test]
fn unbounded_re_entry_from_foreign_code_hits_the_nesting_limit_with_r132() {
    let program = "int64_t c_value(void) { return api_bridge(); }\nkhan_c_Cnt c_inc(khan_c_Cnt v) { return v; }\n\
int main(void) { api_bridge(); puts(\"returned\"); return 0; }\n";
    let results = outcomes(program, |t| !t.cpp);
    assert_aborted(&results, "R132", "returned");
}

#[test]
fn well_behaved_foreign_code_including_one_level_of_re_entry_still_runs() {
    let program = "static int depth = 0;\n\
int64_t c_value(void) { if (depth == 0) { depth = 1; int64_t inner = api_bridge(); depth = 0; return inner + 1; } return 40; }\n\
khan_c_Cnt c_inc(khan_c_Cnt v) { v.k_n += 1; return v; }\n\
int main(void) {\n  assert(api_bridge() == 41);\n  for (int i = 0; i < 2000; i++) { assert(api_rbridge() == 1); }\n  puts(\"ok\");\n  return 0;\n}\n";
    let dir = directory();
    write_library(&ARTIFACT, &dir);
    for tool in CALLERS {
        let executable = build_caller(&dir, program, *tool)
            .unwrap_or_else(|f| panic!("{}", String::from_utf8_lossy(&f.stderr)));
        let output = Command::new(executable).output().unwrap();
        assert!(
            output.status.success(),
            "{} {}: {:?}\n{}",
            tool.compiler,
            tool.optimization,
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).ends_with("ok\n"));
    }
}

#[test]
fn every_foreign_call_is_an_invoke_under_a_landing_pad_and_exports_check_the_guard() {
    let ir = ARTIFACT.llvm_ir();
    assert!(ir.contains("personality ptr @__gcc_personality_v0"));
    assert!(ir.contains("invoke i64 @c_value() to label"));
    assert!(ir.contains("unwind label %khan_ffi_unwind"));
    assert!(ir.contains("call void @khan_foreign_unwind()"));
    assert!(!ir.contains("= call i64 @c_value()"));
    assert!(
        !ir.lines()
            .any(|l| l.contains("call ") && l.contains("@c_inc(") && !l.contains("declare"))
    );
    for export in ["api_bridge", "api_rbridge"] {
        let body = ir.split(&format!("define i64 @{export}(")).nth(1).unwrap();
        let body = body.split("\n}\n").next().unwrap();
        assert!(
            body.contains("call void @khan_foreign_entry_check("),
            "{export}"
        );
    }
    assert_eq!(
        ir.matches("call void @khan_foreign_enter(").count(),
        ir.matches("call void @khan_foreign_leave(").count()
    );
}

#[test]
fn modules_without_foreign_imports_are_unchanged() {
    let plain = generate(
        &checked("fn answer() -> i64 effects [] { 42 }\n"),
        &[export("answer", "api_answer")],
    )
    .unwrap();
    let ir = plain.llvm_ir();
    assert!(
        !ir.contains("khan_foreign_")
            && !ir.contains("personality")
            && !ir.contains("frameaddress")
    );
}
