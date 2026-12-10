use khan::{
    Limits,
    ast::{Declaration, NodeKind, TypeExpr},
    check::LanguageProfile,
};

fn source() -> khan::ast::SourceProgram {
    let text = "record Box generic [T] where [T Copy] {value T} word box generic [T] where [T Copy] [T -- Box[T]] effects [] {record.new Box[T]}";
    let limits = Limits::default();
    khan::parser::parse_source(
        &khan::lexer::lex(text, &limits).unwrap(),
        &limits,
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap()
}

#[test]
fn raw_signature_cannot_reference_a_foreign_expression_arena() {
    let mut ast = source();
    let Declaration::GenericWord(word) = &mut ast.declarations[0] else {
        panic!()
    };
    word.outputs[0] = TypeExpr::Application(usize::MAX).into();
    assert!(khan::check::check_generic_templates(&ast, &Limits::default()).is_err());
}

#[test]
fn raw_application_constructor_and_argument_handles_are_validated() {
    let original = source();
    for mutation in 0..3 {
        let mut ast = original.clone();
        match mutation {
            0 => {
                ast.constructors.applications[0].target =
                    khan::constructors::ApplicationTarget::Nominal(usize::MAX)
            }
            1 => ast.constructors.applications[0].arguments.clear(),
            _ => ast.constructors.applications[0].arguments[0] = TypeExpr::Application(0),
        }
        assert!(khan::check::check_generic_templates(&ast, &Limits::default()).is_err());
    }
}

#[test]
fn raw_projection_cannot_forge_a_field_ordinal() {
    let mut ast = source();
    let Declaration::GenericWord(word) = &mut ast.declarations[0] else {
        panic!()
    };
    word.inputs = word.outputs.clone();
    word.outputs = vec![TypeExpr::Parameter(0).into()];
    let NodeKind::RecordNewExpr(expression) = word.body[0].kind else {
        panic!()
    };
    word.body[0].kind = NodeKind::RecordGetExpr {
        record_type: expression,
        field: usize::MAX,
    };
    assert_eq!(
        khan::check::check_generic_templates(&ast, &Limits::default())
            .err()
            .expect("invalid raw source must reject")
            .code,
        "G001"
    );
}

#[test]
fn raw_constructor_fields_cannot_use_an_unowned_binder() {
    let mut ast = source();
    ast.constructors.declarations[0].fields[0].expression = TypeExpr::Parameter(1);
    assert!(khan::check::check_generic_templates(&ast, &Limits::default()).is_err());
}

#[test]
fn low_constraint_budget_stops_universal_application_proof() {
    let ast = source();
    let error = khan::check::check_generic_templates(
        &ast,
        &Limits {
            max_steps: 5,
            ..Limits::default()
        },
    )
    .err()
    .expect("invalid raw source must reject");
    assert!(matches!(error.code, "DT900" | "I900"), "{error:?}");
}

#[test]
fn raw_source_profile_cannot_grant_constructor_metadata_to_other_profiles() {
    let text = "record Box generic [T] where [T Copy] {value T} record Holder generic [T] where [T Copy] {box Box[T]} word identity generic [T] where [T Copy] [T -- T] effects [] {}";
    let limits = Limits::default();
    let ast = khan::parser::parse_source(
        &khan::lexer::lex(text, &limits).unwrap(),
        &limits,
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    assert!(!ast.constructors.declarations.is_empty());
    assert!(!ast.constructors.applications.is_empty());
    khan::check::check_generic_templates(&ast, &limits).unwrap();
    for profile in [
        LanguageProfile::AnnotatedGenericsExperiment0,
        LanguageProfile::RowEffectsExperiment0,
        LanguageProfile::Legacy,
    ] {
        let mut changed = ast.clone();
        changed.profile = profile;
        let error = khan::check::check_generic_templates(&changed, &limits)
            .err()
            .expect("constructor metadata must require its own profile");
        assert_eq!(error.code, "DT001");
    }
}

#[test]
fn data_profile_deep_source_preserves_the_normal_host_stack() {
    let text = format!(
        "record P {{x i64}} fn main() effects [trap] {{trap {}1 record.new P drop{}}}",
        "while {false} {".repeat(255),
        "} ".repeat(255)
    );
    let limits = Limits {
        max_depth: 256,
        ..Limits::default()
    };
    let tokens = khan::lexer::lex(&text, &limits).unwrap();
    let parsed =
        khan::parser::parse_source(&tokens, &limits, LanguageProfile::DataTypesExperiment0)
            .unwrap();
    khan::check::check_generic_templates(&parsed, &limits).unwrap();
    let program = khan::ast::Program {
        controls: parsed.controls,
        types: parsed.types,
        type_origins: parsed.type_origins,
        functions: parsed
            .declarations
            .into_iter()
            .map(|d| match d {
                Declaration::Function(f) => f,
                _ => unreachable!(),
            })
            .collect(),
    };
    let result =
        khan::check::check_with_profile(program, &limits, LanguageProfile::DataTypesExperiment0);
    let direct_error = result.unwrap_err();
    assert!(
        matches!(direct_error.code, "O300" | "G900" | "I900"),
        "{direct_error}"
    );
    let error = khan::compile_with_profile(&text, &limits, LanguageProfile::DataTypesExperiment0)
        .unwrap_err();
    assert!(matches!(error.code, "O300" | "G900" | "I900"), "{error}");
}
