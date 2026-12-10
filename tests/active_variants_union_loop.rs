use khan::{
    check::LanguageProfile,
    eval::{self, ResourceTrace, Value},
};
const TYPES: &str = "record Empty {} record Payload {a Buffer<i64>,b Buffer<i64>,n i64} enum Sum {Owned Payload,Number i64,Empty Empty}";
#[test]
fn real_case_changing_union_backedge_preserves_validated_shape_and_cleanup() {
    let source = format!(
        "{TYPES} fn main()->i64 effects [allocation trap nontermination-possible] {{record.new Empty enum.new Sum Empty 0 while {{dup 3 <}} {{1 + swap enum.match Sum {{Owned {{drop}} Number {{drop}} Empty {{drop}}}} dup 1 == if {{7 enum.new Sum Number}} else {{1 buffer.new 3 buffer.new 55 record.new Payload enum.new Sum Owned}} swap}} swap enum.match Sum {{Owned {{drop}} Number {{drop}} Empty {{drop}}}}}}"
    );
    let program = khan::compile_with_profile(
        &source,
        &Default::default(),
        LanguageProfile::ActiveVariantsExperiment0,
    )
    .unwrap();
    let mut trace = ResourceTrace::new(32).unwrap();
    let result = eval::execute_with_resource_trace(
        &program,
        "main",
        vec![],
        &Default::default(),
        &mut trace,
    )
    .unwrap();
    assert_eq!(result.values, vec![Value::I64(3)]);
    assert_eq!(trace.releases(), &[24, 8, 24, 8]);
}

#[test]
fn carried_unknown_sum_and_zero_leaf_cases_execute_without_owner_duplication() {
    let source = format!(
        "{TYPES} fn make()->Sum effects [] {{9 enum.new Sum Number}} fn main()->i64 effects [nontermination-possible] {{make 0 while {{dup 3 <}} {{1 + swap enum.match Sum {{Owned {{drop}} Number {{drop}} Empty {{drop}}}} record.new Empty enum.new Sum Empty swap}} swap enum.match Sum {{Owned {{drop}} Number {{drop}} Empty {{drop}}}}}}"
    );
    let checked = khan::compile_with_profile(
        &source,
        &Default::default(),
        LanguageProfile::ActiveVariantsExperiment0,
    )
    .unwrap();
    let mut trace = ResourceTrace::new(8).unwrap();
    assert_eq!(
        eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &Default::default(),
            &mut trace
        )
        .unwrap()
        .values,
        vec![Value::I64(3)]
    );
    assert!(trace.releases().is_empty());
}

#[test]
fn raw_loop_edges_need_every_actual_consuming_union_move() {
    use khan::kir::{self, InstructionKind as I, Terminator as T};
    let source = format!(
        "{TYPES} fn main()->i64 effects [nontermination-possible] {{record.new Empty enum.new Sum Empty 0 while {{dup 3 <}} {{1 + swap enum.match Sum {{Owned {{drop}} Number {{drop}} Empty {{drop}}}} 7 enum.new Sum Number swap}} swap enum.match Sum {{Owned {{drop}} Number {{drop}} Empty {{drop}}}}}}"
    );
    let checked = khan::compile_with_profile(
        &source,
        &Default::default(),
        LanguageProfile::ActiveVariantsExperiment0,
    )
    .unwrap();
    let raw = kir::lower(&checked).unwrap().into_program();
    for entry in [true, false] {
        let mut mutant = raw.clone();
        let function = &mut mutant.functions[0];
        let block = function
            .blocks
            .iter_mut()
            .find(|block| {
                matches!(&block.terminator,T::Jump(edge) if edge.target==kir::BlockId(1))
                    && (block.id == kir::BlockId(0)) == entry
            })
            .unwrap();
        let T::Jump(edge) = &mut block.terminator else {
            unreachable!()
        };
        let output = edge.arguments[0];
        let (index, input) = block
            .instructions
            .iter()
            .enumerate()
            .find_map(|(index, i)| match i.kind {
                I::OwnerMove {
                    input,
                    output: produced,
                } if produced == output => Some((index, input)),
                _ => None,
            })
            .unwrap();
        edge.arguments[0] = input;
        block.instructions.remove(index);
        let error = kir::verify(mutant, &Default::default()).unwrap_err();
        assert_eq!(error.code, "E0300");
        assert!(error.message.contains("O200"), "{error:?}");
    }
}
