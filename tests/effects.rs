use khan::effects::{self, Effect, EffectLimits, EffectSet};
use std::collections::BTreeMap;

fn set(items: &[Effect]) -> EffectSet {
    let mut result = EffectSet::empty();
    for item in items {
        result.insert(*item);
    }
    result
}
fn reports(source: &str) -> (effects::EffectReport, effects::EffectReport) {
    let checked = khan::compile(source).unwrap();
    let source = effects::analyze_source(checked.program(), &EffectLimits::default()).unwrap();
    let ir = khan::kir::lower(&checked).unwrap();
    let kir =
        effects::analyze_kir(ir.program(), &BTreeMap::new(), &EffectLimits::default()).unwrap();
    effects::validate_consistency(&source, &kir).unwrap();
    (source, kir)
}
#[test]
fn six_labels_are_closed_and_deterministic() {
    let names: Vec<_> = EffectSet::all().iter().map(Effect::name).collect();
    assert_eq!(
        names,
        [
            "allocation",
            "trap",
            "nontermination-possible",
            "host-io",
            "device-launch",
            "unsafe-contract"
        ]
    );
    for name in names {
        assert_eq!(Effect::parse(name).unwrap().name(), name);
    }
    assert_eq!(Effect::parse("pure"), None);
    assert!(EffectSet::empty().is_subset(EffectSet::all()));
}
#[test]
fn independent_source_and_kir_classify_real_numeric_semantics() {
    let (report, _) = reports(
        "fn wrap()->i64{9223372036854775807 1 +} fn float()->f64{1.0 0.0 /} fn div()->i64{1 0 /} fn shift()->i64{1 64 <<} fn narrow()->i32{1 i32.cast} fn widen()->i64{1i32 i64.cast} fn float_narrow()->f32{1.0 f32.cast} fn negate()->i64{-9223372036854775808 neg}",
    );
    for name in ["wrap", "float", "widen", "negate"] {
        assert_eq!(report.functions[name].body, EffectSet::empty(), "{name}");
    }
    for name in ["div", "shift", "narrow", "float_narrow"] {
        assert_eq!(report.functions[name].body, set(&[Effect::Trap]), "{name}");
    }
}
#[test]
fn actual_buffers_io_branches_and_cycles_propagate() {
    let (report, _) = reports(
        "fn alloc(){1 buffer.new buffer.drop} fn io(){1 println} fn caller(x bool){x if{alloc}else{io}} fn looped(){while{false}{}} fn recursive(){recursive}",
    );
    assert_eq!(
        report.functions["alloc"].body,
        set(&[Effect::Allocation, Effect::Trap])
    );
    assert_eq!(
        report.functions["io"].body,
        set(&[Effect::HostIo, Effect::Trap])
    );
    assert_eq!(
        report.functions["caller"].body,
        set(&[Effect::Allocation, Effect::HostIo, Effect::Trap])
    );
    for name in ["looped", "recursive"] {
        assert!(
            report.functions[name]
                .body
                .contains(Effect::NonterminationPossible)
        );
    }
}
#[test]
fn declared_bounds_are_interfaces_and_cannot_hide_effects() {
    let checked = khan::compile("fn pure(){} fn caller(){pure}").unwrap();
    let mut source = checked.program().clone();
    source.functions[0].declared_effects = Some(set(&[Effect::HostIo]));
    let report = effects::analyze_source(&source, &EffectLimits::default()).unwrap();
    assert_eq!(report.functions["pure"].body, EffectSet::empty());
    assert_eq!(report.functions["pure"].interface, set(&[Effect::HostIo]));
    assert_eq!(report.functions["caller"].body, set(&[Effect::HostIo]));
    let declarations = BTreeMap::from([("pure".into(), set(&[Effect::HostIo]))]);
    let ir = khan::kir::lower(&checked).unwrap();
    let concrete =
        effects::analyze_kir(ir.program(), &declarations, &EffectLimits::default()).unwrap();
    effects::validate_consistency(&report, &concrete).unwrap();
    source.functions[1].declared_effects = Some(EffectSet::empty());
    assert_eq!(
        effects::analyze_source(&source, &EffectLimits::default())
            .unwrap_err()
            .code,
        "EF002"
    );
}
#[test]
fn foreign_contract_cannot_be_narrowed_even_if_unused() {
    let (report, _) = reports("extern c fn host(); fn caller(){unsafe.call host}");
    assert_eq!(report.functions["caller"].body, EffectSet::all());
    let checked = khan::compile("extern c fn host(); fn main(){}").unwrap();
    let mut source = checked.program().clone();
    source.functions[0].declared_effects = Some(EffectSet::empty());
    assert_eq!(
        effects::analyze_source(&source, &EffectLimits::default())
            .unwrap_err()
            .code,
        "EF002"
    );
}
#[test]
fn kir_print_cannot_accept_forged_empty_declaration_or_report() {
    let checked = khan::compile("fn main(){1 println}").unwrap();
    let ir = khan::kir::lower(&checked).unwrap();
    assert_eq!(
        effects::analyze_kir(
            ir.program(),
            &BTreeMap::from([("main".into(), EffectSet::empty())]),
            &EffectLimits::default()
        )
        .unwrap_err()
        .code,
        "EF002"
    );
    let source = effects::analyze_source(checked.program(), &EffectLimits::default()).unwrap();
    let mut forged = source.clone();
    forged.functions.get_mut("main").unwrap().body = EffectSet::empty();
    assert_eq!(
        effects::validate_consistency(&source, &forged)
            .unwrap_err()
            .code,
        "EF003"
    );
}
#[test]
fn iterative_call_cycles_propagate_to_nonrecursive_callers() {
    let (report, _) = reports("fn left(){right} fn right(){left} fn caller(){left} fn other(){}");
    for name in ["left", "right", "caller"] {
        assert_eq!(
            report.functions[name].body,
            set(&[Effect::NonterminationPossible])
        );
    }
    assert_eq!(report.functions["other"].body, EffectSet::empty());
}
#[test]
fn finite_analysis_budgets_fail_closed_and_do_not_change_completed_summaries() {
    let checked = khan::compile("fn first(){1 println} fn second(){first}").unwrap();
    let tiny = EffectLimits {
        max_steps: 1,
        ..EffectLimits::default()
    };
    assert_eq!(
        effects::analyze_source(checked.program(), &tiny)
            .unwrap_err()
            .code,
        "EF900"
    );
    let ir = khan::kir::lower(&checked).unwrap();
    assert_eq!(
        effects::analyze_kir(ir.program(), &BTreeMap::new(), &tiny)
            .unwrap_err()
            .code,
        "EF900"
    );
    let normal = effects::analyze_source(checked.program(), &EffectLimits::default()).unwrap();
    let larger = effects::analyze_source(
        checked.program(),
        &EffectLimits {
            max_steps: 10_000_000,
            ..EffectLimits::default()
        },
    )
    .unwrap();
    assert_eq!(normal, larger);
}
#[test]
fn constructed_ir_graph_errors_are_rejected_without_indexing_panics() {
    let checked = khan::compile("fn main(){}").unwrap();
    let mut ir = khan::kir::lower(&checked).unwrap().into_program();
    ir.functions[0].blocks[0].terminator = khan::kir::Terminator::Jump(khan::kir::Edge {
        target: khan::kir::BlockId(999),
        arguments: vec![],
    });
    assert_eq!(
        effects::analyze_kir(&ir, &BTreeMap::new(), &EffectLimits::default())
            .unwrap_err()
            .code,
        "EF001"
    );
}
#[test]
fn actual_constructed_kir_print_widens_body_and_rejects_false_empty_source_claim() {
    let checked = khan::compile("fn main()->i64{1}").unwrap();
    let source = effects::analyze_source(checked.program(), &EffectLimits::default()).unwrap();
    let mut ir = khan::kir::lower(&checked).unwrap().into_program();
    let block = &mut ir.functions[0].blocks[0];
    let value = block.instructions[0].kind.outputs()[0];
    block.instructions.push(khan::kir::Instruction {
        kind: khan::kir::InstructionKind::Print {
            value,
            newline: true,
        },
        span: khan::source::Span::default(),
    });
    let verified = khan::kir::verify(ir, &khan::kir::VerificationLimits::default()).unwrap();
    let actual = effects::analyze_kir(
        verified.program(),
        &BTreeMap::new(),
        &EffectLimits::default(),
    )
    .unwrap();
    assert_eq!(
        actual.functions["main"].body,
        set(&[Effect::HostIo, Effect::Trap])
    );
    assert_eq!(
        effects::validate_consistency(&source, &actual)
            .unwrap_err()
            .code,
        "EF003"
    );
}
#[test]
fn read_write_buffers_trap_without_claiming_allocation() {
    let (report, _) = reports(
        "fn read(in b Buffer<i64>)->i64{b 0 buffer.get} fn write(inout b Buffer<i64>){b 0 1 buffer.set} fn size(in b Buffer<i64>)->i64{b buffer.len}",
    );
    for name in ["read", "write"] {
        assert_eq!(report.functions[name].body, set(&[Effect::Trap]));
    }
    assert_eq!(report.functions["size"].body, EffectSet::empty());
}
#[test]
fn recursive_declared_empty_bounds_fail_and_unknown_device_name_is_not_a_primitive() {
    let checked = khan::compile("fn recursive(){recursive}").unwrap();
    let mut source = checked.program().clone();
    source.functions[0].declared_effects = Some(EffectSet::empty());
    assert_eq!(
        effects::analyze_source(&source, &EffectLimits::default())
            .unwrap_err()
            .code,
        "EF002"
    );
    let ir = khan::kir::lower(&checked).unwrap();
    assert_eq!(
        effects::analyze_kir(
            ir.program(),
            &BTreeMap::from([("recursive".into(), EffectSet::empty())]),
            &EffectLimits::default()
        )
        .unwrap_err()
        .code,
        "EF002"
    );
    assert!(khan::compile("fn main(){device-launch}").is_err());
}
#[test]
fn source_nesting_and_configuration_are_independently_bounded() {
    let checked = khan::compile("fn main(){true if{true if{}else{}}else{}}").unwrap();
    assert_eq!(
        effects::analyze_source(
            checked.program(),
            &EffectLimits {
                max_depth: 1,
                ..EffectLimits::default()
            }
        )
        .unwrap_err()
        .code,
        "EF900"
    );
    assert_eq!(
        effects::analyze_source(
            checked.program(),
            &EffectLimits {
                max_steps: usize::MAX,
                ..EffectLimits::default()
            }
        )
        .unwrap_err()
        .code,
        "EF900"
    );
}
#[test]
fn copying_long_binding_names_spends_effect_work_before_branch_clones() {
    let name = format!("parameter_{}", "x".repeat(3000));
    let source = format!("fn check({name} i64){{{}}}", "true if{}else{} ".repeat(100));
    let checked = khan::compile(&source).unwrap();
    let limits = EffectLimits {
        max_steps: 10_000,
        ..EffectLimits::default()
    };
    assert_eq!(
        effects::analyze_source(checked.program(), &limits)
            .unwrap_err()
            .code,
        "EF900"
    );
    let generous = effects::analyze_source(checked.program(), &EffectLimits::default()).unwrap();
    assert_eq!(generous.functions["check"].body, EffectSet::empty());
    assert!(generous.analysis_steps > 600_000);
}
