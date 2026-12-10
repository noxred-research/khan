use khan::{check::LanguageProfile, source::Limits};

const VIEW: &str = "fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b }";

fn compile(source: &str) -> Result<khan::check::CheckedProgram, khan::source::Diagnostic> {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::ReturnedLoansExperiment0,
    )
}

#[test]
fn omitted_loan_end_restores_write_permission_without_dropping_owner() {
    let source = format!(
        "{VIEW} fn main() effects [allocation trap] {{ trap 1 buffer.new let b b view let v v drop b 0 9 buffer.set }}"
    );
    compile(&source).unwrap();
}

#[test]
fn omitted_shared_result_blocks_owner_write_until_explicit_end() {
    let source = format!(
        "{VIEW} fn main() effects [allocation trap] {{ trap 1 buffer.new let b b view let v b 0 9 buffer.set v drop }}"
    );
    let error = compile(&source).unwrap_err();
    assert!(error.message.contains("O101"), "{error:?}");
}

#[test]
fn omitted_results_still_need_explicit_input_relative_annotations() {
    let error = compile("fn missing(in b Buffer<i64>) -> Buffer<i64> effects [trap] { trap b }")
        .unwrap_err();
    assert!(
        error.code == "RL001" || error.message.contains("RL001"),
        "{error:?}"
    );
    assert!(compile("fn wrong(in a Buffer<i64>, in b Buffer<i64>) -> in a Buffer<i64> effects [trap] { trap b }").is_err());
}

#[test]
fn omitted_calls_reject_temporary_owner_lifetime_extension() {
    let source =
        format!("{VIEW} fn main() effects [allocation trap] {{ trap 1 buffer.new view drop }}");
    let error = compile(&source).unwrap_err();
    assert!(
        error.code == "RL010" || error.message.contains("RL010"),
        "{error:?}"
    );
}

#[test]
fn omitted_loops_preserve_same_retained_control_and_allow_balanced_children() {
    let source = format!(
        "{VIEW} fn main() effects [allocation trap nontermination-possible] {{ trap 1 buffer.new let b b view let v 2 while {{ dup 0 > }} {{ v view 0 buffer.get drop 1 - }} drop v drop }}"
    );
    compile(&source).unwrap();
}

#[test]
fn omitted_loop_cannot_replace_carried_control_with_fresh_same_path_loan() {
    let source = format!(
        "{VIEW} fn main() effects [allocation trap nontermination-possible] {{ trap 1 buffer.new let b b view 2 while {{ dup 0 > }} {{ swap drop b view swap 1 - }} drop drop }}"
    );
    let error = compile(&source).unwrap_err();
    assert!(error.message.contains("O200"), "{error:?}");
}

#[test]
fn omitted_moved_view_binding_cannot_reacquire_authority_from_its_old_name() {
    let source = format!(
        "{VIEW} fn main() effects [allocation trap] {{ trap 1 buffer.new let b b view let first first let second first 0 buffer.get drop second drop }}"
    );
    let error = compile(&source).unwrap_err();
    assert!(error.message.contains("O100"), "{error:?}");
}

#[test]
fn temporary_parent_keeps_two_independent_shared_result_controls() {
    let source = "fn edit(inout b Buffer<i64>) -> inout b Buffer<i64> effects [] { b }
        fn split(inout b Buffer<i64>) -> (in b Buffer<i64>, in b Buffer<i64>) effects [] { b b }
        fn main() effects [allocation trap] {
            trap 1 buffer.new let b b edit split let second let first
            first drop second 0 buffer.get drop second drop b 0 9 buffer.set
        }";
    compile(source).unwrap();
}

#[test]
fn omitted_join_normalizes_only_identical_actual_view_provenance() {
    let source = format!(
        "{VIEW} fn main() effects [allocation trap] {{
        trap 1 buffer.new let b true if {{ b view }} else {{ b view }}
        let v v drop b 0 9 buffer.set
    }}"
    );
    compile(&source).unwrap();
    let source = format!(
        "{VIEW} fn main() effects [allocation trap] {{
        trap 1 buffer.new let a 1 buffer.new let b
        true if {{ a view }} else {{ b view }} drop
    }}"
    );
    let error = compile(&source).unwrap_err();
    assert!(error.message.contains("O200"), "{error:?}");
}

#[test]
fn omitted_join_rejects_same_shaped_different_fields() {
    let source = "record Pair { left Buffer<i64>, right Buffer<i64> }
        fn main() effects [allocation trap] {
            trap 1 buffer.new 1 buffer.new record.new Pair let p
            true if { p field.borrow Pair left in } else { p field.borrow Pair right in }
            drop
        }";
    let error = compile(source).unwrap_err();
    assert!(error.message.contains("O200"), "{error:?}");
}

#[test]
fn omitted_trap_predecessor_has_no_successful_result() {
    let source = format!(
        "{VIEW} fn main() effects [allocation trap] {{
        trap 1 buffer.new let b
        true if {{ trap }} else {{ b view }} let v v drop b 0 9 buffer.set
    }}"
    );
    compile(&source).unwrap();
}

#[test]
fn nested_terminal_results_still_need_written_relationships() {
    for source in [
        "fn bad(in b Buffer<i64>, c bool) -> Buffer<i64> effects [trap] { c if { trap b } else { trap b } }",
        "fn bad(in a Buffer<i64>, in b Buffer<i64>, c bool) -> in a Buffer<i64> effects [trap] { c if { trap b } else { trap a } }",
    ] {
        assert!(compile(source).is_err(), "{source}");
    }
}

#[test]
fn omitted_owned_outputs_cannot_duplicate_consuming_control() {
    let source = "fn bad() -> (Buffer<i64>, Buffer<i64>) effects [allocation trap] {
        trap 1 buffer.new let b b b
    }";
    assert!(compile(source).is_err());
}

#[test]
fn omitted_backedge_allows_ssa_alias_of_same_carried_view() {
    let source = format!(
        "{VIEW} fn main() effects [allocation trap nontermination-possible] {{
        trap 1 buffer.new let b b view 2
        while {{ dup 0 > }} {{ swap let iteration iteration swap 1 - }}
        drop drop b 0 9 buffer.set
    }}"
    );
    compile(&source).unwrap();
}

#[test]
fn omitted_named_payload_field_composes_as_record_fields() {
    let source = "record Boxed {payload Buffer<i64>}
        record Outer {boxed Boxed}
        fn payload(in b Boxed)->in b.payload Buffer<i64> effects [] {
            b field.borrow Boxed payload in
        }
        fn nested(in o Outer)->in o.boxed.payload Buffer<i64> effects [] {
            o field.borrow Outer boxed in payload
        }
        fn main() effects [allocation trap] {
            trap 1 buffer.new record.new Boxed record.new Outer let o
            o nested let v v buffer.len drop v drop o drop
        }";
    compile(source).unwrap();
    let wrong = source.replace("o.boxed.payload", "o.boxed");
    assert!(compile(&wrong).is_err());
}
