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
    eval::{RunLimits, Value},
    jit::{NativeFunction, NativeRunError, NativeRunResult, ScalarJit},
};
use std::{
    fs,
    io::{self, Write},
    mem::size_of,
    os::unix::fs::MetadataExt,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

fn checked(source: &str) -> CheckedProgram {
    khan::generics::compile_with_profile(
        source,
        &Default::default(),
        &Default::default(),
        LanguageProfile::SharedOwnershipExperiment0,
    )
    .unwrap()
}

fn source(declarations: &str, body: &str) -> String {
    format!(
        "{declarations}\nfn main()->i64 effects [allocation trap nontermination-possible host-io] {{{body}}}"
    )
}

fn clean_result(result: &NativeRunResult) {
    assert_eq!(result.live_buffer_handles, 0);
    assert_eq!(result.live_buffer_bytes, 0);
    assert!(!result.cleanup_trace_truncated);
}

fn clean_error(error: &NativeRunError, code: &str, output: &str) {
    assert_eq!(error.diagnostic.code, code);
    assert_eq!(error.output, output);
    assert_eq!(error.live_buffer_handles, 0);
    assert_eq!(error.live_buffer_bytes, 0);
    assert!(!error.cleanup_trace_truncated);
}

fn answer(function: &NativeFunction, expected: i64) -> NativeRunResult {
    let result = function.run(&[], &RunLimits::default()).unwrap();
    assert_eq!(result.values, [Value::I64(expected)]);
    clean_result(&result);
    result
}

fn copy_record(levels: usize) -> (String, String, String) {
    let mut declarations = String::from("record Cell0 {item i64}\n");
    let mut constructor = String::from("7 record.new Cell0");
    for level in 1..=levels {
        declarations.push_str(&format!(
            "record Cell{level} {{left Cell{}, right Cell{}}}\n",
            level - 1,
            level - 1,
        ));
        constructor.push_str(&format!(" dup record.new Cell{level}"));
    }
    let mut leaf = String::new();
    for level in (1..=levels).rev() {
        leaf.push_str(&format!("field.get Cell{level} left "));
    }
    leaf.push_str("field.get Cell0 item");
    (declarations, constructor, leaf)
}

#[test]
fn actual_orc_large_copy_records_and_both_variant_arms_preserve_payloads() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let (mut declarations, constructor, leaf) = copy_record(8);
    declarations.push_str("enum Choice {Small i64, Large Cell8}\n");
    for family in ["local", "atomic"] {
        for (payload, value, read, expected) in [
            ("Cell8", constructor.clone(), leaf.clone(), 7),
            (
                "Choice",
                "11 enum.new Choice Small".into(),
                format!("enum.match Choice {{Small {{}} Large {{{leaf}}}}}"),
                11,
            ),
            (
                "Choice",
                format!("{constructor} enum.new Choice Large"),
                format!("enum.match Choice {{Small {{}} Large {{{leaf}}}}}"),
                7,
            ),
        ] {
            let program = checked(&source(
                &declarations,
                &format!(
                    "{value} {family}.shared.new[{payload}] \
                     {family}.shared.try_unwrap.match[{payload}] \
                     {{{read}}} {{{family}.shared.drop[{payload}] -1}}"
                ),
            ));
            let mut function = jit.compile(&program, "main").unwrap();
            answer(&function, expected);
            function.close().unwrap();
        }
    }
}

#[test]
fn checked_physical_frame_refuses_oversized_copy_records_before_publication() {
    let cache = CacheDirectory::new();
    let jit = cache.loader();
    let uncached = ScalarJit::load_pinned_local_llvm().unwrap();
    for levels in [13, 21] {
        let (declarations, constructor, _) = copy_record(levels);
        let program = checked(&source(
            &declarations,
            &format!(
                "{constructor} local.shared.new[Cell{levels}] local.shared.drop[Cell{levels}] 7"
            ),
        ));
        // Never execute these programs: Cell21 alone needs 16 MiB. All public
        // compilation routes must refuse before a native handle is published.
        for error in [
            uncached
                .compile(&program, "main")
                .err()
                .expect("oversized direct frame"),
            jit.compile(&program, "main")
                .err()
                .expect("oversized cached frame"),
            jit.compile_generation(&program)
                .err()
                .expect("oversized incremental frame"),
            jit.compile_generation_full(&program)
                .err()
                .expect("oversized full-generation frame"),
        ] {
            assert_eq!(error.code, "B008");
        }
        assert!(cache.entries().is_empty());
    }
    assert!(jit.take_cleanup_diagnostics().is_empty());
}

#[test]
fn actual_orc_bounded_copy_frame_preserves_32768_byte_payload() {
    let (declarations, constructor, leaf) = copy_record(12);
    let program = checked(&source(&declarations, &format!("{constructor} {leaf}")));
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    answer(&jit.compile(&program, "main").unwrap(), 7);
}

#[test]
fn actual_orc_2048_byte_record_calls_obey_hard_depth_and_recover() {
    let (declarations, constructor, leaf) = copy_record(8);
    let program = checked(&format!(
        r#"
        {declarations}
        fn descend(value Cell8,n i64)->i64 effects [trap nontermination-possible] {{
            n 0 == if {{value {leaf}}} else {{value n 1 - descend}}
        }}
        fn main(depth i64)->i64 effects [trap nontermination-possible] {{
            {constructor} depth descend
        }}
        "#
    ));
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let function = jit.compile(&program, "main").unwrap();
    for requested in [16, 128] {
        let limits = RunLimits {
            max_call_depth: requested,
            max_control_frames: 128,
            ..RunLimits::default()
        };
        // main plus fifteen descend frames reaches the native hard cap.
        let result = function.run(&[Value::I64(14)], &limits).unwrap();
        assert_eq!(result.values, [Value::I64(7)]);
        clean_result(&result);
        let error = function.run(&[Value::I64(15)], &limits).unwrap_err();
        clean_error(&error, "R101", "");
        let result = function.run(&[Value::I64(14)], &limits).unwrap();
        assert_eq!(result.values, [Value::I64(7)]);
        clean_result(&result);
    }
}

#[test]
fn actual_orc_strong_weak_counts_choose_present_absent_extracted_and_still_shared() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for family in ["local", "atomic"] {
        let program = checked(&source(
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
        ));
        answer(&jit.compile(&program, "main").unwrap(), 56);
    }
}

#[test]
fn actual_orc_empty_dead_weak_and_payload_loans_do_not_fabricate_owners() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for family in ["local", "atomic"] {
        let program = checked(&source(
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
        ));
        answer(&jit.compile(&program, "main").unwrap(), 66);
    }
}

#[test]
fn actual_orc_shared_scalar_storage_preserves_all_widths_and_float_bits() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for family in ["local", "atomic"] {
        let program = checked(&format!(
            r#"
            fn main()->(bool,i32,i64,f32,f64) effects [allocation trap nontermination-possible] {{
                true {family}.shared.new[bool] let boolean
                boolean {family}.shared.payload[bool] boolean {family}.shared.drop[bool]
                -2147483648i32 {family}.shared.new[i32] let narrow
                narrow {family}.shared.payload[i32] narrow {family}.shared.drop[i32]
                -9223372036854775808 {family}.shared.new[i64]
                {family}.shared.try_unwrap.match[i64] {{}} {{{family}.shared.drop[i64] 0}}
                -0.0f32 {family}.shared.new[f32]
                {family}.shared.try_unwrap.match[f32] {{}} {{{family}.shared.drop[f32] 1.0f32}}
                -0.0f64 {family}.shared.new[f64] let wide
                wide {family}.shared.payload[f64] wide {family}.shared.drop[f64]
            }}
            "#
        ));
        let result = jit
            .compile(&program, "main")
            .unwrap()
            .run(&[], &RunLimits::default())
            .unwrap();
        assert_eq!(
            &result.values[..3],
            [
                Value::Bool(true),
                Value::I32(i32::MIN),
                Value::I64(i64::MIN)
            ]
        );
        assert!(
            matches!(result.values[3], Value::F32(value) if value.to_bits() == (-0.0f32).to_bits())
        );
        assert!(
            matches!(result.values[4], Value::F64(value) if value.to_bits() == (-0.0f64).to_bits())
        );
        clean_result(&result);
    }
}

#[test]
fn actual_orc_owned_unicode_nul_octets_and_zero_size_records_survive_extraction() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for family in ["local", "atomic"] {
        let program = checked(&source(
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
        ));
        answer(&jit.compile(&program, "main").unwrap(), 336);
    }
}

#[test]
fn actual_orc_variants_and_nested_mixed_family_strong_weak_payloads_keep_active_storage() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let declarations = "enum Choice {Textual Text, Number i64} record Links {local LocalShared[Choice], atomic AtomicShared[Choice], local_weak LocalWeak[Choice], atomic_weak AtomicWeak[Choice]}";
    for family in ["local", "atomic"] {
        for (constructor, value) in [
            ("\"owned\" enum.new Choice Textual", 5),
            ("73 enum.new Choice Number", 73),
        ] {
            let program = checked(&source(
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
            ));
            answer(&jit.compile(&program, "main").unwrap(), value * 5);
        }
    }
}

#[test]
fn actual_orc_recursive_weak_payloads_returned_loans_and_lexical_views_keep_parents_pinned() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for (family, strong, weak) in [
        ("local", "LocalShared", "LocalWeak"),
        ("atomic", "AtomicShared", "AtomicWeak"),
    ] {
        let declarations = format!(
            r#"
            record Node {{text Text, next {weak}[Node], child {strong}[i64], marker i64}}
            fn text(in node Node)->in node.text Text effects [] {{node field.borrow Node text in}}
            fn view(in owner {strong}[Node])->in owner.payload.text Text effects [] {{owner {family}.shared.payload[Node] text}}
            fn relay(in owner {strong}[Node])->in owner.payload.text Text effects [] {{owner view}}
            fn renew(take node Node)->Node effects [] {{node field.take Node text node field.init Node text node}}
            "#
        );
        let program = checked(&source(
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
        ));
        answer(&jit.compile(&program, "main").unwrap(), 30);
    }
}

#[test]
fn actual_orc_source_octet_conversions_preserve_unicode_nul_and_slice_views() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for family in ["local", "atomic"] {
        let program = checked(&source(
            r#"
            fn encode(take text Text)->Bytes effects [trap] {text text.encode}
            fn decode(take bytes Bytes)->Text effects [trap] {bytes bytes.decode}
            "#,
            &format!(
                r#"
                "hé\0λ" {family}.shared.new[Text] let owner
                owner {family}.shared.payload[Text] text.copy encode decode let decoded
                decoded text.len decoded text.scalars + decoded text.print decoded drop
                owner {family}.shared.payload[Text] 1 3 text.slice.with {{text.len}} +
                owner {family}.shared.drop[Text]
                b"\x00\xc4\xb0" {family}.shared.new[Bytes] let octets
                octets {family}.shared.payload[Bytes] 0 3 bytes.slice.with {{
                    bytes.copy decode let text text text.scalars text text.print text drop
                }} +
                octets {family}.shared.drop[Bytes]
                "#
            ),
        ));
        let result = answer(&jit.compile(&program, "main").unwrap(), 14);
        assert_eq!(result.output.as_bytes(), "hé\0λ\0İ".as_bytes());
    }
}

#[test]
fn actual_orc_source_recursion_and_ordinary_buffer_owners_coexist_with_shared_payloads() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let declarations = format!(
            r#"
            record Mixed {{buffer Buffer<i64>, owner {strong}[i64], marker i64}}
            enum Ordinary {{Owned Mixed, Scalar i64}}
            fn buffer_view(in item Mixed)->in item.buffer Buffer<i64> effects [] {{item field.borrow Mixed buffer in}}
            fn renew(take item Mixed)->Mixed effects [] {{item field.take Mixed buffer item field.init Mixed buffer item}}
            fn recurse(n i64, in owner {strong}[i64])->i64 effects [nontermination-possible] {{
                n 0 == if {{owner {family}.shared.payload[i64]}} else {{n 1 - owner recurse}}
            }}
            "#
        );
        let program = checked(&source(
            &declarations,
            &format!(
                r#"
                2 buffer.new 7 {family}.shared.new[i64] 43 record.new Mixed renew enum.new Ordinary Owned
                enum.match Ordinary {{
                    Owned {{
                        let item item field.with Mixed buffer inout {{0 37 buffer.set}}
                        item buffer_view let borrowed
                        borrowed buffer.len borrowed 0 buffer.get + borrowed drop
                        item field.with Mixed owner in {{5 swap recurse}} +
                        item field.take Mixed buffer let detached
                        3 buffer.new item field.init Mixed buffer detached buffer.drop item drop
                    }}
                    Scalar {{}}
                }}
                "#
            ),
        ));
        answer(&jit.compile(&program, "main").unwrap(), 46);
    }
}

fn recovery_source(family: &str) -> String {
    format!(
        r#"
        fn descend(n i64) effects [allocation trap nontermination-possible] {{
            n {family}.shared.new[i64] let frame
            n 0 == if {{}} else {{n 1 - descend}}
            frame {family}.shared.drop[i64]
        }}
        fn main(mode i64)->i64 effects [allocation trap nontermination-possible host-io] {{
            "live" {family}.shared.new[Text] let owner
            owner {family}.shared.downgrade[Text] let weak
            2 buffer.new let buffer
            "before\0λ" text.print
            mode 1 == if {{trap}}
            mode 2 == if {{while {{true}} {{}}}}
            mode 3 == if {{12 descend}}
            "after" text.print
            buffer 0 38 buffer.set
            weak {family}.weak.upgrade.match[Text]
                {{let hit hit {family}.shared.payload[Text] text.len hit {family}.shared.drop[Text]}}
                {{-100}}
            buffer 0 buffer.get + buffer buffer.drop
            owner {family}.shared.drop[Text] weak {family}.weak.drop[Text]
        }}
        "#
    )
}

#[test]
fn actual_orc_same_shared_handle_recovers_after_trap_heap_fuel_depth_and_output_quota() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for family in ["local", "atomic"] {
        let function = jit
            .compile(&checked(&recovery_source(family)), "main")
            .unwrap();
        let healthy = function
            .run(&[Value::I64(0)], &RunLimits::default())
            .unwrap();
        assert_eq!(healthy.values, [Value::I64(42)]);
        assert_eq!(healthy.output, "before\0λafter");
        clean_result(&healthy);
        let cases = [
            (1, RunLimits::default(), "R012", "before\0λ"),
            (
                0,
                RunLimits {
                    max_heap_bytes: 0,
                    ..Default::default()
                },
                "R105",
                "",
            ),
            (
                2,
                RunLimits {
                    max_steps: healthy.steps + 64,
                    ..Default::default()
                },
                "R100",
                "before\0λ",
            ),
            (
                3,
                RunLimits {
                    max_call_depth: 4,
                    ..Default::default()
                },
                "R101",
                "before\0λ",
            ),
            (
                0,
                RunLimits {
                    max_output_bytes: "before\0λ".len(),
                    ..Default::default()
                },
                "R102",
                "before\0λ",
            ),
        ];
        for (mode, limits, code, output) in cases {
            let error = function.run(&[Value::I64(mode)], &limits).unwrap_err();
            clean_error(&error, code, output);
            if code != "R105" {
                assert!(!error.released_bytes.is_empty());
            }
            let result = function
                .run(&[Value::I64(0)], &RunLimits::default())
                .unwrap();
            assert_eq!(result.values, [Value::I64(42)]);
            assert_eq!(result.output, "before\0λafter");
            clean_result(&result);
        }
    }
}

#[test]
fn actual_orc_shared_allocation_quota_returns_r120_and_same_scalar_handle_recovers() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for family in ["local", "atomic"] {
        let program = checked(&source(
            "",
            &format!(
                r#"
                42 {family}.shared.new[i64] let owner
                owner {family}.shared.payload[i64]
                owner {family}.shared.drop[i64]
                "#
            ),
        ));
        let function = jit.compile(&program, "main").unwrap();
        let error = function
            .run(
                &[],
                &RunLimits {
                    max_heap_bytes: 0,
                    ..Default::default()
                },
            )
            .unwrap_err();
        clean_error(&error, "R120", "");
        answer(&function, 42);
    }
}

#[test]
fn actual_orc_octet_decode_failure_cleans_live_shared_payloads_and_same_handle_recovers() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for family in ["local", "atomic"] {
        let program = checked(&format!(
            r#"
            fn main(fail bool)->i64 effects [allocation trap nontermination-possible host-io] {{
                17 {family}.shared.new[i64] let owner
                owner {family}.shared.downgrade[i64] let weak
                "before\0λ" text.print
                fail if {{b"\x00\xff" bytes.decode drop}}
                b"\xc4\xb0\x00" bytes.decode let decoded
                decoded text.len decoded text.print decoded drop
                "after" text.print
                owner {family}.shared.drop[i64] weak {family}.weak.drop[i64]
            }}
            "#
        ));
        let function = jit.compile(&program, "main").unwrap();
        let error = function
            .run(&[Value::Bool(true)], &RunLimits::default())
            .unwrap_err();
        clean_error(&error, "TX102", "before\0λ");
        assert!(!error.released_bytes.is_empty());
        let result = function
            .run(&[Value::Bool(false)], &RunLimits::default())
            .unwrap();
        assert_eq!(result.values, [Value::I64(3)]);
        assert_eq!(result.output, "before\0λİ\0after");
        clean_result(&result);
    }
}

struct ChunkWriter {
    chunks: Vec<Vec<u8>>,
    attempts: usize,
    accept: usize,
    thread: std::thread::ThreadId,
    _not_send: std::rc::Rc<()>,
}

impl Write for ChunkWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert_eq!(std::thread::current().id(), self.thread);
        self.attempts += 1;
        if self.chunks.len() == self.accept {
            return Err(io::Error::other("injected complete-chunk writer failure"));
        }
        self.chunks.push(bytes.to_vec());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn actual_orc_writer_failure_stops_shared_effects_at_complete_chunks_and_same_handle_recovers() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for family in ["local", "atomic"] {
        let program = checked(&source(
            "",
            &format!(
                r#"
                "owned" {family}.shared.new[Text] let owner
                owner {family}.shared.downgrade[Text] let weak
                owner {family}.shared.payload[Text] text.print
                "rejected\0λ" text.print
                "must not run" text.print
                owner {family}.shared.drop[Text] weak {family}.weak.drop[Text] 42
                "#
            ),
        ));
        let function = jit.compile(&program, "main").unwrap();
        let mut writer = ChunkWriter {
            chunks: Vec::new(),
            attempts: 0,
            accept: 1,
            thread: std::thread::current().id(),
            _not_send: std::rc::Rc::new(()),
        };
        let error = function
            .run_with_writer(&[], &RunLimits::default(), &mut writer)
            .unwrap_err();
        clean_error(&error, "R104", "owned");
        assert_eq!(writer.chunks, [b"owned".to_vec()]);
        assert_eq!(writer.attempts, 2);
        writer.chunks.clear();
        writer.attempts = 0;
        writer.accept = usize::MAX;
        let result = function
            .run_with_writer(&[], &RunLimits::default(), &mut writer)
            .unwrap();
        assert_eq!(result.values, [Value::I64(42)]);
        assert_eq!(result.output, "ownedrejected\0λmust not run");
        assert_eq!(
            writer.chunks,
            [
                b"owned".to_vec(),
                "rejected\0λ".as_bytes().to_vec(),
                b"must not run".to_vec()
            ]
        );
        clean_result(&result);
    }
}

#[test]
fn actual_orc_large_text_streams_utf8_chunks_and_commits_only_acknowledged_prefixes() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let prefix = "x".repeat(511);
    let suffix = format!("λ\0{}", "y".repeat(300));
    let payload = format!("{prefix}{suffix}");
    for family in ["local", "atomic"] {
        let program = checked(&source(
            "",
            &format!(
                "{payload:?} {family}.shared.new[Text] let owner \
                 owner {family}.shared.payload[Text] text.print \
                 owner {family}.shared.drop[Text] 7"
            ),
        ));
        let function = jit.compile(&program, "main").unwrap();
        let mut writer = ChunkWriter {
            chunks: Vec::new(),
            attempts: 0,
            accept: usize::MAX,
            thread: std::thread::current().id(),
            _not_send: std::rc::Rc::new(()),
        };
        let limits = RunLimits {
            max_output_bytes: 512,
            ..RunLimits::default()
        };
        let quota = function
            .run_with_writer(&[], &limits, &mut writer)
            .unwrap_err();
        clean_error(&quota, "R102", "");
        assert_eq!(writer.attempts, 0);
        assert!(writer.chunks.is_empty());

        writer.accept = 1;
        let failure = function
            .run_with_writer(&[], &RunLimits::default(), &mut writer)
            .unwrap_err();
        clean_error(&failure, "R104", &prefix);
        assert_eq!(writer.chunks, [prefix.as_bytes().to_vec()]);
        assert_eq!(writer.attempts, 2);

        writer.chunks.clear();
        writer.attempts = 0;
        writer.accept = usize::MAX;
        let result = function
            .run_with_writer(&[], &RunLimits::default(), &mut writer)
            .unwrap();
        assert_eq!(result.values, [Value::I64(7)]);
        assert_eq!(result.output, payload);
        assert_eq!(
            writer.chunks,
            [prefix.as_bytes().to_vec(), suffix.as_bytes().to_vec()]
        );
        clean_result(&result);
    }
}

fn layout_source(family: &str, reordered: bool) -> String {
    let (fields, constructor) = if reordered {
        ("text Text, marker i64", "\"new\" 43")
    } else {
        ("marker i64, text Text", "42 \"old\"")
    };
    format!(
        r#"
        record Payload {{{fields}}}
        fn read(in owner {}[Payload])->i64 effects [] {{
            owner {family}.shared.payload[Payload] field.get Payload marker
        }}
        fn answer()->i64 effects [allocation trap nontermination-possible] {{
            {constructor} record.new Payload {family}.shared.new[Payload] let owner
            owner read owner {family}.shared.drop[Payload]
        }}
        fn stable()->i64 effects [] {{17}}
        "#,
        if family == "local" {
            "LocalShared"
        } else {
            "AtomicShared"
        }
    )
}

#[test]
fn actual_orc_incremental_and_full_generations_retain_old_shared_layouts_and_scalar_only_entries() {
    for family in ["local", "atomic"] {
        let jit = ScalarJit::load_pinned_local_llvm().unwrap();
        let first_program = checked(&layout_source(family, false));
        let changed_program = checked(&layout_source(family, true));
        let first = jit.compile_generation(&first_program).unwrap();
        let retained = first.function("answer").unwrap();
        assert!(first.function("read").is_err());
        assert!(jit.compile(&first_program, "read").is_err());
        let unchanged = jit.compile_generation(&first_program).unwrap();
        assert_eq!(unchanged.incremental_stats().compiled_functions, 0);
        assert_eq!(unchanged.incremental_stats().created_batches, 0);
        assert!(unchanged.incremental_stats().reused_functions > 0);
        answer(&unchanged.function("answer").unwrap(), 42);
        let changed = jit.compile_generation(&changed_program).unwrap();
        assert_eq!(changed.incremental_stats().reused_functions, 0);
        assert!(changed.incremental_stats().compiled_functions > 0);
        let current = changed.function("answer").unwrap();
        answer(&retained, 42);
        answer(&current, 43);
        let full = jit.compile_generation_full(&changed_program).unwrap();
        let full_function = full.function("answer").unwrap();
        answer(&full_function, 43);
        drop(first);
        drop(unchanged);
        drop(changed);
        drop(full);
        jit.clear_incremental_cache();
        drop(jit);
        answer(&retained, 42);
        answer(&current, 43);
        answer(&full_function, 43);
    }
}

struct CacheDirectory(PathBuf);

impl CacheDirectory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "khan-shared-checked-jit-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let mut builder = fs::DirBuilder::new();
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            match builder.create(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create {}: {error}", path.display()),
            }
        }
    }

    fn loader(&self) -> ScalarJit {
        ScalarJit::load_pinned_local_llvm_with_cache(&self.0).unwrap()
    }

    fn entries(&self) -> Vec<PathBuf> {
        let mut entries: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        entries
    }
}

impl Drop for CacheDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn actual_orc_private_shared_object_cache_hits_and_rejects_transplanted_layout_provenance() {
    for family in ["local", "atomic"] {
        let cache = CacheDirectory::new();
        let old_program = checked(&layout_source(family, false));
        let new_program = checked(&layout_source(family, true));
        {
            let jit = cache.loader();
            let generation = jit.compile_generation(&old_program).unwrap();
            assert!(!generation.incremental_stats().object_cache_hit);
            assert!(generation.incremental_stats().object_cache_published);
            answer(&generation.function("answer").unwrap(), 42);
        }
        let old_entries = cache.entries();
        assert_eq!(old_entries.len(), 1);
        let old_entry = &old_entries[0];
        assert_eq!(fs::metadata(&cache.0).unwrap().mode() & 0o7777, 0o700);
        let metadata = fs::symlink_metadata(old_entry).unwrap();
        assert!(metadata.is_file());
        assert_eq!(metadata.mode() & 0o7777, 0o600);
        assert_eq!(metadata.nlink(), 1);
        {
            let jit = cache.loader();
            let generation = jit.compile_generation(&old_program).unwrap();
            assert!(generation.incremental_stats().object_cache_hit);
            assert_eq!(generation.incremental_stats().compiled_functions, 0);
            answer(&generation.function("answer").unwrap(), 42);
            assert!(jit.take_cache_diagnostics().is_empty());
        }
        {
            let jit = cache.loader();
            let generation = jit.compile_generation(&new_program).unwrap();
            assert!(!generation.incremental_stats().object_cache_hit);
            assert!(generation.incremental_stats().object_cache_published);
            answer(&generation.function("answer").unwrap(), 43);
        }
        let entries = cache.entries();
        assert_eq!(entries.len(), 2);
        let new_entry = entries
            .iter()
            .find(|entry| !old_entries.contains(entry))
            .unwrap();
        let stale = fs::read(old_entry).unwrap();
        fs::write(new_entry, &stale).unwrap();
        let jit = cache.loader();
        let generation = jit.compile_generation(&new_program).unwrap();
        assert!(!generation.incremental_stats().object_cache_hit);
        assert!(!generation.incremental_stats().object_cache_published);
        answer(&generation.function("answer").unwrap(), 43);
        let diagnostics = jit.take_cache_diagnostics();
        assert!(!diagnostics.is_empty());
        assert!(
            diagnostics
                .iter()
                .all(|diagnostic| diagnostic.code == "J004")
        );
        assert_eq!(fs::read(new_entry).unwrap(), stale);
        assert!(jit.take_cleanup_diagnostics().is_empty());
    }
}

#[test]
fn actual_orc_original_shared_package_keeps_imported_loans_entry_authority_and_failure_origin() {
    use khan::modules::{ModuleLimits, ModuleSource, compile_package};
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let library = ModuleSource {
            id: "sharing".into(),
            name: "sharing".into(),
            text: format!(
                r#"module sharing;
                pub fn make()->{strong}[Text] effects [allocation trap nontermination-possible] {{"module" {family}.shared.new[Text]}}
                pub fn view(in owner {strong}[Text])->in owner.payload Text effects [] {{owner {family}.shared.payload[Text]}}
                "#
            ),
            imports: Default::default(),
        };
        let root = ModuleSource {
            id: "app".into(),
            name: "app".into(),
            text: format!(
                r#"module app; use sharing as s;
                pub fn answer(fail bool)->i64 effects [allocation trap nontermination-possible] {{
                    s.make let owner owner s.view let view view text.len view drop
                    fail if {{trap}}
                    owner {family}.shared.try_unwrap.match[Text]
                        {{let text text text.len text drop}}
                        {{{family}.shared.drop[Text] -1}} +
                }}
                fn hidden()->i64 effects [] {{17}}
                fn main() effects [allocation trap nontermination-possible] {{false answer drop}}
                "#
            ),
            imports: [("sharing".into(), "sharing".into())].into_iter().collect(),
        };
        let package = compile_package(
            "app",
            &[root, library],
            &ModuleLimits {
                language_profile: LanguageProfile::SharedOwnershipExperiment0,
                ..Default::default()
            },
        )
        .unwrap();
        let jit = ScalarJit::load_pinned_local_llvm().unwrap();
        assert!(jit.compile_package(&package, "hidden").is_err());
        let symbol = package.exported_symbol("app", "answer").unwrap();
        assert!(jit.compile(package.program(), symbol).is_err());
        let function = jit.compile_package(&package, "answer").unwrap();
        let error = function
            .run(&[Value::Bool(true)], &RunLimits::default())
            .unwrap_err();
        clean_error(&error, "R012", "");
        assert_eq!(error.source_id.as_deref(), Some("app"));
        assert!(!error.released_bytes.is_empty());
        let result = function
            .run(&[Value::Bool(false)], &RunLimits::default())
            .unwrap();
        assert_eq!(result.values, [Value::I64(12)]);
        clean_result(&result);
    }
}

#[test]
fn actual_orc_buffer_payload_loans_counts_and_extraction_preserve_values() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let program = checked(&shared_buffer_payloads::direct(family, strong));
        answer(&jit.compile(&program, "answer").unwrap(), 158);
    }
}

#[test]
fn actual_orc_buffer_nested_active_sums_reinitialize_and_follow_mixed_family_edges() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for family in ["local", "atomic"] {
        for (source, expected) in [
            (shared_buffer_payloads::nested(family, true), 112),
            (shared_buffer_payloads::nested(family, false), 146),
            (shared_buffer_payloads::edges(family), 45),
        ] {
            answer(&jit.compile(&checked(&source), "answer").unwrap(), expected);
        }
    }
}

#[test]
fn actual_orc_same_buffer_payload_handle_recovers_after_trap_bounds_heap_and_output_failure() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for family in ["local", "atomic"] {
        let program = checked(&shared_buffer_payloads::recovery(family, 0));
        let function = jit.compile(&program, "answer").unwrap();
        for (mode, limits, code, output) in [
            (1, RunLimits::default(), "R012", "before"),
            (2, RunLimits::default(), "R005", "before"),
            (3, RunLimits::default(), "R105", "before"),
            (
                0,
                RunLimits {
                    max_output_bytes: "before".len(),
                    ..Default::default()
                },
                "R102",
                "before",
            ),
            (
                0,
                RunLimits {
                    max_heap_bytes: 0,
                    ..Default::default()
                },
                "R105",
                "",
            ),
        ] {
            let error = function.run(&[Value::I64(mode)], &limits).unwrap_err();
            clean_error(&error, code, output);
            if !output.is_empty() {
                assert!(error.released_bytes.contains(&(3 * size_of::<i64>())));
            }
            let result = function
                .run(&[Value::I64(0)], &RunLimits::default())
                .unwrap();
            assert_eq!(result.values, [Value::I64(42)]);
            assert_eq!(result.output, "beforeafter");
            assert!(result.released_bytes.contains(&(3 * size_of::<i64>())));
            clean_result(&result);
        }

        let mut writer = ChunkWriter {
            chunks: Vec::new(),
            attempts: 0,
            accept: 1,
            thread: std::thread::current().id(),
            _not_send: std::rc::Rc::new(()),
        };
        let error = function
            .run_with_writer(&[Value::I64(0)], &RunLimits::default(), &mut writer)
            .unwrap_err();
        clean_error(&error, "R104", "before");
        assert_eq!(writer.chunks, [b"before".to_vec()]);
        assert_eq!(writer.attempts, 2);
        assert!(error.released_bytes.contains(&(3 * size_of::<i64>())));
        writer.chunks.clear();
        writer.attempts = 0;
        writer.accept = usize::MAX;
        let result = function
            .run_with_writer(&[Value::I64(0)], &RunLimits::default(), &mut writer)
            .unwrap();
        assert_eq!(result.values, [Value::I64(42)]);
        assert_eq!(result.output, "beforeafter");
        assert_eq!(writer.chunks, [b"before".to_vec(), b"after".to_vec()]);
        clean_result(&result);
    }
}

#[test]
fn actual_orc_buffer_publication_exact_heap_boundary_reclaims_extracted_owners_between_rounds() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for family in ["local", "atomic"] {
        let program = checked(&format!(
            r#"
            fn answer(rounds i64)->i64 effects [allocation trap nontermination-possible] {{
                0 while {{dup rounds <}} {{
                    1 +
                    3 buffer.new let data data 0 42 buffer.set
                    data {family}.shared.new[Buffer<i64>]
                    {family}.shared.try_unwrap.match[Buffer<i64>]
                        {{}} {{{family}.shared.drop[Buffer<i64>] trap}}
                    {family}.shared.new[Buffer<i64>]
                    {family}.shared.try_unwrap.match[Buffer<i64>]
                        {{}} {{{family}.shared.drop[Buffer<i64>] trap}}
                    let extracted
                    extracted 0 buffer.get 42 == if {{}} else {{trap}}
                    extracted buffer.drop
                }} drop 42
            }}
            fn main() effects [] {{}}
            "#
        ));
        let function = jit.compile(&program, "answer").unwrap();
        let mut denied = 0;
        let mut accepted = RunLimits::default().max_heap_bytes;
        let baseline = function
            .run(&[Value::I64(1)], &RunLimits::default())
            .unwrap();
        assert_eq!(baseline.values, [Value::I64(42)]);
        clean_result(&baseline);
        // Discover the public quota boundary without freezing private control sizes.
        while accepted - denied > 1 {
            let midpoint = denied + (accepted - denied) / 2;
            let limits = RunLimits {
                max_heap_bytes: midpoint,
                ..Default::default()
            };
            match function.run(&[Value::I64(1)], &limits) {
                Ok(result) => {
                    assert_eq!(result.values, [Value::I64(42)]);
                    clean_result(&result);
                    accepted = midpoint;
                }
                Err(error) => {
                    assert!(
                        matches!(error.diagnostic.code, "R105" | "R120"),
                        "{error:?}"
                    );
                    let code = error.diagnostic.code;
                    clean_error(&error, code, "");
                    denied = midpoint;
                }
            }
        }
        let error = function
            .run(
                &[Value::I64(1)],
                &RunLimits {
                    max_heap_bytes: accepted - 1,
                    ..Default::default()
                },
            )
            .unwrap_err();
        clean_error(&error, "R120", "");
        assert!(error.released_bytes.contains(&(3 * size_of::<i64>())));
        for rounds in [1, 32] {
            let result = function
                .run(
                    &[Value::I64(rounds)],
                    &RunLimits {
                        max_heap_bytes: accepted,
                        ..Default::default()
                    },
                )
                .unwrap();
            assert_eq!(result.values, [Value::I64(42)]);
            assert_eq!(
                result
                    .released_bytes
                    .iter()
                    .filter(|&&bytes| bytes == 3 * size_of::<i64>())
                    .count(),
                rounds as usize
            );
            clean_result(&result);
        }
    }
}
