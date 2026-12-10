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
fn run(source: &str, output: &str, releases: &[usize]) {
    let checked = compile(source).unwrap();
    for program in [checked.clone(), checked] {
        let mut trace = ResourceTrace::new(100).unwrap();
        let result = khan::eval::execute_with_resource_trace(
            &program,
            "main",
            vec![],
            &RunLimits::default(),
            &mut trace,
        )
        .unwrap();
        assert_eq!(result.output, output);
        assert_eq!(trace.releases(), releases);
    }
}
const PREFIX: &str = "record S {a Buffer<i64>,marker i64}";
#[test]
fn both_actual_replacement_arms_restore_returning_slot_and_cleanup_order() {
    run(
        &format!(
            "{PREFIX} fn main() effects [allocation trap host-io nontermination-possible] {{1 buffer.new 77 record.new S let p 0 while {{dup 2 <}} {{1 + dup 1 == if {{2 buffer.new p field.replace S a}} else {{3 buffer.new p field.replace S a}}}} drop p field.with S a in {{buffer.len println}}}}"
        ),
        "3\n",
        &[8, 16, 24],
    );
}
#[test]
fn take_before_branch_and_initialization_in_both_arms_restore_returning_slot() {
    run(
        &format!(
            "{PREFIX} fn main() effects [allocation trap host-io nontermination-possible] {{1 buffer.new 77 record.new S let p 0 while {{dup 2 <}} {{1 + p field.take S a buffer.drop dup 1 == if {{2 buffer.new p field.init S a}} else {{3 buffer.new p field.init S a}}}} drop p field.with S a in {{buffer.len println}}}}"
        ),
        "3\n",
        &[8, 16, 24],
    );
}
#[test]
fn missing_initialization_arm_cannot_return_absent_storage() {
    let source = format!(
        "{PREFIX} fn main() effects [allocation trap nontermination-possible] {{1 buffer.new 77 record.new S let p 0 while {{dup 2 <}} {{1 + p field.take S a buffer.drop dup 1 == if {{2 buffer.new p field.init S a}} else {{}}}} drop p drop}}"
    );
    let error = compile(&source).unwrap_err();
    assert!(
        error.code == "O104" || (error.code == "E0300" && error.message.starts_with("O200")),
        "{error:?}"
    );
}
#[test]
fn actual_disjoint_sibling_loan_survives_single_restoration_loop() {
    run(
        "record Pair {left Buffer<i64>,right Buffer<i64>,marker i64} fn main() effects [allocation trap host-io nontermination-possible] {1 buffer.new 2 buffer.new 77 record.new Pair let p p field.with Pair right in {0 while {dup 2 <} {1 + 3 buffer.new p field.replace Pair left} drop buffer.len println} p field.with Pair left in {buffer.len println}}",
        "2\n3\n",
        &[8, 24, 16, 24],
    );
}
#[test]
fn actual_disjoint_sibling_loan_survives_both_restoration_arms() {
    run(
        "record Pair {left Buffer<i64>,right Buffer<i64>,marker i64} fn main() effects [allocation trap host-io nontermination-possible] {1 buffer.new 2 buffer.new 77 record.new Pair let p p field.with Pair right in {0 while {dup 2 <} {1 + dup 1 == if {3 buffer.new p field.replace Pair left} else {4 buffer.new p field.replace Pair left}} drop buffer.len println} p field.with Pair left in {buffer.len println}}",
        "2\n4\n",
        &[8, 24, 16, 32],
    );
}
#[test]
fn protected_acyclic_join_uses_actual_installs_without_a_returning_edge() {
    run(
        "record Pair {left Buffer<i64>,right Buffer<i64>,marker i64} fn main() effects [allocation trap host-io] {1 buffer.new 2 buffer.new 77 record.new Pair let p p field.with Pair right in {true if {3 buffer.new p field.replace Pair left} else {4 buffer.new p field.replace Pair left} buffer.len println} p field.with Pair left in {buffer.len println}}",
        "2\n3\n",
        &[8, 16, 24],
    );
}
#[test]
fn different_records_on_different_arms_keep_both_initialized_slots() {
    run(
        &format!(
            "{PREFIX} fn main() effects [allocation trap host-io nontermination-possible] {{1 buffer.new 77 record.new S let p 5 buffer.new 88 record.new S let q 0 while {{dup 2 <}} {{1 + dup 1 == if {{2 buffer.new p field.replace S a}} else {{3 buffer.new q field.replace S a}}}} drop p field.with S a in {{buffer.len println}} q field.with S a in {{buffer.len println}}}}"
        ),
        "2\n3\n",
        &[8, 40, 24, 16],
    );
}
#[test]
fn actual_raw_typed_ir_revalidation_keeps_private_cover_authority_and_binding() {
    let source = format!(
        "{PREFIX} fn main() effects [allocation trap nontermination-possible] {{1 buffer.new 77 record.new S let p 0 while {{dup 2 <}} {{1 + dup 1 == if {{2 buffer.new p field.replace S a}} else {{3 buffer.new p field.replace S a}}}} drop p drop}}"
    );
    let checked = compile(&source).unwrap();
    khan::kir::verify(
        khan::kir::lower(&checked).unwrap().into_program(),
        &Default::default(),
    )
    .unwrap();
}

#[test]
fn optional_replacement_retains_actual_baseline_with_or_without_sibling_loan() {
    for (condition, output, releases) in [
        ("true", "3\n", vec![8, 16, 24]),
        ("false", "1\n", vec![16, 8]),
    ] {
        for loan in [false, true] {
            let action =
                format!("{condition} if {{3 buffer.new p field.replace Pair left}} else {{}}");
            let body = if loan {
                format!("p field.with Pair right in {{{action} buffer.len drop}}")
            } else {
                action
            };
            run(
                &format!(
                    "record Pair {{left Buffer<i64>,right Buffer<i64>}} fn main() effects [allocation trap host-io] {{1 buffer.new 2 buffer.new record.new Pair let p {body} p field.with Pair left in {{buffer.len println}}}}"
                ),
                output,
                &releases,
            );
        }
    }
}
#[test]
fn different_paths_in_different_arms_keep_complete_physical_slot_obligations() {
    for (condition, output, releases) in [
        ("true", "3\n2\n", vec![8, 16, 24]),
        ("false", "1\n4\n", vec![16, 32, 8]),
    ] {
        run(
            &format!(
                "record Pair {{left Buffer<i64>,right Buffer<i64>}} fn main() effects [allocation trap host-io] {{1 buffer.new 2 buffer.new record.new Pair let p {condition} if {{3 buffer.new p field.replace Pair left}} else {{4 buffer.new p field.replace Pair right}} p field.with Pair left in {{buffer.len println}} p field.with Pair right in {{buffer.len println}}}}"
            ),
            output,
            &releases,
        );
    }
}
#[test]
fn optional_returning_replacement_keeps_unchanged_iterations_and_live_sibling_loan() {
    for loan in [false, true] {
        let action = "0 while {dup 3 <} {1 + dup 2 == if {3 buffer.new p field.replace Pair left} else {}} drop";
        let body = if loan {
            format!("p field.with Pair right in {{{action} buffer.len drop}}")
        } else {
            action.into()
        };
        run(
            &format!(
                "record Pair {{left Buffer<i64>,right Buffer<i64>}} fn main() effects [allocation trap host-io nontermination-possible] {{1 buffer.new 2 buffer.new record.new Pair let p {body} p field.with Pair left in {{buffer.len println}}}}"
            ),
            "3\n",
            &[8, 16, 24],
        );
    }
}
#[test]
fn multi_parent_returning_choices_execute_both_boolean_values() {
    for (choice, output, releases) in [
        ("true", "2\n5\n", vec![8, 16, 40, 16]),
        ("false", "1\n3\n", vec![40, 24, 24, 8]),
    ] {
        run(
            &format!(
                "{PREFIX} fn main() effects [allocation trap host-io nontermination-possible] {{1 buffer.new 77 record.new S let p 5 buffer.new 88 record.new S let q 0 while {{dup 2 <}} {{1 + {choice} if {{2 buffer.new p field.replace S a}} else {{3 buffer.new q field.replace S a}}}} drop p field.with S a in {{buffer.len println}} q field.with S a in {{buffer.len println}}}}"
            ),
            output,
            &releases,
        );
    }
}
#[test]
fn multi_path_returning_choices_keep_the_other_original_slot() {
    for (choice, output, releases) in [
        ("true", "3\n2\n", vec![8, 24, 16, 24]),
        ("false", "1\n4\n", vec![16, 32, 32, 8]),
    ] {
        run(
            &format!(
                "record Pair {{left Buffer<i64>,right Buffer<i64>}} fn main() effects [allocation trap host-io nontermination-possible] {{1 buffer.new 2 buffer.new record.new Pair let p 0 while {{dup 2 <}} {{1 + {choice} if {{3 buffer.new p field.replace Pair left}} else {{4 buffer.new p field.replace Pair right}}}} drop p field.with Pair left in {{buffer.len println}} p field.with Pair right in {{buffer.len println}}}}"
            ),
            output,
            &releases,
        );
    }
}
