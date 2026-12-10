use khan::{
    Limits,
    ast::{
        ControlExpr, ControlType, CpuAtomicOperation, CpuOperation, Declaration, InterfaceExpr,
        InterfaceSort, NodeKind, ParameterMode, Type, TypeExpr,
    },
    check::LanguageProfile,
    cpu_atomic_contract::{Order, Scope},
    type_context::TypeDefinition,
};

fn parse(text: &str) -> Result<khan::ast::SourceProgram, khan::Diagnostic> {
    let limits = Limits::default();
    let tokens = khan::lexer::lex(text, &limits)?;
    khan::parser::parse_source_with_identity(
        &tokens,
        &limits,
        LanguageProfile::CpuConcurrencyExperiment0,
        khan::digest::sha256_bytes(text.as_bytes()),
    )
}

#[test]
fn concrete_interfaces_keep_controls_worker_arguments_and_modes_separate() {
    let source = parse("fn worker(x i64)->(i64,bool) effects []{x true} fn relay(take h Task[worker []], in s Sender[i64], inout r Receiver[i64])->(TaskOutcome[worker []],TaskError) effects []{}").unwrap();
    let Declaration::Function(relay) = &source.declarations[1] else {
        panic!("function")
    };
    assert_eq!(
        relay.input_modes,
        [ParameterMode::Take, ParameterMode::In, ParameterMode::InOut]
    );
    assert_eq!(relay.outputs.len(), 2);
    assert!(
        relay
            .inputs
            .iter()
            .chain(&relay.outputs)
            .all(|sort| matches!(sort, InterfaceSort::Control(_)))
    );
    let InterfaceSort::Control(reference) = relay.inputs[0] else {
        panic!("control")
    };
    let ControlType::Task(worker) = &source.controls[reference.0] else {
        panic!("task")
    };
    assert_eq!(worker.callee, "worker");
    assert!(worker.type_arguments.is_empty());
    assert!(worker.span.start < worker.span.end);
    let Declaration::Function(worker) = &source.declarations[0] else {
        panic!("worker")
    };
    assert_eq!(
        worker.outputs,
        [
            InterfaceSort::Data(Type::I64),
            InterfaceSort::Data(Type::Bool)
        ]
    );
}

#[test]
fn generic_control_payloads_remain_symbolic_data_arguments() {
    let source = parse("word relay generic [T] where [T Transfer T Share] [take Sender[T] -- Receiver[T]] effects []{}").unwrap();
    assert!(source.controls.is_empty());
    let Declaration::GenericWord(word) = &source.declarations[0] else {
        panic!("generic word")
    };
    let InterfaceExpr::Control(input) = word.inputs[0] else {
        panic!("control input")
    };
    let InterfaceExpr::Control(output) = word.outputs[0] else {
        panic!("control output")
    };
    assert_eq!(
        source.control_expressions[input.0],
        ControlExpr::Sender(TypeExpr::Parameter(0))
    );
    assert_eq!(
        source.control_expressions[output.0],
        ControlExpr::Receiver(TypeExpr::Parameter(0))
    );
    assert!(
        word.binders[0]
            .bounds
            .contains(khan::ast::TypeConstraint::Transfer)
    );
    assert!(
        word.binders[0]
            .bounds
            .contains(khan::ast::TypeConstraint::Share)
    );
}

#[test]
fn scope_channel_and_outcome_grammar_keeps_every_recursive_arm() {
    let source = parse("fn worker() effects []{} fn main() effects []{1 task.scope s {task.spawn s worker [] task.spawn.match {task.join task.join.match {} {} {task.error.propagate}} {} {} {} {} {} 2 channel.new s [i64] channel.send [i64] channel.try_send [i64] channel.receive [i64] channel.try_receive [i64] channel.sender.fork [i64] channel.sender.close [i64] channel.receiver.close [i64] channel.send.match {} {} {} {} {} channel.receive.match {} {} {} {} {} task.cancel s task.cancel.current task.cancelled task.wait_cancelled}}").unwrap();
    let Declaration::Function(main) = &source.declarations[1] else {
        panic!("main")
    };
    let NodeKind::Cpu(CpuOperation::Scope { name, body }) = &main.body[1].kind else {
        panic!("scope")
    };
    assert_eq!(name, "s");
    let NodeKind::Cpu(CpuOperation::Match { arms, .. }) = &body[1].kind else {
        panic!("spawn match")
    };
    assert_eq!(arms.len(), 6);
    let NodeKind::Cpu(CpuOperation::Match { arms, .. }) = &arms[0][1].kind else {
        panic!("join match")
    };
    assert_eq!(arms.len(), 3);
    assert!(matches!(
        arms[2][0].kind,
        NodeKind::Cpu(CpuOperation::ErrorPropagate)
    ));
    assert_eq!(
        body.iter()
            .filter(|node| matches!(node.kind, NodeKind::Cpu(CpuOperation::Channel { .. })))
            .count(),
        7
    );
    assert_eq!(body.iter().filter(|node| matches!(&node.kind, NodeKind::Cpu(CpuOperation::Match { arms, .. }) if arms.len() == 5)).count(), 2);
}

#[test]
fn atomic_source_uses_distinct_real_data_descriptors_and_static_operands() {
    let source = parse("record Cells {process Atomic[i32], local ThreadAtomic[bool]} fn main() effects []{0i32 atomic.new [i32] scope.process atomic.load [i32] order.acquire scope.process atomic.compare_exchange_weak [i32] order.acq_rel order.acquire scope.process false atomic.new [bool] scope.thread atomic.fetch_not [bool] order.relaxed scope.thread}").unwrap();
    assert!(
        source
            .types
            .types
            .contains(&TypeDefinition::ProcessAtomic { scalar: Type::I32 })
    );
    assert!(
        source
            .types
            .types
            .contains(&TypeDefinition::ThreadAtomic { scalar: Type::Bool })
    );
    let Declaration::Function(main) = &source.declarations[0] else {
        panic!("main")
    };
    assert!(matches!(
        main.body[3].kind,
        NodeKind::Cpu(CpuOperation::Atomic {
            operation: CpuAtomicOperation::CompareExchangeWeak,
            scalar: TypeExpr::Ground(Type::I32),
            scope: Scope::Process,
            order: Some(Order::AcqRel),
            failure_order: Some(Order::Acquire),
        })
    ));
    assert!(source.controls.is_empty());
}

#[test]
fn controls_never_enter_data_arguments_fields_or_payloads() {
    for text in [
        "fn main() effects []{1 channel.new s [Sender[i64]]}",
        "record Bad {value TaskError} fn main() effects []{}",
        "fn main() effects []{local.shared.empty [TaskError]}",
        "word id generic [T] where [T Transfer] [T -- T] effects []{} fn main() effects []{generic.call id [TaskError]}",
        "fn main() effects []{task.spawn s worker [Sender[i64]]}",
    ] {
        assert!(parse(text).is_err(), "{text}");
    }
}

#[test]
fn invalid_atomic_static_operands_reject_even_in_omitted_template_source() {
    for operation in [
        "atomic.load [i64] order.release scope.process",
        "atomic.store [i64] order.acquire scope.process",
        "atomic.compare_exchange [i32] order.release order.acquire scope.process",
        "atomic.compare_exchange_weak [i32] order.seq_cst order.acq_rel scope.process",
        "atomic.load [i64] scope.process",
        "atomic.new [f64] scope.process",
        "atomic.fetch_add [bool] order.relaxed scope.process",
        "atomic.fetch_not [i32] order.relaxed scope.process",
        "atomic.load [T] order.relaxed scope.process",
        "atomic.load [i64] order.relaxed scope.device",
    ] {
        let text = format!(
            "word unused generic [T] where [T Transfer] [--] effects []{{trap 1 task.scope s {{{operation}}}}}"
        );
        assert!(parse(&text).is_err(), "{operation}");
    }
}

#[test]
fn old_sharing_profile_does_not_gain_numeric_atomic_payload_syntax() {
    let text = "record Cell {value Atomic[i64]} fn main() effects []{}";
    let limits = Limits::default();
    let tokens = khan::lexer::lex(text, &limits).unwrap();
    assert!(
        khan::parser::parse_source(
            &tokens,
            &limits,
            LanguageProfile::SharedOwnershipExperiment0
        )
        .is_err()
    );
    assert!(
        khan::shared_source_types::compile(
            "record Cell {value Atomic[i64]}",
            &["Cell"],
            &Default::default()
        )
        .is_err()
    );
}

#[test]
fn parsed_cpu_indexes_do_not_mint_executable_authority() {
    let source = parse("fn main() effects []{}").unwrap();
    let program = khan::ast::Program {
        types: source.types,
        controls: source.controls,
        type_origins: source.type_origins,
        functions: source
            .declarations
            .into_iter()
            .map(|declaration| match declaration {
                Declaration::Function(function) => function,
                Declaration::GenericWord(_) => panic!("unexpected template"),
            })
            .collect(),
    };
    assert!(
        khan::check::check_with_profile(
            program,
            &Limits::default(),
            LanguageProfile::CpuConcurrencyExperiment0
        )
        .is_err()
    );
}

#[test]
fn old_profiles_keep_numeric_atomic_constructor_spellings_available_to_user_types() {
    let text = "record Atomic {value i64} record ThreadAtomic {value i64} fn consume(take a Atomic, take b ThreadAtomic) effects []{a drop b drop}";
    let limits = Limits::default();
    let tokens = khan::lexer::lex(text, &limits).unwrap();
    let source = khan::parser::parse_source(
        &tokens,
        &limits,
        LanguageProfile::SharedOwnershipExperiment0,
    )
    .unwrap();
    assert_eq!(source.constructors.declarations[0].name, "Atomic");
    assert_eq!(source.constructors.declarations[1].name, "ThreadAtomic");
    assert!(!source.types.types.iter().any(|definition| matches!(
        definition,
        TypeDefinition::ProcessAtomic { .. } | TypeDefinition::ThreadAtomic { .. }
    )));
}

#[test]
fn every_atomic_word_has_its_exact_operation_and_mandatory_scope() {
    use CpuAtomicOperation::*;
    for (name, expected) in [
        ("new", New),
        ("load", Load),
        ("store", Store),
        ("exchange", Exchange),
        ("compare_exchange", CompareExchange),
        ("compare_exchange_weak", CompareExchangeWeak),
        ("fetch_add", FetchAdd),
        ("fetch_sub", FetchSub),
        ("fetch_mul", FetchMul),
        ("fetch_div", FetchDiv),
        ("fetch_rem", FetchRem),
        ("fetch_shl", FetchShl),
        ("fetch_shr", FetchShr),
        ("fetch_and", FetchAnd),
        ("fetch_or", FetchOr),
        ("fetch_xor", FetchXor),
        ("fetch_neg", FetchNeg),
        ("fetch_not", FetchNot),
    ] {
        let scalar = if expected == FetchNot { "bool" } else { "i64" };
        let orders = match expected {
            New => "",
            CompareExchange | CompareExchangeWeak => "order.seq_cst order.acquire ",
            _ => "order.seq_cst ",
        };
        let source = parse(&format!(
            "fn main() effects []{{atomic.{name} [{scalar}] {orders}scope.process}}"
        ))
        .unwrap();
        let Declaration::Function(main) = &source.declarations[0] else {
            panic!("main")
        };
        let NodeKind::Cpu(CpuOperation::Atomic {
            operation, scope, ..
        }) = main.body[0].kind
        else {
            panic!("atomic")
        };
        assert_eq!(operation, expected);
        assert_eq!(scope, Scope::Process);
    }
}

#[test]
fn unused_atomic_constructor_templates_require_universal_supported_scalar_bounds() {
    for bounds in ["", "T Copy", "T Numeric", "T Transfer T Share"] {
        let text = format!(
            "record Cell generic [T] where [{bounds}] {{value Atomic[T]}} fn main() effects []{{}}"
        );
        assert!(parse(&text).is_err(), "{bounds}");
    }
    let source = parse("record Cell generic [T] where [T Integer] {value Atomic[T]} fn consume(take first Cell[i32], take second Cell[i64]) effects []{first drop second drop}").unwrap();
    assert!(
        source
            .types
            .types
            .contains(&TypeDefinition::ProcessAtomic { scalar: Type::I32 })
    );
    assert!(
        source
            .types
            .types
            .contains(&TypeDefinition::ProcessAtomic { scalar: Type::I64 })
    );
}

#[test]
fn synchronous_control_loans_keep_whole_input_relative_relations() {
    let source = parse("fn view(in sender Sender[i64])->in sender Sender[i64] effects []{sender} fn mutable(inout receiver Receiver[i64])->inout receiver Receiver[i64] effects []{receiver} word generic_view generic [T] where [T Transfer] [in Sender[T] -- in arg0 Sender[T]] effects []{}").unwrap();
    for (index, mode) in [ParameterMode::In, ParameterMode::InOut]
        .into_iter()
        .enumerate()
    {
        let Declaration::Function(function) = &source.declarations[index] else {
            panic!("function")
        };
        assert!(matches!(function.outputs[0], InterfaceSort::Control(_)));
        let loan = function.result_loans[0].as_ref().unwrap();
        assert_eq!(loan.input, 0);
        assert_eq!(loan.mode, mode);
        assert!(loan.path.is_empty());
    }
    let Declaration::GenericWord(word) = &source.declarations[2] else {
        panic!("generic")
    };
    assert!(matches!(word.outputs[0], InterfaceExpr::Control(_)));
    let loan = word.result_loans[0].as_ref().unwrap();
    assert_eq!(loan.input, 0);
    assert!(loan.path.is_empty());
    for text in [
        "fn bad(in sender Sender[i64])->in sender.payload i64 effects []{}",
        "fn bad(in sender Sender[i64])->in sender i64 effects []{}",
    ] {
        assert!(parse(text).is_err());
    }
}
