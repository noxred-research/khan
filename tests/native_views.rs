use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const VIEWS: &str = "text-views-experiment-0";
const VARIANTS: &str = "text-views-variants-experiment-0";
const CONTRACT: &str = "lexical-octets-native-v1";

struct TestDir(PathBuf);

impl TestDir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let serial = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "khan-native-views-{name}-{}-{nonce}-{serial}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create {}: {error}", path.display()),
            }
        }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn successful(command: &mut Command) -> Output {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("{command:?}: {error}"));
    assert!(output.status.success(), "{command:?}: {output:?}");
    output
}

// Cache bytes, not a leaked temporary directory. Every linked fixture owns its files.
fn runtime_library(dir: &TestDir) -> PathBuf {
    static LIBRARY: OnceLock<Vec<u8>> = OnceLock::new();
    let bytes = LIBRARY.get_or_init(|| {
        let scratch = TestDir::new("runtime");
        let library = scratch.join("runtime.a");
        successful(
            Command::new("rustc")
                .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native.rs"))
                .args([
                    "--crate-type=staticlib",
                    "--edition=2024",
                    "-C",
                    "panic=abort",
                    "-O",
                    "-o",
                ])
                .arg(&library),
        );
        fs::read(library).unwrap()
    });
    let library = dir.join("runtime.a");
    fs::write(&library, bytes).unwrap();
    library
}

fn observer(dir: &TestDir, releases: &[usize]) -> PathBuf {
    let values = if releases.is_empty() {
        "0".to_owned()
    } else {
        releases
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(",")
    };
    let path = dir.join("observe.c");
    fs::write(
        &path,
        format!(
            r#"#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
extern uint64_t khan_runtime_live_buffer_bytes(void);
extern uint64_t khan_runtime_live_buffer_handles(void);
extern uint64_t khan_runtime_live_partial_roots(void);
extern void khan_runtime_release_trace_begin(void);
extern uint64_t khan_runtime_release_trace_count(void);
extern int64_t khan_runtime_release_trace_bytes_at(int64_t);
extern uint8_t khan_runtime_release_trace_overflow(void);
static const uint64_t expected[] = {{{values}}};
static void finish(void) {{
    if (khan_runtime_live_buffer_bytes() || khan_runtime_live_buffer_handles() ||
        khan_runtime_live_partial_roots() || khan_runtime_release_trace_overflow() ||
        khan_runtime_release_trace_count() != {count}) {{
        fputs("resource-count-mismatch\n", stderr);
        _Exit(90);
    }}
    for (uint64_t i = 0; i < {count}; ++i) {{
        int64_t actual = khan_runtime_release_trace_bytes_at(i);
        if (actual < 0 || (uint64_t)actual != expected[i]) {{
            fprintf(stderr, "release-order-mismatch:%llu:%lld:%llu\n",
                (unsigned long long)i, (long long)actual, (unsigned long long)expected[i]);
            _Exit(91);
        }}
    }}
    fputs("resources-zero-and-order-ok\n", stderr);
}}
__attribute__((constructor)) static void start(void) {{
    khan_runtime_release_trace_begin();
    if (atexit(finish)) _Exit(92);
}}
"#,
            count = releases.len()
        ),
    )
    .unwrap();
    path
}

fn link(dir: &TestDir, input: &Path, releases: &[usize]) -> PathBuf {
    let executable = dir.join("native");
    successful(
        Command::new("clang")
            .args(["-O2", "-Werror", "-Wno-override-module"])
            .arg(input)
            .arg(observer(dir, releases))
            .arg(runtime_library(dir))
            .args(["-ldl", "-lpthread", "-lm", "-o"])
            .arg(&executable),
    );
    executable
}

fn bounded_execution(executable: &Path) -> Output {
    let mut child = Command::new(executable)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().unwrap(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            result => {
                // Reap before panicking so a missing work tick cannot leave a running child.
                let _ = child.kill();
                let output = child.wait_with_output();
                panic!(
                    "{} did not finish within the native execution bound: {result:?}; {output:?}",
                    executable.display()
                );
            }
        }
    }
}

fn assert_execution(executable: &Path, stdout: &[u8], error: Option<&str>) {
    let output = bounded_execution(executable);
    assert_eq!(
        output.status.code(),
        Some(if error.is_some() { 1 } else { 0 }),
        "{output:?}"
    );
    assert_eq!(
        output.stdout,
        stdout,
        "{}: {output:?}",
        executable.display()
    );
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(
        stderr
            .lines()
            .filter(|line| *line == "resources-zero-and-order-ok")
            .count(),
        1,
        "{stderr}"
    );
    if let Some(error) = error {
        assert!(stderr.contains(error), "expected {error}: {stderr}");
    }
}

fn native_case(
    name: &str,
    profile: &str,
    source: &str,
    limits: &[&str],
    stdout: &[u8],
    error: Option<&str>,
    releases: &[usize],
) {
    let dir = TestDir::new(name);
    let input = dir.join("main.kh");
    let llvm = dir.join("main.ll");
    fs::write(&input, source).unwrap();
    successful(
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("build")
            .arg(&input)
            .args([
                "--language-profile",
                profile,
                "--native-contract",
                CONTRACT,
                "--emit",
                "llvm",
            ])
            .args(limits)
            .arg("-o")
            .arg(&llvm),
    );
    let executable = link(&dir, &llvm, releases);
    assert_execution(&executable, stdout, error);
}

#[test]
fn explicit_cli_executable_build_runs_the_selected_unicode_extent() {
    let dir = TestDir::new("cli-executable");
    let input = dir.join("main.kh");
    let executable = dir.join("main");
    fs::write(&input, r#"fn read(in t Text)->i64 effects[trap]{t text.scalars} fn main() effects[allocation trap host-io]{"İ😀\0" let t t 2 6 text.slice.with {read} t text.len + println}"#).unwrap();
    successful(
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("build")
            .arg(&input)
            .args([
                "--language-profile",
                VIEWS,
                "--native-contract",
                CONTRACT,
                "--experimental-llvm",
                "--native-view-heap-bytes",
                "7",
                "--native-view-owners",
                "1",
                "-o",
            ])
            .arg(&executable),
    );
    let output = successful(&mut Command::new(&executable));
    assert_eq!(output.stdout, b"8\n");
}

#[test]
fn unicode_and_nested_byte_views_fit_one_owner_and_exact_payload_bytes() {
    native_case(
        "unicode-in-call",
        VIEWS,
        r#"fn read(in t Text)->i64 effects[trap]{t text.scalars} fn main() effects[allocation trap host-io]{"İ😀\0" let t t 2 6 text.slice.with {read} t text.len + println}"#,
        &["--native-view-heap-bytes", "7", "--native-view-owners", "1"],
        b"8\n",
        None,
        &[7],
    );
    native_case(
        "nested-bytes",
        VIEWS,
        r#"fn read(in b Bytes)->i64 effects[trap]{b 0 bytes.get} fn main() effects[allocation trap host-io]{b"\xff\xc4\xb0\0" 1 4 bytes.slice.with {1 3 bytes.slice.with {read println}}}"#,
        &["--native-view-heap-bytes", "4", "--native-view-owners", "1"],
        b"176\n",
        None,
        &[4],
    );
    native_case(
        "nul-and-empty",
        VIEWS,
        r#"fn main() effects[allocation trap host-io]{"İ\0😀" let t t 2 3 text.slice.with {text.print} t 7 7 text.slice.with {text.len println}}"#,
        &["--native-view-heap-bytes", "7", "--native-view-owners", "1"],
        b"\x000\n",
        None,
        &[7],
    );
}

#[test]
fn explicit_copy_still_charges_both_payload_and_owner_quotas() {
    let source = r#"fn main() effects[allocation trap host-io]{"İ😀\0" let t t 2 6 text.slice.copy text.scalars t text.len + println}"#;
    native_case(
        "copy-heap-quota",
        VIEWS,
        source,
        &["--native-view-heap-bytes", "7", "--native-view-owners", "2"],
        b"",
        Some("R105"),
        &[7],
    );
    native_case(
        "copy-owner-quota",
        VIEWS,
        source,
        &[
            "--native-view-heap-bytes",
            "11",
            "--native-view-owners",
            "1",
        ],
        b"",
        Some("R105"),
        &[7],
    );
    native_case(
        "copy-admitted",
        VIEWS,
        source,
        &[
            "--native-view-heap-bytes",
            "11",
            "--native-view-owners",
            "2",
        ],
        b"8\n",
        None,
        &[4, 7],
    );
}

#[test]
fn generic_views_and_nested_active_record_payloads_keep_disjoint_siblings_usable() {
    native_case(
        "generic-view",
        VIEWS,
        r#"word count generic[T] where[T Copy][T Text -- T i64] effects[trap]{0 4 text.slice.with {text.scalars}} fn main() effects[allocation trap host-io]{42 "😀" generic.call count[i64] + println}"#,
        &[],
        b"43\n",
        None,
        &[4],
    );
    native_case(
        "generic-record-in-nested-sum",
        VARIANTS,
        r#"record P generic[T] where[T Copy]{text Text,bytes Bytes,n T} enum Inner generic[T] where[T Copy]{Owned P[T],Meta T} enum Outer generic[T] where[T Copy]{Wrapped Inner[T],Meta T} word read generic[T] where[T Copy][Outer[T] -- i64] effects[trap]{enum.match Outer[T]{Wrapped{enum.match Inner[T]{Owned{let p p field.with P[T] text in {2 6 text.slice.with {text.scalars p field.take P[T] bytes bytes.len +}}} Meta{drop 0}}} Meta{drop 0}}} fn main() effects[allocation trap host-io]{"İ😀" b"\xff\0" true record.new P[bool] enum.new Inner[bool] Owned enum.new Outer[bool] Wrapped generic.call read[bool] println}"#,
        &[],
        b"3\n",
        None,
        &[2, 6],
    );
    native_case(
        "branch-in-view",
        VIEWS,
        r#"fn main() effects[allocation trap host-io]{"İ😀" let t t 0 6 text.slice.with {true if{2 6 text.slice.with {text.scalars}}else{text.scalars}} t text.len + println}"#,
        &[],
        b"7\n",
        None,
        &[6],
    );
}

#[test]
fn returned_unknown_owning_sums_and_loop_case_changes_drop_only_active_payloads() {
    let declarations = r#"enum Inner{T Text,N i64} enum Outer{W Inner,N i64} fn make(flag bool)->Outer effects[allocation trap]{flag if{"İ😀" enum.new Inner T}else{7 enum.new Inner N} enum.new Outer W}"#;
    native_case(
        "returned-text",
        VARIANTS,
        &format!("{declarations} fn main()->Outer effects[allocation trap]{{true make}}"),
        &[],
        b"",
        None,
        &[6],
    );
    native_case(
        "returned-scalar",
        VARIANTS,
        &format!("{declarations} fn main()->Outer effects[allocation trap]{{false make}}"),
        &[],
        b"",
        None,
        &[],
    );
    native_case(
        "loop-case-change",
        VARIANTS,
        r#"record Empty {} enum Inner{T Text,N i64} enum Outer{W Inner,E Empty} fn make()->Outer effects[]{7 enum.new Inner N enum.new Outer W} fn main() effects[allocation trap nontermination-possible host-io]{make 0 while{dup 3 <}{1 + swap enum.match Outer{W{enum.match Inner{T{0 4 text.slice.with {text.scalars drop}} N{drop}}} E{drop}} dup 1 == if{"😀" enum.new Inner T enum.new Outer W}else{9 enum.new Inner N enum.new Outer W} swap} swap drop println}"#,
        &[],
        b"3\n",
        None,
        &[4],
    );
}

#[test]
fn boundary_trap_and_decode_failure_drain_views_before_initialized_owners() {
    native_case(
        "utf8-boundary",
        VIEWS,
        r#"fn main() effects[allocation trap]{"İ😀" 1 6 text.slice.with {text.len drop}}"#,
        &[],
        b"",
        Some("TX103"),
        &[6],
    );
    native_case(
        "negative-range",
        VIEWS,
        r#"fn main() effects[allocation trap]{b"\xff" -1 1 bytes.slice.with {bytes.len drop}}"#,
        &[],
        b"",
        Some("TX101"),
        &[1],
    );
    native_case(
        "active-sum-trap",
        VARIANTS,
        r#"enum Inner{T Text,N i64} enum Outer{W Inner,N i64} fn read(take e Outer) effects[trap host-io]{e enum.match Outer{W{enum.match Inner{T{0 4 text.slice.with {text.scalars println trap}} N{drop}}} N{drop}}} fn main() effects[allocation trap host-io]{"😀" enum.new Inner T enum.new Outer W read}"#,
        &[],
        b"1\n",
        Some("R012"),
        &[4],
    );
    native_case(
        "active-sum-decode",
        VARIANTS,
        r#"enum U{B Bytes,N i64} fn read(take u U) effects[allocation trap host-io]{u enum.match U{B{0 2 bytes.slice.with {"\0" text.print bytes.copy bytes.decode drop}} N{drop}}} fn main() effects[allocation trap host-io]{b"\0\xff" enum.new U B read}"#,
        &[],
        b"\x00",
        Some("TX102"),
        &[1, 2, 2],
    );
}

#[test]
fn view_controls_reuse_after_scope_but_nested_views_work_and_frames_remain_bounded() {
    native_case(
        "control-reuse",
        VIEWS,
        r#"fn main() effects[allocation trap host-io]{"x" let t t 0 1 text.slice.with {text.len println} t 0 1 text.slice.with {text.len println}}"#,
        &["--native-view-controls", "1"],
        b"1\n1\n",
        None,
        &[1],
    );
    native_case(
        "control-quota",
        VIEWS,
        r#"fn main() effects[allocation trap host-io]{"x" 0 1 text.slice.with {0 1 text.slice.with {text.len println}}}"#,
        &["--native-view-controls", "1"],
        b"",
        Some("R105"),
        &[1],
    );
    native_case(
        "loop-work-quota",
        VIEWS,
        r#"fn main() effects[allocation trap nontermination-possible]{"x" let t 0 while{dup 10000 <}{1 + t 0 1 text.slice.with {text.len drop}} drop}"#,
        &["--native-view-work", "1000"],
        b"",
        Some("R100"),
        &[1],
    );
    native_case(
        "native-frame-quota",
        VIEWS,
        r#"fn rec(n i64,in t Text)->i64 effects[trap nontermination-possible]{n 0 > if{t 0 1 text.slice.with {n 1 - swap rec}}else{t text.len}} fn main() effects[allocation trap host-io nontermination-possible]{1000 "x" rec println}"#,
        &[],
        b"",
        Some("R101"),
        &[1],
    );
}

#[test]
fn instruction_free_infinite_loop_exhausts_native_terminator_work() {
    native_case(
        "terminator-only-work",
        VIEWS,
        "fn main() -> bool effects [nontermination-possible] { true while { dup } {} }",
        &["--native-view-work", "32"],
        b"",
        Some("R100"),
        &[],
    );
}

fn rejected_build(profile: &str, source: &str, options: &[&str], diagnostic: &str) {
    let dir = TestDir::new("rejected-build");
    let input = dir.join("main.kh");
    let artifact = dir.join("artifact");
    fs::write(&input, source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&input)
        .args(["--language-profile", profile])
        .args(options)
        .arg("-o")
        .arg(&artifact)
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "{profile} {options:?}: {output:?}"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(diagnostic),
        "{output:?}"
    );
    assert!(
        !artifact.exists(),
        "rejected route published {}",
        artifact.display()
    );
    assert!(
        !artifact.with_extension("web.json").exists(),
        "rejected route published Wasm metadata"
    );
}

#[test]
fn old_routes_stay_closed_and_explicit_contract_grants_no_other_target_or_adapter() {
    for (profile, old_error) in [(VIEWS, "TX900"), (VARIANTS, "B001")] {
        for options in [vec!["--emit", "llvm"], vec!["--experimental-llvm"]] {
            rejected_build(profile, "fn main() effects[]{}", &options, old_error);
        }
        for options in [
            vec!["--native-contract", CONTRACT, "--target", "wasm32-web"],
            vec!["--native-contract", CONTRACT, "--emit", "mlir"],
            vec![
                "--native-contract",
                CONTRACT,
                "--emit",
                "c-header",
                "--export",
                "main=view_main",
            ],
            vec![
                "--native-contract",
                CONTRACT,
                "--emit",
                "c-llvm",
                "--export",
                "main=view_main",
            ],
            vec!["--native-contract", CONTRACT],
        ] {
            rejected_build(
                profile,
                "fn main() effects[]{}",
                &options,
                "no target/C/package/JIT grant",
            );
        }
        let checked = khan::compile_with_profile(
            "fn main() effects[]{}",
            &Default::default(),
            if profile == VIEWS {
                khan::check::LanguageProfile::TextViewsExperiment0
            } else {
                khan::check::LanguageProfile::TextViewsVariantsExperiment0
            },
        )
        .unwrap();
        assert_eq!(
            khan::native::emit_checked_llvm(&checked, "main")
                .unwrap_err()
                .code,
            "J002"
        );
    }
    rejected_build(
        "text-bytes-experiment-0",
        "fn main() effects[]{}",
        &["--native-contract", CONTRACT, "--emit", "llvm"],
        "NV001",
    );
    rejected_build(
        VIEWS,
        "fn main() effects[]{}",
        &["--emit", "llvm", "--native-view-controls", "1"],
        "ceilings require explicit",
    );

    let dir = TestDir::new("adapter-boundaries");
    let artifact = dir.join("artifact");
    let output = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&dir.0)
        .args(["--native-contract", CONTRACT, "--experimental-llvm", "-o"])
        .arg(&artifact)
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("unknown package option --native-contract"),
        "{output:?}"
    );
    assert!(!artifact.exists());
    let output = Command::new(env!("CARGO_BIN_EXE_khan"))
        .args([
            "repl",
            "--language-profile",
            VIEWS,
            "--execution",
            "experimental-llvm-orc",
            "--native-contract",
            CONTRACT,
        ])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("unsupported repl option --native-contract"),
        "{output:?}"
    );
}

#[test]
fn ceilings_and_records_containing_sums_fail_before_artifact_publication() {
    for (flag, value) in [
        ("--native-view-heap-bytes", "16777217"),
        ("--native-view-owners", "4097"),
        ("--native-view-controls", "0"),
        ("--native-view-controls", "1025"),
        ("--native-view-work", "262145"),
    ] {
        rejected_build(
            VIEWS,
            "fn main() effects[]{}",
            &["--native-contract", CONTRACT, "--emit", "llvm", flag, value],
            "NV002",
        );
    }
    rejected_build(
        VARIANTS,
        "enum E{T Text,N i64} record R{e E} fn main() effects[]{}",
        &["--native-contract", CONTRACT, "--emit", "llvm"],
        "NV003",
    );
}

// Direct private-runtime controls use a minimal typed v2 fixture, not parsed LLVM.
// These calls are not a public C ABI or a permission to link C through the CLI.
const C_CONTROLS: &str = r#"#include <stdint.h>
#include <stdio.h>
extern int64_t khan_partial_types_register_v1(const uint8_t *, int64_t);
extern int64_t khan_partial_types_register_v2(const uint8_t *, int64_t);
extern int64_t khan_partial_types_register_views_v1(const uint8_t *, int64_t, int64_t, int64_t, int64_t, int64_t);
extern int64_t khan_octets_new_v1(uint32_t, const uint8_t *, int64_t);
extern int64_t khan_octets_move_v1(int64_t, uint32_t);
extern void khan_octets_drop_v1(int64_t, uint32_t, uint8_t);
extern int64_t khan_octets_convert_v1(int64_t, uint32_t);
extern int64_t khan_octets_len_v1(int64_t, uint32_t);
extern int64_t khan_octets_view_begin_v1(int64_t, uint32_t, int64_t, int64_t);
extern void khan_octets_view_end_v1(int64_t);
extern int64_t khan_octets_view_len_v1(int64_t, uint32_t);
extern int64_t khan_octets_view_scalar_v1(int64_t, int64_t);
static uint8_t typed[160];
static uint8_t legacy[112];
static void put32(uint8_t *bytes, uint32_t at, uint32_t value) {
    for (uint32_t i = 0; i < 4; ++i) bytes[at + i] = (uint8_t)(value >> (8 * i));
}
static void tables(void) {
    put32(typed, 0, 0x3254504b); typed[4] = 2;
    put32(typed, 8, sizeof typed); put32(typed, 12, 2); put32(typed, 20, 64);
    typed[64] = 1; put32(typed, 96, 2);
    typed[112] = 2; put32(typed, 144, 3);
    put32(legacy, 0, 0x3154504b); legacy[4] = 1;
    put32(legacy, 8, sizeof legacy); put32(legacy, 12, 1); put32(legacy, 20, 64);
    legacy[64] = 1; put32(legacy, 100, 6);
}
static int64_t setup(void) {
    khan_partial_types_register_views_v1(typed, sizeof typed, 6, 1, 8, 262144);
    return khan_octets_new_v1(1, (const uint8_t[]){196,176,240,159,152,128}, 6);
}
"#;

fn c_case(name: &str, body: &str, stdout: &[u8], error: Option<&str>, releases: &[usize]) {
    let dir = TestDir::new(name);
    let input = dir.join("main.c");
    fs::write(
        &input,
        format!("{C_CONTROLS}\nint main(void) {{ tables(); {body} return 0; }}\n"),
    )
    .unwrap();
    let executable = link(&dir, &input, releases);
    assert_execution(&executable, stdout, error);
}

#[test]
fn private_runtime_separates_legacy_registrars_and_authenticates_view_tokens() {
    c_case(
        "old-v1-upgrade",
        "khan_partial_types_register_v1(legacy, sizeof legacy); khan_partial_types_register_views_v1(typed, sizeof typed, 6, 1, 8, 262144);",
        b"",
        Some("R106"),
        &[],
    );
    c_case(
        "old-v2-upgrade",
        "khan_partial_types_register_v2(typed, sizeof typed); khan_partial_types_register_views_v1(typed, sizeof typed, 6, 1, 8, 262144);",
        b"",
        Some("R106"),
        &[],
    );
    c_case(
        "old-v2-view",
        "khan_partial_types_register_v2(typed, sizeof typed); int64_t t = khan_octets_new_v1(1, (const uint8_t *)\"x\", 1); khan_octets_view_begin_v1(t, 1, 0, 1);",
        b"",
        Some("R106"),
        &[1],
    );
    c_case(
        "typed-fixture-positive",
        "int64_t t = setup(); int64_t v = khan_octets_view_begin_v1(t, 1, 2, 6); printf(\"%lld %lld\\n\", (long long)khan_octets_view_len_v1(v, 1), (long long)khan_octets_view_scalar_v1(v, 0)); khan_octets_view_end_v1(v); khan_octets_drop_v1(t, 1, 0);",
        b"4 128512\n",
        None,
        &[6],
    );
    for (name, body) in [
        (
            "owner-move",
            "int64_t t = setup(); khan_octets_view_begin_v1(t, 1, 2, 6); khan_octets_move_v1(t, 1);",
        ),
        (
            "owner-drop",
            "int64_t t = setup(); khan_octets_view_begin_v1(t, 1, 2, 6); khan_octets_drop_v1(t, 1, 0);",
        ),
        (
            "owner-convert",
            "int64_t t = setup(); khan_octets_view_begin_v1(t, 1, 2, 6); khan_octets_convert_v1(t, 1);",
        ),
        (
            "view-owned-drop",
            "int64_t t = setup(); int64_t v = khan_octets_view_begin_v1(t, 1, 2, 6); khan_octets_drop_v1(v, 1, 0);",
        ),
        (
            "view-owned-move",
            "int64_t t = setup(); int64_t v = khan_octets_view_begin_v1(t, 1, 2, 6); khan_octets_move_v1(v, 1);",
        ),
        (
            "parent-first",
            "int64_t t = setup(); int64_t v = khan_octets_view_begin_v1(t, 1, 2, 6); khan_octets_view_begin_v1(v, 1, 0, 4); khan_octets_view_end_v1(v);",
        ),
        (
            "stale-view",
            "int64_t t = setup(); int64_t v = khan_octets_view_begin_v1(t, 1, 2, 6); khan_octets_view_end_v1(v); khan_octets_view_len_v1(v, 1);",
        ),
        (
            "wrong-family",
            "int64_t t = setup(); int64_t v = khan_octets_view_begin_v1(t, 1, 2, 6); khan_octets_view_len_v1(v, 2);",
        ),
        (
            "old-query-view",
            "int64_t t = setup(); int64_t v = khan_octets_view_begin_v1(t, 1, 2, 6); khan_octets_len_v1(v, 1);",
        ),
        (
            "forged-view",
            "setup(); khan_octets_view_end_v1(INT64_MAX);",
        ),
    ] {
        c_case(name, body, b"", Some("R106"), &[6]);
    }
}
