use khan::{Limits, check::LanguageProfile};
fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
}
const PREFIX: &str = "record Pair {left Buffer<i64>, right Buffer<i64>} record Outer {pair Pair, marker i64} fn fill(inout b Buffer<i64>) effects [trap] {b 0 7 buffer.set} fn first(in b Buffer<i64>)->i64 effects [trap] {b 0 buffer.get} fn pass(take x Outer)->Outer effects [] {x}";
#[test]
fn nested_projection_whole_move_and_copy_field_use_actual_source() {
    let source = format!(
        "{PREFIX} fn main() effects [allocation trap host-io] {{1 buffer.new 2 buffer.new record.new Pair 99 record.new Outer let original original field.with Outer pair inout {{field.with Pair left inout {{fill}}}} original pass let moved moved field.with Outer pair in {{field.with Pair left in {{first}}}} println moved field.get Outer marker println}}"
    );
    let checked = compile(&source).unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "7\n99\n"
    );
}
#[test]
fn actual_source_owned_boundaries_reject() {
    for body in [
        "1 buffer.new 2 buffer.new record.new Pair dup drop drop",
        "1 buffer.new 2 buffer.new record.new Pair field.get Pair left buffer.drop",
        "1 buffer.new let b b b record.new Pair drop",
        "1 buffer.new 2 buffer.new record.new Pair field.with Pair left in {let x}",
        "1 buffer.new 2 buffer.new record.new Pair let x x field.with Pair left in {x drop buffer.len drop}",
    ] {
        let source = format!("{PREFIX} fn main() effects [trap] {{{body}}}");
        assert!(compile(&source).is_err(), "accepted {source}");
    }
}
#[test]
fn owner_parameter_requires_explicit_mode() {
    assert_eq!(
        compile("record Box {b Buffer<i64>} fn bad(x Box) effects [] {} fn main() effects [] {}")
            .unwrap_err()
            .code,
        "E0209"
    );
}
#[test]
fn projection_spans_and_permissions_are_source_bound() {
    let source = "record Box {b Buffer<i64>} fn main() effects [trap] {1 buffer.new record.new Box field.with Box b take {buffer.len drop}}";
    let error = compile(source).unwrap_err();
    assert_eq!(error.code, "E0106");
    assert_eq!(&source[error.span.start..error.span.end], "take");
}

#[test]
fn projection_spelling_remains_an_ordinary_legacy_function_name() {
    let checked = khan::compile("fn field.with()->i64 {7} fn main() {field.with println}").unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "7\n"
    );
}
