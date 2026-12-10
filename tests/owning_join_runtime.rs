use khan::{
    Limits,
    check::LanguageProfile,
    eval::{ResourceTrace, RunLimits},
};

fn source(flag: bool) -> String {
    format!(
        "record R {{b Buffer<i64>,marker i64}} fn main() effects [allocation trap host-io] {{1 buffer.new 77 record.new R let old 3 buffer.new let newer {flag} if {{old}} else {{old drop 1 buffer.new 88 record.new R}} field.get R marker println 2045 buffer.new buffer.drop}}"
    )
}
fn compile(text: &str) -> khan::CheckedProgram {
    khan::compile_with_profile(
        text,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap()
}
#[test]
fn consuming_owner_phi_is_temporary_and_reuses_the_full_available_heap() {
    for flag in [true, false] {
        let checked = compile(&source(flag));
        let mut trace = ResourceTrace::new(16).unwrap();
        let result = khan::eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &RunLimits {
                max_heap_bytes: 16_384,
                ..Default::default()
            },
            &mut trace,
        )
        .unwrap();
        assert_eq!(result.output, if flag { "77\n" } else { "88\n" });
        assert_eq!(
            trace.releases(),
            if flag {
                &[8, 16360, 24][..]
            } else {
                &[8, 8, 16360, 24][..]
            }
        );
    }
}

#[test]
fn cloned_checked_program_uses_its_own_source_nodes_for_join_moves() {
    let checked = compile(&source(true));
    let clone = checked.clone();
    let mut trace = ResourceTrace::new(16).unwrap();
    khan::eval::execute_with_resource_trace(
        &clone,
        "main",
        vec![],
        &RunLimits {
            max_heap_bytes: 16_384,
            ..Default::default()
        },
        &mut trace,
    )
    .unwrap();
    assert_eq!(trace.releases(), &[8, 16360, 24]);
}

#[test]
fn raw_ast_equal_spans_do_not_alias_distinct_join_sites() {
    use khan::ast::{Block, NodeKind};
    fn clear(block: &mut Block) {
        for node in block {
            node.span = Default::default();
            match &mut node.kind {
                NodeKind::If {
                    then_body,
                    else_body,
                } => {
                    clear(then_body);
                    clear(else_body);
                }
                NodeKind::While { condition, body } => {
                    clear(condition);
                    clear(body);
                }
                NodeKind::FieldWith { body, .. } => clear(body),
                _ => {}
            }
        }
    }
    let mut program = compile("record R {b Buffer<i64>,marker i64} fn main() effects [allocation trap host-io] {1 buffer.new 77 record.new R let old true if {old} else {old drop 1 buffer.new 88 record.new R} field.get R marker println 100 2 buffer.new 99 record.new R let second false if {second} else {second drop 2 buffer.new 101 record.new R} field.get R marker println println}").into_program();
    for function in &mut program.functions {
        clear(&mut function.body);
    }
    let checked = khan::check::check_with_profile(
        program,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    let mut trace = ResourceTrace::new(16).unwrap();
    let cloned = checked.clone();
    let result = khan::eval::execute_with_resource_trace(
        &cloned,
        "main",
        vec![],
        &RunLimits::default(),
        &mut trace,
    )
    .unwrap();
    assert_eq!(result.output, "77\n101\n100\n");
    assert_eq!(trace.releases(), &[8, 16, 16]);
}

#[test]
fn uncalled_join_function_does_not_spend_entry_execution_budget() {
    let checked = compile(
        "record R {b Buffer<i64>,marker i64} fn cold(take x R,b bool)->R effects [allocation trap] {b if {x} else {x drop 1 buffer.new 9 record.new R}} fn main() effects [host-io trap] {42 println}",
    );
    let result = khan::eval::execute(
        &checked,
        "main",
        vec![],
        &RunLimits {
            max_steps: 4,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(result.output, "42\n");
    assert_eq!(result.steps, 3);
}
#[test]
fn failed_callee_join_index_retains_temporary_in_terminal_order() {
    let checked = compile(
        "record R {b Buffer<i64>,marker i64} fn masked(take x R)->R effects [allocation trap] {true if {x} else {x drop 1 buffer.new 9 record.new R}} fn main() effects [allocation trap] {1 buffer.new 7 record.new R 3 buffer.new let newer masked drop}",
    );
    let mut observed = 0;
    for max_steps in 0..200 {
        let mut trace = ResourceTrace::new(16).unwrap();
        if let Err(error) = khan::eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &RunLimits {
                max_steps,
                ..Default::default()
            },
            &mut trace,
        ) && error.code == "R100"
            && error.message.contains("reference join index")
        {
            assert_eq!(trace.releases(), &[24, 8], "limit={max_steps}");
            observed += 1;
        }
    }
    assert!(observed > 0);
}
