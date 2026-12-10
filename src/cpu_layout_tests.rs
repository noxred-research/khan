use super::*;
use crate::cpu_domain::CpuLimits;
use crate::type_context::{NominalIdentity, RawTypeTable, TypeContextLimits, Variant};

fn nominal(name: &str) -> NominalIdentity {
    NominalIdentity {
        source_digest: [19; 32],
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

fn domain() -> Arc<CpuDomain> {
    CpuDomain::new(CpuLimits::default()).unwrap()
}

fn table(domain: &Arc<CpuDomain>, context: &TypeContext, indices: &[usize]) -> CpuTypeTable {
    let roots: Vec<_> = indices
        .iter()
        .map(|&index| context.type_id(index).unwrap())
        .collect();
    CpuTypeTable::new(domain, context, &roots).unwrap()
}

#[test]
fn exact_identity_crosses_tables_but_never_domains_or_contexts() {
    let types = || {
        vec![
            TypeDefinition::Primitive(Type::I64),
            TypeDefinition::Record {
                identity: nominal("First"),
                fields: vec![field("n", 0)],
            },
            TypeDefinition::Record {
                identity: nominal("Second"),
                fields: vec![field("n", 0)],
            },
        ]
    };
    let other_context = context(types());
    let context = context(types());
    let other_domain = domain();
    let domain = domain();
    let first = table(&domain, &context, &[1, 0, 1, 2]);
    let second = table(&domain, &context.clone(), &[0, 1]);
    assert_eq!(first.root_count(), 4);
    assert_eq!(first.root(0), first.root(2));
    assert_eq!(first.root(0), second.root(1));
    assert_eq!(first.root(1), second.root(0));
    assert_ne!(first.root(0), first.root(3));
    assert!(first.root(4).is_none());
    let foreign_arena = table(&domain, &other_context, &[1]);
    let foreign_domain = table(&other_domain, &context, &[1]);
    assert_ne!(first.root(0), foreign_arena.root(0));
    assert_ne!(first.root(0), foreign_domain.root(0));
    let foreign = other_context.type_id(1).unwrap();
    let before = domain.snapshot().resources;
    assert!(matches!(
        CpuTypeTable::new(&domain, &context, &[context.type_id(0).unwrap(), foreign]),
        Err(CpuError::Foreign)
    ));
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn every_leaf_and_all_variant_arms_preserve_validated_capabilities() {
    let context = context(vec![
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::Primitive(Type::I32),
        TypeDefinition::Primitive(Type::Bool),
        TypeDefinition::Primitive(Type::F32),
        TypeDefinition::Primitive(Type::F64),
        TypeDefinition::Primitive(Type::BufferI64),
        TypeDefinition::OwnedText,
        TypeDefinition::OwnedBytes,
        TypeDefinition::ProcessAtomic { scalar: Type::I32 },
        TypeDefinition::ThreadAtomic { scalar: Type::Bool },
        TypeDefinition::Record {
            identity: nominal("Leaves"),
            fields: (0..9)
                .map(|index| field(&format!("f{index}"), index))
                .collect(),
        },
        TypeDefinition::TaggedUnion {
            identity: nominal("Choice"),
            variants: vec![
                Variant {
                    name: "Empty".into(),
                    fields: vec![],
                },
                Variant {
                    name: "Leaves".into(),
                    fields: vec![field("value", 10)],
                },
                Variant {
                    name: "Confined".into(),
                    fields: vec![field("cell", 9)],
                },
            ],
        },
    ]);
    let domain = domain();
    let layouts = table(&domain, &context, &[11]);
    let choice = layouts.root(0).unwrap();
    assert_eq!(choice.kind(), CpuKind::Variant);
    assert_eq!(choice.variant_count(), Some(3));
    assert_eq!(choice.field_count(Some(0)), Some(0));
    assert_eq!(choice.field_count(None), None);
    assert_eq!(choice.field_count(Some(3)), None);
    assert_eq!(choice.field(Some(0), 0), None);
    assert!(!choice.capabilities().transfer);
    assert!(!choice.capabilities().share);
    let leaves = choice.field(Some(1), 0).unwrap();
    assert_eq!(leaves.kind(), CpuKind::Record);
    assert_eq!(leaves.field_count(None), Some(9));
    assert_eq!(leaves.field_count(Some(0)), None);
    assert!(leaves.capabilities().transfer && leaves.capabilities().share);
    assert!(!leaves.capabilities().copy);
    let expected = [
        CpuKind::Scalar(Type::I64),
        CpuKind::Scalar(Type::I32),
        CpuKind::Scalar(Type::Bool),
        CpuKind::Scalar(Type::F32),
        CpuKind::Scalar(Type::F64),
        CpuKind::BufferI64,
        CpuKind::Text,
        CpuKind::Bytes,
        CpuKind::ProcessAtomic(Type::I32),
    ];
    for (index, kind) in expected.into_iter().enumerate() {
        let ty = leaves.field(None, index).unwrap();
        let id = context.type_id(index).unwrap();
        assert_eq!(ty.kind(), kind);
        assert_eq!(ty.source_type_id(), Some(&id));
        assert_eq!(ty.capabilities(), context.capabilities(&id).unwrap());
        assert_eq!(ty.variant_count(), None);
        assert_eq!(ty.field_count(None), None);
        assert_eq!(ty.shared_payload(), None);
    }
    let process = leaves.field(None, 8).unwrap();
    let thread = choice.field(Some(2), 0).unwrap();
    assert_eq!(thread.kind(), CpuKind::ThreadAtomic(Type::Bool));
    assert!(!process.capabilities().copy);
    assert!(process.capabilities().transfer && process.capabilities().share);
    assert!(!thread.capabilities().transfer && !thread.capabilities().share);
    assert!(!format!("{choice:?}").contains("Choice"));
}

#[test]
fn both_families_and_every_outcome_use_exact_recursive_payload_identity() {
    for atomic in [false, true] {
        for companion in [false, true] {
            let mut types = vec![
                TypeDefinition::Record {
                    identity: nominal("Node"),
                    fields: vec![field("value", 1), field("back", 2)],
                },
                TypeDefinition::Primitive(Type::I64),
                if atomic {
                    TypeDefinition::AtomicWeak { payload: 0 }
                } else {
                    TypeDefinition::LocalWeak { payload: 0 }
                },
                if atomic {
                    TypeDefinition::AtomicUpgrade { payload: 0 }
                } else {
                    TypeDefinition::LocalUpgrade { payload: 0 }
                },
                if atomic {
                    TypeDefinition::AtomicUnwrap { payload: 0 }
                } else {
                    TypeDefinition::LocalUnwrap { payload: 0 }
                },
            ];
            if companion {
                types.push(if atomic {
                    TypeDefinition::AtomicShared { payload: 0 }
                } else {
                    TypeDefinition::LocalShared { payload: 0 }
                });
            }
            let context = context(types);
            let domain = domain();
            let layouts = table(&domain, &context, &[0, 2, 3, 4]);
            let payload = layouts.root(0).unwrap();
            let weak = layouts.root(1).unwrap();
            let upgrade = layouts.root(2).unwrap();
            let unwrap = layouts.root(3).unwrap();
            let family = if atomic {
                CpuFamily::Atomic
            } else {
                CpuFamily::Local
            };
            assert_eq!(
                weak.kind(),
                CpuKind::Shared {
                    family,
                    strength: CpuStrength::Weak
                }
            );
            assert_eq!(weak.shared_payload(), Some(payload.clone()));
            assert_eq!(payload.field(None, 1), Some(weak));
            assert_eq!(upgrade.kind(), CpuKind::Upgrade { family });
            assert_eq!(unwrap.kind(), CpuKind::Unwrap { family });
            assert_eq!(upgrade.variant_count(), Some(2));
            assert_eq!(upgrade.field_count(Some(0)), Some(1));
            assert_eq!(upgrade.field_count(Some(1)), Some(0));
            assert_eq!(unwrap.field_count(Some(0)), Some(1));
            assert_eq!(unwrap.field_count(Some(1)), Some(1));
            assert_eq!(unwrap.field(Some(0), 0), Some(payload.clone()));
            let strong = upgrade.field(Some(0), 0).unwrap();
            assert_eq!(strong, unwrap.field(Some(1), 0).unwrap());
            assert_eq!(
                strong.kind(),
                CpuKind::Shared {
                    family,
                    strength: CpuStrength::Strong
                }
            );
            assert_eq!(strong.shared_payload(), Some(payload));
            assert_eq!(strong.capabilities(), upgrade.capabilities());
            assert_eq!(strong.capabilities().transfer, atomic);
            assert_eq!(strong.capabilities().share, atomic);
            if companion {
                let real = table(&domain, &context, &[5]).root(0).unwrap();
                assert_eq!(strong, real);
                assert_eq!(strong.source_type_id(), Some(&context.type_id(5).unwrap()));
            } else {
                assert_eq!(strong.source_type_id(), None);
                let independent = table(&domain, &context, &[4]);
                assert_eq!(
                    strong,
                    independent.root(0).unwrap().field(Some(1), 0).unwrap()
                );
            }
        }
    }
}

#[test]
fn atomic_wrappers_never_hide_thread_or_local_payload_capabilities() {
    for leaf in [
        TypeDefinition::ThreadAtomic { scalar: Type::I64 },
        TypeDefinition::LocalWeak { payload: 1 },
    ] {
        let context = context(vec![
            leaf,
            TypeDefinition::Primitive(Type::I64),
            TypeDefinition::AtomicWeak { payload: 0 },
            TypeDefinition::AtomicUpgrade { payload: 0 },
            TypeDefinition::AtomicUnwrap { payload: 0 },
        ]);
        let domain = domain();
        let layouts = table(&domain, &context, &[2, 3, 4]);
        for ordinal in 0..3 {
            let ty = layouts.root(ordinal).unwrap();
            assert!(!ty.capabilities().transfer && !ty.capabilities().share);
        }
        let synthetic = layouts.root(1).unwrap().field(Some(0), 0).unwrap();
        assert!(!synthetic.capabilities().transfer && !synthetic.capabilities().share);
        assert_eq!(synthetic.source_type_id(), None);
    }
}

#[test]
fn retained_capacity_and_last_pin_restore_every_live_resource() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<CpuTypeTable>();
    send_sync::<CpuType>();
    let domain = domain();
    let baseline = domain.snapshot().resources;
    let context = context(vec![
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::Record {
            identity: nominal("Owner"),
            fields: vec![field("n", 0)],
        },
    ]);
    let id = context.type_id(1).unwrap();
    let layouts = CpuTypeTable::new(&domain, &context, std::slice::from_ref(&id)).unwrap();
    let ty = layouts.root(0).unwrap();
    let clone = layouts.clone();
    let held = domain.snapshot().resources;
    let alias = ty.clone();
    assert_eq!(domain.snapshot().resources, held);
    drop(context);
    drop(layouts);
    drop(clone);
    drop(ty);
    assert_eq!(domain.snapshot().resources, held);
    let alias = std::thread::spawn(move || {
        assert_eq!(alias.source_type_id(), Some(&id));
        assert_eq!(
            alias.field(None, 0).unwrap().kind(),
            CpuKind::Scalar(Type::I64)
        );
        alias
    })
    .join()
    .unwrap();
    drop(alias);
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn empty_roots_and_tiny_tables_do_not_reserve_blanket_metadata() {
    let domain = CpuDomain::new(CpuLimits {
        jobs: 0,
        scopes: 0,
        threads: 0,
        metadata_bytes: 16 * 1024,
        ..CpuLimits::default()
    })
    .unwrap();
    let baseline = domain.snapshot().resources;
    let context = context(vec![TypeDefinition::Primitive(Type::I64)]);
    let empty = table(&domain, &context, &[]);
    assert_eq!(empty.root_count(), 0);
    assert!(empty.root(0).is_none());
    drop(empty);
    let scalar = table(&domain, &context, &[0]);
    assert_eq!(scalar.root(0).unwrap().kind(), CpuKind::Scalar(Type::I64));
    drop(scalar);
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn failure_releases_temporary_capacity_but_never_refunds_cumulative_work() {
    let context = context(vec![
        TypeDefinition::Primitive(Type::I64),
        TypeDefinition::Record {
            identity: nominal("Wide"),
            fields: (0..24)
                .map(|index| field(&format!("n{index}"), 0))
                .collect(),
        },
    ]);
    let domain = domain();
    let baseline = domain.snapshot().resources;
    let mut failures = 0;
    let mut successes = 0;
    for headroom in [0, 256, 512, 1024, 2048, 4096, 8192] {
        let pressure = domain
            .reserve(Resources {
                metadata_bytes: domain.limits().metadata_bytes - baseline.metadata_bytes - headroom,
                ..Resources::default()
            })
            .unwrap();
        let before = domain.snapshot();
        match CpuTypeTable::new(&domain, &context, &[context.type_id(1).unwrap()]) {
            Ok(layouts) => {
                successes += 1;
                assert_eq!(layouts.root(0).unwrap().field_count(None), Some(24));
                drop(layouts);
            }
            Err(CpuError::Quota(_)) => failures += 1,
            Err(error) => panic!("unexpected admission error: {error}"),
        }
        assert_eq!(domain.snapshot().resources, before.resources);
        assert!(domain.snapshot().work > before.work);
        drop(pressure);
        assert_eq!(domain.snapshot().resources, baseline);
    }
    assert!(failures > 0 && successes > 0);
    let low_work = CpuDomain::new(CpuLimits {
        work: 1,
        ..CpuLimits::default()
    })
    .unwrap();
    let before = low_work.snapshot().resources;
    assert!(matches!(
        CpuTypeTable::new(&low_work, &context, &[context.type_id(1).unwrap()]),
        Err(CpuError::Quota("work"))
    ));
    assert_eq!(low_work.snapshot().resources, before);
    assert_eq!(low_work.snapshot().work, 1);
}

#[test]
fn repeated_roots_and_empty_arms_consume_work_and_respect_hard_root_limit() {
    let context = context(vec![TypeDefinition::TaggedUnion {
        identity: nominal("EmptyArms"),
        variants: (0..128)
            .map(|index| Variant {
                name: format!("Arm{index}"),
                fields: vec![],
            })
            .collect(),
    }]);
    let domain = domain();
    let before = domain.snapshot().work;
    let layouts = table(&domain, &context, &[0, 0, 0]);
    assert_eq!(layouts.root(0), layouts.root(2));
    assert_eq!(layouts.root(0).unwrap().variant_count(), Some(128));
    assert!(domain.snapshot().work - before >= 128 + 3);
    let too_many = vec![context.type_id(0).unwrap(); MAX_NODES + 1];
    let resources = domain.snapshot().resources;
    assert!(matches!(
        CpuTypeTable::new(&domain, &context, &too_many),
        Err(CpuError::Quota("CPU layout roots"))
    ));
    assert_eq!(domain.snapshot().resources, resources);
}

#[test]
fn checked_imported_generic_arena_keeps_nominal_arguments_and_exact_ids() {
    use crate::check::LanguageProfile;
    use crate::modules::{ModuleLimits, ModuleSource, compile_package};
    let sources = [
        ModuleSource { id: "a".into(), name: "app".into(), text:
            "module app; use dep as d; fn main() effects [] {7 record.new d.Box[i64] record.new d.Box[d.Box[i64]] drop true record.new d.Box[bool] drop}".into(),
            imports: [("dep".into(), "b".into())].into_iter().collect() },
        ModuleSource { id: "b".into(), name: "dep".into(), text:
            "module dep; pub record Box generic [T] where [T Copy] {pub value T}".into(), imports: Default::default() },
    ];
    let package = compile_package(
        "a",
        &sources,
        &ModuleLimits {
            language_profile: LanguageProfile::DataTypesExperiment0,
            ..Default::default()
        },
    )
    .unwrap();
    let context = package.program().type_context();
    let mut roots = Vec::new();
    for (index, definition) in package.program().program().types.types.iter().enumerate() {
        if matches!(definition, TypeDefinition::Record { identity, .. } if identity.declaration == "Box")
        {
            roots.push(context.type_id(index).unwrap());
        }
    }
    assert_eq!(roots.len(), 3);
    let domain = domain();
    let first = CpuTypeTable::new(&domain, context, &roots).unwrap();
    let second = CpuTypeTable::new(&domain, context, &roots).unwrap();
    for (ordinal, id) in roots.iter().enumerate() {
        let ty = first.root(ordinal).unwrap();
        assert_eq!(ty, second.root(ordinal).unwrap());
        assert_eq!(ty.source_type_id(), Some(id));
        assert_eq!(ty.field_count(None), Some(1));
        for other in 0..ordinal {
            assert_ne!(first.root(other), Some(ty.clone()));
        }
    }
    drop(package);
    assert!(first.root(0).unwrap().field(None, 0).is_some());
}

#[test]
fn unrelated_arena_descriptors_are_not_copied_or_traversed() {
    let small = context(vec![TypeDefinition::Primitive(Type::I64)]);
    let mut types = vec![TypeDefinition::Primitive(Type::I64)];
    for index in 0..256 {
        types.push(TypeDefinition::Record {
            identity: nominal(&format!("Unused{index}")),
            fields: vec![],
        });
    }
    let large = context(types);
    let first_domain = domain();
    let second_domain = domain();
    let first_before = first_domain.snapshot();
    let second_before = second_domain.snapshot();
    let first = table(&first_domain, &small, &[0]);
    let second = table(&second_domain, &large, &[0]);
    assert_eq!(
        first_domain.snapshot().resources.metadata_bytes - first_before.resources.metadata_bytes,
        second_domain.snapshot().resources.metadata_bytes - second_before.resources.metadata_bytes
    );
    assert_eq!(
        first_domain.snapshot().work - first_before.work,
        second_domain.snapshot().work - second_before.work
    );
    assert_ne!(first.root(0), second.root(0));
}

#[test]
fn normalized_strong_identity_still_requires_exact_family_arena_and_domain() {
    let types = || {
        vec![
            TypeDefinition::Primitive(Type::I64),
            TypeDefinition::LocalUpgrade { payload: 0 },
            TypeDefinition::AtomicUpgrade { payload: 0 },
            TypeDefinition::LocalShared { payload: 0 },
            TypeDefinition::AtomicShared { payload: 0 },
        ]
    };
    let other_context = context(types());
    let context = context(types());
    let other_domain = domain();
    let domain = domain();
    let outcomes = table(&domain, &context, &[1, 2]);
    let real = table(&domain, &context, &[3, 4]);
    let foreign_context = table(&domain, &other_context, &[1, 2]);
    let foreign_domain = table(&other_domain, &context, &[1, 2]);
    let local = outcomes.root(0).unwrap().field(Some(0), 0).unwrap();
    let atomic = outcomes.root(1).unwrap().field(Some(0), 0).unwrap();
    assert_ne!(local, atomic);
    assert_eq!(Some(local.clone()), real.root(0));
    assert_eq!(Some(atomic.clone()), real.root(1));
    for (ordinal, ty) in [local, atomic].into_iter().enumerate() {
        assert_ne!(
            ty,
            foreign_context
                .root(ordinal)
                .unwrap()
                .field(Some(0), 0)
                .unwrap()
        );
        assert_ne!(
            ty,
            foreign_domain
                .root(ordinal)
                .unwrap()
                .field(Some(0), 0)
                .unwrap()
        );
        assert_eq!(
            ty.shared_payload().unwrap().kind(),
            CpuKind::Scalar(Type::I64)
        );
    }
}

#[test]
fn valid_variant_closure_admits_within_live_and_peak_metadata_ceiling() {
    let mut types = Vec::new();
    for index in 0..512 {
        types.push(TypeDefinition::Record {
            identity: nominal(&format!("Empty{index}")),
            fields: vec![],
        });
    }
    let variants = (0..1280)
        .map(|index| Variant {
            name: format!("Arm{index}"),
            fields: if index < 512 {
                vec![field("value", index)]
            } else {
                vec![]
            },
        })
        .collect();
    types.push(TypeDefinition::TaggedUnion {
        identity: nominal("Wide"),
        variants,
    });
    let context = context(types);
    let domain = CpuDomain::new(CpuLimits {
        metadata_bytes: MAX_BYTES,
        ..CpuLimits::default()
    })
    .unwrap();
    let baseline = domain.snapshot().resources;
    let layouts = table(&domain, &context, &[512]);
    let root = layouts.root(0).unwrap();
    assert_eq!(root.variant_count(), Some(1280));
    assert_eq!(root.field_count(Some(0)), Some(1));
    assert_eq!(root.field_count(Some(1279)), Some(0));
    assert_eq!(
        root.field(Some(0), 0).unwrap().source_type_id(),
        Some(&context.type_id(0).unwrap())
    );
    assert!(root.capabilities().copy);
    drop(root);
    drop(layouts);
    assert_eq!(domain.snapshot().resources, baseline);
}
