use khan::{
    Limits,
    ast::{LoanPathStep, ParameterMode, ResultLoan, Type},
    check::LanguageProfile,
    kir::{self, InstructionKind, Program, Terminator},
    modules::{ModuleLimits, ModuleSource, compile_package},
    ownership::Op,
};

const ACCESSORS: &str = r#"
fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b }
fn edit(inout b Buffer<i64>) -> inout b Buffer<i64> effects [] { b }
fn read_only(inout b Buffer<i64>) -> in b Buffer<i64> effects [] { b }
fn write(inout b Buffer<i64>) effects [trap] { b 0 7 buffer.set }
"#;

const RECORDS: &str = r#"
record Pair { left Buffer<i64>, right Buffer<i64> }
record Outer { pair Pair, marker i64 }
fn left(in p Pair) -> in p.left Buffer<i64> effects [] {
    p field.borrow Pair left in
}
fn left_edit(inout p Pair) -> inout p.left Buffer<i64> effects [] {
    p field.borrow Pair left inout
}
fn nested(in o Outer) -> in o.pair.left Buffer<i64> effects [] {
    o field.borrow Outer pair in field.borrow Pair left in
}
"#;

fn checked(source: &str) -> khan::CheckedProgram {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::ReturnedLoansExperiment0,
    )
    .unwrap_or_else(|error| panic!("source rejected: {error}\n{source}"))
}

fn raw(source: &str) -> Program {
    let checked = checked(source);
    let lowered = kir::lower(&checked).unwrap();
    let program = lowered.into_program();
    kir::verify(program.clone(), &Default::default()).unwrap();
    program
}

fn admit_body(body: &str) -> Program {
    raw(&format!(
        "{ACCESSORS} {RECORDS} fn main() effects [allocation trap nontermination-possible] {{ {body} }}"
    ))
}

fn reject_source(source: &str) {
    let error = khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::ReturnedLoansExperiment0,
    )
    .unwrap_err();
    assert!(
        error.code.starts_with("RL") || error.code.starts_with('O') || error.code == "E0300",
        "expected relationship/resource rejection, got {error}\n{source}"
    );
}

fn reject_body(body: &str) {
    reject_source(&format!(
        "{ACCESSORS} {RECORDS} fn main() effects [allocation trap nontermination-possible] {{ {body} }}"
    ));
}

fn reject_raw(program: Program) {
    assert!(
        kir::verify(program, &Default::default()).is_err(),
        "hostile KIR accepted"
    );
}

fn function_mut<'a>(program: &'a mut Program, name: &str) -> &'a mut kir::Function {
    program
        .functions
        .iter_mut()
        .find(|f| f.name == name)
        .unwrap()
}

#[test]
fn rl004_rl011_ending_child_restores_exact_original_permission() {
    for body in [
        "1 buffer.new let b b view let v v buffer.len drop v drop b write b drop",
        "1 buffer.new let b b edit let v v write v drop b write b drop",
        "1 buffer.new let b b edit let parent parent view let child child buffer.len drop child drop parent write parent drop b write b drop",
    ] {
        admit_body(body);
    }
    let shared_parent = "1 buffer.new let b b view let parent parent view let child child drop parent write parent drop b drop";
    reject_body(shared_parent);
}

#[test]
fn rl008_rl011_shared_child_blocks_overlapping_write_until_end() {
    for body in [
        "1 buffer.new let b b view let v b write v drop b drop",
        "1 buffer.new let b b read_only let v v write v drop b drop",
        "1 buffer.new let b b edit let parent parent view let child parent write child drop parent drop b drop",
    ] {
        reject_body(body);
    }
}

#[test]
fn rl011_exclusive_returned_record_view_preserves_partial_restoration_control() {
    let source = format!(
        "{RECORDS} fn pair_edit(inout p Pair)->inout p Pair effects [] {{p}} fn main() effects [allocation trap host-io] {{1 buffer.new 2 buffer.new record.new Pair let p p pair_edit let v v field.take Pair left let extracted 3 buffer.new v field.init Pair left extracted buffer.len println v field.with Pair left in {{buffer.len println}} extracted drop v drop p drop}}"
    );
    let program = checked(&source);
    let mut trace = khan::eval::ResourceTrace::new(4).unwrap();
    let result = khan::eval::execute_with_resource_trace(
        &program,
        "main",
        vec![],
        &Default::default(),
        &mut trace,
    )
    .unwrap();
    assert_eq!(result.output, "1\n3\n");
    assert_eq!(trace.releases(), &[8, 16, 24]);
}

#[test]
fn rl011_selected_result_suffix_allows_disjoint_replacement_before_return() {
    raw(&format!(
        "{RECORDS} fn replace_right(inout p Pair)->inout p.left Buffer<i64> effects [allocation trap] {{p field.borrow Pair left inout let v 1 buffer.new p field.replace Pair right v}} fn main() effects [allocation trap] {{1 buffer.new 1 buffer.new record.new Pair let p p replace_right let v v drop p drop}}"
    ));
    reject_source(&format!(
        "{RECORDS} fn replace_left(inout p Pair)->inout p.left Buffer<i64> effects [allocation trap] {{p field.borrow Pair left inout let v 1 buffer.new p field.replace Pair left v}} fn main() effects [] {{}}"
    ));
}

#[test]
fn rl011_successful_inout_exit_requires_partial_restoration() {
    reject_source(&format!(
        "{RECORDS} fn incomplete(inout p Pair) effects [] {{p field.take Pair left buffer.drop}} fn main() effects [] {{}}"
    ));
    reject_source(&format!(
        "{RECORDS} fn pair_edit(inout p Pair)->inout p Pair effects [] {{p}} fn incomplete(inout p Pair) effects [] {{p pair_edit let v v field.take Pair left buffer.drop v drop}} fn main() effects [] {{}}"
    ));
}

#[test]
fn rl001_rl008_explicit_borrowed_word_drop_ends_control_without_owner_cleanup() {
    let program = raw(
        "word discard [in Buffer<i64> --] effects [] {drop} fn main() effects [allocation trap] {1 buffer.new let b b discard b buffer.len drop b drop}",
    );
    let discard = program
        .functions
        .iter()
        .find(|function| function.name == "discard")
        .unwrap();
    assert!(discard.result_loans.is_empty());
    assert!(
        !discard
            .blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .any(|instruction| {
                matches!(
                    instruction.kind,
                    InstructionKind::BufferDrop { .. } | InstructionKind::OwnerDrop { .. }
                )
            })
    );
    reject_source(
        "word leak [in Buffer<i64> -- Buffer<i64>] effects [] {} fn main() effects [] {}",
    );
}

#[test]
fn rl007_rl009_field_handoff_releases_only_disjoint_root_footprints() {
    admit_body(
        "1 buffer.new 1 buffer.new record.new Pair let p p left_edit let v p field.with Pair right inout {write} v write v drop p field.with Pair left inout {write} p drop",
    );
    admit_body(
        "1 buffer.new 1 buffer.new record.new Pair 42 record.new Outer let o o nested let v o field.take Outer marker drop 43 o field.init Outer marker v buffer.len drop v drop o drop",
    );
    for body in [
        "1 buffer.new 1 buffer.new record.new Pair let p p left let v p field.with Pair left inout {write} v drop p drop",
        "1 buffer.new 1 buffer.new record.new Pair let p p left_edit let v p field.with Pair left in {buffer.len drop} v drop p drop",
        "1 buffer.new 1 buffer.new record.new Pair let p p left let v p drop v drop",
        "1 buffer.new 1 buffer.new record.new Pair 42 record.new Outer let o o nested let v o field.with Outer pair inout {field.with Pair right inout {write}} v drop o drop",
    ] {
        reject_body(body);
    }
}

#[test]
fn rl003_rl005_same_shaped_wrong_field_and_wrong_input_reject() {
    raw(
        "record Pair {left Buffer<i64>, right Buffer<i64>} fn right(in p Pair)->in p.right Buffer<i64> effects [] {p field.borrow Pair right in} fn main() effects [] {}",
    );
    for source in [
        "record Pair {left Buffer<i64>, right Buffer<i64>} fn wrong(in p Pair)->in p.left Buffer<i64> effects [] {p field.borrow Pair right in} fn main() effects [] {}",
        "fn wrong(in a Buffer<i64>, in b Buffer<i64>)->in a Buffer<i64> effects [] {b} fn main() effects [] {}",
        "record Pair {left Buffer<i64>, right Buffer<i64>} fn wrong(in p Pair)->in p Buffer<i64> effects [] {p field.borrow Pair left in} fn main() effects [] {}",
    ] {
        reject_source(source);
    }
}

#[test]
fn rl008_rl011_ancestor_end_move_and_stale_binding_reject() {
    for body in [
        "1 buffer.new let b b edit let parent parent view let child parent drop child drop b drop",
        "1 buffer.new let b b edit let parent parent view let child parent let moved child drop moved drop b drop",
        "1 buffer.new let b b view let old old let moved old buffer.len drop moved drop b drop",
    ] {
        reject_body(body);
    }
    admit_body(
        "1 buffer.new let b b view let old old let moved moved buffer.len drop moved drop b write b drop",
    );
}

#[test]
fn rl001_unused_private_recursive_and_mutually_recursive_missing_annotations_reject() {
    for declaration in [
        "fn unused(in b Buffer<i64>)->Buffer<i64> effects [] {b}",
        "fn recurse(in b Buffer<i64>, c bool)->Buffer<i64> effects [nontermination-possible] {c if {b} else {b true recurse}}",
        "fn first(in b Buffer<i64>, c bool)->Buffer<i64> effects [nontermination-possible] {c if {b} else {b true second}} fn second(in b Buffer<i64>, c bool)->Buffer<i64> effects [nontermination-possible] {b c first}",
        "fn unused(in b Buffer<i64>)->Buffer<i64> effects [trap] {trap b}",
    ] {
        reject_source(&format!("{declaration} fn main() effects [] {{}}"));
    }
}

#[test]
fn rl001_rl021_unused_recursive_bodies_reverify_explicit_contracts() {
    let original = raw(
        "fn recurse(in b Buffer<i64>, c bool)->in b Buffer<i64> effects [nontermination-possible] {c if {b} else {b true recurse}} fn main() effects [] {}",
    );
    let mut missing = original.clone();
    function_mut(&mut missing, "recurse").result_loans[0] = None;
    reject_raw(missing);
    let mut drift = original;
    function_mut(&mut drift, "recurse").result_loans[0]
        .as_mut()
        .unwrap()
        .input = 1;
    reject_raw(drift);
}

#[test]
fn rl003_word_input_ordinals_include_copy_inputs_and_all_output_slots() {
    let source = r#"
record Pair {left Buffer<i64>, right Buffer<i64>}
word select [i64 in Pair -- i64 in arg1.left Buffer<i64>] effects [] {
    field.borrow Pair left in
}
fn main() effects [allocation trap] {
    1 buffer.new 1 buffer.new record.new Pair let p
    9 p select let v drop v buffer.len drop v drop p drop
}
"#;
    let program = raw(source);
    let select = program
        .functions
        .iter()
        .find(|f| f.name == "select")
        .unwrap();
    assert_eq!(
        select.outputs,
        vec![
            khan::ast::InterfaceSort::Data(Type::I64),
            khan::ast::InterfaceSort::Data(Type::BufferI64)
        ]
    );
    assert_eq!(
        select.result_loans,
        vec![
            None,
            Some(ResultLoan {
                input: 1,
                path: vec![LoanPathStep::RecordField(0)],
                mode: ParameterMode::In
            })
        ]
    );
    for relationship in ["arg0.left", "arg2.left", "arg01.left"] {
        let changed = source.replace("arg1.left", relationship);
        assert!(
            khan::compile_with_profile(
                &changed,
                &Default::default(),
                LanguageProfile::ReturnedLoansExperiment0
            )
            .is_err(),
            "accepted {relationship}"
        );
    }
}

#[test]
fn rl012_shared_outputs_have_independent_end_obligations() {
    let declaration =
        "fn twice(in b Buffer<i64>)->(in b Buffer<i64>, in b Buffer<i64>) effects [] {b b}";
    let prefix = format!("{ACCESSORS} {declaration}");
    raw(&format!(
        "{prefix} fn main() effects [allocation trap] {{1 buffer.new let b b twice let second let first first drop second buffer.len drop second drop b write b drop}}"
    ));
    reject_source(&format!(
        "{prefix} fn main() effects [allocation trap] {{1 buffer.new let b b twice let second let first first drop b write second drop b drop}}"
    ));
    reject_source(
        "fn overlap(inout b Buffer<i64>)->(inout b Buffer<i64>, in b Buffer<i64>) effects [] {b b} fn main() effects [] {}",
    );
}

#[test]
fn rl013_identical_branch_root_path_permission_accept() {
    raw(&format!(
        "{ACCESSORS} fn choose(in b Buffer<i64>, c bool)->in b Buffer<i64> effects [] {{c if {{b view}} else {{b view}}}} fn main() effects [allocation trap] {{1 buffer.new let b b true choose let v v drop b write b drop}}"
    ));
    raw(&format!(
        "{ACCESSORS} {RECORDS} fn choose(in p Pair, c bool)->in p.left Buffer<i64> effects [] {{c if {{p left}} else {{p left}}}} fn main() effects [allocation trap] {{1 buffer.new 1 buffer.new record.new Pair let p p true choose let v v drop p drop}}"
    ));
}

#[test]
fn rl013_different_branch_root_or_same_shaped_path_reject() {
    reject_source(&format!(
        "{ACCESSORS} fn choose(in a Buffer<i64>, in b Buffer<i64>, c bool)->in a Buffer<i64> effects [] {{c if {{a view}} else {{b view}}}} fn main() effects [] {{}}"
    ));
    reject_source(&format!(
        "{ACCESSORS} {RECORDS} fn choose(in p Pair, c bool)->in p.left Buffer<i64> effects [] {{c if {{p field.borrow Pair left in}} else {{p field.borrow Pair right in}}}} fn main() effects [] {{}}"
    ));
}

#[test]
fn rl014_unchanged_loop_loan_accepts_but_fresh_replacement_rejects() {
    admit_body(
        "1 buffer.new let b b view let v 0 while {dup 3 <} {v buffer.len drop 1 +} drop v drop b write b drop",
    );
    admit_body(
        "1 buffer.new let b b edit let v 0 while {dup 3 <} {v write 1 +} drop v drop b write b drop",
    );
    admit_body(
        "1 buffer.new let b b view let v 0 while {dup 3 <} {v view let child child buffer.len drop child drop 1 +} drop v drop b write b drop",
    );
    reject_body(
        "1 buffer.new let b b view 0 while {dup 3 <} {swap drop b view swap 1 +} drop drop b drop",
    );
}

#[test]
fn rl017_fixed_generic_field_keeps_normalized_relationship() {
    let program = raw(r#"
record Tagged generic [T] where [T Copy] {data Buffer<i64>, tag T}
word tagged_view generic [T] where [T Copy]
    [in Tagged[T] -- in arg0.data Buffer<i64>] effects [] {
    field.borrow Tagged[T] data in
}
fn main() effects [allocation trap] {
    1 buffer.new 7 record.new Tagged[i64] let p
    p generic.call tagged_view [i64] let v v buffer.len drop v drop p drop
}
"#);
    let specialization = program
        .functions
        .iter()
        .find(|f| {
            f.result_loans
                == vec![Some(ResultLoan {
                    input: 0,
                    path: vec![LoanPathStep::RecordField(0)],
                    mode: ParameterMode::In,
                })]
        })
        .expect("generic specialization lost returned-loan relationship");
    assert_eq!(
        specialization.outputs,
        vec![khan::ast::InterfaceSort::Data(Type::BufferI64)]
    );
    let name = specialization.name.clone();
    let mut changed = program;
    function_mut(&mut changed, &name).result_loans[0]
        .as_mut()
        .unwrap()
        .path = vec![LoanPathStep::RecordField(1)];
    reject_raw(changed);
}

#[test]
fn rl018_module_aliases_preserve_relationship_and_metadata_drift_rejects() {
    let sources = [
        ModuleSource {
            id: "app".into(),
            name: "app".into(),
            text: "module app; use dep as d; use dep as e; fn main() effects [allocation trap] {1 buffer.new 1 buffer.new record.new d.Pair let p p e.left let v v buffer.len drop v drop p drop}".into(),
            imports: [("dep".into(), "dep".into())].into(),
        },
        ModuleSource {
            id: "dep".into(),
            name: "dep".into(),
            text: "module dep; pub record Pair {pub left Buffer<i64>, pub right Buffer<i64>} pub fn left(in p Pair)->in p.left Buffer<i64> effects [] {p field.borrow Pair left in}".into(),
            imports: Default::default(),
        },
    ];
    let package = compile_package(
        "app",
        &sources,
        &ModuleLimits {
            language_profile: LanguageProfile::ReturnedLoansExperiment0,
            ..Default::default()
        },
    )
    .unwrap();
    let mut program = kir::lower(package.program()).unwrap().into_program();
    kir::verify(program.clone(), &Default::default()).unwrap();
    let accessor = program
        .functions
        .iter_mut()
        .find(|f| {
            f.result_loans
                == vec![Some(ResultLoan {
                    input: 0,
                    path: vec![LoanPathStep::RecordField(0)],
                    mode: ParameterMode::In,
                })]
        })
        .expect("imported relationship lost");
    accessor.result_loans[0].as_mut().unwrap().path = vec![LoanPathStep::RecordField(1)];
    reject_raw(program);
}

#[test]
fn rl020_views_use_borrowed_exit_not_owner_transfer_authority() {
    let checked = checked(&format!("{ACCESSORS} fn main() effects [] {{}}"));
    let lowered = kir::lower(&checked).unwrap();
    for name in ["view", "edit", "read_only"] {
        let resource = &lowered.resource_ir().functions()[name];
        let operations = resource
            .certificate()
            .program()
            .blocks
            .iter()
            .flat_map(|block| &block.operations)
            .collect::<Vec<_>>();
        assert!(
            operations
                .iter()
                .any(|op| matches!(op, Op::ReturnBorrowedResults { .. }))
        );
        assert!(
            !operations
                .iter()
                .any(|op| matches!(op, Op::TransferOut { .. }))
        );
        let function = lowered
            .program()
            .functions
            .iter()
            .find(|f| f.name == name)
            .unwrap();
        assert!(
            function
                .blocks
                .iter()
                .flat_map(|block| &block.instructions)
                .any(|instruction| matches!(instruction.kind, InstructionKind::ViewBorrow { .. }))
        );
        assert!(
            !function
                .blocks
                .iter()
                .flat_map(|block| &block.instructions)
                .any(|instruction| matches!(
                    instruction.kind,
                    InstructionKind::BufferMove { .. } | InstructionKind::OwnerMove { .. }
                ))
        );
    }
}

#[test]
fn rl021_raw_result_inventory_bounds_modes_and_category_drift_reject() {
    let original = raw(&format!("{ACCESSORS} {RECORDS} fn main() effects [] {{}}"));
    for mutation in 0..9 {
        let mut program = original.clone();
        let function = function_mut(&mut program, "view");
        match mutation {
            0 => function.result_loans.clear(),
            1 => function.result_loans.push(None),
            2 => function.result_loans[0] = None,
            3 => function.result_loans[0].as_mut().unwrap().input = 1,
            4 => {
                function.result_loans[0].as_mut().unwrap().path = vec![LoanPathStep::RecordField(0)]
            }
            5 => function.result_loans[0].as_mut().unwrap().mode = ParameterMode::InOut,
            6 => function.result_loans[0].as_mut().unwrap().mode = ParameterMode::Take,
            7 => function.input_modes[0] = ParameterMode::Take,
            8 => {
                let instruction = function
                    .blocks
                    .iter_mut()
                    .flat_map(|block| &mut block.instructions)
                    .find(|instruction| {
                        matches!(instruction.kind, InstructionKind::ViewBorrow { .. })
                    })
                    .unwrap();
                let InstructionKind::ViewBorrow { output, input, .. } = instruction.kind.clone()
                else {
                    unreachable!()
                };
                instruction.kind = InstructionKind::BufferMove { output, input };
            }
            _ => unreachable!(),
        }
        reject_raw(program);
    }
}

#[test]
fn rl021_raw_relationship_root_path_and_actual_projection_reverified() {
    let original = raw(
        "record Pair {left Buffer<i64>,right Buffer<i64>} fn left(in p Pair)->in p.left Buffer<i64> effects [] {p field.borrow Pair left in} fn main() effects [] {}",
    );
    for mutation in 0..4 {
        let mut program = original.clone();
        let function = function_mut(&mut program, "left");
        match mutation {
            0 => {
                function.result_loans[0].as_mut().unwrap().path = vec![LoanPathStep::RecordField(1)]
            }
            1 => {
                function.result_loans[0].as_mut().unwrap().path =
                    vec![LoanPathStep::RecordField(usize::MAX)]
            }
            2 | 3 => {
                let instruction = function
                    .blocks
                    .iter_mut()
                    .flat_map(|block| &mut block.instructions)
                    .find(|instruction| {
                        matches!(instruction.kind, InstructionKind::ViewBorrow { .. })
                    })
                    .unwrap();
                let InstructionKind::ViewBorrow { path, .. } = &mut instruction.kind else {
                    unreachable!()
                };
                *path = if mutation == 2 {
                    vec![1]
                } else {
                    vec![usize::MAX]
                };
            }
            _ => unreachable!(),
        }
        reject_raw(program);
    }
}

#[test]
fn rl021_raw_owner_transferout_forgery_cannot_own_borrowed_storage() {
    let mut program =
        raw("fn view(in b Buffer<i64>)->in b Buffer<i64> effects [] {b} fn main() effects [] {}");
    let function = function_mut(&mut program, "view");
    function.result_loans[0] = None;
    for instruction in function
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.instructions)
    {
        if let InstructionKind::ViewBorrow { output, input, .. } = instruction.kind.clone() {
            instruction.kind = InstructionKind::BufferMove { output, input };
        }
    }
    reject_raw(program);
}

#[test]
fn rl004_rl021_text_view_token_cannot_be_reinterpreted_as_writable_buffer() {
    let original =
        raw("word readonly [inout Text -- in arg0 Text] effects [] {} fn main() effects [] {}");
    let mut program = original.clone();
    let function = function_mut(&mut program, "readonly");
    let next_id = function
        .blocks
        .iter()
        .flat_map(|block| {
            block.parameters.iter().copied().chain(
                block
                    .instructions
                    .iter()
                    .flat_map(|instruction| instruction.kind.outputs()),
            )
        })
        .map(|value| value.id.0)
        .max()
        .unwrap()
        + 1;
    let index = kir::Value {
        id: kir::ValueId(next_id),
        ty: Type::I64.into(),
    };
    let value = kir::Value {
        id: kir::ValueId(next_id + 1),
        ty: Type::I64.into(),
    };
    let entry_id = function.entry;
    let entry = function
        .blocks
        .iter_mut()
        .find(|block| block.id == entry_id)
        .unwrap();
    let (position, text_view) = entry
        .instructions
        .iter()
        .enumerate()
        .find_map(|(position, instruction)| match instruction.kind {
            InstructionKind::ViewBorrow {
                output,
                mode: ParameterMode::InOut,
                ..
            } if matches!(output.ty, khan::ast::InterfaceSort::Data(Type::Defined(_))) => {
                Some((position, output))
            }
            _ => None,
        })
        .expect("inout Text word input must enter as an exclusive access control");
    entry.instructions.splice(
        position + 1..position + 1,
        [
            kir::Instruction {
                kind: InstructionKind::Constant {
                    output: index,
                    value: khan::ast::Literal::I64(0),
                },
                span: Default::default(),
            },
            kir::Instruction {
                kind: InstructionKind::Constant {
                    output: value,
                    value: khan::ast::Literal::I64(1),
                },
                span: Default::default(),
            },
            kir::Instruction {
                kind: InstructionKind::BufferSet {
                    buffer: text_view,
                    index,
                    value,
                },
                span: Default::default(),
            },
        ],
    );
    let error = kir::verify(program, &Default::default()).unwrap_err();
    assert!(matches!(error.code, "K006" | "K003"), "{error}");
}

#[test]
fn rl004_rl020_shared_text_result_cannot_convert_to_consuming_owner() {
    reject_source(
        r#"
word readonly [inout Text -- in arg0 Text] effects [] {}
fn consume(take t Text) effects [] {t drop}
fn main() effects [allocation trap] {
    "x" let t t readonly let view view consume t drop
}
"#,
    );
}

#[test]
fn rl020_rl021_raw_copy_result_cannot_claim_view_category() {
    let mut program =
        raw("fn length(in b Buffer<i64>)->i64 effects [] {b buffer.len} fn main() effects [] {}");
    function_mut(&mut program, "length").result_loans[0] = Some(ResultLoan {
        input: 0,
        path: vec![],
        mode: ParameterMode::In,
    });
    reject_raw(program);
}

#[test]
fn rl020_rl021_raw_borrowed_call_result_cannot_supply_owner_cleanup() {
    let mut program = admit_body("1 buffer.new let b b view let v v buffer.len drop v drop b drop");
    let function = function_mut(&mut program, "main");
    let instruction = function
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.instructions)
        .find(|instruction| {
            matches!(
                instruction.kind,
                InstructionKind::ViewEnd {
                    conditional: false,
                    ..
                }
            )
        })
        .expect("explicit view drop must lower to ViewEnd");
    let InstructionKind::ViewEnd { input, .. } = instruction.kind.clone() else {
        unreachable!()
    };
    instruction.kind = InstructionKind::BufferDrop {
        buffer: input,
        conditional: false,
    };
    reject_raw(program);
}

#[test]
fn rl021_raw_view_cannot_be_ended_before_return_or_used_as_owner_drop() {
    let original =
        raw("fn view(in b Buffer<i64>)->in b Buffer<i64> effects [] {b} fn main() effects [] {}");
    for owner_drop in [false, true] {
        let mut program = original.clone();
        let function = function_mut(&mut program, "view");
        let block = function
            .blocks
            .iter_mut()
            .find(|block| matches!(block.terminator, Terminator::Return(_)))
            .unwrap();
        let Terminator::Return(outputs) = &block.terminator else {
            unreachable!()
        };
        let input = outputs[0];
        block.instructions.push(kir::Instruction {
            kind: if owner_drop {
                InstructionKind::BufferDrop {
                    buffer: input,
                    conditional: false,
                }
            } else {
                InstructionKind::ViewEnd {
                    input,
                    conditional: false,
                }
            },
            span: Default::default(),
        });
        reject_raw(program);
    }
}

#[test]
fn rl021_raw_shared_view_move_cannot_escalate_permission() {
    let mut program =
        admit_body("1 buffer.new let b b view let first first let second second drop b drop");
    let function = function_mut(&mut program, "main");
    let instruction = function
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.instructions)
        .find(|instruction| matches!(instruction.kind, InstructionKind::ViewMove { .. }))
        .unwrap();
    let InstructionKind::ViewMove { mode, .. } = &mut instruction.kind else {
        unreachable!()
    };
    *mode = ParameterMode::InOut;
    reject_raw(program);
}

#[test]
fn rl028_source_profile_and_raw_profile_downgrades_reject() {
    let source =
        "fn view(in b Buffer<i64>)->in b Buffer<i64> effects [] {b} fn main() effects [] {}";
    let checked = checked(source);
    let original = kir::lower(&checked).unwrap().into_program();
    for profile in [
        LanguageProfile::Legacy,
        LanguageProfile::RowEffectsExperiment0,
        LanguageProfile::AnnotatedGenericsExperiment0,
        LanguageProfile::DataTypesExperiment0,
        LanguageProfile::TextBytesExperiment0,
        LanguageProfile::TextViewsExperiment0,
    ] {
        assert!(khan::compile_with_profile(source, &Default::default(), profile).is_err());
        let mut program = original.clone();
        program.profile = profile;
        reject_raw(program);
        assert!(
            khan::check::check_with_profile(
                checked.clone().into_program(),
                &Default::default(),
                profile
            )
            .is_err()
        );
    }
}

#[test]
fn tagged_shared_payload_contracts_reject_for_all_families_and_field_contexts() {
    use khan::type_context::SharedHandleFamily;
    let original = raw(
        "record Boxed {payload Buffer<i64>}
         fn view(in b Buffer<i64>)->in b Buffer<i64> effects [] {b}
         fn payload(in b Boxed)->in b.payload Buffer<i64> effects [] {b field.borrow Boxed payload in}
         fn whole(in b Boxed)->in b Boxed effects [] {b}
         fn main() effects [] {}",
    );
    for family in [
        SharedHandleFamily::LocalStrong,
        SharedHandleFamily::LocalWeak,
        SharedHandleFamily::AtomicStrong,
        SharedHandleFamily::AtomicWeak,
    ] {
        for name in ["view", "payload", "whole"] {
            let mut program = original.clone();
            function_mut(&mut program, name).result_loans[0]
                .as_mut()
                .unwrap()
                .path = vec![LoanPathStep::SharedPayload { family }];
            let error = kir::verify(program, &Default::default()).unwrap_err();
            assert_eq!(error.code, "RL005", "{error}");
            assert!(error.message.contains("shared payload"), "{error}");
        }
    }
}

#[test]
fn tagged_relationship_path_work_is_charged_before_scanning() {
    use khan::type_context::SharedHandleFamily;
    let mut program = raw("fn view(in b Buffer<i64>)->in b Buffer<i64> effects [] {b}");
    let relation = function_mut(&mut program, "view").result_loans[0]
        .as_mut()
        .unwrap();
    relation.path = vec![LoanPathStep::RecordField(0); 10_000];
    relation.path[9_999] = LoanPathStep::SharedPayload {
        family: SharedHandleFamily::AtomicWeak,
    };
    let limits = kir::VerificationLimits {
        max_steps: 1_000,
        ..Default::default()
    };
    let error = kir::verify(program, &limits).unwrap_err();
    assert_eq!(error.code, "K900", "{error}");
    assert!(
        error.message.contains("relationship work budget"),
        "{error}"
    );
}
