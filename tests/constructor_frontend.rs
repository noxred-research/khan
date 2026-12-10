use khan::{Limits, check::LanguageProfile, lexer, parser};

#[test]
fn generic_record_and_symbolic_operations_are_real_source_syntax() {
    let source = "record Box generic [T] where [T Copy] { value T }\nword box generic [T] where [T Copy] [T -- Box[T]] effects [] { record.new Box[T] }\nword unbox generic [T] where [T Copy] [Box[T] -- T] effects [] { field.get Box[T] value }\nfn main() effects [] { 41 generic.call box [i64] generic.call unbox [i64] drop }";
    let tokens = lexer::lex(source, &Limits::default()).unwrap();
    let parsed = parser::parse_source(
        &tokens,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    );
    assert!(
        parsed.is_ok(),
        "generic constructor source rejected: {parsed:?}"
    );
}

fn parse(source: &str) -> Result<khan::ast::SourceProgram, khan::Diagnostic> {
    let limits = Limits::default();
    let tokens = lexer::lex(source, &limits)?;
    parser::parse_source_with_identity(
        &tokens,
        &limits,
        LanguageProfile::DataTypesExperiment0,
        khan::digest::sha256_bytes(source.as_bytes()),
    )
}

#[test]
fn nested_applications_intern_ground_records_and_preserve_argument_order() {
    use khan::{ast::Type, type_context::TypeDefinition};
    let source = "record Box generic [T] where [T Copy] { value T } fn main() effects [] { 1 record.new Box[i64] record.new Box[Box[i64]] drop 2 record.new Box[i64] drop }";
    let parsed = parse(source).unwrap();
    assert_eq!(parsed.constructors.declarations.len(), 1);
    assert_eq!(parsed.constructors.instances.len(), 2);
    assert_eq!(parsed.types.types.len(), 8);
    let TypeDefinition::Record { identity, fields } = &parsed.types.types[6] else {
        panic!()
    };
    assert_eq!(identity.arguments, vec![0]);
    assert_eq!(fields[0].ty, 0);
    let TypeDefinition::Record { identity, fields } = &parsed.types.types[7] else {
        panic!()
    };
    assert_eq!(identity.arguments, vec![6]);
    assert_eq!(fields[0].ty, 6);
    assert_eq!(parsed.constructors.instances[1].ty, Type::Defined(7));
    assert!(
        parsed.type_origins.is_empty(),
        "instances must not fabricate source declaration origins"
    );
}

#[test]
fn mixed_zero_arity_forward_record_keeps_its_original_ordinal() {
    use khan::{ast::Type, type_context::TypeDefinition};
    let parsed=parse("record First { next Box[i64] } record Box generic [T] where [T Copy] { value T } fn main() effects [] { 3 record.new Box[i64] record.new First drop }").unwrap();
    assert_eq!(parsed.type_origins.len(), 1);
    assert_eq!(parsed.type_origins[0].name, "First");
    assert_eq!(parsed.type_origins[0].ty, Type::Defined(6));
    let TypeDefinition::Record { fields, .. } = &parsed.types.types[6] else {
        panic!()
    };
    assert_eq!(fields[0].ty, 7);
}

#[test]
fn unused_constructor_fields_prove_bounds_and_reject_recursive_layouts() {
    for (source, code) in [
        (
            "record N generic [T] where [T Numeric] { value T } record B generic [T] where [T Copy] { value N[T] } fn main() effects [] {}",
            "G002",
        ),
        (
            "record R generic [T] where [T Copy] { value R[T] } fn main() effects [] {}",
            "DT001",
        ),
        (
            "record A generic [T] where [T Copy] { value B[T] } record B generic [T] where [T Copy] { value A[T] } fn main() effects [] {}",
            "DT001",
        ),
        (
            "record B generic [T] where [T Copy] { value T } fn main() effects [] {record.new B[Buffer<i64>]}",
            "G002",
        ),
    ] {
        assert_eq!(parse(source).unwrap_err().code, code, "{source}");
    }
}

#[test]
fn constructor_arity_names_and_standalone_visibility_are_checked() {
    for source in [
        "record B generic [T] where [T Copy] { value T } fn main(x B) effects [] {}",
        "record B generic [T] where [T Copy] { value T } fn main(x B[]) effects [] {}",
        "record B generic [T] where [T Copy] { value T } fn main(x B[i64 bool]) effects [] {}",
        "record B generic [T] where [T Copy] { value T } fn main(x i64[bool]) effects [] {}",
        "record B generic [T] where [T Copy] { pub value T } fn main() effects [] {}",
        "record B generic [T] where [T Copy] { value T } pub fn main() effects [] {}",
        "record B generic [B] where [B Copy] { value B } fn main() effects [] {}",
        "record B generic [T] where [T Copy] { value T } word f generic [B] where [B Copy] [B -- B] effects [] {}",
    ] {
        assert!(parse(source).is_err(), "accepted invalid source {source}");
    }
}

#[test]
fn old_profiles_do_not_admit_the_new_constructor_grammar() {
    let source = "record Box generic [T] where [T Copy] { value T } fn main() {}";
    for profile in [
        LanguageProfile::Legacy,
        LanguageProfile::RowEffectsExperiment0,
        LanguageProfile::AnnotatedGenericsExperiment0,
    ] {
        let tokens = lexer::lex(source, &Limits::default()).unwrap();
        assert!(parser::parse_source(&tokens, &Limits::default(), profile).is_err());
    }
}

#[test]
fn shared_application_dag_elaboration_visits_unique_nodes() {
    use khan::ast::{Type, TypeExpr};
    let mut parsed =
        parse("record Pair generic [T U] where [T Copy U Copy] {} fn main() effects [] {}")
            .unwrap();
    let limits = Limits::default();
    let mut expression = TypeExpr::Ground(Type::I64);
    for _ in 0..60 {
        expression = parsed
            .constructors
            .application(
                0,
                vec![expression, expression],
                khan::Span::default(),
                &limits,
            )
            .unwrap();
    }
    let before = parsed.constructors.construction_work();
    let ty = parsed
        .constructors
        .ground(
            expression,
            None,
            &mut parsed.types,
            &limits,
            khan::Span::default(),
        )
        .unwrap();
    let work = parsed.constructors.construction_work() - before;
    assert!(
        work < 1000,
        "shared 60-level DAG expanded instead of interned: {work} visits"
    );
    assert_eq!(ty, Type::Defined(65));
    assert_eq!(parsed.constructors.instances.len(), 60);
    parsed
        .constructors
        .validate_instances(&parsed.types, &limits)
        .unwrap();
}

#[test]
fn raw_application_and_instance_mutations_cannot_grant_ground_authority() {
    use khan::ast::{Type, TypeExpr};
    let parsed=parse("record Box generic [T] where [T Copy] { value T } fn main() effects [] { 1 record.new Box[i64] drop }").unwrap();
    for mutation in 0..8 {
        let mut broken = parsed.clone();
        match mutation {
            0 => broken.constructors.applications[0].arguments[0] = TypeExpr::Application(0),
            1 => {
                broken.constructors.applications[0].arguments[0] =
                    TypeExpr::Ground(Type::Defined(usize::MAX))
            }
            2 => broken.constructors.applications[0].arguments[0] = TypeExpr::Parameter(255),
            3 => broken.constructors.instances[0].arguments[0] = Type::Bool,
            4 => {
                broken.constructors.declarations[0].fields[0].expression =
                    TypeExpr::Ground(Type::Bool)
            }
            5 => broken
                .constructors
                .instances
                .push(broken.constructors.instances[0].clone()),
            6 => broken.constructors.instances.clear(),
            7 => broken.constructors.instances[0].arguments[0] = Type::Defined(0),
            _ => unreachable!(),
        }
        assert!(
            broken
                .constructors
                .validate_instances(&broken.types, &Limits::default())
                .is_err(),
            "mutation {mutation} accepted"
        );
    }
}

#[test]
fn changed_raw_field_cannot_reuse_a_ground_interner_entry() {
    use khan::ast::{Type, TypeExpr};
    let mut parsed=parse("record Box generic [T] where [T Copy] { value T } fn main() effects [] { 1 record.new Box[i64] drop }").unwrap();
    parsed.constructors.declarations[0].fields[0].expression = TypeExpr::Ground(Type::Bool);
    assert!(
        parsed
            .constructors
            .ground(
                TypeExpr::Application(0),
                None,
                &mut parsed.types,
                &Limits::default(),
                khan::Span::default()
            )
            .is_err()
    );
}

#[test]
fn failed_admission_does_not_append_an_application_and_repeated_work_is_bounded() {
    use khan::ast::{Type, TypeExpr};
    let mut parsed =
        parse("record Box generic [T] where [T Copy] {} fn main() effects [] {}").unwrap();
    let tiny = Limits {
        max_steps: 0,
        ..Limits::default()
    };
    assert_eq!(
        parsed
            .constructors
            .application(
                0,
                vec![TypeExpr::Ground(Type::I64)],
                khan::Span::default(),
                &tiny
            )
            .unwrap_err()
            .code,
        "DT900"
    );
    assert!(parsed.constructors.applications.is_empty());
    let limits = Limits {
        max_steps: 100,
        ..Limits::default()
    };
    let expr = parsed
        .constructors
        .application(
            0,
            vec![TypeExpr::Ground(Type::I64)],
            khan::Span::default(),
            &limits,
        )
        .unwrap();
    let mut passed = 0;
    loop {
        match parsed.constructors.ground(
            expr,
            None,
            &mut parsed.types,
            &limits,
            khan::Span::default(),
        ) {
            Ok(_) => passed += 1,
            Err(e) => {
                assert_eq!(e.code, "DT900");
                break;
            }
        }
        assert!(
            passed < 100,
            "each grounding call reset the compilation work allowance"
        );
    }
    assert!(passed > 1);
}

#[test]
fn canonical_ground_hash_keeps_original_identity_and_ordered_arguments() {
    use khan::type_context::{TypeContext, TypeContextLimits, TypeDefinition};
    let source = "record Tag generic [T] where [T Copy] {} fn a(x Tag[i64]) effects [] {} fn b(x Tag[bool]) effects [] {}";
    let parsed = parse(source).unwrap();
    let context = TypeContext::validate(&parsed.types, &TypeContextLimits::default()).unwrap();
    let hash_a = context.hash_of(khan::ast::Type::Defined(6)).unwrap();
    let hash_b = context.hash_of(khan::ast::Type::Defined(7)).unwrap();
    assert_ne!(hash_a, hash_b);
    for definition in parsed.types.types.iter().skip(6) {
        let TypeDefinition::Record { identity, .. } = definition else {
            panic!()
        };
        assert_eq!(
            identity.source_digest,
            khan::digest::sha256_bytes(source.as_bytes())
        );
        assert_eq!(identity.declaration, "Tag");
    }
}

#[test]
fn mixed_forward_zero_arity_dependencies_are_filled_before_cached_validation() {
    let source = "record A { next B } record B { value i64 } record Tag generic [T] where [T Copy] {} fn main() effects [] { 1 record.new B record.new A drop }";
    assert!(
        parse(source).is_ok(),
        "forward ground records rejected: {:?}",
        parse(source)
    );
}

#[test]
fn original_record_depth_allowance_survives_constructor_parser_extension() {
    let source = format!(
        "record P {{x i64}} fn main() effects [trap] {{trap {}1 record.new P drop{}}}",
        "while {false} {".repeat(255),
        "} ".repeat(255)
    );
    let limits = Limits {
        max_depth: 256,
        ..Limits::default()
    };
    let tokens = lexer::lex(&source, &limits).unwrap();
    parser::parse_source(&tokens, &limits, LanguageProfile::DataTypesExperiment0).unwrap();
}

#[test]
fn constructor_nesting_is_iterative_and_preserves_the_declared_type_depth_limit() {
    for (depth, accepted) in [(128, true), (129, false)] {
        let annotation = format!("{}i64{}", "Box[".repeat(depth), "]".repeat(depth));
        let source = format!(
            "record Box generic [T] where [T Copy] {{ value T }} fn inspect(x {annotation}) effects [] {{}} "
        );
        let result = parse(&source);
        if accepted {
            assert!(result.is_ok(), "admitted type depth rejected: {result:?}");
        } else {
            assert_eq!(result.unwrap_err().code, "DT900");
        }
    }
}

#[test]
fn capability_query_matches_the_sealed_ground_context_and_rejects_cycles() {
    use khan::ast::Type;
    use khan::type_context::{
        Field, NominalIdentity, RawTypeTable, TypeContext, TypeContextLimits, TypeDefinition,
    };
    let mut table = RawTypeTable::legacy();
    table.types.push(TypeDefinition::OwnedText);
    table.types.push(TypeDefinition::Record {
        identity: NominalIdentity {
            source_digest: [4; 32],
            declaration: "Owned".into(),
            arguments: vec![],
        },
        fields: vec![Field {
            name: "value".into(),
            ty: 6,
        }],
    });
    let context = TypeContext::validate(&table, &TypeContextLimits::default()).unwrap();
    let catalogue = khan::constructors::Catalogue::default();
    for ty in [Type::Defined(6), Type::Defined(7)] {
        let (actual, work) = catalogue
            .capabilities_with_work(ty, &table, &Limits::default(), khan::Span::default())
            .unwrap();
        assert_eq!(actual, context.capabilities_of(ty).unwrap());
        assert!(work > 0);
    }
    let TypeDefinition::Record { fields, .. } = &mut table.types[7] else {
        panic!()
    };
    fields[0].ty = 7;
    assert!(
        catalogue
            .capabilities_with_work(
                Type::Defined(7),
                &table,
                &Limits::default(),
                khan::Span::default()
            )
            .is_err()
    );
}

#[test]
fn selected_parameter_grounding_rejects_noncanonical_and_missing_descriptors() {
    use khan::ast::{Type, TypeExpr};
    use khan::type_context::RawTypeTable;
    let limits = Limits::default();
    for selected in [Type::I64, Type::Bool] {
        let mut catalogue = khan::constructors::Catalogue::default();
        let mut table = RawTypeTable::legacy();
        assert_eq!(
            catalogue
                .ground(
                    TypeExpr::Parameter(0),
                    Some(&[selected]),
                    &mut table,
                    &limits,
                    khan::Span::default()
                )
                .unwrap(),
            selected
        );
    }
    let mut parsed = parse("record Box generic [T] where [T Copy] { value T } fn main() effects [] { 1 record.new Box[i64] drop }").unwrap();
    let selected = parsed.constructors.instances[0].ty;
    assert_eq!(
        parsed
            .constructors
            .ground(
                TypeExpr::Parameter(0),
                Some(&[selected]),
                &mut parsed.types,
                &limits,
                khan::Span::default()
            )
            .unwrap(),
        selected
    );
    for selected in [Type::Defined(0), Type::Defined(usize::MAX)] {
        let mut catalogue = khan::constructors::Catalogue::default();
        let mut table = RawTypeTable::legacy();
        assert!(
            catalogue
                .ground(
                    TypeExpr::Parameter(0),
                    Some(&[selected]),
                    &mut table,
                    &limits,
                    khan::Span::default()
                )
                .is_err(),
            "invalid selected ground type admitted: {selected:?}"
        );
        assert!(
            catalogue
                .ground(
                    TypeExpr::Ground(Type::I64),
                    Some(&[selected]),
                    &mut table,
                    &limits,
                    khan::Span::default()
                )
                .is_err(),
            "invalid unused substitution argument admitted: {selected:?}"
        );
    }
}
