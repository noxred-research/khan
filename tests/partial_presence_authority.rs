use khan::{ast::Type, ownership::*, type_context::*};
fn shape() -> OwnershipShape {
    let mut raw = RawTypeTable::legacy();
    raw.types.push(TypeDefinition::Record {
        identity: NominalIdentity {
            source_digest: [88; 32],
            declaration: "R".into(),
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
            Field {
                name: "n".into(),
                ty: 0,
            },
        ],
    });
    TypeContext::validate(&raw, &Default::default())
        .unwrap()
        .ownership_shape(Type::Defined(6), Default::default())
        .unwrap()
}
fn block(id: u32, operations: Vec<Op>, terminator: Terminator) -> BasicBlock {
    BasicBlock {
        id: BlockId(id),
        operations,
        terminator,
    }
}
fn branch(t: u32, e: u32) -> Terminator {
    Terminator::Branch {
        then_block: BlockId(t),
        else_block: BlockId(e),
    }
}
fn go(t: u32) -> Terminator {
    Terminator::Goto(BlockId(t))
}
fn p(origin: bool) -> OwnershipProgram {
    let s = shape();
    let mut take = vec![];
    if origin {
        take.extend([
            Op::PathTake {
                parent_in: Place(0),
                parent_out: Place(1),
                field_out: None,
                path: vec![2],
            },
            Op::BindEdges {
                bindings: vec![(Place(1), Place(0))],
            },
        ]);
    }
    let replace = || {
        vec![
            Op::AllocateTyped {
                place: Place(10),
                region: Region(0),
                shape: s.field(0).unwrap(),
            },
            Op::PathReplace {
                parent_in: Place(0),
                parent_out: Place(1),
                incoming: Some(Place(10)),
                path: vec![0],
            },
            Op::BindEdges {
                bindings: vec![(Place(1), Place(0))],
            },
        ]
    };
    OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            block(
                0,
                vec![
                    Op::AllocateTyped {
                        place: Place(0),
                        region: Region(0),
                        shape: s.clone(),
                    },
                    Op::Project {
                        from: Place(0),
                        to: Place(50),
                        field: 1,
                        loan: LoanId(7),
                        kind: LoanKind::Shared,
                        region: Region(0),
                    },
                ],
                branch(1, 2),
            ),
            block(1, take, go(3)),
            block(2, vec![], go(3)),
            block(3, vec![], branch(4, 5)),
            block(4, replace(), go(6)),
            block(5, replace(), go(6)),
            block(
                6,
                vec![
                    Op::EndProjection { place: Place(50) },
                    Op::Drop { place: Place(0) },
                ],
                Terminator::Return,
            ),
        ],
    }
}
#[test]
fn unrelated_copy_presence_cannot_authorize_protected_owner_installations() {
    for origin in [false, true] {
        let result = verify(&p(origin), &Default::default());
        println!(
            "presence-origin={origin}: {}",
            result
                .as_ref()
                .map(|_| "ACCEPT".to_owned())
                .unwrap_or_else(|e| format!("{} {}", e.code, e.message))
        );
        assert!(
            result.is_err(),
            "unrelated Copy presence origin must not grant protected leaf restoration"
        );
    }
}
