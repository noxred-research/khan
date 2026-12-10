use khan::{
    Limits,
    check::LanguageProfile,
    eval::{ResourceTrace, RunLimits},
};
const PREFIX: &str = "record Box {a Buffer<i64>,b Buffer<i64>,marker i64}";
fn source(condition: &str, body: &str) -> String {
    format!(
        "{PREFIX} fn main() effects [allocation trap host-io] {{3 buffer.new 5 buffer.new 17 record.new Box let p {condition} let c {body}}}"
    )
}
fn checked(s: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(s, &Limits::default(), LanguageProfile::DataTypesExperiment0)
}
fn run(s: &str, output: &str, releases: &[usize]) {
    let p = checked(s).unwrap();
    let mut trace = ResourceTrace::new(128).unwrap();
    let result = khan::eval::execute_with_resource_trace(
        &p,
        "main",
        vec![],
        &RunLimits::default(),
        &mut trace,
    )
    .unwrap();
    assert_eq!(result.output, output);
    assert_eq!(trace.releases(), releases);
    assert!(!trace.truncated());
}
fn rejected(body: &str, code: &str) {
    let error = checked(&source("true", body)).unwrap_err();
    assert!(
        error.code == code || error.message.contains(code),
        "{body}: {error:?}"
    );
}
#[test]
fn optional_take_keeps_both_exact_presence_masks_and_cleanup() {
    let body = "c if {p field.take Box a buffer.drop} else {} 7 buffer.new p field.replace Box b p field.with Box b in {buffer.len println} p field.get Box marker println";
    run(&source("true", body), "7\n17\n", &[24, 40, 56]);
    run(&source("false", body), "7\n17\n", &[40, 56, 24]);
}
#[test]
fn conditional_take_preserves_live_disjoint_loan() {
    let body = "p field.with Box b in {c if {p field.take Box a buffer.drop} else {} buffer.len println} p field.get Box marker println";
    run(&source("true", body), "5\n17\n", &[24, 40]);
    run(&source("false", body), "5\n17\n", &[40, 24]);
}
#[test]
fn same_actual_immutable_ssa_condition_refines_correlated_mask() {
    let body = "c if {p field.take Box a buffer.drop} else {} c if {7 buffer.new p field.init Box a} else {p field.with Box a in {buffer.len println}} p field.with Box b in {buffer.len println}";
    run(&source("true", body), "5\n", &[24, 40, 56]);
    run(&source("false", body), "3\n5\n", &[40, 24]);
}
#[test]
fn copy_presence_and_buffer_presence_remain_correlated() {
    let body = "c if {p field.take Box a buffer.drop} else {p field.take Box marker drop} c if {p field.get Box marker println} else {p field.with Box a in {buffer.len println}}";
    run(&source("true", body), "17\n", &[24, 40]);
    run(&source("false", body), "3\n", &[40, 24]);
}
#[test]
fn independent_bool_cannot_refine_missing_field() {
    rejected(
        "c if {p field.take Box a buffer.drop} else {} true if {p field.with Box a in {buffer.len println}} else {}",
        "O104",
    );
}
#[test]
fn read_absent_second_take_and_replace_reject_in_any_alternative() {
    for suffix in [
        "p field.with Box a in {buffer.len println}",
        "p field.take Box a buffer.drop",
        "7 buffer.new p field.replace Box a",
    ] {
        rejected(
            &format!("c if {{p field.take Box a buffer.drop}} else {{}} {suffix}"),
            "O104",
        );
    }
}
#[test]
fn initialization_of_maybe_present_path_rejects() {
    rejected(
        "c if {p field.take Box a buffer.drop} else {} 7 buffer.new p field.init Box a",
        "O103",
    );
}
#[test]
fn overlapping_loan_rejects_before_join() {
    rejected(
        "p field.with Box a in {c if {p field.take Box a buffer.drop} else {} buffer.len println}",
        "O101",
    );
}
#[test]
fn incomplete_whole_call_rejects_in_any_alternative() {
    let s = format!(
        "{PREFIX} fn pass(take p Box)->Box effects [] {{p}} fn main() effects [allocation trap] {{3 buffer.new 5 buffer.new 17 record.new Box let p true if {{p field.take Box a buffer.drop}} else {{}} p pass drop}}"
    );
    let error = checked(&s).unwrap_err();
    assert!(error.message.contains("O104"), "{error:?}");
}
#[test]
fn omitted_tail_receives_all_verified_masks() {
    rejected(
        "c if {p field.take Box a buffer.drop} else {} trap p field.with Box a in {buffer.len println}",
        "O104",
    );
    checked(&source("true","c if {p field.take Box a buffer.drop} else {} trap p field.with Box b in {buffer.len println}")).unwrap();
}

#[test]
fn equal_fact_branch_cannot_leave_first_arm_guard_as_authority() {
    let body = "c if {} else {} c if {} else {p field.take Box a buffer.drop} p field.with Box a in {buffer.len println}";
    rejected(body, "O104");
    let safe = "c if {} else {} c if {} else {p field.take Box a buffer.drop} p field.with Box b in {buffer.len println}";
    run(&source("true", safe), "5\n", &[40, 24]);
    run(&source("false", safe), "5\n", &[24, 40]);
}

#[test]
fn local_partial_obligations_converge_before_returning_loop_edge() {
    let s = "record R {a Buffer<i64>,b Buffer<i64>,n i64} fn main() effects [allocation trap nontermination-possible] {0 while {dup 2 <} {1 + 2 buffer.new 4 buffer.new 31 record.new R let p dup 1 == if {p field.take R a buffer.drop} else {} p drop} drop}";
    run(s, "", &[16, 32, 32, 16]);
}
#[test]
fn unused_generic_optional_take_and_actual_distinct_specializations() {
    let declaration = "record G generic [T] where [T Copy] {a Buffer<i64>,b Buffer<i64>,value T} word use generic [T] where [T Copy] [G[T] bool --] effects [] {let c let p c if {p field.take G[T] a buffer.drop} else {} p field.with G[T] b in {buffer.len drop} p field.get G[T] value drop p drop}";
    checked(&format!("{declaration} fn main() effects [] {{}}")).unwrap();
    let s = format!(
        "{declaration} fn main() effects [allocation trap] {{3 buffer.new 5 buffer.new 17 record.new G[i64] true generic.call use [i64] 3 buffer.new 5 buffer.new false record.new G[bool] false generic.call use [bool]}}"
    );
    run(&s, "", &[24, 40, 40, 24]);
}
#[test]
fn generic_actual_copy_value_provenance_refines_and_unknown_bool_does_not() {
    let declaration = "record G generic [T] where [T Copy] {a Buffer<i64>,b Buffer<i64>,value T}";
    let good = "word use generic [T] where [T Copy] [G[T] bool --] effects [allocation trap] {let c let p c if {p field.take G[T] a buffer.drop} else {} c if {7 buffer.new p field.init G[T] a} else {p field.with G[T] a in {buffer.len drop}} p drop}";
    checked(&format!("{declaration} {good} fn main() effects [] {{}}")).unwrap();
    let s = format!(
        "{declaration} {good} fn main() effects [allocation trap] {{3 buffer.new 5 buffer.new 17 record.new G[i64] true generic.call use [i64] 3 buffer.new 5 buffer.new false record.new G[bool] false generic.call use [bool]}}"
    );
    run(&s, "", &[24, 40, 56, 40, 24]);
    let bad = "word bad generic [T] where [T Copy] [G[T] bool --] effects [] {let c let p c if {p field.take G[T] a buffer.drop} else {} true if {p field.with G[T] a in {buffer.len drop}} else {} p drop}";
    let error = checked(&format!("{declaration} {bad} fn main() effects [] {{}}")).unwrap_err();
    assert_eq!(error.code, "O104", "{error:?}");
}

#[test]
fn immutable_outer_condition_refines_inside_loop_without_stale_iteration_authority() {
    for (condition, releases) in [
        ("true", vec![16, 32, 56, 16, 32, 56]),
        ("false", vec![32, 16, 32, 16]),
    ] {
        let s = format!(
            "record R {{a Buffer<i64>,b Buffer<i64>,n i64}} fn main() effects [allocation trap nontermination-possible] {{{condition} let c 0 while {{dup 2 <}} {{1 + 2 buffer.new 4 buffer.new 31 record.new R let p p field.with R b in {{c if {{p field.take R a buffer.drop}} else {{}} c if {{7 buffer.new p field.init R a}} else {{p field.with R a in {{buffer.len drop}}}} buffer.len drop}} p drop}} drop}}"
        );
        run(&s, "", &releases);
    }
}
#[test]
fn unrelated_guarded_path_stays_correlated_through_real_sibling_replacement_receipts() {
    let body = "c if {p field.take Box a buffer.drop} else {} true if {7 buffer.new p field.replace Box b} else {} c if {9 buffer.new p field.init Box a} else {p field.with Box a in {buffer.len println}} p field.with Box b in {buffer.len println}";
    run(&source("true", body), "7\n", &[24, 40, 56, 72]);
    run(&source("false", body), "3\n7\n", &[40, 56, 24]);
}

#[test]
fn generic_partial_local_moves_bind_actual_consuming_branch_outputs() {
    let declaration = "record G generic [T] where [T Copy] {a Buffer<i64>,b Buffer<i64>,value T} word use generic [T] where [T Copy] [G[T] bool --] effects [] {let c let p c if {p field.take G[T] a buffer.drop p let left left} else {p let right right} let q q field.with G[T] b in {buffer.len drop} q drop}";
    checked(&format!("{declaration} fn main() effects [] {{}}")).unwrap();
    run(
        &format!(
            "{declaration} fn main() effects [allocation trap] {{3 buffer.new 5 buffer.new 17 record.new G[i64] true generic.call use [i64] 3 buffer.new 5 buffer.new false record.new G[bool] false generic.call use [bool]}}"
        ),
        "",
        &[24, 40, 40, 24],
    );
}
#[test]
fn reverified_kir_rebinds_control_authority_to_its_actual_ssa_condition() {
    use khan::{
        ast::{InterfaceSort, Literal, Type},
        kir::{Instruction, InstructionKind, Terminator, Value, ValueId},
    };
    let checked=checked(&source("true","c if {p field.take Box a buffer.drop} else {p field.take Box marker drop} c if {p field.get Box marker println} else {p field.with Box a in {buffer.len println}}" )).unwrap();
    let ir = khan::kir::lower(&checked).unwrap();
    let mut raw = ir.program().clone();
    let main = raw.functions.iter_mut().find(|f| f.name == "main").unwrap();
    let independent = Value {
        id: ValueId(900_000),
        ty: InterfaceSort::Data(Type::Bool),
    };
    main.blocks[main.entry.0].instructions.push(Instruction {
        kind: InstructionKind::Constant {
            output: independent,
            value: Literal::Bool(false),
        },
        span: Default::default(),
    });
    let mut seen = 0;
    for block in &mut main.blocks {
        if let Terminator::Branch { condition, .. } = &mut block.terminator {
            seen += 1;
            if seen == 2 {
                *condition = independent;
            }
        }
    }
    assert_eq!(seen, 2);
    let error = khan::kir::verify(raw, &Default::default()).unwrap_err();
    assert!(error.message.contains("O104"), "{error:?}");
}

#[test]
fn immutable_inner_condition_refines_within_iteration_and_expires_at_backedge() {
    let prefix = "record R {a Buffer<i64>,b Buffer<i64>,n i64}";
    let s = format!(
        "{prefix} fn main() effects [allocation trap nontermination-possible] {{0 while {{dup 2 <}} {{1 + 2 buffer.new 4 buffer.new 31 record.new R let p dup 1 == let c c if {{p field.take R a buffer.drop}} else {{}} c if {{6 buffer.new p field.init R a}} else {{p field.with R a in {{buffer.len drop}}}} p drop}} drop}}"
    );
    run(&s, "", &[16, 32, 48, 32, 16]);
    let bad = s.replace("c if {6 buffer.new", "true if {6 buffer.new");
    let error = checked(&bad).unwrap_err();
    assert!(
        error.message.contains("O103") || error.message.contains("O104"),
        "{error:?}"
    );
}

#[test]
fn copied_loop_phi_retains_iteration_identity_and_new_backedge_value() {
    for (start, releases) in [
        ("true", vec![16, 32, 48, 32, 16]),
        ("false", vec![32, 16, 16, 32, 48]),
    ] {
        let s = format!(
            "record R {{a Buffer<i64>,b Buffer<i64>,n i64}} fn main() effects [allocation trap nontermination-possible] {{{start} 0 while {{dup 2 <}} {{1 + over let c 2 buffer.new 4 buffer.new 31 record.new R let p c if {{p field.take R a buffer.drop}} else {{}} c if {{6 buffer.new p field.init R a}} else {{p field.with R a in {{buffer.len drop}}}} p drop swap not swap}} drop drop}}"
        );
        run(&s, "", &releases);
        let bad = s.replace("c if {6 buffer.new", "true if {6 buffer.new");
        let error = checked(&bad).unwrap_err();
        assert!(
            error.message.contains("O103") || error.message.contains("O104"),
            "{error:?}"
        );
    }
}

#[test]
fn differing_bool_phi_inputs_cannot_manufacture_existing_value_identity() {
    rejected(
        "c if {p field.take Box a buffer.drop} else {} false if {c} else {false} let d d if {7 buffer.new p field.init Box a} else {p field.with Box a in {buffer.len println}}",
        "O103",
    );
}
