use khan::{
    Limits,
    ast::*,
    check::{self, LanguageProfile},
};

fn parse(source: &str) -> Result<SourceProgram, khan::Diagnostic> {
    let l = Limits::default();
    khan::parser::parse_source(
        &khan::lexer::lex(source, &l)?,
        &l,
        LanguageProfile::AnnotatedGenericsExperiment0,
    )
}
fn valid(source: &str) -> Result<(), khan::Diagnostic> {
    let source = parse(source)?;
    check::check_generic_templates(&source, &Limits::default()).map(|_| ())
}

#[test]
fn unused_templates_are_rigidly_checked_without_sampling() {
    valid("word duplicate generic [T] where [T Copy] [T -- T T] effects [] {dup}").unwrap();
    valid("word sum generic [T] where [T Numeric] [T T -- T] effects [] {+}").unwrap();
    valid("word swap_types generic [T U] where [T Copy U Copy] [T U -- U T] effects [] {swap}")
        .unwrap();
    assert!(valid("word bad generic [T] where [T Copy] [T T -- T] effects [] {+}").is_err());
    assert!(valid("word bad generic [T] where [T Numeric] [T -- T] effects [] {1 +}").is_err());
    assert!(
        valid("word bad generic [T U] where [T Numeric U Numeric] [T U -- T] effects [] {+}")
            .is_err()
    );
}

#[test]
fn parser_keeps_template_scope_and_explicit_calls() {
    let source=parse("word copy generic [T] where [T Copy] [T -- T T] effects [] {dup} fn main() effects [] {1 generic.call copy [i64] drop drop}").unwrap();
    assert_eq!(source.declarations.len(), 2);
    let Declaration::GenericWord(word) = &source.declarations[0] else {
        panic!()
    };
    assert_eq!(word.inputs, [TypeExpr::Parameter(0).into()]);
    assert_eq!(
        word.binders[0].bounds,
        khan::ast::CapabilitySet::single(TypeConstraint::Copy)
    );
    assert!(
        khan::compile("word copy generic [T] where [T Copy] [T -- T T] effects [] {dup}").is_err()
    );
    assert!(parse("word bad generic [T T] where [T Copy] [T -- T] effects [] {}").is_err());
    assert!(parse("word bad generic [T] where [T Unknown] [T -- T] effects [] {}").is_err());
    assert!(parse("word bad generic [T] where [T Copy] [U -- T] effects [] {}").is_err());
    assert!(parse("fn f() effects [] {generic.call copy [T]}").is_err());
}

#[test]
fn forwarded_binders_keep_identity_and_prove_callee_bounds() {
    valid("word copy generic [T] where [T Copy] [T -- T T] effects [] {dup} word twice generic [U] where [U Copy] [U -- U U] effects [] {generic.call copy [U]}").unwrap();
    assert!(valid("word sum generic [T] where [T Numeric] [T T -- T] effects [] {+} word bad generic [U] where [U Copy] [U U -- U] effects [] {generic.call sum [U]}").is_err());
    assert!(valid("word identity generic [T] where [T Copy] [T -- T] effects [] {} word bad generic [U] where [U Copy] [U -- U] effects [] {identity}").is_err());
}

#[test]
fn template_effects_cover_the_whole_bound_domain_and_unused_bodies() {
    let source =
        parse("word divide generic [T] where [T Numeric] [T T -- T] effects [trap] {/}").unwrap();
    let checked = check::check_generic_templates(&source, &Limits::default()).unwrap();
    assert_eq!(checked.declaration_id("divide"), Some(0));
    assert!(
        checked
            .required_effects("divide")
            .unwrap()
            .contains(khan::effects::Effect::Trap)
    );
    assert!(valid("word bad generic [T] where [T Numeric] [T T -- T] effects [] {/}").is_err());
    assert!(valid("word bad generic [T] where [T Copy] [T --] effects [] {println}").is_err());
    valid("word f generic [T] where [T Integer] [T -- i64] effects [] {i64.cast}").unwrap();
}

#[test]
fn constructed_binders_affine_types_and_ambiguous_helper_interfaces_fail_closed() {
    let mut source = parse("word id generic [T] where [T Copy] [T -- T] effects [] {}").unwrap();
    let Declaration::GenericWord(word) = &mut source.declarations[0] else {
        panic!()
    };
    word.outputs[0] = TypeExpr::Parameter(1).into();
    assert!(check::check_generic_templates(&source, &Limits::default()).is_err());
    assert!(
        valid(
            "word bad generic [T] where [T Copy] [Buffer<i64> T -- T] effects [] {swap buffer.drop}"
        )
        .is_err()
    );
    assert!(valid("word bad generic [T] where [T Copy] [T -- T] effects [allocation trap] {1 buffer.new buffer.drop}").is_err());
    assert!(
        valid(
            "word copy infer {dup} word f generic [T] where [T Copy] [T -- T T] effects [] {copy}"
        )
        .is_err()
    );
}

#[test]
fn rigid_control_flow_dead_values_and_recursive_effects_use_the_same_rules() {
    valid(
        "word choose generic [T] where [T Copy] [T bool -- T] effects [trap] {if {trap} else {}}",
    )
    .unwrap();
    valid("word fail generic [T] where [T Copy] [-- T] effects [trap] {trap +}").unwrap();
    assert!(
        valid("word bad generic [T] where [T Copy] [-- T] effects [trap] {trap 1 true +}").is_err()
    );
    assert!(
        valid("word bad generic [T] where [T Copy] [T bool -- T] effects [] {if {} else {drop 1}}")
            .is_err()
    );
    valid("word repeat generic [T] where [T Copy] [T -- T] effects [nontermination-possible] {generic.call repeat [T]}").unwrap();
    assert!(
        valid(
            "word repeat generic [T] where [T Copy] [T -- T] effects [] {generic.call repeat [T]}"
        )
        .is_err()
    );
    valid(
        "word fail generic [T] where [T Copy] [T -- T] effects [trap] {trap generic.call fail [T]}",
    )
    .unwrap();
}

#[test]
fn template_budgets_and_larger_completed_judgments_are_deterministic() {
    let source = parse("word copy generic [T] where [T Copy] [T -- T T] effects [] {dup}").unwrap();
    let normal = check::check_generic_templates(&source, &Limits::default()).unwrap();
    let raised = check::check_generic_templates(
        &source,
        &Limits {
            max_steps: 10_000_000,
            ..Limits::default()
        },
    )
    .unwrap();
    assert_eq!(normal.declaration_id("copy"), raised.declaration_id("copy"));
    assert_eq!(
        normal.required_effects("copy"),
        raised.required_effects("copy")
    );
    assert!(
        check::check_generic_templates(
            &source,
            &Limits {
                max_steps: 1,
                ..Limits::default()
            }
        )
        .is_err()
    );
    assert!(parse("word many generic [A B C D E F G H I] where [A Copy B Copy C Copy D Copy E Copy F Copy G Copy H Copy I Copy] [--] effects [] {}").is_err());
}

#[test]
fn concrete_helpers_are_checked_against_their_actual_declaration_shape() {
    let mut source=parse("fn identity(x i64) -> i64 effects [] {x} word f generic [T] where [T Copy] [T -- T i64] effects [] {1 identity}").unwrap();
    let Declaration::Function(helper) = &mut source.declarations[0] else {
        panic!()
    };
    helper.params[0].ty = Type::F32.into();
    assert!(check::check_generic_templates(&source, &Limits::default()).is_err());
}
