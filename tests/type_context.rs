use khan::ast::Type;
use khan::type_context::{
    Capabilities, Field, NominalIdentity, OwnershipShapeLimits, RawTypeTable, SharedHandleFamily,
    TypeContext, TypeContextError, TypeContextLimits, TypeDefinition, Variant,
    primitive_capabilities, primitive_tag,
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
fn reject(types: Vec<TypeDefinition>) -> TypeContextError {
    TypeContext::validate(&RawTypeTable { types }, &TypeContextLimits::default()).unwrap_err()
}

#[test]
fn six_primitives_have_explicit_capabilities_and_stable_tags() {
    let legacy = TypeContext::legacy();
    assert_eq!(legacy.len(), 6);
    for (index, ty) in [
        Type::I64,
        Type::I32,
        Type::Bool,
        Type::F32,
        Type::F64,
        Type::BufferI64,
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(primitive_tag(ty), Some(index as u8));
        let caps = primitive_capabilities(ty);
        assert_eq!(caps.copy, ty != Type::BufferI64);
        assert!(caps.transfer && caps.share);
        assert_eq!(caps.numeric, ty.is_numeric());
        assert_eq!(caps.integer, ty.is_integer());
        assert_eq!(
            legacy.capabilities(&legacy.primitive(ty).unwrap()).unwrap(),
            caps
        );
    }
}

#[test]
fn ids_bind_exact_context_but_clones_preserve_identity() {
    let a = TypeContext::legacy();
    let b = TypeContext::legacy();
    let cloned = a.clone();
    let id = a.primitive(Type::I64).unwrap();
    assert_eq!(a, b);
    assert_eq!(a, cloned);
    assert_eq!(a.capabilities(&id), cloned.capabilities(&id));
    assert!(b.capabilities(&id).is_err());
    assert!(b.canonical_hash(&id).is_err());
    assert!(b.type_definition(&id).is_err());
    assert_eq!(
        a.canonical_hash(&id).unwrap(),
        b.canonical_hash(&b.primitive(Type::I64).unwrap()).unwrap()
    );
    assert!(a.type_id(6).is_none());
    assert!(context(vec![]).is_empty());
    assert!(context(vec![]).primitive(Type::I64).is_none());
}

#[test]
fn ownership_propagates_through_records_and_all_union_variants() {
    let c = context(vec![
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::OwnedText,
        TypeDefinition::OwnedBytes,
        TypeDefinition::Record {
            identity: nominal("Scalar"),
            fields: vec![field("value", 0)],
        },
        TypeDefinition::Record {
            identity: nominal("Owner"),
            fields: vec![field("nested", 3), field("text", 1)],
        },
        TypeDefinition::TaggedUnion {
            identity: nominal("Choice"),
            variants: vec![
                Variant {
                    name: "None".into(),
                    fields: vec![],
                },
                Variant {
                    name: "Owned".into(),
                    fields: vec![field("payload", 4)],
                },
            ],
        },
    ]);
    assert!(c.capabilities(&c.type_id(3).unwrap()).unwrap().copy);
    for index in [1, 2, 4, 5] {
        assert_eq!(
            c.capabilities(&c.type_id(index).unwrap()).unwrap(),
            Capabilities {
                copy: false,
                transfer: true,
                share: true,
                numeric: false,
                integer: false
            }
        );
    }
    assert!(!c.capabilities(&c.type_id(3).unwrap()).unwrap().numeric);
}

#[test]
fn empty_record_is_copy_but_empty_union_is_rejected() {
    let c = context(vec![TypeDefinition::Record {
        identity: nominal("Empty"),
        fields: vec![],
    }]);
    assert!(c.capabilities(&c.type_id(0).unwrap()).unwrap().copy);
    assert!(matches!(
        reject(vec![TypeDefinition::TaggedUnion {
            identity: nominal("Never"),
            variants: vec![]
        }]),
        TypeContextError::EmptyUnion { .. }
    ));
}

#[test]
fn duplicate_metadata_and_invalid_names_are_rejected() {
    assert!(matches!(
        reject(vec![
            TypeDefinition::Primitive(Type::I64),
            TypeDefinition::Primitive(Type::I64)
        ]),
        TypeContextError::DuplicatePrimitive { .. }
    ));
    assert!(matches!(
        reject(vec![TypeDefinition::OwnedText, TypeDefinition::OwnedText]),
        TypeContextError::DuplicateOwner { .. }
    ));
    assert!(matches!(
        reject(vec![
            TypeDefinition::Record {
                identity: nominal("A"),
                fields: vec![]
            },
            TypeDefinition::Record {
                identity: nominal("A"),
                fields: vec![]
            }
        ]),
        TypeContextError::DuplicateNominal { .. }
    ));
    assert!(matches!(
        reject(vec![
            TypeDefinition::Primitive(Type::Bool),
            TypeDefinition::Record {
                identity: nominal("A"),
                fields: vec![field("x", 0), field("x", 0)]
            }
        ]),
        TypeContextError::DuplicateField { .. }
    ));
    assert!(matches!(
        reject(vec![TypeDefinition::TaggedUnion {
            identity: nominal("A"),
            variants: vec![
                Variant {
                    name: "V".into(),
                    fields: vec![]
                },
                Variant {
                    name: "V".into(),
                    fields: vec![]
                }
            ]
        }]),
        TypeContextError::DuplicateVariant { .. }
    ));
    assert!(matches!(
        reject(vec![TypeDefinition::Record {
            identity: nominal(""),
            fields: vec![]
        }]),
        TypeContextError::InvalidName { .. }
    ));
    assert!(matches!(
        reject(vec![
            TypeDefinition::Primitive(Type::Bool),
            TypeDefinition::Record {
                identity: nominal("A"),
                fields: vec![field("bad\nname", 0)]
            }
        ]),
        TypeContextError::InvalidName { .. }
    ));
}

#[test]
fn nominal_key_includes_source_declaration_and_ordered_ground_arguments() {
    let mut other_source = nominal("A");
    other_source.source_digest = [8; 32];
    let mut a = nominal("Generic");
    a.arguments = vec![0, 1];
    let mut b = a.clone();
    b.arguments.reverse();
    let c = context(vec![
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::Primitive(Type::Bool),
        TypeDefinition::Record {
            identity: nominal("A"),
            fields: vec![],
        },
        TypeDefinition::Record {
            identity: other_source,
            fields: vec![],
        },
        TypeDefinition::Record {
            identity: a,
            fields: vec![],
        },
        TypeDefinition::Record {
            identity: b,
            fields: vec![],
        },
    ]);
    assert_ne!(
        c.canonical_hash(&c.type_id(2).unwrap()),
        c.canonical_hash(&c.type_id(3).unwrap())
    );
    assert_ne!(
        c.canonical_hash(&c.type_id(4).unwrap()),
        c.canonical_hash(&c.type_id(5).unwrap())
    );
}

#[test]
fn invalid_edges_and_direct_indirect_or_argument_cycles_fail_closed() {
    assert!(matches!(
        reject(vec![TypeDefinition::Record {
            identity: nominal("A"),
            fields: vec![field("bad", 99)]
        }]),
        TypeContextError::InvalidReference { .. }
    ));
    assert!(matches!(
        reject(vec![TypeDefinition::Record {
            identity: nominal("A"),
            fields: vec![field("self", 0)]
        }]),
        TypeContextError::Cycle { .. }
    ));
    assert!(matches!(
        reject(vec![
            TypeDefinition::Record {
                identity: nominal("A"),
                fields: vec![field("b", 1)]
            },
            TypeDefinition::TaggedUnion {
                identity: nominal("B"),
                variants: vec![Variant {
                    name: "A".into(),
                    fields: vec![field("a", 0)]
                }]
            },
        ]),
        TypeContextError::Cycle { .. }
    ));
    let mut recursive = nominal("Generic");
    recursive.arguments = vec![0];
    assert!(matches!(
        reject(vec![TypeDefinition::Record {
            identity: recursive,
            fields: vec![]
        }]),
        TypeContextError::Cycle { .. }
    ));
}

#[test]
fn canonical_hash_ignores_table_order_but_keeps_definition_order() {
    let a = context(vec![
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::OwnedBytes,
        TypeDefinition::Record {
            identity: nominal("A"),
            fields: vec![field("scalar", 0), field("owner", 1)],
        },
    ]);
    let b = context(vec![
        TypeDefinition::Record {
            identity: nominal("A"),
            fields: vec![field("scalar", 2), field("owner", 1)],
        },
        TypeDefinition::OwnedBytes,
        TypeDefinition::Primitive(Type::I64),
    ]);
    assert_eq!(
        a.canonical_hash(&a.type_id(2).unwrap()),
        b.canonical_hash(&b.type_id(0).unwrap())
    );
    assert_eq!(a, b);
    let reversed = context(vec![
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::OwnedBytes,
        TypeDefinition::Record {
            identity: nominal("A"),
            fields: vec![field("owner", 1), field("scalar", 0)],
        },
    ]);
    assert_ne!(
        a.canonical_hash(&a.type_id(2).unwrap()),
        reversed.canonical_hash(&reversed.type_id(2).unwrap())
    );
}

#[test]
fn nominal_duplicates_cannot_hide_behind_incompatible_ground_shapes() {
    let mut a = nominal("A");
    a.arguments = vec![0];
    let mut b = a.clone();
    b.arguments = vec![1];
    assert!(matches!(
        reject(vec![
            TypeDefinition::Record {
                identity: nominal("Ground"),
                fields: vec![]
            },
            TypeDefinition::Record {
                identity: nominal("Ground"),
                fields: vec![field("different", 2)]
            },
            TypeDefinition::Primitive(Type::Bool),
            TypeDefinition::Record {
                identity: a,
                fields: vec![]
            },
            TypeDefinition::Record {
                identity: b,
                fields: vec![]
            },
        ]),
        TypeContextError::DuplicateNominal { .. }
    ));
}

#[test]
fn repeated_generic_nominal_identity_rejects_conflicting_payloads() {
    let mut identity = nominal("Generic");
    identity.arguments = vec![0];
    assert!(matches!(
        reject(vec![
            TypeDefinition::Primitive(Type::I64),
            TypeDefinition::Record {
                identity: identity.clone(),
                fields: vec![]
            },
            TypeDefinition::TaggedUnion {
                identity,
                variants: vec![Variant {
                    name: "V".into(),
                    fields: vec![field("value", 0)]
                }]
            },
        ]),
        TypeContextError::DuplicateNominal { .. }
    ));
}

#[test]
fn nominal_duplicate_owner_keeps_dependency_order_not_sorted_key_order() {
    assert_eq!(
        reject(vec![
            TypeDefinition::Record {
                identity: nominal("A"),
                fields: vec![field("dependency", 2)],
            },
            TypeDefinition::Record {
                identity: nominal("Z"),
                fields: vec![],
            },
            TypeDefinition::Record {
                identity: nominal("Z"),
                fields: vec![],
            },
            TypeDefinition::Record {
                identity: nominal("A"),
                fields: vec![],
            },
        ]),
        TypeContextError::DuplicateNominal { owner: 1 }
    );
}

#[test]
fn nominal_argument_order_remains_part_of_validation_identity() {
    let mut first = nominal("Generic");
    first.arguments = vec![0, 1];
    let mut second = first.clone();
    second.arguments.reverse();
    let c = context(vec![
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::Primitive(Type::Bool),
        TypeDefinition::Record {
            identity: first,
            fields: vec![],
        },
        TypeDefinition::Record {
            identity: second,
            fields: vec![],
        },
    ]);
    assert_ne!(
        c.canonical_hash(&c.type_id(2).unwrap()).unwrap(),
        c.canonical_hash(&c.type_id(3).unwrap()).unwrap()
    );
}

#[test]
fn primitive_hash_format_has_an_independent_fixed_golden() {
    // SHA-256 of the documented version/domain followed by descriptor tag 0
    // and stable primitive tag 0, independently calculated outside this API.
    let expected = [
        0xb9, 0x27, 0x77, 0x5d, 0xe7, 0x53, 0x7c, 0xdd, 0xc7, 0x6c, 0x70, 0x3b, 0xef, 0x43, 0x0e,
        0x63, 0xb9, 0x85, 0xc3, 0x9c, 0x2c, 0x14, 0xe8, 0x3a, 0x77, 0x50, 0x9e, 0x02, 0xc2, 0x87,
        0x26, 0x79,
    ];
    let context = TypeContext::legacy();
    assert_eq!(
        context
            .canonical_hash(&context.primitive(Type::I64).unwrap())
            .unwrap(),
        expected
    );
}

#[test]
fn empty_tables_still_charge_fixed_metadata_and_all_hard_caps_reject() {
    let raw = RawTypeTable::default();
    assert!(matches!(
        TypeContext::validate(
            &raw,
            &TypeContextLimits {
                max_metadata_bytes: 1,
                ..Default::default()
            }
        ),
        Err(TypeContextError::BudgetExceeded {
            resource: "metadata"
        })
    ));
    for limits in [
        TypeContextLimits {
            max_edges: 1_048_577,
            ..Default::default()
        },
        TypeContextLimits {
            max_metadata_bytes: 16_777_217,
            ..Default::default()
        },
        TypeContextLimits {
            max_work: 16_000_001,
            ..Default::default()
        },
    ] {
        assert_eq!(
            TypeContext::validate(&raw, &limits).unwrap_err(),
            TypeContextError::InvalidLimits
        );
    }
}

#[test]
fn validation_limits_are_checked_without_silent_clamping() {
    let raw = RawTypeTable {
        types: vec![TypeDefinition::Primitive(Type::I64)],
    };
    for limits in [
        TypeContextLimits {
            max_types: 0,
            ..Default::default()
        },
        TypeContextLimits {
            max_work: 0,
            ..Default::default()
        },
        TypeContextLimits {
            max_types: 65_537,
            ..Default::default()
        },
    ] {
        assert!(matches!(
            TypeContext::validate(&raw, &limits),
            Err(TypeContextError::InvalidLimits)
        ));
    }
    let raw = RawTypeTable {
        types: vec![
            TypeDefinition::Record {
                identity: nominal("A"),
                fields: vec![field("long_field", 1)],
            },
            TypeDefinition::Primitive(Type::I64),
        ],
    };
    for limits in [
        TypeContextLimits {
            max_types: 1,
            ..Default::default()
        },
        TypeContextLimits {
            max_edges: 0,
            ..Default::default()
        },
        TypeContextLimits {
            max_metadata_bytes: 1,
            ..Default::default()
        },
        TypeContextLimits {
            max_work: 1,
            ..Default::default()
        },
    ] {
        assert!(matches!(
            TypeContext::validate(&raw, &limits),
            Err(TypeContextError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn excessive_variant_and_field_counts_are_gated_before_metadata_copy() {
    let variants = vec![
        Variant {
            name: "duplicate".into(),
            fields: vec![]
        };
        10_000
    ];
    let raw = RawTypeTable {
        types: vec![TypeDefinition::TaggedUnion {
            identity: nominal("A"),
            variants,
        }],
    };
    let limits = TypeContextLimits {
        max_metadata_bytes: 512,
        ..Default::default()
    };
    assert!(matches!(
        TypeContext::validate(&raw, &limits),
        Err(TypeContextError::BudgetExceeded {
            resource: "metadata"
        })
    ));
    let raw = RawTypeTable {
        types: vec![
            TypeDefinition::Primitive(Type::Bool),
            TypeDefinition::Record {
                identity: nominal("A"),
                fields: vec![field("duplicate", 0); 10_000],
            },
        ],
    };
    assert!(matches!(
        TypeContext::validate(&raw, &limits),
        Err(TypeContextError::BudgetExceeded {
            resource: "metadata"
        })
    ));
}

#[test]
fn canonical_names_and_sequence_boundaries_are_length_framed() {
    let a = context(vec![
        TypeDefinition::Primitive(Type::Bool),
        TypeDefinition::Record {
            identity: nominal("Names"),
            fields: vec![field("ab", 0), field("c", 0)],
        },
    ]);
    let b = context(vec![
        TypeDefinition::Primitive(Type::Bool),
        TypeDefinition::Record {
            identity: nominal("Names"),
            fields: vec![field("a", 0), field("bc", 0)],
        },
    ]);
    assert_ne!(
        a.canonical_hash(&a.type_id(1).unwrap()),
        b.canonical_hash(&b.type_id(1).unwrap())
    );
    let unicode = context(vec![TypeDefinition::Record {
        identity: nominal("日本語"),
        fields: vec![],
    }]);
    assert!(unicode.canonical_hash(&unicode.type_id(0).unwrap()).is_ok());
}

#[test]
fn retained_descriptors_are_immutable_snapshots_and_errors_are_useful() {
    let mut raw = RawTypeTable {
        types: vec![TypeDefinition::Record {
            identity: nominal("A"),
            fields: vec![],
        }],
    };
    let c = TypeContext::validate(&raw, &TypeContextLimits::default()).unwrap();
    let before = c.canonical_hash(&c.type_id(0).unwrap()).unwrap();
    raw.types.clear();
    assert_eq!(c.canonical_hash(&c.type_id(0).unwrap()).unwrap(), before);
    assert!(matches!(
        c.type_definition(&c.type_id(0).unwrap()).unwrap(),
        TypeDefinition::Record { .. }
    ));
    let err = reject(vec![TypeDefinition::Record {
        identity: nominal("A"),
        fields: vec![field("x", 8)],
    }]);
    assert!(err.to_string().contains("reference"));
    let _: &dyn std::error::Error = &err;
}

fn shared_families(payload: usize) -> Vec<TypeDefinition> {
    vec![
        TypeDefinition::LocalShared { payload },
        TypeDefinition::LocalWeak { payload },
        TypeDefinition::AtomicShared { payload },
        TypeDefinition::AtomicWeak { payload },
        TypeDefinition::LocalUpgrade { payload },
        TypeDefinition::AtomicUpgrade { payload },
        TypeDefinition::LocalUnwrap { payload },
        TypeDefinition::AtomicUnwrap { payload },
    ]
}

#[test]
fn intrinsic_families_have_distinct_identities_and_independent_capabilities() {
    let mut types = vec![TypeDefinition::Primitive(Type::I64)];
    types.extend(shared_families(0));
    let c = context(types);
    assert!(c.has_shared_descriptors());
    let mut hashes = std::collections::BTreeSet::new();
    for index in 1..=8 {
        let id = c.type_id(index).unwrap();
        assert!(c.type_definition(&id).unwrap().is_shared_descriptor());
        let atomic = matches!(index, 3 | 4 | 6 | 8);
        assert_eq!(
            c.capabilities(&id).unwrap(),
            Capabilities {
                copy: false,
                transfer: atomic,
                share: atomic,
                numeric: false,
                integer: false,
            }
        );
        assert!(hashes.insert(c.canonical_hash(&id).unwrap()));
    }
    assert!(!c.definition_of(Type::I64).unwrap().is_shared_descriptor());
    assert!(!TypeContext::legacy().has_shared_descriptors());
}

#[test]
fn atomic_families_cannot_launder_local_payloads_or_outcomes() {
    for local in [
        TypeDefinition::LocalShared { payload: 0 },
        TypeDefinition::LocalWeak { payload: 0 },
        TypeDefinition::LocalUpgrade { payload: 0 },
        TypeDefinition::LocalUnwrap { payload: 0 },
    ] {
        let mut types = vec![TypeDefinition::OwnedText, local];
        types.extend(shared_families(1));
        let c = context(types);
        for index in 1..c.len() {
            let caps = c.capabilities(&c.type_id(index).unwrap()).unwrap();
            assert!(!caps.copy && !caps.transfer && !caps.share && !caps.numeric && !caps.integer);
        }
    }
}

#[test]
fn anchored_recursive_handles_and_upgrade_outcomes_use_greatest_fixed_point() {
    for (offset, descriptor) in shared_families(0).into_iter().enumerate().take(6) {
        let c = context(vec![
            TypeDefinition::Record {
                identity: nominal("Node"),
                fields: vec![field("back", 1)],
            },
            descriptor,
        ]);
        let atomic = matches!(offset, 2 | 3 | 5);
        for index in 0..2 {
            assert_eq!(
                c.capabilities(&c.type_id(index).unwrap()).unwrap(),
                Capabilities {
                    copy: false,
                    transfer: atomic,
                    share: atomic,
                    numeric: false,
                    integer: false,
                }
            );
        }
    }
}

#[test]
fn mutually_recursive_union_graph_propagates_local_exclusions_across_scc() {
    let make = |local| {
        vec![
            TypeDefinition::Record {
                identity: nominal("Left"),
                fields: vec![field("next", 2)],
            },
            TypeDefinition::TaggedUnion {
                identity: nominal("Right"),
                variants: vec![
                    Variant {
                        name: "End".into(),
                        fields: vec![],
                    },
                    Variant {
                        name: "More".into(),
                        fields: vec![field("back", 3)],
                    },
                ],
            },
            TypeDefinition::AtomicWeak { payload: 1 },
            if local {
                TypeDefinition::LocalShared { payload: 0 }
            } else {
                TypeDefinition::AtomicShared { payload: 0 }
            },
        ]
    };
    for local in [false, true] {
        let c = context(make(local));
        for index in 0..c.len() {
            let caps = c.capabilities(&c.type_id(index).unwrap()).unwrap();
            assert!(!caps.copy);
            assert_eq!(caps.transfer, !local);
            assert_eq!(caps.share, !local);
        }
    }
}

#[test]
fn shared_hashes_ignore_order_and_unrelated_nodes_but_include_recursive_bodies() {
    let first = context(vec![
        TypeDefinition::Record {
            identity: nominal("Node"),
            fields: vec![field("back", 1)],
        },
        TypeDefinition::AtomicWeak { payload: 0 },
    ]);
    let reordered = context(vec![
        TypeDefinition::AtomicWeak { payload: 1 },
        TypeDefinition::Record {
            identity: nominal("Node"),
            fields: vec![field("back", 0)],
        },
    ]);
    assert_eq!(first, reordered);
    let extended = context(vec![
        TypeDefinition::OwnedText,
        TypeDefinition::AtomicWeak { payload: 2 },
        TypeDefinition::Record {
            identity: nominal("Node"),
            fields: vec![field("back", 1)],
        },
        TypeDefinition::LocalUpgrade { payload: 0 },
    ]);
    let changed = context(vec![
        TypeDefinition::Record {
            identity: nominal("Node"),
            fields: vec![field("different_name", 1)],
        },
        TypeDefinition::AtomicWeak { payload: 0 },
    ]);
    for (a, b, e) in [(0, 1, 2), (1, 0, 1)] {
        let hash = first.canonical_hash(&first.type_id(a).unwrap()).unwrap();
        assert_eq!(
            hash,
            reordered
                .canonical_hash(&reordered.type_id(b).unwrap())
                .unwrap()
        );
        assert_eq!(
            hash,
            extended
                .canonical_hash(&extended.type_id(e).unwrap())
                .unwrap()
        );
        assert_ne!(
            hash,
            changed
                .canonical_hash(&changed.type_id(a).unwrap())
                .unwrap()
        );
    }
}

#[test]
fn mixed_context_keeps_exact_legacy_root_hashes_capabilities_and_shapes() {
    let legacy = vec![
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::OwnedText,
        TypeDefinition::Record {
            identity: nominal("Legacy"),
            fields: vec![field("number", 0), field("text", 1)],
        },
    ];
    let old = context(legacy.clone());
    let mut mixed = legacy;
    mixed.extend(shared_families(2));
    let new = context(mixed);
    for index in 0..3 {
        let a = old.type_id(index).unwrap();
        let b = new.type_id(index).unwrap();
        assert_eq!(
            old.canonical_hash(&a).unwrap(),
            new.canonical_hash(&b).unwrap()
        );
        assert_eq!(old.capabilities(&a).unwrap(), new.capabilities(&b).unwrap());
        let ty = old.ground_type(index).unwrap();
        assert_eq!(
            old.ownership_shape(ty, Default::default())
                .unwrap()
                .leaf_count(),
            new.ownership_shape(ty, Default::default())
                .unwrap()
                .leaf_count()
        );
    }
}

#[test]
fn intrinsic_unwrap_has_a_by_value_payload_but_upgrade_only_has_a_handle() {
    for outcome in [
        TypeDefinition::LocalUnwrap { payload: 0 },
        TypeDefinition::AtomicUnwrap { payload: 0 },
    ] {
        assert!(matches!(
            reject(vec![
                TypeDefinition::Record {
                    identity: nominal("Node"),
                    fields: vec![field("outcome", 1)],
                },
                outcome,
            ]),
            TypeContextError::Cycle { .. }
        ));
    }
    for outcome in [
        TypeDefinition::LocalUpgrade { payload: 0 },
        TypeDefinition::AtomicUpgrade { payload: 0 },
    ] {
        assert_eq!(
            context(vec![
                TypeDefinition::Record {
                    identity: nominal("Node"),
                    fields: vec![field("outcome", 1)],
                },
                outcome,
            ])
            .len(),
            2
        );
    }
}

#[test]
fn shared_tables_reject_by_value_key_and_anonymous_wrapper_cycles() {
    let mut recursive_identity = nominal("KeyCycle");
    recursive_identity.arguments.push(1);
    for types in [
        vec![
            TypeDefinition::Record {
                identity: nominal("Bad"),
                fields: vec![field("self", 0)],
            },
            TypeDefinition::AtomicWeak { payload: 0 },
        ],
        vec![
            TypeDefinition::Record {
                identity: recursive_identity,
                fields: vec![],
            },
            TypeDefinition::AtomicShared { payload: 0 },
        ],
        vec![TypeDefinition::LocalWeak { payload: 0 }],
        vec![
            TypeDefinition::AtomicUpgrade { payload: 1 },
            TypeDefinition::LocalShared { payload: 0 },
        ],
    ] {
        assert!(matches!(reject(types), TypeContextError::Cycle { .. }));
    }
}

#[test]
fn shared_semantics_keep_identity_and_layout_graphs_independent() {
    // The cycle A(argument B), B(field A) has a nominal anchor and no
    // identity-key or layout cycle. Sharing makes this a new-format closure.
    let mut a = nominal("A");
    a.arguments.push(1);
    let c = context(vec![
        TypeDefinition::Record {
            identity: a,
            fields: vec![field("shared", 2)],
        },
        TypeDefinition::Record {
            identity: nominal("B"),
            fields: vec![field("a", 0)],
        },
        TypeDefinition::AtomicWeak { payload: 0 },
    ]);
    assert!(c.has_shared_descriptors());
    for index in 0..3 {
        let caps = c.capabilities(&c.type_id(index).unwrap()).unwrap();
        assert!(!caps.copy && caps.transfer && caps.share);
    }
    let mut legacy_a = nominal("A");
    legacy_a.arguments.push(1);
    assert!(matches!(
        reject(vec![
            TypeDefinition::Record {
                identity: legacy_a,
                fields: vec![]
            },
            TypeDefinition::Record {
                identity: nominal("B"),
                fields: vec![field("a", 0)],
            },
            TypeDefinition::OwnedText,
            TypeDefinition::LocalWeak { payload: 2 },
        ]),
        TypeContextError::Cycle { .. }
    ));
}

#[test]
fn duplicate_shared_keys_and_conflicting_nominal_bodies_cannot_alias() {
    for descriptor in shared_families(0) {
        assert!(matches!(
            reject(vec![
                TypeDefinition::OwnedText,
                descriptor.clone(),
                descriptor
            ]),
            TypeContextError::DuplicateShared { .. }
        ));
    }
    for fields in [vec![], vec![field("conflict", 2)]] {
        assert!(matches!(
            reject(vec![
                TypeDefinition::Record {
                    identity: nominal("Node"),
                    fields: vec![]
                },
                TypeDefinition::Record {
                    identity: nominal("Node"),
                    fields
                },
                TypeDefinition::AtomicWeak { payload: 0 },
            ]),
            TypeContextError::DuplicateNominal { .. }
        ));
    }
    let mut first = nominal("Generic");
    first.arguments.push(0);
    let mut second = nominal("Generic");
    second.arguments.push(1);
    let c = context(vec![
        TypeDefinition::LocalShared { payload: 4 },
        TypeDefinition::AtomicShared { payload: 4 },
        TypeDefinition::Record {
            identity: first,
            fields: vec![],
        },
        TypeDefinition::Record {
            identity: second,
            fields: vec![],
        },
        TypeDefinition::OwnedText,
    ]);
    assert_ne!(
        c.hash_of(Type::Defined(2)).unwrap(),
        c.hash_of(Type::Defined(3)).unwrap()
    );
}

#[test]
fn shared_duplicate_owner_keeps_raw_order_across_canonical_key_groups() {
    assert_eq!(
        reject(vec![
            TypeDefinition::OwnedText,
            TypeDefinition::LocalWeak { payload: 0 },
            TypeDefinition::LocalWeak { payload: 0 },
            TypeDefinition::Record {
                identity: nominal("A"),
                fields: vec![],
            },
            TypeDefinition::Record {
                identity: nominal("A"),
                fields: vec![],
            },
        ]),
        TypeContextError::DuplicateShared { owner: 2 }
    );
    assert_eq!(
        reject(vec![
            TypeDefinition::Record {
                identity: nominal("Z"),
                fields: vec![],
            },
            TypeDefinition::Record {
                identity: nominal("Z"),
                fields: vec![],
            },
            TypeDefinition::LocalWeak { payload: 0 },
            TypeDefinition::LocalWeak { payload: 0 },
        ]),
        TypeContextError::DuplicateNominal { owner: 1 }
    );
}

#[test]
fn shared_projection_and_storage_helpers_reject_without_fabricating_leaves() {
    let c = context(vec![
        TypeDefinition::Record {
            identity: nominal("Node"),
            fields: vec![field("back", 1)],
        },
        TypeDefinition::AtomicWeak { payload: 0 },
        TypeDefinition::TaggedUnion {
            identity: nominal("Wrapper"),
            variants: vec![Variant {
                name: "One".into(),
                fields: vec![field("payload", 0)],
            }],
        },
    ]);
    for index in 0..3 {
        let ty = Type::Defined(index);
        let expected = TypeContextError::UnsupportedSharedStorage { owner: index };
        assert_eq!(c.executable_owner(ty).unwrap_err(), expected);
        assert_eq!(
            c.ownership_shape(ty, Default::default()).unwrap_err(),
            expected
        );
        assert_eq!(
            c.union_ownership_shape(ty, Default::default()).unwrap_err(),
            expected
        );
        assert_eq!(
            c.active_variant_shape(ty, 0, Default::default())
                .unwrap_err(),
            expected
        );
        assert_eq!(c.variant_payload_type(ty, 0).unwrap_err(), expected);
        assert!(c.hash_of(ty).is_ok());
    }
}

#[test]
fn shared_context_ids_remain_invocation_local_and_raw_references_are_checked() {
    let raw = vec![
        TypeDefinition::OwnedBytes,
        TypeDefinition::AtomicUnwrap { payload: 0 },
    ];
    let a = context(raw.clone());
    let b = context(raw);
    let foreign = a.type_id(1).unwrap();
    assert_eq!(
        b.capabilities(&foreign),
        Err(TypeContextError::ForeignTypeId)
    );
    assert_eq!(
        b.canonical_hash(&foreign),
        Err(TypeContextError::ForeignTypeId)
    );
    assert_eq!(
        b.type_definition(&foreign),
        Err(TypeContextError::ForeignTypeId)
    );
    assert_eq!(
        a.clone().canonical_hash(&foreign),
        a.canonical_hash(&foreign)
    );
    for descriptor in shared_families(usize::MAX) {
        assert_eq!(
            reject(vec![descriptor]),
            TypeContextError::InvalidReference {
                owner: 0,
                referenced: usize::MAX
            }
        );
    }
}

#[test]
fn shared_validation_exhaustion_never_publishes_partial_context() {
    let raw = RawTypeTable {
        types: vec![
            TypeDefinition::Record {
                identity: nominal("Node"),
                fields: vec![field("back", 1)],
            },
            TypeDefinition::AtomicWeak { payload: 0 },
        ],
    };
    for (limits, resource) in [
        (
            TypeContextLimits {
                max_types: 1,
                ..Default::default()
            },
            "types",
        ),
        (
            TypeContextLimits {
                max_edges: 1,
                ..Default::default()
            },
            "edges",
        ),
        (
            TypeContextLimits {
                max_work: 1,
                ..Default::default()
            },
            "work",
        ),
        (
            TypeContextLimits {
                max_metadata_bytes: 1,
                ..Default::default()
            },
            "metadata",
        ),
    ] {
        assert_eq!(
            TypeContext::validate(&raw, &limits).unwrap_err(),
            TypeContextError::BudgetExceeded { resource }
        );
    }
    let normal = TypeContext::validate(&raw, &TypeContextLimits::default()).unwrap();
    let roomy = TypeContext::validate(
        &raw,
        &TypeContextLimits {
            max_work: 16_000_000,
            max_metadata_bytes: 16_777_216,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(normal, roomy);
    let mut expanding = vec![TypeDefinition::Primitive(Type::Bool)];
    for index in 1..24 {
        let mut identity = nominal(&format!("Expand{index}"));
        identity.arguments = vec![index - 1, index - 1];
        expanding.push(TypeDefinition::Record {
            identity,
            fields: vec![],
        });
    }
    expanding.push(TypeDefinition::AtomicWeak { payload: 23 });
    assert!(matches!(
        reject(expanding),
        TypeContextError::BudgetExceeded { .. }
    ));
}

#[test]
fn recursive_closure_hash_work_is_bounded_before_context_publication() {
    let mut types = Vec::new();
    for index in 0..12 {
        types.push(TypeDefinition::Record {
            identity: nominal(&format!("Ring{index}")),
            fields: vec![field("next", 12 + index)],
        });
    }
    for index in 0..12 {
        types.push(TypeDefinition::AtomicWeak {
            payload: (index + 1) % 12,
        });
    }
    let raw = RawTypeTable { types };
    let complete = TypeContext::validate(&raw, &TypeContextLimits::default()).unwrap();
    assert_eq!(complete.len(), 24);
    assert_eq!(
        TypeContext::validate(
            &raw,
            &TypeContextLimits {
                max_work: 80_000,
                ..Default::default()
            }
        )
        .unwrap_err(),
        TypeContextError::BudgetExceeded { resource: "work" }
    );
}

#[test]
fn validation_sorting_respects_exact_public_work_and_metadata_boundaries() {
    let prefix = "common_prefix_".repeat(16);
    let raw = RawTypeTable {
        types: vec![
            TypeDefinition::Primitive(Type::I64),
            TypeDefinition::Record {
                identity: nominal("Record"),
                fields: vec![
                    field(&format!("{prefix}z"), 0),
                    field(&format!("{prefix}a"), 0),
                    field(&format!("{prefix}middle"), 0),
                ],
            },
            TypeDefinition::TaggedUnion {
                identity: nominal("Union"),
                variants: vec![
                    Variant {
                        name: format!("{prefix}z"),
                        fields: vec![],
                    },
                    Variant {
                        name: format!("{prefix}a"),
                        fields: vec![field("value", 1)],
                    },
                ],
            },
            TypeDefinition::AtomicWeak { payload: 1 },
        ],
    };
    let expected = TypeContext::validate(&raw, &TypeContextLimits::default()).unwrap();
    for metadata in [false, true] {
        let limit_with = |amount| {
            let mut limits = TypeContextLimits::default();
            if metadata {
                limits.max_metadata_bytes = amount;
            } else {
                limits.max_work = amount;
            }
            limits
        };
        let mut low = 1;
        let mut high = if metadata {
            TypeContextLimits::default().max_metadata_bytes
        } else {
            TypeContextLimits::default().max_work
        };
        while low < high {
            let middle = low + (high - low) / 2;
            match TypeContext::validate(&raw, &limit_with(middle)) {
                Ok(_) => high = middle,
                Err(TypeContextError::BudgetExceeded { resource }) => {
                    assert_eq!(resource, if metadata { "metadata" } else { "work" });
                    low = middle + 1;
                }
                Err(error) => panic!("unexpected validation error: {error:?}"),
            }
        }
        assert_eq!(
            TypeContext::validate(&raw, &limit_with(low)).unwrap(),
            expected
        );
        assert!(low > 1);
        assert_eq!(
            TypeContext::validate(&raw, &limit_with(low - 1)).unwrap_err(),
            TypeContextError::BudgetExceeded {
                resource: if metadata { "metadata" } else { "work" },
            }
        );
    }
    // Validation sorted borrowed keys, not public descriptor or payload order.
    for (index, definition) in raw.types.iter().enumerate() {
        assert_eq!(
            expected
                .type_definition(&expected.type_id(index).unwrap())
                .unwrap(),
            definition
        );
    }
}

#[test]
fn intrinsic_outcome_arms_retain_exact_owned_payloads_and_closed_legacy_queries() {
    let c = context(vec![
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::OwnedText,
        TypeDefinition::LocalShared { payload: 1 },
        TypeDefinition::AtomicShared { payload: 1 },
        TypeDefinition::LocalUpgrade { payload: 1 },
        TypeDefinition::AtomicUpgrade { payload: 1 },
        TypeDefinition::LocalUnwrap { payload: 1 },
        TypeDefinition::AtomicUnwrap { payload: 1 },
        TypeDefinition::LocalShared { payload: 0 },
        TypeDefinition::AtomicShared { payload: 0 },
        TypeDefinition::LocalUnwrap { payload: 0 },
        TypeDefinition::AtomicUnwrap { payload: 0 },
        TypeDefinition::LocalUpgrade { payload: 0 },
        TypeDefinition::AtomicUpgrade { payload: 0 },
    ]);
    for (outcome, strong, payload, unwrap, family) in [
        (
            4,
            2,
            Type::Defined(1),
            false,
            SharedHandleFamily::LocalStrong,
        ),
        (
            5,
            3,
            Type::Defined(1),
            false,
            SharedHandleFamily::AtomicStrong,
        ),
        (
            6,
            2,
            Type::Defined(1),
            true,
            SharedHandleFamily::LocalStrong,
        ),
        (
            7,
            3,
            Type::Defined(1),
            true,
            SharedHandleFamily::AtomicStrong,
        ),
        (10, 8, Type::I64, true, SharedHandleFamily::LocalStrong),
        (11, 9, Type::I64, true, SharedHandleFamily::AtomicStrong),
        (12, 8, Type::I64, false, SharedHandleFamily::LocalStrong),
        (13, 9, Type::I64, false, SharedHandleFamily::AtomicStrong),
    ] {
        let ty = Type::Defined(outcome);
        let shape = c.affine_union_shape(ty, Default::default()).unwrap();
        assert_eq!(shape.case_count(), 2);
        assert_eq!(shape.alternative_count(), 2);
        assert!(shape.requires_shared_outcome_operations());
        for arm in shape.alternatives() {
            assert!(arm.requires_shared_outcome_operations());
            assert_eq!(arm.variant_count(), Some(2));
            assert!(arm.belongs_to(&c));
        }
        let strong_tag = usize::from(unwrap);
        let strong_arm = shape.case(strong_tag).unwrap();
        assert_eq!(strong_arm.leaf_paths(), vec![vec![0]]);
        let handle = strong_arm.field(0).unwrap();
        assert_eq!(handle.ground_type(), Type::Defined(strong));
        assert_eq!(
            handle.shared_handle(),
            Some((family, c.type_id_of(payload).unwrap()))
        );
        assert!(!handle.requires_shared_outcome_operations());
        assert_eq!(
            c.affine_variant_payload_type(ty, strong_tag).unwrap(),
            Type::Defined(strong)
        );
        if unwrap {
            let success = shape.case(0).unwrap();
            assert_eq!(success.field_type(0), Some(payload));
            assert_eq!(success.leaf_count(), usize::from(payload != Type::I64));
            assert_eq!(c.affine_variant_payload_type(ty, 0).unwrap(), payload);
            if payload != Type::I64 {
                assert!(success.field(0).unwrap().is_octets());
            }
        } else {
            let empty = shape.case(1).unwrap();
            assert_eq!(empty.field_count(), 0);
            assert!(empty.leaf_paths().is_empty());
            assert!(c.affine_variant_payload_type(ty, 1).is_err());
        }
        for invalid in [2, usize::MAX] {
            assert!(shape.case(invalid).is_none());
            assert!(c.affine_variant_payload_type(ty, invalid).is_err());
        }
        let closed = TypeContextError::UnsupportedSharedStorage { owner: outcome };
        assert_eq!(
            c.ownership_shape(ty, Default::default()).unwrap_err(),
            closed
        );
        assert_eq!(
            c.union_ownership_shape(ty, Default::default()).unwrap_err(),
            closed
        );
        assert_eq!(
            c.active_variant_shape(ty, 0, Default::default())
                .unwrap_err(),
            closed
        );
        assert_eq!(c.variant_payload_type(ty, 0).unwrap_err(), closed);
        assert_eq!(c.executable_owner(ty).unwrap_err(), closed);
        assert!(c.affine_handle_shape(ty, Default::default()).is_err());
    }
}

#[test]
fn outcome_companions_match_exact_payload_and_local_atomic_family() {
    for outcome in [
        TypeDefinition::LocalUpgrade { payload: 0 },
        TypeDefinition::LocalUnwrap { payload: 0 },
        TypeDefinition::AtomicUpgrade { payload: 0 },
        TypeDefinition::AtomicUnwrap { payload: 0 },
    ] {
        let atomic = matches!(
            outcome,
            TypeDefinition::AtomicUpgrade { .. } | TypeDefinition::AtomicUnwrap { .. }
        );
        let wrong_family = if atomic {
            TypeDefinition::LocalShared { payload: 0 }
        } else {
            TypeDefinition::AtomicShared { payload: 0 }
        };
        let wrong_payload = if atomic {
            TypeDefinition::AtomicShared { payload: 1 }
        } else {
            TypeDefinition::LocalShared { payload: 1 }
        };
        // Equal-shaped nominal payloads are not interchangeable identities.
        let mut types = vec![
            TypeDefinition::Record {
                identity: nominal("Exact"),
                fields: vec![],
            },
            TypeDefinition::Record {
                identity: nominal("Other"),
                fields: vec![],
            },
            outcome,
            wrong_family,
            wrong_payload,
        ];
        let raw_only = context(types.clone());
        assert!(raw_only.hash_of(Type::Defined(2)).is_ok());
        assert!(
            raw_only
                .affine_union_shape(Type::Defined(2), Default::default())
                .is_err()
        );
        for variant in 0..2 {
            assert!(
                raw_only
                    .affine_variant_payload_type(Type::Defined(2), variant)
                    .is_err()
            );
        }
        types.push(if atomic {
            TypeDefinition::AtomicShared { payload: 0 }
        } else {
            TypeDefinition::LocalShared { payload: 0 }
        });
        let complete = context(types);
        let shape = complete
            .affine_union_shape(Type::Defined(2), Default::default())
            .unwrap();
        let strong_tag = usize::from(matches!(
            complete.definition_of(Type::Defined(2)).unwrap(),
            TypeDefinition::LocalUnwrap { .. } | TypeDefinition::AtomicUnwrap { .. }
        ));
        assert_eq!(
            shape.case(strong_tag).unwrap().field_type(0),
            Some(Type::Defined(5))
        );
    }
    // Raw outcome-only tables remain valid, without silently fabricating a handle.
    let raw = context(vec![
        TypeDefinition::OwnedText,
        TypeDefinition::LocalUnwrap { payload: 0 },
    ]);
    assert!(
        raw.affine_union_shape(Type::Defined(1), Default::default())
            .is_err()
    );
}

#[test]
fn nested_outcomes_expand_only_selected_by_value_owners_and_stop_at_handles() {
    let c = context(vec![
        TypeDefinition::OwnedText,
        TypeDefinition::LocalShared { payload: 0 },
        TypeDefinition::LocalUpgrade { payload: 0 },
        TypeDefinition::LocalShared { payload: 2 },
        TypeDefinition::LocalUnwrap { payload: 2 },
        TypeDefinition::Record {
            identity: nominal("Pair"),
            fields: vec![field("left", 2), field("right", 4)],
        },
        TypeDefinition::TaggedUnion {
            identity: nominal("Outer"),
            variants: vec![
                Variant {
                    name: "Pair".into(),
                    fields: vec![field("payload", 5)],
                },
                Variant {
                    name: "Opaque".into(),
                    fields: vec![field("payload", 3)],
                },
                Variant {
                    name: "Text".into(),
                    fields: vec![field("payload", 0)],
                },
            ],
        },
    ]);
    let outer = c
        .affine_union_shape(Type::Defined(6), Default::default())
        .unwrap();
    assert_eq!(outer.alternative_count(), 8);
    assert!(outer.case(0).is_none());
    let mut leaf_counts = Vec::new();
    for arm in outer
        .alternatives()
        .iter()
        .filter(|arm| arm.active_variant() == Some(0))
    {
        assert!(arm.requires_shared_outcome_operations());
        let pair = arm.field(0).unwrap();
        assert!(pair.requires_shared_outcome_operations());
        let left = pair.field(0).unwrap();
        let right = pair.field(1).unwrap();
        let mut expected = Vec::new();
        if left.active_variant() == Some(0) {
            expected.push(vec![0, 0, 0]);
        }
        if right.active_variant() == Some(1) {
            expected.push(vec![0, 1, 0]);
            assert!(!right.field(0).unwrap().requires_shared_outcome_operations());
        } else if right.field(0).unwrap().active_variant() == Some(0) {
            expected.push(vec![0, 1, 0, 0]);
        }
        assert_eq!(arm.leaf_paths(), expected);
        leaf_counts.push(arm.leaf_count());
    }
    leaf_counts.sort_unstable();
    assert_eq!(leaf_counts, vec![0, 1, 1, 1, 2, 2]);
    for tag in [1, 2] {
        let arm = outer.case(tag).unwrap();
        assert_eq!(arm.leaf_paths(), vec![vec![0]]);
        assert!(!arm.requires_shared_outcome_operations());
    }
    assert!(outer.requires_shared_outcome_operations());
    assert_eq!(
        c.affine_variant_payload_type(Type::Defined(6), 0).unwrap(),
        Type::Defined(5)
    );
    assert!(
        c.union_ownership_shape(Type::Defined(6), Default::default())
            .is_err()
    );
    let second = context(c.raw_table().types);
    let other = second
        .affine_union_shape(Type::Defined(6), Default::default())
        .unwrap();
    assert_eq!(outer.canonical_hash(), other.canonical_hash());
    assert_ne!(outer.alternatives()[0], other.alternatives()[0]);
}

#[test]
fn affine_copy_sum_roots_keep_each_distinct_payload_selection() {
    let c = context(vec![
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::Primitive(Type::Bool),
        TypeDefinition::TaggedUnion {
            identity: nominal("CopyChoice"),
            variants: vec![
                Variant {
                    name: "Number".into(),
                    fields: vec![field("payload", 0)],
                },
                Variant {
                    name: "Flag".into(),
                    fields: vec![field("payload", 1)],
                },
            ],
        },
    ]);
    let shape = c
        .affine_union_shape(Type::Defined(2), Default::default())
        .unwrap();
    assert_eq!(
        shape.case(0).unwrap().field(0).unwrap().ground_type(),
        Type::I64
    );
    assert_eq!(
        shape.case(1).unwrap().field(0).unwrap().ground_type(),
        Type::Bool
    );
}

#[test]
fn outcome_payloads_can_contain_ordinary_sums_and_recursive_handle_graphs() {
    let c = context(vec![
        TypeDefinition::OwnedText,
        TypeDefinition::TaggedUnion {
            identity: nominal("Payload"),
            variants: vec![
                Variant {
                    name: "Empty".into(),
                    fields: vec![],
                },
                Variant {
                    name: "Text".into(),
                    fields: vec![field("payload", 0)],
                },
            ],
        },
        TypeDefinition::AtomicShared { payload: 1 },
        TypeDefinition::AtomicUnwrap { payload: 1 },
        TypeDefinition::Record {
            identity: nominal("Node"),
            fields: vec![field("next", 5)],
        },
        TypeDefinition::LocalShared { payload: 4 },
        TypeDefinition::LocalUnwrap { payload: 4 },
    ]);
    assert_eq!(
        c.affine_union_shape(Type::Defined(1), Default::default())
            .unwrap(),
        c.union_ownership_shape(Type::Defined(1), Default::default())
            .unwrap()
    );
    let sum = c
        .affine_union_shape(Type::Defined(3), Default::default())
        .unwrap();
    assert_eq!(sum.alternative_count(), 3);
    assert!(sum.case(0).is_none());
    let paths: Vec<_> = sum
        .alternatives()
        .iter()
        .map(|arm| arm.leaf_paths())
        .collect();
    assert_eq!(paths, vec![vec![], vec![vec![0, 0]], vec![vec![0]]]);
    assert!(
        sum.alternatives()
            .iter()
            .all(|arm| arm.requires_shared_outcome_operations())
    );
    let recursive = c
        .affine_union_shape(Type::Defined(6), Default::default())
        .unwrap();
    assert_eq!(recursive.case(0).unwrap().leaf_paths(), vec![vec![0, 0]]);
    assert_eq!(recursive.case(1).unwrap().leaf_paths(), vec![vec![0]]);
    let handle = recursive.case(0).unwrap().project(&[0, 0]).unwrap();
    assert_eq!(handle.ground_type(), Type::Defined(5));
    assert_eq!(handle.field_count(), 0);
    assert!(!handle.requires_shared_outcome_operations());
}

#[test]
fn affine_outcome_products_reject_depth_leaf_work_and_metadata_exhaustion() {
    let make = |width: usize, outcomes: bool| {
        context(vec![
            TypeDefinition::OwnedText,
            TypeDefinition::LocalShared { payload: 0 },
            TypeDefinition::LocalUpgrade { payload: 0 },
            TypeDefinition::Record {
                identity: nominal("Product"),
                fields: (0..width)
                    .map(|index| field(&format!("f{index}"), if outcomes { 2 } else { 0 }))
                    .collect(),
            },
            TypeDefinition::TaggedUnion {
                identity: nominal("Root"),
                variants: vec![Variant {
                    name: "Only".into(),
                    fields: vec![field("payload", 3)],
                }],
            },
        ])
    };
    let small = make(2, false);
    assert_eq!(
        small
            .affine_union_shape(Type::Defined(4), Default::default())
            .unwrap()
            .max_leaf_count(),
        2
    );
    for limits in [
        OwnershipShapeLimits {
            max_depth: 2,
            ..Default::default()
        },
        OwnershipShapeLimits {
            max_leaves: 1,
            ..Default::default()
        },
        OwnershipShapeLimits {
            max_nodes: small.len(),
            ..Default::default()
        },
        OwnershipShapeLimits {
            max_edges: 1,
            ..Default::default()
        },
    ] {
        assert!(matches!(
            small.affine_union_shape(Type::Defined(4), limits),
            Err(TypeContextError::BudgetExceeded { .. })
        ));
    }
    let bounded = make(6, true);
    let product = bounded
        .affine_union_shape(Type::Defined(4), Default::default())
        .unwrap();
    assert_eq!(product.alternative_count(), 64);
    assert_eq!(product.max_leaf_count(), 6);
    assert_eq!(
        product
            .alternatives()
            .iter()
            .filter(|arm| arm.leaf_count() == 0)
            .count(),
        1
    );
    let explosion = make(16, true);
    assert!(matches!(
        explosion.affine_union_shape(Type::Defined(4), Default::default()),
        Err(TypeContextError::BudgetExceeded { .. })
    ));
    let mut wide_types = make(256, false).raw_table().types;
    let TypeDefinition::Record { fields, .. } = &mut wide_types[3] else {
        unreachable!()
    };
    for field in fields {
        field.ty = 5;
    }
    wide_types.push(TypeDefinition::TaggedUnion {
        identity: nominal("SelectedLeaf"),
        variants: vec![Variant {
            name: "Only".into(),
            fields: vec![field("payload", 0)],
        }],
    });
    let wide = context(wide_types);
    assert!(matches!(
        wide.affine_union_shape(
            Type::Defined(4),
            OwnershipShapeLimits {
                max_nodes: usize::MAX,
                max_edges: usize::MAX,
                max_depth: usize::MAX,
                max_leaves: usize::MAX,
            }
        ),
        Err(TypeContextError::BudgetExceeded {
            resource: "nested active metadata"
        })
    ));
}

#[test]
fn selected_record_contracts_bind_initialization_to_exact_nested_paths_and_context() {
    use khan::type_context::{InitializedPaths, PathBudget};
    let c = context(vec![
        TypeDefinition::OwnedText,
        TypeDefinition::TaggedUnion {
            identity: nominal("Choice"),
            variants: vec![
                Variant {
                    name: "Empty".into(),
                    fields: vec![],
                },
                Variant {
                    name: "Full".into(),
                    fields: vec![field("payload", 0)],
                },
            ],
        },
        TypeDefinition::Record {
            identity: nominal("Envelope"),
            fields: vec![field("choice", 1)],
        },
    ]);
    let contract = c
        .affine_ownership_alternatives(Type::Defined(2), Default::default())
        .unwrap();
    assert!(
        c.affine_union_shape(Type::Defined(2), Default::default())
            .is_err()
    );
    assert_eq!(contract.alternative_count(), 2);
    assert!(
        contract
            .alternatives()
            .iter()
            .all(|shape| { shape.variant_count().is_none() && shape.active_variant().is_none() })
    );
    let empty = &contract.alternatives()[0];
    let full = &contract.alternatives()[1];
    let mut budget = PathBudget::new(Default::default()).unwrap();
    let empty_path = empty.record_path(&[0], &mut budget).unwrap();
    let full_path = full.record_path(&[0], &mut budget).unwrap();
    let initialized = InitializedPaths::new(empty.clone(), true, &mut budget).unwrap();
    assert!(
        initialized
            .is_initialized(&empty_path, &mut budget)
            .unwrap()
    );
    assert_eq!(
        initialized
            .is_initialized(&full_path, &mut budget)
            .unwrap_err(),
        TypeContextError::ForeignTypeId,
    );
    // A different selected variant cannot be installed into the old path.
    let incoming = InitializedPaths::new(full.field(0).unwrap(), true, &mut budget).unwrap();
    assert_eq!(
        initialized
            .with_subtree(&empty_path, &incoming, &mut budget)
            .unwrap_err(),
        TypeContextError::ForeignTypeId,
    );
    let same_selected = InitializedPaths::new(empty.field(0).unwrap(), true, &mut budget).unwrap();
    assert!(
        initialized
            .with_subtree(&empty_path, &same_selected, &mut budget)
            .is_ok()
    );
    let foreign = context(c.raw_table().types)
        .affine_ownership_alternatives(Type::Defined(2), Default::default())
        .unwrap();
    let foreign_path = foreign.alternatives()[0]
        .record_path(&[0], &mut budget)
        .unwrap();
    assert_eq!(
        initialized
            .is_initialized(&foreign_path, &mut budget)
            .unwrap_err(),
        TypeContextError::ForeignTypeId,
    );
}

#[test]
fn generalized_record_derivation_bounds_cartesian_selection_before_exposure() {
    let make = |width| {
        context(vec![
            TypeDefinition::OwnedText,
            TypeDefinition::TaggedUnion {
                identity: nominal("Choice"),
                variants: vec![
                    Variant {
                        name: "Empty".into(),
                        fields: vec![],
                    },
                    Variant {
                        name: "Full".into(),
                        fields: vec![field("payload", 0)],
                    },
                ],
            },
            TypeDefinition::Record {
                identity: nominal("Product"),
                fields: (0..width)
                    .map(|index| field(&format!("f{index}"), 1))
                    .collect(),
            },
        ])
    };
    let small = make(3);
    let shape = small
        .affine_ownership_alternatives(Type::Defined(2), Default::default())
        .unwrap();
    let paths: std::collections::HashSet<_> = shape
        .alternatives()
        .iter()
        .map(|case| case.leaf_paths())
        .collect();
    assert_eq!(paths.len(), 8);
    assert!(paths.contains(&Vec::<Vec<usize>>::new()));
    assert!(paths.contains(&vec![vec![0, 0], vec![1, 0], vec![2, 0]]));
    let large = make(16);
    assert!(matches!(
        large.affine_ownership_alternatives(Type::Defined(2), Default::default()),
        Err(TypeContextError::BudgetExceeded { .. }),
    ));
    // Failed expansion does not change the validated DAG or later derivations.
    let narrow = large
        .affine_ownership_alternatives(Type::Defined(1), Default::default())
        .unwrap();
    assert_eq!(
        narrow.alternatives()[0].leaf_paths(),
        Vec::<Vec<usize>>::new()
    );
    assert_eq!(narrow.alternatives()[1].leaf_paths(), vec![vec![0]]);
}

#[test]
fn cost_independent_contract_cache_reuses_only_same_context_initialization_facts() {
    use khan::type_context::{InitializedPaths, OwnershipAlternatives, PathBudget};
    let c = context(vec![
        TypeDefinition::OwnedText,
        TypeDefinition::Record {
            identity: nominal("Payload"),
            fields: vec![field("value", 0)],
        },
    ]);
    let contract = c
        .affine_ownership_alternatives(Type::Defined(1), Default::default())
        .unwrap();
    let mut budget = PathBudget::new(Default::default()).unwrap();
    let facts =
        InitializedPaths::new(contract.alternatives()[0].clone(), true, &mut budget).unwrap();
    let cache = std::collections::HashMap::from([(contract, facts)]);
    // The already-selected product and the bounded full derivation have
    // different accounting costs, but authorize the same initialized paths.
    let selected = c
        .affine_handle_shape(Type::Defined(1), Default::default())
        .unwrap();
    let path = selected.record_path(&[0], &mut budget).unwrap();
    let key: OwnershipAlternatives = selected.into();
    let retained = cache.get(&key).expect("same authenticated product");
    assert!(retained.is_initialized(&path, &mut budget).unwrap());
    let foreign = context(c.raw_table().types)
        .affine_ownership_alternatives(Type::Defined(1), Default::default())
        .unwrap();
    assert!(!cache.contains_key(&foreign));
    let path = foreign.alternatives()[0]
        .record_path(&[0], &mut budget)
        .unwrap();
    assert_eq!(
        retained.is_initialized(&path, &mut budget).unwrap_err(),
        TypeContextError::ForeignTypeId,
    );
}

fn field_install_context() -> TypeContext {
    context(vec![
        TypeDefinition::OwnedText,
        TypeDefinition::TaggedUnion {
            identity: nominal("InstallChoice"),
            variants: vec![
                Variant {
                    name: "Empty".into(),
                    fields: vec![],
                },
                Variant {
                    name: "Pair".into(),
                    fields: vec![field("left", 0), field("right", 0)],
                },
            ],
        },
        TypeDefinition::Record {
            identity: nominal("InstallInner"),
            fields: vec![field("target", 1), field("sibling", 1), field("hole", 0)],
        },
        TypeDefinition::Record {
            identity: nominal("InstallOuter"),
            fields: vec![field("inner", 2), field("tail", 0)],
        },
        TypeDefinition::TaggedUnion {
            identity: nominal("InstallWrapper"),
            variants: vec![Variant {
                name: "Wrapped".into(),
                fields: vec![field("inner", 2)],
            }],
        },
    ])
}

#[test]
fn checked_field_install_rebases_two_fact_trees_without_healing_other_holes() {
    use khan::type_context::{InitializedPaths, PathBudget};
    let c = field_install_context();
    let cases = c
        .affine_ownership_alternatives(Type::Defined(3), Default::default())
        .unwrap();
    let old = &cases.alternatives()[1];
    let expected = &cases.alternatives()[3];
    let incoming = expected.project(&[0, 0]).unwrap();
    let mut budget = PathBudget::new(Default::default()).unwrap();
    let target = old.record_path(&[0, 0], &mut budget).unwrap();
    let hole = old.record_path(&[0, 2], &mut budget).unwrap();
    let inner = old.record_path(&[0], &mut budget).unwrap();
    let sibling = old.record_path(&[0, 1], &mut budget).unwrap();
    let tail = old.record_path(&[1], &mut budget).unwrap();
    let present = InitializedPaths::new(old.clone(), true, &mut budget)
        .unwrap()
        .with_path(&target, false, &mut budget)
        .unwrap()
        .with_path(&hole, false, &mut budget)
        .unwrap();
    let initialized = InitializedPaths::new(old.clone(), true, &mut budget)
        .unwrap()
        .with_path(&inner, false, &mut budget)
        .unwrap()
        .with_path(&sibling, true, &mut budget)
        .unwrap()
        .with_path(&tail, false, &mut budget)
        .unwrap();
    let before_present = present.clone();
    let before_initialized = initialized.clone();
    let update = old
        .replace_record_field(target.clone(), &incoming, &mut budget)
        .unwrap();
    let new_present = present
        .rebase_after_field_install(&update, &mut budget)
        .unwrap();
    let new_initialized = initialized
        .rebase_after_field_install(&update, &mut budget)
        .unwrap();
    let cache = std::collections::HashMap::from([(expected.clone(), new_initialized)]);
    let new_initialized = cache
        .get(update.shape())
        .expect("rebuilt selection preserves exact semantic cache identity");
    for (indices, expected_present, expected_initialized) in [
        (vec![0, 0], true, true),
        (vec![0, 0, 0], true, true),
        (vec![0, 0, 1], true, true),
        (vec![0, 1, 0], true, true),
        (vec![0, 1, 1], true, true),
        (vec![0, 2], false, false),
        (vec![1], true, false),
    ] {
        let path = update.shape().record_path(&indices, &mut budget).unwrap();
        assert_eq!(
            new_present.is_initialized(&path, &mut budget).unwrap(),
            expected_present,
        );
        assert_eq!(
            new_initialized.is_initialized(&path, &mut budget).unwrap(),
            expected_initialized,
        );
    }
    assert_eq!(
        new_present
            .is_initialized(&target, &mut budget)
            .unwrap_err(),
        TypeContextError::ForeignTypeId,
    );
    assert!(!present.is_initialized(&target, &mut budget).unwrap());
    assert!(!initialized.is_initialized(&inner, &mut budget).unwrap());
    assert_eq!(present, before_present);
    assert_eq!(initialized, before_initialized);
}

#[test]
fn checked_field_install_removes_old_payload_holes_when_installing_empty_case() {
    use khan::type_context::{InitializedPaths, PathBudget};
    let c = field_install_context();
    let cases = c
        .affine_ownership_alternatives(Type::Defined(3), Default::default())
        .unwrap();
    let old = &cases.alternatives()[3];
    let expected = &cases.alternatives()[1];
    let mut budget = PathBudget::new(Default::default()).unwrap();
    let target = old.record_path(&[0, 0], &mut budget).unwrap();
    let left = old.record_path(&[0, 0, 0], &mut budget).unwrap();
    let right = old.record_path(&[0, 0, 1], &mut budget).unwrap();
    let sibling = old.record_path(&[0, 1], &mut budget).unwrap();
    let tail = old.record_path(&[1], &mut budget).unwrap();
    let facts = InitializedPaths::new(old.clone(), false, &mut budget)
        .unwrap()
        .with_path(&target, true, &mut budget)
        .unwrap()
        .with_path(&left, false, &mut budget)
        .unwrap()
        .with_path(&right, false, &mut budget)
        .unwrap()
        .with_path(&sibling, true, &mut budget)
        .unwrap()
        .with_path(&tail, true, &mut budget)
        .unwrap();
    let update = old
        .replace_record_field(target, &expected.project(&[0, 0]).unwrap(), &mut budget)
        .unwrap();
    let rebased = facts
        .rebase_after_field_install(&update, &mut budget)
        .unwrap();
    let target = expected.record_path(&[0, 0], &mut budget).unwrap();
    assert!(rebased.is_initialized(&target, &mut budget).unwrap());
    assert!(
        rebased
            .is_initialized(
                &expected.record_path(&[0, 1], &mut budget).unwrap(),
                &mut budget,
            )
            .unwrap()
    );
    assert!(
        !rebased
            .is_initialized(
                &expected.record_path(&[0, 2], &mut budget).unwrap(),
                &mut budget,
            )
            .unwrap()
    );
    assert!(
        rebased
            .is_initialized(
                &expected.record_path(&[1], &mut budget).unwrap(),
                &mut budget,
            )
            .unwrap()
    );
    assert!(expected.record_path(&[0, 0, 0], &mut budget).is_err());
    assert!(!facts.is_initialized(&left, &mut budget).unwrap());
}

#[test]
fn field_install_rejects_foreign_wrong_type_stale_and_sum_crossing_paths() {
    use khan::type_context::{InitializedPaths, PathBudget};
    let c = field_install_context();
    let cases = c
        .affine_ownership_alternatives(Type::Defined(3), Default::default())
        .unwrap();
    let old = &cases.alternatives()[1];
    let selected = &cases.alternatives()[3];
    let replacement = selected.project(&[0, 0]).unwrap();
    let mut budget = PathBudget::new(Default::default()).unwrap();
    let target = old.record_path(&[0, 0], &mut budget).unwrap();
    let facts = InitializedPaths::new(old.clone(), false, &mut budget).unwrap();
    let before = facts.clone();
    let foreign = context(c.raw_table().types)
        .affine_ownership_alternatives(Type::Defined(3), Default::default())
        .unwrap();
    assert_eq!(
        old.replace_record_field(
            target.clone(),
            &foreign.alternatives()[3].project(&[0, 0]).unwrap(),
            &mut budget,
        )
        .unwrap_err(),
        TypeContextError::ForeignTypeId,
    );
    assert_eq!(
        old.replace_record_field(
            foreign.alternatives()[1]
                .record_path(&[0, 0], &mut budget)
                .unwrap(),
            &replacement,
            &mut budget,
        )
        .unwrap_err(),
        TypeContextError::ForeignTypeId,
    );
    assert_eq!(
        old.replace_record_field(target.clone(), &old.field(1).unwrap(), &mut budget,)
            .unwrap_err(),
        TypeContextError::ForeignTypeId,
    );
    let update = old
        .replace_record_field(target.clone(), &replacement, &mut budget)
        .unwrap();
    assert_eq!(
        update
            .shape()
            .replace_record_field(target.clone(), &replacement, &mut budget)
            .unwrap_err(),
        TypeContextError::ForeignTypeId,
    );
    let changed = InitializedPaths::new(update.shape().clone(), false, &mut budget).unwrap();
    assert_eq!(
        changed
            .rebase_after_field_install(&update, &mut budget)
            .unwrap_err(),
        TypeContextError::ForeignTypeId,
    );
    let foreign_facts =
        InitializedPaths::new(foreign.alternatives()[1].clone(), false, &mut budget).unwrap();
    assert_eq!(
        foreign_facts
            .rebase_after_field_install(&update, &mut budget)
            .unwrap_err(),
        TypeContextError::ForeignTypeId,
    );
    let incoming = InitializedPaths::new(replacement.clone(), true, &mut budget).unwrap();
    assert_eq!(
        facts
            .with_subtree(&target, &incoming, &mut budget)
            .unwrap_err(),
        TypeContextError::ForeignTypeId,
    );
    assert_eq!(
        old.replace_record_field(old.record_path(&[], &mut budget).unwrap(), old, &mut budget,)
            .unwrap_err(),
        TypeContextError::InvalidRecordPath,
    );
    let wrapped = c
        .affine_ownership_alternatives(Type::Defined(4), Default::default())
        .unwrap();
    let wrapped = &wrapped.alternatives()[1];
    assert_eq!(
        wrapped
            .replace_record_field(
                wrapped.record_path(&[0, 0], &mut budget).unwrap(),
                &replacement,
                &mut budget,
            )
            .unwrap_err(),
        TypeContextError::InvalidRecordPath,
    );
    // Even equal replacements cannot turn a sum payload path into a record path.
    let payload = selected.record_path(&[0, 0, 0], &mut budget).unwrap();
    assert_eq!(
        selected
            .replace_record_field(payload.clone(), payload.target(), &mut budget)
            .unwrap_err(),
        TypeContextError::InvalidRecordPath,
    );
    assert_eq!(facts, before);
    assert!(!facts.is_initialized(&target, &mut budget).unwrap());
}

#[test]
fn field_install_budget_failures_keep_old_shapes_and_both_fact_trees_usable() {
    use khan::type_context::{InitializedPaths, PathBudget, PathLimits};
    let c = field_install_context();
    let cases = c
        .affine_ownership_alternatives(Type::Defined(3), Default::default())
        .unwrap();
    let old = &cases.alternatives()[1];
    let replacement = cases.alternatives()[3].project(&[0, 0]).unwrap();
    let mut budget = PathBudget::new(Default::default()).unwrap();
    let target = old.record_path(&[0, 0], &mut budget).unwrap();
    let hole = old.record_path(&[0, 2], &mut budget).unwrap();
    let present = InitializedPaths::new(old.clone(), true, &mut budget)
        .unwrap()
        .with_path(&hole, false, &mut budget)
        .unwrap();
    let initialized = InitializedPaths::new(old.clone(), false, &mut budget)
        .unwrap()
        .with_path(
            &old.record_path(&[1], &mut budget).unwrap(),
            true,
            &mut budget,
        )
        .unwrap();
    let before_present = present.clone();
    let before_initialized = initialized.clone();
    for limits in [
        PathLimits {
            max_work: 1,
            ..Default::default()
        },
        PathLimits {
            max_metadata_bytes: 1,
            ..Default::default()
        },
    ] {
        let mut limited = PathBudget::new(limits).unwrap();
        assert!(matches!(
            old.replace_record_field(target.clone(), &replacement, &mut limited),
            Err(TypeContextError::BudgetExceeded { .. }),
        ));
    }
    let update = old
        .replace_record_field(target.clone(), &replacement, &mut budget)
        .unwrap();
    for limits in [
        PathLimits {
            max_work: 1,
            ..Default::default()
        },
        PathLimits {
            max_metadata_bytes: 1,
            ..Default::default()
        },
        PathLimits {
            max_exceptions: 1,
            ..Default::default()
        },
    ] {
        let mut limited = PathBudget::new(limits).unwrap();
        assert!(matches!(
            initialized.rebase_after_field_install(&update, &mut limited),
            Err(TypeContextError::BudgetExceeded { .. }),
        ));
    }
    let rebased_present = present
        .rebase_after_field_install(&update, &mut budget)
        .unwrap();
    let rebased_initialized = initialized
        .rebase_after_field_install(&update, &mut budget)
        .unwrap();
    let installed = update.shape().record_path(&[0, 0], &mut budget).unwrap();
    assert!(
        rebased_present
            .is_initialized(&installed, &mut budget)
            .unwrap()
    );
    assert!(
        rebased_initialized
            .is_initialized(&installed, &mut budget)
            .unwrap()
    );
    assert_eq!(present, before_present);
    assert_eq!(initialized, before_initialized);
    assert!(!present.is_initialized(&hole, &mut budget).unwrap());
    assert!(!initialized.is_initialized(&target, &mut budget).unwrap());
}

#[test]
fn equal_field_install_initializes_zero_leaf_field_without_changing_cache_identity() {
    use khan::type_context::{InitializedPaths, PathBudget};
    let c = field_install_context();
    let cases = c
        .affine_ownership_alternatives(Type::Defined(3), Default::default())
        .unwrap();
    let old = &cases.alternatives()[1];
    let mut budget = PathBudget::new(Default::default()).unwrap();
    let target = old.record_path(&[0, 0], &mut budget).unwrap();
    let facts = InitializedPaths::new(old.clone(), false, &mut budget).unwrap();
    let update = old
        .replace_record_field(target.clone(), target.target(), &mut budget)
        .unwrap();
    let rebased = facts
        .rebase_after_field_install(&update, &mut budget)
        .unwrap();
    let cache = std::collections::HashMap::from([(old.clone(), rebased)]);
    let rebased = cache
        .get(update.shape())
        .expect("unchanged nominal selection");
    assert!(rebased.is_initialized(&target, &mut budget).unwrap());
    assert!(
        !rebased
            .is_initialized(&old.record_path(&[0, 1], &mut budget).unwrap(), &mut budget,)
            .unwrap()
    );
    assert!(!facts.is_initialized(&target, &mut budget).unwrap());
}

#[test]
fn shared_payload_projection_keeps_strong_handles_opaque_and_payloads_exact() {
    let mut types = vec![
        TypeDefinition::OwnedText,
        TypeDefinition::OwnedBytes,
        TypeDefinition::Primitive(Type::BufferI64),
    ];
    for payload in 0..3 {
        types.push(TypeDefinition::LocalShared { payload });
        types.push(TypeDefinition::AtomicShared { payload });
    }
    let c = context(types);
    for payload in 0..3 {
        let payload_type = c.ground_type(payload).unwrap();
        let expected = c
            .affine_ownership_alternatives(payload_type, Default::default())
            .unwrap();
        for (offset, family) in [
            (0, SharedHandleFamily::LocalStrong),
            (1, SharedHandleFamily::AtomicStrong),
        ] {
            let handle_type = Type::Defined(3 + payload * 2 + offset);
            let projection = c
                .shared_payload_projection(handle_type, Default::default())
                .unwrap();
            assert_eq!(
                projection.handle().shared_handle(),
                Some((family, c.type_id_of(payload_type).unwrap()))
            );
            assert_eq!(projection.handle().leaf_count(), 1);
            assert_eq!(projection.handle().field_count(), 0);
            assert!(projection.handle().project(&[0]).is_none());
            assert_eq!(projection.payload(), &expected);
            assert_eq!(projection.payload().ground_type(), payload_type);
            assert_eq!(
                projection.payload().capabilities(),
                c.capabilities_of(payload_type).unwrap()
            );
            assert!(projection.handle().belongs_to(&c));
            assert!(
                projection
                    .payload()
                    .alternatives()
                    .iter()
                    .all(|shape| shape.belongs_to(&c))
            );
            assert!(c.ownership_shape(handle_type, Default::default()).is_err());
        }
    }
}

fn shared_payload_record_context(width: usize) -> TypeContext {
    context(vec![
        TypeDefinition::OwnedText,
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::TaggedUnion {
            identity: nominal("PayloadChoice"),
            variants: vec![
                Variant {
                    name: "Empty".into(),
                    fields: vec![],
                },
                Variant {
                    name: "Text".into(),
                    fields: vec![field("text", 0)],
                },
            ],
        },
        TypeDefinition::Record {
            identity: nominal("PayloadRecord"),
            fields: std::iter::once(field("count", 1))
                .chain((0..width).map(|index| field(&format!("choice{index}"), 2)))
                .collect(),
        },
        TypeDefinition::LocalShared { payload: 3 },
        TypeDefinition::AtomicShared { payload: 3 },
    ])
}

#[test]
fn shared_payload_records_preserve_nested_actual_alternatives_and_copy_fields() {
    let c = shared_payload_record_context(2);
    let expected = c
        .affine_ownership_alternatives(Type::Defined(3), Default::default())
        .unwrap();
    for handle in [4, 5] {
        let projection = c
            .shared_payload_projection(Type::Defined(handle), Default::default())
            .unwrap();
        assert_eq!(projection.payload(), &expected);
        assert!(projection.payload().is_record());
        assert_eq!(projection.payload().alternative_count(), 4);
        assert_eq!(projection.payload().max_leaf_count(), 2);
        let paths: std::collections::HashSet<_> = projection
            .payload()
            .alternatives()
            .iter()
            .map(|shape| {
                assert!(shape.active_variant().is_none());
                assert_eq!(shape.variant_count(), None);
                assert_eq!(shape.field_type(0), Some(Type::I64));
                assert!(shape.field(0).unwrap().is_copy());
                assert_eq!(shape.field(0).unwrap().leaf_count(), 0);
                assert!(shape.field(1).unwrap().active_variant().is_some());
                assert!(shape.field(2).unwrap().active_variant().is_some());
                shape.leaf_paths()
            })
            .collect();
        assert_eq!(
            paths,
            std::collections::HashSet::from([
                vec![],
                vec![vec![1, 0]],
                vec![vec![2, 0]],
                vec![vec![1, 0], vec![2, 0]],
            ])
        );
        // Even an empty selected case remains non-Copy retained record storage.
        assert!(
            projection
                .payload()
                .alternatives()
                .iter()
                .all(|shape| !shape.is_copy())
        );
        assert_eq!(projection.handle().leaf_paths(), vec![Vec::<usize>::new()]);
    }
}

#[test]
fn shared_payload_projection_identity_binds_validation_invocation_not_hash() {
    let c = shared_payload_record_context(2);
    let foreign = context(c.raw_table().types);
    let a = c
        .shared_payload_projection(Type::Defined(4), Default::default())
        .unwrap();
    let cloned = c
        .clone()
        .shared_payload_projection(Type::Defined(4), Default::default())
        .unwrap();
    let b = foreign
        .shared_payload_projection(Type::Defined(4), Default::default())
        .unwrap();
    assert_eq!(a, cloned);
    assert_eq!(a.clone(), a);
    assert_ne!(a, b);
    assert_eq!(a.handle().canonical_hash(), b.handle().canonical_hash());
    assert!(!a.handle().belongs_to(&foreign));
    assert!(
        a.payload()
            .alternatives()
            .iter()
            .all(|shape| !shape.belongs_to(&foreign))
    );
    let cache = std::collections::HashSet::from([a.clone()]);
    assert!(cache.contains(&cloned));
    assert!(!cache.contains(&b));
    let atomic = c
        .shared_payload_projection(Type::Defined(5), Default::default())
        .unwrap();
    assert_ne!(a, atomic);
    assert_eq!(a.payload(), atomic.payload());
}

#[test]
fn shared_payload_projection_rejects_weak_copy_outer_variant_and_non_handle_storage() {
    let c = context(vec![
        TypeDefinition::OwnedText,
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::LocalShared { payload: 0 },
        TypeDefinition::AtomicShared { payload: 0 },
        TypeDefinition::LocalWeak { payload: 0 },
        TypeDefinition::AtomicWeak { payload: 0 },
        TypeDefinition::Record {
            identity: nominal("CopyPayload"),
            fields: vec![field("count", 1)],
        },
        TypeDefinition::TaggedUnion {
            identity: nominal("OuterPayload"),
            variants: vec![Variant {
                name: "Text".into(),
                fields: vec![field("text", 0)],
            }],
        },
        TypeDefinition::LocalShared { payload: 1 },
        TypeDefinition::AtomicShared { payload: 6 },
        TypeDefinition::LocalShared { payload: 7 },
        TypeDefinition::LocalUpgrade { payload: 0 },
        TypeDefinition::AtomicUnwrap { payload: 0 },
        TypeDefinition::AtomicShared { payload: 11 },
        TypeDefinition::LocalShared { payload: 12 },
    ]);
    for owner in [0, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14] {
        assert_eq!(
            c.shared_payload_projection(Type::Defined(owner), Default::default())
                .unwrap_err(),
            TypeContextError::UnsupportedSharedStorage { owner }
        );
    }
    assert_eq!(
        c.shared_payload_projection(Type::I64, Default::default())
            .unwrap_err(),
        TypeContextError::UnsupportedSharedStorage { owner: 1 }
    );
    assert_eq!(
        c.shared_payload_projection(Type::Defined(1), Default::default())
            .unwrap_err(),
        TypeContextError::NonCanonicalReference { index: 1 }
    );
    assert!(matches!(
        c.shared_payload_projection(Type::Defined(usize::MAX), Default::default()),
        Err(TypeContextError::InvalidReference { .. })
    ));
    assert!(matches!(
        c.shared_payload_projection(Type::BufferI64, Default::default()),
        Err(TypeContextError::MissingPrimitive { .. })
    ));
}

#[test]
fn shared_payload_projection_bounds_storage_without_expanding_recursive_handles() {
    let c = context(vec![
        TypeDefinition::OwnedText,
        TypeDefinition::Record {
            identity: nominal("RecursivePayload"),
            fields: vec![field("text", 0), field("next", 2)],
        },
        TypeDefinition::LocalShared { payload: 1 },
    ]);
    let limits = OwnershipShapeLimits {
        max_nodes: c.len(),
        max_edges: 2,
        max_depth: 2,
        max_leaves: 2,
    };
    let projection = c
        .shared_payload_projection(Type::Defined(2), limits)
        .unwrap();
    assert_eq!(projection.handle().leaf_count(), 1);
    let storage = &projection.payload().alternatives()[0];
    assert_eq!(storage.leaf_paths(), vec![vec![0], vec![1]]);
    assert_eq!(storage.field(1).unwrap(), projection.handle().clone());
    assert_eq!(storage.field(1).unwrap().field_count(), 0);
    for limited in [
        OwnershipShapeLimits {
            max_nodes: 2,
            ..limits
        },
        OwnershipShapeLimits {
            max_edges: 1,
            ..limits
        },
        OwnershipShapeLimits {
            max_depth: 1,
            ..limits
        },
        OwnershipShapeLimits {
            max_leaves: 1,
            ..limits
        },
    ] {
        assert!(matches!(
            c.shared_payload_projection(Type::Defined(2), limited),
            Err(TypeContextError::BudgetExceeded { .. })
        ));
    }
    for invalid in [
        OwnershipShapeLimits {
            max_nodes: 0,
            ..limits
        },
        OwnershipShapeLimits {
            max_edges: 0,
            ..limits
        },
        OwnershipShapeLimits {
            max_depth: 0,
            ..limits
        },
        OwnershipShapeLimits {
            max_leaves: 0,
            ..limits
        },
    ] {
        assert_eq!(
            c.shared_payload_projection(Type::Defined(2), invalid)
                .unwrap_err(),
            TypeContextError::InvalidLimits
        );
    }
    assert_eq!(
        c.shared_payload_projection(Type::Defined(2), limits)
            .unwrap(),
        projection
    );
    assert_eq!(
        c.affine_handle_shape(
            Type::Defined(2),
            OwnershipShapeLimits {
                max_edges: 0,
                max_depth: 1,
                max_leaves: 1,
                ..limits
            },
        )
        .unwrap()
        .leaf_count(),
        1
    );
}

#[test]
fn shared_payload_projection_precharges_cartesian_storage_and_preserves_context_after_failure() {
    let c = shared_payload_record_context(16);
    for handle in [4, 5] {
        assert!(matches!(
            c.shared_payload_projection(Type::Defined(handle), Default::default()),
            Err(TypeContextError::BudgetExceeded { .. })
        ));
        // Opaque handle derivation still succeeds without exploring its payload.
        assert_eq!(
            c.affine_handle_shape(Type::Defined(handle), Default::default())
                .unwrap()
                .leaf_count(),
            1
        );
    }
    assert_eq!(
        c.affine_ownership_alternatives(Type::Defined(0), Default::default())
            .unwrap()
            .max_leaf_count(),
        1
    );
    let small = shared_payload_record_context(2);
    assert_eq!(
        small
            .shared_payload_projection(Type::Defined(4), Default::default())
            .unwrap()
            .payload()
            .alternative_count(),
        4
    );
}

#[test]
fn immutable_projection_identity_includes_nominal_payload_and_validating_context() {
    let types = vec![
        TypeDefinition::OwnedText,
        TypeDefinition::Record {
            identity: nominal("FirstPayload"),
            fields: vec![field("value", 0)],
        },
        TypeDefinition::Record {
            identity: nominal("SecondPayload"),
            fields: vec![field("value", 0)],
        },
        TypeDefinition::LocalShared { payload: 1 },
        TypeDefinition::LocalShared { payload: 2 },
        TypeDefinition::AtomicShared { payload: 1 },
    ];
    let c = context(types.clone());
    let foreign = context(types);
    let project = |context: &TypeContext, ty| {
        context
            .shared_payload_projection(Type::Defined(ty), Default::default())
            .unwrap()
    };
    let local = project(&c, 3);
    assert_eq!(local, project(&c, 3));
    assert_ne!(local, project(&c, 4));
    assert_ne!(local, project(&c, 5));
    assert_ne!(local, project(&foreign, 3));
    assert_eq!(local.payload().ground_type(), Type::Defined(1));
    assert_eq!(
        local.handle().shared_handle(),
        Some((
            SharedHandleFamily::LocalStrong,
            c.type_id_of(Type::Defined(1)).unwrap()
        )),
    );
    assert_eq!(
        local.payload().alternatives()[0].field_type(0),
        Some(Type::Defined(0)),
    );
    assert!(
        c.ownership_shape(Type::Defined(3), Default::default())
            .is_err()
    );
}

#[test]
fn recursive_immutable_payload_metadata_does_not_expand_strong_owner_storage() {
    let c = context(vec![
        TypeDefinition::Record {
            identity: nominal("ProjectionNode"),
            fields: vec![field("next", 1), field("text", 2)],
        },
        TypeDefinition::AtomicShared { payload: 0 },
        TypeDefinition::OwnedText,
    ]);
    let projection = c
        .shared_payload_projection(Type::Defined(1), Default::default())
        .unwrap();
    let payload = &projection.payload().alternatives()[0];
    let next = payload.field(0).unwrap();
    assert_eq!(projection.handle(), &next);
    assert_eq!(projection.handle().leaf_count(), 1);
    assert_eq!(payload.leaf_count(), 2);
    assert_eq!(next.field_count(), 0);
    assert_eq!(payload.field_type(1), Some(Type::Defined(2)));
    assert_eq!(
        c.shared_payload_projection(next.ground_type(), Default::default())
            .unwrap(),
        projection,
    );
    assert!(c.executable_owner(Type::Defined(0)).is_err());
}

#[test]
fn numeric_atomic_cells_keep_exact_scope_scalar_and_context_identity() {
    use khan::cpu_atomic_contract::Scope;
    for scalar in [Type::I32, Type::I64, Type::Bool] {
        let types = vec![
            TypeDefinition::ProcessAtomic { scalar },
            TypeDefinition::ThreadAtomic { scalar },
            TypeDefinition::Primitive(scalar),
            TypeDefinition::AtomicShared { payload: 0 },
        ];
        let c = context(types.clone());
        let foreign = context(types);
        let cloned = c.clone();
        for (index, scope) in [(0, Scope::Process), (1, Scope::Thread)] {
            let ty = Type::Defined(index);
            let id = c.type_id(index).unwrap();
            assert_eq!(c.cpu_atomic(ty), Some((scope, scalar)));
            assert_eq!(cloned.cpu_atomic(ty), Some((scope, scalar)));
            assert_eq!(
                c.capabilities(&id).unwrap(),
                Capabilities {
                    copy: false,
                    transfer: scope == Scope::Process,
                    share: scope == Scope::Process,
                    numeric: false,
                    integer: false,
                },
            );
            let shape = c.affine_handle_shape(ty, Default::default()).unwrap();
            assert_eq!(shape.leaf_count(), 1);
            assert_eq!(shape.field_count(), 0);
            assert!(!shape.is_copy());
            assert!(shape.shared_handle().is_none());
            assert!(shape.belongs_to(&cloned));
            assert!(!shape.belongs_to(&foreign));
            assert_eq!(
                foreign.capabilities(&id),
                Err(TypeContextError::ForeignTypeId)
            );
            assert_eq!(
                foreign.canonical_hash(&id),
                Err(TypeContextError::ForeignTypeId)
            );
            assert_eq!(c.hash_of(ty), foreign.hash_of(ty));
            assert!(c.ownership_shape(ty, Default::default()).is_err());
            assert!(c.executable_owner(ty).is_err());
        }
        assert_ne!(c.hash_of(Type::Defined(0)), c.hash_of(Type::Defined(1)));
        assert_ne!(c.hash_of(Type::Defined(0)), c.hash_of(Type::Defined(3)));
        assert_ne!(c.hash_of(Type::Defined(0)), c.hash_of(scalar));
        assert_eq!(c.cpu_atomic(scalar), None);
        assert_eq!(c.cpu_atomic(Type::Defined(2)), None);
        assert_eq!(c.cpu_atomic(Type::Defined(3)), None);
        assert_eq!(c.cpu_atomic(Type::Defined(usize::MAX)), None);
        assert!(c.capabilities_of(scalar).unwrap().copy);
        assert_eq!(TypeContext::legacy().cpu_atomic(Type::Defined(0)), None);
        let opposite = context(vec![
            TypeDefinition::ThreadAtomic { scalar },
            TypeDefinition::ProcessAtomic { scalar },
        ]);
        assert_eq!(
            opposite.cpu_atomic(Type::Defined(0)),
            Some((Scope::Thread, scalar)),
        );
        assert!(!opposite.has_shared_descriptors());
        assert!(
            opposite
                .ownership_shape(Type::Defined(0), Default::default())
                .is_err()
        );
        assert!(opposite.executable_owner(Type::Defined(1)).is_err());
    }
}

#[test]
fn numeric_atomic_payloads_are_closed_scalars_not_descriptor_references() {
    for thread in [false, true] {
        for scalar in [
            Type::F32,
            Type::F64,
            Type::BufferI64,
            Type::Defined(0),
            Type::Defined(1),
            Type::Defined(usize::MAX),
        ] {
            let definition = if thread {
                TypeDefinition::ThreadAtomic { scalar }
            } else {
                TypeDefinition::ProcessAtomic { scalar }
            };
            assert_eq!(
                reject(vec![TypeDefinition::Primitive(Type::I32), definition]),
                TypeContextError::InvalidAtomicScalar { owner: 1 },
            );
        }
        for scalar in [Type::I32, Type::I64, Type::Bool] {
            let definition = if thread {
                TypeDefinition::ThreadAtomic { scalar }
            } else {
                TypeDefinition::ProcessAtomic { scalar }
            };
            assert_eq!(
                reject(vec![definition.clone(), definition]),
                TypeContextError::DuplicateAtomic { owner: 1 },
            );
        }
    }
}

#[test]
fn numeric_atomic_capabilities_meet_every_arm_and_recursive_shared_payload() {
    use khan::type_context::{InitializedPaths, PathBudget};
    for thread in [false, true] {
        for scalar in [Type::I32, Type::I64, Type::Bool] {
            let cell = if thread {
                TypeDefinition::ThreadAtomic { scalar }
            } else {
                TypeDefinition::ProcessAtomic { scalar }
            };
            let mut types = vec![
                cell,
                TypeDefinition::Primitive(Type::I64),
                TypeDefinition::Record {
                    identity: nominal("CellRecord"),
                    fields: vec![field("cell", 0), field("number", 1)],
                },
                TypeDefinition::TaggedUnion {
                    identity: nominal("CellChoice"),
                    variants: vec![
                        Variant {
                            name: "Empty".into(),
                            fields: vec![],
                        },
                        Variant {
                            name: "Full".into(),
                            fields: vec![field("payload", 2)],
                        },
                    ],
                },
                TypeDefinition::Record {
                    identity: nominal("CellEnvelope"),
                    fields: vec![field("choice", 3)],
                },
                TypeDefinition::AtomicWeak { payload: 6 },
                TypeDefinition::Record {
                    identity: nominal("RecursiveCell"),
                    fields: vec![field("cell", 0), field("next", 5)],
                },
                TypeDefinition::AtomicShared { payload: 6 },
            ];
            types.extend(shared_families(0));
            let c = context(types.clone());
            let foreign = context(types);
            for index in [0, 2, 3, 4, 5, 6, 7] {
                let caps = c.capabilities_of(Type::Defined(index)).unwrap();
                assert!(!caps.copy && !caps.numeric && !caps.integer);
                assert_eq!(caps.transfer, !thread, "index {index}");
                assert_eq!(caps.share, !thread, "index {index}");
                assert!(
                    c.ownership_shape(Type::Defined(index), Default::default())
                        .is_err()
                );
            }
            for (offset, _) in shared_families(0).iter().enumerate() {
                let caps = c.capabilities_of(Type::Defined(8 + offset)).unwrap();
                let atomic = matches!(offset, 2 | 3 | 5 | 7);
                assert!(!caps.copy && !caps.numeric && !caps.integer);
                assert_eq!(caps.transfer, atomic && !thread);
                assert_eq!(caps.share, atomic && !thread);
            }
            let record = c
                .affine_handle_shape(Type::Defined(2), Default::default())
                .unwrap();
            assert_eq!(record.leaf_count(), 1);
            assert_eq!(
                record.project(&[0]).unwrap().ground_type(),
                Type::Defined(0)
            );
            assert!(record.project(&[0, 0]).is_none());
            assert_eq!(record.field(1).unwrap().leaf_count(), 0);
            let mut budget = PathBudget::new(Default::default()).unwrap();
            let path = record.record_path(&[0], &mut budget).unwrap();
            let initialized = InitializedPaths::new(record.clone(), true, &mut budget).unwrap();
            let moved = initialized.with_path(&path, false, &mut budget).unwrap();
            assert!(!moved.is_initialized(&path, &mut budget).unwrap());
            assert!(initialized.is_initialized(&path, &mut budget).unwrap());
            let foreign_record = foreign
                .affine_handle_shape(Type::Defined(2), Default::default())
                .unwrap();
            let foreign_path = foreign_record.record_path(&[0], &mut budget).unwrap();
            assert_eq!(
                initialized.is_initialized(&foreign_path, &mut budget),
                Err(TypeContextError::ForeignTypeId),
            );
            let union = c
                .affine_union_shape(Type::Defined(3), Default::default())
                .unwrap();
            assert_eq!(union.case_count(), 2);
            assert_eq!(union.case(0).unwrap().leaf_count(), 0);
            assert!(!union.case(0).unwrap().is_copy());
            assert_eq!(union.case(1).unwrap().leaf_count(), 1);
            assert_eq!(
                union
                    .case(1)
                    .unwrap()
                    .project(&[0, 0])
                    .unwrap()
                    .ground_type(),
                Type::Defined(0),
            );
            let envelope = c
                .affine_ownership_alternatives(Type::Defined(4), Default::default())
                .unwrap();
            assert_eq!(envelope.alternative_count(), 2);
            assert_eq!(envelope.alternatives()[0].leaf_count(), 0);
            assert_eq!(envelope.alternatives()[1].leaf_count(), 1);
            let recursive = c
                .affine_handle_shape(Type::Defined(6), Default::default())
                .unwrap();
            assert_eq!(recursive.leaf_count(), 2);
            assert_eq!(recursive.field(1).unwrap().field_count(), 0);
            let projection = c
                .shared_payload_projection(Type::Defined(7), Default::default())
                .unwrap();
            assert_eq!(projection.handle().leaf_count(), 1);
            assert_eq!(projection.payload().alternatives()[0].leaf_count(), 2);
            // AtomicUnwrap extracts the cell owner, never its scalar value.
            let unwrap = c
                .affine_union_shape(Type::Defined(15), Default::default())
                .unwrap();
            assert_eq!(
                unwrap.case(0).unwrap().field_type(0),
                Some(Type::Defined(0))
            );
            assert_eq!(unwrap.case(0).unwrap().leaf_count(), 1);
        }
    }
}

#[test]
fn numeric_atomic_hashes_distinguish_scalars_scopes_bodies_and_argument_order() {
    let mut hashes = Vec::new();
    for scalar in [Type::I32, Type::I64, Type::Bool] {
        for cell in [
            TypeDefinition::ProcessAtomic { scalar },
            TypeDefinition::ThreadAtomic { scalar },
        ] {
            let c = context(vec![cell]);
            let hash = c.hash_of(Type::Defined(0)).unwrap();
            assert!(!hashes.contains(&hash));
            hashes.push(hash);
        }
    }
    let first = context(vec![
        TypeDefinition::ProcessAtomic { scalar: Type::I32 },
        TypeDefinition::ThreadAtomic { scalar: Type::Bool },
        TypeDefinition::Record {
            identity: NominalIdentity {
                arguments: vec![0, 1],
                ..nominal("CellNode")
            },
            fields: vec![field("cell", 0), field("next", 3)],
        },
        TypeDefinition::AtomicWeak { payload: 2 },
    ]);
    let reordered = context(vec![
        TypeDefinition::AtomicWeak { payload: 2 },
        TypeDefinition::ThreadAtomic { scalar: Type::Bool },
        TypeDefinition::Record {
            identity: NominalIdentity {
                arguments: vec![3, 1],
                ..nominal("CellNode")
            },
            fields: vec![field("cell", 3), field("next", 0)],
        },
        TypeDefinition::ProcessAtomic { scalar: Type::I32 },
    ]);
    assert_eq!(first, reordered);
    for (a, b) in [(0, 3), (1, 1), (2, 2), (3, 0)] {
        assert_eq!(
            first.hash_of(Type::Defined(a)),
            reordered.hash_of(Type::Defined(b))
        );
    }
    let mut extended = first.raw_table();
    extended
        .types
        .push(TypeDefinition::ProcessAtomic { scalar: Type::I64 });
    let extended = context(extended.types);
    for index in 0..first.len() {
        assert_eq!(
            first.hash_of(Type::Defined(index)),
            extended.hash_of(Type::Defined(index))
        );
    }
    for change in 0..3 {
        let mut raw = first.raw_table();
        let TypeDefinition::Record { identity, fields } = &mut raw.types[2] else {
            unreachable!()
        };
        match change {
            0 => identity.arguments.reverse(),
            1 => fields.reverse(),
            _ => fields[0].ty = 1,
        }
        let changed = context(raw.types);
        assert_ne!(first, changed);
        assert_ne!(
            first.hash_of(Type::Defined(2)),
            changed.hash_of(Type::Defined(2))
        );
        assert_ne!(
            first.hash_of(Type::Defined(3)),
            changed.hash_of(Type::Defined(3))
        );
    }
}

#[test]
fn unrelated_numeric_cells_preserve_all_existing_ground_and_shared_identities() {
    let mut raw = RawTypeTable::legacy();
    raw.types.extend([
        TypeDefinition::OwnedText,
        TypeDefinition::Record {
            identity: nominal("Unchanged"),
            fields: vec![field("number", 0), field("text", 6)],
        },
        TypeDefinition::Record {
            identity: nominal("UnchangedRecursive"),
            fields: vec![field("next", 9)],
        },
        TypeDefinition::AtomicWeak { payload: 8 },
        TypeDefinition::AtomicShared { payload: 7 },
    ]);
    let old = context(raw.types.clone());
    raw.types.extend([
        TypeDefinition::ProcessAtomic { scalar: Type::I32 },
        TypeDefinition::ThreadAtomic { scalar: Type::Bool },
    ]);
    let new = context(raw.types);
    for index in 0..old.len() {
        let a = old.type_id(index).unwrap();
        let b = new.type_id(index).unwrap();
        assert_eq!(old.canonical_hash(&a), new.canonical_hash(&b));
        assert_eq!(old.capabilities(&a), new.capabilities(&b));
    }
    assert_eq!(
        old.ownership_shape(Type::Defined(7), Default::default())
            .unwrap()
            .leaf_count(),
        new.ownership_shape(Type::Defined(7), Default::default())
            .unwrap()
            .leaf_count(),
    );
    assert_eq!(
        old.affine_handle_shape(Type::Defined(8), Default::default())
            .unwrap()
            .leaf_count(),
        new.affine_handle_shape(Type::Defined(8), Default::default())
            .unwrap()
            .leaf_count(),
    );
}

#[test]
fn numeric_atomic_validation_and_affine_expansion_reject_at_exact_bounds() {
    let raw = RawTypeTable {
        types: vec![
            TypeDefinition::ProcessAtomic { scalar: Type::I32 },
            TypeDefinition::ThreadAtomic { scalar: Type::Bool },
            TypeDefinition::Record {
                identity: nominal("BoundedCells"),
                fields: vec![field("process", 0), field("thread", 1)],
            },
            TypeDefinition::AtomicShared { payload: 2 },
        ],
    };
    let expected = context(raw.types.clone());
    for metadata in [false, true] {
        let limit_with = |amount| {
            let mut limits = TypeContextLimits::default();
            if metadata {
                limits.max_metadata_bytes = amount;
            } else {
                limits.max_work = amount;
            }
            limits
        };
        let mut low = 1;
        let mut high = if metadata {
            TypeContextLimits::default().max_metadata_bytes
        } else {
            TypeContextLimits::default().max_work
        };
        while low < high {
            let middle = low + (high - low) / 2;
            match TypeContext::validate(&raw, &limit_with(middle)) {
                Ok(_) => high = middle,
                Err(TypeContextError::BudgetExceeded { resource }) => {
                    assert_eq!(resource, if metadata { "metadata" } else { "work" });
                    low = middle + 1;
                }
                Err(error) => panic!("unexpected validation error: {error:?}"),
            }
        }
        assert_eq!(
            TypeContext::validate(&raw, &limit_with(low)).unwrap(),
            expected
        );
        assert_eq!(
            TypeContext::validate(&raw, &limit_with(low - 1)).unwrap_err(),
            TypeContextError::BudgetExceeded {
                resource: if metadata { "metadata" } else { "work" },
            },
        );
    }
    for limits in [
        OwnershipShapeLimits {
            max_leaves: 1,
            ..Default::default()
        },
        OwnershipShapeLimits {
            max_depth: 1,
            ..Default::default()
        },
        OwnershipShapeLimits {
            max_nodes: 2,
            ..Default::default()
        },
        OwnershipShapeLimits {
            max_edges: 1,
            ..Default::default()
        },
    ] {
        assert!(matches!(
            expected.affine_handle_shape(Type::Defined(2), limits),
            Err(TypeContextError::BudgetExceeded { .. }),
        ));
    }
    let shape = expected
        .affine_handle_shape(Type::Defined(2), Default::default())
        .unwrap();
    assert_eq!(shape.leaf_count(), 2);
    assert!(!shape.capabilities().transfer && !shape.capabilities().share);
}

#[test]
fn numeric_atomic_descriptors_never_grant_old_source_kir_or_carrier_authority() {
    use khan::ast::ParameterMode;
    use khan::check::LanguageProfile::*;
    use khan::returned_loan_identity::{ContractError, encode};
    use khan::shared_payload_adapter::{AdapterError, adapt_many};
    let checked = khan::compile("fn main()->i64{42}").unwrap();
    let lowered = khan::kir::lower(&checked).unwrap();
    for scalar in [Type::I32, Type::I64, Type::Bool] {
        for cell in [
            TypeDefinition::ProcessAtomic { scalar },
            TypeDefinition::ThreadAtomic { scalar },
        ] {
            let mut table = checked.program().types.clone();
            table.types.extend([
                cell,
                TypeDefinition::Record {
                    identity: nominal("UnsupportedCellPayload"),
                    fields: vec![field("cell", 6)],
                },
                TypeDefinition::AtomicShared { payload: 7 },
            ]);
            let c = context(table.types.clone());
            for index in [6, 7, 8] {
                let id = c.type_id(index).unwrap();
                assert!(matches!(
                    adapt_many(&c, &[id], Default::default()),
                    Err(AdapterError::Context(
                        TypeContextError::UnsupportedSharedStorage { owner: 6 }
                    )),
                ));
            }
            for profile in [
                Legacy,
                RowEffectsExperiment0,
                AnnotatedGenericsExperiment0,
                DataTypesExperiment0,
                TextBytesExperiment0,
                ActiveVariantsExperiment0,
                TextVariantsExperiment0,
                TextViewsExperiment0,
                TextViewsVariantsExperiment0,
                ReturnedLoansExperiment0,
            ] {
                let mut ast = checked.clone().into_program();
                // Unused numeric cells alone must reject, without a shared wrapper.
                ast.types.types.push(table.types[6].clone());
                assert_eq!(
                    khan::check::check_with_profile(ast, &Default::default(), profile)
                        .unwrap_err()
                        .code,
                    "DT001",
                );
                let mut ir = lowered.clone().into_program();
                ir.types = RawTypeTable {
                    types: table.types[..8].to_vec(),
                };
                ir.profile = profile;
                assert_eq!(
                    khan::kir::verify(ir, &Default::default()).unwrap_err().code,
                    "K006",
                );
            }
            let cell_only = context(table.types[..8].to_vec());
            let integer = cell_only.primitive(Type::I64).unwrap();
            assert_eq!(
                encode(
                    &cell_only,
                    std::slice::from_ref(&integer),
                    &[ParameterMode::Copy],
                    std::slice::from_ref(&integer),
                    &[None],
                    4096,
                )
                .unwrap_err(),
                ContractError::UnsupportedFamily,
            );
            assert_eq!(
                khan::constructors::Catalogue::default()
                    .validate(&cell_only.raw_table(), &Default::default())
                    .unwrap_err()
                    .code,
                "DT001",
            );
        }
    }
}

#[test]
fn shared_catalogue_rejects_unused_numeric_atomic_metadata() {
    let limits = khan::Limits::default();
    let tokens = khan::lexer::lex("", &limits).unwrap();
    let parsed = khan::parser::parse_source(
        &tokens,
        &limits,
        khan::check::LanguageProfile::SharedOwnershipExperiment0,
    )
    .unwrap();
    for scalar in [Type::I32, Type::I64, Type::Bool] {
        for cell in [
            TypeDefinition::ProcessAtomic { scalar },
            TypeDefinition::ThreadAtomic { scalar },
        ] {
            let mut table = parsed.types.clone();
            table.types.push(cell);
            assert!(parsed.constructors.validate(&table, &limits).is_err());
        }
    }
}
