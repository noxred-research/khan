//! The same checked source is run by the reference evaluator, a standalone AOT
//! executable (the `khan build --experimental-llvm` product) and every explicit
//! ORC path: one-entry checked compile, cold generation that publishes a
//! private object, a fresh loader that hits that object, an unchanged
//! incremental generation and a forced full generation. Output, trap code and
//! message, and cleanup must agree. Nothing here compares against a pinned
//! expectation alone: each source also states its exact expected observation.
#![cfg(all(
    target_arch = "x86_64",
    target_os = "linux",
    target_env = "gnu",
    target_has_atomic = "ptr"
))]

#[path = "common/shared_buffer_payloads.rs"]
mod shared_buffer_payloads;

use khan::{
    CheckedProgram,
    check::LanguageProfile,
    eval::{self, ResourceTrace, RunLimits},
    jit::{NativeFunction, ScalarJit},
};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

const SHARED: &str = "shared-ownership-experiment-0";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Failure {
    None,
    Trap(&'static str, &'static str),
}

#[derive(PartialEq, Eq, Debug)]
struct Observation {
    stdout: String,
    failure: Option<(String, String)>,
}

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "khan-aot-orc-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn checked(source: &str, profile: LanguageProfile) -> CheckedProgram {
    if profile == LanguageProfile::Legacy {
        return khan::compile(source).unwrap();
    }
    khan::generics::compile_with_profile(source, &Default::default(), &Default::default(), profile)
        .unwrap()
}

fn profile_of(flag: Option<&str>) -> LanguageProfile {
    match flag {
        None => LanguageProfile::Legacy,
        Some(SHARED) => LanguageProfile::SharedOwnershipExperiment0,
        Some(other) => panic!("unmapped profile {other}"),
    }
}

fn reference(program: &CheckedProgram) -> (Observation, Vec<usize>) {
    let mut sink = Vec::new();
    let mut trace = ResourceTrace::new(1024).unwrap();
    let result = eval::execute_with_resource_trace(
        program,
        "main",
        vec![],
        &RunLimits::default(),
        &mut trace,
    );
    // The trace-free streaming entry reports the output prefix of a trap.
    let streamed =
        eval::execute_with_writer(program, "main", vec![], &RunLimits::default(), &mut sink);
    assert_eq!(result.is_ok(), streamed.is_ok());
    let failure = streamed
        .err()
        .map(|d| (d.code.to_string(), d.message.to_string()));
    (
        Observation {
            stdout: String::from_utf8(sink).unwrap(),
            failure,
        },
        trace.releases().to_vec(),
    )
}

fn aot(source: &str, flag: Option<&str>) -> Observation {
    let scratch = Scratch::new();
    let input = scratch.0.join("main.kh");
    let binary = scratch.0.join("main.native");
    fs::write(&input, source).unwrap();
    let mut arguments = vec!["build", input.to_str().unwrap()];
    if let Some(flag) = flag {
        arguments.extend(["--language-profile", flag]);
    }
    arguments.extend(["--experimental-llvm", "-o", binary.to_str().unwrap()]);
    let build = Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(&arguments)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "AOT build failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&binary).output().unwrap();
    let stdout = String::from_utf8(run.stdout).unwrap();
    let stderr = String::from_utf8(run.stderr).unwrap();
    match run.status.code() {
        Some(0) => {
            assert_eq!(stderr, "", "successful AOT run wrote diagnostics");
            Observation {
                stdout,
                failure: None,
            }
        }
        // Terminal failure runs cleanup and exits with the failure status; a
        // corrupted cleanup would abort or signal instead.
        Some(1) => {
            let line = stderr.strip_suffix('\n').unwrap_or(&stderr);
            let (code, message) = line.split_once(": ").expect(&stderr);
            Observation {
                stdout,
                failure: Some((code.into(), message.into())),
            }
        }
        other => panic!(
            "AOT process ended with {other:?} / {:?}: {stderr}",
            run.status
        ),
    }
}

fn orc_run(function: &NativeFunction) -> (Observation, Vec<usize>) {
    match function.run(&[], &RunLimits::default()) {
        Ok(result) => {
            assert_eq!(result.live_buffer_handles, 0, "live handles after success");
            assert_eq!(result.live_buffer_bytes, 0, "live bytes after success");
            assert!(!result.cleanup_trace_truncated);
            assert!(result.values.is_empty());
            (
                Observation {
                    stdout: result.output,
                    failure: None,
                },
                result.released_bytes,
            )
        }
        Err(error) => {
            assert_eq!(error.live_buffer_handles, 0, "live handles after trap");
            assert_eq!(error.live_buffer_bytes, 0, "live bytes after trap");
            assert!(!error.cleanup_trace_truncated);
            (
                Observation {
                    stdout: error.output,
                    failure: Some((
                        error.diagnostic.code.to_string(),
                        error.diagnostic.message.to_string(),
                    )),
                },
                error.released_bytes,
            )
        }
    }
}

/// Every explicit ORC path; each function runs twice so an invocation that
/// leaves state behind would differ from its own first run.
fn orc(program: &CheckedProgram) -> Vec<(&'static str, Observation, Vec<usize>)> {
    let cache = Scratch::new();
    let cache_path = cache.0.join("objects");
    let mut all = Vec::new();
    let mut record = |label: &'static str, function: &NativeFunction| {
        let first = orc_run(function);
        let second = orc_run(function);
        assert_eq!(first, second, "{label}: second invocation differs");
        all.push((label, first.0, first.1));
    };
    {
        let jit = ScalarJit::load_pinned_local_llvm().unwrap();
        record("checked", &jit.compile(program, "main").unwrap());
    }
    {
        let jit = ScalarJit::load_pinned_local_llvm_with_cache(&cache_path).unwrap();
        let cold = jit.compile_generation(program).unwrap();
        assert!(!cold.incremental_stats().object_cache_hit);
        assert!(cold.incremental_stats().object_cache_published);
        record("cold-publish", &cold.function("main").unwrap());
        let unchanged = jit.compile_generation(program).unwrap();
        assert_eq!(unchanged.incremental_stats().compiled_functions, 0);
        record(
            "incremental-unchanged",
            &unchanged.function("main").unwrap(),
        );
        let full = jit.compile_generation_full(program).unwrap();
        record("full", &full.function("main").unwrap());
        assert!(jit.take_cache_diagnostics().is_empty());
        assert!(jit.take_cleanup_diagnostics().is_empty());
    }
    {
        let jit = ScalarJit::load_pinned_local_llvm_with_cache(&cache_path).unwrap();
        let warm = jit.compile_generation(program).unwrap();
        assert!(warm.incremental_stats().object_cache_hit);
        assert_eq!(warm.incremental_stats().compiled_functions, 0);
        record("cache-hit", &warm.function("main").unwrap());
        assert!(jit.take_cache_diagnostics().is_empty());
        assert!(jit.take_cleanup_diagnostics().is_empty());
    }
    all
}

fn assert_equivalent(name: &str, source: &str, flag: Option<&str>, stdout: &str, failure: Failure) {
    let program = checked(source, profile_of(flag));
    let expected = Observation {
        stdout: stdout.into(),
        failure: match failure {
            Failure::None => None,
            Failure::Trap(code, message) => Some((code.into(), message.into())),
        },
    };
    let (reference_observation, reference_releases) = reference(&program);
    assert_eq!(
        reference_observation.stdout, expected.stdout,
        "{name}: reference output"
    );
    assert_eq!(
        reference_observation.failure.as_ref().map(|f| &f.0),
        expected.failure.as_ref().map(|f| &f.0),
        "{name}: reference failure code"
    );
    assert_eq!(aot(source, flag), expected, "{name}: AOT");
    let paths = orc(&program);
    let baseline = &paths[0].2;
    for (label, observation, releases) in &paths {
        assert_eq!(observation, &expected, "{name}: ORC {label}");
        // Cleanup trace: every ORC path releases exactly the same reservations in order.
        assert_eq!(releases, baseline, "{name}: ORC {label} cleanup trace");
    }
    if flag.is_none() {
        // Legacy owned buffers have no shared storage: the reference reservation
        // trace is the exact same ordered release sequence.
        assert_eq!(
            &reference_releases, baseline,
            "{name}: reference vs ORC cleanup"
        );
    }
}

fn wrap(declarations: &str, body: &str) -> String {
    format!(
        "{declarations}\n\
         fn answer()->i64 effects [allocation trap nontermination-possible] {{{body}}}\n\
         fn main() effects [allocation trap nontermination-possible host-io] {{answer println}}"
    )
}

const FAMILIES: [(&str, &str, &str); 2] = [
    ("local", "LocalShared", "LocalWeak"),
    ("atomic", "AtomicShared", "AtomicWeak"),
];

#[test]
fn strong_weak_counts_empty_dead_weak_and_payload_loans_agree() {
    for (family, _, _) in FAMILIES {
        let counts = wrap(
            "",
            &format!(
                r#"
                17 {family}.shared.new[i64] let owner
                owner {family}.shared.downgrade[i64] let weak
                weak {family}.weak.retain[i64] let second_weak
                owner {family}.shared.retain[i64] let twin
                weak {family}.weak.upgrade.match[i64]
                    {{let hit hit {family}.shared.payload[i64] hit {family}.shared.drop[i64]}}
                    {{-100}}
                owner {family}.shared.try_unwrap.match[i64]
                    {{drop -200}}
                    {{{family}.shared.try_unwrap.match[i64]
                        {{drop -500}}
                        {{let same same {family}.shared.payload[i64] same {family}.shared.drop[i64]}}}}
                +
                twin {family}.shared.try_unwrap.match[i64] {{}} {{{family}.shared.drop[i64] -300}} +
                second_weak {family}.weak.upgrade.match[i64] {{{family}.shared.drop[i64] -400}} {{5}} +
                weak {family}.weak.drop[i64] second_weak {family}.weak.drop[i64]
                "#
            ),
        );
        assert_equivalent(
            &format!("{family} counts"),
            &counts,
            Some(SHARED),
            "56\n",
            Failure::None,
        );
        let dead = wrap(
            "",
            &format!(
                r#"
                {family}.weak.empty[i64] let empty
                empty {family}.weak.retain[i64] let empty_copy
                empty_copy {family}.weak.upgrade.match[i64] {{{family}.shared.drop[i64] -10}} {{11}}
                9 {family}.shared.new[i64] let strong
                strong {family}.shared.downgrade[i64] let dead
                strong {family}.shared.drop[i64]
                dead {family}.weak.retain[i64] let dead_copy
                dead_copy {family}.weak.upgrade.match[i64] {{{family}.shared.drop[i64] -20}} {{13}} +
                empty {family}.weak.drop[i64] empty_copy {family}.weak.drop[i64]
                dead {family}.weak.drop[i64] dead_copy {family}.weak.drop[i64]
                41 {family}.shared.new[i64] let original
                original {family}.shared.payload[i64] drop
                original let moved
                moved {family}.shared.try_unwrap.match[i64] {{1 +}} {{{family}.shared.drop[i64] -1}} +
                "#
            ),
        );
        assert_equivalent(
            &format!("{family} dead and empty weak"),
            &dead,
            Some(SHARED),
            "66\n",
            Failure::None,
        );
    }
}

#[test]
fn owned_text_bytes_records_variants_and_mixed_families_agree() {
    for (family, _, _) in FAMILIES {
        let bundle = wrap(
            "record Bundle {text Text, bytes Bytes, marker i64} record Empty {}",
            &format!(
                r#"
                "hé\0λ" b"\x00\x80\xff" 29 record.new Bundle
                {family}.shared.new[Bundle] let owner
                owner {family}.shared.payload[Bundle] let view
                view field.get Bundle marker
                view field.with Bundle text in {{text.len}} +
                view field.with Bundle bytes in {{2 bytes.get}} + view drop
                owner {family}.shared.try_unwrap.match[Bundle]
                    {{let extracted extracted field.with Bundle text in {{text.scalars}} extracted drop}}
                    {{{family}.shared.drop[Bundle] -1000}} +
                record.new Empty {family}.shared.new[Empty] let empty
                empty {family}.shared.downgrade[Empty] let weak
                empty {family}.shared.try_unwrap.match[Empty] {{drop 41}} {{{family}.shared.drop[Empty] -100}} +
                weak {family}.weak.upgrade.match[Empty] {{{family}.shared.drop[Empty] -200}} {{1}} +
                weak {family}.weak.drop[Empty]
                "#
            ),
        );
        assert_equivalent(
            &format!("{family} bundle"),
            &bundle,
            Some(SHARED),
            "336\n",
            Failure::None,
        );
    }
    let declarations = "enum Choice {Textual Text, Number i64} record Links {local LocalShared[Choice], atomic AtomicShared[Choice], local_weak LocalWeak[Choice], atomic_weak AtomicWeak[Choice]}";
    for (family, _, _) in FAMILIES {
        for (constructor, value) in [
            ("\"owned\" enum.new Choice Textual", 25),
            ("73 enum.new Choice Number", 365),
        ] {
            let source = wrap(
                declarations,
                &format!(
                    r#"
                    {constructor} local.shared.new[Choice] let local_owner
                    {constructor} atomic.shared.new[Choice] let atomic_owner
                    local_owner local.shared.retain[Choice]
                    atomic_owner atomic.shared.retain[Choice]
                    local_owner local.shared.downgrade[Choice]
                    atomic_owner atomic.shared.downgrade[Choice]
                    record.new Links {family}.shared.new[Links] let parent
                    local_owner local.shared.drop[Choice] atomic_owner atomic.shared.drop[Choice]
                    parent {family}.shared.payload[Links] let view
                    view field.with Links local in {{local.shared.payload[Choice] enum.match Choice {{Textual {{text.len}} Number {{}}}}}}
                    view field.with Links atomic in {{atomic.shared.payload[Choice] enum.match Choice {{Textual {{text.len}} Number {{}}}}}} +
                    view field.with Links local_weak in {{local.weak.upgrade.match[Choice]
                        {{let hit hit local.shared.payload[Choice] enum.match Choice {{Textual {{text.len}} Number {{}}}} hit local.shared.drop[Choice]}}
                        {{-100}}}} +
                    view field.with Links atomic_weak in {{atomic.weak.upgrade.match[Choice]
                        {{let hit hit atomic.shared.payload[Choice] enum.match Choice {{Textual {{text.len}} Number {{}}}} hit atomic.shared.drop[Choice]}}
                        {{-200}}}} + view drop
                    parent {family}.shared.drop[Links]
                    {constructor} {family}.shared.new[Choice]
                    {family}.shared.try_unwrap.match[Choice]
                        {{enum.match Choice {{Textual {{let text text text.len text drop}} Number {{}}}}}}
                        {{{family}.shared.drop[Choice] -1000}} +
                    "#
                ),
            );
            let expected = format!("{value}\n");
            assert_equivalent(
                &format!("{family} mixed {constructor}"),
                &source,
                Some(SHARED),
                &expected,
                Failure::None,
            );
        }
    }
}

#[test]
fn returned_loans_lexical_views_and_buffer_payloads_agree() {
    for (family, strong, weak) in FAMILIES {
        let declarations = format!(
            r#"
            record Node {{text Text, next {weak}[Node], child {strong}[i64], marker i64}}
            fn text(in node Node)->in node.text Text effects [] {{node field.borrow Node text in}}
            fn view(in owner {strong}[Node])->in owner.payload.text Text effects [] {{owner {family}.shared.payload[Node] text}}
            fn relay(in owner {strong}[Node])->in owner.payload.text Text effects [] {{owner view}}
            fn renew(take node Node)->Node effects [] {{node field.take Node text node field.init Node text node}}
            "#
        );
        let source = wrap(
            &declarations,
            &format!(
                r#"
                "payload" {family}.weak.empty[Node] 7 {family}.shared.new[i64] 19 record.new Node renew
                {family}.shared.new[Node] let owner
                owner relay let borrowed
                borrowed text.len borrowed 1 4 text.slice.with {{text.len}} + borrowed drop
                owner {family}.shared.payload[Node] let node_view
                node_view field.with Node next in {{
                    {family}.weak.upgrade.match[Node] {{{family}.shared.drop[Node] -1000}} {{1}}
                }} + node_view drop
                owner {family}.shared.try_unwrap.match[Node]
                    {{let node node field.get Node marker node drop}}
                    {{{family}.shared.drop[Node] -100}} +
                "#
            ),
        );
        assert_equivalent(
            &format!("{family} returned loans"),
            &source,
            Some(SHARED),
            "30\n",
            Failure::None,
        );
        assert_equivalent(
            &format!("{family} buffer payload"),
            &shared_buffer_payloads::direct(family, strong),
            Some(SHARED),
            "158\n",
            Failure::None,
        );
    }
}

#[test]
fn legacy_owned_buffers_and_their_cleanup_trace_agree_with_the_reference() {
    for (source, stdout, failure) in [
        (
            include_str!("../examples/buffers.kh"),
            "10\n4\n4\n",
            Failure::None,
        ),
        (
            "fn main(){3 buffer.new let b b 0 5 buffer.set b 0 buffer.get println 4 buffer.new let c c 1 buffer.get println}",
            "5\n0\n",
            Failure::None,
        ),
        (
            "fn main(){3 buffer.new let b b 0 5 buffer.set b 0 buffer.get println 2 buffer.new let c c 7 buffer.get println}",
            "5\n",
            Failure::Trap("R005", "buffer index out of bounds"),
        ),
        (
            "fn main(){3 buffer.new let b 9 println 1 0 / println}",
            "9\n",
            Failure::Trap("R001", "division or remainder by zero"),
        ),
    ] {
        assert_equivalent("legacy buffers", source, None, stdout, failure);
    }
}

#[test]
fn traps_with_live_shared_owners_report_the_same_failure_output_and_cleanup() {
    for (family, strong, _) in FAMILIES {
        let live = format!(
            r#"
            "live" {family}.shared.new[Text] let owner
            owner {family}.shared.downgrade[Text] let weak
            2 buffer.new let buffer
            "before\0λ" text.print
            owner {family}.shared.payload[Text] text.len println
            "#
        );
        for (name, tail, stdout, failure) in [
            (
                "explicit trap",
                "trap",
                "before\0λ4\n",
                Failure::Trap("R012", "explicit trap"),
            ),
            (
                "division",
                "1 0 / println",
                "before\0λ4\n",
                Failure::Trap("R001", "division or remainder by zero"),
            ),
            (
                "buffer bounds",
                "buffer 9 buffer.get println",
                "before\0λ4\n",
                Failure::Trap("R005", "buffer index out of bounds"),
            ),
        ] {
            let source = format!(
                "fn main() effects [allocation trap nontermination-possible host-io] {{{live} {tail}}}"
            );
            assert_equivalent(
                &format!("{family} {name}"),
                &source,
                Some(SHARED),
                stdout,
                failure,
            );
        }
        // The trap happens in a callee while the caller frame and an extracted
        // payload are live; every outstanding owner is released.
        let nested = format!(
            r#"
            fn inner(in owner {strong}[Text]) effects [trap host-io] {{
                owner {family}.shared.payload[Text] text.len println
                trap
            }}
            fn main() effects [allocation trap nontermination-possible host-io] {{
                "frame" {family}.shared.new[Text] let owner
                owner {family}.shared.retain[Text] let twin
                "extra" {family}.shared.new[Text]
                {family}.shared.try_unwrap.match[Text]
                    {{let extracted extracted text.len println owner inner extracted drop}}
                    {{{family}.shared.drop[Text]}}
                twin {family}.shared.drop[Text] owner {family}.shared.drop[Text]
            }}
            "#
        );
        assert_equivalent(
            &format!("{family} nested trap"),
            &nested,
            Some(SHARED),
            "5\n5\n",
            Failure::Trap("R012", "explicit trap"),
        );
    }
}

#[test]
fn nested_buffer_payload_sums_edges_and_recovery_modes_agree() {
    for (family, _, _) in FAMILIES {
        for (name, source, stdout, failure) in [
            (
                "nested full",
                shared_buffer_payloads::nested(family, true),
                "112\n",
                Failure::None,
            ),
            (
                "nested number",
                shared_buffer_payloads::nested(family, false),
                "146\n",
                Failure::None,
            ),
            (
                "mixed-family edges",
                shared_buffer_payloads::edges(family),
                "45\n",
                Failure::None,
            ),
            (
                "recovery healthy",
                shared_buffer_payloads::recovery(family, 0),
                "beforeafter42\n",
                Failure::None,
            ),
            (
                "recovery trap",
                shared_buffer_payloads::recovery(family, 1),
                "before",
                Failure::Trap("R012", "explicit trap"),
            ),
            (
                "recovery bounds",
                shared_buffer_payloads::recovery(family, 2),
                "before",
                Failure::Trap("R005", "buffer index out of bounds"),
            ),
        ] {
            assert_equivalent(
                &format!("{family} {name}"),
                &source,
                Some(SHARED),
                stdout,
                failure,
            );
        }
    }
}
