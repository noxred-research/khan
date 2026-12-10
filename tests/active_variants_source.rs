use khan::{
    check::LanguageProfile,
    eval::{self, Value},
};

const DECL: &str = "record Empty {} record Pair { left i64, right i64 } enum Choice { Number i64, Pair Pair, Empty Empty }";
fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        source,
        &Default::default(),
        LanguageProfile::ActiveVariantsExperiment0,
    )
}
#[test]
fn actual_source_construction_and_exhaustive_match_run_reference() {
    let source = format!(
        "{DECL} fn main()->i64 effects [trap] {{ 20 22 record.new Pair enum.new Choice Pair enum.match Choice {{ Number {{ }} Pair {{ let p p field.get Pair left p field.get Pair right + }} Empty {{ drop 0 }} }} }}"
    );
    let program = compile(&source).unwrap();
    let result = eval::execute(&program, "main", vec![], &Default::default()).unwrap();
    assert_eq!(result.values, vec![Value::I64(42)]);
    assert!(
        khan::kir::lower(&program)
            .unwrap()
            .structural_text()
            .contains("VariantConstruct")
    );
    assert!(
        khan::kir::lower(&program)
            .unwrap()
            .structural_text()
            .contains("VariantPayload")
    );
}
#[test]
fn actual_empty_payload_and_scalar_arm_execute() {
    for (construct, want) in [
        ("record.new Empty enum.new Choice Empty", 0),
        ("37 enum.new Choice Number", 37),
    ] {
        let source = format!(
            "{DECL} fn main()->i64 effects [trap] {{ {construct} enum.match Choice {{ Number {{ }} Pair {{ drop -1 }} Empty {{ drop 0 }} }} }}"
        );
        let program = compile(&source).unwrap();
        assert_eq!(
            eval::execute(&program, "main", vec![], &Default::default())
                .unwrap()
                .values,
            vec![Value::I64(want)]
        );
    }
}
#[test]
fn source_non_exhaustive_duplicate_unknown_and_wrong_payload_reject() {
    for body in [
        "1 enum.new Choice Number enum.match Choice { Number {} Pair { drop 0 } }",
        "1 enum.new Choice Number enum.match Choice { Number {} Number {} Pair {drop 0} Empty {drop 0} }",
        "1 enum.new Choice Missing",
        "false enum.new Choice Number",
        "1 enum.new Pair Number",
    ] {
        assert!(
            compile(&format!(
                "{DECL} fn main()->i64 effects [trap] {{ {body} }}"
            ))
            .is_err(),
            "accepted invalid variant source: {body}"
        );
    }
}
#[test]
fn owning_source_constructor_uses_new_checked_storage_route() {
    let source = "enum Owner { Buffer Buffer<i64>, Number i64 } fn main() effects [allocation trap] { 1 buffer.new enum.new Owner Buffer drop }";
    let program = compile(source).unwrap();
    let mut trace = eval::ResourceTrace::new(8).unwrap();
    eval::execute_with_resource_trace(&program, "main", vec![], &Default::default(), &mut trace)
        .unwrap();
    assert_eq!(trace.releases(), &[8]);
}

fn same_payload_program() -> khan::kir::Program {
    khan::kir::lower(&compile("enum E { A i64, B i64 } fn main()->i64 effects [trap] { 9 enum.new E A enum.match E { A {} B {} } }").unwrap()).unwrap().into_program()
}
#[test]
fn real_kir_rejects_boolean_tag_and_bypass_predecessor_mutants() {
    use khan::kir::{self, InstructionKind as I};
    let original = same_payload_program();
    let mut boolean = original.clone();
    let test = boolean.functions[0]
        .blocks
        .iter_mut()
        .flat_map(|b| &mut b.instructions)
        .find(|i| matches!(i.kind, I::VariantTest { .. }))
        .unwrap();
    let I::VariantTest { output, .. } = test.kind else {
        unreachable!()
    };
    test.kind = I::Constant {
        output,
        value: khan::ast::Literal::Bool(true),
    };
    assert_eq!(
        kir::verify(boolean, &Default::default()).unwrap_err().code,
        "K006"
    );
    let mut tag = original.clone();
    let payload = tag.functions[0]
        .blocks
        .iter_mut()
        .flat_map(|b| &mut b.instructions)
        .find(|i| matches!(i.kind, I::VariantPayload { variant: 0, .. }))
        .unwrap();
    let I::VariantPayload { variant, .. } = &mut payload.kind else {
        unreachable!()
    };
    *variant = 1;
    assert_eq!(
        kir::verify(tag, &Default::default()).unwrap_err().code,
        "K006"
    );
    let mut bypass = original;
    let function = &mut bypass.functions[0];
    let next = function
        .blocks
        .iter()
        .flat_map(|b| {
            b.parameters
                .iter()
                .copied()
                .chain(b.instructions.iter().flat_map(|i| i.kind.outputs()))
        })
        .map(|v| v.id.0)
        .max()
        .unwrap()
        + 1;
    let block = kir::BlockId(function.blocks.len());
    let condition = kir::Value {
        id: kir::ValueId(next),
        ty: khan::ast::Type::Bool.into(),
    };
    let branch = function
        .blocks
        .iter_mut()
        .find(|b| matches!(b.terminator, kir::Terminator::Branch { .. }))
        .unwrap();
    let kir::Terminator::Branch {
        then_edge,
        else_edge,
        ..
    } = &mut branch.terminator
    else {
        unreachable!()
    };
    assert!(then_edge.arguments.is_empty() && else_edge.arguments.is_empty());
    let yes = then_edge.clone();
    let no = else_edge.clone();
    else_edge.target = block;
    function.blocks.push(kir::BasicBlock {
        id: block,
        parameters: vec![],
        instructions: vec![kir::Instruction {
            kind: I::Constant {
                output: condition,
                value: khan::ast::Literal::Bool(false),
            },
            span: Default::default(),
        }],
        terminator: kir::Terminator::Branch {
            condition,
            then_edge: no,
            else_edge: yes,
        },
    });
    assert_eq!(
        kir::verify(bypass, &Default::default()).unwrap_err().code,
        "K006"
    );
}

#[test]
fn source_nested_and_loop_matches_execute_current_compiler() {
    let source = "enum E { A i64, B i64 } fn main()->i64 effects [trap nontermination-possible] { 0 while { dup 3 < } { 1 + 5 enum.new E A enum.match E { A { enum.new E B enum.match E { A {} B {} } } B {} } drop } }";
    let program = compile(source).unwrap();
    assert_eq!(
        eval::execute(&program, "main", vec![], &Default::default())
            .unwrap()
            .values,
        vec![Value::I64(3)]
    );
}

#[test]
fn old_data_profile_and_native_storage_contract_stay_closed() {
    let source = "enum E { A i64, B bool } fn main()->i64 effects [trap] { 7 enum.new E A enum.match E { A {} B {drop 0} } }";
    assert!(
        khan::compile_with_profile(
            source,
            &Default::default(),
            LanguageProfile::DataTypesExperiment0
        )
        .is_err()
    );
    let program = compile(source).unwrap();
    assert!(
        khan::native::emit_llvm(&program, Some("main"))
            .unwrap_err()
            .message
            .contains("distinct reviewed")
    );
}

#[test]
fn variant_values_compare_active_payload_and_host_import_checks_quota_and_context() {
    let source = "enum E { A i64, B bool } fn make()->E effects [] { 9 enum.new E A } fn consume(x E)->i64 effects [trap] { x enum.match E { A {} B {drop 0} } }";
    let program = compile(source).unwrap();
    let make = || {
        eval::execute(&program, "make", vec![], &Default::default())
            .unwrap()
            .values
            .remove(0)
    };
    let first = make();
    let second = make();
    assert_eq!(first, second);
    assert_eq!(
        eval::execute(
            &program,
            "consume",
            vec![first.clone()],
            &Default::default()
        )
        .unwrap()
        .values,
        vec![Value::I64(9)]
    );
    assert_eq!(
        eval::execute(
            &program,
            "consume",
            vec![first.clone()],
            &eval::RunLimits {
                max_heap_bytes: 0,
                ..Default::default()
            }
        )
        .unwrap_err()
        .code,
        "R105"
    );
    let other = compile(source).unwrap();
    assert_eq!(
        eval::execute(&other, "consume", vec![first], &Default::default())
            .unwrap_err()
            .code,
        "R010"
    );
}

#[test]
fn unused_generic_record_syntax_cannot_bypass_union_refinement() {
    for body in ["record.new U[T]", "field.get U[T] A"] {
        let signature = if body.starts_with("record.new") {
            "[T -- U[T]]"
        } else {
            "[U[T] -- T]"
        };
        let source = format!(
            "enum U generic [T] where [T Copy] {{ A T }} word bad generic [T] where [T Copy] {signature} effects [] {{ {body} }} fn main() effects [] {{}}"
        );
        assert_eq!(compile(&source).unwrap_err().code, "DT001");
    }
}
