use khan::ast::{
    CapabilitySet, Declaration, LoanPathStep, NodeKind, SharedMatchOperation, SharedOperation,
    TypeConstraint, TypeExpr,
};
use khan::check::LanguageProfile;
use khan::type_context::{SharedHandleFamily, TypeDefinition};

fn parse(source: &str) -> khan::ast::SourceProgram {
    let limits = khan::Limits::default();
    let tokens = khan::lexer::lex(source, &limits).unwrap();
    khan::parser::parse_source(
        &tokens,
        &limits,
        LanguageProfile::SharedOwnershipExperiment0,
    )
    .unwrap()
}

#[test]
fn source_grammar_preserves_both_families_and_guarded_children() {
    for (prefix, strong, weak) in [
        (
            "local",
            SharedHandleFamily::LocalStrong,
            SharedHandleFamily::LocalWeak,
        ),
        (
            "atomic",
            SharedHandleFamily::AtomicStrong,
            SharedHandleFamily::AtomicWeak,
        ),
    ] {
        let source = format!(
            "fn main() effects [] {{ {prefix}.shared.new[i64] {prefix}.shared.retain[i64] {prefix}.shared.downgrade[i64] {prefix}.shared.payload[i64] {prefix}.shared.drop[i64] {prefix}.weak.empty[i64] {prefix}.weak.retain[i64] {prefix}.weak.drop[i64] {prefix}.weak.upgrade.match[i64] {{ 1 }} {{ 2 }} {prefix}.shared.try_unwrap.match[i64] {{ 3 }} {{ 4 }} }}"
        );
        let parsed = parse(&source);
        let Declaration::Function(function) = &parsed.declarations[0] else {
            panic!("function")
        };
        for (index, operation) in [
            SharedOperation::New,
            SharedOperation::Retain,
            SharedOperation::Downgrade,
            SharedOperation::Payload,
            SharedOperation::Drop,
        ]
        .into_iter()
        .enumerate()
        {
            assert!(
                matches!(function.body[index].kind, NodeKind::SharedOperation { operation: actual, family, payload: TypeExpr::Ground(khan::ast::Type::I64) } if actual == operation && family == strong)
            );
        }
        assert!(
            matches!(function.body[5].kind, NodeKind::SharedOperation { operation: SharedOperation::Empty, family, .. } if family == weak)
        );
        assert!(
            matches!(&function.body[8].kind, NodeKind::SharedMatch { operation: SharedMatchOperation::Upgrade, family, success_body, failure_body, .. } if *family == weak && success_body.len() == 1 && failure_body.len() == 1)
        );
        assert!(
            matches!(function.body[9].kind, NodeKind::SharedMatch { operation: SharedMatchOperation::Unwrap, family, .. } if family == strong)
        );
    }
}

#[test]
fn shared_bounds_normalize_without_strengthening_unconstrained_binders() {
    let parsed = parse(
        "word keep generic [T] where [] [in LocalShared[T] -- LocalShared[T]] effects [trap] { local.shared.retain[T] } word facts generic [T] where [T Share T Integer T Transfer T Copy] [T -- T] effects [] {} fn main() effects [] {}",
    );
    let Declaration::GenericWord(keep) = &parsed.declarations[0] else {
        panic!("template")
    };
    assert_eq!(keep.binders[0].bounds, CapabilitySet::EMPTY);
    let Declaration::GenericWord(facts) = &parsed.declarations[1] else {
        panic!("template")
    };
    for constraint in TypeConstraint::ALL {
        assert!(facts.binders[0].bounds.contains(constraint));
    }
}

#[test]
fn payload_result_paths_use_family_tags_not_record_field_ordinals() {
    for (name, family) in [
        ("LocalShared", SharedHandleFamily::LocalStrong),
        ("AtomicShared", SharedHandleFamily::AtomicStrong),
    ] {
        let parsed = parse(&format!(
            "fn view(in h {name}[Text])->in h.payload Text effects [] {{ h }}"
        ));
        let Declaration::Function(function) = &parsed.declarations[0] else {
            panic!("function")
        };
        assert_eq!(
            function.result_loans[0].as_ref().unwrap().path,
            vec![LoanPathStep::SharedPayload { family }]
        );
    }
    let parsed =
        parse("record R { payload Text } fn view(in h R)->in h.payload Text effects [] { h }");
    let Declaration::Function(function) = &parsed.declarations[0] else {
        panic!("function")
    };
    assert_eq!(
        function.result_loans[0].as_ref().unwrap().path,
        vec![LoanPathStep::RecordField(0)]
    );
}

#[test]
fn source_graph_reuses_regular_recursive_weak_metadata() {
    let parsed = parse("record Node { value i64, next AtomicWeak[Node] } fn main() effects [] {}");
    let node = parsed
        .type_origins
        .iter()
        .find(|origin| origin.name == "Node")
        .unwrap()
        .ty;
    let khan::ast::Type::Defined(index) = node else {
        panic!("nominal")
    };
    let TypeDefinition::Record { fields, .. } = &parsed.types.types[index] else {
        panic!("record")
    };
    assert_eq!(
        parsed.types.types[fields[1].ty],
        TypeDefinition::AtomicWeak { payload: index }
    );
}

#[test]
fn source_compile_keeps_raw_ast_route_closed() {
    for family in ["local", "atomic"] {
        let source = format!(
            "fn main() effects [allocation trap nontermination-possible] {{ 7 {family}.shared.new[i64] {family}.shared.drop[i64] }}"
        );
        let checked = khan::compile_with_profile(
            &source,
            &khan::Limits::default(),
            LanguageProfile::SharedOwnershipExperiment0,
        )
        .unwrap();
        assert!(checked.type_context().has_shared_descriptors());
        assert!(
            khan::check::check_with_profile(
                checked.clone().into_program(),
                &khan::Limits::default(),
                LanguageProfile::SharedOwnershipExperiment0
            )
            .is_err()
        );
    }
}

#[test]
fn malformed_intrinsics_and_bound_laundering_reject() {
    for source in [
        "fn main() effects [] { local.shared.new[] }",
        "fn main() effects [] { atomic.weak.empty[i64 i32] }",
        "fn main() effects [] { local.weak.new[i64] }",
        "fn main() effects [] { record.new LocalShared[i64] }",
        "word f generic [T] where [T Transfer T Transfer] [T -- T] effects [] {}",
        "word f generic [T] where [T Share] [in AtomicShared[T] -- T] effects [] { atomic.shared.payload[T] } fn main() effects [] {}",
        "record Bad { self Bad } fn main() effects [] {}",
        "fn view(inout h LocalShared[Text])->inout h.payload Text effects [] { h }",
    ] {
        assert!(
            khan::compile_with_profile(
                source,
                &khan::Limits::default(),
                LanguageProfile::SharedOwnershipExperiment0
            )
            .is_err(),
            "{source}"
        );
    }
}

#[test]
fn module_exports_preserve_universal_bounds_modes_and_payload_paths() {
    use khan::modules::{ModuleLimits, ModuleSource, compile_package};
    let sources = [
        ModuleSource {
            id: "app".into(), name: "app".into(),
            text: "module app; use sharing as s; fn main() effects [allocation trap nontermination-possible] { 1 atomic.shared.new[i64] let h h generic.call s.read[i64] drop }".into(),
            imports: [("sharing".into(), "sharing".into())].into_iter().collect(),
        },
        ModuleSource {
            id: "sharing".into(), name: "sharing".into(),
            text: "module sharing; pub word read generic [T] where [T Copy T Transfer T Share] [in AtomicShared[T] -- T] effects [] { atomic.shared.payload[T] } pub fn view(in h LocalShared[Text])->in h.payload Text effects [] { h local.shared.payload[Text] }".into(),
            imports: Default::default(),
        },
    ];
    let package = compile_package(
        "app",
        &sources,
        &ModuleLimits {
            language_profile: LanguageProfile::SharedOwnershipExperiment0,
            ..Default::default()
        },
    )
    .unwrap();
    let templates = package.program().generics().unwrap().templates();
    let read = templates
        .iter()
        .find(|template| template.name().contains("read"))
        .unwrap();
    for bound in [
        TypeConstraint::Copy,
        TypeConstraint::Transfer,
        TypeConstraint::Share,
    ] {
        assert!(read.parameters()[0].1.contains(bound));
    }
    assert_eq!(package.program().generics().unwrap().instances().len(), 1);
    let view = package.exported_symbol("sharing", "view").unwrap();
    let function = package
        .program()
        .program()
        .functions
        .iter()
        .find(|function| function.name == view)
        .unwrap();
    assert_eq!(
        function.result_loans[0].as_ref().unwrap().path,
        vec![LoanPathStep::SharedPayload {
            family: SharedHandleFamily::LocalStrong
        }]
    );
}

#[test]
fn original_source_compiles_unconstrained_retain_and_exact_owned_payload_views() {
    for (prefix, strong, family) in [
        ("local", "LocalShared", SharedHandleFamily::LocalStrong),
        ("atomic", "AtomicShared", SharedHandleFamily::AtomicStrong),
    ] {
        let source = format!(
            "word keep generic [T] where [] [in {strong}[T] -- {strong}[T]] effects [trap nontermination-possible] {{ {prefix}.shared.retain[T] }} fn view(in h {strong}[Text])->in h.payload Text effects [] {{ h {prefix}.shared.payload[Text] }} fn main() effects [allocation trap nontermination-possible] {{ \"owned\" {prefix}.shared.new[Text] let h h generic.call keep[Text] {prefix}.shared.drop[Text] }}"
        );
        let checked = khan::compile_with_profile(
            &source,
            &khan::Limits::default(),
            LanguageProfile::SharedOwnershipExperiment0,
        )
        .unwrap();
        let keep = &checked.generics().unwrap().templates()[0];
        assert_eq!(keep.parameters()[0].1, CapabilitySet::EMPTY);
        assert_eq!(keep.input_modes(), &[khan::ast::ParameterMode::In]);
        assert_eq!(checked.generics().unwrap().instances().len(), 1);
        let view = checked
            .program()
            .functions
            .iter()
            .find(|function| function.name == "view")
            .unwrap();
        let loan = view.result_loans[0].as_ref().unwrap();
        assert_eq!(loan.input, 0);
        assert_eq!(loan.mode, khan::ast::ParameterMode::In);
        assert_eq!(loan.path, vec![LoanPathStep::SharedPayload { family }]);
    }
}

#[test]
fn imported_generic_bounds_cannot_be_strengthened_from_body_or_ground_sample() {
    use khan::modules::{ModuleLimits, ModuleSource, compile_package};
    let sources = [
        ModuleSource {
            id: "app".into(), name: "app".into(),
            text: "module app; use sharing as s; word wrapper generic [T] where [T Copy T Transfer] [in AtomicShared[T] -- T] effects [] { generic.call s.read[T] } fn main() effects [] {}".into(),
            imports: [("sharing".into(), "sharing".into())].into_iter().collect(),
        },
        ModuleSource {
            id: "sharing".into(), name: "sharing".into(),
            text: "module sharing; pub word read generic [T] where [T Copy T Transfer T Share] [in AtomicShared[T] -- T] effects [] { atomic.shared.payload[T] }".into(),
            imports: Default::default(),
        },
    ];
    assert!(
        compile_package(
            "app",
            &sources,
            &ModuleLimits {
                language_profile: LanguageProfile::SharedOwnershipExperiment0,
                ..Default::default()
            }
        )
        .is_err()
    );
}

#[test]
fn module_nominals_after_intrinsic_descriptors_keep_public_type_authority() {
    use khan::modules::{ModuleLimits, ModuleSource, compile_package};
    let sources = [ModuleSource {
        id: "app".into(),
        name: "app".into(),
        text: "module app; record A { h LocalShared[i64] } pub record B {} pub fn identity(b B) -> B effects [] { b } fn main() effects [] {}".into(),
        imports: Default::default(),
    }];
    let package = compile_package(
        "app",
        &sources,
        &ModuleLimits {
            language_profile: LanguageProfile::SharedOwnershipExperiment0,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(package.exported_symbol("app", "identity").is_some());
}

#[test]
fn unused_generic_declarations_reject_substituted_by_value_cycles() {
    for declarations in [
        "record Box generic [T] where [] { value T } record Bad generic [T] where [] { child Box[Bad[T]] }",
        "record Box generic [T] where [] { value T } record A generic [T] where [] { child Box[B[T]] } record B generic [U] where [] { child A[U] }",
    ] {
        let source = format!("{declarations} fn main() effects [] {{}}");
        assert!(
            khan::compile_with_profile(
                &source,
                &khan::Limits::default(),
                LanguageProfile::SharedOwnershipExperiment0
            )
            .is_err(),
            "{source}"
        );
    }
}

#[test]
fn public_template_validation_rejects_mutated_application_handles() {
    let mut source = parse("record Item { value LocalShared[i64] } fn main() effects [] {}");
    source.constructors.declarations[0].fields[0].expression = TypeExpr::Application(usize::MAX);
    assert!(khan::check::check_generic_templates(&source, &khan::Limits::default()).is_err());
}

#[test]
fn public_grounding_rejects_mutated_application_handles() {
    let source = parse("record Item { value LocalShared[i64] } fn main() effects [] {}");
    let mut catalogue = source.constructors;
    let mut types = source.types;
    assert!(
        catalogue
            .ground(
                TypeExpr::Application(usize::MAX),
                None,
                &mut types,
                &khan::Limits::default(),
                khan::Span::default(),
            )
            .is_err()
    );
}

#[test]
fn legacy_field_borrow_name_remains_an_ordinary_function() {
    let checked = khan::compile("fn field.borrow() {} fn main() { field.borrow }").unwrap();
    let main = checked
        .program()
        .functions
        .iter()
        .find(|function| function.name == "main")
        .unwrap();
    assert!(matches!(&main.body[0].kind, NodeKind::Word(name) if name == "field.borrow"));
}

#[test]
fn public_grounding_rejects_mutated_application_targets_and_arity() {
    use khan::constructors::ApplicationTarget;
    let source = parse("record Item { value LocalShared[i64] } fn main() effects [] {}");
    for case in 0..4 {
        let mut catalogue = source.constructors.clone();
        let mut types = source.types.clone();
        match case {
            0 => catalogue.applications[0].target = ApplicationTarget::Nominal(usize::MAX),
            1 => catalogue.applications[0].arguments.clear(),
            2 => catalogue.applications[0]
                .arguments
                .push(TypeExpr::Ground(khan::ast::Type::I32)),
            3 => {
                catalogue.applications[0].arguments[0] =
                    TypeExpr::Ground(khan::ast::Type::Defined(usize::MAX))
            }
            _ => unreachable!(),
        }
        assert!(
            catalogue
                .ground(
                    TypeExpr::Application(0),
                    None,
                    &mut types,
                    &khan::Limits::default(),
                    khan::Span::default(),
                )
                .is_err(),
            "mutation {case}"
        );
    }
}

#[test]
fn unused_generic_layout_validation_respects_phantoms_and_handle_indirection() {
    for declarations in [
        "record Phantom generic [T] where [] {} record Node generic [T] where [] { child Phantom[Node[T]] }",
        "record Box generic [T] where [] { value T } record Node generic [T] where [] { child Box[LocalWeak[Node[T]]] }",
    ] {
        let source = format!("{declarations} fn main() effects [] {{}}");
        khan::compile_with_profile(
            &source,
            &khan::Limits::default(),
            LanguageProfile::SharedOwnershipExperiment0,
        )
        .unwrap();
    }
}

#[test]
fn public_grounding_admits_nested_raw_descriptor_bytes_before_cloning() {
    let source = parse("record Item { value LocalShared[i64] } fn main() effects [] {}");
    let mut catalogue = source.constructors;
    let mut types = source.types;
    let khan::ast::Type::Defined(index) = catalogue.instances[0].ty else {
        panic!("nominal")
    };
    let TypeDefinition::Record { fields, .. } = &mut types.types[index] else {
        panic!("record")
    };
    fields[0].name = "x".repeat(1_048_577);
    assert!(
        catalogue
            .ground(
                TypeExpr::Ground(khan::ast::Type::I64),
                None,
                &mut types,
                &khan::Limits::default(),
                khan::Span::default()
            )
            .is_err()
    );
}

#[test]
fn public_shared_catalogue_validation_rechecks_mutated_declaration_metadata() {
    let mut source = parse("record Phantom generic [T] where [] {} fn main() effects [] {}");
    source.constructors.declarations[0].name = "x".repeat(1_048_577);
    assert!(
        source
            .constructors
            .validate(&source.types, &khan::Limits::default())
            .is_err()
    );
}

#[test]
fn public_shared_instance_validation_rechecks_mutated_declaration_metadata() {
    let mut source = parse("record Phantom generic [T] where [] {} fn main() effects [] {}");
    source.constructors.declarations[0].name = "x".repeat(1_048_577);
    assert!(
        source
            .constructors
            .validate_instances(&source.types, &khan::Limits::default())
            .is_err()
    );
}

#[test]
fn public_shared_capability_query_honors_work_allowance_and_reports_graph_cost() {
    let source = parse("record Item { value LocalShared[i64] } fn main() effects [] {}");
    let ty = source.constructors.instances[0].ty;
    let limits = khan::Limits {
        max_steps: 1,
        ..Default::default()
    };
    assert!(
        source
            .constructors
            .capabilities(ty, &source.types, &limits, khan::Span::default())
            .is_err()
    );
    let (capabilities, work) = source
        .constructors
        .capabilities_with_work(
            ty,
            &source.types,
            &khan::Limits::default(),
            khan::Span::default(),
        )
        .unwrap();
    assert!(!capabilities.copy);
    assert!(work > source.types.types.len());
}
