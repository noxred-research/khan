use khan::{
    ast::Type,
    check::LanguageProfile,
    ownership::{self, BasicBlock, BlockId, Op, OwnershipProgram, Place, Region, Terminator},
    type_context::{OwnershipShapeLimits, TypeDefinition},
};
const SOURCE: &str = "record Empty {} enum Inner {Buf Buffer<i64>,Number i64} enum Outer {Wrapped Inner,TextCase Text,Empty Empty} fn main() effects [] {}";
fn context() -> khan::CheckedProgram {
    khan::compile_with_profile(
        SOURCE,
        &Default::default(),
        LanguageProfile::TextVariantsExperiment0,
    )
    .unwrap()
}
fn ty(checked: &khan::CheckedProgram, name: &str) -> Type {
    let index = checked.program().types.types.iter().position(|row| matches!(row, TypeDefinition::TaggedUnion{identity,..} if identity.declaration == name)).unwrap();
    Type::Defined(index)
}
fn program(operations: Vec<Op>) -> OwnershipProgram {
    OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![BasicBlock {
            id: BlockId(0),
            operations,
            terminator: Terminator::Return,
        }],
    }
}
#[test]
fn sealed_nested_alternatives_preserve_tag_paths_zero_leaf_roots_and_context() {
    let checked = context();
    let outer = checked
        .type_context()
        .union_ownership_shape(ty(&checked, "Outer"), Default::default())
        .unwrap();
    assert_eq!(outer.case_count(), 3);
    assert_eq!(outer.alternative_count(), 4);
    assert!(
        outer.case(0).is_none(),
        "unknown inner tag cannot be guessed"
    );
    assert_eq!(
        outer
            .alternatives()
            .iter()
            .map(|s| s.leaf_count())
            .collect::<Vec<_>>(),
        [1, 0, 1, 0]
    );
    assert_eq!(outer.alternatives()[0].leaf_paths(), vec![vec![0, 0]]);
    assert_eq!(
        outer.alternatives()[1].field(0).unwrap().active_variant(),
        Some(1)
    );
    let second = context();
    let other = second
        .type_context()
        .union_ownership_shape(ty(&second, "Outer"), Default::default())
        .unwrap();
    assert_eq!(outer.canonical_hash(), other.canonical_hash());
    assert_ne!(outer.alternatives()[0], other.alternatives()[0]);
    assert!(
        checked
            .type_context()
            .union_ownership_shape(
                ty(&checked, "Outer"),
                OwnershipShapeLimits {
                    max_depth: 2,
                    ..Default::default()
                }
            )
            .is_err()
    );
    assert!(
        checked
            .type_context()
            .union_ownership_shape(
                ty(&checked, "Outer"),
                OwnershipShapeLimits {
                    max_nodes: checked.type_context().len(),
                    ..Default::default()
                }
            )
            .is_err()
    );
}
#[test]
fn nested_pack_selects_actual_child_case_and_rejects_wrong_tag_or_foreign_context() {
    let checked = context();
    let inner = checked
        .type_context()
        .union_ownership_shape(ty(&checked, "Inner"), Default::default())
        .unwrap();
    let outer = checked
        .type_context()
        .union_ownership_shape(ty(&checked, "Outer"), Default::default())
        .unwrap();
    let operations = vec![
        Op::AllocateTyped {
            place: Place(1),
            region: Region(0),
            shape: inner.case(1).unwrap().clone(),
        },
        Op::VariantPackAlternatives {
            place: Place(2),
            region: Region(0),
            shape: outer.clone(),
            variant: 0,
            fields: vec![(0, Place(1))],
        },
        Op::VariantConsume {
            parent: Place(2),
            output: Some(Place(3)),
            variant: 0,
        },
        Op::VariantConsume {
            parent: Place(3),
            output: None,
            variant: 1,
        },
    ];
    let proof = ownership::verify(&program(operations.clone()), &Default::default()).unwrap();
    assert_eq!(proof.exit_summaries()[0].retained_allocations, 0);
    let mut wrong = operations.clone();
    wrong[3] = Op::VariantConsume {
        parent: Place(3),
        output: Some(Place(4)),
        variant: 0,
    };
    assert_eq!(
        ownership::verify(&program(wrong), &Default::default())
            .unwrap_err()
            .code,
        "O107"
    );
    let second = context();
    let foreign = second
        .type_context()
        .union_ownership_shape(ty(&second, "Inner"), Default::default())
        .unwrap();
    let mut wrong = operations;
    wrong[0] = Op::AllocateTyped {
        place: Place(1),
        region: Region(0),
        shape: foreign.case(1).unwrap().clone(),
    };
    assert_eq!(
        ownership::verify(&program(wrong), &Default::default())
            .unwrap_err()
            .code,
        "O107"
    );
    let zero = program(vec![
        Op::AllocateTyped {
            place: Place(2),
            region: Region(0),
            shape: outer.alternatives()[1].clone(),
        },
        Op::Drop { place: Place(2) },
        Op::Drop { place: Place(2) },
    ]);
    assert_eq!(
        ownership::verify(&zero, &Default::default())
            .unwrap_err()
            .code,
        "O100"
    );
}

#[test]
fn inactive_nested_product_capacity_is_bounded_before_input_state_expansion() {
    let fields = (0..8)
        .map(|i| format!("f{i} Inner"))
        .collect::<Vec<_>>()
        .join(",");
    let source = format!(
        "enum Inner {{Buf Buffer<i64>,Number i64}} record Wide {{{fields}}} record Empty {{}} enum Outer {{Wrapped Wide,Empty Empty}} fn main() effects [] {{}}"
    );
    let checked = khan::compile_with_profile(
        &source,
        &Default::default(),
        LanguageProfile::TextVariantsExperiment0,
    )
    .unwrap();
    let outer = checked
        .type_context()
        .union_ownership_shape(ty(&checked, "Outer"), Default::default())
        .unwrap();
    assert_eq!(outer.alternative_count(), 257);
    assert_eq!(outer.max_leaf_count(), 8);
    let drop = program(vec![Op::Drop { place: Place(0) }]);
    let input = ownership::TypedUnionInput {
        place: Place(0),
        kind: ownership::InputKind::Owned,
        shape: outer,
    };
    assert_eq!(
        ownership::verify_with_variant_inputs(&drop, &[], &[input], &Default::default())
            .unwrap_err()
            .code,
        "O300"
    );
    let fields = (0..12)
        .map(|i| format!("f{i} Inner"))
        .collect::<Vec<_>>()
        .join(",");
    let over = source.replace(
        &source[source.find("record Wide {").unwrap() + 13..source.find("} record Empty").unwrap()],
        &fields,
    );
    let over = over.replace(
        "fn main() effects [] {}",
        "fn main() effects [] {record.new Empty enum.new Outer Empty drop}",
    );
    assert!(
        khan::compile_with_profile(
            &over,
            &Default::default(),
            LanguageProfile::TextVariantsExperiment0
        )
        .is_err(),
        "oversized inactive nested alternatives accepted"
    );
}
