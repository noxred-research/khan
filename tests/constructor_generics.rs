use khan::{Limits, check::LanguageProfile};

const BOX: &str = "record Box generic [T] where [T Copy] {value T}";
const WORDS: &str = "word box generic [T] where [T Copy] [T -- Box[T]] effects [] {record.new Box[T]} word unbox generic [T] where [T Copy] [Box[T] -- T] effects [] {field.get Box[T] value}";

fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
}

#[test]
fn universal_constructor_and_projection_execute_for_distinct_arguments() {
    let source = format!(
        "{BOX} {WORDS} fn main() effects [trap host-io] {{41 generic.call box [i64] generic.call unbox [i64] 1 + println true generic.call box [bool] generic.call unbox [bool] println}}"
    );
    let checked = compile(&source).unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "42\ntrue\n"
    );
}

#[test]
fn nested_applications_are_universally_substituted() {
    let source = format!(
        "{BOX} {WORDS} word nested generic [T] where [T Copy] [T -- Box[Box[T]]] effects [] {{generic.call box [T] generic.call box [Box[T]]}} fn main() effects [trap host-io] {{7 generic.call nested [i64] generic.call unbox [Box[i64]] generic.call unbox [i64] println}}"
    );
    assert_eq!(
        khan::eval::execute(
            &compile(&source).unwrap(),
            "main",
            vec![],
            &Default::default()
        )
        .unwrap()
        .output,
        "7\n"
    );
}

#[test]
fn an_unused_constructor_body_cannot_strengthen_a_copy_binder() {
    let source = format!(
        "{BOX} word bad generic [T] where [T Copy] [Box[T] -- T] effects [] {{field.get Box[T] value dup +}} fn main() effects [] {{}}"
    );
    let error = compile(&source).unwrap_err();
    assert_eq!(error.code, "G002");
    assert!(error.message.contains("template bad"));
}

#[test]
fn constructor_does_not_inherit_numeric_capability() {
    let source = format!(
        "{BOX} word bad generic [T] where [T Numeric] [Box[T] -- Box[T]] effects [] {{dup +}} fn main() effects [] {{}}"
    );
    assert_eq!(compile(&source).unwrap_err().code, "E0205");
}

#[test]
fn distinct_rigid_arguments_cannot_be_equated_by_projection() {
    let source = format!(
        "{BOX} word bad generic [T U] where [T Copy U Copy] [Box[T] -- U] effects [] {{field.get Box[T] value}} fn main() effects [] {{}}"
    );
    assert_eq!(compile(&source).unwrap_err().code, "G002");
}

#[test]
fn unused_body_must_prove_declared_constructor_bounds() {
    let source = "record Number generic [T] where [T Numeric] {value T} word bad generic [T] where [T Copy] [T -- Number[T]] effects [] {record.new Number[T]} fn main() effects [] {}";
    assert_eq!(compile(source).unwrap_err().code, "G002");
}

#[test]
fn ordered_pair_fields_preserve_two_universal_arguments() {
    let source = "record Pair generic [T U] where [T Copy U Copy] {first T, second U} word pair generic [T U] where [T Copy U Copy] [T U -- Pair[T U]] effects [] {record.new Pair[T U]} word first generic [T U] where [T Copy U Copy] [Pair[T U] -- T] effects [] {field.get Pair[T U] first} fn main() effects [trap host-io] {9 true generic.call pair [i64 bool] generic.call first [i64 bool] println}";
    assert_eq!(
        khan::eval::execute(
            &compile(source).unwrap(),
            "main",
            vec![],
            &Default::default()
        )
        .unwrap()
        .output,
        "9\n"
    );
}

#[test]
fn phantom_arguments_remain_nominal_in_universal_results() {
    let source = "record Tag generic [T] where [T Copy] {} word bad generic [T U] where [T Copy U Copy] [Tag[T] -- Tag[U]] effects [] {} fn main() effects [] {}";
    assert_eq!(compile(source).unwrap_err().code, "G002");
}

#[test]
fn application_argument_order_cannot_be_erased_by_equal_bounds() {
    let source = "record Pair generic [T U] where [T Copy U Copy] {first T,second U} word bad generic [T U] where [T Copy U Copy] [Pair[T U] -- Pair[U T]] effects [] {} fn main() effects [] {}";
    assert_eq!(compile(source).unwrap_err().code, "G002");
}

#[test]
fn template_validation_executes_without_any_ground_call() {
    let source = format!("{BOX} {WORDS} fn main() effects [] {{}}");
    let limits = Limits::default();
    let tokens = khan::lexer::lex(&source, &limits).unwrap();
    let parsed =
        khan::parser::parse_source(&tokens, &limits, LanguageProfile::DataTypesExperiment0)
            .unwrap();
    let proof = khan::check::check_generic_templates(&parsed, &limits).unwrap();
    assert_eq!(proof.declaration_id("box"), Some(0));
    assert_eq!(proof.declaration_id("unbox"), Some(1));
    assert_eq!(parsed.types.types.len(), 6);
}

#[test]
fn invalid_application_after_trap_is_still_checked() {
    let source = "record Number generic [T] where [T Numeric] {value T} word bad generic [T] where [T Copy] [T -- T] effects [trap] {trap record.new Number[T]} fn main() effects [] {}";
    let error = compile(source).unwrap_err();
    assert!(matches!(error.code, "G002" | "E0205"), "{error:?}");
}

#[test]
fn ground_helper_result_decomposes_against_a_symbolic_application() {
    let source = format!(
        "{BOX} {WORDS} fn concrete()->Box[i64] effects [] {{12 record.new Box[i64]}} word read generic [T] where [T Copy] [T -- i64] effects [] {{drop concrete generic.call unbox [i64]}} fn main() effects [trap host-io] {{true generic.call read [bool] println}}"
    );
    assert_eq!(
        khan::eval::execute(
            &compile(&source).unwrap(),
            "main",
            vec![],
            &Default::default()
        )
        .unwrap()
        .output,
        "12\n"
    );
}

#[test]
fn symbolic_nested_field_is_substituted_without_sampling() {
    let source = format!(
        "{BOX} {WORDS} record Outer generic [T] where [T Copy] {{inner Box[T]}} word outer generic [T] where [T Copy] [T -- Outer[T]] effects [] {{generic.call box [T] record.new Outer[T]}} word read generic [T] where [T Copy] [Outer[T] -- T] effects [] {{field.get Outer[T] inner generic.call unbox [T]}} fn main() effects [trap host-io] {{true generic.call outer [bool] generic.call read [bool] println}}"
    );
    assert_eq!(
        khan::eval::execute(
            &compile(&source).unwrap(),
            "main",
            vec![],
            &Default::default()
        )
        .unwrap()
        .output,
        "true\n"
    );
}

#[test]
fn repeated_application_children_share_one_ground_instance() {
    let source = format!(
        "{BOX} {WORDS} record Pair generic [T U] where [T Copy U Copy] {{first T,second U}} word dag generic [T] where [T Copy] [T -- Pair[Box[T] Box[T]]] effects [] {{generic.call box [T] dup record.new Pair[Box[T] Box[T]]}} fn main() effects [trap host-io] {{true generic.call dag [bool] field.get Pair[Box[bool] Box[bool]] first generic.call unbox [bool] println}}"
    );
    let checked = compile(&source).unwrap();
    assert_eq!(checked.type_context().len(), 8);
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "true\n"
    );
}
