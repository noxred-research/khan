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

const NESTED: &str = "record Pair { left Buffer<i64>, right Buffer<i64> } record Outer { pair Pair, marker i64 } fn fill(inout b Buffer<i64>) effects [trap] { b 0 7 buffer.set } fn first(in b Buffer<i64>) -> i64 effects [trap] { b 0 buffer.get } fn pass(take x Outer) -> Outer effects [] { x } fn main() effects [allocation trap host-io] { 1 buffer.new 2 buffer.new record.new Pair 99 record.new Outer let original original field.with Outer pair inout { field.with Pair left inout { fill } } original pass let moved moved field.with Outer pair in { field.with Pair left in { first } } println moved field.get Outer marker println }";

#[test]
fn reference_executes_nested_reborrows_and_whole_owner_moves() {
    let checked = compile(NESTED);
    let mut trace = ResourceTrace::new(16).unwrap();
    let result = khan::eval::execute_with_resource_trace(
        &checked,
        "main",
        vec![],
        &RunLimits::default(),
        &mut trace,
    )
    .unwrap();
    assert_eq!(result.output, "7\n99\n");
    assert_eq!(trace.releases(), &[16, 8]);
}

#[test]
fn record_cleanup_preserves_reverse_fields_and_surrounding_owner_order() {
    for tail in ["", "trap"] {
        let source = format!(
            "record Pair {{ left Buffer<i64>, right Buffer<i64> }} fn main() effects [allocation trap] {{ 3 buffer.new let earlier 2 buffer.new let right 1 buffer.new let left left right record.new Pair let pair {tail} }}"
        );
        let checked = compile(&source);
        let mut trace = ResourceTrace::new(16).unwrap();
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
        assert_eq!(trace.releases(), &[16, 8, 24]);
    }
}

#[test]
fn scoped_temporary_receiver_drops_after_projection_and_reuses_heap() {
    let checked = compile(
        "record Pair { left Buffer<i64>, right Buffer<i64> } fn main() effects [allocation trap] { 1 buffer.new 2 buffer.new record.new Pair field.with Pair left in {buffer.len drop} 3 buffer.new buffer.drop }",
    );
    let mut trace = ResourceTrace::new(16).unwrap();
    khan::eval::execute_with_resource_trace(
        &checked,
        "main",
        vec![],
        &RunLimits::default(),
        &mut trace,
    )
    .unwrap();
    assert_eq!(trace.releases(), &[16, 8, 24]);
}

#[test]
fn host_owned_record_return_is_rejected_before_effects() {
    let checked = compile(
        "record Pair { left Buffer<i64>, right Buffer<i64> } fn make() -> Pair effects [allocation trap host-io] {9 println 1 buffer.new 2 buffer.new record.new Pair} fn main() effects [] {}",
    );
    let mut output = Vec::new();
    let error = khan::eval::execute_with_writer(
        &checked,
        "make",
        vec![],
        &RunLimits::default(),
        &mut output,
    )
    .unwrap_err();
    assert_eq!(error.code, "R010");
    assert!(output.is_empty());
}

#[test]
fn failed_temporary_projection_joins_surrounding_terminal_cleanup_order() {
    let checked = compile(
        "record Pair { left Buffer<i64>, right Buffer<i64> } fn main() effects [allocation trap] { 1 buffer.new 2 buffer.new record.new Pair 3 buffer.new let newer field.with Pair left in {buffer.len drop trap} }",
    );
    let mut trace = ResourceTrace::new(16).unwrap();
    let error = khan::eval::execute_with_resource_trace(
        &checked,
        "main",
        vec![],
        &RunLimits::default(),
        &mut trace,
    )
    .unwrap_err();
    assert_eq!(error.code, "R012");
    assert_eq!(trace.releases(), &[24, 16, 8]);
}

#[test]
fn failed_whole_move_preflight_keeps_temporary_in_terminal_chronology() {
    let source = "record Pair { left Buffer<i64>, right Buffer<i64> } fn main() effects [allocation trap] {1 buffer.new 2 buffer.new record.new Pair 3 buffer.new let newer let pair}";
    let checked = compile(source);
    let mut observed = 0;
    for max_steps in 0..150 {
        let mut trace = ResourceTrace::new(16).unwrap();
        let limits = RunLimits {
            max_steps,
            ..Default::default()
        };
        if let Err(error) =
            khan::eval::execute_with_resource_trace(&checked, "main", vec![], &limits, &mut trace)
            && error.code == "R100"
            && error.message.contains("ownership traversal")
            && error.span.start == source.rfind("let pair").unwrap()
        {
            assert_eq!(trace.releases(), &[24, 16, 8], "limit={max_steps}");
            observed += 1;
        }
    }
    assert!(observed > 0);
}

#[test]
fn trapped_borrowed_temporary_call_keeps_surrounding_cleanup_order() {
    let checked = compile(
        "record Pair {left Buffer<i64>, right Buffer<i64>} fn consume(in pair Pair) effects [trap] {trap} fn main() effects [allocation trap] {1 buffer.new 2 buffer.new record.new Pair 3 buffer.new let newer consume}",
    );
    let mut trace = ResourceTrace::new(16).unwrap();
    let error = khan::eval::execute_with_resource_trace(
        &checked,
        "main",
        vec![],
        &RunLimits::default(),
        &mut trace,
    )
    .unwrap_err();
    assert_eq!(error.code, "R012");
    assert_eq!(trace.releases(), &[24, 16, 8]);
}
