use khan::{
    Limits,
    ast::{Declaration, LoanPathStep, NodeKind, ParameterMode, ResultLoan, Type},
    check::LanguageProfile,
    generics::{GenericLimits, compile_with_profile},
    modules::{ModuleLimits, ModuleSource, compile_package},
};

const PROFILE: LanguageProfile = LanguageProfile::ReturnedLoansExperiment0;

fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    compile_with_profile(
        source,
        &Limits::default(),
        &GenericLimits::default(),
        PROFILE,
    )
}

fn parse(
    source: &str,
    profile: LanguageProfile,
) -> Result<khan::ast::SourceProgram, khan::Diagnostic> {
    let limits = Limits::default();
    let tokens = khan::lexer::lex(source, &limits)?;
    khan::parser::parse_source(&tokens, &limits, profile)
}

#[test]
fn returned_loan_profile_composes_only_supported_families() {
    assert_eq!(PROFILE.name(), "returned-loans-experiment-0");
    assert!(PROFILE.is_data());
    assert!(PROFILE.is_text_bytes());
    assert!(PROFILE.is_text_views());
    assert!(!PROFILE.is_active_variants());
    assert!(PROFILE.is_returned_loans());
    assert!(!LanguageProfile::TextViewsExperiment0.is_returned_loans());
}

#[test]
fn normalized_function_contract_counts_copy_inputs_and_outputs() {
    let parsed = parse(
        "record Pair { left Buffer<i64>, right Buffer<i64> } fn left(n i64, in p Pair) -> (i64, in p.left Buffer<i64>) effects [] { n p field.borrow Pair left in }",
        PROFILE,
    ).unwrap();
    let Declaration::Function(function) = &parsed.declarations[0] else {
        panic!("function")
    };
    assert_eq!(
        function.input_modes,
        vec![ParameterMode::Copy, ParameterMode::In]
    );
    assert_eq!(
        function.result_loans,
        vec![
            None,
            Some(ResultLoan {
                input: 1,
                path: vec![LoanPathStep::RecordField(0)],
                mode: ParameterMode::In,
            })
        ]
    );
    assert!(matches!(
        function.body[2].kind,
        NodeKind::FieldBorrow {
            field: 0,
            mode: ParameterMode::In,
            ..
        }
    ));
    let checked = compile(
        "record Pair { left Buffer<i64>, right Buffer<i64> } fn left(n i64, in p Pair) -> (i64, in p.left Buffer<i64>) effects [] { n p field.borrow Pair left in } fn main() effects [] {}",
    ).unwrap();
    assert_eq!(
        checked.signatures()["left"].result_loans,
        function.result_loans
    );
}

#[test]
fn explicit_word_inputs_preserve_full_mode_inventory() {
    let source = "word view [i64 in Buffer<i64> -- i64 in arg1 Buffer<i64>] effects [] {} fn main() effects [] {}";
    let checked = compile(source).unwrap();
    let signature = &checked.signatures()["view"];
    assert_eq!(
        signature.modes,
        vec![ParameterMode::Copy, ParameterMode::In]
    );
    assert_eq!(
        signature.result_loans,
        vec![
            None,
            Some(ResultLoan {
                input: 1,
                path: vec![],
                mode: ParameterMode::In,
            })
        ]
    );
    assert_eq!(
        signature.outputs,
        vec![
            khan::ast::InterfaceSort::Data(Type::I64),
            khan::ast::InterfaceSort::Data(Type::BufferI64)
        ]
    );
}

#[test]
fn whole_nested_and_weakened_results_have_exact_contracts() {
    let checked = compile(
        r#"
record Pair { left Buffer<i64>, right Buffer<i64> }
record Outer { pair Pair, marker i64 }
fn whole(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b }
fn read_only(inout b Buffer<i64>) -> in b Buffer<i64> effects [] { b }
fn nested(in o Outer) -> in o.pair.left Buffer<i64> effects [] {
    o field.borrow Outer pair in field.borrow Pair left in
}
fn main() effects [] {}
"#,
    )
    .unwrap();
    assert_eq!(
        checked.signatures()["nested"].result_loans,
        vec![Some(ResultLoan {
            input: 0,
            path: vec![LoanPathStep::RecordField(0), LoanPathStep::RecordField(0)],
            mode: ParameterMode::In,
        })]
    );
    assert_eq!(
        checked.signatures()["read_only"].modes,
        vec![ParameterMode::InOut]
    );
}

#[test]
fn symbolic_metadata_survives_specialization_and_unused_checking() {
    let source = r#"
record Tagged generic [T] where [T Copy] { data Buffer<i64>, tag T }
word tagged_view generic [T] where [T Copy]
    [in Tagged[T] -- in arg0.data Buffer<i64>] effects [] {
    field.borrow Tagged[T] data in
}
fn main() effects [allocation trap] {
    1 buffer.new 7 record.new Tagged[i64] let tagged
    tagged generic.call tagged_view [i64] drop
}
"#;
    let checked = compile(source).unwrap();
    let generic = checked.generics().unwrap();
    let template = &generic.templates()[0];
    assert_eq!(template.input_modes(), &[ParameterMode::In]);
    assert_eq!(
        template.result_loans(),
        &[Some(ResultLoan {
            input: 0,
            path: vec![LoanPathStep::RecordField(0)],
            mode: ParameterMode::In,
        })]
    );
    let symbol = generic.instances()[0].symbol();
    assert_eq!(
        checked.signatures()[symbol].result_loans,
        template.result_loans()
    );
    compile(source.split("fn main()").next().unwrap()).unwrap();
}

#[test]
fn invalid_relationships_reject_before_body_reachability_matters() {
    for declaration in [
        "fn bad(in b Buffer<i64>) -> in missing Buffer<i64> effects [] { trap }",
        "fn bad(take b Buffer<i64>) -> in b Buffer<i64> effects [] { b }",
        "fn bad(x i64) -> in x i64 effects [] { x }",
        "fn bad(in b Buffer<i64>) -> inout b Buffer<i64> effects [] { b }",
        "fn bad(in b Buffer<i64>) -> in b i64 effects [] { trap }",
        "fn bad(in b.x Buffer<i64>) -> in b.x Buffer<i64> effects [] { trap }",
        "word bad [in Buffer<i64> -- in arg01 Buffer<i64>] effects [] {}",
        "word bad [in Buffer<i64> -- in arg1 Buffer<i64>] effects [] {}",
        "word bad [Buffer<i64> -- in arg0 Buffer<i64>] effects [] {}",
        "word bad [in i64 -- in arg0 i64] effects [] {}",
        "record Pair { data Buffer<i64>, tag i64 } fn bad(in p Pair) -> in p.tag i64 effects [] { trap }",
        "record Pair { data Buffer<i64> } fn bad(in p Pair) -> in p.missing Buffer<i64> effects [] { trap }",
        "record Pair { data Buffer<i64> } fn bad(in p Pair) -> in p.data Buffer<i64> effects [] { p field.borrow Pair data inout }",
        "fn bad(inout b Buffer<i64>) -> (inout b Buffer<i64>, in b Buffer<i64>) effects [] { b b }",
        "fn bad(inout text Text) -> inout text Text effects [] { text }",
        "word bad generic [T] where [T Copy] [in T -- in arg0 T] effects [] {}",
        "record Tagged generic [T] where [T Copy] { data Buffer<i64>, tag T } word bad generic [T] where [T Copy] [in Tagged[T] -- in arg0.tag T] effects [] { trap }",
        "record Tagged generic [T] where [T Copy] { data Buffer<i64>, tag T } word bad generic [T] where [T Copy] [in Tagged[T] -- in arg0.data Buffer<i64>] effects [] { field.borrow Tagged[T] tag in }",
        "record Tagged generic [T] where [T Copy] { data Buffer<i64>, tag T } word bad generic [T] where [T Copy] [in Tagged[T] -- in arg0.data Buffer<i64>] effects [allocation trap] { drop 1 buffer.new }",
        "fn bad(in b Buffer<i64>) -> Buffer<i64> effects [] { b }",
        "fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b } word bad infer effects [] { view }",
    ] {
        let source = format!("{declaration} fn main() effects [] {{}}");
        assert!(compile(&source).is_err(), "accepted {declaration}");
    }
}

#[test]
fn old_profiles_reject_returned_loan_annotations() {
    for profile in [
        LanguageProfile::Legacy,
        LanguageProfile::RowEffectsExperiment0,
        LanguageProfile::AnnotatedGenericsExperiment0,
        LanguageProfile::DataTypesExperiment0,
        LanguageProfile::TextBytesExperiment0,
        LanguageProfile::TextViewsExperiment0,
        LanguageProfile::ActiveVariantsExperiment0,
        LanguageProfile::TextVariantsExperiment0,
        LanguageProfile::TextViewsVariantsExperiment0,
    ] {
        for source in [
            "fn view(in b Buffer<i64>) -> in b Buffer<i64> { b }",
            "word view [in Buffer<i64> -- in arg0 Buffer<i64>] {}",
        ] {
            assert!(
                parse(source, profile).is_err(),
                "profile {profile:?} admitted {source}"
            );
        }
    }
}

fn module(id: &str, text: &str, imports: &[(&str, &str)]) -> ModuleSource {
    ModuleSource {
        id: id.into(),
        name: id.into(),
        text: text.into(),
        imports: imports
            .iter()
            .map(|(name, target)| (name.to_string(), target.to_string()))
            .collect(),
    }
}

#[test]
fn module_renaming_preserves_ordinals_and_public_path_authority() {
    let sources = vec![
        module(
            "geometry",
            "module geometry; pub record Pair { pub data Buffer<i64>, tag i64 } pub fn view(in p Pair) -> in p.data Buffer<i64> effects [] { p field.borrow Pair data in }",
            &[],
        ),
        module(
            "root",
            "module root; use geometry as g; fn view(in item g.Pair) -> in item.data Buffer<i64> effects [] { item g.view } fn main() effects [] {}",
            &[("geometry", "geometry")],
        ),
    ];
    let limits = ModuleLimits {
        language_profile: PROFILE,
        ..Default::default()
    };
    let package = compile_package("root", &sources, &limits).unwrap();
    let exported = package.exported_symbol("geometry", "view").unwrap();
    assert_eq!(
        package.program().signatures()[exported].result_loans,
        vec![Some(ResultLoan {
            input: 0,
            path: vec![LoanPathStep::RecordField(0)],
            mode: ParameterMode::In,
        })]
    );
    let private = vec![
        module(
            "geometry",
            "module geometry; pub record Pair { data Buffer<i64> } pub fn view(in p Pair) -> in p.data Buffer<i64> effects [] { p field.borrow Pair data in }",
            &[],
        ),
        sources[1].clone(),
    ];
    assert_eq!(
        compile_package("root", &private, &limits)
            .unwrap_err()
            .diagnostic
            .code,
        "M004"
    );
}

#[test]
fn hostile_ast_cannot_omit_contract_entries_or_enable_old_profile() {
    let mut program = compile(
        "fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b } fn main() effects [] {}",
    )
    .unwrap()
    .into_program();
    program.functions[0].result_loans.clear();
    assert!(khan::check::check_with_profile(program, &Limits::default(), PROFILE).is_err());
    let program = compile(
        "fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b } fn main() effects [] {}",
    )
    .unwrap()
    .into_program();
    assert!(
        khan::check::check_with_profile(
            program,
            &Limits::default(),
            LanguageProfile::DataTypesExperiment0
        )
        .is_err()
    );
}

#[test]
fn payload_spelling_stays_a_record_field_and_raw_shared_tags_reject() {
    use khan::type_context::SharedHandleFamily;
    let checked = compile(
        "record Envelope { payload Buffer<i64> } fn view(in e Envelope) -> in e.payload Buffer<i64> effects [] { e field.borrow Envelope payload in } fn main() effects [] {}",
    ).unwrap();
    assert_eq!(
        checked.signatures()["view"].result_loans[0]
            .as_ref()
            .unwrap()
            .path,
        vec![LoanPathStep::RecordField(0)],
    );
    for source in [
        checked.into_program(),
        compile("fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b } fn main() effects [] {}").unwrap().into_program(),
    ] {
        for family in [
            SharedHandleFamily::LocalStrong,
            SharedHandleFamily::LocalWeak,
            SharedHandleFamily::AtomicStrong,
            SharedHandleFamily::AtomicWeak,
        ] {
            let mut forged = source.clone();
            forged.functions[0].result_loans[0].as_mut().unwrap().path =
                vec![LoanPathStep::SharedPayload { family }];
            let error = khan::check::check_with_profile(forged, &Limits::default(), PROFILE).unwrap_err();
            assert_eq!(error.code, "RL004", "{family:?}");
        }
        let mut forged = source.clone();
        forged.functions[0].result_loans[0].as_mut().unwrap().path =
            vec![LoanPathStep::RecordField(usize::MAX)];
        assert!(khan::check::check_with_profile(forged, &Limits::default(), PROFILE).is_err());
    }
}

#[test]
fn unused_generic_payload_relationship_rejects_forged_shared_steps() {
    use khan::type_context::SharedHandleFamily;
    let source = "record Envelope generic [T] where [T Copy] { payload Buffer<i64>, tag T } word view generic [T] where [T Copy] [in Envelope[T] -- in arg0.payload Buffer<i64>] effects [] { field.borrow Envelope[T] payload in } fn main() effects [] {}";
    let parsed = parse(source, PROFILE).unwrap();
    khan::check::check_generic_templates(&parsed, &Limits::default()).unwrap();
    for family in [
        SharedHandleFamily::LocalStrong,
        SharedHandleFamily::LocalWeak,
        SharedHandleFamily::AtomicStrong,
        SharedHandleFamily::AtomicWeak,
    ] {
        let mut forged = parsed.clone();
        let Declaration::GenericWord(word) = &mut forged.declarations[0] else {
            panic!("template")
        };
        word.result_loans[0].as_mut().unwrap().path = vec![LoanPathStep::SharedPayload { family }];
        let error = khan::check::check_generic_templates(&forged, &Limits::default())
            .err()
            .unwrap();
        assert_eq!(error.code, "RL004", "{family:?}");
    }
}

#[test]
fn payload_named_public_and_generic_module_fields_keep_visibility_rules() {
    let limits = ModuleLimits {
        language_profile: PROFILE,
        ..Default::default()
    };
    for declaration in [
        "pub record Envelope { pub payload Buffer<i64> } pub fn view(in e Envelope) -> in e.payload Buffer<i64> effects [] { e field.borrow Envelope payload in }",
        "pub record Envelope generic [T] where [T Copy] { pub payload Buffer<i64>, pub tag T } pub word view generic [T] where [T Copy] [in Envelope[T] -- in arg0.payload Buffer<i64>] effects [] { field.borrow Envelope[T] payload in }",
    ] {
        let sources = vec![module(
            "root",
            &format!("module root; {declaration} fn main() effects [] {{}}"),
            &[],
        )];
        compile_package("root", &sources, &limits).unwrap();
        let private = vec![module(
            "root",
            &sources[0].text.replace("pub payload", "payload"),
            &[],
        )];
        assert_eq!(
            compile_package("root", &private, &limits)
                .unwrap_err()
                .diagnostic
                .code,
            "M004"
        );
    }
}

#[test]
fn recursive_and_mutually_recursive_signatures_resolve_before_bodies() {
    let checked = compile(
        r#"
fn first(in b Buffer<i64>) -> in b Buffer<i64> effects [nontermination-possible] { b second }
fn second(in b Buffer<i64>) -> in b Buffer<i64> effects [nontermination-possible] { b first }
fn main() effects [] {}
"#,
    )
    .unwrap();
    assert_eq!(
        checked.signatures()["first"].result_loans,
        checked.signatures()["second"].result_loans
    );
    let invalid = r#"
fn first(in b Buffer<i64>) -> in b Buffer<i64> effects [nontermination-possible] { b second }
fn second(in b Buffer<i64>) -> Buffer<i64> effects [nontermination-possible] { b first }
fn main() effects [] {}
"#;
    assert!(compile(invalid).is_err());
}

#[test]
fn immutable_whole_text_and_bytes_results_remain_borrowed() {
    let checked = compile(
        r#"
fn text_view(in text Text) -> in text Text effects [] { text }
fn bytes_view(in bytes Bytes) -> in bytes Bytes effects [] { bytes }
fn text_read_only(inout text Text) -> in text Text effects [] { text }
fn bytes_read_only(inout bytes Bytes) -> in bytes Bytes effects [] { bytes }
word text_stack [inout Text -- in arg0 Text] effects [] {}
word bytes_stack [inout Bytes -- in arg0 Bytes] effects [] {}
word text_generic generic [T] where [T Copy] [T inout Text -- T in arg1 Text] effects [] {}
word bytes_generic generic [T] where [T Copy] [T inout Bytes -- T in arg1 Bytes] effects [] {}
record Octets { text Text, bytes Bytes }
fn text_field(inout octets Octets) -> in octets.text Text effects [] {
    octets field.borrow Octets text inout
}
fn bytes_field(inout octets Octets) -> in octets.bytes Bytes effects [] {
    octets field.borrow Octets bytes inout
}
fn main() effects [] {}
"#,
    )
    .unwrap();
    for name in [
        "text_view",
        "bytes_view",
        "text_read_only",
        "bytes_read_only",
        "text_stack",
        "bytes_stack",
    ] {
        assert_eq!(
            checked.signatures()[name].result_loans,
            vec![Some(ResultLoan {
                input: 0,
                path: vec![],
                mode: ParameterMode::In,
            })]
        );
    }
    assert_eq!(
        checked.signatures()["text_field"].result_loans,
        vec![Some(ResultLoan {
            input: 0,
            path: vec![LoanPathStep::RecordField(0)],
            mode: ParameterMode::In,
        })]
    );
    assert_eq!(
        checked.signatures()["bytes_field"].result_loans,
        vec![Some(ResultLoan {
            input: 0,
            path: vec![LoanPathStep::RecordField(1)],
            mode: ParameterMode::In,
        })]
    );
    for declaration in [
        "fn bad(inout bytes Bytes) -> inout bytes Bytes effects [] { bytes }",
        "word bad [inout Text -- inout arg0 Text] effects [] {}",
        "word bad [inout Bytes -- inout arg0 Bytes] effects [] {}",
        "word bad generic [T] where [T Copy] [T inout Text -- T inout arg1 Text] effects [] {}",
    ] {
        assert!(compile(&format!("{declaration} fn main() effects [] {{}}")).is_err());
    }
}

#[test]
fn lexical_octet_scopes_remain_admitted_but_not_returnable() {
    compile(
        r#"fn main() -> i64 effects [allocation trap] {
        "abc" let text text 0 2 text.slice.with { text.len }
    }"#,
    )
    .unwrap();
    assert!(
        compile(
            r#"fn leak(in text Text) -> in text Text effects [trap] {
        text 0 2 text.slice.with {}
    } fn main() effects [] {}"#
        )
        .is_err()
    );
}

#[test]
fn standalone_root_membership_work_is_cumulative_without_path_storage() {
    let limits = Limits {
        max_steps: 30_000,
        ..Default::default()
    };
    let parameters = (0..384)
        .map(|input| format!("in p{input:03} Buffer<i64>"))
        .collect::<Vec<_>>()
        .join(", ");
    for (root, accepted) in [("p000", true), ("p383", false)] {
        let results = vec![format!("in {root} Buffer<i64>"); 64].join(", ");
        let source = format!("fn views({parameters}) -> ({results}) effects [] {{}}");
        let tokens = khan::lexer::lex(&source, &limits).unwrap();
        let parsed = khan::parser::parse_source(&tokens, &limits, PROFILE);
        if accepted {
            let parsed = parsed.unwrap();
            let Declaration::Function(function) = &parsed.declarations[0] else {
                panic!("function")
            };
            assert_eq!(function.result_loans.len(), 64);
            assert!(function.result_loans.iter().all(|loan| {
                matches!(loan, Some(ResultLoan { input: 0, path, .. }) if path.is_empty())
            }));
        } else {
            let error = parsed.unwrap_err();
            assert_eq!(error.code, "DT900");
        }
    }
}
