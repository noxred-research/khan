#![cfg(not(target_arch = "wasm32"))]
use khan::ast::Type;
use khan::shared_payload::*;
use khan::shared_payload_adapter::{AdapterError, AdapterLimits, adapt, adapt_many};
use khan::type_context::{
    Field, NominalIdentity, RawTypeTable, TypeContext, TypeContextError, TypeContextLimits,
    TypeDefinition, Variant,
};

fn nominal(name: &str) -> NominalIdentity {
    NominalIdentity {
        source_digest: [7; 32],
        declaration: name.into(),
        arguments: vec![],
    }
}
fn field(name: &str, ty: usize) -> Field {
    Field {
        name: name.into(),
        ty,
    }
}
fn context(types: Vec<TypeDefinition>) -> TypeContext {
    TypeContext::validate(&RawTypeTable { types }, &TypeContextLimits::default()).unwrap()
}
fn schema(context: &TypeContext, index: usize) -> PayloadType {
    adapt(
        context,
        &context.type_id(index).unwrap(),
        AdapterLimits::default(),
    )
    .unwrap()
}
fn child(ty: &PayloadType, tag: Option<usize>, index: usize) -> PayloadType {
    ty.field_types(tag).unwrap().get(index).unwrap().to_owned()
}
fn recursive_context(local: bool) -> TypeContext {
    context(vec![
        TypeDefinition::Record {
            identity: nominal("Node"),
            fields: vec![field("value", 1), field("weakSelf", 2)],
        },
        TypeDefinition::Primitive(Type::I64),
        if local {
            TypeDefinition::LocalWeak { payload: 0 }
        } else {
            TypeDefinition::AtomicWeak { payload: 0 }
        },
    ])
}
fn atomic_node(ty: PayloadType, value: i64) -> TransferPayload {
    let weak_type = child(&ty, None, 1);
    let weak = AtomicWeak::empty(ty.clone()).unwrap();
    let edge =
        TransferPayload::edge(weak_type, TransferEdge::Weak(weak), Limits::default()).unwrap();
    TransferPayload::record(
        ty,
        vec![
            TransferPayload::scalar(ScalarValue::I64(value), Limits::default()).unwrap(),
            edge,
        ],
        Limits::default(),
    )
    .unwrap()
}

#[test]
fn recursive_atomic_node_publishes_extracts_and_releases_real_obligations() {
    let context = recursive_context(false);
    let ty = schema(&context, 0);
    let weak_type = child(&ty, None, 1);
    assert_eq!(weak_type.shared_payload_type(), Some(ty.as_ref()));
    assert!(ty.is_transferable());
    let owner = AtomicStrong::new(atomic_node(ty.clone(), 73), Limits::default()).unwrap();
    let weak = owner.downgrade();
    drop(context);
    drop(ty);
    let returned = std::thread::spawn(move || {
        assert_eq!(
            owner.payload().view().field(0).unwrap().scalar(),
            Some(ScalarValue::I64(73))
        );
        let TransferEdge::Weak(empty) = owner.payload().view().field(1).unwrap().edge().unwrap()
        else {
            panic!("wrong edge")
        };
        assert!(empty.upgrade().is_none());
        owner
    })
    .join()
    .unwrap();
    let value = returned.try_unwrap(Limits::default()).unwrap();
    assert!(weak.upgrade().is_none());
    let mut fields = value.into_fields(Limits::default()).unwrap();
    let Leaf::Edge(TransferEdge::Weak(empty)) =
        fields.pop().unwrap().into_leaf(Limits::default()).unwrap()
    else {
        panic!("wrong leaf")
    };
    assert!(empty.upgrade().is_none());
    let Leaf::Scalar(ScalarValue::I64(value)) =
        fields.pop().unwrap().into_leaf(Limits::default()).unwrap()
    else {
        panic!("wrong scalar")
    };
    assert_eq!(value, 73);
    drop(empty);
    drop(weak);
    drop(weak_type);
}

#[test]
fn recursive_weak_edge_tracks_an_actual_other_node_without_owning_it() {
    let context = recursive_context(false);
    let ty = schema(&context, 0);
    let first = AtomicStrong::new(atomic_node(ty.clone(), 11), Limits::default()).unwrap();
    let weak = first.downgrade();
    let edge = TransferPayload::edge(
        child(&ty, None, 1),
        TransferEdge::Weak(weak),
        Limits::default(),
    )
    .unwrap();
    let second = TransferPayload::record(
        ty,
        vec![
            TransferPayload::scalar(ScalarValue::I64(22), Limits::default()).unwrap(),
            edge,
        ],
        Limits::default(),
    )
    .unwrap();
    let TransferEdge::Weak(back) = second.view().field(1).unwrap().edge().unwrap() else {
        panic!("wrong edge")
    };
    assert_eq!(
        back.upgrade()
            .unwrap()
            .payload()
            .view()
            .field(0)
            .unwrap()
            .scalar(),
        Some(ScalarValue::I64(11))
    );
    drop(first);
    assert!(back.upgrade().is_none());
    assert_eq!(
        second.view().field(0).unwrap().scalar(),
        Some(ScalarValue::I64(22))
    );
}

#[test]
fn local_recursive_nodes_and_atomic_local_owners_keep_confined_storage() {
    let context = recursive_context(true);
    let types = adapt_many(
        &context,
        &[context.type_id(0).unwrap(), context.type_id(2).unwrap()],
        AdapterLimits::default(),
    )
    .unwrap();
    let ty = types[0].clone();
    assert!(!ty.is_transferable());
    assert_eq!(
        AtomicWeak::empty(ty.clone()).unwrap_err().error,
        Error::NotTransferable
    );
    for atomic in [false, true] {
        let weak = LocalWeak::empty(ty.clone()).unwrap();
        let edge = LocalPayload::edge(
            types[1].clone(),
            ConfinedEdge::LocalWeak(weak),
            Limits::default(),
        )
        .unwrap();
        let value = LocalPayload::record(
            ty.clone(),
            vec![
                LocalPayload::scalar(ScalarValue::I64(31), Limits::default()).unwrap(),
                edge,
            ],
            Limits::default(),
        )
        .unwrap();
        let value = if atomic {
            let owner = AtomicLocalStrong::new(value, Limits::default()).unwrap();
            let weak = owner.downgrade();
            let value = owner.try_unwrap(Limits::default()).unwrap();
            assert!(weak.upgrade().is_none());
            value
        } else {
            let owner = LocalStrong::new(value, Limits::default()).unwrap();
            let weak = owner.downgrade();
            let value = owner.try_unwrap(Limits::default()).unwrap();
            assert!(weak.upgrade().is_none());
            value
        };
        assert_eq!(
            value.view().field(0).unwrap().scalar(),
            Some(ScalarValue::I64(31))
        );
    }
    let input = vec![TransferPayload::scalar(ScalarValue::I64(99), Limits::default()).unwrap()];
    let rejected = TransferPayload::record(ty, input, Limits::default()).unwrap_err();
    assert_eq!(rejected.error, Error::NotTransferable);
    assert_eq!(
        rejected.input[0].view().scalar(),
        Some(ScalarValue::I64(99))
    );
}

#[test]
fn root_ids_authenticate_and_separate_adaptations_remain_exactly_distinct() {
    let first = recursive_context(false);
    let second = recursive_context(false);
    let foreign = second.type_id(0).unwrap();
    assert_eq!(
        adapt(&first, &foreign, AdapterLimits::default()).unwrap_err(),
        AdapterError::Context(TypeContextError::ForeignTypeId)
    );
    let ty = schema(&first, 0);
    let again = schema(&first, 0);
    let other = schema(&second, 0);
    assert_ne!(ty, again);
    assert_ne!(ty, other);
    for wrong in [again, other] {
        let weak = AtomicWeak::empty(wrong.clone()).unwrap();
        let rejected = TransferPayload::edge(
            child(&ty, None, 1),
            TransferEdge::Weak(weak),
            Limits::default(),
        )
        .unwrap_err();
        assert_eq!(rejected.error, Error::TypeMismatch);
        let TransferEdge::Weak(weak) = rejected.input else {
            panic!("wrong rejected input")
        };
        assert_eq!(weak.ty(), &wrong);
        assert!(weak.upgrade().is_none());
    }
    assert_eq!(ty, ty.clone());
}

#[test]
fn scalar_text_bytes_and_active_union_fields_use_existing_inline_values() {
    let context = context(vec![
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::Primitive(Type::I32),
        TypeDefinition::Primitive(Type::Bool),
        TypeDefinition::Primitive(Type::F32),
        TypeDefinition::Primitive(Type::F64),
        TypeDefinition::OwnedText,
        TypeDefinition::OwnedBytes,
        TypeDefinition::TaggedUnion {
            identity: nominal("Owned"),
            variants: vec![
                Variant {
                    name: "Empty".into(),
                    fields: vec![],
                },
                Variant {
                    name: "Data".into(),
                    fields: vec![field("text", 5), field("bytes", 6), field("value", 0)],
                },
            ],
        },
    ]);
    for (index, kind) in [
        ScalarKind::I64,
        ScalarKind::I32,
        ScalarKind::Bool,
        ScalarKind::F32,
        ScalarKind::F64,
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(schema(&context, index), PayloadType::scalar(kind));
    }
    assert_eq!(schema(&context, 5), PayloadType::text());
    assert_eq!(schema(&context, 6), PayloadType::bytes());
    let ty = schema(&context, 7);
    let empty = TransferPayload::variant(ty.clone(), 0, vec![], Limits::default()).unwrap();
    assert_eq!(empty.view().variant_tag(), Some(0));
    let data = TransferPayload::variant(
        ty,
        1,
        vec![
            TransferPayload::text("λ".into(), Limits::default()).unwrap(),
            TransferPayload::bytes(vec![0, 255], Limits::default()).unwrap(),
            TransferPayload::scalar(ScalarValue::I64(12), Limits::default()).unwrap(),
        ],
        Limits::default(),
    )
    .unwrap();
    assert_eq!(data.view().field(0).unwrap().text(), Some("λ"));
    assert_eq!(data.view().field(1).unwrap().bytes(), Some(&[0, 255][..]));
    assert_eq!(
        data.view().field(2).unwrap().scalar(),
        Some(ScalarValue::I64(12))
    );
}

fn outcome_context(local: bool, explicit_strong: bool) -> TypeContext {
    let mut types = vec![
        TypeDefinition::Primitive(Type::I64),
        if local {
            TypeDefinition::LocalUpgrade { payload: 0 }
        } else {
            TypeDefinition::AtomicUpgrade { payload: 0 }
        },
        if local {
            TypeDefinition::LocalUnwrap { payload: 0 }
        } else {
            TypeDefinition::AtomicUnwrap { payload: 0 }
        },
        TypeDefinition::Record {
            identity: nominal("Outcomes"),
            fields: vec![field("upgrade", 1), field("unwrap", 2)],
        },
    ];
    if explicit_strong {
        types.push(if local {
            TypeDefinition::LocalShared { payload: 0 }
        } else {
            TypeDefinition::AtomicShared { payload: 0 }
        });
        let TypeDefinition::Record { fields, .. } = &mut types[3] else {
            unreachable!()
        };
        fields.push(field("strong", 4));
    }
    context(types)
}

#[test]
fn atomic_intrinsic_outcomes_synthesize_exact_strong_arms_and_store_real_results() {
    for explicit in [false, true] {
        let context = outcome_context(false, explicit);
        let root = schema(&context, 3);
        let upgrade = child(&root, None, 0);
        let unwrap = child(&root, None, 1);
        let strong_type = child(&upgrade, Some(0), 0);
        assert_eq!(strong_type, child(&unwrap, Some(1), 0));
        assert_eq!(
            strong_type.shared_payload_type(),
            Some(PayloadType::scalar(ScalarKind::I64).as_ref())
        );
        if explicit {
            assert_eq!(strong_type, child(&root, None, 2));
        }
        let owner = AtomicStrong::new(
            TransferPayload::scalar(ScalarValue::I64(47), Limits::default()).unwrap(),
            Limits::default(),
        )
        .unwrap();
        let weak = owner.downgrade();
        let present = weak.upgrade().unwrap();
        let edge = TransferPayload::edge(
            strong_type.clone(),
            TransferEdge::Strong(present),
            Limits::default(),
        )
        .unwrap();
        let present =
            TransferPayload::variant(upgrade.clone(), 0, vec![edge], Limits::default()).unwrap();
        assert_eq!(present.view().variant_tag(), Some(0));
        drop(present);
        let duplicate = owner.retain();
        let rejected = owner.try_unwrap(Limits::default()).unwrap_err();
        assert_eq!(rejected.error, Error::NotUnique);
        let edge = TransferPayload::edge(
            strong_type,
            TransferEdge::Strong(rejected.input),
            Limits::default(),
        )
        .unwrap();
        let still_shared =
            TransferPayload::variant(unwrap.clone(), 1, vec![edge], Limits::default()).unwrap();
        assert_eq!(still_shared.view().variant_tag(), Some(1));
        drop(still_shared);
        let extracted = duplicate.try_unwrap(Limits::default()).unwrap();
        assert!(weak.upgrade().is_none());
        let extracted =
            TransferPayload::variant(unwrap, 0, vec![extracted], Limits::default()).unwrap();
        assert_eq!(
            extracted.view().field(0).unwrap().scalar(),
            Some(ScalarValue::I64(47))
        );
        let absent = TransferPayload::variant(upgrade, 1, vec![], Limits::default()).unwrap();
        assert_eq!(absent.view().field_count(), Some(0));
    }
}

#[test]
fn local_intrinsic_outcomes_use_real_local_strong_edges_without_input_strong_descriptors() {
    let context = outcome_context(true, false);
    let root = schema(&context, 3);
    let upgrade = child(&root, None, 0);
    let unwrap = child(&root, None, 1);
    let strong_type = child(&upgrade, Some(0), 0);
    assert_eq!(strong_type, child(&unwrap, Some(1), 0));
    assert!(!root.is_transferable());
    let owner = LocalStrong::new(
        LocalPayload::scalar(ScalarValue::I64(61), Limits::default()).unwrap(),
        Limits::default(),
    )
    .unwrap();
    let weak = owner.downgrade();
    let edge = LocalPayload::edge(
        strong_type.clone(),
        ConfinedEdge::LocalStrong(weak.upgrade().unwrap()),
        Limits::default(),
    )
    .unwrap();
    let present = LocalPayload::variant(upgrade.clone(), 0, vec![edge], Limits::default()).unwrap();
    assert_eq!(present.view().variant_tag(), Some(0));
    let rejected = owner.try_unwrap(Limits::default()).unwrap_err();
    let edge = LocalPayload::edge(
        strong_type,
        ConfinedEdge::LocalStrong(rejected.input),
        Limits::default(),
    )
    .unwrap();
    let still_shared =
        LocalPayload::variant(unwrap.clone(), 1, vec![edge], Limits::default()).unwrap();
    assert_eq!(still_shared.view().variant_tag(), Some(1));
    drop(still_shared);
    let mut fields = present.into_fields(Limits::default()).unwrap();
    let Leaf::Edge(ConfinedEdge::LocalStrong(owner)) =
        fields.pop().unwrap().into_leaf(Limits::default()).unwrap()
    else {
        panic!("wrong edge")
    };
    let value = owner.try_unwrap(Limits::default()).unwrap();
    assert!(weak.upgrade().is_none());
    let extracted = LocalPayload::variant(unwrap, 0, vec![value], Limits::default()).unwrap();
    assert_eq!(
        extracted.view().field(0).unwrap().scalar(),
        Some(ScalarValue::I64(61))
    );
    let absent = LocalPayload::variant(upgrade, 1, vec![], Limits::default()).unwrap();
    assert_eq!(absent.view().field_count(), Some(0));
}

#[test]
fn buffer_roots_nested_records_and_active_variants_move_exact_owned_storage() {
    let context = context(vec![
        TypeDefinition::Primitive(Type::BufferI64),
        TypeDefinition::OwnedBytes,
        TypeDefinition::Record {
            identity: nominal("BufferRecord"),
            fields: vec![field("values", 0)],
        },
        TypeDefinition::TaggedUnion {
            identity: nominal("BufferUnion"),
            variants: vec![
                Variant {
                    name: "Empty".into(),
                    fields: vec![],
                },
                Variant {
                    name: "Values".into(),
                    fields: vec![field("record", 2)],
                },
            ],
        },
        TypeDefinition::Record {
            identity: NominalIdentity {
                arguments: vec![0],
                ..nominal("PhantomBuffer")
            },
            fields: vec![],
        },
    ]);
    let types = adapt_many(
        &context,
        &(0..5)
            .map(|index| context.type_id(index).unwrap())
            .collect::<Vec<_>>(),
        AdapterLimits::default(),
    )
    .unwrap();
    assert_eq!(schema(&TypeContext::legacy(), 5), PayloadType::buffer_i64());
    assert_eq!(schema(&context, 0), PayloadType::buffer_i64());
    assert_eq!(types[0], PayloadType::buffer_i64());
    assert_ne!(types[0], types[1]);
    assert_eq!(child(&types[2], None, 0), types[0]);
    assert_eq!(child(&types[3], Some(1), 0), types[2]);
    let phantom = TransferPayload::record(types[4].clone(), vec![], Limits::default()).unwrap();
    assert_eq!(phantom.view().field_count(), Some(0));
    let empty = TransferPayload::variant(types[3].clone(), 0, vec![], Limits::default()).unwrap();
    assert_eq!(empty.view().field_count(), Some(0));
    let mut values = Vec::with_capacity(19);
    values.extend_from_slice(&[i64::MIN, 29, i64::MAX]);
    let pointer = values.as_ptr();
    let capacity = values.capacity();
    let buffer = TransferPayload::buffer_i64(values, Limits::default()).unwrap();
    let record =
        TransferPayload::record(types[2].clone(), vec![buffer], Limits::default()).unwrap();
    let value =
        TransferPayload::variant(types[3].clone(), 1, vec![record], Limits::default()).unwrap();
    drop(context);
    assert_eq!(value.view().variant_tag(), Some(1));
    assert_eq!(
        value
            .view()
            .field(0)
            .unwrap()
            .field(0)
            .unwrap()
            .buffer_i64(),
        Some(&[i64::MIN, 29, i64::MAX][..])
    );
    let mut fields = value.into_fields(Limits::default()).unwrap();
    let mut fields = fields
        .pop()
        .unwrap()
        .into_fields(Limits::default())
        .unwrap();
    let Leaf::Buffer(values) = fields.pop().unwrap().into_leaf(Limits::default()).unwrap() else {
        panic!("wrong adapted buffer leaf")
    };
    assert_eq!(values.as_ptr(), pointer);
    assert_eq!(values.capacity(), capacity);
}

#[test]
fn buffer_handle_and_outcome_schemas_preserve_both_families_real_owners() {
    for local in [false, true] {
        let context = context(vec![
            TypeDefinition::Primitive(Type::BufferI64),
            if local {
                TypeDefinition::LocalShared { payload: 0 }
            } else {
                TypeDefinition::AtomicShared { payload: 0 }
            },
            if local {
                TypeDefinition::LocalWeak { payload: 0 }
            } else {
                TypeDefinition::AtomicWeak { payload: 0 }
            },
            if local {
                TypeDefinition::LocalUpgrade { payload: 0 }
            } else {
                TypeDefinition::AtomicUpgrade { payload: 0 }
            },
            if local {
                TypeDefinition::LocalUnwrap { payload: 0 }
            } else {
                TypeDefinition::AtomicUnwrap { payload: 0 }
            },
        ]);
        let types = adapt_many(
            &context,
            &(0..5)
                .map(|index| context.type_id(index).unwrap())
                .collect::<Vec<_>>(),
            AdapterLimits::default(),
        )
        .unwrap();
        assert_eq!(types[0], PayloadType::buffer_i64());
        assert_eq!(types[1].shared_payload_type(), Some(types[0].as_ref()));
        assert_eq!(types[2].shared_payload_type(), Some(types[0].as_ref()));
        assert_eq!(child(&types[3], Some(0), 0), types[1]);
        assert_eq!(child(&types[4], Some(0), 0), types[0]);
        assert_eq!(child(&types[4], Some(1), 0), types[1]);
        assert_eq!(types[1].is_transferable(), !local);
        let values = vec![43, -53];
        let pointer = values.as_ptr();
        let value = if local {
            let owner = LocalStrong::new(
                LocalPayload::buffer_i64(values, Limits::default()).unwrap(),
                Limits::default(),
            )
            .unwrap();
            let observer = owner.downgrade();
            let weak = LocalPayload::edge(
                types[2].clone(),
                ConfinedEdge::LocalWeak(observer.retain()),
                Limits::default(),
            )
            .unwrap();
            let edge = LocalPayload::edge(
                types[1].clone(),
                ConfinedEdge::LocalStrong(owner),
                Limits::default(),
            )
            .unwrap();
            let present =
                LocalPayload::variant(types[3].clone(), 0, vec![edge], Limits::default()).unwrap();
            assert!(observer.upgrade().is_some());
            let mut fields = present.into_fields(Limits::default()).unwrap();
            let Leaf::Edge(ConfinedEdge::LocalStrong(owner)) =
                fields.pop().unwrap().into_leaf(Limits::default()).unwrap()
            else {
                panic!("wrong local buffer edge")
            };
            let value = owner.try_unwrap(Limits::default()).unwrap();
            assert!(observer.upgrade().is_none());
            assert_eq!(weak.ty(), &types[2]);
            LocalPayload::variant(types[4].clone(), 0, vec![value], Limits::default()).unwrap()
        } else {
            let owner = AtomicStrong::new(
                TransferPayload::buffer_i64(values, Limits::default()).unwrap(),
                Limits::default(),
            )
            .unwrap();
            let observer = owner.downgrade();
            let weak = LocalPayload::edge(
                types[2].clone(),
                ConfinedEdge::TransferWeak(observer.retain()),
                Limits::default(),
            )
            .unwrap();
            let edge = TransferPayload::edge(
                types[1].clone(),
                TransferEdge::Strong(owner),
                Limits::default(),
            )
            .unwrap();
            let present =
                TransferPayload::variant(types[3].clone(), 0, vec![edge], Limits::default())
                    .unwrap();
            let mut fields = present.into_fields(Limits::default()).unwrap();
            let Leaf::Edge(TransferEdge::Strong(owner)) =
                fields.pop().unwrap().into_leaf(Limits::default()).unwrap()
            else {
                panic!("wrong atomic buffer edge")
            };
            let value = owner.try_unwrap(Limits::default()).unwrap();
            assert!(observer.upgrade().is_none());
            assert_eq!(weak.ty(), &types[2]);
            let Leaf::Buffer(values) = value.into_leaf(Limits::default()).unwrap() else {
                panic!("wrong extracted buffer")
            };
            let value = LocalPayload::buffer_i64(values, Limits::default()).unwrap();
            LocalPayload::variant(types[4].clone(), 0, vec![value], Limits::default()).unwrap()
        };
        assert_eq!(
            value.view().field(0).unwrap().buffer_i64(),
            Some(&[43, -53][..])
        );
        let mut fields = value.into_fields(Limits::default()).unwrap();
        let Leaf::Buffer(values) = fields.pop().unwrap().into_leaf(Limits::default()).unwrap()
        else {
            panic!("wrong outcome buffer")
        };
        assert_eq!(values.as_ptr(), pointer);
    }
}

#[test]
fn adapter_admission_exhaustion_never_changes_context_or_successful_identities() {
    let context = recursive_context(false);
    let root = context.type_id(0).unwrap();
    for limits in [
        AdapterLimits {
            max_nodes: 1,
            ..AdapterLimits::default()
        },
        AdapterLimits {
            max_edges: 1,
            ..AdapterLimits::default()
        },
        AdapterLimits {
            max_bytes: 1,
            ..AdapterLimits::default()
        },
        AdapterLimits {
            max_work: 1,
            ..AdapterLimits::default()
        },
    ] {
        assert!(matches!(
            adapt(&context, &root, limits),
            Err(AdapterError::Admission(_))
        ));
        let ty = schema(&context, 0);
        let value = atomic_node(ty, 83);
        assert_eq!(
            value.view().field(0).unwrap().scalar(),
            Some(ScalarValue::I64(83))
        );
    }
}

#[test]
fn recursive_upgrade_arm_uses_same_nominal_node_without_a_strong_input_descriptor() {
    let context = context(vec![
        TypeDefinition::Record {
            identity: nominal("OutcomeNode"),
            fields: vec![field("value", 1), field("next", 2)],
        },
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::AtomicUpgrade { payload: 0 },
    ]);
    let ty = schema(&context, 0);
    let outcome = child(&ty, None, 1);
    let strong_type = child(&outcome, Some(0), 0);
    assert_eq!(strong_type.shared_payload_type(), Some(ty.as_ref()));
    let absent = TransferPayload::variant(outcome.clone(), 1, vec![], Limits::default()).unwrap();
    let first = TransferPayload::record(
        ty.clone(),
        vec![
            TransferPayload::scalar(ScalarValue::I64(101), Limits::default()).unwrap(),
            absent,
        ],
        Limits::default(),
    )
    .unwrap();
    let owner = AtomicStrong::new(first, Limits::default()).unwrap();
    let weak = owner.downgrade();
    let present = TransferPayload::edge(
        strong_type,
        TransferEdge::Strong(weak.upgrade().unwrap()),
        Limits::default(),
    )
    .unwrap();
    let present = TransferPayload::variant(outcome, 0, vec![present], Limits::default()).unwrap();
    let second = TransferPayload::record(
        ty,
        vec![
            TransferPayload::scalar(ScalarValue::I64(102), Limits::default()).unwrap(),
            present,
        ],
        Limits::default(),
    )
    .unwrap();
    drop(owner);
    assert_eq!(
        weak.upgrade()
            .unwrap()
            .payload()
            .view()
            .field(0)
            .unwrap()
            .scalar(),
        Some(ScalarValue::I64(101))
    );
    drop(second);
    assert!(weak.upgrade().is_none());
}

#[test]
fn all_four_direct_handle_descriptors_store_actual_matching_handles() {
    let context = context(vec![
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::LocalShared { payload: 0 },
        TypeDefinition::LocalWeak { payload: 0 },
        TypeDefinition::AtomicShared { payload: 0 },
        TypeDefinition::AtomicWeak { payload: 0 },
    ]);
    let local = LocalStrong::new(
        LocalPayload::scalar(ScalarValue::I64(5), Limits::default()).unwrap(),
        Limits::default(),
    )
    .unwrap();
    let weak = local.downgrade();
    let strong = LocalPayload::edge(
        schema(&context, 1),
        ConfinedEdge::LocalStrong(local),
        Limits::default(),
    )
    .unwrap();
    let weak_edge = LocalPayload::edge(
        schema(&context, 2),
        ConfinedEdge::LocalWeak(weak),
        Limits::default(),
    )
    .unwrap();
    let ConfinedEdge::LocalWeak(weak) = weak_edge.view().edge().unwrap() else {
        panic!("wrong edge")
    };
    assert_eq!(
        weak.upgrade().unwrap().payload().view().scalar(),
        Some(ScalarValue::I64(5))
    );
    drop(strong);
    assert!(weak.upgrade().is_none());
    let atomic = AtomicStrong::new(
        TransferPayload::scalar(ScalarValue::I64(6), Limits::default()).unwrap(),
        Limits::default(),
    )
    .unwrap();
    let weak = atomic.downgrade();
    let strong = TransferPayload::edge(
        schema(&context, 3),
        TransferEdge::Strong(atomic),
        Limits::default(),
    )
    .unwrap();
    let weak_edge = TransferPayload::edge(
        schema(&context, 4),
        TransferEdge::Weak(weak),
        Limits::default(),
    )
    .unwrap();
    let TransferEdge::Weak(weak) = weak_edge.view().edge().unwrap() else {
        panic!("wrong edge")
    };
    assert_eq!(
        weak.upgrade().unwrap().payload().view().scalar(),
        Some(ScalarValue::I64(6))
    );
    drop(strong);
    assert!(weak.upgrade().is_none());
}

#[test]
fn batch_recursive_and_outcome_roots_compose_exact_synthesized_strong_arms() {
    let context = context(vec![
        TypeDefinition::Record {
            identity: nominal("BatchNode"),
            fields: vec![field("value", 1), field("next", 2)],
        },
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::AtomicUpgrade { payload: 0 },
        TypeDefinition::AtomicUnwrap { payload: 0 },
        TypeDefinition::AtomicShared { payload: 0 },
        TypeDefinition::Record {
            identity: nominal("Disjoint"),
            fields: vec![field("value", 1)],
        },
    ]);
    let roots = [3, 0, 4, 2, 0, 5].map(|index| context.type_id(index).unwrap());
    let types = adapt_many(&context, &roots, AdapterLimits::default()).unwrap();
    let absent = TransferPayload::variant(types[3].clone(), 1, vec![], Limits::default()).unwrap();
    let node = TransferPayload::record(
        types[4].clone(),
        vec![
            TransferPayload::scalar(ScalarValue::I64(109), Limits::default()).unwrap(),
            absent,
        ],
        Limits::default(),
    )
    .unwrap();
    let owner = AtomicStrong::new(node, Limits::default()).unwrap();
    let weak = owner.downgrade();
    let edge = TransferPayload::edge(
        types[2].clone(),
        TransferEdge::Strong(weak.upgrade().unwrap()),
        Limits::default(),
    )
    .unwrap();
    let present =
        TransferPayload::variant(child(&types[1], None, 1), 0, vec![edge], Limits::default())
            .unwrap();
    let node = TransferPayload::record(
        types[1].clone(),
        vec![
            TransferPayload::scalar(ScalarValue::I64(110), Limits::default()).unwrap(),
            present,
        ],
        Limits::default(),
    )
    .unwrap();
    let rejected = owner.try_unwrap(Limits::default()).unwrap_err();
    assert_eq!(rejected.error, Error::NotUnique);
    let edge = TransferPayload::edge(
        child(&types[0], Some(1), 0),
        TransferEdge::Strong(rejected.input),
        Limits::default(),
    )
    .unwrap();
    let still_shared =
        TransferPayload::variant(types[0].clone(), 1, vec![edge], Limits::default()).unwrap();
    drop(node);
    let mut fields = still_shared.into_fields(Limits::default()).unwrap();
    let Leaf::Edge(TransferEdge::Strong(owner)) =
        fields.pop().unwrap().into_leaf(Limits::default()).unwrap()
    else {
        panic!("not strong")
    };
    let node = owner.try_unwrap(Limits::default()).unwrap();
    assert!(weak.upgrade().is_none());
    let extracted =
        TransferPayload::variant(types[0].clone(), 0, vec![node], Limits::default()).unwrap();
    assert_eq!(
        extracted
            .view()
            .field(0)
            .unwrap()
            .field(0)
            .unwrap()
            .scalar(),
        Some(ScalarValue::I64(109))
    );
    let disjoint = TransferPayload::record(
        types[5].clone(),
        vec![TransferPayload::scalar(ScalarValue::I64(111), Limits::default()).unwrap()],
        Limits::default(),
    )
    .unwrap();
    assert_eq!(
        disjoint.view().field(0).unwrap().scalar(),
        Some(ScalarValue::I64(111))
    );
}

#[test]
fn batch_admission_rejects_union_buffers_foreign_roots_and_exhausted_caps_atomically() {
    let context = recursive_context(false);
    let roots = [
        context.type_id(2).unwrap(),
        context.type_id(0).unwrap(),
        context.type_id(0).unwrap(),
    ];
    for limits in [
        AdapterLimits {
            max_nodes: 1,
            ..Default::default()
        },
        AdapterLimits {
            max_edges: 1,
            ..Default::default()
        },
        AdapterLimits {
            max_bytes: 1,
            ..Default::default()
        },
        AdapterLimits {
            max_work: 1,
            ..Default::default()
        },
    ] {
        assert!(matches!(
            adapt_many(&context, &roots, limits),
            Err(AdapterError::Admission(_))
        ));
    }
    let foreign = recursive_context(false);
    assert_eq!(
        adapt_many(
            &context,
            &[roots[0].clone(), foreign.type_id(0).unwrap()],
            AdapterLimits::default(),
        )
        .unwrap_err(),
        AdapterError::Context(TypeContextError::ForeignTypeId)
    );
    let too_many = vec![roots[1].clone(); 4097];
    assert_eq!(
        adapt_many(&context, &too_many, AdapterLimits::default()).unwrap_err(),
        AdapterError::Admission(SchemaError::Nodes)
    );
    let types = adapt_many(&context, &roots, AdapterLimits::default()).unwrap();
    let edge = TransferPayload::edge(
        types[0].clone(),
        TransferEdge::Weak(AtomicWeak::empty(types[2].clone()).unwrap()),
        Limits::default(),
    )
    .unwrap();
    let node = TransferPayload::record(
        types[1].clone(),
        vec![
            TransferPayload::scalar(ScalarValue::I64(113), Limits::default()).unwrap(),
            edge,
        ],
        Limits::default(),
    )
    .unwrap();
    assert_eq!(
        node.view().field(0).unwrap().scalar(),
        Some(ScalarValue::I64(113))
    );
    assert!(
        adapt_many(&context, &[], AdapterLimits::default())
            .unwrap()
            .is_empty()
    );
}
