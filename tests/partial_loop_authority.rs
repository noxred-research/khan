//! Raw abstract callers cannot authorize replacement allocation identities on loops.
use khan::ast::Type;
use khan::ownership::*;
use khan::type_context::{
    Field, NominalIdentity, OwnershipShape, RawTypeTable, TypeContext, TypeDefinition,
};
fn owner() -> OwnershipShape {
    let mut raw = RawTypeTable::legacy();
    raw.types.push(TypeDefinition::Record {
        identity: NominalIdentity {
            source_digest: [73; 32],
            declaration: "Pair".into(),
            arguments: vec![],
        },
        fields: vec![
            Field {
                name: "left".into(),
                ty: 5,
            },
            Field {
                name: "right".into(),
                ty: 5,
            },
            Field {
                name: "marker".into(),
                ty: 0,
            },
        ],
    });
    TypeContext::validate(&raw, &Default::default())
        .unwrap()
        .ownership_shape(Type::Defined(6), Default::default())
        .unwrap()
}
fn loop_program(body: Vec<Op>) -> OwnershipProgram {
    OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            BasicBlock {
                id: BlockId(0),
                operations: vec![Op::AllocateTyped {
                    place: Place(0),
                    region: Region(0),
                    shape: owner(),
                }],
                terminator: Terminator::Goto(BlockId(1)),
            },
            BasicBlock {
                id: BlockId(1),
                operations: vec![],
                terminator: Terminator::Branch {
                    then_block: BlockId(2),
                    else_block: BlockId(3),
                },
            },
            BasicBlock {
                id: BlockId(2),
                operations: body,
                terminator: Terminator::Goto(BlockId(1)),
            },
            BasicBlock {
                id: BlockId(3),
                operations: vec![Op::Drop { place: Place(0) }],
                terminator: Terminator::Return,
            },
        ],
    }
}
#[test]
fn raw_replacement_loop_cannot_mint_restored_slot_authority() {
    let program = loop_program(vec![
        Op::Allocate {
            place: Place(10),
            region: Region(0),
            capabilities: Capabilities {
                transfer: true,
                share: true,
            },
        },
        Op::PathReplace {
            parent_in: Place(0),
            parent_out: Place(1),
            incoming: Some(Place(10)),
            path: vec![0],
        },
        Op::Move {
            from: Place(1),
            to: Place(0),
        },
    ]);
    assert_eq!(
        verify(&program, &Default::default()).unwrap_err().code,
        "O200"
    );
}
#[test]
fn exact_take_and_restore_can_continue_without_allocation_alpha_equivalence() {
    let program = loop_program(vec![
        Op::PathTake {
            parent_in: Place(0),
            parent_out: Place(1),
            field_out: Some(Place(10)),
            path: vec![0],
        },
        Op::PathInit {
            parent_in: Place(1),
            parent_out: Place(2),
            incoming: Some(Place(10)),
            path: vec![0],
        },
        Op::Move {
            from: Place(2),
            to: Place(0),
        },
    ]);
    assert_eq!(
        verify(&program, &Default::default())
            .unwrap()
            .exit_summaries()[0]
            .retained_allocations,
        0
    );
}
#[test]
fn absent_copy_storage_cannot_continue_on_backedge() {
    let program = loop_program(vec![
        Op::PathTake {
            parent_in: Place(0),
            parent_out: Place(1),
            field_out: None,
            path: vec![2],
        },
        Op::Move {
            from: Place(1),
            to: Place(0),
        },
    ]);
    assert_eq!(
        verify(&program, &Default::default()).unwrap_err().code,
        "O200"
    );
}
#[test]
fn terminal_partial_consumption_needs_no_returning_edge_authority() {
    let mut program = loop_program(vec![
        Op::PathTake {
            parent_in: Place(0),
            parent_out: Place(1),
            field_out: Some(Place(10)),
            path: vec![0],
        },
        Op::Drop { place: Place(10) },
        Op::Drop { place: Place(1) },
    ]);
    program.blocks[2].terminator = Terminator::Return;
    assert_eq!(
        verify(&program, &Default::default())
            .unwrap()
            .exit_summaries()
            .len(),
        2
    );
}
#[test]
fn logical_edge_permutation_keeps_each_allocation_and_no_extra_owner() {
    let mut program = loop_program(vec![
        Op::BindEdges {
            bindings: vec![(Place(0), Place(9))],
        },
        Op::BindEdges {
            bindings: vec![(Place(9), Place(0))],
        },
    ]);
    assert_eq!(
        verify(&program, &Default::default())
            .unwrap()
            .exit_summaries()[0]
            .retained_allocations,
        0
    );
    program.blocks[2].operations = vec![Op::BindEdges {
        bindings: vec![(Place(0), Place(9)), (Place(0), Place(10))],
    }];
    assert_eq!(
        verify(&program, &Default::default()).unwrap_err().code,
        "O103"
    );
}
#[test]
fn logical_edge_binding_cannot_erase_borrowed_input_or_revive_old_binding() {
    let inputs = [Input {
        place: Place(0),
        kind: InputKind::Shared,
        capabilities: Capabilities {
            transfer: true,
            share: true,
        },
    }];
    let mut program = OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![BasicBlock {
            id: BlockId(0),
            operations: vec![
                Op::BindEdges {
                    bindings: vec![(Place(0), Place(1))],
                },
                Op::Access {
                    place: Place(1),
                    kind: AccessKind::Read,
                },
            ],
            terminator: Terminator::Return,
        }],
    };
    verify_with_inputs(&program, &inputs, &Default::default()).unwrap();
    program.blocks[0]
        .operations
        .push(Op::Drop { place: Place(1) });
    assert_eq!(
        verify_with_inputs(&program, &inputs, &Default::default())
            .unwrap_err()
            .code,
        "O107"
    );
    program.blocks[0].operations.pop();
    program.blocks[0].operations.push(Op::Access {
        place: Place(0),
        kind: AccessKind::Read,
    });
    assert_eq!(
        verify_with_inputs(&program, &inputs, &Default::default())
            .unwrap_err()
            .code,
        "O100"
    );
}
