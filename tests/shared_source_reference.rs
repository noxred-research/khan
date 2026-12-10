#![cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
use khan::{
    check::LanguageProfile,
    eval::{self, RunLimits, Value},
};

fn compile(source: &str) -> khan::CheckedProgram {
    khan::generics::compile_with_profile(
        source,
        &Default::default(),
        &Default::default(),
        LanguageProfile::SharedOwnershipExperiment0,
    )
    .unwrap()
}
fn run(source: &str) -> Vec<Value> {
    eval::execute(&compile(source), "main", vec![], &RunLimits::default())
        .unwrap()
        .values
}

#[test]
fn real_counts_select_upgrade_and_unwrap_arms_for_both_families() {
    for family in ["local", "atomic"] {
        let source = format!(
            r#"
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                17 {family}.shared.new[i64] let owner
                owner {family}.shared.downgrade[i64] let weak
                weak {family}.weak.retain[i64] let second_weak
                owner {family}.shared.retain[i64] let twin
                weak {family}.weak.upgrade.match[i64]
                    {{ let hit hit {family}.shared.payload[i64] hit {family}.shared.drop[i64] }}
                    {{ -100 }}
                owner {family}.shared.try_unwrap.match[i64]
                    {{ drop -200 }}
                    {{
                        {family}.shared.try_unwrap.match[i64]
                            {{ drop -500 }}
                            {{ let same same {family}.shared.payload[i64] same {family}.shared.drop[i64] }}
                    }}
                +
                twin {family}.shared.try_unwrap.match[i64] {{ }} {{ {family}.shared.drop[i64] -300 }}
                +
                second_weak {family}.weak.upgrade.match[i64] {{ {family}.shared.drop[i64] -400 }} {{ 5 }}
                +
                weak {family}.weak.drop[i64]
                second_weak {family}.weak.drop[i64]
            }}
        "#
        );
        assert_eq!(run(&source), [Value::I64(56)], "{family}");
    }
}

#[test]
fn empty_and_dead_weak_are_real_misses_not_fabricated_tags() {
    for family in ["local", "atomic"] {
        let source = format!(
            r#"
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                {family}.weak.empty[i64] let empty
                empty {family}.weak.upgrade.match[i64] {{ {family}.shared.drop[i64] -10 }} {{ 11 }}
                9 {family}.shared.new[i64] let strong
                strong {family}.shared.downgrade[i64] let dead
                strong {family}.shared.drop[i64]
                dead {family}.weak.upgrade.match[i64] {{ {family}.shared.drop[i64] -20 }} {{ 13 }}
                + empty {family}.weak.drop[i64] dead {family}.weak.drop[i64]
            }}
        "#
        );
        assert_eq!(run(&source), [Value::I64(24)]);
    }
}

#[test]
fn internal_operand_aliases_do_not_prevent_unique_extraction() {
    for family in ["local", "atomic"] {
        let source = format!(
            r#"
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                41 {family}.shared.new[i64] let original
                original {family}.shared.payload[i64] drop
                original let moved
                moved {family}.shared.try_unwrap.match[i64] {{ 1 + }} {{ {family}.shared.drop[i64] -1 }}
            }}
        "#
        );
        assert_eq!(run(&source), [Value::I64(42)]);
    }
}

#[test]
fn text_bytes_and_owned_records_move_into_and_out_of_real_payloads() {
    for family in ["local", "atomic"] {
        let source = format!(
            r#"
            record Bundle {{ text Text, bytes Bytes, marker i64 }}
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                "héλ" b"\x00\x7f\xff" 29 record.new Bundle
                {family}.shared.new[Bundle] let bundle
                bundle {family}.shared.payload[Bundle] let view
                view field.get Bundle marker
                view field.with Bundle text in {{ text.len }} +
                view field.with Bundle bytes in {{ 2 bytes.get }} +
                view drop
                bundle {family}.shared.try_unwrap.match[Bundle]
                    {{ let extracted extracted field.with Bundle text in {{ text.scalars }} extracted drop }}
                    {{ {family}.shared.drop[Bundle] -1000 }}
                +
            }}
        "#
        );
        // UTF-8 length 5, final byte 255, scalar count 3.
        assert_eq!(run(&source), [Value::I64(292)], "{family}");
    }
}

#[test]
fn owning_variant_preserves_actual_active_payload_after_unwrap() {
    for family in ["local", "atomic"] {
        for (constructor, expected) in [
            ("\"owned\" enum.new Choice Textual", 5),
            ("73 enum.new Choice Number", 73),
        ] {
            let source = format!(
                r#"
                enum Choice {{ Textual Text, Number i64 }}
                fn main()->i64 effects [allocation trap nontermination-possible] {{
                    {constructor} {family}.shared.new[Choice]
                    {family}.shared.try_unwrap.match[Choice]
                        {{ enum.match Choice {{ Textual {{ let text text text.len text drop }} Number {{ }} }} }}
                        {{ {family}.shared.drop[Choice] -1 }}
                }}
            "#
            );
            assert_eq!(
                run(&source),
                [Value::I64(expected)],
                "{family}: {constructor}"
            );
        }
    }
}

#[test]
fn immutable_variant_view_reads_actual_tag_without_extracting_owner() {
    for family in ["local", "atomic"] {
        let source = format!(
            r#"
            enum Choice {{ Textual Text, Number i64 }}
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                "borrowed" enum.new Choice Textual {family}.shared.new[Choice] let owner
                owner {family}.shared.payload[Choice]
                enum.match Choice {{ Textual {{ text.len }} Number {{ }} }}
                owner {family}.shared.try_unwrap.match[Choice]
                    {{ enum.match Choice {{ Textual {{ let text text text.len text drop }} Number {{ }} }} }}
                    {{ {family}.shared.drop[Choice] -100 }}
                +
            }}
        "#
        );
        assert_eq!(run(&source), [Value::I64(16)]);
    }
}

#[test]
fn nested_strong_and_weak_edges_preserve_affinity_and_original_liveness() {
    for (family, strong, weak) in [
        ("local", "LocalShared", "LocalWeak"),
        ("atomic", "AtomicShared", "AtomicWeak"),
    ] {
        let source = format!(
            r#"
            record Links {{ strong {strong}[i64], weak {weak}[i64], marker i64 }}
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                31 {family}.shared.new[i64] let child
                child {family}.shared.downgrade[i64] let observer
                child {family}.shared.retain[i64]
                observer {family}.weak.retain[i64]
                7 record.new Links {family}.shared.new[Links] let parent
                child {family}.shared.drop[i64]
                parent {family}.shared.payload[Links] let view
                view field.with Links strong in {{ {family}.shared.payload[i64] }}
                view field.with Links weak in {{
                    {family}.weak.upgrade.match[i64]
                        {{ let hit hit {family}.shared.payload[i64] hit {family}.shared.drop[i64] }}
                        {{ -100 }}
                }} +
                view drop
                parent {family}.shared.try_unwrap.match[Links]
                    {{ let links links field.get Links marker links drop }}
                    {{ {family}.shared.drop[Links] -1000 }} +
                observer {family}.weak.upgrade.match[i64] {{ {family}.shared.drop[i64] -10000 }} {{ 1 }} +
                observer {family}.weak.drop[i64]
            }}
        "#
        );
        assert_eq!(run(&source), [Value::I64(70)], "{family}");
    }
}

#[test]
fn returned_input_relative_views_keep_shared_and_record_parents_pinned() {
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let source = format!(
            r#"
            record Boxed {{ text Text, marker i64 }}
            fn view(in input {strong}[Boxed])->in input.payload.text Text effects [] {{
                input {family}.shared.payload[Boxed] field.borrow Boxed text in
            }}
            fn relay(in input {strong}[Boxed])->in input.payload.text Text effects [] {{ input view }}
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                "pinned" 19 record.new Boxed {family}.shared.new[Boxed] let owner
                owner relay let text
                text text.len
                text 1 4 text.slice.with {{ text.len }} +
                text drop
                owner {family}.shared.try_unwrap.match[Boxed]
                    {{ let box box field.get Boxed marker box drop }}
                    {{ {family}.shared.drop[Boxed] -100 }} +
            }}
        "#
        );
        assert_eq!(run(&source), [Value::I64(28)], "{family}");
    }
}

#[test]
fn host_value_clones_never_retain_and_guest_move_tombstones_observers() {
    for (family, strong, weak) in [
        ("local", "LocalShared", "LocalWeak"),
        ("atomic", "AtomicShared", "AtomicWeak"),
    ] {
        let source = format!(
            r#"
            fn make()->({weak}[i64],{strong}[i64]) effects [allocation trap nontermination-possible] {{
                83 {family}.shared.new[i64] let owner owner {family}.shared.downgrade[i64] owner
            }}
            fn extract(take input {strong}[i64])->i64 effects [allocation trap nontermination-possible] {{
                input {family}.shared.try_unwrap.match[i64] {{ }} {{ {family}.shared.drop[i64] -1 }}
            }}
            fn probe(take input {weak}[i64])->i64 effects [allocation trap nontermination-possible] {{
                input {family}.weak.upgrade.match[i64] {{ {family}.shared.drop[i64] 1 }} {{ 0 }}
            }}
            fn kill(take input {strong}[i64]) effects [allocation trap nontermination-possible] {{ input {family}.shared.drop[i64] }}
        "#
        );
        let program = compile(&source);
        let limits = RunLimits::default();
        let mut pair = eval::execute(&program, "make", vec![], &limits)
            .unwrap()
            .values;
        let owner = pair.pop().unwrap();
        let observer = owner.clone();
        assert_eq!(
            eval::execute(&program, "extract", vec![owner], &limits)
                .unwrap()
                .values,
            [Value::I64(83)]
        );
        assert_eq!(
            eval::execute(&program, "extract", vec![observer], &limits)
                .unwrap_err()
                .code,
            "R010"
        );
        let mut pair = eval::execute(&program, "make", vec![], &limits)
            .unwrap()
            .values;
        let owner = pair.pop().unwrap();
        let weak = pair.pop().unwrap();
        let clone = owner.clone();
        eval::execute(&program, "kill", vec![owner], &limits).unwrap();
        assert_eq!(
            eval::execute(&program, "extract", vec![clone], &limits)
                .unwrap_err()
                .code,
            "R010"
        );
        assert_eq!(
            eval::execute(&program, "probe", vec![weak], &limits)
                .unwrap()
                .values,
            [Value::I64(0)]
        );
    }
}

#[test]
fn quota_and_trap_paths_release_real_shared_obligations() {
    for (family, strong, weak) in [
        ("local", "LocalShared", "LocalWeak"),
        ("atomic", "AtomicShared", "AtomicWeak"),
    ] {
        let source = format!(
            r#"
            fn make()->({weak}[Text],{strong}[Text]) effects [allocation trap nontermination-possible] {{
                "alive" {family}.shared.new[Text] let owner owner {family}.shared.downgrade[Text] owner
            }}
            fn fail(take owner {strong}[Text]) effects [allocation trap nontermination-possible] {{
                owner {family}.shared.payload[Text] text.len drop trap
            }}
            fn exhaust(take owner {strong}[Text]) effects [allocation trap nontermination-possible] {{
                "extra" {family}.shared.new[Text] {family}.shared.drop[Text]
            }}
            fn probe(take weak {weak}[Text])->i64 effects [allocation trap nontermination-possible] {{
                weak {family}.weak.upgrade.match[Text] {{ {family}.shared.drop[Text] -1 }} {{ 0 }}
            }}
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                "alive" {family}.shared.new[Text] let owner
                owner {family}.shared.downgrade[Text] let weak
                owner {family}.shared.drop[Text]
                weak {family}.weak.upgrade.match[Text] {{ {family}.shared.drop[Text] -1 }} {{ 91 }}
            }}
        "#
        );
        let program = compile(&source);
        let mut pair = eval::execute(&program, "make", vec![], &Default::default())
            .unwrap()
            .values;
        let owner = pair.pop().unwrap();
        let weak = pair.pop().unwrap();
        let observation = owner.clone();
        assert_eq!(
            eval::execute(&program, "fail", vec![owner], &Default::default())
                .unwrap_err()
                .code,
            "R012"
        );
        assert_eq!(
            eval::execute(&program, "fail", vec![observation], &Default::default())
                .unwrap_err()
                .code,
            "R010"
        );
        assert_eq!(
            eval::execute(&program, "probe", vec![weak], &Default::default())
                .unwrap()
                .values,
            [Value::I64(0)]
        );
        let mut pair = eval::execute(&program, "make", vec![], &Default::default())
            .unwrap()
            .values;
        let owner = pair.pop().unwrap();
        let weak = pair.pop().unwrap();
        assert_eq!(
            eval::execute(
                &program,
                "exhaust",
                vec![owner],
                &RunLimits {
                    max_heap_bytes: 512,
                    ..Default::default()
                }
            )
            .unwrap_err()
            .code,
            "R105"
        );
        assert_eq!(
            eval::execute(&program, "probe", vec![weak], &Default::default())
                .unwrap()
                .values,
            [Value::I64(0)]
        );
        assert_eq!(
            eval::execute(&program, "main", vec![], &Default::default())
                .unwrap()
                .values,
            [Value::I64(91)]
        );
        assert_eq!(
            eval::execute(
                &program,
                "main",
                vec![],
                &RunLimits {
                    max_heap_bytes: 512,
                    ..Default::default()
                }
            )
            .unwrap_err()
            .code,
            "R105"
        );
    }
}

#[test]
fn every_scalar_carrier_reads_and_extracts_without_hidden_retain() {
    for family in ["local", "atomic"] {
        for (ty, literal, fallback, expected) in [
            ("bool", "true", "false", Value::Bool(true)),
            ("i32", "37 i32.cast", "0 i32.cast", Value::I32(37)),
            ("i64", "41", "0", Value::I64(41)),
            ("f32", "7 f32.cast", "0 f32.cast", Value::F32(7.0)),
            ("f64", "11 f64.cast", "0 f64.cast", Value::F64(11.0)),
        ] {
            let source = format!(
                "fn main()->({ty},{ty}) effects [allocation trap nontermination-possible] {{ {literal} {family}.shared.new[{ty}] let owner owner {family}.shared.payload[{ty}] owner {family}.shared.try_unwrap.match[{ty}] {{ }} {{ {family}.shared.drop[{ty}] {fallback} }} }}"
            );
            assert_eq!(run(&source), [expected.clone(), expected], "{family}: {ty}");
        }
    }
}

#[test]
fn owned_aggregate_host_extraction_moves_real_nested_payload_storage() {
    for (family, strong, weak) in [
        ("local", "LocalShared", "LocalWeak"),
        ("atomic", "AtomicShared", "AtomicWeak"),
    ] {
        let source = format!(
            r#"
            record Package {{ text Text, bytes Bytes, child {strong}[i64], observer {weak}[i64] }}
            fn make()->Package effects [allocation trap nontermination-possible] {{
                "payload" b"\xff"
                23 {family}.shared.new[i64] let child
                child {family}.shared.retain[i64] child {family}.shared.downgrade[i64]
                record.new Package {family}.shared.new[Package]
                {family}.shared.try_unwrap.match[Package] {{ }} {{
                    {family}.shared.drop[Package]
                    "bad" b"\0" 0 {family}.shared.new[i64] {family}.weak.empty[i64] record.new Package
                }}
            }}
            fn read(take package Package)->i64 effects [allocation trap nontermination-possible] {{
                package field.with Package text in {{ text.len }}
                package field.with Package bytes in {{ 0 bytes.get }} +
                package field.with Package child in {{ {family}.shared.payload[i64] }} +
                package drop
            }}
        "#
        );
        let program = compile(&source);
        let value = eval::execute(&program, "make", vec![], &Default::default())
            .unwrap()
            .values
            .remove(0);
        assert!(matches!(value, Value::Owned(_)));
        let observation = value.clone();
        assert_eq!(
            eval::execute(&program, "read", vec![value], &Default::default())
                .unwrap()
                .values,
            [Value::I64(285)]
        );
        assert_eq!(
            eval::execute(&program, "read", vec![observation], &Default::default())
                .unwrap_err()
                .code,
            "R010"
        );
    }
}

#[test]
fn extracted_text_and_bytes_reach_host_as_actual_owned_data() {
    for family in ["local", "atomic"] {
        let source = format!(
            r#"
            fn text()->Text effects [allocation trap nontermination-possible] {{
                "hé\0λ" {family}.shared.new[Text]
                {family}.shared.try_unwrap.match[Text] {{ }} {{ {family}.shared.drop[Text] "wrong" }}
            }}
            fn bytes()->Bytes effects [allocation trap nontermination-possible] {{
                b"\x00\xff\x80" {family}.shared.new[Bytes]
                {family}.shared.try_unwrap.match[Bytes] {{ }} {{ {family}.shared.drop[Bytes] b"wrong" }}
            }}
        "#
        );
        let program = compile(&source);
        let values = eval::execute(&program, "text", vec![], &Default::default())
            .unwrap()
            .values;
        let Value::Octets(text) = &values[0] else {
            panic!("owned Text output")
        };
        assert_eq!(text.as_text(), Some("hé\0λ"));
        let values = eval::execute(&program, "bytes", vec![], &Default::default())
            .unwrap()
            .values;
        let Value::Octets(bytes) = &values[0] else {
            panic!("owned Bytes output")
        };
        assert_eq!(bytes.as_bytes(), b"\x00\xff\x80");
    }
}

#[test]
fn specialized_generic_calls_reuse_source_ownership_and_real_counts() {
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let source = format!(
            r#"
            word read generic [T] where [T Copy T Transfer T Share] [in {strong}[T] -- T] effects [] {{
                {family}.shared.payload[T]
            }}
            word keep generic [T] where [] [in {strong}[T] -- {strong}[T]] effects [trap nontermination-possible] {{
                {family}.shared.retain[T]
            }}
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                73 {family}.shared.new[i64] let owner
                owner generic.call read[i64]
                owner generic.call keep[i64] let held
                owner {family}.shared.drop[i64]
                held {family}.shared.try_unwrap.match[i64] {{ }} {{ {family}.shared.drop[i64] -1 }} +
            }}
        "#
        );
        assert_eq!(run(&source), [Value::I64(146)]);
    }
}

#[test]
fn module_calls_preserve_original_source_payload_and_returned_view_relationships() {
    use khan::modules::{ModuleLimits, ModuleSource, compile_package};
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let library = ModuleSource {
            id: "sharing".into(),
            name: "sharing".into(),
            text: format!(
                r#"module sharing;
                pub fn make()->{strong}[Text] effects [allocation trap nontermination-possible] {{ "module" {family}.shared.new[Text] }}
                pub fn view(in owner {strong}[Text])->in owner.payload Text effects [] {{ owner {family}.shared.payload[Text] }}
            "#
            ),
            imports: Default::default(),
        };
        let root = ModuleSource {
            id: "app".into(),
            name: "app".into(),
            text: format!(
                r#"module app; use sharing as s;
                pub fn answer()->i64 effects [allocation trap nontermination-possible] {{
                    s.make let owner owner s.view let view view text.len view drop
                    owner {family}.shared.try_unwrap.match[Text]
                        {{ let text text text.len text drop }}
                        {{ {family}.shared.drop[Text] -1 }} +
                }}
                fn main() effects [allocation trap nontermination-possible] {{ answer drop }}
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
        let answer = package.exported_symbol("app", "answer").unwrap();
        assert_eq!(
            eval::execute(package.program(), answer, vec![], &Default::default())
                .unwrap()
                .values,
            [Value::I64(12)]
        );
        assert!(
            eval::execute(
                package.program(),
                package.entry(),
                vec![],
                &Default::default()
            )
            .unwrap()
            .values
            .is_empty()
        );
    }
}

#[test]
fn loop_teardown_restores_live_carrier_reservations() {
    for family in ["local", "atomic"] {
        let source = format!(
            r#"
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                0 while {{ dup 100 < }} {{
                    1 + 7 {family}.shared.new[i64] let owner
                    owner {family}.shared.downgrade[i64] let weak
                    owner {family}.shared.drop[i64]
                    weak {family}.weak.upgrade.match[i64] {{ {family}.shared.drop[i64] -1 }} {{ 0 }} drop
                    weak {family}.weak.drop[i64]
                }}
            }}
        "#
        );
        let result = eval::execute(
            &compile(&source),
            "main",
            vec![],
            &RunLimits {
                max_heap_bytes: 2048,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.values, [Value::I64(100)]);
    }
}

#[test]
fn weak_host_reentry_preflights_graph_lease_before_real_upgrade() {
    for (family, strong, weak) in [
        ("local", "LocalShared", "LocalWeak"),
        ("atomic", "AtomicShared", "AtomicWeak"),
    ] {
        let source = format!(
            r#"
            fn make()->({weak}[i64],{strong}[i64]) effects [allocation trap nontermination-possible] {{
                53 {family}.shared.new[i64] let owner owner {family}.shared.downgrade[i64] owner
            }}
            fn upgrade(take weak {weak}[i64])->{strong}[i64] effects [allocation trap nontermination-possible] {{
                weak {family}.weak.upgrade.match[i64] {{ }} {{ 0 {family}.shared.new[i64] }}
            }}
            fn extract(take owner {strong}[i64])->i64 effects [allocation trap nontermination-possible] {{
                owner {family}.shared.try_unwrap.match[i64] {{ }} {{ {family}.shared.drop[i64] -1 }}
            }}
        "#
        );
        let program = compile(&source);
        let mut pair = eval::execute(&program, "make", vec![], &Default::default())
            .unwrap()
            .values;
        let owner = pair.pop().unwrap();
        let weak = pair.pop().unwrap();
        let upgraded = eval::execute(&program, "upgrade", vec![weak], &Default::default())
            .unwrap()
            .values
            .remove(0);
        assert_eq!(
            eval::execute(&program, "extract", vec![upgraded], &Default::default())
                .unwrap()
                .values,
            [Value::I64(-1)]
        );
        assert_eq!(
            eval::execute(&program, "extract", vec![owner], &Default::default())
                .unwrap()
                .values,
            [Value::I64(53)]
        );

        let mut pair = eval::execute(&program, "make", vec![], &Default::default())
            .unwrap()
            .values;
        let owner = pair.pop().unwrap();
        let weak = pair.pop().unwrap();
        let observation = weak.clone();
        let error = eval::execute(
            &program,
            "upgrade",
            vec![weak],
            &RunLimits {
                max_heap_bytes: 1024,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(error.code, "R105");
        // Failed upgrade published no hidden strong obligation.
        assert_eq!(
            eval::execute(&program, "extract", vec![owner], &Default::default())
                .unwrap()
                .values,
            [Value::I64(53)]
        );
        assert_eq!(
            eval::execute(&program, "upgrade", vec![observation], &Default::default())
                .unwrap_err()
                .code,
            "R010"
        );
    }
}

#[test]
fn independent_source_contexts_cannot_import_live_shared_or_owned_observers() {
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let source = format!(
            r#"
            record Data {{ text Text, child {strong}[i64] }}
            fn shared()->{strong}[i64] effects [allocation trap nontermination-possible] {{ 61 {family}.shared.new[i64] }}
            fn owned()->Data effects [allocation trap nontermination-possible] {{ "real" 61 {family}.shared.new[i64] record.new Data }}
            fn read_shared(take owner {strong}[i64])->i64 effects [allocation trap nontermination-possible] {{
                owner {family}.shared.try_unwrap.match[i64] {{ }} {{ {family}.shared.drop[i64] -1 }}
            }}
            fn read_owned(take data Data)->i64 effects [allocation trap nontermination-possible] {{
                data field.with Data text in {{ text.len }} data drop
            }}
        "#
        );
        let original = compile(&source);
        let unrelated = compile(&source);
        for (factory, reader, expected) in
            [("shared", "read_shared", 61), ("owned", "read_owned", 4)]
        {
            let value = eval::execute(&original, factory, vec![], &Default::default())
                .unwrap()
                .values
                .remove(0);
            let foreign = value.clone();
            assert_eq!(
                eval::execute(&unrelated, reader, vec![foreign], &Default::default())
                    .unwrap_err()
                    .code,
                "R010"
            );
            let observation = value.clone();
            assert_eq!(
                eval::execute(&original, reader, vec![value], &Default::default())
                    .unwrap()
                    .values,
                [Value::I64(expected)]
            );
            assert_eq!(
                eval::execute(&original, reader, vec![observation], &Default::default())
                    .unwrap_err()
                    .code,
                "R010"
            );
        }
    }
}

#[test]
fn recursive_nominal_weak_payloads_share_one_real_schema_arena() {
    for (family, weak) in [("local", "LocalWeak"), ("atomic", "AtomicWeak")] {
        let source = format!(
            r#"
            record Node {{ value i64, next {weak}[Node] }}
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                59 {family}.weak.empty[Node] record.new Node {family}.shared.new[Node] let owner
                owner {family}.shared.payload[Node] let view
                view field.get Node value
                view field.with Node next in {{
                    {family}.weak.upgrade.match[Node] {{ {family}.shared.drop[Node] -1 }} {{ 2 }}
                }} +
                view drop
                owner {family}.shared.try_unwrap.match[Node]
                    {{ let node node field.get Node value node drop }}
                    {{ {family}.shared.drop[Node] -100 }} +
            }}
        "#
        );
        assert_eq!(run(&source), [Value::I64(120)]);
    }
}

#[test]
fn owned_host_observers_do_not_pin_guest_child_after_explicit_drop() {
    for (family, strong, weak) in [
        ("local", "LocalShared", "LocalWeak"),
        ("atomic", "AtomicShared", "AtomicWeak"),
    ] {
        let source = format!(
            r#"
            record Boxed {{ text Text, child {strong}[i64] }}
            fn make()->({weak}[i64],Boxed) effects [allocation trap nontermination-possible] {{
                47 {family}.shared.new[i64] let child
                child {family}.shared.downgrade[i64]
                "owner" child record.new Boxed
            }}
            fn consume(take box Boxed)->i64 effects [allocation trap nontermination-possible] {{
                box field.with Boxed text in {{ text.len }} box drop
            }}
            fn probe(take weak {weak}[i64])->i64 effects [allocation trap nontermination-possible] {{
                weak {family}.weak.upgrade.match[i64] {{ {family}.shared.drop[i64] -1 }} {{ 0 }}
            }}
        "#
        );
        let program = compile(&source);
        let mut values = eval::execute(&program, "make", vec![], &Default::default())
            .unwrap()
            .values;
        let owner = values.pop().unwrap();
        let weak = values.pop().unwrap();
        let observation = owner.clone();
        assert_eq!(
            eval::execute(&program, "consume", vec![owner], &Default::default())
                .unwrap()
                .values,
            [Value::I64(5)]
        );
        assert_eq!(
            eval::execute(&program, "probe", vec![weak], &Default::default())
                .unwrap()
                .values,
            [Value::I64(0)]
        );
        assert_eq!(
            eval::execute(&program, "consume", vec![observation], &Default::default())
                .unwrap_err()
                .code,
            "R010"
        );
    }
}

#[test]
fn rejected_host_preflight_preserves_unclaimed_observation_for_retry() {
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let source = format!(
            r#"
            record Boxed {{ text Text, child {strong}[i64] }}
            fn shared()->{strong}[i64] effects [allocation trap nontermination-possible] {{ 43 {family}.shared.new[i64] }}
            fn owned()->Boxed effects [allocation trap nontermination-possible] {{ "retry" 43 {family}.shared.new[i64] record.new Boxed }}
            fn scalar(take owner {strong}[i64])->i64 effects [allocation trap nontermination-possible] {{
                owner {family}.shared.try_unwrap.match[i64] {{ }} {{ {family}.shared.drop[i64] -1 }}
            }}
            fn aggregate(take owner Boxed)->i64 effects [allocation trap nontermination-possible] {{
                owner field.with Boxed text in {{ text.len }} owner drop
            }}
        "#
        );
        let program = compile(&source);
        for (factory, consume, expected) in [("shared", "scalar", 43), ("owned", "aggregate", 5)] {
            let value = eval::execute(&program, factory, vec![], &Default::default())
                .unwrap()
                .values
                .remove(0);
            let observation = value.clone();
            assert_eq!(
                eval::execute(
                    &program,
                    consume,
                    vec![value],
                    &RunLimits {
                        max_heap_bytes: 0,
                        ..Default::default()
                    }
                )
                .unwrap_err()
                .code,
                "R105"
            );
            assert_eq!(
                eval::execute(&program, consume, vec![observation], &Default::default())
                    .unwrap()
                    .values,
                [Value::I64(expected)]
            );
        }
    }
}

#[test]
fn extracted_active_variant_roundtrips_through_opaque_host_owner() {
    for family in ["local", "atomic"] {
        for (construct, expected) in [
            ("\"variant\" enum.new Choice Textual", 7),
            ("79 enum.new Choice Number", 79),
        ] {
            let source = format!(
                r#"
                enum Choice {{ Textual Text, Number i64 }}
                fn make()->Choice effects [allocation trap nontermination-possible] {{
                    {construct} {family}.shared.new[Choice]
                    {family}.shared.try_unwrap.match[Choice] {{ }} {{
                        {family}.shared.drop[Choice] -1 enum.new Choice Number
                    }}
                }}
                fn consume(take choice Choice)->i64 effects [allocation trap nontermination-possible] {{
                    choice enum.match Choice {{ Textual {{ let text text text.len text drop }} Number {{ }} }}
                }}
            "#
            );
            let program = compile(&source);
            let value = eval::execute(&program, "make", vec![], &Default::default())
                .unwrap()
                .values
                .remove(0);
            assert!(matches!(value, Value::Owned(_)));
            assert_eq!(
                eval::execute(&program, "consume", vec![value], &Default::default())
                    .unwrap()
                    .values,
                [Value::I64(expected)]
            );
        }
    }
}

#[test]
fn opaque_owned_imports_charge_nested_copy_aggregate_storage_before_move() {
    let fields = (0..128)
        .map(|index| format!("f{index} i64"))
        .collect::<Vec<_>>()
        .join(", ");
    let values = format!("73 {}", "0 ".repeat(127));
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let source = format!(
            r#"
            record Blob {{ {fields} }}
            record Envelope {{ text Text, blob Blob, child {strong}[i64] }}
            fn make()->Envelope effects [allocation trap nontermination-possible] {{
                "owned" {values} record.new Blob 7 {family}.shared.new[i64] record.new Envelope
            }}
            fn consume(take owner Envelope)->i64 effects [] {{
                owner field.get Envelope blob field.get Blob f0 owner drop
            }}
        "#
        );
        let program = compile(&source);
        let value = eval::execute(&program, "make", vec![], &Default::default())
            .unwrap()
            .values
            .remove(0);
        let retry = value.clone();
        let failure = eval::execute(
            &program,
            "consume",
            vec![value],
            &RunLimits {
                max_heap_bytes: 4096,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(failure.code, "R105");
        assert_eq!(
            eval::execute(&program, "consume", vec![retry], &Default::default())
                .unwrap()
                .values,
            [Value::I64(73)]
        );
    }
}

#[test]
fn nominal_and_guarded_matches_join_immutable_payload_controls() {
    for family in ["local", "atomic"] {
        for constructor in ["\"arm\" enum.new Choice Owned", "0 enum.new Choice Scalar"] {
            let source = format!(
                r#"
                enum Choice {{ Owned Text, Scalar i64 }}
                fn main()->i64 effects [allocation trap nontermination-possible] {{
                    "abc" {family}.shared.new[Text] let owner
                    {constructor} enum.match Choice {{
                        Owned {{ drop owner {family}.shared.payload[Text] }}
                        Scalar {{ drop owner {family}.shared.payload[Text] }}
                    }}
                    text.len
                    owner {family}.shared.drop[Text]
                }}
            "#
            );
            assert_eq!(run(&source), [Value::I64(3)]);
        }
        let source = format!(
            r#"
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                "abc" {family}.shared.new[Text] let owner
                owner {family}.shared.downgrade[Text] let weak
                weak {family}.weak.upgrade.match[Text] {{
                    {family}.shared.drop[Text] owner {family}.shared.payload[Text]
                }} {{ owner {family}.shared.payload[Text] }}
                text.len
                weak {family}.weak.drop[Text]
                owner {family}.shared.drop[Text]
            }}
        "#
        );
        assert_eq!(run(&source), [Value::I64(3)]);
    }
}

#[test]
fn buffer_payload_roundtrips_preserve_original_allocation_and_spare_capacity() {
    use khan::resources::OwnedBuffer;
    for family in ["local", "atomic"] {
        let source = format!(
            r#"
            record Boxed {{ data Buffer<i64>, marker i64 }}
            enum Choice {{ Owned Boxed, Scalar i64 }}
            fn direct(take data Buffer<i64>)->Buffer<i64> effects [allocation trap nontermination-possible] {{
                data {family}.shared.new[Buffer<i64>]
                {family}.shared.try_unwrap.match[Buffer<i64>]
                    {{ }} {{ {family}.shared.drop[Buffer<i64>] 0 buffer.new }}
            }}
            fn nested(take data Buffer<i64>)->Buffer<i64> effects [allocation trap nontermination-possible] {{
                data 17 record.new Boxed enum.new Choice Owned
                {family}.shared.new[Choice] {family}.shared.try_unwrap.match[Choice]
                    {{ enum.match Choice {{
                        Owned {{
                            let box box field.take Boxed data let extracted
                            extracted box field.init Boxed data
                            box field.take Boxed data
                        }}
                        Scalar {{ drop 0 buffer.new }}
                    }} }}
                    {{ {family}.shared.drop[Choice] 0 buffer.new }}
            }}
        "#
        );
        let program = compile(&source);
        for function in ["direct", "nested"] {
            for values in [vec![], vec![i64::MIN], vec![i64::MIN, -1, 0, i64::MAX]] {
                let mut allocation = Vec::with_capacity(32);
                allocation.extend_from_slice(&values);
                let pointer = allocation.as_ptr();
                let capacity = allocation.capacity();
                let mut output = eval::execute(
                    &program,
                    function,
                    vec![Value::Buffer(OwnedBuffer::from_vec(allocation))],
                    &RunLimits::default(),
                )
                .unwrap()
                .values;
                let Value::Buffer(buffer) = output.pop().unwrap() else {
                    panic!("expected original Buffer owner");
                };
                let allocation = buffer.into_vec();
                assert_eq!(allocation, values, "{family}: {function}");
                assert_eq!(allocation.as_ptr(), pointer, "{family}: {function}");
                assert_eq!(allocation.capacity(), capacity, "{family}: {function}");
            }
        }
    }
}

#[test]
fn shared_buffers_allow_returned_immutable_len_get_and_mutation_after_extraction() {
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let source = format!(
            r#"
            record Boxed {{ data Buffer<i64>, marker i64 }}
            fn view(in owner {strong}[Boxed])->in owner.payload.data Buffer<i64> effects [] {{
                owner {family}.shared.payload[Boxed] field.borrow Boxed data in
            }}
            fn relay(in owner {strong}[Boxed])->in owner.payload.data Buffer<i64> effects [] {{ owner view }}
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                3 buffer.new let data data 1 41 buffer.set
                data 7 record.new Boxed {family}.shared.new[Boxed] let owner
                owner relay let borrowed
                borrowed buffer.len borrowed 1 buffer.get + borrowed drop
                owner {family}.shared.try_unwrap.match[Boxed] {{
                    let box box field.take Boxed data let extracted
                    extracted 1 43 buffer.set extracted box field.init Boxed data
                    box field.with Boxed data in {{ 1 buffer.get }}
                    box drop
                }} {{ {family}.shared.drop[Boxed] -100 }} +
            }}
        "#
        );
        assert_eq!(run(&source), [Value::I64(87)], "{family}");
    }
}

#[test]
fn buffer_payloads_preserve_live_upgrade_still_shared_and_unique_unwrap_paths() {
    for family in ["local", "atomic"] {
        let source = format!(
            r#"
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                2 buffer.new let data data 0 31 buffer.set
                data {family}.shared.new[Buffer<i64>] let owner
                owner {family}.shared.downgrade[Buffer<i64>] let weak
                owner {family}.shared.retain[Buffer<i64>] let twin
                weak {family}.weak.upgrade.match[Buffer<i64>] {{
                    let hit hit {family}.shared.payload[Buffer<i64>] 0 buffer.get
                    hit {family}.shared.drop[Buffer<i64>]
                }} {{ -100 }}
                owner {family}.shared.try_unwrap.match[Buffer<i64>]
                    {{ buffer.drop -200 }}
                    {{
                        let same same {family}.shared.payload[Buffer<i64>] buffer.len
                        same {family}.shared.drop[Buffer<i64>]
                    }} +
                twin {family}.shared.try_unwrap.match[Buffer<i64>]
                    {{ let extracted extracted 0 37 buffer.set extracted 0 buffer.get extracted buffer.drop }}
                    {{ {family}.shared.drop[Buffer<i64>] -300 }} +
                weak {family}.weak.upgrade.match[Buffer<i64>]
                    {{ {family}.shared.drop[Buffer<i64>] -400 }} {{ 1 }} +
                weak {family}.weak.drop[Buffer<i64>]
            }}
        "#
        );
        assert_eq!(run(&source), [Value::I64(71)], "{family}");
    }
}

#[test]
fn recursive_buffer_payload_edges_and_inactive_variant_arms_keep_real_storage() {
    for (family, strong, weak) in [
        ("local", "LocalShared", "LocalWeak"),
        ("atomic", "AtomicShared", "AtomicWeak"),
    ] {
        for (constructor, expected) in [
            ("2 buffer.new enum.new Choice Data", 2),
            ("73 enum.new Choice Number", 73),
        ] {
            let source = format!(
                r#"
                enum Choice {{ Data Buffer<i64>, Number i64 }}
                record Node {{ choice Choice, child {strong}[Buffer<i64>], next {weak}[Node] }}
                fn main()->i64 effects [allocation trap nontermination-possible] {{
                    {constructor} 3 buffer.new {family}.shared.new[Buffer<i64>]
                    {family}.weak.empty[Node] record.new Node {family}.shared.new[Node] let owner
                    owner {family}.shared.payload[Node] let view
                    view field.borrow Node choice in enum.match Choice {{ Data {{ buffer.len }} Number {{ }} }}
                    view field.with Node child in {{ {family}.shared.payload[Buffer<i64>] buffer.len }} +
                    view field.with Node next in {{
                        {family}.weak.upgrade.match[Node] {{ {family}.shared.drop[Node] -100 }} {{ 1 }}
                    }} + view drop
                    owner {family}.shared.try_unwrap.match[Node] {{
                        let node node field.take Node choice
                        enum.match Choice {{ Data {{ let data data buffer.len data buffer.drop }} Number {{ }} }}
                        node drop
                    }} {{ {family}.shared.drop[Node] -1000 }} +
                }}
            "#
            );
            assert_eq!(run(&source), [Value::I64(expected * 2 + 4)], "{family}");
        }
    }
}

#[test]
fn buffer_payload_source_permissions_reject_mutation_consumption_and_expired_loans() {
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let prefix = format!(
            "fn view(in owner {strong}[Buffer<i64>])->in owner.payload Buffer<i64> effects [] \
             {{owner {family}.shared.payload[Buffer<i64>]}}"
        );
        for body in [
            "owner view 0 9 buffer.set".to_owned(),
            "owner view buffer.drop".to_owned(),
            format!(
                "owner view {family}.shared.new[Buffer<i64>] {family}.shared.drop[Buffer<i64>]"
            ),
            format!(
                "owner view let borrowed owner {family}.shared.drop[Buffer<i64>] borrowed buffer.len drop borrowed drop"
            ),
            format!(
                "owner view let borrowed owner {family}.shared.try_unwrap.match[Buffer<i64>] \
                     {{buffer.drop}} {{{family}.shared.drop[Buffer<i64>]}} borrowed buffer.len drop borrowed drop"
            ),
        ] {
            let source = format!(
                "{prefix} fn main() effects [allocation trap nontermination-possible] \
                 {{1 buffer.new {family}.shared.new[Buffer<i64>] let owner {body}}}"
            );
            assert!(
                khan::generics::compile_with_profile(
                    &source,
                    &Default::default(),
                    &Default::default(),
                    LanguageProfile::SharedOwnershipExperiment0,
                )
                .is_err(),
                "{family}: {body}"
            );
        }
    }
}

#[test]
fn repeated_buffer_publication_extraction_and_drop_release_heap_reservations() {
    for family in ["local", "atomic"] {
        let source = format!(
            r#"
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                0 while {{ dup 100 < }} {{
                    1 + 8 buffer.new {family}.shared.new[Buffer<i64>]
                    {family}.shared.try_unwrap.match[Buffer<i64>]
                        {{ buffer.drop }} {{ {family}.shared.drop[Buffer<i64>] }}
                }}
            }}
        "#
        );
        let program = compile(&source);
        let mut low = 0;
        let mut high = RunLimits::default().max_heap_bytes;
        while low + 1 < high {
            let middle = low + (high - low) / 2;
            match eval::execute(
                &program,
                "main",
                vec![],
                &RunLimits {
                    max_heap_bytes: middle,
                    ..Default::default()
                },
            ) {
                Ok(result) => {
                    assert_eq!(result.values, [Value::I64(100)]);
                    high = middle;
                }
                Err(error) => {
                    assert_eq!(error.code, "R105", "{family}: {middle}: {error}");
                    low = middle;
                }
            }
        }
        assert_eq!(
            eval::execute(
                &program,
                "main",
                vec![],
                &RunLimits {
                    max_heap_bytes: high,
                    ..Default::default()
                },
            )
            .unwrap()
            .values,
            [Value::I64(100)]
        );
        assert_eq!(
            eval::execute(
                &program,
                "main",
                vec![],
                &RunLimits {
                    max_heap_bytes: high - 1,
                    ..Default::default()
                },
            )
            .unwrap_err()
            .code,
            "R105"
        );
    }
}

#[test]
fn buffer_projection_bounds_and_trap_cleanup_retire_real_shared_owners() {
    for (family, strong, weak) in [
        ("local", "LocalShared", "LocalWeak"),
        ("atomic", "AtomicShared", "AtomicWeak"),
    ] {
        let source = format!(
            r#"
            fn make()->({weak}[Buffer<i64>],{strong}[Buffer<i64>]) effects [allocation trap nontermination-possible] {{
                2 buffer.new {family}.shared.new[Buffer<i64>] let owner
                owner {family}.shared.downgrade[Buffer<i64>] owner
            }}
            fn fail(take owner {strong}[Buffer<i64>], index i64) effects [trap] {{
                owner {family}.shared.payload[Buffer<i64>] index buffer.get drop
            }}
            fn trap_read(take owner {strong}[Buffer<i64>]) effects [trap] {{
                owner {family}.shared.payload[Buffer<i64>] buffer.len drop trap
            }}
            fn probe(take weak {weak}[Buffer<i64>])->i64 effects [allocation trap nontermination-possible] {{
                weak {family}.weak.upgrade.match[Buffer<i64>]
                    {{ {family}.shared.drop[Buffer<i64>] -1 }} {{ 0 }}
            }}
        "#
        );
        let program = compile(&source);
        for (function, index, code) in [
            ("fail", Some(-1), "R005"),
            ("fail", Some(2), "R005"),
            ("trap_read", None, "R012"),
        ] {
            let mut values = eval::execute(&program, "make", vec![], &Default::default())
                .unwrap()
                .values;
            let owner = values.pop().unwrap();
            let weak = values.pop().unwrap();
            let mut arguments = vec![owner];
            if let Some(index) = index {
                arguments.push(Value::I64(index));
            }
            assert_eq!(
                eval::execute(&program, function, arguments, &Default::default())
                    .unwrap_err()
                    .code,
                code,
                "{family}: {function}"
            );
            assert_eq!(
                eval::execute(&program, "probe", vec![weak], &Default::default())
                    .unwrap()
                    .values,
                [Value::I64(0)]
            );
        }
    }
}

#[test]
fn buffer_payload_publication_requires_initialized_record_and_active_sum_fields() {
    for family in ["local", "atomic"] {
        for body in [
            format!(
                "1 buffer.new 7 record.new Boxed let box \
                 box field.take Boxed data buffer.drop \
                 box {family}.shared.new[Boxed] {family}.shared.drop[Boxed]"
            ),
            format!(
                "1 buffer.new 7 record.new Boxed let box \
                 box field.take Boxed data buffer.drop \
                 box enum.new Choice Owned {family}.shared.new[Choice] {family}.shared.drop[Choice]"
            ),
        ] {
            let source = format!(
                "record Boxed {{data Buffer<i64>, marker i64}} \
                 enum Choice {{Owned Boxed, Number i64}} \
                 fn main() effects [allocation trap nontermination-possible] {{{body}}}"
            );
            assert!(
                khan::generics::compile_with_profile(
                    &source,
                    &Default::default(),
                    &Default::default(),
                    LanguageProfile::SharedOwnershipExperiment0,
                )
                .is_err(),
                "{family}: {body}"
            );
        }
    }
}
