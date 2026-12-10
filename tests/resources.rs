use khan::{
    compile,
    eval::{RunLimits, Value, execute},
};

#[test]
fn owned_buffers_are_initialized_and_borrowed_calls_mutate_the_same_storage() {
    let source = "fn write(inout b Buffer<i64>){ b 0 42 buffer.set } fn read(in b Buffer<i64>)->i64 { b 0 buffer.get } fn main()->i64 { 2 buffer.new let b b write b read }";
    let program = compile(source).unwrap();
    assert_eq!(
        execute(&program, "main", vec![], &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(42)]
    );
}

#[test]
fn move_and_alias_errors_are_rejected_by_resource_ir() {
    let moved = "fn identity(take b Buffer<i64>)->Buffer<i64>{b} fn main()->i64{2 buffer.new let b b identity drop b buffer.len}";
    let error = compile(moved).unwrap_err();
    assert_eq!(error.code, "E0300");
    assert!(error.message.contains("O100"));
    let alias =
        "fn use(in a Buffer<i64>,inout b Buffer<i64>){} fn main(){2 buffer.new let b b b use}";
    assert!(compile(alias).unwrap_err().message.contains("O101"));
}

#[test]
fn returned_heap_owner_survives_lexical_cleanup_and_take_calls() {
    let source = "fn identity(take b Buffer<i64>)->Buffer<i64>{b} fn make()->Buffer<i64>{3 buffer.new let b b 1 7 buffer.set b identity}";
    let checked = compile(source).unwrap();
    let result = execute(&checked, "make", vec![], &RunLimits::default()).unwrap();
    assert_eq!(result.values[0].as_buffer(), Some([0, 7, 0].as_slice()));
    let returned = checked.resource_ir().functions()["make"]
        .certificate()
        .exit_summaries()[0]
        .returned_allocations;
    assert_eq!(returned, 1);
    assert_eq!(
        compile("fn escape(in b Buffer<i64>)->Buffer<i64>{b}")
            .unwrap_err()
            .code,
        "E0300"
    );
    assert!(
        compile("fn escape(inout b Buffer<i64>)->Buffer<i64>{b}")
            .unwrap_err()
            .message
            .contains("O107")
    );
}

#[test]
fn modes_are_resolved_before_moves_and_shared_inputs_may_alias() {
    let source = "fn twice(in a Buffer<i64>,in b Buffer<i64>)->i64{a buffer.len b buffer.len +} fn main()->i64{2 buffer.new let b b b twice}";
    assert_eq!(
        execute(
            &compile(source).unwrap(),
            "main",
            vec![],
            &RunLimits::default()
        )
        .unwrap()
        .values,
        vec![Value::I64(4)]
    );
    for signature in [
        "in a Buffer<i64>,take b Buffer<i64>",
        "take a Buffer<i64>,in b Buffer<i64>",
        "inout a Buffer<i64>,inout b Buffer<i64>",
    ] {
        assert!(
            compile(&format!(
                "fn use({signature}){{}} fn main(){{1 buffer.new let b b b use}}"
            ))
            .is_err()
        );
    }
    assert!(
        compile("fn invalid(in b Buffer<i64>){b 0 1 buffer.set}")
            .unwrap_err()
            .message
            .contains("O101")
    );
}

#[test]
fn nested_reborrows_preserve_the_original_allocation() {
    let source = "fn write(inout b Buffer<i64>){b 0 19 buffer.set} fn forward(inout b Buffer<i64>){b write} fn read(in b Buffer<i64>)->i64{b 0 buffer.get} fn main()->i64{1 buffer.new let b b forward b read}";
    assert_eq!(
        execute(
            &compile(source).unwrap(),
            "main",
            vec![],
            &RunLimits::default()
        )
        .unwrap()
        .values,
        vec![Value::I64(19)]
    );
}

#[test]
fn explicit_binding_moves_and_noncopy_operations_are_checked() {
    let moved = "fn main()->i64{2 buffer.new let b b let c c buffer.len}";
    assert_eq!(
        execute(
            &compile(moved).unwrap(),
            "main",
            vec![],
            &RunLimits::default()
        )
        .unwrap()
        .values,
        vec![Value::I64(2)]
    );
    assert!(
        compile("fn main(){1 buffer.new let b b let c b buffer.drop}")
            .unwrap_err()
            .message
            .contains("O100")
    );
    assert_eq!(
        compile("fn main(){1 buffer.new dup drop drop}")
            .unwrap_err()
            .code,
        "E0205"
    );
    assert_eq!(
        compile("fn main(){1 buffer.new 1 over drop drop drop}")
            .unwrap_err()
            .code,
        "E0205"
    );
    assert_eq!(
        compile("fn invalid(b Buffer<i64>){}").unwrap_err().code,
        "E0106"
    );
}

#[test]
fn branches_and_loops_use_cfg_resource_state_agreement() {
    let source = "fn main(flag bool)->i64{1 buffer.new let b flag if{b 0 7 buffer.set}else{b 0 9 buffer.set} b 0 buffer.get}";
    let checked = compile(source).unwrap();
    for (flag, expected) in [(true, 7), (false, 9)] {
        assert_eq!(
            execute(
                &checked,
                "main",
                vec![Value::Bool(flag)],
                &RunLimits::default()
            )
            .unwrap()
            .values,
            vec![Value::I64(expected)]
        );
    }
    assert!(
        compile("fn main(flag bool){1 buffer.new let b flag if{b buffer.drop}else{}}")
            .unwrap_err()
            .message
            .contains("O200")
    );
    assert!(
        compile("fn main(){1 buffer.new let b while{true}{b buffer.drop}}")
            .unwrap_err()
            .message
            .contains("O200")
    );
}

#[test]
fn loop_scope_destruction_releases_heap_budget_each_iteration() {
    let source = "fn main()->i64{1 buffer.new let outer 100 while{dup 0 >}{1 buffer.new let temp temp 0 8 buffer.set 1 -} drop outer 0 buffer.get}";
    let limits = RunLimits {
        max_heap_bytes: 16,
        ..RunLimits::default()
    };
    assert_eq!(
        execute(&compile(source).unwrap(), "main", vec![], &limits)
            .unwrap()
            .values,
        vec![Value::I64(0)]
    );
}

#[test]
fn bounds_and_heap_fail_before_invalid_memory_access() {
    for source in [
        "fn main()->i64{0 buffer.new 0 buffer.get}",
        "fn main()->i64{1 buffer.new -1 buffer.get}",
        "fn main(){1 buffer.new 1 2 buffer.set}",
    ] {
        assert_eq!(
            execute(
                &compile(source).unwrap(),
                "main",
                vec![],
                &RunLimits::default()
            )
            .unwrap_err()
            .code,
            "R005"
        );
    }
    for source in [
        "fn main(){-1 buffer.new drop}",
        "fn main(){9223372036854775807 buffer.new drop}",
        "fn main(){3 buffer.new drop}",
    ] {
        let limits = RunLimits {
            max_heap_bytes: 16,
            ..RunLimits::default()
        };
        assert_eq!(
            execute(&compile(source).unwrap(), "main", vec![], &limits)
                .unwrap_err()
                .code,
            "R105"
        );
    }
}

#[test]
fn source_pipeline_exposes_verified_real_resource_operations() {
    use khan::ownership::{InputKind, Op};
    let checked = compile(
        "fn peek(in b Buffer<i64>)->i64{b 0 buffer.get} fn main()->i64{1 buffer.new let b b peek}",
    )
    .unwrap();
    let peek = checked.resource_ir().functions()["peek"].certificate();
    assert_eq!(peek.inputs()[0].kind, InputKind::Shared);
    assert!(
        !peek
            .program()
            .blocks
            .iter()
            .flat_map(|b| &b.operations)
            .any(|op| matches!(op, Op::Allocate { .. }))
    );
    let main = &checked.resource_ir().functions()["main"];
    let ops: Vec<_> = main
        .certificate()
        .program()
        .blocks
        .iter()
        .flat_map(|b| &b.operations)
        .collect();
    assert!(ops.iter().any(|op| matches!(op, Op::Allocate { .. })));
    assert!(ops.iter().any(|op| matches!(op, Op::Borrow { .. })));
    assert!(
        ops.iter()
            .any(|op| matches!(op,Op::CallBoundary{callee,..} if callee=="peek"))
    );
    assert!(ops.iter().any(|op| matches!(op, Op::DropIfLive { .. })));
    assert_eq!(main.locations().len(), ops.len());
}

#[test]
fn caller_contract_does_not_hide_an_invalid_callee_body() {
    let source =
        "fn main()->Buffer<i64>{1 buffer.new invalid} fn invalid(in b Buffer<i64>)->Buffer<i64>{b}";
    assert!(compile(source).unwrap_err().message.contains("O107"));
}

#[test]
fn host_owned_values_are_independent_and_word_inputs_transfer() {
    use khan::resources::OwnedBuffer;
    let program=compile("word passthrough[Buffer<i64> -- Buffer<i64>]{} fn mutate(take b Buffer<i64>)->Buffer<i64>{b 0 12 buffer.set b passthrough}").unwrap();
    let original = Value::Buffer(OwnedBuffer::from_vec(vec![1, 2]));
    let result = execute(
        &program,
        "mutate",
        vec![original.clone()],
        &RunLimits::default(),
    )
    .unwrap();
    assert_eq!(original.as_buffer(), Some([1, 2].as_slice()));
    assert_eq!(result.values[0].as_buffer(), Some([12, 2].as_slice()));
}

#[test]
fn borrowed_input_cannot_escape_in_an_abandoned_async_job() {
    use khan::ownership::*;
    let program = OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![BasicBlock {
            id: BlockId(0),
            operations: vec![
                Op::Submit {
                    job: JobId(1),
                    reads: vec![Place(1)],
                    writes: vec![],
                },
                Op::Abandon { job: JobId(1) },
            ],
            terminator: Terminator::Return,
        }],
    };
    let inputs = [Input {
        place: Place(1),
        kind: InputKind::Shared,
        capabilities: Capabilities {
            transfer: true,
            share: true,
        },
    }];
    assert_eq!(
        verify_with_inputs(&program, &inputs, &VerificationLimits::default())
            .unwrap_err()
            .code,
        "O201"
    );
}

#[test]
fn executable_buffer_example_runs_through_the_production_cli() {
    let source = include_str!("../examples/buffers.kh");
    let checked = compile(source).unwrap();
    assert_eq!(
        execute(&checked, "main", vec![], &RunLimits::default())
            .unwrap()
            .output,
        "10\n4\n4\n"
    );
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/buffers.kh");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("run")
        .arg(path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "10\n4\n4\n");
}

#[test]
fn cleanup_after_both_consuming_branches_restores_the_heap_budget() {
    let checked=compile("fn main(flag bool)->i64{1 buffer.new let b flag if{b buffer.drop}else{b buffer.drop} 1 buffer.new buffer.len}").unwrap();
    let limits = RunLimits {
        max_heap_bytes: 8,
        ..RunLimits::default()
    };
    for flag in [true, false] {
        assert_eq!(
            execute(&checked, "main", vec![Value::Bool(flag)], &limits)
                .unwrap()
                .values,
            vec![Value::I64(1)]
        );
    }
}

#[test]
fn borrowed_temporaries_are_released_after_calls_in_a_loop() {
    let checked=compile("fn length(in b Buffer<i64>)->i64{b buffer.len} fn main(){100 while{dup 0 >}{1 buffer.new length drop 1 -} drop}").unwrap();
    let limits = RunLimits {
        max_heap_bytes: 8,
        ..RunLimits::default()
    };
    assert!(
        execute(&checked, "main", vec![], &limits)
            .unwrap()
            .values
            .is_empty()
    );
}

#[test]
fn nested_resource_errors_propagate_without_rolling_back_output() {
    use khan::eval::execute_with_writer;
    let checked=compile("fn fail(inout b Buffer<i64>){9 println b 1 3 buffer.set} fn main(){1 buffer.new let b b fail}").unwrap();
    let mut output = Vec::new();
    let error = execute_with_writer(&checked, "main", vec![], &RunLimits::default(), &mut output)
        .unwrap_err();
    assert_eq!(error.code, "R005");
    assert_eq!(output, b"9\n");
}

#[test]
fn source_buffers_emit_the_explicit_checked_resource_host_abi() {
    let checked = compile("fn main()->i64{1 buffer.new buffer.len}").unwrap();
    let ir = khan::native::emit_llvm(&checked, Some("main")).unwrap();
    assert!(ir.contains("call i64 @khan_buffer_new"));
    assert!(ir.contains("call i64 @khan_buffer_len"));
    assert!(ir.contains("call void @khan_buffer_drop"));
}
