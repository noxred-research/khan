use khan::ast::{CapabilitySet, TypeConstraint};
use khan::shared_source_types::{SourceTypeLimits, SourceTypes, compile};
use khan::type_context::{TypeContext, TypeDefinition};

const ATOMIC: &str = "pub record Node generic [T] where [T Transfer T Share] { pub value T, back AtomicWeak[Node[T]] }";
const LOCAL: &str = "record Node generic [T] where [] { value T, back LocalWeak[Node[T]] }";
fn compiled(source: &str, roots: &[&str]) -> SourceTypes {
    compile(source, roots, &SourceTypeLimits::default()).unwrap()
}
fn hash(witness: &SourceTypes, root: usize) -> [u8; 32] {
    witness
        .context()
        .canonical_hash(&witness.roots()[root])
        .unwrap()
}

#[test]
fn actual_source_nominal_specializations_preserve_origin_and_recursive_identity() {
    let witness = compiled(ATOMIC, &["Node[i64]", "Node[Text]"]);
    assert_eq!(witness.declarations().len(), 1);
    let origin = &witness.declarations()[0];
    assert_eq!(origin.name, "Node");
    assert_eq!(
        &witness.source()[origin.span.start..origin.span.end],
        ATOMIC
    );
    assert!(origin.public);
    assert!(origin.fields[0].public);
    assert!(!origin.fields[1].public);
    assert!(origin.binders[0].bounds.contains(TypeConstraint::Transfer));
    assert!(origin.binders[0].bounds.contains(TypeConstraint::Share));
    assert!(!origin.binders[0].bounds.contains(TypeConstraint::Copy));
    for root in witness.roots() {
        let caps = witness.context().capabilities(root).unwrap();
        assert!(!caps.copy);
        assert!(caps.transfer && caps.share);
        let TypeDefinition::Record { identity, fields } =
            witness.context().type_definition(root).unwrap()
        else {
            panic!("not record")
        };
        assert_eq!(identity.source_digest, witness.source_digest());
        assert_eq!(identity.declaration, "Node");
        assert_eq!(identity.arguments, vec![fields[0].ty]);
        let weak = witness.context().type_id(fields[1].ty).unwrap();
        let TypeDefinition::AtomicWeak { payload } =
            witness.context().type_definition(&weak).unwrap()
        else {
            panic!("not weak")
        };
        assert_eq!(&witness.context().type_id(*payload).unwrap(), root);
        assert_eq!(
            witness.declaration_origins(root).unwrap(),
            witness.declarations()
        );
    }
    assert_ne!(hash(&witness, 0), hash(&witness, 1));
}

#[test]
fn root_order_and_sufficient_limits_do_not_change_canonical_answers() {
    let first = compiled(
        ATOMIC,
        &["Node[Text]", "Node[i64]", "AtomicUpgrade[Node[Text]]"],
    );
    let mut limits = SourceTypeLimits::default();
    limits.source.max_steps /= 2;
    limits.types.max_metadata_bytes /= 2;
    let reordered = compile(
        ATOMIC,
        &["AtomicUpgrade[Node[Text]]", "Node[i64]", "Node[Text]"],
        &limits,
    )
    .unwrap();
    assert_eq!(hash(&first, 0), hash(&reordered, 2));
    assert_eq!(hash(&first, 1), hash(&reordered, 1));
    assert_eq!(hash(&first, 2), hash(&reordered, 0));
    assert_eq!(first.context().len(), reordered.context().len());
}

#[test]
fn mutually_recursive_binders_resolve_by_ordinal_not_spelling() {
    let source = "record A generic [T] where [] { value T, back AtomicWeak[B[T]] } record B generic [Renamed] where [] { value Renamed, back AtomicWeak[A[Renamed]] }";
    let witness = compiled(source, &["A[Text]", "B[i64]"]);
    for root in witness.roots() {
        let caps = witness.context().capabilities(root).unwrap();
        assert!(caps.transfer && caps.share && !caps.copy);
    }
    assert_eq!(witness.declarations()[1].binders[0].name, "Renamed");
}

#[test]
fn all_declaration_sccs_and_by_value_cycles_reject_even_without_roots() {
    for source in [
        "record Bad { back Bad }",
        "record A { b B } record B { a A }",
        "record Box generic [X] where [] { x X } record Bad generic [T] where [] { next AtomicWeak[Bad[Box[T]]] }",
        "record Bad generic [T] where [] { next AtomicWeak[Bad[i64]] }",
        "record Bad generic [T U] where [] { next LocalWeak[Bad[U T]] }",
        "record A generic [T] where [] { next LocalWeak[B[T T]] } record B generic [X Y] where [] { next LocalWeak[A[X]] }",
        "record A generic [T] where [] { next AtomicWeak[B[T]] } record B generic [U] where [] { next AtomicWeak[A[Text]] }",
    ] {
        assert!(
            compile(source, &[], &SourceTypeLimits::default()).is_err(),
            "{source}"
        );
    }
}

#[test]
fn nested_nonrecursive_applications_intern_full_exact_arguments() {
    let source = "record Box generic [T] where [] { value T } record Pair generic [T U] where [] { first T, second U }";
    let witness = compiled(
        source,
        &[
            "Pair[Box[i64] Box[Text]]",
            "Pair[Box[Text] Box[i64]]",
            "Box[Box[Text]]",
        ],
    );
    assert_ne!(hash(&witness, 0), hash(&witness, 1));
    assert_ne!(hash(&witness, 1), hash(&witness, 2));
    let duplicate = compiled(source, &["Box[Text]", "Box[Text]"]);
    assert_eq!(duplicate.roots()[0], duplicate.roots()[1]);
}

#[test]
fn bounds_normalize_facts_without_copy_transfer_or_share_laundering() {
    let integer = CapabilitySet::single(TypeConstraint::Integer);
    assert!(integer.contains(TypeConstraint::Numeric));
    assert!(integer.contains(TypeConstraint::Copy));
    assert!(!integer.contains(TypeConstraint::Transfer));
    assert!(!integer.contains(TypeConstraint::Share));
    let source = "record Need generic [T] where [T Transfer T Share] { value T } record Use generic [U] where [U Share U Transfer U Copy] { child Need[U] }";
    let witness = compiled(source, &["Use[i64]"]);
    assert!(
        witness.declarations()[1].binders[0]
            .bounds
            .implies(witness.declarations()[0].binders[0].bounds)
    );
    for bounds in ["U Copy", "U Transfer", "U Share", ""] {
        let source = format!(
            "record Need generic [T] where [T Transfer T Share] {{ value T }} record Unused generic [U] where [{bounds}] {{ child Need[U] }}"
        );
        assert!(
            compile(&source, &["i64"], &SourceTypeLimits::default()).is_err(),
            "{bounds}"
        );
    }
    let witness = compiled(
        "record N generic [T] where [T Copy T Integer T Numeric] { value T }",
        &["N[i64]"],
    );
    assert_eq!(witness.declarations()[0].binders[0].bounds, integer);
    assert!(
        compile(
            "record N generic [T] where [T Copy] { value T }",
            &["N[Text]"],
            &SourceTypeLimits::default()
        )
        .is_err()
    );
    let witness = compiled(LOCAL, &["Node[Text]"]);
    let caps = witness.context().capabilities(&witness.roots()[0]).unwrap();
    assert!(!caps.copy && !caps.transfer && !caps.share);
    let source =
        format!("{LOCAL} record Need generic [T] where [T Transfer T Share] {{ value T }}");
    assert!(compile(&source, &["Need[Node[i64]]"], &SourceTypeLimits::default()).is_err());
}

#[test]
fn structural_capability_proofs_substitute_nested_generic_applications() {
    let good = "record Box generic [T] where [] { value T } record Need generic [T] where [T Transfer T Share] { value T } record Use generic [U] where [U Transfer U Share] { value Need[Box[U]] }";
    assert!(compile(good, &["Use[Text]"], &SourceTypeLimits::default()).is_ok());
    let bad = "record Box generic [T] where [] { value T } record Need generic [T] where [T Copy] { value T } record Unused generic [U] where [] { value Need[Box[U]] }";
    assert!(compile(bad, &["i64"], &SourceTypeLimits::default()).is_err());
}

#[test]
fn written_implied_pairs_are_legal_in_either_order_but_duplicate_pairs_reject() {
    let source = "record A generic [T] where [T Numeric T Copy] { value T } record B generic [U] where [U Copy U Numeric] { value U } record C generic [V] where [V Numeric] { value V }";
    let witness = compiled(source, &["A[f64]", "B[f64]", "C[f64]"]);
    let bounds = witness.declarations()[0].binders[0].bounds;
    for (ordinal, declaration) in witness.declarations().iter().enumerate() {
        assert_eq!(declaration.binders[0].bounds, bounds);
        let caps = witness
            .context()
            .capabilities(&witness.roots()[ordinal])
            .unwrap();
        assert!(caps.copy && caps.transfer && caps.share);
        assert!(!caps.numeric && !caps.integer);
        let TypeDefinition::Record { fields, .. } = witness
            .context()
            .type_definition(&witness.roots()[ordinal])
            .unwrap()
        else {
            panic!("not record")
        };
        assert_eq!(
            witness.context().ground_type(fields[0].ty).unwrap(),
            khan::ast::Type::F64
        );
    }
    assert!(
        compile(
            "record Bad generic [T] where [T Numeric T Copy T Numeric] {}",
            &[],
            &SourceTypeLimits::default()
        )
        .is_err()
    );
    assert!(
        khan::compile_with_profile(
            "word f generic [T] where [T Numeric T Copy] [T -- T] effects [] {}",
            &khan::Limits::default(),
            khan::check::LanguageProfile::AnnotatedGenericsExperiment0,
        )
        .is_err()
    );
}

#[test]
fn all_intrinsic_families_keep_exact_payload_and_affine_domain_facts() {
    let roots = [
        "LocalShared[i64]",
        "LocalWeak[i64]",
        "AtomicShared[i64]",
        "AtomicWeak[i64]",
        "LocalUpgrade[i64]",
        "AtomicUpgrade[i64]",
        "LocalUnwrap[i64]",
        "AtomicUnwrap[i64]",
    ];
    let witness = compiled("", &roots);
    for (ordinal, root) in witness.roots().iter().enumerate() {
        let caps = witness.context().capabilities(root).unwrap();
        assert!(!caps.copy && !caps.numeric && !caps.integer);
        assert_eq!(caps.transfer, matches!(ordinal, 2 | 3 | 5 | 7));
        assert_eq!(caps.share, caps.transfer);
    }
    let mut hashes: Vec<_> = witness
        .roots()
        .iter()
        .map(|root| witness.context().canonical_hash(root).unwrap())
        .collect();
    hashes.sort_unstable();
    hashes.dedup();
    assert_eq!(hashes.len(), roots.len());
}

#[test]
fn outcome_only_roots_derive_exact_arms_without_authorizing_companion_roots() {
    use khan::type_context::SharedHandleFamily;
    for (family, payload, atomic, unwrap) in [
        ("LocalUpgrade", "Text", false, false),
        ("AtomicUpgrade", "Bytes", true, false),
        ("LocalUnwrap", "Text", false, true),
        ("AtomicUnwrap", "Bytes", true, true),
    ] {
        let root = format!("{family}[{payload}]");
        let witness = compiled("", &[&root]);
        let context = witness.context();
        let ty = context.ground_type_of(&witness.roots()[0]).unwrap();
        let shape = context.affine_union_shape(ty, Default::default()).unwrap();
        let strong_tag = usize::from(unwrap);
        let strong_type = context.affine_variant_payload_type(ty, strong_tag).unwrap();
        let strong_id = context.type_id_of(strong_type).unwrap();
        assert!(witness.declaration_origins(&strong_id).is_err());
        let strong = shape.case(strong_tag).unwrap().field(0).unwrap();
        let (actual_family, actual_payload) = strong.shared_handle().unwrap();
        assert_eq!(
            actual_family,
            if atomic {
                SharedHandleFamily::AtomicStrong
            } else {
                SharedHandleFamily::LocalStrong
            }
        );
        assert!(matches!(
            (payload, context.type_definition(&actual_payload).unwrap()),
            ("Text", TypeDefinition::OwnedText) | ("Bytes", TypeDefinition::OwnedBytes)
        ));
        if unwrap {
            let extracted = shape.case(0).unwrap().field(0).unwrap();
            assert_eq!(
                context.type_id_of(extracted.ground_type()).unwrap(),
                actual_payload
            );
        } else {
            assert!(shape.case(1).unwrap().field(0).is_none());
            assert_eq!(shape.case(1).unwrap().leaf_count(), 0);
            assert!(context.affine_variant_payload_type(ty, 1).is_err());
        }
        assert!(
            context
                .union_ownership_shape(ty, Default::default())
                .is_err()
        );
        assert!(
            context
                .active_variant_shape(ty, 0, Default::default())
                .is_err()
        );
        assert!(context.variant_payload_type(ty, strong_tag).is_err());
    }
}

#[test]
fn implicit_strong_companions_share_existing_descriptor_and_edge_budgets() {
    for (upgrade, unwrap, strong) in [
        ("LocalUpgrade[i64]", "LocalUnwrap[i64]", "LocalShared[i64]"),
        (
            "AtomicUpgrade[i64]",
            "AtomicUnwrap[i64]",
            "AtomicShared[i64]",
        ),
    ] {
        let roots = [upgrade, unwrap, strong, upgrade];
        let mut limits = SourceTypeLimits::default();
        limits.types.max_types = 10;
        assert!(compile("", &roots, &limits).is_err());
        limits.types.max_types = 11;
        limits.types.max_edges = 2;
        assert!(compile("", &roots, &limits).is_err());
        limits.types.max_edges = 3;
        let first = compile("", &roots, &limits).unwrap();
        let second = compile("", &[strong, unwrap, upgrade], &limits).unwrap();
        for (left, right) in [(0, 2), (1, 1), (2, 0), (3, 2)] {
            assert_eq!(hash(&first, left), hash(&second, right));
        }
        let context = first.context();
        let upgrade = context.ground_type_of(&first.roots()[0]).unwrap();
        let unwrap = context.ground_type_of(&first.roots()[1]).unwrap();
        let strong = context.ground_type_of(&first.roots()[2]).unwrap();
        assert_eq!(
            context.affine_variant_payload_type(upgrade, 0).unwrap(),
            strong
        );
        assert_eq!(
            context.affine_variant_payload_type(unwrap, 1).unwrap(),
            strong
        );
    }
}

#[test]
fn finite_ground_instance_and_nesting_caps_reject_without_constructor_only_shortcuts() {
    let source = "record Phantom generic [T U V] where [] {}";
    let mut requested = Vec::new();
    'outer: for first in ["i64", "i32", "bool", "f32", "f64", "Text"] {
        for second in ["i64", "i32", "bool", "f32", "f64", "Text"] {
            for third in ["i64", "i32", "bool", "f32", "f64", "Text"] {
                requested.push(format!("Phantom[{first} {second} {third}]"));
                if requested.len() == 129 {
                    break 'outer;
                }
            }
        }
    }
    let requested: Vec<_> = requested.iter().map(String::as_str).collect();
    assert!(compile(source, &requested, &SourceTypeLimits::default()).is_err());
    assert!(compile(source, &requested[..1], &SourceTypeLimits::default()).is_ok());
    let root = format!("{}Text{}", "Box[".repeat(33), "]".repeat(33));
    assert!(
        compile(
            "record Box generic [T] where [] { value T }",
            &[&root],
            &SourceTypeLimits::default()
        )
        .is_err()
    );
}

#[test]
fn old_profile_family_like_nominals_remain_nominal_without_intrinsic_authority() {
    let source = "record AtomicWeak generic [T] where [T Copy] { value T } fn main() effects [] { 1 record.new AtomicWeak[i64] drop }";
    let checked = khan::compile_with_profile(
        source,
        &khan::Limits::default(),
        khan::check::LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    assert!(!checked.type_context().has_shared_descriptors());
    assert!(checked.type_context().raw_table().types.iter().any(|definition| matches!(
        definition, TypeDefinition::Record { identity, .. } if identity.declaration == "AtomicWeak"
    )));
    assert!(compile(source, &["AtomicWeak[i64]"], &SourceTypeLimits::default()).is_err());
}

#[test]
fn standalone_grammar_rejects_unknown_shadowed_arity_and_executable_input() {
    for source in [
        "record LocalShared {}",
        "record AtomicWeak {}",
        "record AtomicUpgrade {}",
        "record Text {}",
        "record A generic [AtomicWeak] where [] {}",
        "record A generic [T] where [T Share T Share] {}",
        "record A generic [T] where [U Share] {}",
        "record A generic [T] where [T NonCopy] {}",
        "record A { x AtomicWeak[] }",
        "record A { x LocalUnwrap[i64 Text] }",
        "record A { x AtomicWeak<i64> }",
        "record A { x AtomicWeak }",
        "record A { x Missing }",
        "record A { x B } record B generic [T] where [] {}",
        "record A generic [T] where [] {} record B generic [A] where [] {}",
        "fn main() {}",
        "word f generic [T] where [] [T -- T] effects [] {}",
        "import other",
        "record A {} fn main() {}",
        "1 2 +",
    ] {
        assert!(
            compile(source, &["i64"], &SourceTypeLimits::default()).is_err(),
            "{source}"
        );
    }
    for root in [
        "Missing",
        "T",
        "Node",
        "Node[i64 Text]",
        "Node[]",
        "Node<i64>",
        "i64 i32",
    ] {
        assert!(
            compile(ATOMIC, &[root], &SourceTypeLimits::default()).is_err(),
            "{root}"
        );
    }
}

#[test]
fn immutable_source_origin_cannot_be_replaced_by_raw_or_foreign_identity() {
    let mut input = ATOMIC.to_owned();
    let first = compiled(&input, &["Node[i64]"]);
    let expected = hash(&first, 0);
    input.clear();
    assert_eq!(first.source(), ATOMIC);
    let second = compiled(ATOMIC, &["Node[i64]"]);
    assert!(first.declaration_origins(&second.roots()[0]).is_err());
    let raw = first.context().raw_table();
    let forged = TypeContext::validate(&raw, &Default::default()).unwrap();
    let foreign = forged
        .type_id(
            raw.types
                .iter()
                .position(|definition| matches!(definition, TypeDefinition::Record { .. }))
                .unwrap(),
        )
        .unwrap();
    assert!(first.declaration_origins(&foreign).is_err());
    let mut copied = first.declarations()[0].clone();
    copied.source_digest = [0; 32];
    copied.fields[0].public = false;
    assert_ne!(copied, first.declarations()[0]);
    assert_eq!(hash(&first, 0), expected);
    let changed = compiled(&ATOMIC.replace("value T", "value i64"), &["Node[Text]"]);
    assert_ne!(
        hash(&changed, 0),
        hash(&compiled(ATOMIC, &["Node[Text]"]), 0)
    );
}

#[test]
fn source_and_root_limits_are_cumulative_and_fail_without_partial_witness() {
    let default = SourceTypeLimits::default();
    let cases = [
        SourceTypeLimits {
            source: khan::Limits {
                max_source_bytes: ATOMIC.len() + 8,
                ..Default::default()
            },
            ..default.clone()
        },
        SourceTypeLimits {
            source: khan::Limits {
                max_tokens: 5,
                ..Default::default()
            },
            ..default.clone()
        },
        SourceTypeLimits {
            source: khan::Limits {
                max_functions: 0,
                ..Default::default()
            },
            ..default.clone()
        },
        SourceTypeLimits {
            source: khan::Limits {
                max_stack_items: 1,
                ..Default::default()
            },
            ..default.clone()
        },
        SourceTypeLimits {
            source: khan::Limits {
                max_steps: 10,
                ..Default::default()
            },
            ..default.clone()
        },
        SourceTypeLimits {
            source: khan::Limits {
                max_depth: 1,
                ..Default::default()
            },
            ..default.clone()
        },
        SourceTypeLimits {
            types: khan::type_context::TypeContextLimits {
                max_types: 8,
                ..Default::default()
            },
            ..default.clone()
        },
        SourceTypeLimits {
            types: khan::type_context::TypeContextLimits {
                max_edges: 1,
                ..Default::default()
            },
            ..default.clone()
        },
        SourceTypeLimits {
            types: khan::type_context::TypeContextLimits {
                max_metadata_bytes: 1024,
                ..Default::default()
            },
            ..default.clone()
        },
        SourceTypeLimits {
            types: khan::type_context::TypeContextLimits {
                max_work: 1,
                ..Default::default()
            },
            ..default.clone()
        },
    ];
    for limits in cases {
        assert!(compile(ATOMIC, &["Node[i64]", "Node[Text]"], &limits).is_err());
    }
    let token_limits = SourceTypeLimits {
        source: khan::Limits {
            max_tokens: 2,
            ..Default::default()
        },
        ..default.clone()
    };
    assert!(compile("", &["i64", "i32", "bool"], &token_limits).is_err());
    let mut limits = default.clone();
    limits.source.max_steps = 40;
    assert!(compile("", &["i64", "i64"], &limits).is_err());
    assert_eq!(
        hash(&compiled(ATOMIC, &["Node[i64]"]), 0),
        hash(&compiled(ATOMIC, &["Node[i64]"]), 0)
    );
}

#[test]
fn executable_profiles_reject_new_syntax_and_forged_normalized_word_bounds() {
    use khan::check::LanguageProfile;
    for profile in [
        LanguageProfile::Legacy,
        LanguageProfile::AnnotatedGenericsExperiment0,
        LanguageProfile::DataTypesExperiment0,
        LanguageProfile::TextVariantsExperiment0,
    ] {
        assert!(khan::compile_with_profile(ATOMIC, &khan::Limits::default(), profile).is_err());
        assert!(
            khan::compile_with_profile(
                "word f generic [T] where [] [T -- T] effects [] {}",
                &khan::Limits::default(),
                profile
            )
            .is_err()
        );
        assert!(
            khan::compile_with_profile(
                "word f generic [T] where [T Transfer T Share] [T -- T] effects [] {}",
                &khan::Limits::default(),
                profile
            )
            .is_err()
        );
    }
    let source = "word f generic [T] where [T Copy] [T -- T] effects [] {}";
    let limits = khan::Limits::default();
    let tokens = khan::lexer::lex(source, &limits).unwrap();
    for bounds in [
        CapabilitySet::EMPTY,
        CapabilitySet::single(TypeConstraint::Share),
        CapabilitySet::single(TypeConstraint::Transfer)
            .union(CapabilitySet::single(TypeConstraint::Copy)),
    ] {
        let mut ast = khan::parser::parse_source(
            &tokens,
            &limits,
            LanguageProfile::AnnotatedGenericsExperiment0,
        )
        .unwrap();
        let khan::ast::Declaration::GenericWord(word) = &mut ast.declarations[0] else {
            panic!("not word")
        };
        word.binders[0].bounds = bounds;
        assert!(khan::check::check_generic_templates(&ast, &limits).is_err());
    }
}

#[test]
fn forged_catalogue_intrinsics_and_noncopy_constructor_bounds_never_gain_old_authority() {
    let limits = khan::Limits::default();
    let source = "record Box generic [T] where [T Copy] { value T } fn main() effects [] { 1 record.new Box[i64] drop }";
    let tokens = khan::lexer::lex(source, &limits).unwrap();
    let ast = khan::parser::parse_source(
        &tokens,
        &limits,
        khan::check::LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    let mut forged = ast.clone();
    forged
        .constructors
        .applications
        .push(khan::constructors::Application {
            target: khan::constructors::ApplicationTarget::Intrinsic(
                khan::constructors::Intrinsic::AtomicWeak,
            ),
            arguments: vec![khan::ast::TypeExpr::Ground(khan::ast::Type::I64)],
            span: khan::Span::default(),
        });
    assert!(
        forged
            .constructors
            .validate(&forged.types, &limits)
            .is_err()
    );
    assert!(khan::check::check_generic_templates(&forged, &limits).is_err());
    let mut forged = ast;
    forged.constructors.declarations[0].binders[0].bounds = CapabilitySet::EMPTY;
    assert!(
        forged
            .constructors
            .validate(&forged.types, &limits)
            .is_err()
    );
    assert!(khan::check::check_generic_templates(&forged, &limits).is_err());
}

#[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
mod native {
    use super::*;
    use khan::ast::Type;
    use khan::shared_payload::*;
    use khan::shared_payload_adapter::{AdapterError, AdapterLimits};
    use khan::type_context::TypeContextError;
    fn schema(witness: &SourceTypes, root: usize) -> PayloadType {
        witness
            .carrier(&witness.roots()[root], AdapterLimits::default())
            .unwrap()
    }
    fn child(ty: &PayloadType, tag: Option<usize>, index: usize) -> PayloadType {
        ty.field_types(tag).unwrap().get(index).unwrap().to_owned()
    }

    #[test]
    fn source_atomic_node_publishes_on_rust_thread_extracts_and_observes_weak_death() {
        let witness = compiled(ATOMIC, &["Node[i64]", "Node[Text]"]);
        for root in 0..2 {
            let ty = schema(&witness, root);
            assert_eq!(child(&ty, None, 1).shared_payload_type(), Some(ty.as_ref()));
            let weak_type = child(&ty, None, 1);
            let edge = TransferPayload::edge(
                weak_type,
                TransferEdge::Weak(AtomicWeak::empty(ty.clone()).unwrap()),
                Limits::default(),
            )
            .unwrap();
            let payload = if root == 0 {
                TransferPayload::scalar(ScalarValue::I64(73), Limits::default()).unwrap()
            } else {
                TransferPayload::text("source λ".into(), Limits::default()).unwrap()
            };
            let value =
                TransferPayload::record(ty, vec![payload, edge], Limits::default()).unwrap();
            let owner = AtomicStrong::new(value, Limits::default()).unwrap();
            let weak = owner.downgrade();
            let returned = std::thread::spawn(move || {
                let value = owner.payload().view().field(0).unwrap();
                if root == 0 {
                    assert_eq!(value.scalar(), Some(ScalarValue::I64(73)));
                } else {
                    assert_eq!(value.text(), Some("source λ"));
                }
                owner
            })
            .join()
            .unwrap();
            let extracted = returned.try_unwrap(Limits::default()).unwrap();
            assert!(weak.upgrade().is_none());
            let mut fields = extracted.into_fields(Limits::default()).unwrap();
            let Leaf::Edge(TransferEdge::Weak(empty)) =
                fields.pop().unwrap().into_leaf(Limits::default()).unwrap()
            else {
                panic!("not weak")
            };
            assert!(empty.upgrade().is_none());
            let field = fields.pop().unwrap();
            if root == 0 {
                assert_eq!(field.view().scalar(), Some(ScalarValue::I64(73)));
            } else {
                assert_eq!(field.view().text(), Some("source λ"));
            }
        }
    }

    #[test]
    fn source_local_recursive_node_keeps_real_confined_storage() {
        let witness = compiled(LOCAL, &["Node[i64]"]);
        let ty = schema(&witness, 0);
        assert!(!ty.is_transferable());
        let weak = LocalWeak::empty(ty.clone()).unwrap();
        let edge = LocalPayload::edge(
            child(&ty, None, 1),
            ConfinedEdge::LocalWeak(weak),
            Limits::default(),
        )
        .unwrap();
        let value = LocalPayload::record(
            ty,
            vec![
                LocalPayload::scalar(ScalarValue::I64(31), Limits::default()).unwrap(),
                edge,
            ],
            Limits::default(),
        )
        .unwrap();
        let owner = LocalStrong::new(value, Limits::default()).unwrap();
        let weak = owner.downgrade();
        let extracted = owner.try_unwrap(Limits::default()).unwrap();
        assert!(weak.upgrade().is_none());
        assert_eq!(
            extracted.view().field(0).unwrap().scalar(),
            Some(ScalarValue::I64(31))
        );
    }

    #[test]
    fn source_active_variants_and_intrinsic_outcomes_use_real_carrier_arms() {
        let source = "enum Item generic [T] where [] { Value T, Other i64 } record Outcomes { upgrade AtomicUpgrade[Text], unwrap AtomicUnwrap[Text], weak AtomicWeak[Text], strong AtomicShared[Text] }";
        let witness = compiled(source, &["Item[Text]", "Outcomes"]);
        let item = schema(&witness, 0);
        let value = TransferPayload::variant(
            item,
            0,
            vec![TransferPayload::text("active".into(), Limits::default()).unwrap()],
            Limits::default(),
        )
        .unwrap();
        assert_eq!(value.view().variant_tag(), Some(0));
        assert_eq!(value.view().field(0).unwrap().text(), Some("active"));
        let outcomes = schema(&witness, 1);
        let upgrade = child(&outcomes, None, 0);
        let unwrap = child(&outcomes, None, 1);
        assert_eq!(child(&upgrade, Some(0), 0), child(&unwrap, Some(1), 0));
        assert_eq!(child(&upgrade, Some(0), 0), child(&outcomes, None, 3));
        let absent = TransferPayload::variant(upgrade, 1, vec![], Limits::default()).unwrap();
        assert_eq!(absent.view().variant_tag(), Some(1));
        let extracted = TransferPayload::variant(
            unwrap,
            0,
            vec![TransferPayload::text("extracted".into(), Limits::default()).unwrap()],
            Limits::default(),
        )
        .unwrap();
        assert_eq!(extracted.view().field(0).unwrap().text(), Some("extracted"));
    }

    #[test]
    fn carrier_authentication_inline_identity_and_limits_remain_exact() {
        let first = compiled(ATOMIC, &["Node[i64]", "i64"]);
        let second = compiled(ATOMIC, &["Node[i64]"]);
        assert_eq!(
            first
                .carrier(&second.roots()[0], AdapterLimits::default())
                .unwrap_err(),
            AdapterError::Context(TypeContextError::ForeignTypeId)
        );
        let ty = schema(&first, 0);
        assert_eq!(child(&ty, None, 0), PayloadType::scalar(ScalarKind::I64));
        assert_eq!(schema(&first, 1), PayloadType::scalar(ScalarKind::I64));
        assert_ne!(ty, schema(&first, 0));
        let not_requested = first.context().primitive(Type::I32).unwrap();
        assert!(
            first
                .carrier(&not_requested, AdapterLimits::default())
                .is_err()
        );
        assert!(
            first
                .carrier(
                    &first.roots()[0],
                    AdapterLimits {
                        max_nodes: 1,
                        ..Default::default()
                    }
                )
                .is_err()
        );
    }

    #[test]
    fn source_buffer_records_variants_and_atomic_edges_preserve_owned_storage() {
        let source = "record P { values Buffer<i64> } enum Item { Values P, Other i64 } record Envelope { owner AtomicShared[Item], weak AtomicWeak[Item] }";
        let witness = compiled(source, &["P", "Item", "Envelope"]);
        let types = witness
            .carriers(witness.roots(), AdapterLimits::default())
            .unwrap();
        assert_eq!(child(&types[0], None, 0), PayloadType::buffer_i64());
        assert_eq!(child(&types[1], Some(0), 0), types[0]);
        let strong_type = child(&types[2], None, 0);
        let weak_type = child(&types[2], None, 1);
        assert_eq!(strong_type.shared_payload_type(), Some(types[1].as_ref()));
        assert_eq!(weak_type.shared_payload_type(), Some(types[1].as_ref()));
        let mut values = Vec::with_capacity(23);
        values.extend_from_slice(&[-83, 89, i64::MAX]);
        let pointer = values.as_ptr();
        let capacity = values.capacity();
        let buffer = TransferPayload::buffer_i64(values, Limits::default()).unwrap();
        let record =
            TransferPayload::record(types[0].clone(), vec![buffer], Limits::default()).unwrap();
        let item =
            TransferPayload::variant(types[1].clone(), 0, vec![record], Limits::default()).unwrap();
        let owner = AtomicStrong::new(item, Limits::default()).unwrap();
        let observer = owner.downgrade();
        let strong =
            TransferPayload::edge(strong_type, TransferEdge::Strong(owner), Limits::default())
                .unwrap();
        let weak = TransferPayload::edge(
            weak_type,
            TransferEdge::Weak(observer.retain()),
            Limits::default(),
        )
        .unwrap();
        let envelope =
            TransferPayload::record(types[2].clone(), vec![strong, weak], Limits::default())
                .unwrap();
        drop(witness);
        let mut fields = envelope.into_fields(Limits::default()).unwrap().into_iter();
        let Leaf::Edge(TransferEdge::Strong(owner)) =
            fields.next().unwrap().into_leaf(Limits::default()).unwrap()
        else {
            panic!("wrong source strong edge")
        };
        let Leaf::Edge(TransferEdge::Weak(weak)) =
            fields.next().unwrap().into_leaf(Limits::default()).unwrap()
        else {
            panic!("wrong source weak edge")
        };
        let upgraded = weak.upgrade().unwrap();
        assert_eq!(
            upgraded
                .payload()
                .view()
                .field(0)
                .unwrap()
                .field(0)
                .unwrap()
                .buffer_i64(),
            Some(&[-83, 89, i64::MAX][..])
        );
        drop(upgraded);
        let item = owner.try_unwrap(Limits::default()).unwrap();
        assert!(observer.upgrade().is_none());
        assert!(weak.upgrade().is_none());
        let mut fields = item.into_fields(Limits::default()).unwrap();
        let mut fields = fields
            .pop()
            .unwrap()
            .into_fields(Limits::default())
            .unwrap();
        let Leaf::Buffer(values) = fields.pop().unwrap().into_leaf(Limits::default()).unwrap()
        else {
            panic!("wrong source buffer leaf")
        };
        assert_eq!(values.as_ptr(), pointer);
        assert_eq!(values.capacity(), capacity);
        assert_eq!(values, [-83, 89, i64::MAX]);
    }
    #[test]
    fn common_arena_source_roots_compose_publish_and_move_exact_text_storage() {
        let source =
            "record P { text Text } record Envelope { owner AtomicShared[P], weak AtomicWeak[P] }";
        let witness = compiled(source, &["Envelope", "P", "Text", "Bytes", "i64"]);
        let roots = [
            witness.roots()[1].clone(),
            witness.roots()[0].clone(),
            witness.roots()[1].clone(),
            witness.roots()[2].clone(),
            witness.roots()[3].clone(),
            witness.roots()[4].clone(),
        ];
        let types = witness.carriers(&roots, AdapterLimits::default()).unwrap();
        let text = String::from("independent roots retain exact λ storage");
        let address = text.as_ptr() as usize;
        let payload = TransferPayload::record(
            types[2].clone(),
            vec![TransferPayload::text(text, Limits::default()).unwrap()],
            Limits::default(),
        )
        .unwrap();
        let inner = AtomicStrong::new(payload, Limits::default()).unwrap();
        let inner_weak = inner.downgrade();
        let duplicate = inner.retain();
        let rejected = inner.try_unwrap(Limits::default()).unwrap_err();
        assert_eq!(rejected.error, Error::NotUnique);
        let strong = TransferPayload::edge(
            child(&types[1], None, 0),
            TransferEdge::Strong(rejected.input),
            Limits::default(),
        )
        .unwrap();
        let weak = TransferPayload::edge(
            child(&types[1], None, 1),
            TransferEdge::Weak(inner_weak.retain()),
            Limits::default(),
        )
        .unwrap();
        let envelope =
            TransferPayload::record(types[1].clone(), vec![strong, weak], Limits::default())
                .unwrap();
        // These canonical outputs also accept ordinary inline payload leaves.
        assert_eq!(types[3], PayloadType::text());
        assert_eq!(types[4], PayloadType::bytes());
        assert_eq!(types[5], PayloadType::scalar(ScalarKind::I64));
        let owner = AtomicStrong::new(envelope, Limits::default()).unwrap();
        let outer_weak = owner.downgrade();
        drop(duplicate);
        let duplicate_type = types[0].clone();
        drop(types);
        drop(roots);
        drop(witness);
        let text = std::thread::spawn(move || {
            let fields = owner
                .try_unwrap(Limits::default())
                .unwrap()
                .into_fields(Limits::default())
                .unwrap();
            let mut fields = fields.into_iter();
            let Leaf::Edge(TransferEdge::Strong(inner)) =
                fields.next().unwrap().into_leaf(Limits::default()).unwrap()
            else {
                panic!("not strong")
            };
            let Leaf::Edge(TransferEdge::Weak(weak)) =
                fields.next().unwrap().into_leaf(Limits::default()).unwrap()
            else {
                panic!("not weak")
            };
            assert!(weak.upgrade().is_some());
            let payload = inner.try_unwrap(Limits::default()).unwrap();
            assert!(weak.upgrade().is_none());
            let fields = payload.into_fields(Limits::default()).unwrap();
            let payload =
                TransferPayload::record(duplicate_type, fields, Limits::default()).unwrap();
            let mut fields = payload.into_fields(Limits::default()).unwrap();
            let Leaf::Text(text) = fields.pop().unwrap().into_leaf(Limits::default()).unwrap()
            else {
                panic!("not text")
            };
            assert_eq!(text, "independent roots retain exact λ storage");
            assert_eq!(text.as_ptr() as usize, address);
            text
        })
        .join()
        .unwrap();
        assert_eq!(text.as_ptr() as usize, address);
        assert!(inner_weak.upgrade().is_none());
        assert!(outer_weak.upgrade().is_none());
    }

    #[test]
    fn separate_source_batches_reject_nominal_mixing_and_unrequested_payload_roots() {
        let source =
            "record P { text Text } record Envelope { owner AtomicShared[P], weak AtomicWeak[P] }";
        let witness = compiled(source, &["P", "Envelope"]);
        let first = witness
            .carriers(witness.roots(), AdapterLimits::default())
            .unwrap();
        let second = witness
            .carriers(witness.roots(), AdapterLimits::default())
            .unwrap();
        let payload = TransferPayload::record(
            first[0].clone(),
            vec![TransferPayload::text("kept".into(), Limits::default()).unwrap()],
            Limits::default(),
        )
        .unwrap();
        let owner = AtomicStrong::new(payload, Limits::default()).unwrap();
        let rejected = TransferPayload::edge(
            child(&second[1], None, 0),
            TransferEdge::Strong(owner),
            Limits::default(),
        )
        .unwrap_err();
        assert_eq!(rejected.error, Error::TypeMismatch);
        let TransferEdge::Strong(owner) = rejected.input else {
            panic!("not returned owner")
        };
        assert_eq!(
            owner.payload().view().field(0).unwrap().text(),
            Some("kept")
        );
        let envelope_only = compiled(source, &["Envelope"]);
        let TypeDefinition::Record { fields, .. } = envelope_only
            .context()
            .type_definition(&envelope_only.roots()[0])
            .unwrap()
        else {
            panic!("not envelope")
        };
        let TypeDefinition::AtomicShared { payload } = envelope_only
            .context()
            .definition_of(Type::Defined(fields[0].ty))
            .unwrap()
        else {
            panic!("not strong descriptor")
        };
        let unrequested = envelope_only.context().type_id(*payload).unwrap();
        for roots in [
            vec![envelope_only.roots()[0].clone(), unrequested],
            vec![envelope_only.roots()[0].clone(), witness.roots()[1].clone()],
        ] {
            assert_eq!(
                envelope_only
                    .carriers(&roots, AdapterLimits::default())
                    .unwrap_err(),
                AdapterError::Context(TypeContextError::ForeignTypeId)
            );
        }
    }

    #[test]
    fn source_batch_authorization_and_repeated_output_storage_are_bounded() {
        let witness = compiled("", &["Text", "Bytes", "i64"]);
        let repeated = vec![witness.roots()[0].clone(); 64];
        for limits in [
            AdapterLimits {
                max_work: 8,
                ..Default::default()
            },
            AdapterLimits {
                max_bytes: 128,
                ..Default::default()
            },
        ] {
            assert!(matches!(
                witness.carriers(&repeated, limits),
                Err(AdapterError::Admission(_))
            ));
        }
        let too_many = vec![witness.roots()[0].clone(); 4097];
        assert!(matches!(
            witness.carriers(&too_many, AdapterLimits::default()),
            Err(AdapterError::Admission(SchemaError::Nodes))
        ));
        let types = witness
            .carriers(witness.roots(), AdapterLimits::default())
            .unwrap();
        let value = TransferPayload::text("after rejection".into(), Limits::default()).unwrap();
        assert_eq!(value.ty(), &types[0]);
        assert_eq!(value.view().text(), Some("after rejection"));
    }
}

fn contract_identity_program(witness: &SourceTypes, ty: khan::ast::Type) -> khan::kir::Program {
    use khan::ast::{ParameterMode, SignatureOrigin};
    use khan::kir::{
        BasicBlock, BlockId, Function, Instruction, InstructionKind, Program, SourceInterface,
        Terminator, Value, ValueId,
    };
    let input = Value {
        id: ValueId(0),
        ty: ty.into(),
    };
    let output = Value {
        id: ValueId(1),
        ty: ty.into(),
    };
    Program {
        types: witness.context().raw_table(),
        controls: Vec::new(),
        profile: khan::check::LanguageProfile::ReturnedLoansExperiment0,
        source_interfaces: [(
            "identity".into(),
            SourceInterface {
                signature_origin: SignatureOrigin::Explicit,
                declared_effects: None,
                export_allowed: false,
            },
        )]
        .into(),
        functions: vec![Function {
            name: "identity".into(),
            inputs: vec![ty.into()],
            input_modes: vec![ParameterMode::Take],
            outputs: vec![ty.into()],
            result_loans: vec![None],
            entry: BlockId(0),
            source_names: Default::default(),
            blocks: vec![BasicBlock {
                id: BlockId(0),
                parameters: vec![input],
                instructions: vec![Instruction {
                    kind: InstructionKind::OwnerMove { input, output },
                    span: Default::default(),
                }],
                terminator: Terminator::Return(vec![output]),
            }],
        }],
    }
}

#[test]
fn ordinary_sum_source_authority_follows_by_value_arms_but_not_opaque_payloads() {
    let witness = compiled(
        "enum Choice { Number i64, Owned Text } record Secret { value Bytes } record Envelope { choice Choice, opaque AtomicWeak[Secret] }",
        &["Envelope", "Choice", "Text", "Secret"],
    );
    let roots = &witness.roots()[..1];
    for ordinal in 0..3 {
        let ty = witness
            .context()
            .ground_type_of(&witness.roots()[ordinal])
            .unwrap();
        let program = contract_identity_program(&witness, ty);
        assert!(
            khan::kir::verify_shared_affine(&witness, roots, program, &Default::default()).is_ok()
        );
    }
    let secret = witness
        .context()
        .ground_type_of(&witness.roots()[3])
        .unwrap();
    let error = khan::kir::verify_shared_affine(
        &witness,
        roots,
        contract_identity_program(&witness, secret),
        &Default::default(),
    )
    .unwrap_err();
    assert_eq!(error.code, "ST001");
}

#[test]
fn immutable_payload_access_cannot_promote_an_unrequested_opaque_payload_type() {
    use khan::ast::{ParameterMode, SignatureOrigin, Type};
    use khan::kir::{
        BasicBlock, BlockId, Function, Instruction, InstructionKind, Program, SourceInterface,
        Terminator, Value, ValueId,
    };
    for family in ["LocalShared", "AtomicShared"] {
        let handle_name = format!("{family}[Secret]");
        let witness = compiled(
            "record Secret { text Text, marker i64 }",
            &[&handle_name, "Secret"],
        );
        let handle = Value {
            id: ValueId(0),
            ty: witness
                .context()
                .ground_type_of(&witness.roots()[0])
                .unwrap()
                .into(),
        };
        let storage = Value {
            id: ValueId(1),
            ty: witness
                .context()
                .ground_type_of(&witness.roots()[1])
                .unwrap()
                .into(),
        };
        let marker = Value {
            id: ValueId(2),
            ty: Type::I64.into(),
        };
        let program = Program {
            types: witness.context().raw_table(),
            controls: Vec::new(),
            profile: khan::check::LanguageProfile::ReturnedLoansExperiment0,
            source_interfaces: [(
                "read_marker".into(),
                SourceInterface {
                    signature_origin: SignatureOrigin::Explicit,
                    declared_effects: None,
                    export_allowed: false,
                },
            )]
            .into_iter()
            .collect(),
            functions: vec![Function {
                name: "read_marker".into(),
                inputs: vec![handle.ty],
                input_modes: vec![ParameterMode::Take],
                outputs: vec![Type::I64.into()],
                result_loans: vec![None],
                entry: BlockId(0),
                source_names: Default::default(),
                blocks: vec![BasicBlock {
                    id: BlockId(0),
                    parameters: vec![handle],
                    instructions: [
                        InstructionKind::SharedPayloadBorrow {
                            input: handle,
                            output: storage,
                        },
                        InstructionKind::OwnerRecordField {
                            record: storage,
                            field: 1,
                            output: marker,
                        },
                        InstructionKind::ViewEnd {
                            input: storage,
                            conditional: false,
                        },
                        InstructionKind::SharedDrop { input: handle },
                    ]
                    .into_iter()
                    .map(|kind| Instruction {
                        kind,
                        span: Default::default(),
                    })
                    .collect(),
                    terminator: Terminator::Return(vec![marker]),
                }],
            }],
        };
        let only_handle = &witness.roots()[..1];
        assert!(
            khan::kir::verify_shared_affine(
                &witness,
                only_handle,
                program.clone(),
                &Default::default(),
            )
            .is_err()
        );
        assert_eq!(
            khan::kir::verify_shared_affine(
                &witness,
                only_handle,
                contract_identity_program(&witness, storage.ty.data().unwrap()),
                &Default::default(),
            )
            .unwrap_err()
            .code,
            "ST001",
        );
        let proof = khan::kir::verify_shared_affine(
            &witness,
            witness.roots(),
            program.clone(),
            &Default::default(),
        )
        .unwrap();
        for exit in proof.ownership("read_marker").unwrap().exit_summaries() {
            assert_eq!(exit.retained_allocations, 0);
            assert_eq!(exit.returned_allocations, 0);
            assert_eq!(exit.pending_jobs, 0);
        }
        assert!(khan::kir::verify(program, &Default::default()).is_err());
    }
}

#[test]
fn selected_upgrade_and_unwrap_authorize_different_full_payload_contracts() {
    let text = "enum Choice { Number i64, Owned Text } record Envelope { choice Choice }";
    for prefix in ["Local", "Atomic"] {
        let upgrade = format!("{prefix}Upgrade[Envelope]");
        let unwrap = format!("{prefix}Unwrap[Envelope]");
        let strong = format!("{prefix}Shared[Envelope]");
        let witness = compiled(text, &[&upgrade, &unwrap, &strong, "Envelope"]);
        let payload = witness
            .context()
            .ground_type_of(&witness.roots()[3])
            .unwrap();
        let handle = witness
            .context()
            .ground_type_of(&witness.roots()[2])
            .unwrap();
        for ordinal in [0, 1] {
            let roots = &witness.roots()[ordinal..ordinal + 1];
            assert!(
                khan::kir::verify_shared_affine(
                    &witness,
                    roots,
                    contract_identity_program(&witness, handle),
                    &Default::default(),
                )
                .is_ok()
            );
            let result = khan::kir::verify_shared_affine(
                &witness,
                roots,
                contract_identity_program(&witness, payload),
                &Default::default(),
            );
            if ordinal == 0 {
                assert_eq!(result.unwrap_err().code, "ST001");
            } else {
                assert!(result.is_ok());
            }
            // Dedicated source inputs admit only the authenticated outcome.
            // Executable verification still cannot use this descriptor table.
            let outcome = witness
                .context()
                .ground_type_of(&witness.roots()[ordinal])
                .unwrap();
            let program = contract_identity_program(&witness, outcome);
            let proof = khan::kir::verify_shared_affine(
                &witness,
                roots,
                program.clone(),
                &Default::default(),
            )
            .unwrap();
            let exits = proof.ownership("identity").unwrap().exit_summaries();
            assert!(
                exits
                    .iter()
                    .all(|exit| { exit.retained_allocations == 0 && exit.pending_jobs == 0 })
            );
            let returned: std::collections::BTreeSet<_> =
                exits.iter().map(|exit| exit.returned_allocations).collect();
            assert_eq!(returned, std::collections::BTreeSet::from([0, 1]));
            assert!(khan::kir::verify(program, &Default::default()).is_err());
        }
    }
}
