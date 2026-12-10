use khan::{
    Limits,
    check::LanguageProfile,
    eval::{ResourceTrace, RunLimits},
};

fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
}

#[test]
fn consumed_named_parent_does_not_rebind_to_an_exiting_scalar() {
    for (tail, output) in [
        ("if {drop} else {drop}", ""),
        ("if {drop 42} else {drop 43} println", "42\n"),
    ] {
        let source = format!(
            "record S {{a Buffer<i64>,marker i64}} fn main() effects [allocation trap host-io] {{1 buffer.new 77 record.new S let p p field.take S marker drop 99 p field.init S marker p true {tail}}}"
        );
        let checked = compile(&source).unwrap();
        let mut trace = ResourceTrace::new(32).unwrap();
        let outcome = khan::eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &RunLimits::default(),
            &mut trace,
        )
        .unwrap();
        assert_eq!(outcome.output, output);
        assert_eq!(trace.releases(), &[8]);
    }
}

#[test]
fn swapped_carried_references_preserve_the_named_parent_hole() {
    let source = "record S {a Buffer<i64>,marker i64} fn main() effects [allocation trap] {1 buffer.new 77 record.new S let p 2 buffer.new 99 record.new S let q p field.take S marker drop p q true if {swap} else {swap} field.with S a in {buffer.len drop} field.with S a in {buffer.len drop} p field.get S marker drop}";
    let error = compile(source).unwrap_err();
    assert_eq!(error.code, "E0300", "{error:?}");
    assert_eq!(
        error.message,
        "O104 in main: failed output requires explicit reinitialization"
    );
}

#[test]
fn swapped_carried_references_preserve_named_parent_identity() {
    let source = "record S {a Buffer<i64>,marker i64} fn main() effects [allocation trap host-io] {1 buffer.new 77 record.new S let p 2 buffer.new 99 record.new S let q p field.take S marker drop 77 p field.init S marker p q true if {swap} else {swap} field.with S a in {buffer.len drop} field.with S a in {buffer.len drop} p field.get S marker println q field.get S marker println}";
    let checked = compile(source).unwrap();
    let mut trace = ResourceTrace::new(32).unwrap();
    let outcome = khan::eval::execute_with_resource_trace(
        &checked,
        "main",
        vec![],
        &RunLimits::default(),
        &mut trace,
    )
    .unwrap();
    assert_eq!(outcome.output, "77\n99\n");
    assert_eq!(trace.releases(), &[16, 8]);
}

#[test]
fn retired_named_binding_is_not_a_live_loop_parameter() {
    for (setup, size, release) in [
        ("1 buffer.new 77 record.new S let p p let q", 2, vec![8, 16]),
        (
            "1 buffer.new 77 record.new S let p p drop 2 buffer.new 99 record.new S let q",
            3,
            vec![8, 16, 24],
        ),
    ] {
        let source = format!(
            "record S {{a Buffer<i64>,marker i64}} fn main() effects [allocation trap host-io nontermination-possible] {{{setup} 0 while {{dup 1 <}} {{1 + {size} buffer.new q field.replace S a}} drop q field.with S a in {{buffer.len println}}}}"
        );
        let checked = compile(&source).unwrap();
        let mut trace = ResourceTrace::new(32).unwrap();
        let outcome = khan::eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &RunLimits::default(),
            &mut trace,
        )
        .unwrap();
        assert_eq!(outcome.output, format!("{size}\n"));
        assert_eq!(trace.releases(), release);
    }
}

#[test]
fn omitted_condition_permutation_is_checked_at_the_complete_backedge() {
    let source = "record S {a Buffer<i64>,marker i64} fn main() effects [allocation trap nontermination-possible] {1 buffer.new 11 record.new S let p 2 buffer.new 22 record.new S let q trap p q while {swap false} {swap} drop drop}";
    let checked = compile(source).unwrap();
    let error = khan::eval::execute(&checked, "main", vec![], &RunLimits::default()).unwrap_err();
    assert_eq!(error.code, "R012");
}

#[test]
fn repeated_deferred_parent_references_cross_a_branch_once() {
    let source = "record S {a Buffer<i64>,marker i64} fn main() effects [allocation trap host-io] {1 buffer.new 77 record.new S let p p p true if {} else {} field.get S marker println field.take S a buffer.drop}";
    let checked = compile(source).unwrap();
    let result = khan::eval::execute(&checked, "main", vec![], &RunLimits::default()).unwrap();
    assert_eq!(result.output, "77\n");
}

#[test]
fn repeated_deferred_parent_references_cross_loop_edges_once() {
    let source = "record S {a Buffer<i64>,marker i64} fn main() effects [allocation trap host-io nontermination-possible] {1 buffer.new 77 record.new S let p p p 0 while {dup 1 <} {1 + 2 buffer.new p field.replace S a} drop field.get S marker println field.take S a buffer.drop}";
    let checked = compile(source).unwrap();
    let result = khan::eval::execute(&checked, "main", vec![], &RunLimits::default()).unwrap();
    assert_eq!(result.output, "77\n");
}

#[test]
fn consuming_join_authority_binds_logical_and_physical_slots() {
    let source = "record S {a Buffer<i64>,marker i64} fn main() effects [allocation trap host-io] {1 buffer.new 77 record.new S let p p p true if {2 buffer.new} else {3 buffer.new} buffer.drop field.get S marker println field.take S a buffer.drop}";
    let checked = compile(source).unwrap();
    let mut trace = ResourceTrace::new(32).unwrap();
    let outcome = khan::eval::execute_with_resource_trace(
        &checked,
        "main",
        vec![],
        &RunLimits::default(),
        &mut trace,
    )
    .unwrap();
    assert_eq!(outcome.output, "77\n");
    assert_eq!(trace.releases(), &[16, 8]);
}

#[test]
fn terminal_paths_do_not_retire_the_continuing_named_owner() {
    for terminal in [
        "false if {p drop trap} else {}",
        "while {false} {p drop trap}",
    ] {
        let source = format!(
            "record S {{a Buffer<i64>,marker i64}} fn main() effects [allocation trap host-io nontermination-possible] {{1 buffer.new 77 record.new S let p {terminal} 0 while {{dup 1 <}} {{1 + 2 buffer.new p field.replace S a}} drop p field.with S a in {{buffer.len println}}}}"
        );
        let checked = compile(&source).unwrap();
        let result = khan::eval::execute(&checked, "main", vec![], &RunLimits::default()).unwrap();
        assert_eq!(result.output, "2\n");
    }
}

#[test]
fn branch_cleanup_never_uses_a_sibling_arms_parent_revision() {
    for branch in [
        "true if {3 buffer.new p field.replace P a} else {trap}",
        "false if {trap} else {3 buffer.new p field.replace P a}",
    ] {
        let source = format!(
            "record P {{a Buffer<i64>,b Buffer<i64>}} fn main() effects [allocation trap] {{1 buffer.new 2 buffer.new record.new P let p {branch} p drop}}"
        );
        let checked = compile(&source).unwrap();
        let mut trace = ResourceTrace::new(32).unwrap();
        khan::eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &RunLimits::default(),
            &mut trace,
        )
        .unwrap();
        assert_eq!(trace.releases(), &[8, 16, 24]);
    }
}
