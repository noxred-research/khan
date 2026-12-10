#![cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]

use khan::check::LanguageProfile;

fn compile(source: &str) -> Result<khan::check::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        source,
        &khan::Limits::default(),
        LanguageProfile::SharedOwnershipExperiment0,
    )
}

#[test]
fn strong_weak_and_both_guarded_outcomes_check_for_each_family() {
    for family in ["local", "atomic"] {
        compile(&format!("fn main() effects [allocation trap nontermination-possible] {{
            9 {family}.shared.new[i64] let owner
            owner {family}.shared.retain[i64] let second
            owner {family}.shared.downgrade[i64] let weak
            weak {family}.weak.upgrade.match[i64] {{ {family}.shared.drop[i64] }} {{ }}
            second {family}.shared.try_unwrap.match[i64] {{ drop }} {{ {family}.shared.drop[i64] }}
            owner {family}.shared.payload[i64] drop
            weak {family}.weak.retain[i64] {family}.weak.drop[i64]
            {family}.weak.empty[i64] {family}.weak.upgrade.match[i64] {{ {family}.shared.drop[i64] }} {{ }}
        }}")).unwrap();
    }
}

#[test]
fn source_checker_rejects_wrong_payload_family_and_moved_handles() {
    for body in [
        "1 local.shared.new[i64] atomic.shared.drop[i64]",
        "1 local.shared.new[i64] local.shared.drop[i32]",
        "1 local.shared.new[i64] dup local.shared.drop[i64] local.shared.drop[i64]",
        "1 local.shared.new[i64] let h h local.shared.drop[i64] h local.shared.payload[i64] drop",
        "local.weak.empty[i64] local.shared.payload[i64] drop",
        "1 local.shared.new[i64] let h h local.shared.try_unwrap.match[i64] { drop } { local.shared.drop[i64] } h local.shared.drop[i64]",
    ] {
        assert!(
            compile(&format!(
                "fn main() effects [allocation trap nontermination-possible] {{ {body} }}"
            ))
            .is_err(),
            "{body}"
        );
    }
}

#[test]
fn source_effect_bounds_include_checked_counts_and_atomic_retries() {
    assert!(
        compile("fn main() effects [] { 1 local.shared.new[i64] local.shared.drop[i64] }").is_err()
    );
    assert!(compile("fn retain(in h LocalShared[i64])->LocalShared[i64] effects [] { h local.shared.retain[i64] } fn main() effects [] {}").is_err());
    assert!(compile("fn retain(in h AtomicShared[i64])->AtomicShared[i64] effects [trap] { h atomic.shared.retain[i64] } fn main() effects [] {}").is_err());
    compile("fn retain(in h LocalShared[i64])->LocalShared[i64] effects [trap] { h local.shared.retain[i64] } fn main() effects [] {}").unwrap();
    compile("fn retain(in h AtomicShared[i64])->AtomicShared[i64] effects [trap nontermination-possible] { h atomic.shared.retain[i64] } fn main() effects [] {}").unwrap();
}

#[test]
fn exact_returned_payload_view_pins_the_original_input() {
    for (family, handle) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        compile(&format!("fn view(in h {handle}[Text])->in h.payload Text effects [] {{ h {family}.shared.payload[Text] }} fn main() effects [allocation trap] {{ \"value\" {family}.shared.new[Text] let h h view text.len drop }}")).unwrap();
        assert!(compile(&format!("fn wrong(in first {handle}[Text], in second {handle}[Text])->in first.payload Text effects [] {{ second {family}.shared.payload[Text] }} fn main() effects [] {{}}")).is_err());
        assert!(compile(&format!("fn main() effects [allocation trap] {{ \"value\" {family}.shared.new[Text] let h h {family}.shared.payload[Text] let view h {family}.shared.drop[Text] view text.len drop }}")).is_err());
    }
}

#[test]
fn omitted_source_cannot_reuse_released_shared_owners() {
    for family in ["local", "atomic"] {
        assert!(compile(&format!("fn main() effects [allocation trap] {{ 1 {family}.shared.new[i64] let h trap h {family}.shared.drop[i64] h {family}.shared.drop[i64] }}")).is_err());
    }
}

#[test]
fn raw_checker_and_kir_cannot_republish_source_shared_authority() {
    let checked = compile(
        "fn main() effects [allocation trap] { 1 local.shared.new[i64] local.shared.drop[i64] }",
    )
    .unwrap();
    assert!(
        khan::check::check_with_profile(
            checked.clone().into_program(),
            &khan::Limits::default(),
            LanguageProfile::SharedOwnershipExperiment0
        )
        .is_err()
    );
    let lowered = khan::kir::lower(&checked).unwrap();
    assert!(khan::kir::verify(lowered.program().clone(), &Default::default()).is_err());
    assert!(khan::effects::analyze_source(checked.program(), &Default::default()).is_err());
    assert!(
        khan::effects::analyze_kir(lowered.program(), &Default::default(), &Default::default())
            .is_err()
    );
}

#[test]
fn immutable_variant_payload_matches_keep_the_strong_input_pinned() {
    for family in ["local", "atomic"] {
        compile(&format!(
            "enum Choice {{ Textual Text, Scalar i64 }}
            fn main()->i64 effects [allocation trap] {{
                \"payload\" enum.new Choice Textual {family}.shared.new[Choice] let owner
                owner {family}.shared.payload[Choice] let projection
                projection enum.match Choice {{ Textual {{ text.len }} Scalar {{ }} }}
            }}"
        ))
        .unwrap();
        assert!(
            compile(&format!(
                "enum Choice {{ Textual Text, Scalar i64 }}
            fn main() effects [allocation trap] {{
                \"payload\" enum.new Choice Textual {family}.shared.new[Choice] let owner
                owner {family}.shared.payload[Choice] let projection
                projection enum.match Choice {{
                    Textual {{ let text owner {family}.shared.drop[Choice] text text.len drop }}
                    Scalar {{ drop }}
                }}
            }}"
            ))
            .is_err()
        );
    }
}

#[test]
fn nested_handle_payloads_allow_only_copy_or_immutable_field_projections() {
    for family in ["local", "atomic"] {
        compile(&format!(
            "record Container {{ text Text, next LocalWeak[i64] }}
            fn main()->i64 effects [allocation trap] {{
                \"payload\" local.weak.empty[i64] record.new Container
                {family}.shared.new[Container] let owner
                owner {family}.shared.payload[Container] field.borrow Container text in text.len
            }}"
        ))
        .unwrap();
        assert!(
            compile(&format!(
                "record Container {{ text Text, next LocalWeak[i64] }}
            fn main() effects [allocation trap] {{
                \"payload\" local.weak.empty[i64] record.new Container
                {family}.shared.new[Container] let owner
                owner {family}.shared.payload[Container] field.take Container text drop drop
            }}"
            ))
            .is_err()
        );
    }
}

#[test]
fn owning_recursive_records_preserve_fields_and_returned_payload_paths() {
    for (family, strong, weak) in [
        ("local", "LocalShared", "LocalWeak"),
        ("atomic", "AtomicShared", "AtomicWeak"),
    ] {
        compile(&format!(r#"
            record Node {{ text Text, next {weak}[Node], child {strong}[i64], marker i64 }}
            fn text(in node Node)->in node.text Text effects [] {{
                node field.borrow Node text in
            }}
            fn view(in owner {strong}[Node])->in owner.payload.text Text effects [] {{
                owner {family}.shared.payload[Node] text
            }}
            fn renew(take node Node)->Node effects [] {{
                node field.take Node text node field.init Node text node
            }}
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                "payload" {family}.weak.empty[Node] 7 {family}.shared.new[i64] 19 record.new Node renew let node
                node field.with Node text in {{ text.len }} drop
                node field.with Node child in {{
                    {family}.shared.retain[i64] {family}.shared.drop[i64]
                }}
                node field.get Node marker
                node {family}.shared.new[Node] let owner
                owner view text.len +
            }}
        "#)).unwrap();
    }
}

#[test]
fn generic_owning_records_keep_copy_fields_and_exact_handle_types() {
    for (family, weak) in [("local", "LocalWeak"), ("atomic", "AtomicWeak")] {
        compile(&format!(
            r#"
            record Box generic [T] where [T Copy] {{
                marker T, text Text, next {weak}[i64]
            }}
            record Ground {{ text Text, next {weak}[i64] }}
            word make generic [T] where [T Copy] [T -- Box[T]]
                effects [allocation trap nontermination-possible] {{
                "payload" {family}.weak.empty[i64] record.new Box[T]
            }}
            word ground generic [T] where [T Copy] [T -- Ground]
                effects [allocation trap nontermination-possible] {{
                drop "payload" {family}.weak.empty[i64] record.new Ground
            }}
            word marker generic [T] where [T Copy] [Box[T] -- T] effects [] {{
                field.get Box[T] marker
            }}
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                true generic.call make[bool] generic.call marker[bool] drop
                23 generic.call make[i64] generic.call marker[i64]
                0 generic.call ground[i64] drop
            }}
        "#
        ))
        .unwrap();
    }
}

#[test]
fn owning_records_reject_wrong_family_nominal_moves_and_holes() {
    for (family, weak, other) in [
        ("local", "LocalWeak", "atomic"),
        ("atomic", "AtomicWeak", "local"),
    ] {
        let declarations = format!(
            r#"
            record Node {{ text Text, next {weak}[Node], marker i64 }}
            record Other {{ text Text, next {weak}[Node], marker i64 }}
            fn publish(take node Node)->Node effects [] {{ node }}
        "#
        );
        for body in [
            format!("\"payload\" {other}.weak.empty[Node] 19 record.new Node drop"),
            format!("\"payload\" {family}.weak.empty[Node] record.new Node drop"),
            format!(
                "\"payload\" {family}.weak.empty[Node] let next next 19 record.new Node drop next {family}.weak.drop[Node]"
            ),
            format!("\"payload\" {family}.weak.empty[Node] 19 record.new Other publish drop"),
            format!(
                "\"payload\" {family}.weak.empty[Node] 19 record.new Node let node node field.take Node text drop node field.take Node text drop"
            ),
            format!(
                "\"payload\" {family}.weak.empty[Node] 19 record.new Node let node node field.take Node text drop node publish drop"
            ),
            format!(
                "\"payload\" {family}.weak.empty[Node] 19 record.new Node let node node field.take Node marker drop node field.get Node marker drop"
            ),
        ] {
            assert!(compile(&format!("{declarations} fn main() effects [allocation trap nontermination-possible] {{ {body} }}")).is_err(), "{body}");
        }
    }
}

#[test]
fn copied_shared_enum_payloads_keep_exhaustive_nominal_matching() {
    for family in ["local", "atomic"] {
        compile(&format!(
            "enum Choice {{ A i64, B i64 }}
            fn main()->i64 effects [allocation trap nontermination-possible] {{
                7 enum.new Choice A {family}.shared.new[Choice] let owner
                owner {family}.shared.payload[Choice]
                enum.match Choice {{ A {{ }} B {{ }} }}
            }}"
        ))
        .unwrap();
    }
}

#[test]
fn intrinsic_outcome_payloads_use_exact_count_family_companions() {
    use khan::ast::Type;
    let source = khan::shared_source_types::compile(
        "",
        &[
            "LocalShared[i64]",
            "LocalWeak[i64]",
            "AtomicShared[i64]",
            "AtomicWeak[i64]",
            "LocalUpgrade[i64]",
            "AtomicUpgrade[i64]",
            "LocalUnwrap[i64]",
            "AtomicUnwrap[i64]",
        ],
        &Default::default(),
    )
    .unwrap();
    let context = source.context();
    let types: Vec<_> = source
        .roots()
        .iter()
        .map(|root| context.ground_type_of(root).unwrap())
        .collect();
    for (outcome, tag, expected) in [
        (types[4], 0, types[0]),
        (types[5], 0, types[2]),
        (types[6], 0, Type::I64),
        (types[6], 1, types[0]),
        (types[7], 0, Type::I64),
        (types[7], 1, types[2]),
    ] {
        assert_eq!(
            context.affine_variant_payload_type(outcome, tag).unwrap(),
            expected
        );
        assert_eq!(
            context
                .affine_union_shape(outcome, Default::default())
                .unwrap()
                .payload_type(tag),
            Some(expected)
        );
        assert!(context.affine_variant_payload_type(outcome, 2).is_err());
    }
    for outcome in [types[4], types[5]] {
        assert!(context.affine_variant_payload_type(outcome, 1).is_err());
        assert_eq!(
            context
                .affine_union_shape(outcome, Default::default())
                .unwrap()
                .payload_type(1),
            None
        );
    }
}

#[test]
fn shared_source_octet_operations_keep_exact_owned_descriptors() {
    for family in ["local", "atomic"] {
        compile(&format!(
            "fn main()->i64 effects [allocation trap nontermination-possible] {{
            \"payload\" {family}.shared.new[Text] let owner
            owner {family}.shared.payload[Text] text.copy
            text.encode bytes.copy bytes.decode text.len
            owner {family}.shared.payload[Text] 0 3 text.slice.with {{ text.len }} +
            b\"bytes\" {family}.shared.new[Bytes] let bytes
            bytes {family}.shared.payload[Bytes] bytes.copy bytes.len +
        }}"
        ))
        .unwrap();
        compile(&format!(
            "fn main() effects [allocation trap] {{
            1 {family}.shared.new[i64] let owner
            trap \"omitted\" text.copy text.encode bytes.copy bytes.decode drop
        }}"
        ))
        .unwrap();
        assert!(
            compile(&format!(
                "fn main() effects [allocation trap] {{
            \"payload\" {family}.shared.new[Text] let owner
            owner {family}.shared.payload[Text] bytes.len drop
        }}"
            ))
            .is_err()
        );
    }
}

#[test]
fn match_view_joins_reject_other_roots_owned_values_and_early_owner_drop() {
    for (family, handle) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        for other in [
            format!("second {family}.shared.payload[Text]"),
            "\"owned result\"".to_owned(),
        ] {
            let source = format!(
                "enum Choice {{ A Text, B i64 }}
                fn choose(in first {handle}[Text], in second {handle}[Text], take choice Choice)
                    -> in first.payload Text effects [allocation trap nontermination-possible] {{
                    choice enum.match Choice {{
                        A {{ drop first {family}.shared.payload[Text] }}
                        B {{ drop {other} }}
                    }}
                }}
                fn main() effects [] {{}}"
            );
            assert!(compile(&source).is_err(), "{source}");
        }
        let source = format!(
            "enum Choice {{ A Text, B i64 }}
            fn main() effects [allocation trap nontermination-possible] {{
                \"payload\" {family}.shared.new[Text] let owner
                0 enum.new Choice B enum.match Choice {{
                    A {{ drop owner {family}.shared.payload[Text] }}
                    B {{ drop owner {family}.shared.payload[Text] }}
                }} let view
                owner {family}.shared.drop[Text]
                view text.len drop
            }}"
        );
        assert!(compile(&source).is_err(), "{source}");
    }
}
