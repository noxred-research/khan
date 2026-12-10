use super::*;
use crate::cpu_domain::CpuLimits;
use crate::cpu_layout::CpuTypeTable;
use crate::type_context::{
    Field, NominalIdentity, RawTypeTable, TypeContext, TypeContextLimits, TypeDefinition, Variant,
};

fn nominal(name: &str) -> NominalIdentity {
    NominalIdentity {
        source_digest: [61; 32],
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
fn arm(name: &str, fields: Vec<Field>) -> Variant {
    Variant {
        name: name.into(),
        fields,
    }
}
fn fixture(domain: &Arc<CpuDomain>) -> CpuTypeTable {
    let context = TypeContext::validate(
        &RawTypeTable {
            types: vec![
                TypeDefinition::Primitive(Type::I64), // 0
                TypeDefinition::Primitive(Type::I32),
                TypeDefinition::Primitive(Type::Bool),
                TypeDefinition::Primitive(Type::F32),
                TypeDefinition::Primitive(Type::F64),
                TypeDefinition::OwnedText, // 5
                TypeDefinition::OwnedBytes,
                TypeDefinition::Primitive(Type::BufferI64),
                TypeDefinition::ProcessAtomic { scalar: Type::I32 },
                TypeDefinition::ProcessAtomic { scalar: Type::I64 },
                TypeDefinition::ProcessAtomic { scalar: Type::Bool }, // 10
                TypeDefinition::ThreadAtomic { scalar: Type::I64 },
                TypeDefinition::ThreadAtomic { scalar: Type::Bool },
                TypeDefinition::Record {
                    identity: nominal("NativeRecord"),
                    fields: vec![field("text", 5), field("buffer", 7), field("cell", 9)],
                },
                TypeDefinition::TaggedUnion {
                    identity: nominal("NativeChoice"),
                    variants: vec![
                        arm("Empty", vec![]),
                        arm("Record", vec![field("record", 13)]),
                        arm("Text", vec![field("text", 5)]),
                    ],
                },
                TypeDefinition::Record {
                    identity: nominal("LocalRecord"),
                    fields: vec![field("native", 13), field("cell", 11)],
                }, // 15
                TypeDefinition::TaggedUnion {
                    identity: nominal("LocalChoice"),
                    variants: vec![arm("Empty", vec![]), arm("Local", vec![field("local", 15)])],
                },
                TypeDefinition::AtomicShared { payload: 13 },
                TypeDefinition::AtomicWeak { payload: 13 },
                TypeDefinition::AtomicUpgrade { payload: 13 },
                TypeDefinition::AtomicUnwrap { payload: 13 }, // 20
                TypeDefinition::LocalShared { payload: 15 },
                TypeDefinition::LocalWeak { payload: 15 },
                TypeDefinition::LocalUpgrade { payload: 15 },
                TypeDefinition::LocalUnwrap { payload: 15 },
                TypeDefinition::AtomicShared { payload: 15 }, // 25
                TypeDefinition::AtomicWeak { payload: 15 },
                TypeDefinition::AtomicUpgrade { payload: 15 },
                TypeDefinition::AtomicUnwrap { payload: 15 },
                TypeDefinition::Record {
                    identity: nominal("EmptyRecord"),
                    fields: vec![],
                },
                TypeDefinition::Record {
                    identity: nominal("Pair"),
                    fields: vec![field("left", 13), field("right", 13)],
                }, // 30
                TypeDefinition::ThreadAtomic { scalar: Type::I32 },
                TypeDefinition::TaggedUnion {
                    identity: nominal("NativeChain"),
                    variants: vec![arm("End", vec![]), arm("Next", vec![field("next", 33)])],
                },
                TypeDefinition::AtomicShared { payload: 32 },
                TypeDefinition::AtomicWeak { payload: 32 },
                TypeDefinition::TaggedUnion {
                    identity: nominal("LocalChain"),
                    variants: vec![arm("End", vec![]), arm("Next", vec![field("next", 36)])],
                }, // 35
                TypeDefinition::LocalShared { payload: 35 },
                TypeDefinition::LocalWeak { payload: 35 },
                TypeDefinition::Record {
                    identity: nominal("ChoiceSlot"),
                    fields: vec![field("choice", 14)],
                },
            ],
        },
        &TypeContextLimits::default(),
    )
    .unwrap();
    let roots: Vec<_> = (0..39)
        .map(|index| context.type_id(index).unwrap())
        .collect();
    CpuTypeTable::new(domain, &context, &roots).unwrap()
}
fn domain() -> Arc<CpuDomain> {
    CpuDomain::new(CpuLimits::default()).unwrap()
}
fn ty(table: &CpuTypeTable, index: usize) -> CpuType {
    table.root(index).unwrap()
}
fn path(ordinal: usize) -> CpuPathElement {
    CpuPathElement::Field {
        variant: None,
        ordinal,
    }
}
fn record(domain: &Arc<CpuDomain>, table: &CpuTypeTable, text: &str) -> CpuValue {
    CpuValue::record(
        ty(table, 13),
        vec![
            CpuValue::text(ty(table, 5), CpuText::new(domain, text.into()).unwrap()).unwrap(),
            CpuValue::buffer(ty(table, 7), CpuBuffer::new(domain, vec![7, 11]).unwrap()).unwrap(),
            CpuValue::process_i64(ty(table, 9), CpuAtomicCell::new(domain, 19).unwrap())
                .map_err(|r| r.error)
                .unwrap(),
        ],
    )
    .unwrap()
}
fn local_record(domain: &Arc<CpuDomain>, table: &CpuTypeTable) -> CpuLocalValue {
    CpuLocalValue::record(
        ty(table, 15),
        vec![
            CpuLocalValue::from_native(record(domain, table, "native")),
            CpuLocalValue::thread_i64(ty(table, 11), CpuThreadAtomicCell::new(domain, 23).unwrap())
                .map_err(|r| r.error)
                .unwrap(),
        ],
    )
    .unwrap()
}

#[test]
fn original_leaf_allocations_survive_native_and_confined_moves() {
    fn native<T: Send + Sync>() {}
    native::<CpuValue>();
    native::<CpuValueLease<'static>>();
    let domain = domain();
    let table = fixture(&domain);
    let before = domain.snapshot().resources;
    let mut text = String::with_capacity(127);
    text.push_str("original\0text");
    let address = text.as_ptr() as usize;
    let owner = CpuText::new(&domain, text).unwrap();
    let root = owner.root_id();
    let value = CpuValue::text(ty(&table, 5), owner).unwrap();
    let local = CpuLocalValue::from_native(value);
    assert_eq!(local.root_id(), Some(root));
    let native = local.into_native().unwrap();
    let lease = native.read().lease(&[]).unwrap();
    assert_eq!(lease.text().unwrap().as_ptr() as usize, address);
    assert_eq!(lease.text().unwrap(), "original\0text");
    drop(lease);
    drop(native);
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn exact_leaf_kinds_and_domains_return_unchanged_rejected_owners() {
    let domain = domain();
    let table = fixture(&domain);
    for (index, value) in [
        (0, ScalarValue::I64(5)),
        (1, ScalarValue::I32(6)),
        (2, ScalarValue::Bool(true)),
        (3, ScalarValue::F32(1.25)),
        (4, ScalarValue::F64(2.5)),
    ] {
        assert_eq!(
            CpuValue::scalar(ty(&table, index), value)
                .unwrap()
                .read()
                .scalar()
                .unwrap(),
            value
        );
    }
    assert_eq!(
        CpuValue::scalar(ty(&table, 0), ScalarValue::Bool(false))
            .unwrap_err()
            .input,
        ScalarValue::Bool(false)
    );
    assert!(CpuValue::scalar(ty(&table, 0), ScalarValue::Unit).is_err());
    let bytes = CpuBytes::new(&domain, vec![0, 255, 1]).unwrap();
    let root = bytes.root_id();
    let rejected = CpuValue::bytes(ty(&table, 5), bytes).unwrap_err();
    assert_eq!(rejected.input.root_id(), root);
    let bytes = CpuValue::bytes(ty(&table, 6), rejected.input).unwrap();
    assert_eq!(
        bytes.read().lease(&[]).unwrap().bytes().unwrap(),
        &[0, 255, 1]
    );
    let foreign = CpuDomain::new(CpuLimits::default()).unwrap();
    let owner = CpuBuffer::new(&foreign, vec![31]).unwrap();
    let root = owner.root_id();
    let rejected = CpuValue::buffer(ty(&table, 7), owner).unwrap_err();
    assert!(matches!(rejected.error, CpuError::Foreign));
    assert_eq!(rejected.input.root_id(), root);
    let inactive = CpuValue::variant(ty(&table, 16), 0, vec![]).unwrap_err();
    assert!(inactive.input.is_empty());
    assert!(CpuLocalValue::variant(ty(&table, 16), 0, vec![]).is_ok());
    let empty = CpuValue::record(ty(&table, 29), vec![]).unwrap();
    assert!(empty.root_id().is_some());
    assert!(empty.check_complete().is_ok());
}

#[test]
fn take_reinitialize_and_whole_extraction_preserve_actual_missing_slots() {
    let domain = domain();
    let table = fixture(&domain);
    let before = domain.snapshot().resources;
    let value = record(&domain, &table, "kept");
    let aggregate_root = value.root_id();
    let child = value.take_field(None, 0).unwrap();
    let child_root = child.root_id();
    assert!(!value.is_initialized(None, 0).unwrap());
    assert!(value.is_initialized(None, 1).unwrap());
    assert!(value.check_complete().is_err());
    assert!(value.take_field(None, 0).is_err());
    assert!(value.take_fields().is_err());
    let rejected = CpuAtomicStrong::new(value).unwrap_err();
    assert_eq!(rejected.input.root_id(), aggregate_root);
    assert!(!rejected.input.is_initialized(None, 0).unwrap());
    let value = rejected.input;
    assert!(value.replace_field(None, 0, child).unwrap().is_none());
    assert!(value.check_movable().is_ok());
    let replacement =
        CpuValue::text(ty(&table, 5), CpuText::new(&domain, "new".into()).unwrap()).unwrap();
    let old = value.replace_field(None, 0, replacement).unwrap().unwrap();
    assert_eq!(old.root_id(), child_root);
    assert_eq!(old.read().lease(&[]).unwrap().text().unwrap(), "kept");
    let fields = value.take_fields().unwrap();
    assert_eq!(fields.len(), 3);
    assert!((0..3).all(|ordinal| !value.is_initialized(None, ordinal).unwrap()));
    assert_eq!(value.root_id(), aggregate_root);
    let rebuilt = CpuValue::record(ty(&table, 13), fields).unwrap();
    assert!(rebuilt.check_complete().is_ok());
    drop(rebuilt);
    drop(old);
    drop(value);
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn variant_replacement_commits_new_tag_and_returns_exact_failed_input() {
    let domain = domain();
    let table = fixture(&domain);
    let value = CpuValue::variant(ty(&table, 14), 0, vec![]).unwrap();
    let root = value.root_id();
    let text = CpuValue::text(
        ty(&table, 5),
        CpuText::new(&domain, "tag two".into()).unwrap(),
    )
    .unwrap();
    let text_root = text.root_id();
    value.replace_variant(2, vec![text]).unwrap();
    assert_eq!(value.active_tag().unwrap(), Some(2));
    assert_eq!(value.root_id(), root);
    let projected = value
        .read()
        .lease(&[CpuPathElement::Field {
            variant: Some(2),
            ordinal: 0,
        }])
        .unwrap();
    assert_eq!(projected.root_id(), text_root);
    let incoming = vec![record(&domain, &table, "staged")];
    let address = incoming.as_ptr();
    let incoming_root = incoming[0].root_id();
    let rejected = value.replace_variant(1, incoming).unwrap_err();
    assert_eq!(rejected.input.as_ptr(), address);
    assert_eq!(rejected.input[0].root_id(), incoming_root);
    assert_eq!(value.active_tag().unwrap(), Some(2));
    drop(projected);
    value.replace_variant(1, rejected.input).unwrap();
    assert!(
        value
            .read()
            .lease(&[CpuPathElement::Field {
                variant: Some(2),
                ordinal: 0
            }])
            .is_err()
    );
    let exclusive = value.lease(CpuPermission::Write, &[]).unwrap();
    exclusive.replace_variant(0, vec![]).unwrap();
    assert_eq!(exclusive.active_tag().unwrap(), Some(0));
    assert!(exclusive.is_initialized(Some(1), 0).is_err());
    drop(exclusive);
    assert_eq!(value.active_tag().unwrap(), Some(0));
    assert!(value.check_complete().is_ok());
}

#[test]
fn disjoint_nested_tickets_and_children_outlive_parent_ticket() {
    let domain = domain();
    let table = fixture(&domain);
    let pair = CpuValue::record(
        ty(&table, 30),
        vec![
            record(&domain, &table, "left"),
            record(&domain, &table, "right"),
        ],
    )
    .unwrap();
    let left = pair
        .lease(CpuPermission::Write, &[path(0), path(1)])
        .unwrap();
    let right = pair
        .lease(CpuPermission::Write, &[path(1), path(1)])
        .unwrap();
    let left_text = pair.read().lease(&[path(0), path(0)]).unwrap();
    left.buffer_set(0, 41).unwrap();
    right.buffer_set(1, 43).unwrap();
    assert_eq!(left_text.text().unwrap(), "left");
    assert!(pair.take_field(None, 0).is_err());
    assert!(
        pair.lease(CpuPermission::Read, &[path(0), path(1)])
            .is_err()
    );
    drop(left_text);
    drop(left);
    drop(right);
    let parent = pair.lease(CpuPermission::Write, &[path(0)]).unwrap();
    let child = parent.project(CpuPermission::Write, &[path(1)]).unwrap();
    let sibling = parent.project(CpuPermission::Read, &[path(0)]).unwrap();
    let taken = parent.take_field(None, 2).unwrap();
    assert!(parent.take_field(None, 1).is_err());
    assert!(parent.replace_field(None, 2, taken).unwrap().is_none());
    drop(parent);
    child.buffer_set(0, 47).unwrap();
    assert_eq!(child.buffer_get(0).unwrap(), 47);
    assert_eq!(sibling.text().unwrap(), "left");
    assert!(pair.take_field(None, 0).is_err());
    drop(child);
    drop(sibling);
    assert!(pair.take_field(None, 0).unwrap().check_complete().is_ok());
}

#[test]
fn read_facade_never_grants_buffer_write_but_atomic_read_ticket_mutates_on_threads() {
    let domain = domain();
    let table = fixture(&domain);
    let value = record(&domain, &table, "read");
    let buffer = value.read().lease(&[path(1)]).unwrap();
    assert!(buffer.buffer_set(0, 0).is_err());
    assert!(buffer.reborrow(CpuPermission::Write).is_err());
    assert_eq!(buffer.buffer_get(0).unwrap(), 7);
    let atomic = value.read().lease(&[path(2)]).unwrap();
    atomic
        .atomic_store(ScalarValue::I64(0), Order::SeqCst)
        .unwrap();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            let atomic = &atomic;
            scope.spawn(move || {
                for _ in 0..40 {
                    atomic
                        .atomic_fetch_add(ScalarValue::I64(1), Order::SeqCst)
                        .unwrap();
                }
            });
        }
    });
    assert_eq!(
        atomic.atomic_load(Order::SeqCst).unwrap(),
        ScalarValue::I64(160)
    );
    assert_eq!(
        atomic
            .atomic_compare_exchange(
                ScalarValue::I64(160),
                ScalarValue::I64(161),
                Order::SeqCst,
                Order::SeqCst
            )
            .unwrap(),
        (ScalarValue::I64(160), true)
    );
    assert!(
        atomic
            .atomic_fetch_div(ScalarValue::I64(0), Order::SeqCst)
            .is_err()
    );
    assert_eq!(
        atomic.atomic_load(Order::SeqCst).unwrap(),
        ScalarValue::I64(161)
    );
    assert!(value.take_field(None, 2).is_err());
}

#[test]
fn confined_parent_projects_original_native_subtree_to_real_thread() {
    let domain = domain();
    let table = fixture(&domain);
    let before = domain.snapshot().resources;
    let value = local_record(&domain, &table);
    assert_eq!(
        value.read().thread_load(&[path(1)], Order::SeqCst).unwrap(),
        ScalarValue::I64(23)
    );
    value
        .read()
        .thread_store(&[path(1)], ScalarValue::I64(29), Order::SeqCst)
        .unwrap();
    let native = value.read().lease(&[path(0)]).unwrap();
    let root = native.root_id();
    let cell = native.project(CpuPermission::Read, &[path(2)]).unwrap();
    let text = native.project(CpuPermission::Read, &[path(0)]).unwrap();
    drop(native);
    std::thread::scope(|scope| {
        scope
            .spawn(move || {
                assert_eq!(text.text().unwrap(), "native");
                cell.atomic_store(ScalarValue::I64(101), Order::SeqCst)
                    .unwrap();
            })
            .join()
            .unwrap();
    });
    assert_eq!(
        value.read().thread_load(&[path(1)], Order::SeqCst).unwrap(),
        ScalarValue::I64(29)
    );
    let child = value.take_field(None, 0).unwrap();
    assert_eq!(child.root_id(), root);
    let native = child.into_native().unwrap();
    assert_eq!(
        native
            .read()
            .lease(&[path(2)])
            .unwrap()
            .atomic_load(Order::SeqCst)
            .unwrap(),
        ScalarValue::I64(101)
    );
    assert!(value.read().lease(&[path(1)]).is_err());
    drop(native);
    drop(value);
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn every_family_and_intrinsic_outcome_uses_real_active_fields() {
    let domain = domain();
    let table = fixture(&domain);
    let before = domain.snapshot().resources;
    {
        let strong = CpuAtomicStrong::new(record(&domain, &table, "shared")).unwrap();
        let edge = CpuValue::atomic_strong(ty(&table, 17), strong).unwrap();
        let present = CpuValue::variant(ty(&table, 19), 0, vec![edge]).unwrap();
        let read = present
            .read()
            .lease(&[
                CpuPathElement::Field {
                    variant: Some(0),
                    ordinal: 0,
                },
                CpuPathElement::SharedPayload,
                path(0),
            ])
            .unwrap();
        assert_eq!(read.text().unwrap(), "shared");
        assert!(
            present
                .lease(
                    CpuPermission::Write,
                    &[
                        CpuPathElement::Field {
                            variant: Some(0),
                            ordinal: 0
                        },
                        CpuPathElement::SharedPayload
                    ]
                )
                .is_err()
        );
        assert!(present.take_field(Some(0), 0).is_err());
        let absent = CpuValue::variant(ty(&table, 19), 1, vec![]).unwrap();
        assert!(absent.check_complete().is_ok());
        let extracted = CpuValue::variant(
            ty(&table, 20),
            0,
            vec![record(&domain, &table, "extracted")],
        )
        .unwrap();
        assert!(extracted.check_complete().is_ok());
        let shared = CpuAtomicStrong::new(record(&domain, &table, "still")).unwrap();
        let still = CpuValue::variant(
            ty(&table, 20),
            1,
            vec![CpuValue::atomic_strong(ty(&table, 17), shared).unwrap()],
        )
        .unwrap();
        assert!(still.check_complete().is_ok());
        let weak = CpuValue::atomic_weak(
            ty(&table, 18),
            CpuAtomicWeak::empty(ty(&table, 13)).unwrap(),
        )
        .unwrap();
        assert!(weak.read().lease(&[CpuPathElement::SharedPayload]).is_err());
    }
    for atomic in [false, true] {
        let (upgrade, unwrap) = if atomic { (27, 28) } else { (23, 24) };
        let make_edge = || {
            if atomic {
                CpuLocalValue::atomic_local_strong(
                    ty(&table, 25),
                    CpuAtomicLocalStrong::new(local_record(&domain, &table)).unwrap(),
                )
                .unwrap()
            } else {
                CpuLocalValue::local_strong(
                    ty(&table, 21),
                    CpuLocalStrong::new(local_record(&domain, &table)).unwrap(),
                )
                .unwrap()
            }
        };
        let present = CpuLocalValue::variant(ty(&table, upgrade), 0, vec![make_edge()]).unwrap();
        let projected = present
            .read()
            .lease(&[
                CpuPathElement::Field {
                    variant: Some(0),
                    ordinal: 0,
                },
                CpuPathElement::SharedPayload,
                path(0),
                path(0),
            ])
            .unwrap();
        assert_eq!(projected.text().unwrap(), "native");
        assert!(
            CpuLocalValue::variant(ty(&table, upgrade), 1, vec![])
                .unwrap()
                .check_complete()
                .is_ok()
        );
        assert!(
            CpuLocalValue::variant(ty(&table, unwrap), 0, vec![local_record(&domain, &table)])
                .unwrap()
                .check_complete()
                .is_ok()
        );
        assert!(
            CpuLocalValue::variant(ty(&table, unwrap), 1, vec![make_edge()])
                .unwrap()
                .check_complete()
                .is_ok()
        );
        let weak = if atomic {
            CpuLocalValue::atomic_local_weak(
                ty(&table, 26),
                CpuAtomicLocalWeak::empty(ty(&table, 15)).unwrap(),
            )
            .unwrap()
        } else {
            CpuLocalValue::local_weak(ty(&table, 22), CpuLocalWeak::empty(ty(&table, 15)).unwrap())
                .unwrap()
        };
        assert!(weak.check_complete().is_ok());
        assert!(weak.read().lease(&[CpuPathElement::SharedPayload]).is_err());
    }
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn metadata_failure_returns_original_field_vector_without_repair_or_new_roots() {
    let domain = domain();
    let table = fixture(&domain);
    let input = record(&domain, &table, "input").take_fields().unwrap();
    let address = input.as_ptr();
    let roots: Vec<_> = input.iter().map(CpuValue::root_id).collect();
    let before = domain.snapshot().resources;
    let remaining = CpuLimits::default().metadata_bytes - before.metadata_bytes;
    let filler = domain
        .reserve(Resources {
            metadata_bytes: remaining,
            ..Resources::default()
        })
        .unwrap();
    let rejected = CpuValue::record(ty(&table, 13), input).unwrap_err();
    assert_eq!(rejected.input.as_ptr(), address);
    assert_eq!(
        rejected
            .input
            .iter()
            .map(CpuValue::root_id)
            .collect::<Vec<_>>(),
        roots
    );
    drop(filler);
    assert_eq!(domain.snapshot().resources, before);
    let value = CpuValue::record(ty(&table, 13), rejected.input).unwrap();
    assert!(value.check_complete().is_ok());
}

#[test]
fn loan_preflight_failure_releases_partial_claims_and_preserves_owner() {
    let domain = CpuDomain::new(CpuLimits {
        loans: 1,
        ..CpuLimits::default()
    })
    .unwrap();
    let table = fixture(&domain);
    let value = record(&domain, &table, "unchanged");
    let root = value.root_id();
    assert!(value.read().lease(&[path(0)]).is_err());
    assert_eq!(domain.snapshot().resources.loans, 0);
    assert_eq!(value.root_id(), root);
    assert!(value.check_movable().is_ok());
    assert!(value.take_field(None, 0).is_ok());
}

#[test]
fn deep_native_and_confined_retirement_drains_on_small_stack() {
    let domain = domain();
    let table = fixture(&domain);
    let before = domain.snapshot().resources;
    let mut value = CpuValue::variant(ty(&table, 32), 0, vec![]).unwrap();
    for _ in 0..1000 {
        let strong = CpuAtomicStrong::new(value).unwrap();
        let edge = CpuValue::atomic_strong(ty(&table, 33), strong).unwrap();
        value = CpuValue::variant(ty(&table, 32), 1, vec![edge]).unwrap();
    }
    std::thread::Builder::new()
        .stack_size(96 * 1024)
        .spawn(move || drop(value))
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(domain.snapshot().resources, before);
    let local_domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let local_table = fixture(&local_domain);
    let local_before = local_domain.snapshot().resources;
    std::thread::Builder::new()
        .stack_size(96 * 1024)
        .spawn(move || {
            let mut value = CpuLocalValue::variant(ty(&local_table, 35), 0, vec![]).unwrap();
            for _ in 0..1000 {
                let strong = CpuLocalStrong::new(value).unwrap();
                let edge = CpuLocalValue::local_strong(ty(&local_table, 36), strong).unwrap();
                value = CpuLocalValue::variant(ty(&local_table, 35), 1, vec![edge]).unwrap();
            }
            drop(value);
            assert_eq!(local_domain.snapshot().resources, local_before);
        })
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn dropping_broad_parent_releases_every_disjoint_owner_field() {
    let domain = domain();
    let table = fixture(&domain);
    let value = record(&domain, &table, "narrow");
    let parent = value.lease(CpuPermission::Write, &[]).unwrap();
    let child = parent.project(CpuPermission::Read, &[path(0)]).unwrap();
    drop(parent);
    assert!(value.take_field(None, 0).is_err());
    let buffer = value.take_field(None, 1).unwrap();
    let buffer_root = buffer.root_id();
    assert!(value.replace_field(None, 1, buffer).unwrap().is_none());
    let buffer = value.read().lease(&[path(1)]).unwrap();
    assert_eq!(buffer.root_id(), buffer_root);
    assert_eq!(buffer.buffer_get(1).unwrap(), 11);
    assert_eq!(child.text().unwrap(), "narrow");
    drop(buffer);
    drop(child);
    assert!(value.check_movable().is_ok());
}

#[test]
fn all_numeric_leaf_sorts_keep_typed_atomic_authority() {
    let domain = domain();
    let table = fixture(&domain);
    let before = domain.snapshot().resources;
    let word = CpuValue::process_i32(ty(&table, 8), CpuAtomicCell::new(&domain, 5i32).unwrap())
        .map_err(|r| r.error)
        .unwrap();
    let flag = CpuValue::process_bool(ty(&table, 10), CpuAtomicCell::new(&domain, true).unwrap())
        .map_err(|r| r.error)
        .unwrap();
    let word_lease = word.read().lease(&[]).unwrap();
    assert_eq!(
        word_lease
            .atomic_fetch_mul(ScalarValue::I32(3), Order::SeqCst)
            .unwrap(),
        ScalarValue::I32(5)
    );
    assert_eq!(
        word_lease.atomic_load(Order::SeqCst).unwrap(),
        ScalarValue::I32(15)
    );
    assert!(
        word_lease
            .atomic_store(ScalarValue::I64(0), Order::SeqCst)
            .is_err()
    );
    let flag_lease = flag.read().lease(&[]).unwrap();
    assert!(flag_lease.atomic_fetch_not(Order::SeqCst).unwrap());
    assert_eq!(
        flag_lease
            .atomic_exchange(ScalarValue::Bool(true), Order::SeqCst)
            .unwrap(),
        ScalarValue::Bool(false)
    );
    let local_word = CpuLocalValue::thread_i32(
        ty(&table, 31),
        CpuThreadAtomicCell::new(&domain, 7i32).unwrap(),
    )
    .map_err(|r| r.error)
    .unwrap();
    let local_flag = CpuLocalValue::thread_bool(
        ty(&table, 12),
        CpuThreadAtomicCell::new(&domain, false).unwrap(),
    )
    .map_err(|r| r.error)
    .unwrap();
    local_word
        .read()
        .thread_store(&[], ScalarValue::I32(11), Order::SeqCst)
        .unwrap();
    local_flag
        .read()
        .thread_store(&[], ScalarValue::Bool(true), Order::SeqCst)
        .unwrap();
    assert_eq!(
        local_word.read().thread_load(&[], Order::SeqCst).unwrap(),
        ScalarValue::I32(11)
    );
    assert_eq!(
        local_flag.read().thread_load(&[], Order::SeqCst).unwrap(),
        ScalarValue::Bool(true)
    );
    assert!(local_word.read().lease(&[]).is_err());
    drop((word_lease, flag_lease));
    drop((word, flag, local_word, local_flag));
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn native_wrapped_local_variant_supports_whole_replacement_and_extraction() {
    let domain = domain();
    let table = fixture(&domain);
    let native = CpuValue::variant(ty(&table, 14), 0, vec![]).unwrap();
    let root = native.root_id();
    let local = CpuLocalValue::from_native(native);
    let text = CpuLocalValue::text(
        ty(&table, 5),
        CpuText::new(&domain, "wrapped".into()).unwrap(),
    )
    .unwrap();
    let text_root = text.root_id();
    local.replace_variant(2, vec![text]).unwrap();
    assert_eq!(local.root_id(), root);
    let fields = local.take_fields().unwrap();
    assert_eq!(fields[0].root_id(), text_root);
    assert!(!local.is_initialized(Some(2), 0).unwrap());
    local.replace_variant(2, fields).unwrap();
    assert_eq!(local.into_native().unwrap().active_tag().unwrap(), Some(2));
}

#[test]
fn same_nominal_variant_field_accepts_different_tag_but_rejects_partial_input() {
    let domain = domain();
    let table = fixture(&domain);
    let old = CpuValue::variant(ty(&table, 14), 0, vec![]).unwrap();
    let old_root = old.root_id();
    let owner = CpuValue::record(ty(&table, 38), vec![old]).unwrap();
    let text = CpuValue::text(
        ty(&table, 5),
        CpuText::new(&domain, "new case".into()).unwrap(),
    )
    .unwrap();
    let incoming = CpuValue::variant(ty(&table, 14), 2, vec![text]).unwrap();
    let incoming_root = incoming.root_id();
    let old = owner.replace_field(None, 0, incoming).unwrap().unwrap();
    assert_eq!(old.root_id(), old_root);
    assert_eq!(old.active_tag().unwrap(), Some(0));
    let read = owner.read().lease(&[path(0)]).unwrap();
    assert_eq!(read.root_id(), incoming_root);
    assert_eq!(read.active_tag().unwrap(), Some(2));
    drop(read);
    let partial =
        CpuValue::variant(ty(&table, 14), 1, vec![record(&domain, &table, "partial")]).unwrap();
    let removed = partial.take_field(Some(1), 0).unwrap();
    let partial_root = partial.root_id();
    let rejected = owner.replace_field(None, 0, partial).unwrap_err();
    assert_eq!(rejected.input.root_id(), partial_root);
    assert!(!rejected.input.is_initialized(Some(1), 0).unwrap());
    assert_eq!(
        owner
            .read()
            .lease(&[path(0)])
            .unwrap()
            .active_tag()
            .unwrap(),
        Some(2)
    );
    assert!(
        rejected
            .input
            .replace_field(Some(1), 0, removed)
            .unwrap()
            .is_none()
    );
}

#[test]
fn bounded_path_rejection_spends_no_claims_and_preserves_active_storage() {
    let domain = domain();
    let table = fixture(&domain);
    let value = record(&domain, &table, "bounded");
    let before = domain.snapshot().resources;
    let too_deep = vec![path(0); MAX_PATH + 1];
    assert!(value.lease(CpuPermission::Read, &too_deep).is_err());
    assert_eq!(domain.snapshot().resources, before);
    assert!(value.check_movable().is_ok());
    assert_eq!(
        value
            .take_field(None, 0)
            .unwrap()
            .read()
            .lease(&[])
            .unwrap()
            .text()
            .unwrap(),
        "bounded"
    );
}

#[test]
fn retained_strong_moves_independently_of_another_origins_payload_loan() {
    let domain = domain();
    let table = fixture(&domain);
    let before = domain.snapshot().resources;
    {
        let origin = CpuAtomicStrong::new(record(&domain, &table, "origin")).unwrap();
        let sibling = origin.retain().unwrap();
        let loan = origin.payload().unwrap().lease(&[path(0)]).unwrap();
        let moved = CpuValue::atomic_strong(ty(&table, 17), sibling).unwrap();
        assert!(moved.check_movable().is_ok());
        assert_eq!(loan.text().unwrap(), "origin");
        drop(moved);
        assert_eq!(loan.text().unwrap(), "origin");
        drop(loan);
        drop(origin.try_unwrap().unwrap());
    }
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn aggregate_move_of_shared_alias_does_not_visit_another_origins_payload() {
    let domain = domain();
    let table = fixture(&domain);
    let before = domain.snapshot().resources;
    {
        let origin = CpuAtomicStrong::new(record(&domain, &table, "original")).unwrap();
        let sibling = CpuValue::atomic_strong(ty(&table, 17), origin.retain().unwrap()).unwrap();
        let loan = origin.payload().unwrap().lease(&[path(0)]).unwrap();
        let outcome = CpuValue::variant(ty(&table, 19), 0, vec![sibling]).unwrap();
        assert!(outcome.check_movable().is_ok());
        assert_eq!(loan.text().unwrap(), "original");
        drop(outcome);
        assert_eq!(loan.text().unwrap(), "original");
        drop(loan);
        drop(origin.try_unwrap().unwrap());
    }
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn whole_record_read_blocks_an_owner_descendant_write_ticket() {
    let domain = domain();
    let table = fixture(&domain);
    let value = record(&domain, &table, "read");
    let read = value.lease(CpuPermission::Read, &[]).unwrap();
    assert!(value.lease(CpuPermission::Write, &[path(1)]).is_err());
    assert_eq!(
        read.project(CpuPermission::Read, &[path(1)])
            .unwrap()
            .buffer_get(0)
            .unwrap(),
        7
    );
}

#[test]
fn whole_record_read_reborrow_blocks_parent_descendant_write() {
    let domain = domain();
    let table = fixture(&domain);
    let value = record(&domain, &table, "narrow");
    let parent = value.lease(CpuPermission::Write, &[]).unwrap();
    let read = parent.reborrow(CpuPermission::Read).unwrap();
    assert!(parent.project(CpuPermission::Write, &[path(1)]).is_err());
    assert_eq!(
        read.project(CpuPermission::Read, &[path(1)])
            .unwrap()
            .buffer_get(1)
            .unwrap(),
        11
    );
}

#[test]
fn descendant_write_blocks_new_whole_record_read() {
    let domain = domain();
    let table = fixture(&domain);
    let value = record(&domain, &table, "write");
    let write = value.lease(CpuPermission::Write, &[path(1)]).unwrap();
    assert!(value.lease(CpuPermission::Read, &[]).is_err());
    write.buffer_set(0, 29).unwrap();
    assert_eq!(write.buffer_get(0).unwrap(), 29);
}

#[test]
fn read_derivation_releases_inherited_exclusive_ancestor_intent() {
    let domain = domain();
    let table = fixture(&domain);
    let value = CpuValue::record(
        ty(&table, 30),
        vec![
            record(&domain, &table, "left"),
            record(&domain, &table, "right"),
        ],
    )
    .unwrap();
    let parent = value.lease(CpuPermission::Write, &[path(0)]).unwrap();
    let child = parent.project(CpuPermission::Read, &[path(0)]).unwrap();
    drop(parent);
    let whole = value.lease(CpuPermission::Read, &[]).unwrap();
    assert_eq!(child.text().unwrap(), "left");
    assert_eq!(
        whole
            .project(CpuPermission::Read, &[path(1), path(0)])
            .unwrap()
            .text()
            .unwrap(),
        "right"
    );
}

#[test]
fn native_wrapper_removal_needs_no_spare_metadata_or_allocation() {
    let domain = domain();
    let table = fixture(&domain);
    let value =
        CpuLocalValue::from_native(CpuValue::scalar(ty(&table, 0), ScalarValue::I64(83)).unwrap());
    let remaining = domain.limits().metadata_bytes - domain.snapshot().resources.metadata_bytes;
    let block = domain
        .reserve(Resources {
            metadata_bytes: remaining,
            ..Resources::default()
        })
        .unwrap();
    let saturated = domain.snapshot().resources;
    let extracted = {
        let _no_alloc = crate::test_allocator::NoAlloc::new();
        value.into_native()
    };
    let value = extracted.unwrap();
    assert_eq!(domain.snapshot().resources, saturated);
    drop(block);
    assert_eq!(value.read().scalar().unwrap(), ScalarValue::I64(83));
}

fn wide_empty(domain: &Arc<CpuDomain>) -> CpuValue {
    let context = TypeContext::validate(
        &RawTypeTable {
            types: vec![
                TypeDefinition::Primitive(Type::I64),
                TypeDefinition::TaggedUnion {
                    identity: nominal("WideInactive"),
                    variants: vec![
                        arm("Empty", vec![]),
                        arm(
                            "Wide",
                            (0..1024)
                                .map(|index| field(&format!("field{index}"), 0))
                                .collect(),
                        ),
                    ],
                },
            ],
        },
        &TypeContextLimits::default(),
    )
    .unwrap();
    let table = CpuTypeTable::new(domain, &context, &[context.type_id(1).unwrap()]).unwrap();
    CpuValue::variant(table.root(0).unwrap(), 0, vec![]).unwrap()
}

#[test]
fn empty_active_case_does_not_reserve_an_inactive_traversal_frontier() {
    let domain = domain();
    let value = wide_empty(&domain);
    let root = value.root_id();
    let remaining = domain.limits().metadata_bytes - domain.snapshot().resources.metadata_bytes;
    let block = domain
        .reserve(Resources {
            metadata_bytes: remaining - 4096,
            ..Resources::default()
        })
        .unwrap();
    assert!(value.check_complete().is_ok());
    let strong = CpuAtomicStrong::new(value).unwrap();
    let value = strong.try_unwrap().unwrap();
    assert_eq!(value.root_id(), root);
    assert_eq!(value.active_tag().unwrap(), Some(0));
    drop(block);
}

#[test]
fn empty_case_extraction_ignores_inactive_field_capacity() {
    let domain = domain();
    let value = wide_empty(&domain);
    let root = value.root_id();
    let remaining = domain.limits().metadata_bytes - domain.snapshot().resources.metadata_bytes;
    let block = domain
        .reserve(Resources {
            metadata_bytes: remaining - 4096,
            ..Resources::default()
        })
        .unwrap();
    let before = domain.snapshot().resources;
    let fields = value.take_fields().unwrap();
    assert_eq!(fields.len(), 0);
    assert_eq!(value.root_id(), root);
    assert_eq!(value.active_tag().unwrap(), Some(0));
    assert_eq!(domain.snapshot().resources, before);
    drop(block);
}

#[test]
fn wrapped_native_empty_extraction_ignores_inactive_field_capacity() {
    let domain = domain();
    let value = CpuLocalValue::from_native(wide_empty(&domain));
    let root = value.root_id();
    let remaining = domain.limits().metadata_bytes - domain.snapshot().resources.metadata_bytes;
    let block = domain
        .reserve(Resources {
            metadata_bytes: remaining - 4096,
            ..Resources::default()
        })
        .unwrap();
    let before = domain.snapshot().resources;
    let fields = value.take_fields().unwrap();
    assert_eq!(fields.len(), 0);
    assert_eq!(value.root_id(), root);
    assert_eq!(value.active_tag().unwrap(), Some(0));
    assert_eq!(domain.snapshot().resources, before);
    drop(block);
}

#[test]
fn partial_native_wrapper_roundtrip_preserves_roots_without_allocation() {
    let domain = domain();
    let table = fixture(&domain);
    let before = domain.snapshot().resources;
    let value = record(&domain, &table, "partial");
    let root = value.root_id();
    let text = value.take_field(None, 0).unwrap();
    let value = {
        let _no_alloc = crate::test_allocator::NoAlloc::new();
        CpuLocalValue::from_native(value).into_native()
    }
    .unwrap();
    assert_eq!(value.root_id(), root);
    assert!(!value.is_initialized(None, 0).unwrap());
    assert!(value.check_complete().is_err());
    assert!(value.replace_field(None, 0, text).unwrap().is_none());
    assert!(value.check_complete().is_ok());
    drop(value);
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn wrapped_thread_bool_classifies_actual_physical_bytes_only_once() {
    let domain = domain();
    let table = fixture(&domain);
    let before = domain.snapshot().resources;
    let retained = crate::test_allocator::RetainedBytes::new();
    let cell = CpuThreadAtomicCell::new(&domain, false).unwrap();
    let root = cell.root_id();
    let value = CpuLocalValue::thread_bool(ty(&table, 12), cell)
        .map_err(|r| r.error)
        .unwrap();
    let charged = domain.snapshot().resources;
    let physical = charged.metadata_bytes - before.metadata_bytes + charged.payload_bytes
        - before.payload_bytes;
    assert_eq!(retained.bytes(), physical as i128);
    assert_eq!(charged.payload_bytes - before.payload_bytes, 1);
    assert_eq!(value.root_id(), Some(root));
    value
        .read()
        .thread_store(&[], ScalarValue::Bool(true), Order::SeqCst)
        .unwrap();
    assert_eq!(
        value.read().thread_load(&[], Order::SeqCst).unwrap(),
        ScalarValue::Bool(true)
    );
    drop(value);
    assert_eq!(retained.bytes(), 0);
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn consuming_native_edges_preserve_pins_loans_counts_and_quota_failure_inputs() {
    let domain = domain();
    let table = fixture(&domain);
    let before = domain.snapshot().resources;
    let payload = record(&domain, &table, "original");
    let payload_root = payload.root_id();
    let strong = CpuAtomicStrong::new(payload).unwrap();
    let root = strong.root_id();
    let retained = strong.retain().unwrap();
    let weak = strong.downgrade().unwrap();
    let weak_root = weak.root_id();
    let value = CpuLocalValue::atomic_strong(ty(&table, 17), strong).unwrap();
    let pin = value.inner.snapshot();
    let admitted = domain.snapshot().resources;
    let value = value.into_atomic_strong().unwrap_err().input;
    assert_eq!(value.root_id(), Some(root));
    assert_eq!(domain.snapshot().resources, admitted);
    drop(pin);
    let core = value.inner.core().unwrap().clone();
    let loan = core.lease(CpuPermission::Read, 0..1).unwrap();
    let admitted = domain.snapshot().resources;
    let value = value.into_atomic_strong().unwrap_err().input;
    assert_eq!(value.root_id(), Some(root));
    assert_eq!(domain.snapshot().resources, admitted);
    drop(loan);
    let value = value.into_local_strong().unwrap_err().input;
    assert_eq!(value.root_id(), Some(root));
    let hold = domain
        .reserve(Resources {
            metadata_bytes: domain.limits().metadata_bytes
                - domain.snapshot().resources.metadata_bytes,
            ..Resources::default()
        })
        .unwrap();
    let strong = {
        let _no_alloc = crate::test_allocator::NoAlloc::new();
        value.into_atomic_strong().unwrap()
    };
    assert_eq!(strong.root_id(), root);
    drop(hold);
    let strong = strong.try_unwrap().unwrap_err().input;
    assert_eq!(strong.root_id(), root);
    drop(retained);
    let payload = strong.try_unwrap().unwrap();
    assert_eq!(payload.root_id(), payload_root);
    let weak = CpuLocalValue::atomic_weak(ty(&table, 18), weak)
        .unwrap()
        .into_atomic_weak()
        .unwrap();
    assert_eq!(weak.root_id(), weak_root);
    assert!(weak.upgrade().unwrap().is_none());
    drop((payload, weak, core));
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn consuming_confined_families_preserve_original_strong_and_weak_obligations() {
    let domain = domain();
    let table = fixture(&domain);
    let before = domain.snapshot().resources;
    macro_rules! family_case {
        ($strong:ident, $wrap:ident, $weak_wrap:ident, $take:ident, $weak_take:ident, $si:expr, $wi:expr) => {{
            let payload = local_record(&domain, &table);
            let payload_root = payload.root_id();
            let strong = $strong::new(payload).unwrap();
            let root = strong.root_id();
            let weak = strong.downgrade().unwrap();
            let weak_root = weak.root_id();
            let value = CpuLocalValue::$wrap(ty(&table, $si), strong).unwrap();
            let admitted = domain.snapshot().resources;
            let value = value.into_atomic_strong().unwrap_err().input;
            assert_eq!(value.root_id(), Some(root));
            assert_eq!(domain.snapshot().resources, admitted);
            let strong = value.$take().unwrap();
            assert_eq!(strong.root_id(), root);
            let payload = strong.try_unwrap().unwrap();
            assert_eq!(payload.root_id(), payload_root);
            let value = CpuLocalValue::$weak_wrap(ty(&table, $wi), weak).unwrap();
            let admitted = domain.snapshot().resources;
            let value = value.$take().unwrap_err().input;
            assert_eq!(value.root_id(), Some(weak_root));
            assert_eq!(domain.snapshot().resources, admitted);
            let weak = value.$weak_take().unwrap();
            assert_eq!(weak.root_id(), weak_root);
            assert!(weak.upgrade().unwrap().is_none());
            drop((payload, weak));
        }};
    }
    family_case!(
        CpuLocalStrong,
        local_strong,
        local_weak,
        into_local_strong,
        into_local_weak,
        21,
        22
    );
    family_case!(
        CpuAtomicLocalStrong,
        atomic_local_strong,
        atomic_local_weak,
        into_atomic_local_strong,
        into_atomic_local_weak,
        25,
        26
    );
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn consuming_leaves_preserve_allocations_and_reject_live_loans_and_wrong_kinds() {
    let domain = domain();
    let table = fixture(&domain);
    let before = domain.snapshot().resources;
    let text = String::from("original\0text");
    let address = text.as_ptr();
    let length = text.len();
    let owner = CpuText::new(&domain, text).unwrap();
    let root = owner.root_id();
    let loan = owner.lease(0..owner.len()).unwrap();
    let value = CpuLocalValue::text(ty(&table, 5), owner).unwrap_err().input;
    // Construction also rejects the loan without consuming the original owner.
    assert_eq!(value.root_id(), root);
    drop(loan);
    let value = CpuLocalValue::text(ty(&table, 5), value).unwrap();
    let admitted = domain.snapshot().resources;
    let value = value.into_buffer().unwrap_err().input;
    assert_eq!(value.root_id(), Some(root));
    assert_eq!(domain.snapshot().resources, admitted);
    let core = value.inner.core().unwrap().clone();
    let loan = core.lease(CpuPermission::Read, 0..length).unwrap();
    let admitted = domain.snapshot().resources;
    let value = value.into_text().unwrap_err().input;
    assert_eq!(value.root_id(), Some(root));
    assert_eq!(domain.snapshot().resources, admitted);
    drop(loan);
    let owner = value.into_text().unwrap();
    let view = owner.lease(0..owner.len()).unwrap();
    assert_eq!(view.as_str().unwrap().as_ptr(), address);
    assert_eq!(owner.root_id(), root);
    drop((owner, view, core));
    let cell = CpuAtomicCell::new(&domain, 71i64).unwrap();
    let root = cell.root_id();
    let value = CpuValue::process_i64(ty(&table, 9), cell)
        .map_err(|r| r.error)
        .unwrap();
    let value = value
        .into_process_i32()
        .err()
        .expect("wrong scalar kind")
        .input;
    assert_eq!(value.root_id(), Some(root));
    let cell = value.into_process_i64().unwrap();
    assert_eq!(cell.root_id(), root);
    assert_eq!(cell.load(Order::SeqCst).unwrap(), 71);
    drop(cell);
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn consuming_thread_cell_rejection_keeps_snapshot_backing_and_original_root() {
    let domain = domain();
    let table = fixture(&domain);
    let before = domain.snapshot().resources;
    let cell = CpuThreadAtomicCell::new(&domain, 91i64).unwrap();
    let root = cell.root_id();
    let value = CpuLocalValue::thread_i64(ty(&table, 11), cell)
        .map_err(|r| r.error)
        .unwrap();
    let pin = value.inner.snapshot();
    let admitted = domain.snapshot().resources;
    let value = value
        .into_thread_i64()
        .err()
        .expect("snapshot pins backing")
        .input;
    assert_eq!(value.root_id(), Some(root));
    assert_eq!(domain.snapshot().resources, admitted);
    drop(pin);
    let value = value
        .into_thread_bool()
        .err()
        .expect("wrong scalar kind")
        .input;
    assert_eq!(value.root_id(), Some(root));
    let cell = value.into_thread_i64().unwrap();
    assert_eq!(cell.root_id(), root);
    assert_eq!(cell.load(Order::SeqCst).unwrap(), 91);
    drop(cell);
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn consuming_edge_work_quota_rejection_returns_the_original_complete_owner() {
    let domain = domain();
    let table = fixture(&domain);
    let before = domain.snapshot().resources;
    let strong = CpuAtomicStrong::new(record(&domain, &table, "quota")).unwrap();
    let root = strong.root_id();
    let value = CpuValue::atomic_strong(ty(&table, 17), strong).unwrap();
    let work = domain.snapshot().work;
    domain.debit_work(domain.limits().work - work).unwrap();
    let admitted = domain.snapshot().resources;
    let rejected = value.into_atomic_strong().unwrap_err();
    assert!(matches!(rejected.error, CpuError::Quota("work")));
    assert_eq!(rejected.input.root_id(), Some(root));
    assert_eq!(rejected.input.value_type(), &ty(&table, 17));
    assert_eq!(domain.snapshot().resources, admitted);
    drop(rejected);
    assert_eq!(domain.snapshot().resources, before);
}
