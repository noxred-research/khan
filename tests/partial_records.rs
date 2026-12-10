use khan::{Limits, check::LanguageProfile};
fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
}
const PREFIX: &str = "record Pair {left Buffer<i64>,right Buffer<i64>,marker i64}";
#[test]
fn actual_source_take_init_replace_retains_parent() {
    let source = format!(
        "{PREFIX} fn main() effects [allocation trap] {{1 buffer.new 2 buffer.new 9 record.new Pair let p p field.take Pair left let extracted p field.get Pair marker drop extracted p field.init Pair left 3 buffer.new p field.replace Pair right p drop}}"
    );
    compile(&source).unwrap();
}
#[test]
fn actual_source_copy_take_requires_reinitialization() {
    compile(&format!("{PREFIX} fn main() effects [allocation trap] {{1 buffer.new 2 buffer.new 9 record.new Pair let p p field.take Pair marker drop 7 p field.init Pair marker p drop}}")).unwrap();
}
#[test]
fn actual_source_temporary_take_cleans_remaining_parent() {
    compile(&format!("{PREFIX} fn main() effects [allocation trap] {{1 buffer.new 2 buffer.new 9 record.new Pair field.take Pair left buffer.drop}}")).unwrap();
}
#[test]
fn missing_present_and_borrowed_paths_reject() {
    let cases = [
        (
            "p field.take Pair left buffer.drop p field.take Pair left buffer.drop",
            "O104",
        ),
        (
            "p field.take Pair marker drop p field.get Pair marker drop",
            "O104",
        ),
        ("1 buffer.new p field.init Pair left", "O103"),
        (
            "p field.take Pair right buffer.drop 1 buffer.new p field.replace Pair right",
            "O104",
        ),
        ("p field.take Pair left buffer.drop p pass drop", "O104"),
        (
            "p field.take Pair left buffer.drop p field.with Pair left in {buffer.len drop}",
            "O104",
        ),
        (
            "p field.with Pair left in {p field.take Pair left buffer.drop buffer.len drop}",
            "O101",
        ),
    ];
    for (body, code) in cases {
        let source = format!(
            "{PREFIX} fn pass(take x Pair)->Pair effects [] {{x}} fn main() effects [allocation trap] {{1 buffer.new 2 buffer.new 9 record.new Pair let p {body}}}"
        );
        let err = compile(&source).unwrap_err();
        assert!(
            err.code == code || (err.code == "E0300" && err.message.starts_with(code)),
            "{body}: {err:?}"
        );
    }
}
#[test]
fn temporary_installation_and_copy_parent_reject() {
    for source in [
        format!(
            "{PREFIX} fn main() effects [allocation trap] {{1 buffer.new 1 buffer.new 2 buffer.new 9 record.new Pair field.replace Pair left}}"
        ),
        "record R {x i64} fn main() effects [] {1 record.new R field.take R x drop}".into(),
        format!(
            "{PREFIX} fn bad(in p Pair) effects [] {{p field.take Pair marker drop}} fn main() effects [] {{}}"
        ),
        format!(
            "{PREFIX} fn bad(inout p Pair) effects [] {{p field.take Pair marker drop 1 p field.init Pair marker}} fn main() effects [] {{}}"
        ),
    ] {
        let err = compile(&source).unwrap_err();
        assert!(
            matches!(err.code, "DT002" | "O107")
                || (err.code == "E0300" && err.message.starts_with("O107")),
            "{source}: {err:?}"
        );
    }
}
#[test]
fn partial_field_type_is_checked_before_resource_transition() {
    let source = format!(
        "{PREFIX} fn main() effects [allocation trap] {{1 buffer.new 2 buffer.new 9 record.new Pair let p false p field.replace Pair marker}}"
    );
    assert_eq!(compile(&source).unwrap_err().code, "E0205");
}
#[test]
fn partial_spelling_is_an_ordinary_legacy_function_name() {
    khan::compile("fn field.take()->i64 {1} fn field.init()->i64 {2} fn field.replace()->i64 {3} fn main() {field.take drop field.init drop field.replace drop}").unwrap();
}
#[test]
fn disjoint_sibling_loan_allows_take_and_replace() {
    for body in [
        "p field.with Pair left in {p field.take Pair right buffer.drop buffer.len drop}",
        "p field.with Pair left inout {3 buffer.new p field.replace Pair right buffer.len drop}",
    ] {
        compile(&format!("{PREFIX} fn main() effects [allocation trap] {{1 buffer.new 2 buffer.new 9 record.new Pair let p {body}}}")).unwrap();
    }
}
#[test]
fn partial_record_moves_locally_and_can_restore() {
    compile(&format!("{PREFIX} fn main() effects [allocation trap] {{1 buffer.new 2 buffer.new 9 record.new Pair let p p field.take Pair left let child p let moved child moved field.init Pair left moved drop}}")).unwrap();
}
#[test]
fn parser_preserves_exact_field_operation_spans() {
    use khan::ast::{Declaration, FieldAction, NodeKind};
    let source = format!(
        "{PREFIX} fn main() effects [] {{field.take Pair left field.init Pair marker field.replace Pair right}}"
    );
    let limits = Limits::default();
    let ast = khan::parser::parse_source(
        &khan::lexer::lex(&source, &limits).unwrap(),
        &limits,
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    let Declaration::Function(f) = ast.declarations.last().unwrap() else {
        panic!("function required");
    };
    for (node, (action, field, spelling)) in f.body.iter().zip([
        (FieldAction::Take, 0, "field.take Pair left"),
        (FieldAction::Init, 2, "field.init Pair marker"),
        (FieldAction::Replace, 1, "field.replace Pair right"),
    ]) {
        assert!(
            matches!(node.kind, NodeKind::FieldAction {action: a, field: at, ..} if a == action && at == field)
        );
        assert_eq!(&source[node.span.start..node.span.end], spelling);
    }
}
#[test]
fn named_owner_replacement_loop_restores_each_returning_path() {
    compile(&format!("{PREFIX} fn main() effects [allocation trap nontermination-possible] {{1 buffer.new 2 buffer.new 9 record.new Pair let p 0 while {{dup 2 <}} {{1 + 3 buffer.new p field.replace Pair left}} drop p drop}}")).unwrap();
}
#[test]
fn missing_field_at_returning_loop_edge_rejects() {
    let error = compile(&format!("{PREFIX} fn main() effects [allocation trap nontermination-possible] {{1 buffer.new 2 buffer.new 9 record.new Pair let p while {{false}} {{p field.take Pair marker drop}}}}" )).unwrap_err();
    assert!(
        error.code == "E0300" && error.message.starts_with("O200"),
        "{error:?}"
    );
}
