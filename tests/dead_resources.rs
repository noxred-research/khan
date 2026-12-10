use khan::{
    CheckedProgram, Diagnostic, Limits, Span,
    ast::{Block, NodeKind},
    check::LanguageProfile,
    eval::{ResourceTrace, RunLimits, execute_with_resource_trace, execute_with_writer},
};

fn compile(source: &str) -> Result<CheckedProgram, Diagnostic> {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
}

fn ownership_error(source: &str, code: &str) {
    let error = compile(source).unwrap_err();
    assert_eq!(error.code, "E0300", "{source}: {error}");
    assert!(error.message.contains(code), "{source}: {error}");
}

#[test]
fn explicit_dead_owners_and_precleanup_prefix_facts_are_checked() {
    for source in [
        "fn main() effects [trap] {trap 1 buffer.new buffer.drop}",
        "fn main() effects [trap] {trap 1 buffer.new trap}",
        "fn main() effects [trap] {trap 1 buffer.new let b b trap b buffer.len drop}",
        "fn main() effects [trap] {trap 1 buffer.new buffer.len drop}",
        "fn main() effects [trap] {trap true if {1 buffer.new let local local} else {2 buffer.new let other other} buffer.drop}",
        "fn main() effects [trap] {trap 1 buffer.new let b b buffer.len drop}",
        "fn main() effects [trap] {trap 1 buffer.new let b b 0 7 buffer.set b 0 buffer.get drop}",
        "fn main() effects [allocation trap] {1 buffer.new let b trap b buffer.len drop}",
        "fn consume(take b Buffer<i64>) effects [] {} fn main() effects [allocation trap] {1 buffer.new let b trap b consume}",
        "fn make() -> Buffer<i64> effects [allocation trap] {1 buffer.new} fn main() effects [trap] {trap make buffer.drop}",
        "fn read(in a Buffer<i64>, in b Buffer<i64>) -> i64 effects [trap] {a buffer.len b buffer.len +} fn main() effects [allocation trap] {1 buffer.new let b trap b b read drop}",
        "fn f(in b Buffer<i64>) effects [trap] {trap b buffer.len drop}",
        "fn f(inout b Buffer<i64>) effects [trap] {trap b 0 7 buffer.set}",
    ] {
        compile(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    }
}

#[test]
fn unused_terminal_named_references_do_not_become_owned_returns() {
    for source in [
        "fn main() effects [trap] {trap 1 buffer.new let b b b}",
        "fn main() effects [allocation trap] {1 buffer.new let b trap b b}",
        "fn f(take b Buffer<i64>) effects [trap] {trap b b}",
        "fn f(in b Buffer<i64>) effects [trap] {trap b b}",
        "fn f(in b Buffer<i64>) -> (Buffer<i64>, Buffer<i64>) effects [trap] {trap b b}",
        "fn main() effects [trap] {true if {trap 1 buffer.new let b b b} else {}}",
        "fn main() effects [trap] {true if {trap 1 buffer.new let b b b} else {trap 1 buffer.new let c c c}}",
        "fn main() effects [trap] {trap while {false} {trap 1 buffer.new let b b b}}",
        "fn main() effects [trap] {trap true if {1 buffer.new let b b b} else {2 buffer.new let c c c}}",
    ] {
        compile(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    }
    // These operands are known deferred references, not Copy operations or a
    // normal owned result. Explicit consumption still invalidates their place.
    ownership_error(
        "fn main() effects [trap] {trap 1 buffer.new let b b b buffer.drop buffer.len drop}",
        "O100",
    );
    ownership_error(
        "fn f() -> (Buffer<i64>, Buffer<i64>) effects [allocation trap] {1 buffer.new let b b b}",
        "O100",
    );
    ownership_error(
        "fn main() effects [trap] {trap true if {1 buffer.new let b b b} else {2 buffer.new let c c c} buffer.drop buffer.drop}",
        "O100",
    );
}

#[test]
fn traps_never_resurrect_dropped_or_moved_names() {
    for tail in [
        "b buffer.drop trap b buffer.len drop",
        "b consume trap b buffer.len drop",
        "trap b buffer.drop b buffer.len drop",
        "trap b buffer.drop trap b buffer.len drop",
        "trap b let c b buffer.len drop",
        "trap b consume b buffer.len drop",
        "trap b consume trap b buffer.len drop",
        "trap b b twice",
    ] {
        ownership_error(
            &format!(
                "fn consume(take b Buffer<i64>) effects [] {{}} fn twice(take a Buffer<i64>, take b Buffer<i64>) effects [] {{}} fn main() effects [allocation trap] {{1 buffer.new let b {tail}}}"
            ),
            "O100",
        );
    }
}

#[test]
fn unreachable_borrows_preserve_capabilities_and_cannot_become_owners() {
    for mode in ["in", "inout"] {
        for tail in ["b consume", "b buffer.drop", "b let moved"] {
            ownership_error(
                &format!(
                    "fn consume(take b Buffer<i64>) effects [] {{}} fn f({mode} b Buffer<i64>) effects [trap] {{trap {tail}}}"
                ),
                "O107",
            );
        }
    }
    for tail in ["b 0 1 buffer.set", "b mutate"] {
        ownership_error(
            &format!(
                "fn mutate(inout b Buffer<i64>) effects [] {{}} fn f(in b Buffer<i64>) effects [trap] {{trap {tail}}}"
            ),
            "O101",
        );
    }
    for inputs in [
        "inout a Buffer<i64>, inout b Buffer<i64>",
        "in a Buffer<i64>, inout b Buffer<i64>",
        "inout a Buffer<i64>, in b Buffer<i64>",
    ] {
        ownership_error(
            &format!(
                "fn alias({inputs}) effects [] {{}} fn main() effects [allocation trap] {{1 buffer.new let b trap b b alias}}"
            ),
            "O101",
        );
    }
}

#[test]
fn dead_copy_constraints_and_scalar_holes_still_reject_affine_values() {
    for source in [
        "fn main() effects [trap] {trap 1 buffer.new dup}",
        "fn main() effects [trap] {trap 1 buffer.new 1 over}",
        "fn consume(take b Buffer<i64>) effects [] {} fn main() effects [trap] {trap consume}",
        "fn main() effects [trap] {trap buffer.len}",
        "fn main() effects [trap] {trap buffer.drop}",
        "word identity infer {let x x} fn main() effects [allocation trap] {1 buffer.new identity buffer.drop trap identity}",
        "fn main() effects [trap] {trap true if {1 buffer.new} else {} buffer.drop}",
        "fn main() effects [trap] {trap true if {} else {1 buffer.new} buffer.drop}",
    ] {
        let error = compile(source).unwrap_err();
        assert_eq!(error.code, "E0205", "{source}: {error}");
    }
}

#[test]
fn terminal_arms_keep_distinct_availability_without_rejecting_unused_owners() {
    let prefix = "fn f(flag bool) effects [allocation trap] {1 buffer.new let a 2 buffer.new let b flag if {a buffer.drop trap} else {b buffer.drop trap}";
    compile(&format!("{prefix}}}")).unwrap();
    for name in ["a", "b"] {
        ownership_error(&format!("{prefix} {name} buffer.len drop}}"), "O100");
    }
    compile(
        "fn main() effects [trap] {trap true if {1 buffer.new} else {2 buffer.new} buffer.drop}",
    )
    .unwrap();
    ownership_error(
        "fn main() effects [trap] {trap 1 buffer.new let b true if {b buffer.drop} else {} b buffer.len drop}",
        "O100",
    );
}

#[test]
fn unreachable_loops_check_backedges_without_running_guest_allocations() {
    for source in [
        "fn main() effects [trap] {trap while {true} {1 buffer.new buffer.drop}}",
        "fn main() effects [trap] {trap while {true} {1 buffer.new let local local buffer.len drop}}",
        "fn main() effects [allocation trap] {1 buffer.new let b trap while {true} {b buffer.len drop}}",
        "fn main() effects [trap] {trap 1 buffer.new while {false} {} buffer.drop}",
        "fn main() effects [trap] {trap while {true} {trap 1 buffer.new buffer.drop}}",
    ] {
        compile(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    }
    ownership_error(
        "fn main() effects [allocation trap] {1 buffer.new let b trap while {true} {b buffer.drop}}",
        "O200",
    );
}

#[test]
fn a_mixed_live_return_still_cannot_export_a_borrowed_owner() {
    ownership_error(
        "fn f(in b Buffer<i64>, flag bool) -> Buffer<i64> effects [trap] {flag if {trap 1 buffer.new buffer.drop} else {b}}",
        "O107",
    );
    compile("fn f(take b Buffer<i64>) -> Buffer<i64> effects [trap] {trap b buffer.len drop}")
        .unwrap();
}

#[test]
fn source_mutation_and_repeated_spans_cannot_reuse_a_dead_validation_certificate() {
    fn same_spans(block: &mut Block) {
        for node in block {
            node.span = Span::default();
            match &mut node.kind {
                NodeKind::If {
                    then_body,
                    else_body,
                } => {
                    same_spans(then_body);
                    same_spans(else_body);
                }
                NodeKind::While { condition, body } => {
                    same_spans(condition);
                    same_spans(body);
                }
                _ => {}
            }
        }
    }
    let checked = compile("fn main() effects [trap] {trap 1 buffer.new let b b buffer.len drop trap b buffer.len drop}").unwrap();
    let mut ast = checked.into_program();
    same_spans(&mut ast.functions[0].body);
    let checked = khan::check::check_with_profile(
        ast,
        &Limits::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap();
    let mut mutated = checked.into_program();
    // Keep every span identical and mutate one resource action in the first tail.
    let read = mutated.functions[0]
        .body
        .iter_mut()
        .find(|node| matches!(&node.kind, NodeKind::Word(word) if word == "buffer.len"))
        .unwrap();
    read.kind = NodeKind::Word("buffer.drop".into());
    let error = khan::check::check_with_profile(
        mutated,
        &Limits::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap_err();
    assert_eq!(error.code, "E0300", "{error}");
    assert!(error.message.contains("O100"), "{error}");

    let checked = compile("fn read(in b Buffer<i64>) effects [] {} fn consume(take b Buffer<i64>) effects [] {} fn main() effects [allocation trap] {1 buffer.new let b trap b read b buffer.len drop}").unwrap();
    for mutate_mode in [false, true] {
        let mut ast = checked.clone().into_program();
        if mutate_mode {
            let function = ast
                .functions
                .iter_mut()
                .find(|function| function.name == "read")
                .unwrap();
            function.params[0].mode = khan::ast::ParameterMode::Take;
            function.input_modes[0] = khan::ast::ParameterMode::Take;
        } else {
            let call = ast
                .functions
                .iter_mut()
                .find(|function| function.name == "main")
                .unwrap()
                .body
                .iter_mut()
                .find(|node| matches!(&node.kind, NodeKind::Word(name) if name == "read"))
                .unwrap();
            call.kind = NodeKind::Word("consume".into());
        }
        khan::check::check_with_profile(
            ast,
            &Limits::default(),
            LanguageProfile::RowEffectsExperiment0,
        )
        .expect_err("mutated source must not reuse its prior resource certificate");
    }
}

#[test]
fn dead_source_work_exhausts_a_budget_and_finishing_budgets_preserve_judgments() {
    let mut source = "fn main() effects [trap] {trap ".to_string();
    source.push_str(&"1 buffer.new buffer.drop ".repeat(100));
    source.push('}');
    let low = Limits {
        max_steps: 100,
        ..Limits::default()
    };
    let error = khan::compile_with_profile(&source, &low, LanguageProfile::RowEffectsExperiment0)
        .unwrap_err();
    assert!(matches!(error.code, "I900" | "O300"), "{error}");
    let base = Limits {
        max_steps: 100_000,
        ..Limits::default()
    };
    let wider = Limits {
        max_steps: 1_000_000,
        ..Limits::default()
    };
    let first =
        khan::compile_with_profile(&source, &base, LanguageProfile::RowEffectsExperiment0).unwrap();
    let second =
        khan::compile_with_profile(&source, &wider, LanguageProfile::RowEffectsExperiment0)
            .unwrap();
    assert_eq!(first, second);
}

fn independent_dead_owners(branches: usize) -> String {
    let mut source = "fn main() effects [trap] {trap ".to_string();
    source.push_str(&"true if {1 buffer.new} else {2 buffer.new} ".repeat(branches));
    source.push_str(&"buffer.drop ".repeat(branches));
    source.push('}');
    source
}

#[test]
fn nominal_dead_alternatives_are_bounded_before_path_multiplication() {
    let source = independent_dead_owners(9);
    let error = compile(&source).unwrap_err();
    assert_eq!(error.code, "O300", "{error}");
    assert!(
        error.message.contains("source") || error.message.contains("alternative"),
        "{error}"
    );

    let source = independent_dead_owners(8);
    let base = Limits {
        max_steps: 200_000,
        ..Limits::default()
    };
    let wider = Limits {
        max_steps: 2_000_000,
        ..Limits::default()
    };
    let first =
        khan::compile_with_profile(&source, &base, LanguageProfile::RowEffectsExperiment0).unwrap();
    // Recheck a real AST: the ordinary checker finishes this budget, then the
    // source resource adapter exhausts its cumulative comparison work.
    let low = Limits {
        max_steps: 100_000,
        ..Limits::default()
    };
    let error = khan::check::check_with_profile(
        first.clone().into_program(),
        &low,
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap_err();
    assert_eq!(error.code, "O300", "{error}");
    assert!(
        error.message.contains("omitted-source resource work")
            || error.message.contains("source resource cursor work"),
        "{error}"
    );
    let second =
        khan::compile_with_profile(&source, &wider, LanguageProfile::RowEffectsExperiment0)
            .unwrap();
    assert_eq!(first.effects(), second.effects());
    assert_eq!(first.signatures(), second.signatures());
    assert_eq!(
        khan::native::emit_llvm(&first, Some("main")).unwrap(),
        khan::native::emit_llvm(&second, Some("main")).unwrap()
    );
}

#[test]
fn long_binding_names_are_charged_before_dead_state_copies() {
    let name = format!("binding_{}", "x".repeat(16_384));
    let mut source = format!("fn main() effects [allocation trap] {{1 buffer.new let {name} trap ");
    source.push_str(&"true if {1 buffer.new} else {2 buffer.new} ".repeat(5));
    source.push_str(&"buffer.drop ".repeat(5));
    source.push('}');
    let bounded = Limits {
        max_source_bytes: source.len() + 1,
        ..Limits::default()
    };
    let error =
        khan::compile_with_profile(&source, &bounded, LanguageProfile::RowEffectsExperiment0)
            .unwrap_err();
    assert_eq!(error.code, "O300", "{error}");
    assert!(
        error.message.contains("name") || error.message.contains("input"),
        "{error}"
    );
    let wider = Limits {
        max_source_bytes: bounded.max_source_bytes * 20,
        ..bounded
    };
    let checked =
        khan::compile_with_profile(&source, &wider, LanguageProfile::RowEffectsExperiment0)
            .unwrap();
    let tenfold = Limits {
        max_source_bytes: wider.max_source_bytes * 10,
        ..wider
    };
    let again =
        khan::compile_with_profile(&source, &tenfold, LanguageProfile::RowEffectsExperiment0)
            .unwrap();
    assert_eq!(checked.effects(), again.effects());
    assert_eq!(
        khan::native::emit_llvm(&checked, Some("main")).unwrap(),
        khan::native::emit_llvm(&again, Some("main")).unwrap()
    );
    let mut trace = ResourceTrace::new(10).unwrap();
    assert_eq!(
        execute_with_resource_trace(&checked, "main", vec![], &RunLimits::default(), &mut trace)
            .unwrap_err()
            .code,
        "R012"
    );
    assert_eq!(trace.releases(), &[8]);
}

#[test]
fn omitted_loop_scalar_constraints_track_hypothetical_continuation() {
    compile("fn main() effects [trap] {trap while {true} {1 drop}}").unwrap();
    let error = compile("fn main() effects [trap] {trap while {true} {1}}").unwrap_err();
    assert_eq!(error.code, "E0208", "{error}");
    assert_eq!(
        compile("fn main() effects [trap] {trap 1 buffer.new while {true} {buffer.drop}}")
            .unwrap_err()
            .code,
        "E0208"
    );
    // A terminal branch is still checked, without supplying values to the live return.
    ownership_error(
        "fn f(flag bool) -> i64 effects [allocation trap] {1 buffer.new let b flag if {trap b buffer.drop b buffer.len drop} else {7}}",
        "O100",
    );
}

#[test]
fn nested_omitted_resources_validate_on_the_normal_test_thread_stack() {
    let mut source = "fn main() effects [trap] {trap ".to_string();
    source.push_str(&"true if {".repeat(90));
    source.push_str("1 buffer.new buffer.drop");
    source.push_str(&"} else {} ".repeat(90));
    source.push('}');
    let checked = compile(&source).unwrap();
    let mut trace = ResourceTrace::new(10).unwrap();
    assert_eq!(
        execute_with_resource_trace(&checked, "main", vec![], &RunLimits::default(), &mut trace)
            .unwrap_err()
            .code,
        "R012"
    );
    assert!(trace.releases().is_empty());
}

#[test]
fn source_only_resource_work_has_no_executable_operations_effects_or_runtime_allocations() {
    let prefix =
        "fn main() effects [allocation trap host-io] {2 buffer.new let live 17 println trap";
    let bare = compile(&format!("{prefix}}}")).unwrap();
    let tail = compile(&format!("{prefix} live buffer.len drop 1000000000 buffer.new let dead dead 0 7 buffer.set dead buffer.drop 99 println}}" )).unwrap();
    assert_eq!(bare.effects(), tail.effects());
    assert_eq!(
        khan::native::emit_llvm(&bare, Some("main")).unwrap(),
        khan::native::emit_llvm(&tail, Some("main")).unwrap()
    );
    assert_eq!(
        bare.resource_ir().functions()["main"]
            .certificate()
            .program(),
        tail.resource_ir().functions()["main"]
            .certificate()
            .program()
    );
    for checked in [&bare, &tail] {
        let mut output = Vec::new();
        let error =
            execute_with_writer(checked, "main", vec![], &RunLimits::default(), &mut output)
                .unwrap_err();
        assert_eq!(error.code, "R012");
        assert_eq!(output, b"17\n");
        let mut trace = ResourceTrace::new(10).unwrap();
        assert_eq!(
            execute_with_resource_trace(checked, "main", vec![], &RunLimits::default(), &mut trace)
                .unwrap_err()
                .code,
            "R012"
        );
        assert_eq!(trace.releases(), &[16]);
        assert!(!trace.truncated());
    }
}
