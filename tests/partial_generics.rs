use khan::{Limits, check::LanguageProfile};
fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
}
const PREFIX: &str = "record Box generic [T] where [T Copy] {b Buffer<i64>,value T}";
#[test]
fn unused_partial_generic_preserves_rigid_copy_binder() {
    let source = format!(
        "{PREFIX} word extract generic [T] where [T Copy] [Box[T] -- T] effects [] {{field.take Box[T] value}} fn main() effects [] {{}}"
    );
    compile(&source).unwrap();
}
#[test]
fn distinct_specializations_reverify_take_and_reinitialize() {
    let source = format!(
        "{PREFIX} word renew generic [T] where [T Copy] [Box[T] -- Box[T]] effects [] {{let p p field.take Box[T] value p field.init Box[T] value p}} fn main() effects [allocation trap] {{1 buffer.new 7 record.new Box[i64] generic.call renew [i64] drop 2 buffer.new true record.new Box[bool] generic.call renew [bool] drop}}"
    );
    compile(&source).unwrap();
}
#[test]
fn unused_generic_hole_and_duplicate_install_are_kernel_checked() {
    for (body, code) in [
        (
            "let p p field.take Box[T] b buffer.drop p field.take Box[T] b buffer.drop",
            "O104",
        ),
        (
            "let p p field.take Box[T] value drop p field.get Box[T] value drop",
            "O104",
        ),
        ("let p 1 buffer.new p field.init Box[T] b", "O103"),
        (
            "let p p field.take Box[T] b buffer.drop p drop p field.take Box[T] value drop",
            "O100",
        ),
        (
            "let p trap p field.take Box[T] value drop p field.get Box[T] value drop",
            "O104",
        ),
    ] {
        let source = format!(
            "{PREFIX} word bad generic [T] where [T Copy] [Box[T] --] effects [allocation trap] {{{body}}} fn main() effects [] {{}}"
        );
        let error = compile(&source).unwrap_err();
        assert_eq!(error.code, code, "{body}: {error:?}");
    }
}
#[test]
fn take_does_not_give_a_copy_binder_numeric_capability() {
    let source = format!(
        "{PREFIX} word bad generic [T] where [T Copy] [Box[T] -- T] effects [] {{field.take Box[T] value dup +}} fn main() effects [] {{}}"
    );
    assert_eq!(compile(&source).unwrap_err().code, "G002");
}
#[test]
fn unused_generic_incomplete_result_rejects() {
    let source = format!(
        "{PREFIX} word bad generic [T] where [T Copy] [Box[T] -- Box[T]] effects [] {{let p p field.take Box[T] value drop p}} fn main() effects [] {{}}"
    );
    assert_eq!(compile(&source).unwrap_err().code, "O104");
}
#[test]
fn symbolic_partial_operation_retains_exact_expression_and_span() {
    use khan::ast::{Declaration, FieldAction, NodeKind, TypeExpr};
    let source = format!(
        "{PREFIX} word read generic [T] where [T Copy] [Box[T] -- T] effects [] {{field.take Box[T] value}} fn main() effects [] {{}}"
    );
    let limits = Limits::default();
    let parsed = khan::parser::parse_source(
        &khan::lexer::lex(&source, &limits).unwrap(),
        &limits,
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    let Declaration::GenericWord(word) = &parsed.declarations[0] else {
        panic!("generic word required");
    };
    let node = &word.body[0];
    assert!(matches!(
        node.kind,
        NodeKind::FieldActionExpr {
            record_type: TypeExpr::Application(_),
            field: 1,
            action: FieldAction::Take
        }
    ));
    assert_eq!(
        &source[node.span.start..node.span.end],
        "field.take Box[T] value"
    );
}
#[test]
fn unused_generic_replacement_loop_uses_authentic_restoration() {
    let source = format!(
        "{PREFIX} word renew generic [T] where [T Copy] [Box[T] -- Box[T]] effects [allocation trap nontermination-possible] {{let p while {{false}} {{2 buffer.new p field.replace Box[T] b}} p}} fn main() effects [] {{}}"
    );
    compile(&source).unwrap();
}
#[test]
fn unused_generic_absent_returning_field_rejects() {
    let source = format!(
        "{PREFIX} word bad generic [T] where [T Copy] [Box[T] -- Box[T]] effects [nontermination-possible] {{let p while {{false}} {{p field.take Box[T] value drop}} p}} fn main() effects [] {{}}"
    );
    assert_eq!(compile(&source).unwrap_err().code, "O200");
}
#[test]
fn unused_generic_condition_replacement_has_a_real_restoration_receipt() {
    let source = format!(
        "{PREFIX} word renew generic [T] where [T Copy] [Box[T] -- Box[T]] effects [allocation trap nontermination-possible] {{let p while {{2 buffer.new p field.replace Box[T] b false}} {{}} p}} fn main() effects [] {{}}"
    );
    compile(&source).unwrap();
}
#[test]
fn unused_generic_condition_hole_is_restored_only_on_returning_edges() {
    let source = format!(
        "{PREFIX} word clear generic [T] where [T Copy] [Box[T] T --] effects [nontermination-possible] {{let replacement let p while {{p field.take Box[T] value drop false}} {{replacement p field.init Box[T] value}} p drop}} fn main() effects [] {{}}"
    );
    compile(&source).unwrap();
}
#[test]
fn condition_owner_hole_can_be_restored_by_a_typed_body_installation() {
    let source = format!(
        "{PREFIX} word clear generic [T] where [T Copy] [Box[T] --] effects [allocation trap nontermination-possible] {{let p while {{p field.take Box[T] b buffer.drop false}} {{2 buffer.new p field.init Box[T] b}} p drop}} fn main() effects [] {{}}"
    );
    compile(&source).unwrap();
}
#[test]
fn false_exit_retains_the_condition_hole_for_reads_and_whole_outputs() {
    for ending in ["p field.get Box[T] value drop p drop", "p"] {
        let outputs = if ending == "p" { "Box[T]" } else { "" };
        let source = format!(
            "{PREFIX} word bad generic [T] where [T Copy] [Box[T] T -- {outputs}] effects [nontermination-possible] {{let replacement let p while {{p field.take Box[T] value drop false}} {{replacement p field.init Box[T] value}} {ending}}} fn main() effects [] {{}}"
        );
        assert_eq!(compile(&source).unwrap_err().code, "O104");
    }
}
#[test]
fn condition_cannot_lose_an_external_owner_on_a_returning_edge() {
    let source = format!(
        "{PREFIX} word bad generic [T] where [T Copy] [Box[T] Box[T] --] effects [allocation trap nontermination-possible] {{let external let p while {{external drop 2 buffer.new p field.replace Box[T] b false}} {{}} p drop}} fn main() effects [] {{}}"
    );
    assert_eq!(compile(&source).unwrap_err().code, "O200");
}
#[test]
fn condition_cannot_lose_the_root_without_an_authentic_slot_restoration() {
    let source = format!(
        "{PREFIX} word bad generic [T] where [T Copy] [Box[T] --] effects [nontermination-possible] {{let p while {{p drop false}} {{}}}} fn main() effects [] {{}}"
    );
    assert_eq!(compile(&source).unwrap_err().code, "O200");
}
#[test]
fn condition_duplicate_incoming_owner_still_rejects_in_the_kernel() {
    let source = format!(
        "{PREFIX} word bad generic [T] where [T Copy] [Box[T] --] effects [allocation trap nontermination-possible] {{let p 2 buffer.new let incoming while {{incoming p field.replace Box[T] b incoming p field.replace Box[T] b false}} {{}} p drop}} fn main() effects [] {{}}"
    );
    assert_eq!(compile(&source).unwrap_err().code, "O100");
}
#[test]
fn condition_overlapping_loan_still_rejects_at_the_original_action() {
    let source = format!(
        "{PREFIX} word bad generic [T] where [T Copy] [Box[T] --] effects [allocation trap nontermination-possible] {{let p p field.with Box[T] b in {{while {{2 buffer.new p field.replace Box[T] b false}} {{}} buffer.len drop}}}} fn main() effects [] {{}}"
    );
    assert_eq!(compile(&source).unwrap_err().code, "O101");
}
#[test]
fn condition_owner_stack_permutation_restored_by_body_is_valid() {
    let source = format!(
        "{PREFIX} word reverse_exit generic [T] where [T Copy] [Box[T] Box[T] -- Box[T] Box[T]] effects [nontermination-possible] {{while {{swap false}} {{swap}}}} fn main() effects [] {{}}"
    );
    compile(&source).unwrap();
}
#[test]
fn condition_unrestored_owner_stack_permutation_rejects() {
    let source = format!(
        "{PREFIX} word bad generic [T] where [T Copy] [Box[T] Box[T] -- Box[T] Box[T]] effects [nontermination-possible] {{while {{swap false}} {{}}}} fn main() effects [] {{}}"
    );
    assert_eq!(compile(&source).unwrap_err().code, "O200");
}
#[test]
fn specialized_condition_permutation_executes_the_false_exit_stack() {
    let source = format!(
        "{PREFIX} word reverse_exit generic [T] where [T Copy] [Box[T] Box[T] -- Box[T] Box[T]] effects [nontermination-possible] {{while {{swap false}} {{swap}}}} fn main() effects [allocation trap host-io nontermination-possible] {{1 buffer.new 11 record.new Box[i64] 2 buffer.new 22 record.new Box[i64] generic.call reverse_exit [i64] field.get Box[i64] value println field.get Box[i64] value println}}"
    );
    let checked = compile(&source).unwrap();
    let outcome = khan::eval::execute(&checked, "main", vec![], &Default::default()).unwrap();
    assert_eq!(outcome.output, "11\n22\n");
}
#[test]
fn specialized_generic_condition_replacement_executes_for_distinct_binders() {
    let source = format!(
        "{PREFIX} word renew generic [T] where [T Copy] [Box[T] -- Box[T]] effects [allocation trap nontermination-possible] {{let p while {{2 buffer.new p field.replace Box[T] b false}} {{}} p}} fn main() effects [allocation trap host-io nontermination-possible] {{1 buffer.new 11 record.new Box[i64] generic.call renew [i64] field.with Box[i64] b in {{buffer.len}} println 3 buffer.new true record.new Box[bool] generic.call renew [bool] field.with Box[bool] b in {{buffer.len}} println}}"
    );
    let checked = compile(&source).unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "2\n2\n"
    );
}
