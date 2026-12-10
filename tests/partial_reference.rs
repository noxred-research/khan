use khan::{
    Limits,
    check::LanguageProfile,
    eval::{ResourceTrace, RunLimits},
};

fn compile(source: &str) -> khan::CheckedProgram {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap()
}

fn execute(source: &str, output: &str, releases: &[usize]) {
    let checked = compile(source);
    let mut trace = ResourceTrace::new(64).unwrap();
    let result = khan::eval::execute_with_resource_trace(
        &checked,
        "main",
        vec![],
        &RunLimits::default(),
        &mut trace,
    )
    .unwrap();
    assert_eq!(result.output, output);
    assert_eq!(trace.releases(), releases);
}

#[test]
fn middle_extraction_keeps_parent_and_reverse_present_fields() {
    execute(
        "record Trio {left Buffer<i64>, middle Buffer<i64>, right Buffer<i64>} fn main() effects [allocation trap] {1 buffer.new 2 buffer.new 3 buffer.new record.new Trio let p p field.take Trio middle let child}",
        "",
        &[16, 24, 8],
    );
}

#[test]
fn all_resource_fields_can_be_holes_while_copy_marker_remains_readable() {
    execute(
        "record Pair {left Buffer<i64>, right Buffer<i64>, marker i64} fn main() effects [allocation trap host-io] {1 buffer.new 2 buffer.new 99 record.new Pair let p p field.take Pair left let left p field.take Pair right let right p field.get Pair marker println}",
        "99\n",
        &[16, 8],
    );
}

#[test]
fn copy_hole_is_restored_and_owner_hole_is_reinitialized() {
    execute(
        "record R {data Buffer<i64>, marker i64} fn main() effects [allocation trap host-io] {1 buffer.new 77 record.new R let p p field.take R marker println 99 p field.init R marker p field.get R marker println p field.take R data buffer.drop 2 buffer.new p field.init R data p field.with R data in {buffer.len println}}",
        "77\n99\n2\n",
        &[8, 16],
    );
}

#[test]
fn replacement_preserves_parent_chronology_on_success_and_trap() {
    for tail in ["", "trap"] {
        let source = format!(
            "record Pair {{left Buffer<i64>, right Buffer<i64>}} fn main() effects [allocation trap] {{1 buffer.new 2 buffer.new record.new Pair let p 3 buffer.new let newer 5 buffer.new p field.replace Pair left {tail}}}"
        );
        let checked = compile(&source);
        let mut trace = ResourceTrace::new(64).unwrap();
        let result = khan::eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &RunLimits::default(),
            &mut trace,
        );
        if tail.is_empty() {
            result.unwrap();
        } else {
            assert_eq!(result.unwrap_err().code, "R012");
        }
        assert_eq!(trace.releases(), &[8, 24, 16, 40]);
    }
}

#[test]
fn temporary_take_cleans_remaining_parent_before_child() {
    execute(
        "record Pair {left Buffer<i64>, right Buffer<i64>} fn main() effects [allocation trap] {1 buffer.new 2 buffer.new record.new Pair field.take Pair left buffer.drop}",
        "",
        &[16, 8],
    );
}

#[test]
fn nested_extraction_and_reinstallation_keep_copy_and_empty_fields() {
    execute(
        "record Empty {} record Inner {data Buffer<i64>, marker i64, empty Empty} record Outer {inner Inner, tail Buffer<i64>} fn main() effects [allocation trap host-io] {1 buffer.new 77 record.new Empty record.new Inner 2 buffer.new record.new Outer let p p field.take Outer inner let child child field.take Inner data buffer.drop child field.get Inner marker println child field.get Inner empty drop 3 buffer.new child field.init Inner data child p field.init Outer inner p field.with Outer inner in {field.with Inner data in {buffer.len println}}}",
        "77\n3\n",
        &[8, 16, 24],
    );
}

#[test]
fn extracted_child_survives_call_and_temporary_parent_is_cleaned_first() {
    execute(
        "record Pair {left Buffer<i64>, right Buffer<i64>} fn pass(take b Buffer<i64>) -> Buffer<i64> effects [] {b} fn main() effects [allocation trap host-io] {1 buffer.new 2 buffer.new record.new Pair field.take Pair left pass let child child buffer.len println}",
        "1\n",
        &[16, 8],
    );
}

#[test]
fn failure_preflights_preserve_terminal_parent_and_incoming_chronology() {
    let source = "record Pair {left Buffer<i64>, right Buffer<i64>} fn main() effects [allocation trap] {1 buffer.new 2 buffer.new record.new Pair let p 3 buffer.new let newer 5 buffer.new p field.replace Pair left}";
    let checked = compile(source);
    let action_start = source.find("field.replace").unwrap();
    let mut failures = 0;
    for max_steps in 0..500 {
        let mut trace = ResourceTrace::new(64).unwrap();
        let limits = RunLimits {
            max_steps,
            ..Default::default()
        };
        if let Err(error) =
            khan::eval::execute_with_resource_trace(&checked, "main", vec![], &limits, &mut trace)
            && error.code == "R100"
            && error.message.contains("ownership traversal")
            && error.span.start == action_start
        {
            assert_eq!(trace.releases(), &[40, 24, 16, 8], "limit={max_steps}");
            failures += 1;
        }
    }
    assert!(failures > 5, "must exercise actual field staging failures");
}

#[test]
fn actual_field_authority_uses_preorder_identity_for_equal_spans_and_clones() {
    let source = "record Pair {left Buffer<i64>, right Buffer<i64>, marker i64} fn main() effects [allocation trap host-io] {1 buffer.new 2 buffer.new 77 record.new Pair let p p field.take Pair left buffer.drop p field.take Pair right buffer.drop 3 buffer.new p field.init Pair left 4 buffer.new p field.init Pair right 99 p field.replace Pair marker p field.get Pair marker println}";
    let mut program = compile(source).into_program();
    fn zero(block: &mut khan::ast::Block) {
        for node in block {
            node.span = Default::default();
            match &mut node.kind {
                khan::ast::NodeKind::If {
                    then_body,
                    else_body,
                } => {
                    zero(then_body);
                    zero(else_body);
                }
                khan::ast::NodeKind::While { condition, body } => {
                    zero(condition);
                    zero(body);
                }
                khan::ast::NodeKind::FieldWith { body, .. } => zero(body),
                _ => {}
            }
        }
    }
    for function in &mut program.functions {
        zero(&mut function.body);
    }
    let checked = khan::check::check_with_profile(
        program,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    for checked in [checked.clone(), checked] {
        let mut trace = ResourceTrace::new(64).unwrap();
        let result = khan::eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &RunLimits::default(),
            &mut trace,
        )
        .unwrap();
        assert_eq!(result.output, "99\n");
        assert_eq!(trace.releases(), &[8, 16, 32, 24]);
    }
}

#[test]
fn disjoint_borrow_remains_live_across_sibling_replacement() {
    execute(
        "record Pair {left Buffer<i64>, right Buffer<i64>} fn main() effects [allocation trap host-io] {1 buffer.new 2 buffer.new record.new Pair let p p field.with Pair left inout {3 buffer.new p field.replace Pair right 0 77 buffer.set} p field.with Pair left in {0 buffer.get println} p field.with Pair right in {buffer.len println}}",
        "77\n3\n",
        &[16, 24, 8],
    );
}

#[test]
fn partial_parent_scope_returns_full_configured_payload_quota() {
    let checked = compile(
        "record Pair {left Buffer<i64>, right Buffer<i64>} fn main() effects [allocation trap] {true if {1 buffer.new 2 buffer.new record.new Pair let p p field.take Pair left buffer.drop p field.take Pair right buffer.drop} else {} 2048 buffer.new buffer.drop}",
    );
    let mut trace = ResourceTrace::new(16).unwrap();
    let limits = RunLimits {
        max_heap_bytes: 16_384,
        ..Default::default()
    };
    khan::eval::execute_with_resource_trace(&checked, "main", vec![], &limits, &mut trace).unwrap();
    assert_eq!(trace.releases(), &[8, 16, 16_384]);
}

#[test]
fn cold_field_action_functions_cost_no_reference_index_work() {
    let checked = compile(
        "record R {data Buffer<i64>} fn unused(take p R) effects [] {p field.take R data buffer.drop} fn main() effects [trap host-io] {42 println}",
    );
    let limits = RunLimits {
        max_steps: 4,
        ..Default::default()
    };
    let result = khan::eval::execute(&checked, "main", vec![], &limits).unwrap();
    assert_eq!(result.output, "42\n");
    assert_eq!(result.steps, 3);
}

#[test]
fn local_partial_move_retains_holes_until_restored_before_full_call() {
    execute(
        "record Pair {left Buffer<i64>, right Buffer<i64>} fn consume(take p Pair) effects [] {} fn main() effects [allocation trap host-io] {1 buffer.new 2 buffer.new record.new Pair let original original field.take Pair left buffer.drop original let moved moved field.with Pair right in {buffer.len println} 3 buffer.new moved field.init Pair left moved consume}",
        "2\n",
        &[8, 16, 24],
    );
}
