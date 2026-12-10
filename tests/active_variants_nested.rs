use khan::{
    check::LanguageProfile,
    eval::{self, ResourceTrace, Value},
};
#[test]
fn unknown_inner_sum_is_wrapped_transferred_and_exhaustively_consumed() {
    let types = "record Empty {} enum Inner {Buf Buffer<i64>,Number i64} enum Outer {Wrapped Inner,TextCase Text,Empty Empty}";
    let words = "fn wrap(take child Inner)->Outer effects [] {child enum.new Outer Wrapped} fn consume(take e Outer)->i64 effects [trap] {e enum.match Outer {Wrapped {enum.match Inner {Buf {let b b buffer.len b drop} Number {}}} TextCase {let t t text.len t drop} Empty {drop 0}}}";
    for (construct, want, releases) in [
        ("3 buffer.new enum.new Inner Buf wrap", 3, vec![24]),
        ("42 enum.new Inner Number wrap", 42, vec![]),
        ("\"λ\" enum.new Outer TextCase", 2, vec![194]),
        ("record.new Empty enum.new Outer Empty", 0, vec![]),
    ] {
        let source = format!(
            "{types} {words} fn main()->i64 effects [allocation trap] {{{construct} consume}}"
        );
        let checked = khan::compile_with_profile(
            &source,
            &Default::default(),
            LanguageProfile::TextVariantsExperiment0,
        )
        .unwrap();
        let mut trace = ResourceTrace::new(8).unwrap();
        let result = eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &Default::default(),
            &mut trace,
        )
        .unwrap();
        assert_eq!(result.values, vec![Value::I64(want)]);
        assert_eq!(trace.releases(), releases);
    }
}

#[test]
fn nested_changed_case_results_keep_guarded_sum_authority() {
    let source = "record Empty {} enum Inner {Buf Buffer<i64>,Number i64} enum Outer {Wrapped Inner,Empty Empty} fn renew(take e Outer)->Outer effects [allocation trap] {e enum.match Outer {Wrapped {enum.match Inner {Buf {buffer.drop 42 enum.new Inner Number} Number {drop 1 buffer.new enum.new Inner Buf}} enum.new Outer Wrapped} Empty {enum.new Outer Empty}}} fn consume(take e Outer)->i64 effects [trap] {e enum.match Outer {Wrapped {enum.match Inner {Buf {let b b buffer.len b drop} Number {}}} Empty {drop 0}}} fn main()->i64 effects [allocation trap] {3 buffer.new enum.new Inner Buf enum.new Outer Wrapped renew renew consume}";
    let checked = khan::compile_with_profile(
        source,
        &Default::default(),
        LanguageProfile::TextVariantsExperiment0,
    )
    .unwrap();
    let mut trace = ResourceTrace::new(8).unwrap();
    let result = eval::execute_with_resource_trace(
        &checked,
        "main",
        vec![],
        &Default::default(),
        &mut trace,
    )
    .unwrap();
    assert_eq!(result.values, vec![Value::I64(1)]);
    assert_eq!(trace.releases(), &[24, 8]);
}

#[test]
fn nested_raw_same_payload_wrong_tag_and_duplicate_target_reject() {
    use khan::kir::{InstructionKind, Terminator};
    let source = "enum Inner {Buf Buffer<i64>,Number i64} enum Outer {A Inner,B Inner} fn use(take e Outer)->i64 effects [] {e enum.match Outer {A {drop 1} B {drop 2}}} fn main()->i64 effects [allocation trap] {2 buffer.new enum.new Inner Buf enum.new Outer A use}";
    let checked = khan::compile_with_profile(
        source,
        &Default::default(),
        LanguageProfile::TextVariantsExperiment0,
    )
    .unwrap();
    let raw = khan::kir::lower(&checked).unwrap().into_program();
    let mut wrong = raw.clone();
    let payload = wrong
        .functions
        .iter_mut()
        .flat_map(|f| &mut f.blocks)
        .flat_map(|b| &mut b.instructions)
        .find(|i| matches!(i.kind, InstructionKind::VariantPayload { variant: 0, .. }))
        .unwrap();
    if let InstructionKind::VariantPayload { variant, .. } = &mut payload.kind {
        *variant = 1;
    }
    assert!(khan::kir::verify(wrong, &Default::default()).is_err());
    let mut duplicate = raw;
    let switch = duplicate
        .functions
        .iter_mut()
        .flat_map(|f| &mut f.blocks)
        .find(|b| matches!(b.terminator, Terminator::TagSwitch { .. }))
        .unwrap();
    if let Terminator::TagSwitch { cases, .. } = &mut switch.terminator {
        cases[1].1 = cases[0].1.clone();
    }
    assert!(khan::kir::verify(duplicate, &Default::default()).is_err());
}

#[test]
fn unknown_nested_case_change_crosses_real_loop_header_and_backedge() {
    let source = "record Empty {} enum Inner {Buf Buffer<i64>,Number i64} enum Outer {Wrapped Inner,Empty Empty} fn make()->Outer effects [] {7 enum.new Inner Number enum.new Outer Wrapped} fn main()->i64 effects [allocation trap nontermination-possible] {make 0 while {dup 3 <} {1 + swap enum.match Outer {Wrapped {enum.match Inner {Buf {drop} Number {drop}}} Empty {drop}} dup 1 == if {2 buffer.new enum.new Inner Buf enum.new Outer Wrapped} else {9 enum.new Inner Number enum.new Outer Wrapped} swap} swap drop}";
    let checked = khan::compile_with_profile(
        source,
        &Default::default(),
        LanguageProfile::TextVariantsExperiment0,
    )
    .unwrap();
    let mut trace = ResourceTrace::new(8).unwrap();
    let result = eval::execute_with_resource_trace(
        &checked,
        "main",
        vec![],
        &Default::default(),
        &mut trace,
    )
    .unwrap();
    assert_eq!(result.values, vec![Value::I64(3)]);
    assert_eq!(trace.releases(), &[16]);
}

#[test]
fn nested_active_record_payload_preserves_disjoint_loan_partial_transfer_and_trap_cleanup() {
    let types = "record Empty {} record P {a Buffer<i64>,b Buffer<i64>,text Text} enum Inner {Owned P,Number i64} enum Outer {Wrapped Inner,Empty Empty}";
    let consume = "fn use(take e Outer)->i64 effects [trap] {e enum.match Outer {Wrapped {enum.match Inner {Owned {let p p field.with P a in {p field.take P b let b b buffer.len let n b drop buffer.len n +} p drop} Number {}}} Empty {drop 0}}}";
    let source = format!(
        "{types} {consume} fn main()->i64 effects [allocation trap] {{2 buffer.new 3 buffer.new \"λ\" record.new P enum.new Inner Owned enum.new Outer Wrapped use}}"
    );
    let checked = khan::compile_with_profile(
        &source,
        &Default::default(),
        LanguageProfile::TextVariantsExperiment0,
    )
    .unwrap();
    let mut trace = ResourceTrace::new(8).unwrap();
    let result = eval::execute_with_resource_trace(
        &checked,
        "main",
        vec![],
        &Default::default(),
        &mut trace,
    )
    .unwrap();
    assert_eq!(result.values, vec![Value::I64(5)]);
    assert_eq!(trace.releases(), &[24, 194, 16]);
    let overlap = source.replace("field.take P b", "field.take P a");
    assert!(
        khan::compile_with_profile(
            &overlap,
            &Default::default(),
            LanguageProfile::TextVariantsExperiment0
        )
        .is_err()
    );
    let trap = source.replace("p drop} Number", "p trap} Number");
    let checked = khan::compile_with_profile(
        &trap,
        &Default::default(),
        LanguageProfile::TextVariantsExperiment0,
    )
    .unwrap();
    let mut trace = ResourceTrace::new(8).unwrap();
    let error = eval::execute_with_resource_trace(
        &checked,
        "main",
        vec![],
        &Default::default(),
        &mut trace,
    )
    .unwrap_err();
    assert_eq!(error.code, "R012");
    assert_eq!(trace.releases(), &[24, 194, 16]);
}

#[test]
fn nested_loop_missing_consuming_entry_or_backedge_move_rejects() {
    use khan::kir::{InstructionKind, Terminator};
    let source = "record Empty {} enum Inner {Buf Buffer<i64>,Number i64} enum Outer {Wrapped Inner,Empty Empty} fn main()->i64 effects [allocation trap nontermination-possible] {7 enum.new Inner Number enum.new Outer Wrapped 0 while {dup 3 <} {1 + swap enum.match Outer {Wrapped {enum.match Inner {Buf {drop} Number {drop}}} Empty {drop}} dup 1 == if {2 buffer.new enum.new Inner Buf enum.new Outer Wrapped} else {9 enum.new Inner Number enum.new Outer Wrapped} swap} swap drop}";
    let checked = khan::compile_with_profile(
        source,
        &Default::default(),
        LanguageProfile::TextVariantsExperiment0,
    )
    .unwrap();
    let raw = khan::kir::lower(&checked).unwrap().into_program();
    for entry in [true, false] {
        let mut wrong = raw.clone();
        let function = &mut wrong.functions[0];
        let block = function
            .blocks
            .iter_mut()
            .find(|b| {
                matches!(&b.terminator,Terminator::Jump(edge) if edge.target==khan::kir::BlockId(1))
                    && (b.id == khan::kir::BlockId(0)) == entry
            })
            .unwrap();
        let Terminator::Jump(edge) = &mut block.terminator else {
            unreachable!()
        };
        let output = edge.arguments[0];
        let (at, input) = block
            .instructions
            .iter()
            .enumerate()
            .find_map(|(at, i)| match i.kind {
                InstructionKind::OwnerMove {
                    input,
                    output: produced,
                } if produced == output => Some((at, input)),
                _ => None,
            })
            .unwrap();
        block.instructions.remove(at);
        edge.arguments[0] = input;
        assert!(
            khan::kir::verify(wrong, &Default::default()).is_err(),
            "missing entry={entry} move accepted"
        );
    }
}

#[test]
fn generic_constructor_and_universal_match_keep_unknown_nested_cases() {
    let source = "record Marker {n i64} enum Inner {Owned Buffer<i64>,Number i64} enum U generic [T] where [T Copy] {Wrapped Inner,Meta T} word wrap generic [T] where [T Copy] [Inner -- U[T]] effects [] {enum.new U[T] Wrapped} word use generic [T] where [T Copy] [U[T] -- i64] effects [trap] {enum.match U[T] {Wrapped {enum.match Inner {Owned {let b b buffer.len b drop} Number {}}} Meta {drop 0}}} fn main()->i64 effects [allocation trap] {2 buffer.new enum.new Inner Owned generic.call wrap [Marker] generic.call use [Marker]}";
    let checked = khan::compile_with_profile(
        source,
        &Default::default(),
        LanguageProfile::TextVariantsExperiment0,
    )
    .unwrap();
    let mut trace = ResourceTrace::new(8).unwrap();
    let result = eval::execute_with_resource_trace(
        &checked,
        "main",
        vec![],
        &Default::default(),
        &mut trace,
    )
    .unwrap();
    assert_eq!(result.values, vec![Value::I64(2)]);
    assert_eq!(trace.releases(), &[16]);
    let unused = source.replace(
        "let b b buffer.len b drop",
        "dup buffer.len swap drop swap drop",
    );
    assert!(
        khan::compile_with_profile(
            &unused,
            &Default::default(),
            LanguageProfile::TextVariantsExperiment0
        )
        .is_err()
    );
}
