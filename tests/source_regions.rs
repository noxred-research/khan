#![cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]

use khan::check::LanguageProfile;
use khan::kir;
use khan::ownership::{BlockId, Op, OwnershipProgram, SourceOwnedResult, Terminator};
use khan::type_context::SharedHandleFamily;
use std::collections::BTreeSet;

fn lower(source: &str) -> Result<kir::VerifiedProgram, khan::Diagnostic> {
    let checked = khan::compile_with_profile(
        source,
        &khan::Limits::default(),
        LanguageProfile::SharedOwnershipExperiment0,
    )?;
    kir::lower(&checked)
}

fn results<'a>(
    proof: &'a kir::VerifiedProgram,
    function: &str,
) -> impl Iterator<Item = &'a [SourceOwnedResult]> {
    proof.resource_ir().functions()[function]
        .certificate()
        .exit_summaries()
        .iter()
        .map(|exit| exit.source_owned_results.as_slice())
}

#[test]
fn readonly_result_cases_keep_original_input_and_result_ordinal_gaps() {
    for (family, strong) in [("local", "LocalShared"), ("atomic", "AtomicShared")] {
        let proof = lower(&format!(
            "fn choose(flag bool, in left {strong}[i64], gap i64, pad bool, in right {strong}[i64])
                ->(i64,{strong}[i64]) effects [trap nontermination-possible] {{
                gap flag if {{left {family}.shared.retain[i64]}}
                            else {{right {family}.shared.retain[i64]}}
            }}
            fn main() effects [allocation trap nontermination-possible] {{
                11 {family}.shared.new[i64] let left
                22 {family}.shared.new[i64] let right
                true left 9 false right choose {family}.shared.drop[i64] drop
            }}"
        ))
        .unwrap();
        let dependencies = results(&proof, "choose")
            .map(|returned| {
                let [result] = returned else {
                    panic!("one owning result after a Copy result")
                };
                assert_eq!(result.result_ordinal(), 1);
                result.input_dependencies().to_vec()
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(dependencies, BTreeSet::from([vec![1], vec![4]]));
        assert!(results(&proof, "main").all(|returned| returned.is_empty()));
    }
}

#[test]
fn joint_result_cases_do_not_recombine_exchanged_readonly_origins() {
    let proof = lower(
        "fn pair(flag bool, in left LocalShared[i64], in right LocalShared[i64])
            ->(LocalShared[i64],LocalShared[i64]) effects [trap] {
            flag if {
                left local.shared.retain[i64] right local.shared.retain[i64]
            } else {
                right local.shared.retain[i64] left local.shared.retain[i64]
            }
        }
        fn main() effects [allocation trap] {
            1 local.shared.new[i64] let left 2 local.shared.new[i64] let right
            true left right pair local.shared.drop[i64] local.shared.drop[i64]
        }",
    )
    .unwrap();
    let pairs = results(&proof, "pair")
        .map(|returned| {
            let [left, right] = returned else {
                panic!("two joint owning results")
            };
            assert_eq!((left.result_ordinal(), right.result_ordinal()), (0, 1));
            (
                left.input_dependencies().to_vec(),
                right.input_dependencies().to_vec(),
            )
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(
        pairs,
        BTreeSet::from([(vec![1], vec![2]), (vec![2], vec![1])])
    );
}

#[test]
fn consumed_nested_entry_selections_keep_their_distinct_return_origins() {
    let proof = lower(
        "enum Choice { First Text, Second Text }
        record Envelope { choice Choice, marker i64 }
        fn choose(take envelope Envelope, in first LocalShared[i64], in second LocalShared[i64])
            ->LocalShared[i64] effects [trap] {
            envelope field.take Envelope choice
            enum.match Choice {
                First {drop first local.shared.retain[i64]}
                Second {drop second local.shared.retain[i64]}
            }
            let result envelope drop result
        }
        fn main() effects [allocation trap] {
            1 local.shared.new[i64] let first 2 local.shared.new[i64] let second
            \"first\" enum.new Choice First 7 record.new Envelope
            first second choose local.shared.drop[i64]
        }",
    )
    .unwrap();
    let dependencies = results(&proof, "choose")
        .map(|returned| {
            let [result] = returned else {
                panic!("one selected owning result")
            };
            result.input_dependencies().to_vec()
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(dependencies, BTreeSet::from([vec![1], vec![2]]));
    let input = &proof.resource_ir().functions()["choose"]
        .certificate()
        .source_inputs()[0];
    assert_eq!(input.ordinal(), 0);
    assert_eq!(input.kind(), khan::ownership::InputKind::Owned);
    assert_eq!(input.shape().alternative_count(), 2);
}

#[test]
fn mutable_only_calls_install_selected_tags_and_preserve_unrelated_siblings() {
    for (incoming, leaves) in [
        ("7 record.new Marker enum.new Choice Empty", 1),
        ("\"new\" enum.new Choice Full", 2),
    ] {
        let proof = lower(&format!(
            "record Marker {{ marker i64 }}
            enum Choice {{ Empty Marker, Full Text }}
            record Box {{ choice Choice, sibling LocalWeak[i64] }}
            fn replace(inout box Box, take incoming Choice) effects [] {{
                box field.take Box choice drop incoming box field.init Box choice
            }}
            fn unchanged(inout box Box) effects [] {{}}
            fn main()->Box effects [allocation trap] {{
                \"old\" enum.new Choice Full local.weak.empty[i64] record.new Box let box
                box unchanged box {incoming} replace box
            }}"
        ))
        .unwrap();
        let exits = proof.resource_ir().functions()["replace"]
            .certificate()
            .exit_summaries();
        assert!(!exits.is_empty());
        assert!(
            exits
                .iter()
                .all(|exit| exit.source_owned_results.is_empty())
        );
        let mut cases = 0;
        for returned in results(&proof, "main") {
            let [result] = returned else {
                panic!("one complete updated Box")
            };
            assert_eq!(result.shape().leaf_count(), leaves);
            assert_eq!(result.result_ordinal(), 0);
            cases += 1;
        }
        assert_ne!(cases, 0);
    }
}

#[test]
fn zero_leaf_entry_and_result_keep_root_dependencies_without_inventing_leaves() {
    let proof = lower(
        "record Marker { marker i64 }
        enum Choice { Empty Marker, Full Text }
        fn identity(take choice Choice)->Choice effects [] {choice}
        fn main()->Choice effects [] {
            7 record.new Marker enum.new Choice Empty identity
        }",
    )
    .unwrap();
    let mut counts = BTreeSet::new();
    for returned in results(&proof, "identity") {
        let [result] = returned else {
            panic!("one selected Choice root")
        };
        assert_eq!(result.input_dependencies(), &[0]);
        counts.insert(result.shape().leaf_count());
    }
    assert_eq!(counts, BTreeSet::from([0, 1]));
    let mut cases = 0;
    for returned in results(&proof, "main") {
        let [result] = returned else {
            panic!("one zero-leaf owning result")
        };
        assert_eq!(result.shape().leaf_count(), 0);
        cases += 1;
    }
    assert_ne!(cases, 0);
}

#[test]
fn dropped_and_trapping_body_constraints_are_checked_without_owned_results() {
    let proof = lower(
        "record Pair { left LocalShared[i64], right LocalShared[i64] }
        fn pack_drop(in left LocalShared[i64], in right LocalShared[i64]) effects [trap] {
            left local.shared.retain[i64] right local.shared.retain[i64] record.new Pair drop
        }
        fn pack_trap(in left LocalShared[i64], in right LocalShared[i64]) effects [trap] {
            left local.shared.retain[i64] right local.shared.retain[i64] record.new Pair drop trap
        }
        fn main() effects [allocation trap] {
            1 local.shared.new[i64] let left 2 local.shared.new[i64] let right
            left right pack_drop
        }",
    )
    .unwrap();
    assert!(proof.resource_ir().functions().contains_key("pack_trap"));
    assert!(results(&proof, "pack_drop").all(|returned| returned.is_empty()));
    for prefix in ["", "trap"] {
        let error = lower(&format!(
            "fn unused(in owner LocalShared[i64]) effects [trap] {{
                {prefix} owner local.shared.drop[i64]
            }} fn main() effects [] {{}}"
        ))
        .unwrap_err();
        assert_ne!(
            error.code, "P001",
            "ownership failure must not be a parser failure"
        );
    }
}

#[test]
fn recursive_relations_ground_base_cases_and_mutual_composition() {
    let proof = lower(
        "fn even(n i64, in owner LocalShared[i64])->LocalShared[i64]
            effects [trap nontermination-possible] {
            n 0 == if {owner local.shared.retain[i64]} else {n 1 - owner odd}
        }
        fn odd(n i64, in owner LocalShared[i64])->LocalShared[i64]
            effects [trap nontermination-possible] {n owner even}
        fn main() effects [allocation trap nontermination-possible] {
            1 local.shared.new[i64] let owner
            2 owner even local.shared.drop[i64]
        }",
    )
    .unwrap();
    for function in ["even", "odd"] {
        assert!(results(&proof, function).any(|returned| !returned.is_empty()));
    }
}

#[test]
fn unrelated_recursive_result_does_not_poison_independent_root_grounding() {
    let proof = lower(
        "fn fresh(in owner LocalShared[i64])->LocalShared[i64]
            effects [allocation trap nontermination-possible] {
            owner fresh local.shared.drop[i64] 7 local.shared.new[i64]
        }
        fn main() effects [] {}",
    )
    .unwrap();
    let mut cases = 0;
    for returned in results(&proof, "fresh") {
        let [result] = returned else {
            panic!("one independently allocated result")
        };
        assert!(result.input_dependencies().is_empty());
        cases += 1;
    }
    assert_ne!(cases, 0);
}

#[test]
fn ungrounded_owner_result_cycles_fail_even_in_unused_functions() {
    for declarations in [
        "fn cycle(in owner LocalShared[i64])->LocalShared[i64]
            effects [trap nontermination-possible] {owner cycle}",
        "fn first(in owner LocalShared[i64])->LocalShared[i64]
            effects [trap nontermination-possible] {owner second}
         fn second(in owner LocalShared[i64])->LocalShared[i64]
            effects [trap nontermination-possible] {owner first}",
    ] {
        let error = lower(&format!("{declarations} fn main() effects [] {{}}")).unwrap_err();
        assert!(error.message.contains("unresolved"), "{error}");
    }
}

#[test]
fn public_raw_verifier_rejects_source_call_descriptors_before_reachability() {
    let proof = lower(
        "fn retain(in owner LocalWeak[i64])->LocalWeak[i64] effects [trap] {
            owner local.weak.retain[i64]
        }
        fn main()->LocalWeak[i64] effects [allocation trap] {
            local.weak.empty[i64] let owner owner retain
        }",
    )
    .unwrap();
    let descriptor = proof.resource_ir().functions()["main"]
        .certificate()
        .program()
        .blocks
        .iter()
        .flat_map(|block| &block.operations)
        .find(|op| matches!(op, Op::SourceAffineCall { .. }))
        .expect("source-bound call descriptor")
        .clone();
    let raw = OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            khan::ownership::BasicBlock {
                id: BlockId(0),
                operations: vec![],
                terminator: Terminator::Return,
            },
            khan::ownership::BasicBlock {
                id: BlockId(1),
                operations: vec![descriptor],
                terminator: Terminator::Return,
            },
        ],
    };
    let error = khan::ownership::verify(&raw, &Default::default()).unwrap_err();
    assert_eq!(error.code, "O107");
}

#[test]
fn no_normal_return_calls_do_not_materialize_declared_owner_outputs() {
    let proof = lower(
        "fn stop()->LocalShared[i64] effects [trap] {trap}
        fn main() effects [trap] {
            stop let missing trap missing local.shared.drop[i64]
        }",
    )
    .unwrap();
    assert!(
        proof.resource_ir().functions()["main"]
            .certificate()
            .exit_summaries()
            .is_empty()
    );
}

#[test]
fn omitted_source_calls_propagate_bottom_without_accessing_fresh_output_places() {
    lower(
        "fn stop()->LocalShared[i64] effects [trap] {trap}
        fn main() effects [trap] {
            trap stop let missing missing local.shared.drop[i64]
        }",
    )
    .unwrap();
}

#[test]
fn nonreturn_markers_cover_nested_match_successors_without_variant_payload_owners() {
    let proof = lower(
        "record Marker { marker i64 }
        enum Choice { Empty Marker, Full Text }
        fn stop()->Choice effects [trap] {trap}
        fn main() effects [trap] {
            stop enum.match Choice {
                Empty {drop trap}
                Full {drop trap}
            }
        }",
    )
    .unwrap();
    assert!(
        proof.resource_ir().functions()["main"]
            .certificate()
            .exit_summaries()
            .is_empty()
    );
}

#[test]
fn bottom_branch_does_not_erase_a_real_return_or_invent_an_independent_result() {
    let proof = lower(
        "fn stop()->LocalShared[i64] effects [trap] {trap}
        fn choose(flag bool, in owner LocalShared[i64])->LocalShared[i64] effects [trap] {
            flag if {stop} else {owner local.shared.retain[i64]}
        }
        fn main() effects [allocation trap] {
            1 local.shared.new[i64] let owner false owner choose local.shared.drop[i64]
        }",
    )
    .unwrap();
    let mut cases = 0;
    for returned in results(&proof, "choose") {
        let [result] = returned else {
            panic!("one real normal result")
        };
        assert_eq!(result.input_dependencies(), &[1]);
        cases += 1;
    }
    assert_ne!(cases, 0);
}

#[test]
fn borrowed_result_ordinals_survive_copy_gaps_and_owned_siblings_on_live_and_dead_calls() {
    for prefix in ["", "trap"] {
        let proof = lower(&format!(
            "fn split(n i64, in owner LocalShared[i64])
                ->(i64,in owner LocalShared[i64],i64,in owner LocalShared[i64],LocalShared[i64])
                effects [trap] {{
                n owner n owner owner local.shared.retain[i64]
            }}
            fn main() effects [allocation trap] {{
                {prefix}
                1 local.shared.new[i64] let owner
                7 owner split local.shared.drop[i64]
                let second drop let first drop
                first local.shared.payload[i64] drop first drop
                second local.shared.payload[i64] drop second drop
            }}"
        ))
        .unwrap();
        let exits = proof.resource_ir().functions()["split"]
            .certificate()
            .exit_summaries();
        assert!(!exits.is_empty());
        for exit in exits {
            assert_eq!(exit.source_returned_borrows.len(), 2);
            assert!(
                exit.source_returned_borrows
                    .iter()
                    .all(|view| view.input_ordinal() == 1)
            );
            let [owned] = exit.source_owned_results.as_slice() else {
                panic!("one owned sibling of two borrowed results")
            };
            assert_eq!(owned.result_ordinal(), 4);
            assert_eq!(owned.input_dependencies(), &[1]);
        }
    }
}

fn assert_joint_borrowed_selections(
    proof: &kir::VerifiedProgram,
    function: &str,
    input: usize,
    path: &[khan::ast::LoanPathStep],
    families: &[SharedHandleFamily],
) -> BTreeSet<usize> {
    let resource = &proof.resource_ir().functions()[function];
    let source = proof
        .program()
        .functions
        .iter()
        .find(|source| source.name == function)
        .expect("actual source function");
    assert_eq!(
        source
            .result_loans
            .iter()
            .enumerate()
            .filter_map(|(ordinal, relation)| relation.as_ref().map(|_| ordinal))
            .collect::<Vec<_>>(),
        [1, 3]
    );
    let mut selections = BTreeSet::new();
    for exit in resource.certificate().exit_summaries() {
        let [left, right] = exit.source_returned_borrows.as_slice() else {
            panic!("one complete pair of borrowed results per normal exit")
        };
        assert_eq!(left.input_ordinal(), input);
        assert_eq!(right.input_ordinal(), input);
        assert_eq!(left.owner_input_ordinal(), input);
        assert_eq!(right.owner_input_ordinal(), input);
        assert_eq!(left.path(), path);
        assert_eq!(right.path(), path);
        assert_eq!(left.kind(), khan::ownership::LoanKind::Shared);
        assert_eq!(right.kind(), khan::ownership::LoanKind::Shared);
        assert_eq!(
            left.shape(),
            right.shape(),
            "same opaque payload cannot select two alternatives"
        );
        assert_eq!(left.owner_path(), right.owner_path());
        let left_chain = left.payload_chain().collect::<Vec<_>>();
        let right_chain = right.payload_chain().collect::<Vec<_>>();
        assert_eq!(
            left_chain, right_chain,
            "the entire selected payload/pin chain is joint"
        );
        assert_eq!(
            left_chain
                .iter()
                .map(|(handle, _, _)| {
                    handle
                        .shared_handle()
                        .expect("payload pin is a strong handle")
                        .0
                })
                .collect::<Vec<_>>(),
            families
        );
        assert!(
            source.blocks.iter().any(|block| {
                let kir::Terminator::Return(returned) = &block.terminator else {
                    return false;
                };
                returned
                    .get(1)
                    .and_then(|value| resource.places().get(&value.id))
                    == Some(&left.result())
                    && returned
                        .get(3)
                        .and_then(|value| resource.places().get(&value.id))
                        == Some(&right.result())
            }),
            "borrowed results retain original output ordinals across Copy gaps"
        );
        selections.insert(left.shape().leaf_count());
    }
    assert!(!selections.is_empty(), "normal relation must not vanish");
    selections
}

#[test]
fn paired_opaque_payload_returns_are_joint_across_copy_gaps_and_forwarding_calls() {
    use khan::ast::LoanPathStep;
    for (family, strong, handle_family) in [
        ("local", "LocalShared", SharedHandleFamily::LocalStrong),
        ("atomic", "AtomicShared", SharedHandleFamily::AtomicStrong),
    ] {
        for (types, empty, full) in [
            (
                "record Marker { marker i64 } enum Choice { Empty Marker, Full Text }",
                "7 record.new Marker enum.new Choice Empty",
                "\"full\" enum.new Choice Full",
            ),
            (
                "record Marker { marker i64 } enum Selected { Empty Marker, Full Text }
                 record Choice { selected Selected, marker i64 }",
                "7 record.new Marker enum.new Selected Empty 8 record.new Choice",
                "\"full\" enum.new Selected Full 8 record.new Choice",
            ),
        ] {
            for payload in [empty, full] {
                let proof = lower(&format!(
                    "{types}
                    fn views(n i64, in owner {strong}[Choice])
                        ->(i64,in owner.payload Choice,i64,in owner.payload Choice) effects [] {{
                        n owner {family}.shared.payload[Choice]
                        n owner {family}.shared.payload[Choice]
                    }}
                    fn forward(n i64, in owner {strong}[Choice])
                        ->(i64,in owner.payload Choice,i64,in owner.payload Choice) effects [] {{
                        n owner views
                    }}
                    fn main() effects [allocation trap nontermination-possible] {{
                        {payload} {family}.shared.new[Choice] let owner
                        9 owner forward let second drop let first drop first drop second drop
                    }}"
                ))
                .unwrap();
                for function in ["views", "forward"] {
                    assert_eq!(
                        assert_joint_borrowed_selections(
                            &proof,
                            function,
                            1,
                            &[LoanPathStep::SharedPayload {
                                family: handle_family
                            }],
                            &[handle_family],
                        ),
                        BTreeSet::from([0, 1])
                    );
                }
            }
        }
    }
}

#[test]
fn paired_payload_returns_preserve_record_prefixes_and_two_distinct_strong_pins() {
    use khan::ast::LoanPathStep;
    for (outer, outer_type, outer_family, inner, inner_type, inner_family) in [
        (
            "local",
            "LocalShared",
            SharedHandleFamily::LocalStrong,
            "atomic",
            "AtomicShared",
            SharedHandleFamily::AtomicStrong,
        ),
        (
            "atomic",
            "AtomicShared",
            SharedHandleFamily::AtomicStrong,
            "local",
            "LocalShared",
            SharedHandleFamily::LocalStrong,
        ),
    ] {
        let proof = lower(&format!(
            "record Marker {{ marker i64 }}
            enum Selected {{ Empty Marker, Full Text }}
            record Choice {{ selected Selected, marker i64 }}
            record Mid {{ handle {inner_type}[Choice], marker i64 }}
            record Outer {{ handle {outer_type}[Mid] }}
            fn views(n i64, in owner Outer)
                ->(i64,in owner.handle.payload.handle.payload Choice,
                   i64,in owner.handle.payload.handle.payload Choice) effects [] {{
                n owner field.borrow Outer handle in {outer}.shared.payload[Mid]
                    field.borrow Mid handle in {inner}.shared.payload[Choice]
                n owner field.borrow Outer handle in {outer}.shared.payload[Mid]
                    field.borrow Mid handle in {inner}.shared.payload[Choice]
            }}
            fn forward(n i64, in owner Outer)
                ->(i64,in owner.handle.payload.handle.payload Choice,
                   i64,in owner.handle.payload.handle.payload Choice) effects [] {{
                n owner views
            }}
            fn main() effects [allocation trap nontermination-possible] {{
                7 record.new Marker enum.new Selected Empty 8 record.new Choice
                {inner}.shared.new[Choice] 9 record.new Mid
                {outer}.shared.new[Mid] record.new Outer let owner
                5 owner forward let second drop let first drop first drop second drop
            }}"
        ))
        .unwrap();
        let path = [
            LoanPathStep::RecordField(0),
            LoanPathStep::SharedPayload {
                family: outer_family,
            },
            LoanPathStep::RecordField(0),
            LoanPathStep::SharedPayload {
                family: inner_family,
            },
        ];
        for function in ["views", "forward"] {
            assert_eq!(
                assert_joint_borrowed_selections(
                    &proof,
                    function,
                    1,
                    &path,
                    &[outer_family, inner_family],
                ),
                BTreeSet::from([0, 1])
            );
        }
    }
}

#[test]
fn paired_borrowed_results_resolve_against_the_same_mutable_selected_poststate() {
    use khan::ast::LoanPathStep;
    for (incoming, leaves) in [
        (
            "7 record.new Marker enum.new Selected Empty 8 record.new Choice",
            1,
        ),
        ("\"new\" enum.new Selected Full 8 record.new Choice", 2),
    ] {
        let proof = lower(&format!(
            "record Marker {{ marker i64 }}
            enum Selected {{ Empty Marker, Full Text }}
            record Choice {{ selected Selected, marker i64 }}
            record Box {{ choice Choice, sibling LocalWeak[i64] }}
            fn replace(n i64, inout box Box, take incoming Choice)
                ->(i64,in box.choice Choice,i64,in box.choice Choice) effects [trap] {{
                box field.take Box choice drop incoming box field.init Box choice
                n box field.borrow Box choice in n box field.borrow Box choice in
            }}
            fn main()->Box effects [allocation trap] {{
                \"old\" enum.new Selected Full 8 record.new Choice
                local.weak.empty[i64] record.new Box let box
                9 box {incoming} replace let second drop let first drop first drop second drop box
            }}"
        ))
        .unwrap();
        assert_eq!(
            assert_joint_borrowed_selections(
                &proof,
                "replace",
                1,
                &[LoanPathStep::RecordField(0)],
                &[],
            ),
            BTreeSet::from([0, 1])
        );
        let mut cases = 0;
        for returned in results(&proof, "main") {
            let [result] = returned else {
                panic!("one retained mutable Box root")
            };
            assert_eq!(result.shape().leaf_count(), leaves);
            cases += 1;
        }
        assert_ne!(cases, 0);
    }
}

#[test]
fn unused_borrowed_result_cycles_cannot_export_signature_only_payload_authority() {
    let error = lower(
        "fn cycle(in owner LocalShared[Text])->in owner.payload Text
            effects [trap nontermination-possible] {owner cycle}
        fn main() effects [] {}",
    )
    .unwrap_err();
    assert!(error.message.contains("unresolved"), "{error}");
}

#[test]
fn borrowed_payload_base_case_closes_recursive_relay_with_original_ordinal_gaps() {
    let proof = lower(
        "fn relay(flag bool, n i64, in owner LocalShared[Text])
            ->(i64,in owner.payload Text) effects [trap nontermination-possible] {
            n flag if {owner local.shared.payload[Text]} else {
                flag n owner relay let view drop view
            }
        }
        fn main() effects [allocation trap nontermination-possible] {
            \"payload\" local.shared.new[Text] let owner
            true 7 owner relay let view drop view text.len drop view drop
        }",
    )
    .unwrap();
    let resource = &proof.resource_ir().functions()["relay"];
    let source = proof
        .program()
        .functions
        .iter()
        .find(|function| function.name == "relay")
        .unwrap();
    let mut cases = 0;
    for exit in resource.certificate().exit_summaries() {
        let [view] = exit.source_returned_borrows.as_slice() else {
            panic!("one grounded borrowed payload result")
        };
        assert_eq!(view.input_ordinal(), 2);
        assert_eq!(view.owner_input_ordinal(), 2);
        assert_eq!(
            view.path(),
            &[khan::ast::LoanPathStep::SharedPayload {
                family: SharedHandleFamily::LocalStrong,
            }]
        );
        assert!(source.blocks.iter().any(|block| {
            let kir::Terminator::Return(values) = &block.terminator else {
                return false;
            };
            values
                .get(1)
                .and_then(|value| resource.places().get(&value.id))
                == Some(&view.result())
        }));
        cases += 1;
    }
    assert_ne!(cases, 0);
}

#[test]
fn independent_original_input_payload_reborrow_remains_grounded_after_unrelated_recursion() {
    let proof = lower(
        "fn after(n i64, in owner LocalShared[Text])->in owner.payload Text
            effects [trap nontermination-possible] {
            n owner after drop owner local.shared.payload[Text]
        }
        fn main() effects [] {}",
    )
    .unwrap();
    let mut cases = 0;
    for exit in proof.resource_ir().functions()["after"]
        .certificate()
        .exit_summaries()
    {
        let [view] = exit.source_returned_borrows.as_slice() else {
            panic!("one payload reborrow grounded in the unchanged original input")
        };
        assert_eq!(view.input_ordinal(), 1);
        assert_eq!(view.owner_input_ordinal(), 1);
        assert_eq!(view.payload_chain().count(), 1);
        cases += 1;
    }
    assert_ne!(cases, 0);
}

#[test]
fn unknown_mutable_poststates_cannot_ground_zero_leaf_alternatives_from_signatures() {
    for target in ["Choice", "Box"] {
        let error = lower(&format!(
            "record Marker {{ marker i64 }}
            enum Choice {{ Empty Marker, Full LocalWeak[i64] }}
            record Box {{ choice Choice }}
            fn cycle(inout value {target}) effects [trap nontermination-possible] {{
                value cycle
            }}
            fn main() effects [] {{}}"
        ))
        .unwrap_err();
        assert_eq!(error.code, "E0300", "{target}: {error}");
    }
}

#[test]
fn base_grounded_mutable_recursion_preserves_zero_leaf_roots_and_original_input_ordinals() {
    for (target, constructor) in [
        ("Choice", "7 record.new Marker enum.new Choice Empty"),
        (
            "Box",
            "7 record.new Marker enum.new Choice Empty record.new Box",
        ),
    ] {
        let proof = lower(&format!(
            "record Marker {{ marker i64 }}
            enum Choice {{ Empty Marker, Full LocalWeak[i64] }}
            record Box {{ choice Choice }}
            fn recur(flag bool, inout value {target}) effects [trap nontermination-possible] {{
                flag if {{}} else {{flag value recur}}
            }}
            fn main()->{target} effects [allocation trap nontermination-possible] {{
                {constructor} let value true value recur value
            }}"
        ))
        .unwrap();
        let input = &proof.resource_ir().functions()["recur"]
            .certificate()
            .source_inputs()[0];
        assert_eq!(input.ordinal(), 1);
        assert_eq!(input.kind(), khan::ownership::InputKind::Exclusive);
        assert_eq!(input.shape().alternative_count(), 2);
        let mut cases = 0;
        for returned in results(&proof, "main") {
            let [result] = returned else {
                panic!("one retained zero-leaf mutable root")
            };
            assert_eq!(result.shape().leaf_count(), 0);
            assert_eq!(result.result_ordinal(), 0);
            cases += 1;
        }
        assert_ne!(cases, 0);
    }
}

#[test]
fn unused_mutable_cycle_with_only_zero_leaf_normal_entries_remains_unresolved() {
    let error = lower(
        "record Marker { marker i64 }
        enum Choice { Empty Marker, Full LocalWeak[i64] }
        record Box { choice Choice }
        fn cycle(inout value Box) effects [trap nontermination-possible] {
            value field.take Box choice
            enum.match Choice {
                Empty {enum.new Choice Empty value field.init Box choice}
                Full {drop trap}
            }
            value cycle
        }
        fn main() effects [] {}",
    )
    .unwrap_err();
    assert_eq!(error.code, "E0300", "{error}");
}

#[test]
fn nested_payload_variant_children_keep_the_actual_lexical_parent_scope() {
    for (outer, inner, strong) in [
        ("atomic", "local", "LocalShared"),
        ("local", "atomic", "AtomicShared"),
    ] {
        for constructor in [
            "\"selected\" enum.new Choice Textual",
            "73 enum.new Choice Number",
        ] {
            for prefix in ["", "trap"] {
                lower(&format!(
                    "enum Choice {{ Textual Text, Number i64 }}
                    record Holder {{ value {strong}[Choice] }}
                    fn main() effects [allocation trap nontermination-possible] {{
                        {prefix}
                        {constructor} {inner}.shared.new[Choice] record.new Holder
                        {outer}.shared.new[Holder] let parent
                        parent {outer}.shared.payload[Holder] let view
                        view field.with Holder value in {{
                            {inner}.shared.retain[Choice] let child
                            child {inner}.shared.payload[Choice]
                            enum.match Choice {{ Textual {{text.len}} Number {{}} }}
                            child {inner}.shared.drop[Choice]
                        }} drop view drop parent {outer}.shared.drop[Holder]
                    }}"
                ))
                .unwrap();
            }
        }
    }
}

#[test]
fn consuming_octet_helpers_preserve_symbolic_input_origins_in_live_and_omitted_source() {
    let helpers = "fn encode(pad i64, take value Text)->Bytes effects [trap] {
            pad drop value text.encode
        }
        fn decode(take value Bytes)->Text effects [trap] {
            value bytes.decode
        }";
    // An unused helper still has a universally checked symbolic input.
    lower(&format!("{helpers} fn main() effects [] {{}}")).unwrap();
    for prefix in ["", "trap"] {
        let proof = lower(&format!(
            "{helpers}
            fn main() effects [allocation trap] {{
                {prefix}
                7 \"selected\" encode decode text.len drop
                \"omitted conversion\" text.encode bytes.decode text.len drop
            }}"
        ))
        .unwrap();
        for (function, ordinal) in [("encode", 1), ("decode", 0)] {
            let mut exits = 0;
            for returned in results(&proof, function) {
                let [result] = returned else {
                    panic!("one converted owner")
                };
                assert_eq!(result.input_dependencies(), &[ordinal]);
                assert_eq!(result.result_ordinal(), 0);
                assert!(result.shape().is_octets());
                exits += 1;
            }
            assert_ne!(exits, 0);
        }
    }
}

#[test]
fn consuming_octet_conversions_do_not_grant_borrowed_or_foreign_type_permissions() {
    for helper in [
        "fn bad(in value Text)->Bytes effects [trap] {value text.encode}",
        "fn bad(inout value Bytes)->Text effects [trap] {value bytes.decode}",
        "fn bad(take value LocalWeak[i64])->Bytes effects [trap] {value text.encode}",
        "fn bad(take value Text)->Text effects [trap] {value bytes.decode}",
    ] {
        assert!(lower(&format!("{helper} fn main() effects [] {{}}")).is_err());
    }
}

#[test]
fn public_raw_verifier_rejects_source_octet_conversion_before_reachability() {
    let proof = lower(
        "fn encode(take value Text)->Bytes effects [trap] {value text.encode}
        fn main() effects [] {}",
    )
    .unwrap();
    let descriptor = proof.resource_ir().functions()["encode"]
        .certificate()
        .program()
        .blocks
        .iter()
        .flat_map(|block| &block.operations)
        .find(|op| matches!(op, Op::SourceOctetConvert { .. }))
        .expect("source-authenticated conversion")
        .clone();
    let raw = OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            khan::ownership::BasicBlock {
                id: BlockId(0),
                operations: vec![],
                terminator: Terminator::Return,
            },
            khan::ownership::BasicBlock {
                id: BlockId(1),
                operations: vec![descriptor],
                terminator: Terminator::Return,
            },
        ],
    };
    let error = khan::ownership::verify(&raw, &Default::default()).unwrap_err();
    assert_eq!(error.code, "O107");
}
