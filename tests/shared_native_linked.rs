//! Real source -> checked KIR -> LLVM/MLIR -> staged runtime -> linked execution.
//! These fixtures do not grant source cross-thread or foreign ABI authority.
#![cfg(all(
    target_arch = "x86_64",
    target_os = "linux",
    target_env = "gnu",
    target_has_atomic = "ptr"
))]

#[path = "common/shared_buffer_payloads.rs"]
mod shared_buffer_payloads;

use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const PROFILE: &str = "shared-ownership-experiment-0";

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let serial = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "khan-shared-linked-{}-{nonce}-{serial}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create {}: {error}", path.display()),
            }
        }
    }
    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn success(command: &mut Command) -> Output {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("{command:?}: {error}"));
    assert!(output.status.success(), "{command:?}: {output:?}");
    output
}

fn build(source: &str, experimental_llvm: bool, directory: &Fixture) -> PathBuf {
    let input = directory.join("source.kh");
    let output = directory.join(if experimental_llvm { "native" } else { "mlir" });
    fs::write(&input, source).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_khan"));
    command
        .arg("build")
        .arg(&input)
        .args(["--language-profile", PROFILE]);
    if experimental_llvm {
        command.arg("--experimental-llvm");
    }
    success(command.arg("-o").arg(&output));
    output
}

fn both(source: &str, expected: &[u8]) {
    for experimental in [true, false] {
        let directory = Fixture::new();
        let output = success(&mut Command::new(build(source, experimental, &directory)));
        assert_eq!(output.stdout, expected, "LLVM experimental={experimental}");
        assert!(output.stderr.is_empty(), "{output:?}");
    }
}

fn checked_source(declarations: &str, body: &str) -> String {
    format!(
        "{declarations}\nfn check()->i64 effects [allocation trap nontermination-possible] {{{body}}}\nfn main() effects [allocation trap nontermination-possible host-io] {{check println}}"
    )
}

#[test]
fn shared_scalar_widths_boolean_storage_and_signed_float_zero_survive_moves() {
    for family in ["local", "atomic"] {
        let source = format!(
            r#"
            fn main() effects [allocation trap nontermination-possible host-io] {{
                true {family}.shared.new[bool]
                {family}.shared.try_unwrap.match[bool] {{println}} {{{family}.shared.drop[bool]}}
                -2147483648i32 {family}.shared.new[i32]
                {family}.shared.try_unwrap.match[i32] {{println}} {{{family}.shared.drop[i32]}}
                -9223372036854775808 {family}.shared.new[i64]
                {family}.shared.try_unwrap.match[i64] {{println}} {{{family}.shared.drop[i64]}}
                -0.0f32 {family}.shared.new[f32]
                {family}.shared.try_unwrap.match[f32] {{println}} {{{family}.shared.drop[f32]}}
                -0.0f64 {family}.shared.new[f64]
                {family}.shared.try_unwrap.match[f64] {{println}} {{{family}.shared.drop[f64]}}
            }}
        "#
        );
        both(
            &source,
            b"true\n-2147483648\n-9223372036854775808\n-0\n-0\n",
        );
    }
}

#[test]
fn zero_size_source_payload_keeps_real_nonempty_control_and_tagged_extraction() {
    for family in ["local", "atomic"] {
        let source = checked_source(
            "record Empty {}",
            &format!(
                r#"
            record.new Empty {family}.shared.new[Empty] let owner
            owner {family}.shared.downgrade[Empty] let weak
            owner {family}.shared.try_unwrap.match[Empty]
                {{drop 41}} {{{family}.shared.drop[Empty] -100}}
            weak {family}.weak.upgrade.match[Empty]
                {{{family}.shared.drop[Empty] -200}} {{1}} +
            weak {family}.weak.drop[Empty]
        "#
            ),
        );
        both(&source, b"42\n");
    }
}

#[test]
fn actual_count_outcomes_and_same_input_failed_unwrap_reach_linked_branches() {
    for family in ["local", "atomic"] {
        let source = checked_source(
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
        both(&source, b"56\n");
    }
}

#[test]
fn real_unicode_nul_octets_record_layout_and_extraction_preserve_owned_values() {
    for family in ["local", "atomic"] {
        let source = checked_source(
            "record Bundle {text Text, bytes Bytes, marker i64}",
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
        "#
            ),
        );
        both(&source, b"294\n");
    }
}

#[test]
fn every_variant_arm_and_nested_mixed_family_handles_keep_actual_storage() {
    let declarations = "enum Choice {Textual Text, Number i64} record Links {local LocalShared[Choice], atomic AtomicShared[Choice], local_weak LocalWeak[Choice], atomic_weak AtomicWeak[Choice]}";
    for family in ["local", "atomic"] {
        for (constructor, expected) in [
            ("\"owned\" enum.new Choice Textual", b"10\n".as_slice()),
            ("73 enum.new Choice Number", b"146\n".as_slice()),
        ] {
            let source = checked_source(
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
                local_owner local.shared.drop[Choice]
                atomic_owner atomic.shared.drop[Choice]
                parent {family}.shared.payload[Links] let view
                view field.with Links local in {{
                    local.shared.payload[Choice]
                    enum.match Choice {{Textual {{text.len}} Number {{}}}}
                }}
                view field.with Links atomic in {{
                    atomic.shared.payload[Choice]
                    enum.match Choice {{Textual {{text.len}} Number {{}}}}
                }} + view drop
                parent {family}.shared.drop[Links]
            "#
                ),
            );
            both(&source, expected);
        }
    }
}

#[test]
fn recursive_weak_metadata_sparse_fields_and_returned_views_keep_origin_pinned() {
    for (family, strong, weak) in [
        ("local", "LocalShared", "LocalWeak"),
        ("atomic", "AtomicShared", "AtomicWeak"),
    ] {
        let declarations = format!(
            r#"
            record Node {{text Text, next {weak}[Node], child {strong}[i64], marker i64}}
            fn text(in node Node)->in node.text Text effects [] {{node field.borrow Node text in}}
            fn view(in owner {strong}[Node])->in owner.payload.text Text effects [] {{
                owner {family}.shared.payload[Node] text
            }}
            fn relay(in owner {strong}[Node])->in owner.payload.text Text effects [] {{owner view}}
            fn renew(take node Node)->Node effects [] {{
                node field.take Node text node field.init Node text node
            }}
        "#
        );
        let source = checked_source(
            &declarations,
            &format!(
                r#"
            "payload" {family}.weak.empty[Node] 7 {family}.shared.new[i64] 19 record.new Node renew
            {family}.shared.new[Node] let owner
            owner relay let borrowed_text
            borrowed_text text.len borrowed_text 1 4 text.slice.with {{text.len}} + borrowed_text drop
            owner {family}.shared.try_unwrap.match[Node]
                {{let node node field.get Node marker node drop}}
                {{{family}.shared.drop[Node] -100}} +
        "#
            ),
        );
        both(&source, b"29\n");
    }
}

#[test]
fn calls_loops_and_dead_empty_weak_use_real_lifetimes() {
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let declarations = format!(
            r#"
            word keep generic [T] where [] [in {strong}[T] -- {strong}[T]]
                effects [trap nontermination-possible] {{{family}.shared.retain[T]}}
            fn read(in owner {strong}[i64])->i64 effects [] {{owner {family}.shared.payload[i64]}}
        "#
        );
        let source = checked_source(
            &declarations,
            &format!(
                r#"
            0 while {{dup 3 <}} {{
                1 + 13 {family}.shared.new[i64] let owner
                owner generic.call keep[i64] let retained
                owner read drop owner {family}.shared.drop[i64]
                retained {family}.shared.try_unwrap.match[i64] {{drop}} {{{family}.shared.drop[i64]}}
            }}
            {family}.weak.empty[i64] let empty
            empty {family}.weak.upgrade.match[i64] {{{family}.shared.drop[i64] -100}} {{11}} +
            empty {family}.weak.drop[i64]
            9 {family}.shared.new[i64] let owner
            owner {family}.shared.downgrade[i64] let weak
            owner {family}.shared.drop[i64]
            weak {family}.weak.retain[i64] let dead
            weak {family}.weak.drop[i64]
            dead {family}.weak.upgrade.match[i64] {{{family}.shared.drop[i64] -200}} {{13}} +
            dead {family}.weak.drop[i64]
        "#
            ),
        );
        both(&source, b"27\n");
    }
}

#[test]
fn native_main_drops_returned_owners_including_active_variant_and_all_handle_families() {
    let source = r#"
        enum Choice {Textual Text, Number i64}
        record Returned {local LocalShared[Choice], atomic AtomicShared[Choice], lw LocalWeak[Choice], aw AtomicWeak[Choice], text Text}
        fn main()->Returned effects [allocation trap nontermination-possible] {
            "local" enum.new Choice Textual local.shared.new[Choice] let local
            91 enum.new Choice Number atomic.shared.new[Choice] let atomic
            local local.shared.downgrade[Choice] let lw
            atomic atomic.shared.downgrade[Choice] let aw
            local atomic lw aw "owned return" record.new Returned
        }
    "#;
    both(source, b"");
}

#[test]
fn both_terminal_routes_preserve_diagnostics_with_live_shared_payloads() {
    for family in ["local", "atomic"] {
        for (operation, diagnostic) in [
            ("trap", "R012: explicit trap"),
            (
                "b\"\\xff\" bytes.decode drop",
                "TX102: invalid UTF-8 at byte 0",
            ),
            (
                "1 buffer.new let buffer buffer 2 buffer.get drop",
                "R005: buffer index out of bounds",
            ),
        ] {
            let source = format!(
                r#"
                fn main() effects [allocation trap nontermination-possible] {{
                    "live" {family}.shared.new[Text] let owner
                    owner {family}.shared.payload[Text] text.len drop
                    {operation}
                }}
            "#
            );
            for experimental in [true, false] {
                let directory = Fixture::new();
                let output = Command::new(build(&source, experimental, &directory))
                    .output()
                    .unwrap();
                assert_eq!(output.status.code(), Some(1), "{output:?}");
                assert!(
                    String::from_utf8_lossy(&output.stderr).contains(diagnostic),
                    "{output:?}"
                );
                assert!(output.stdout.is_empty(), "{output:?}");
            }
        }
    }
}

#[test]
fn ordinary_buffers_coexist_with_shared_owners_without_becoming_shared_payloads() {
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let declarations = format!(
            r#"
            record Mixed {{buffer Buffer<i64>, owner {strong}[i64], marker i64}}
            enum Ordinary {{Owned Mixed, Scalar i64}}
            fn buffer_view(in item Mixed)->in item.buffer Buffer<i64> effects [] {{
                item field.borrow Mixed buffer in
            }}
            fn renew(take item Mixed)->Mixed effects [] {{
                item field.take Mixed buffer item field.init Mixed buffer item
            }}
        "#
        );
        let source = checked_source(
            &declarations,
            &format!(
                r#"
            2 buffer.new 7 {family}.shared.new[i64] 43 record.new Mixed renew
            enum.new Ordinary Owned
            enum.match Ordinary {{
                Owned {{
                    let item
                    item field.with Mixed buffer inout {{0 37 buffer.set}}
                    item buffer_view let borrowed
                    borrowed buffer.len borrowed 0 buffer.get + borrowed drop
                    item field.with Mixed owner in {{{family}.shared.payload[i64]}} +
                    item field.take Mixed buffer let detached
                    3 buffer.new item field.init Mixed buffer
                    detached buffer.drop item drop
                }}
                Scalar {{}}
            }}
        "#
            ),
        );
        both(&source, b"46\n");
        let returned = format!(
            r#"
            {declarations}
            fn main()->Mixed effects [allocation trap nontermination-possible] {{
                2 buffer.new 7 {family}.shared.new[i64] 43 record.new Mixed
            }}
        "#
        );
        both(&returned, b"");
    }
}

#[test]
fn shared_buffer_direct_loans_counts_and_extraction_preserve_values_in_both_backends() {
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        both(&shared_buffer_payloads::direct(family, strong), b"158\n");
    }
}

#[test]
fn shared_buffer_nested_active_sums_extract_reinitialize_and_drop_in_both_backends() {
    for family in ["local", "atomic"] {
        both(&shared_buffer_payloads::nested(family, true), b"112\n");
        both(&shared_buffer_payloads::nested(family, false), b"146\n");
        both(&shared_buffer_payloads::edges(family), b"45\n");
    }
}

#[test]
fn shared_buffer_terminal_routes_keep_original_diagnostics_in_both_backends() {
    for family in ["local", "atomic"] {
        for (mode, diagnostic) in [
            (1, "R012: explicit trap"),
            (2, "R005: buffer index out of bounds"),
            (3, "R105:"),
        ] {
            let source = shared_buffer_payloads::recovery(family, mode);
            for experimental in [true, false] {
                let directory = Fixture::new();
                let output = Command::new(build(&source, experimental, &directory))
                    .output()
                    .unwrap();
                assert_eq!(output.status.code(), Some(1), "{output:?}");
                assert_eq!(output.stdout, b"before");
                assert!(
                    String::from_utf8_lossy(&output.stderr).contains(diagnostic),
                    "{output:?}"
                );
            }
        }
    }
}
