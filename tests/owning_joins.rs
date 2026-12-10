use khan::{Limits, check::LanguageProfile, ownership::*};
fn compile(source: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
}
#[test]
fn fresh_concrete_record_alternatives_execute() {
    let checked = compile(include_str!("fixtures/owning-joins/concrete-red.kh")).unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "41\n"
    );
}
#[test]
fn fresh_unused_universal_record_alternatives_pass() {
    compile(include_str!("fixtures/owning-joins/generic-red.kh")).unwrap();
}
fn allocation(place: u32) -> Op {
    Op::Allocate {
        place: Place(place),
        region: Region(0),
        capabilities: Capabilities {
            transfer: true,
            share: true,
        },
    }
}
fn diamond(yes: Vec<Op>, no: Vec<Op>, exit: Vec<Op>) -> OwnershipProgram {
    OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            BasicBlock {
                id: BlockId(0),
                operations: vec![],
                terminator: Terminator::Branch {
                    then_block: BlockId(1),
                    else_block: BlockId(2),
                },
            },
            BasicBlock {
                id: BlockId(1),
                operations: yes,
                terminator: Terminator::Goto(BlockId(3)),
            },
            BasicBlock {
                id: BlockId(2),
                operations: no,
                terminator: Terminator::Goto(BlockId(3)),
            },
            BasicBlock {
                id: BlockId(3),
                operations: exit,
                terminator: Terminator::Return,
            },
        ],
    }
}
#[test]
fn fresh_kernel_alternatives_pass_but_caps_disagree() {
    let exit = vec![Op::Drop { place: Place(1) }];
    verify(
        &diamond(vec![allocation(1)], vec![allocation(1)], exit.clone()),
        &Default::default(),
    )
    .unwrap();
    let mut changed = allocation(1);
    if let Op::Allocate { capabilities, .. } = &mut changed {
        capabilities.share = false;
    }
    assert_eq!(
        verify(
            &diamond(vec![allocation(1)], vec![changed], exit),
            &Default::default()
        )
        .unwrap_err()
        .code,
        "O200"
    );
}
#[test]
fn renamed_live_loans_are_rejected() {
    let branch = vec![
        allocation(1),
        Op::Borrow {
            loan: LoanId(1),
            place: Place(1),
            kind: LoanKind::Shared,
            region: Region(0),
        },
    ];
    assert_eq!(
        verify(
            &diamond(
                branch.clone(),
                branch,
                vec![
                    Op::EndLoan { loan: LoanId(1) },
                    Op::Drop { place: Place(1) }
                ]
            ),
            &Default::default()
        )
        .unwrap_err()
        .code,
        "O200"
    );
}
#[test]
fn replacing_a_loop_carried_allocation_remains_rejected() {
    let program = OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            BasicBlock {
                id: BlockId(0),
                operations: vec![allocation(1)],
                terminator: Terminator::Goto(BlockId(1)),
            },
            BasicBlock {
                id: BlockId(1),
                operations: vec![Op::Drop { place: Place(1) }, allocation(1)],
                terminator: Terminator::Goto(BlockId(1)),
            },
        ],
    };
    assert_eq!(
        verify(&program, &Default::default()).unwrap_err().code,
        "O200"
    );
}
#[test]
fn fresh_alternatives_inside_balanced_loop_pass() {
    let source = "record Box {b Buffer<i64>} fn main() effects [allocation trap nontermination-possible] {while {false} {true if {1 buffer.new record.new Box} else {2 buffer.new record.new Box} drop}}";
    compile(source).unwrap();
    compile("record Box generic [T] where [T Copy] {b Buffer<i64>,value T} word loop generic [T] where [T Copy] [T --] effects [allocation trap nontermination-possible] {let v while {false} {true if {1 buffer.new v record.new Box[T]} else {2 buffer.new v record.new Box[T]} drop}} fn main() effects [] {}").unwrap();
}
#[test]
fn nested_fresh_records_with_common_owner_execute() {
    let source = "record Box {b Buffer<i64>,value i64} record Outer {a Box,b Box} fn main() effects [allocation trap host-io] {3 buffer.new let common true if {1 buffer.new 7 record.new Box 2 buffer.new 9 record.new Box record.new Outer} else {2 buffer.new 7 record.new Box 1 buffer.new 9 record.new Box record.new Outer} let result result field.with Outer a in {field.get Box value} println common buffer.len println}";
    let checked = compile(source).unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "7\n3\n"
    );
}
#[test]
fn take_result_alternatives_and_terminal_sibling_pass() {
    compile("record Box {b Buffer<i64>} fn factory()->Box effects [allocation trap] {1 buffer.new record.new Box} fn main() effects [allocation trap] {true if {factory} else {factory} drop true if {factory drop trap} else {factory} drop}").unwrap();
}
#[test]
fn one_sided_consumption_and_projection_escape_fail() {
    assert!(compile("record Box {b Buffer<i64>} fn main() effects [allocation trap] {1 buffer.new record.new Box let x true if {x drop 2 buffer.new record.new Box} else {1 buffer.new record.new Box} drop x drop}").is_err());
    assert!(compile("record Box {b Buffer<i64>} fn main() effects [allocation trap] {1 buffer.new record.new Box let x x field.with Box b in {true if {} else {}}}").is_err());
}
#[test]
fn common_allocation_cannot_be_permuted_at_join() {
    let mut p = diamond(
        vec![],
        vec![
            Op::Move {
                from: Place(1),
                to: Place(3),
            },
            Op::Move {
                from: Place(2),
                to: Place(1),
            },
            Op::Move {
                from: Place(3),
                to: Place(2),
            },
        ],
        vec![Op::Drop { place: Place(1) }, Op::Drop { place: Place(2) }],
    );
    p.blocks[0].operations = vec![allocation(1), allocation(2)];
    assert_eq!(verify(&p, &Default::default()).unwrap_err().code, "O200");
}
#[test]
fn live_job_and_region_disagreement_reject() {
    let branch = vec![
        allocation(1),
        Op::Submit {
            job: JobId(1),
            reads: vec![Place(1)],
            writes: vec![],
        },
    ];
    let p = diamond(
        branch.clone(),
        branch,
        vec![Op::Complete { job: JobId(1) }, Op::Drop { place: Place(1) }],
    );
    assert_eq!(verify(&p, &Default::default()).unwrap_err().code, "O200");
    let p = diamond(
        vec![allocation(1)],
        vec![Op::BeginRegion { region: Region(1) }, allocation(1)],
        vec![Op::Drop { place: Place(1) }],
    );
    assert_eq!(verify(&p, &Default::default()).unwrap_err().code, "O200");
}
#[test]
fn nested_irreducible_cycle_keeps_exact_identities() {
    // The maximal SCC has one entry H; the inner A/B cycle has two entries.
    let p = OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            BasicBlock {
                id: BlockId(0),
                operations: vec![],
                terminator: Terminator::Goto(BlockId(1)),
            },
            BasicBlock {
                id: BlockId(1),
                operations: vec![allocation(1)],
                terminator: Terminator::Branch {
                    then_block: BlockId(2),
                    else_block: BlockId(3),
                },
            },
            BasicBlock {
                id: BlockId(2),
                operations: vec![Op::Drop { place: Place(1) }, allocation(1)],
                terminator: Terminator::Branch {
                    then_block: BlockId(3),
                    else_block: BlockId(4),
                },
            },
            BasicBlock {
                id: BlockId(3),
                operations: vec![Op::Drop { place: Place(1) }, allocation(1)],
                terminator: Terminator::Branch {
                    then_block: BlockId(2),
                    else_block: BlockId(4),
                },
            },
            BasicBlock {
                id: BlockId(4),
                operations: vec![Op::Drop { place: Place(1) }],
                terminator: Terminator::Goto(BlockId(1)),
            },
        ],
    };
    assert_eq!(verify(&p, &Default::default()).unwrap_err().code, "O200");
    let mut exact = p;
    exact.blocks[2].operations.clear();
    exact.blocks[3].operations.clear();
    verify(&exact, &Default::default()).unwrap();
}
#[test]
fn trap_checkpoint_and_omitted_fresh_alternatives_preserve_affinity() {
    compile("record Box {b Buffer<i64>} fn main() effects [allocation trap] {true if {1 buffer.new record.new Box} else {2 buffer.new record.new Box} let x trap x field.with Box b in {buffer.len drop}}").unwrap();
    compile("record Box {b Buffer<i64>} fn main() effects [trap] {trap true if {1 buffer.new record.new Box} else {2 buffer.new record.new Box} let x x field.with Box b in {buffer.len drop}}").unwrap();
    assert!(compile("record Box {b Buffer<i64>} fn main() effects [trap] {trap true if {1 buffer.new record.new Box} else {2 buffer.new record.new Box} let x x drop x field.with Box b in {buffer.len drop}}").is_err());
}
#[test]
fn duplicate_target_branch_keeps_single_cfg_edge() {
    let mut p = diamond(
        vec![allocation(1)],
        vec![allocation(1)],
        vec![Op::Drop { place: Place(1) }],
    );
    p.entry = BlockId(4);
    p.blocks.push(BasicBlock {
        id: BlockId(4),
        operations: vec![],
        terminator: Terminator::Branch {
            then_block: BlockId(0),
            else_block: BlockId(0),
        },
    });
    verify(&p, &Default::default()).unwrap();
}
#[test]
fn consumed_common_constituent_can_change_result_path() {
    compile("record Pair {a Buffer<i64>,b Buffer<i64>} fn main() effects [allocation trap] {1 buffer.new let existing true if {existing 2 buffer.new record.new Pair} else {existing 3 buffer.new record.new Pair} drop}").unwrap();
    compile("record Pair {a Buffer<i64>,b Buffer<i64>} fn main() effects [allocation trap] {1 buffer.new let existing true if {existing 2 buffer.new record.new Pair} else {3 buffer.new existing record.new Pair} drop}").unwrap();
}
#[test]
fn instantiated_generic_join_executes_copy_payload() {
    let source = "record Box generic [T] where [T Copy] {b Buffer<i64>,value T} word select generic [T] where [T Copy] [T -- Box[T]] effects [allocation trap] {let v true if {1 buffer.new v record.new Box[T]} else {2 buffer.new v record.new Box[T]}} fn main() effects [allocation trap host-io] {true generic.call select [bool] field.get Box[bool] value println}";
    let checked = compile(source).unwrap();
    assert_eq!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .output,
        "true\n"
    );
}
#[test]
fn consumed_old_or_fresh_results_reconcile_without_external_aliases() {
    let mut p = diamond(
        vec![],
        vec![Op::Drop { place: Place(1) }, allocation(1)],
        vec![Op::Drop { place: Place(1) }],
    );
    p.blocks[0].operations = vec![allocation(1)];
    assert_eq!(verify(&p, &Default::default()).unwrap_err().code, "O200");
    for source in [
        "record Box {b Buffer<i64>} fn main() effects [allocation trap] {1 buffer.new record.new Box true if {} else {drop 2 buffer.new record.new Box} drop}",
        "record Box {b Buffer<i64>} fn main() effects [allocation trap] {1 buffer.new record.new Box let existing true if {existing} else {existing drop 2 buffer.new record.new Box} drop}",
        "record Box {b Buffer<i64>} fn pick(take x Box)->Box effects [allocation trap] {true if {x} else {x drop 2 buffer.new record.new Box}} fn main() effects [allocation trap] {1 buffer.new record.new Box pick drop}",
        "record Box generic [T] where [T Copy] {b Buffer<i64>,value T} word choose generic [T] where [T Copy] [T -- Box[T]] effects [allocation trap] {let v 1 buffer.new v record.new Box[T] let existing true if {existing} else {existing drop 2 buffer.new v record.new Box[T]}} fn main() effects [] {}",
        "record Box generic [T] where [T Copy] {b Buffer<i64>,value T} word choose generic [T] where [T Copy] [Box[T] T -- Box[T]] effects [allocation trap] {let v true if {} else {drop 2 buffer.new v record.new Box[T]}} fn main() effects [] {}",
    ] {
        compile(source).unwrap();
    }
}
#[test]
fn old_fresh_phi_tombstones_named_owners_on_both_arms() {
    for tail in [
        "drop x field.with Box b in {buffer.len drop}",
        "x field.with Box b in {buffer.len drop} drop",
        "let result trap x field.with Box b in {buffer.len drop}",
    ] {
        let source = format!(
            "record Box {{b Buffer<i64>}} fn main() effects [allocation trap] {{1 buffer.new record.new Box let x true if {{x}} else {{x drop 2 buffer.new record.new Box}} {tail}}}"
        );
        assert!(
            compile(&source).is_err(),
            "stale named binding accepted: {tail}"
        );
    }
    assert!(compile("record Box generic [T] where [T Copy] {b Buffer<i64>,value T} word bad generic [T] where [T Copy] [T -- Box[T]] effects [allocation trap] {let v 1 buffer.new v record.new Box[T] let x true if {x} else {x drop 2 buffer.new v record.new Box[T]} x field.get Box[T] value drop} fn main() effects [] {}").is_err());
}
#[test]
fn actual_old_fresh_take_selection_runs_both_alternatives() {
    for flag in ["true", "false"] {
        let source = format!(
            "record Box {{b Buffer<i64>}} fn pick(take x Box, flag bool)->Box effects [allocation trap] {{flag if {{x}} else {{x drop 2 buffer.new record.new Box}}}} fn main() effects [allocation trap host-io] {{1 buffer.new record.new Box {flag} pick field.with Box b in {{buffer.len}} println}}"
        );
        let checked = compile(&source).unwrap();
        assert_eq!(
            khan::eval::execute(&checked, "main", vec![], &Default::default())
                .unwrap()
                .output,
            if flag == "true" { "1\n" } else { "2\n" }
        );
    }
}
#[test]
fn consumed_tuple_and_field_permutations_execute_both_arms() {
    compile("record Box generic [T] where [T Copy] {b Buffer<i64>,value T} word pick generic [T] where [T Copy] [Box[T] Box[T] bool -- Box[T] Box[T]] effects [] {if {} else {swap}} fn main() effects [] {}").unwrap();
    for flag in ["true", "false"] {
        let tuple = format!(
            "record Box {{b Buffer<i64>}} fn pick(take a Box,take b Box,flag bool)->(Box,Box) effects [] {{flag if {{a b}} else {{b a}}}} fn main() effects [allocation trap host-io] {{1 buffer.new record.new Box 2 buffer.new record.new Box {flag} pick field.with Box b in {{buffer.len}} println field.with Box b in {{buffer.len}} println}}"
        );
        let checked = compile(&tuple).unwrap();
        assert_eq!(
            khan::eval::execute(&checked, "main", vec![], &Default::default())
                .unwrap()
                .output,
            if flag == "true" { "2\n1\n" } else { "1\n2\n" }
        );
        let fields = format!(
            "record Pair {{left Buffer<i64>,right Buffer<i64>}} fn pick(take a Buffer<i64>,take b Buffer<i64>,flag bool)->Pair effects [] {{flag if {{a b record.new Pair}} else {{b a record.new Pair}}}} fn main() effects [allocation trap host-io] {{1 buffer.new 2 buffer.new {flag} pick field.with Pair left in {{buffer.len}} println}}"
        );
        let checked = compile(&fields).unwrap();
        assert_eq!(
            khan::eval::execute(&checked, "main", vec![], &Default::default())
                .unwrap()
                .output,
            if flag == "true" { "1\n" } else { "2\n" }
        );
    }
}
#[test]
fn raw_phi_edges_require_actual_consuming_moves() {
    let checked=compile("record Box {b Buffer<i64>} fn pick(take x Box,flag bool)->Box effects [allocation trap] {flag if {x} else {x drop 2 buffer.new record.new Box}} fn main() effects [allocation trap] {1 buffer.new record.new Box true pick drop}").unwrap();
    let raw = khan::kir::lower(&checked).unwrap().program().clone();
    for remove_all in [false, true] {
        let mut changed = raw.clone();
        let pick = changed
            .functions
            .iter_mut()
            .find(|f| f.name == "pick")
            .unwrap();
        let mut removed = 0;
        for block in &mut pick.blocks {
            let khan::kir::Terminator::Jump(edge) = &mut block.terminator else {
                continue;
            };
            if let Some((index, input)) =
                block
                    .instructions
                    .iter()
                    .enumerate()
                    .find_map(|(index, i)| match i.kind {
                        khan::kir::InstructionKind::OwnerMove { output, input }
                            if edge.arguments.first() == Some(&output) =>
                        {
                            Some((index, input))
                        }
                        _ => None,
                    })
            {
                edge.arguments[0] = input;
                block.instructions.remove(index);
                removed += 1;
                if !remove_all {
                    break;
                }
            }
        }
        assert!(removed > 0);
        assert!(khan::kir::verify(changed, &Default::default()).is_err());
    }
    let checked=compile("record Box {b Buffer<i64>} fn pick(take a Box,take b Box,flag bool)->(Box,Box) effects [] {flag if {a b} else {b a}} fn main() effects [allocation trap] {1 buffer.new record.new Box 2 buffer.new record.new Box true pick drop drop}").unwrap();
    let mut changed = khan::kir::lower(&checked).unwrap().program().clone();
    let pick = changed
        .functions
        .iter_mut()
        .find(|f| f.name == "pick")
        .unwrap();
    let edge = pick
        .blocks
        .iter_mut()
        .find_map(|block| match &mut block.terminator {
            khan::kir::Terminator::Jump(edge) if edge.arguments.len() == 2 => Some(edge),
            _ => None,
        })
        .unwrap();
    edge.arguments[0] = edge.arguments[1];
    assert!(khan::kir::verify(changed, &Default::default()).is_err());
}
#[test]
fn packed_external_owner_places_keep_constituent_identity() {
    use khan::type_context::{Field, NominalIdentity, RawTypeTable, TypeContext, TypeDefinition};
    let mut types = RawTypeTable::legacy();
    types.types.push(TypeDefinition::Record {
        identity: NominalIdentity {
            source_digest: [19; 32],
            declaration: "Pair".into(),
            arguments: vec![],
        },
        fields: vec![
            Field {
                name: "a".into(),
                ty: 5,
            },
            Field {
                name: "b".into(),
                ty: 5,
            },
        ],
    });
    let context = TypeContext::validate(&types, &Default::default()).unwrap();
    let shape = context
        .ownership_shape(khan::ast::Type::Defined(6), Default::default())
        .unwrap();
    let mut p = diamond(
        vec![],
        vec![
            Op::Move {
                from: Place(1),
                to: Place(3),
            },
            Op::Move {
                from: Place(2),
                to: Place(1),
            },
            Op::Move {
                from: Place(3),
                to: Place(2),
            },
        ],
        vec![Op::Drop { place: Place(1) }, Op::Drop { place: Place(2) }],
    );
    p.blocks[0].operations = vec![
        allocation(10),
        allocation(11),
        allocation(12),
        allocation(13),
        Op::Pack {
            place: Place(1),
            region: Region(0),
            shape: shape.clone(),
            fields: vec![(0, Place(10)), (1, Place(11))],
        },
        Op::Pack {
            place: Place(2),
            region: Region(0),
            shape,
            fields: vec![(0, Place(12)), (1, Place(13))],
        },
    ];
    assert_eq!(verify(&p, &Default::default()).unwrap_err().code, "O200");
}
