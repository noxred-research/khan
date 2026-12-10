use khan::ast::Type;
use khan::type_context::*;
fn raw() -> RawTypeTable {
    let mut raw = RawTypeTable::legacy();
    for (name, fields) in [
        (
            "Pair",
            vec![
                Field {
                    name: "left".into(),
                    ty: 5,
                },
                Field {
                    name: "right".into(),
                    ty: 5,
                },
            ],
        ),
        (
            "Outer",
            vec![
                Field {
                    name: "pair".into(),
                    ty: 6,
                },
                Field {
                    name: "marker".into(),
                    ty: 0,
                },
            ],
        ),
    ] {
        raw.types.push(TypeDefinition::Record {
            identity: NominalIdentity {
                source_digest: [1; 32],
                declaration: name.into(),
                arguments: vec![],
            },
            fields,
        });
    }
    raw
}
#[test]
fn nested_shape_is_context_bound_and_preserves_semantic_hash() {
    let context = TypeContext::validate(&raw(), &TypeContextLimits::default()).unwrap();
    let shape = context
        .ownership_shape(Type::Defined(7), OwnershipShapeLimits::default())
        .unwrap();
    assert_eq!(shape.leaf_paths(), vec![vec![0, 0], vec![0, 1]]);
    assert!(!shape.capabilities().copy);
    assert!(shape.capabilities().transfer && shape.capabilities().share);
    assert_eq!(
        shape.canonical_hash(),
        context.hash_of(Type::Defined(7)).unwrap()
    );
    assert!(shape.belongs_to(&context.clone()));
    assert!(
        !shape.belongs_to(&TypeContext::validate(&raw(), &TypeContextLimits::default()).unwrap())
    );
    assert!(shape.project(&[0, 2]).is_none());
}
#[test]
fn occurrence_budget_rejects_dag_expansion() {
    let mut raw = raw();
    for index in 8..20 {
        raw.types.push(TypeDefinition::Record {
            identity: NominalIdentity {
                source_digest: [1; 32],
                declaration: format!("Level{index}"),
                arguments: vec![],
            },
            fields: vec![
                Field {
                    name: "a".into(),
                    ty: index - 1,
                },
                Field {
                    name: "b".into(),
                    ty: index - 1,
                },
            ],
        });
    }
    let context = TypeContext::validate(&raw, &TypeContextLimits::default()).unwrap();
    assert!(
        context
            .ownership_shape(Type::Defined(19), OwnershipShapeLimits::default())
            .is_err()
    );
    assert!(
        context
            .ownership_shape(
                Type::Defined(6),
                OwnershipShapeLimits {
                    max_leaves: 1,
                    ..Default::default()
                }
            )
            .is_err()
    );
    assert!(
        context
            .ownership_shape(
                Type::Defined(7),
                OwnershipShapeLimits {
                    max_depth: 2,
                    ..Default::default()
                }
            )
            .is_err()
    );
}
#[test]
fn empty_records_copy_text_bytes_are_distinct_affine_leaves_and_union_is_gated() {
    let mut raw = raw();
    raw.types.push(TypeDefinition::Record {
        identity: NominalIdentity {
            source_digest: [1; 32],
            declaration: "Empty".into(),
            arguments: vec![],
        },
        fields: vec![],
    });
    raw.types.push(TypeDefinition::OwnedText);
    raw.types.push(TypeDefinition::OwnedBytes);
    raw.types.push(TypeDefinition::TaggedUnion {
        identity: NominalIdentity {
            source_digest: [1; 32],
            declaration: "Choice".into(),
            arguments: vec![],
        },
        variants: vec![Variant {
            name: "Some".into(),
            fields: vec![Field {
                name: "owner".into(),
                ty: 5,
            }],
        }],
    });
    let c = TypeContext::validate(&raw, &TypeContextLimits::default()).unwrap();
    let s = c
        .ownership_shape(Type::Defined(8), Default::default())
        .unwrap();
    assert!(s.capabilities().copy);
    assert_eq!(s.leaf_count(), 0);
    let text = c
        .ownership_shape(Type::Defined(9), Default::default())
        .unwrap();
    let bytes = c
        .ownership_shape(Type::Defined(10), Default::default())
        .unwrap();
    for shape in [&text, &bytes] {
        assert!(!shape.is_copy());
        assert_eq!(shape.leaf_count(), 1);
        assert_eq!(shape.leaf_paths(), vec![Vec::<usize>::new()]);
    }
    assert_eq!(text.ground_type(), Type::Defined(9));
    assert_eq!(bytes.ground_type(), Type::Defined(10));
    assert_ne!(text, bytes);
    assert!(
        c.ownership_shape(Type::Defined(11), Default::default())
            .is_err()
    );
}

#[test]
fn low_shape_node_and_edge_bounds_reject_before_occurrence_expansion() {
    let c = TypeContext::validate(&raw(), &TypeContextLimits::default()).unwrap();
    assert!(
        c.ownership_shape(
            Type::Defined(6),
            OwnershipShapeLimits {
                max_nodes: 7,
                ..Default::default()
            }
        )
        .is_err()
    );
    assert!(
        c.ownership_shape(
            Type::Defined(6),
            OwnershipShapeLimits {
                max_edges: 1,
                ..Default::default()
            }
        )
        .is_err()
    );
    for ty in [
        Type::I64,
        Type::I32,
        Type::Bool,
        Type::F32,
        Type::F64,
        Type::BufferI64,
    ] {
        let before = c.hash_of(ty).unwrap();
        let shape = c.ownership_shape(ty, Default::default()).unwrap();
        assert_eq!(shape.canonical_hash(), before);
        assert_eq!(shape.leaf_count(), usize::from(ty == Type::BufferI64));
    }
}
