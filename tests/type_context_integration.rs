use khan::ast::Type;

#[test]
fn checked_lowered_and_cloned_certificates_preserve_context_identity() {
    let checked = khan::compile("fn main()->i64{42}").unwrap();
    let integer = checked.type_context().primitive(Type::I64).unwrap();
    let lowered = khan::kir::lower(&checked).unwrap();
    assert!(lowered.type_context().capabilities(&integer).unwrap().copy);
    let cloned = checked.clone();
    assert!(cloned.type_context().capabilities(&integer).is_ok());
    let lowered_clone = lowered.clone();
    assert!(lowered_clone.type_context().capabilities(&integer).is_ok());
    assert_eq!(checked.type_context().len(), 6);
}

#[test]
fn rechecking_raw_ir_or_ast_creates_a_fresh_context_without_changing_semantics() {
    let checked = khan::compile("fn main()->i64{42}").unwrap();
    let integer = checked.type_context().primitive(Type::I64).unwrap();
    let lowered = khan::kir::lower(&checked).unwrap();
    let reverified =
        khan::kir::verify(lowered.clone().into_program(), &Default::default()).unwrap();
    assert_eq!(lowered, reverified);
    assert_eq!(lowered.type_context(), reverified.type_context());
    assert!(reverified.type_context().capabilities(&integer).is_err());
    assert_eq!(
        lowered.type_context().canonical_hash(&integer).unwrap(),
        reverified
            .type_context()
            .canonical_hash(&reverified.type_context().primitive(Type::I64).unwrap())
            .unwrap()
    );
    let rechecked =
        khan::check::check(checked.clone().into_program(), &Default::default()).unwrap();
    // Consuming the AST deliberately discards its source witness. Compare the
    // semantic views, while preserving that independent authority distinction.
    assert_eq!(checked.program(), rechecked.program());
    assert_eq!(checked.signatures(), rechecked.signatures());
    assert_eq!(lowered, khan::kir::lower(&rechecked).unwrap());
    assert!(rechecked.type_context().capabilities(&integer).is_err());
}

#[test]
fn retained_contexts_outlive_their_program_and_foreign_ids_are_rejected() {
    let (context, integer) = {
        let checked = khan::compile("fn main(){}").unwrap();
        (
            checked.type_context().clone(),
            checked.type_context().primitive(Type::I64).unwrap(),
        )
    };
    assert!(context.capabilities(&integer).unwrap().integer);
    let independently_checked = khan::compile("fn main(){}").unwrap();
    assert!(
        independently_checked
            .type_context()
            .capabilities(&integer)
            .is_err()
    );
}

#[test]
fn primitive_properties_and_stable_tags_preserve_the_legacy_closed_universe() {
    for (ty, copy, numeric, integer, tag) in [
        (Type::I64, true, true, true, 0),
        (Type::I32, true, true, true, 1),
        (Type::Bool, true, false, false, 2),
        (Type::F32, true, true, false, 3),
        (Type::F64, true, true, false, 4),
        (Type::BufferI64, false, false, false, 5),
    ] {
        let caps = ty.capabilities();
        assert_eq!(caps.copy, copy);
        assert_eq!(ty.is_copy(), copy);
        assert_eq!(ty.is_numeric(), numeric);
        assert_eq!(ty.is_integer(), integer);
        assert_eq!(ty.is_scalar(), copy);
        assert_eq!(khan::type_context::primitive_tag(ty), Some(tag));
        assert!(caps.transfer && caps.share);
        assert_eq!(
            khan::kir::BinaryOp::Eq.output(ty),
            copy.then_some(Type::Bool)
        );
    }
}

#[test]
fn resource_inputs_and_allocations_derive_capabilities_from_the_sealed_context() {
    let checked = khan::compile(
        "fn consume(take b Buffer<i64>){} fn read(in b Buffer<i64>)->i64{b buffer.len} fn main(){2 buffer.new let b b read drop b consume}",
    )
    .unwrap();
    let buffer = checked.type_context().primitive(Type::BufferI64).unwrap();
    let caps = checked.type_context().capabilities(&buffer).unwrap();
    assert!(!caps.copy);
    let expected = khan::ownership::Capabilities {
        transfer: caps.transfer,
        share: caps.share,
    };
    for function in ["consume", "read"] {
        let inputs = checked.resource_ir().functions()[function]
            .certificate()
            .inputs();
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].capabilities, expected);
    }
    let allocations: Vec<_> = checked.resource_ir().functions()["main"]
        .certificate()
        .program()
        .blocks
        .iter()
        .flat_map(|block| &block.operations)
        .filter_map(|op| match op {
            khan::ownership::Op::Allocate { capabilities, .. } => Some(*capabilities),
            _ => None,
        })
        .collect();
    assert_eq!(allocations, vec![expected]);
}

#[test]
fn copy_generic_and_modes_preserve_scalar_admission_and_buffer_rejection() {
    let source = "word duplicate generic [T] where [T Copy] [T -- T T] effects []{dup} fn main() effects [host-io trap]{17i32 generic.call duplicate [i32] println println}";
    let checked = khan::compile_with_profile(
        source,
        &Default::default(),
        khan::check::LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "17\n17\n"
    );
    let buffer = "word duplicate generic [T] where [T Copy] [T -- T T] effects []{dup} fn main() effects [allocation trap]{1 buffer.new generic.call duplicate [Buffer<i64>] drop drop}";
    assert_eq!(
        khan::compile_with_profile(
            buffer,
            &Default::default(),
            khan::check::LanguageProfile::AnnotatedGenericsExperiment0,
        )
        .unwrap_err()
        .code,
        "G002"
    );
    for source in ["fn bad(b Buffer<i64>){}", "fn bad(in x i64){}"] {
        assert_eq!(khan::compile(source).unwrap_err().code, "E0106");
    }
    for (source, invalid_mode) in [
        (
            "fn consume(take b Buffer<i64>){}",
            khan::ast::ParameterMode::Copy,
        ),
        ("fn consume(x i64){}", khan::ast::ParameterMode::In),
    ] {
        let checked = khan::compile(source).unwrap();
        let mut raw_ast = checked.clone().into_program();
        raw_ast.functions[0].params[0].mode = invalid_mode;
        assert_eq!(
            khan::check::check(raw_ast, &Default::default())
                .unwrap_err()
                .code,
            "E0209"
        );
        let mut raw_ir = khan::kir::lower(&checked).unwrap().into_program();
        raw_ir.functions[0].input_modes[0] = invalid_mode;
        assert_eq!(
            khan::kir::verify(raw_ir, &Default::default())
                .unwrap_err()
                .code,
            "K006"
        );
    }
}

fn shared_descriptor_families(payload: usize) -> [khan::type_context::TypeDefinition; 8] {
    use khan::type_context::TypeDefinition::*;
    [
        LocalShared { payload },
        LocalWeak { payload },
        AtomicShared { payload },
        AtomicWeak { payload },
        LocalUpgrade { payload },
        AtomicUpgrade { payload },
        LocalUnwrap { payload },
        AtomicUnwrap { payload },
    ]
}

#[test]
fn valid_raw_shared_families_never_gain_source_kir_or_effect_authority() {
    use khan::check::LanguageProfile::*;
    use khan::type_context::{Field, NominalIdentity, TypeContext, TypeDefinition};
    let checked = khan::compile("fn main()->i64{42}").unwrap();
    let lowered = khan::kir::lower(&checked).unwrap();
    let primitive_hash = checked.type_context().hash_of(Type::I64).unwrap();
    for definition in shared_descriptor_families(0) {
        for wrapped in [false, true] {
            let mut table = checked.program().types.clone();
            table.types.push(definition.clone());
            if wrapped {
                table.types.push(TypeDefinition::Record {
                    identity: NominalIdentity {
                        source_digest: [41; 32],
                        declaration: "Wrapper".into(),
                        arguments: vec![6],
                    },
                    fields: vec![Field {
                        name: "handle".into(),
                        ty: 6,
                    }],
                });
            }
            let context = TypeContext::validate(&table, &Default::default()).unwrap();
            assert!(context.has_shared_descriptors());
            assert_eq!(context.hash_of(Type::I64).unwrap(), primitive_hash);
            assert!(!context.capabilities_of(Type::Defined(6)).unwrap().copy);
            assert!(context.hash_of(Type::Defined(6)).is_ok());
            let mut ast = checked.clone().into_program();
            ast.types = table.clone();
            assert_eq!(
                khan::effects::analyze_source(&ast, &Default::default())
                    .unwrap_err()
                    .code,
                "EF003"
            );
            for profile in [
                Legacy,
                RowEffectsExperiment0,
                AnnotatedGenericsExperiment0,
                DataTypesExperiment0,
                TextBytesExperiment0,
                ActiveVariantsExperiment0,
                TextVariantsExperiment0,
                TextViewsExperiment0,
                TextViewsVariantsExperiment0,
                ReturnedLoansExperiment0,
            ] {
                let error =
                    khan::check::check_with_profile(ast.clone(), &Default::default(), profile)
                        .unwrap_err();
                assert_eq!(error.code, "DT001", "{definition:?} {profile:?}");
                let mut ir = lowered.clone().into_program();
                ir.types = table.clone();
                ir.profile = profile;
                assert_eq!(
                    khan::effects::analyze_kir(&ir, &Default::default(), &Default::default())
                        .unwrap_err()
                        .code,
                    "EF003"
                );
                let error = khan::kir::verify(ir, &Default::default()).unwrap_err();
                assert_eq!(error.code, "K006");
            }
            let catalogue = khan::constructors::Catalogue::default();
            assert_eq!(
                catalogue
                    .validate(&table, &Default::default())
                    .unwrap_err()
                    .code,
                "DT001"
            );
            let integer = context.primitive(Type::I64).unwrap();
            assert_eq!(
                khan::returned_loan_identity::encode(
                    &context,
                    std::slice::from_ref(&integer),
                    &[khan::ast::ParameterMode::Copy],
                    std::slice::from_ref(&integer),
                    &[None],
                    4096,
                )
                .unwrap_err(),
                khan::returned_loan_identity::ContractError::UnsupportedFamily
            );
        }
    }
}

#[test]
fn recursive_raw_shared_nominal_cannot_enter_executable_certificates() {
    use khan::type_context::{Field, NominalIdentity, TypeContext, TypeDefinition};
    let checked = khan::compile("fn main()->i64{42}").unwrap();
    let mut ast = checked.clone().into_program();
    ast.types.types.extend([
        TypeDefinition::Record {
            identity: NominalIdentity {
                source_digest: [42; 32],
                declaration: "Node".into(),
                arguments: vec![],
            },
            fields: vec![Field {
                name: "next".into(),
                ty: 7,
            }],
        },
        TypeDefinition::LocalShared { payload: 6 },
    ]);
    let raw_context = TypeContext::validate(&ast.types, &Default::default()).unwrap();
    assert!(raw_context.hash_of(Type::Defined(6)).is_ok());
    assert!(
        !raw_context
            .capabilities_of(Type::Defined(6))
            .unwrap()
            .transfer
    );
    let mut ir = khan::kir::lower(&checked).unwrap().into_program();
    ir.types = ast.types.clone();
    ir.profile = khan::check::LanguageProfile::DataTypesExperiment0;
    assert_eq!(
        khan::kir::verify(ir, &Default::default()).unwrap_err().code,
        "K006"
    );
    assert_eq!(
        khan::check::check_with_profile(
            ast,
            &Default::default(),
            khan::check::LanguageProfile::DataTypesExperiment0,
        )
        .unwrap_err()
        .code,
        "DT001"
    );
}

#[test]
fn unused_shared_families_cannot_enter_generic_template_or_specialization_authority() {
    let limits = khan::Limits::default();
    let text = "word id generic [T] where [T Copy] [T -- T] effects []{} fn main() effects []{1 generic.call id [i64] drop}";
    let tokens = khan::lexer::lex(text, &limits).unwrap();
    let parsed = khan::parser::parse_source(
        &tokens,
        &limits,
        khan::check::LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    for definition in shared_descriptor_families(0) {
        let mut source = parsed.clone();
        source.types.types.push(definition);
        let error = khan::check::check_generic_templates(&source, &limits)
            .err()
            .unwrap();
        assert_eq!(error.code, "DT001");
        let mut catalogue = source.constructors.clone();
        let before = source.types.clone();
        assert_eq!(
            catalogue
                .ground(
                    khan::ast::TypeExpr::Ground(Type::Defined(6)),
                    None,
                    &mut source.types,
                    &limits,
                    Default::default(),
                )
                .unwrap_err()
                .code,
            "DT001"
        );
        assert_eq!(source.types, before);
    }
}
