//! Regression tests for divergences found by the P008-T01 semantics audit.
//! Each test pins the behavior the normative text states.

use khan::{compile, kir, mlir};
use std::path::PathBuf;
use std::process::Command;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("khan-semfix-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn khan(args: &[&std::ffi::OsStr]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(args)
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// mlir.md: the renderer generates float-to-integer casts that truncate and
/// range-check; the pinned real mlir-opt/mlir-translate must accept the text.
#[test]
fn float_to_integer_cast_helpers_are_valid_mlir_for_the_pinned_tools() {
    let checked = compile(
        "fn main() { 2.75f64 i32.cast println 1.5f32 i64.cast println 3.5f32 i32.cast println 9.5f64 i64.cast println }",
    )
    .unwrap();
    let ir = kir::lower(&checked).unwrap();
    let text = mlir::emit_with_entry(&ir, Some("main")).unwrap();
    assert!(text.contains("%true = arith.constant true\n"));
    assert!(!text.contains("arith.constant true : i1"));
    mlir::Driver::local()
        .validate_and_translate(&text)
        .expect("pinned mlir-opt and mlir-translate accept every float-to-integer cast helper");
}

/// scalar-semantics.md: source-byte budget exhaustion is `E0001`, also when
/// the CLI rejects an oversized file before reading it.
#[test]
fn cli_reports_e0001_for_an_oversized_source_file() {
    let scratch = Scratch::new("e0001");
    let mut text = String::from("fn main() { }\n#");
    text.push_str(&"x".repeat(1_048_576));
    let path = scratch.file("big.kh", &text);
    let (ok, stderr) = khan(&["check".as_ref(), path.as_os_str()]);
    assert!(!ok);
    assert!(stderr.starts_with("E0001:"), "{stderr}");
}

/// constant-evaluation.md: foreign-call instructions fail with `CE004`,
/// output instructions with `CE003`.
#[test]
fn const_cli_reports_ce004_for_foreign_calls_and_ce003_for_output() {
    let scratch = Scratch::new("ce004");
    let foreign = scratch.file(
        "foreign.kh",
        "extern c fn foreign_add(x i64,y i64)->i64;\nfn entry()->i64{20 22 unsafe.call foreign_add}\nfn main(){}\n",
    );
    let (ok, stderr) = khan(&[
        "const".as_ref(),
        foreign.as_os_str(),
        "--function".as_ref(),
        "entry".as_ref(),
    ]);
    assert!(!ok);
    assert!(stderr.contains("CE004:"), "{stderr}");
    let output = scratch.file("output.kh", "fn entry() { 7 println }\nfn main(){}\n");
    let (ok, stderr) = khan(&[
        "const".as_ref(),
        output.as_os_str(),
        "--function".as_ref(),
        "entry".as_ref(),
    ]);
    assert!(!ok);
    assert!(stderr.contains("CE003:"), "{stderr}");
}

/// native-views.md: type nesting above 64 exceeds the native storage model and
/// reports `NV004`, not a generic build failure.
#[test]
fn native_view_type_nesting_over_64_reports_nv004() {
    let scratch = Scratch::new("nv004");
    let mut source = String::from("record N0 { x Bytes }\n");
    for depth in 1..=64 {
        source.push_str(&format!("record N{depth} {{ x N{} }}\n", depth - 1));
    }
    source.push_str("fn f(take v N64) effects [] {}\nfn main() effects [] {}\n");
    let path = scratch.file("deep.kh", &source);
    let out = scratch.0.join("deep.ll");
    let (ok, stderr) = khan(&[
        "build".as_ref(),
        path.as_os_str(),
        "--language-profile".as_ref(),
        "text-views-variants-experiment-0".as_ref(),
        "--native-contract".as_ref(),
        "lexical-octets-native-v1".as_ref(),
        "--emit".as_ref(),
        "llvm".as_ref(),
        "-o".as_ref(),
        out.as_os_str(),
    ]);
    assert!(!ok);
    assert!(stderr.contains("NV004:"), "{stderr}");
    assert!(!out.exists());
}

/// ADR-K004 K004-AC03(i): sending a non-atomic shared owner through spawn
/// fails naming the type and the missing capability.
#[test]
fn sending_a_local_weak_through_spawn_names_the_type_and_capability() {
    let source = r#"
fn confined(take weak LocalWeak[i64]) effects [trap] { weak drop }
fn main() effects [allocation trap nontermination-possible] {
    1 task.scope jobs {
        local.weak.empty [i64] task.spawn jobs confined []
        task.spawn.match { drop } { drop } { drop } { drop } { drop } { drop }
    }
}
"#;
    let error = khan::compile_with_profile(
        source,
        &Default::default(),
        khan::check::LanguageProfile::CpuConcurrencyExperiment0,
    )
    .map(|_| ())
    .expect_err("a local weak owner is not Transfer");
    assert_eq!(error.code, "G002");
    assert!(error.message.contains("Transfer"), "{error}");
    assert!(error.message.contains("LocalWeak"), "{error}");
}

/// scalar-semantics.md / task-runtime.md: the private `cpu-concurrency-experiment-0`
/// profile admits source tasks, channels, atomics and shared owners in the front
/// end only; every executing or emitting route stays closed.
#[test]
fn cpu_concurrency_profile_admits_the_front_end_and_keeps_execution_closed() {
    let scratch = Scratch::new("cpuprofile");
    let programs = [
        "fn main() effects [allocation trap nontermination-possible] { 1 task.scope s { 2 channel.new s [i64] drop drop } }\n",
        "fn main() effects [allocation trap] { 0i32 atomic.new [i32] scope.process drop }\n",
        "fn main() effects [allocation trap] { 7 atomic.shared.new [i64] drop }\n",
    ];
    for (n, source) in programs.iter().enumerate() {
        let path = scratch.file(&format!("p{n}.kh"), source);
        let profile = ["--language-profile", "cpu-concurrency-experiment-0"];
        let run = |verb: &str, extra: &[&str]| {
            let mut args: Vec<&std::ffi::OsStr> = vec![verb.as_ref(), path.as_os_str()];
            args.extend(extra.iter().map(|a| a.as_ref() as &std::ffi::OsStr));
            args.extend(profile.iter().map(|a| a.as_ref() as &std::ffi::OsStr));
            khan(&args)
        };
        let (ok, stderr) = khan(&["check".as_ref(), path.as_os_str()]);
        assert!(
            !ok && stderr.contains("I903"),
            "profile-less check: {stderr}"
        );
        let (ok, stderr) = run("check", &[]);
        assert!(ok, "program {n}: {stderr}");
        let (ok, stderr) = run("run", &[]);
        assert!(!ok && stderr.contains("R010"), "run {n}: {stderr}");
        let (ok, stderr) = run("const", &[]);
        assert!(!ok && stderr.contains("CE002"), "const {n}: {stderr}");
        let out = scratch.0.join(format!("p{n}.bin"));
        let (ok, stderr) = run("build", &["-o", out.to_str().unwrap()]);
        assert!(!ok && stderr.contains("B008"), "build {n}: {stderr}");
        assert!(!out.exists());
    }
}

/// ADR-K002 K002-AC03: the recursion diagnostic names the word and the
/// annotation to add.
#[test]
fn inferred_recursive_word_diagnostic_names_the_word_and_the_annotation() {
    let error = khan::compile_with_profile(
        "word even infer { dup 0 == if { drop true } else { 1 - odd } }\nword odd [i64 -- bool] { dup 0 == if { drop false } else { 1 - even } }\nfn main() effects [] {}\n",
        &Default::default(),
        khan::check::LanguageProfile::RowEffectsExperiment0,
    )
    .map(|_| ())
    .expect_err("inferred recursion needs a declared signature");
    assert_eq!(error.code, "I903");
    assert!(error.message.contains("`even`"), "{error}");
    assert!(error.message.contains("[inputs -- outputs]"), "{error}");
}
