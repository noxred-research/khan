use super::*;
use crate::ast::Type;
use crate::cpu_domain::{CpuLimits, FailureKind, SourceSite};
use crate::cpu_layout::CpuTypeTable;
use crate::cpu_storage::CpuText;
use crate::shared_payload::ScalarValue;
use crate::type_context::{
    Field, NominalIdentity, RawTypeTable, TypeContext, TypeContextLimits, TypeDefinition, Variant,
};
use crate::{Diagnostic, Span};
use std::sync::mpsc;
use std::thread;

struct ReleaseStart(crate::task_runtime::Cancellation);
impl Drop for ReleaseStart {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

fn nominal(name: &str) -> NominalIdentity {
    NominalIdentity {
        source_digest: [97; 32],
        declaration: name.into(),
        arguments: vec![],
    }
}

fn layouts(domain: &Arc<CpuDomain>) -> CpuTypeTable {
    let context = TypeContext::validate(
        &RawTypeTable {
            types: vec![
                TypeDefinition::Primitive(Type::I64),
                TypeDefinition::OwnedText,
                TypeDefinition::ThreadAtomic { scalar: Type::Bool },
                TypeDefinition::Record {
                    identity: nominal("FamilyRecord"),
                    fields: vec![Field {
                        name: "number".into(),
                        ty: 0,
                    }],
                },
                TypeDefinition::TaggedUnion {
                    identity: nominal("FamilyConfinedChoice"),
                    variants: vec![
                        Variant {
                            name: "Empty".into(),
                            fields: vec![],
                        },
                        Variant {
                            name: "Cell".into(),
                            fields: vec![Field {
                                name: "value".into(),
                                ty: 2,
                            }],
                        },
                    ],
                },
                TypeDefinition::TaggedUnion {
                    identity: nominal("FamilyNativeChoice"),
                    variants: vec![
                        Variant {
                            name: "Empty".into(),
                            fields: vec![],
                        },
                        Variant {
                            name: "Number".into(),
                            fields: vec![Field {
                                name: "value".into(),
                                ty: 0,
                            }],
                        },
                    ],
                },
            ],
        },
        &TypeContextLimits::default(),
    )
    .unwrap();
    let roots: Vec<_> = (0..6)
        .map(|index| context.type_id(index).unwrap())
        .collect();
    CpuTypeTable::new(domain, &context, &roots).unwrap()
}

fn native(table: &CpuTypeTable) -> CpuValue {
    CpuValue::scalar(table.root(0).unwrap(), ScalarValue::I64(73)).unwrap()
}

fn local(table: &CpuTypeTable) -> CpuLocalValue {
    CpuLocalValue::from_native(native(table))
}

fn confined(table: &CpuTypeTable) -> CpuLocalValue {
    CpuLocalValue::variant(table.root(4).unwrap(), 0, vec![]).unwrap()
}

macro_rules! lifecycle {
    ($test:ident, $strong:ident, $weak:ident, $make:ident, $ordinal:expr) => {
        #[test]
        fn $test() {
            let domain = CpuDomain::new(CpuLimits::default()).unwrap();
            let table = layouts(&domain);
            let before = domain.snapshot().resources;
            let empty = $weak::empty(table.root($ordinal).unwrap()).unwrap();
            let empty_copy = empty.retain().unwrap();
            assert_ne!(empty.root_id(), empty_copy.root_id());
            assert_eq!(empty.ty(), empty_copy.ty());
            assert!(empty.upgrade().unwrap().is_none());
            drop((empty, empty_copy));
            assert_eq!(domain.snapshot().resources, before);

            let payload = $make(&table);
            let payload_root = payload.root_id();
            let payload_type = payload.value_type().clone();
            let owner = $strong::new(payload).unwrap();
            let owner_id = owner.root_id();
            let second = owner.retain().unwrap();
            assert_ne!(owner_id, second.root_id());
            let weak = owner.downgrade().unwrap();
            let weak_copy = weak.retain().unwrap();
            assert_ne!(weak.root_id(), weak_copy.root_id());
            assert_ne!(weak.root_id(), owner_id);
            let live = weak.upgrade().unwrap().unwrap();
            assert_ne!(live.root_id(), owner_id);
            assert_eq!(live.ty(), &payload_type);
            drop(live);
            let rejected = owner.try_unwrap().unwrap_err();
            assert_eq!(rejected.input.root_id(), owner_id);
            assert_eq!(rejected.input.ty(), &payload_type);
            drop(second);
            let payload = rejected.input.try_unwrap().unwrap();
            assert_eq!(payload.root_id(), payload_root);
            assert_eq!(payload.value_type(), &payload_type);
            assert!(weak.upgrade().unwrap().is_none());
            assert!(weak_copy.upgrade().unwrap().is_none());
            assert_eq!(weak.ty(), &payload_type);
            drop((payload, weak, weak_copy, payload_type));
            assert_eq!(domain.snapshot().resources, before);
        }
    };
}

lifecycle!(
    local_empty_live_dead_and_unique_unwrap,
    CpuLocalStrong,
    CpuLocalWeak,
    local,
    0
);
lifecycle!(
    atomic_local_empty_live_dead_and_unique_unwrap,
    CpuAtomicLocalStrong,
    CpuAtomicLocalWeak,
    confined,
    4
);
lifecycle!(
    native_atomic_empty_live_dead_and_unique_unwrap,
    CpuAtomicStrong,
    CpuAtomicWeak,
    native,
    0
);

#[test]
fn cached_inactive_arm_capabilities_govern_native_and_atomic_local_admission() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let table = layouts(&domain);
    let before = domain.snapshot().resources;
    assert!(CpuAtomicWeak::empty(table.root(4).unwrap()).is_err());
    assert!(CpuAtomicLocalWeak::empty(table.root(5).unwrap()).is_err());
    let value =
        CpuLocalValue::from_native(CpuValue::variant(table.root(5).unwrap(), 0, vec![]).unwrap());
    let root = value.root_id();
    let snapshot = domain.snapshot().resources;
    let rejected = CpuAtomicLocalStrong::new(value).unwrap_err();
    assert_eq!(rejected.input.root_id(), root);
    assert_eq!(domain.snapshot().resources, snapshot);
    // Local families also accept eligible subtrees without rebuilding them.
    let owner = CpuLocalStrong::new(rejected.input).unwrap();
    let value = owner.try_unwrap().unwrap();
    assert_eq!(value.root_id(), root);
    drop(value);
    let owner = CpuAtomicLocalStrong::new(confined(&table)).unwrap();
    let weak = owner.downgrade().unwrap();
    drop(owner);
    assert!(weak.upgrade().unwrap().is_none());
    assert_eq!(weak.ty(), &table.root(4).unwrap());
    drop(weak);
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn root_quota_preserves_new_input_and_every_existing_count() {
    let domain = CpuDomain::new(CpuLimits {
        roots: 3,
        ..CpuLimits::default()
    })
    .unwrap();
    let table = layouts(&domain);
    let before = domain.snapshot().resources;
    let text = CpuText::new(&domain, "original counted allocation".into()).unwrap();
    let payload_root = text.root_id();
    let value = CpuValue::text(table.root(1).unwrap(), text).unwrap();
    let owner = CpuAtomicStrong::new(value).unwrap();
    let weak = owner.downgrade().unwrap();
    let owner_root = owner.root_id();
    let saturated = domain.snapshot().resources;
    assert!(matches!(owner.retain(), Err(CpuError::Quota("roots"))));
    assert!(matches!(owner.downgrade(), Err(CpuError::Quota("roots"))));
    assert!(matches!(weak.retain(), Err(CpuError::Quota("roots"))));
    assert!(matches!(weak.upgrade(), Err(CpuError::Quota("roots"))));
    let value = native(&table);
    let rejected = CpuAtomicStrong::new(value).unwrap_err();
    assert!(matches!(rejected.error, CpuError::Quota("roots")));
    assert_eq!(rejected.input.value_type(), &table.root(0).unwrap());
    assert_eq!(domain.snapshot().resources, saturated);
    assert_eq!(owner.root_id(), owner_root);
    drop(rejected);
    drop(weak);
    let value = owner.try_unwrap().unwrap();
    assert_eq!(value.root_id(), Some(payload_root));
    drop(value);
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn metadata_quota_fails_before_retain_downgrade_upgrade_or_new_transition() {
    let limits = CpuLimits::default();
    let domain = CpuDomain::new(limits).unwrap();
    let table = layouts(&domain);
    let before = domain.snapshot().resources;
    let owner = CpuAtomicStrong::new(native(&table)).unwrap();
    let weak = owner.downgrade().unwrap();
    let block = domain
        .reserve(Resources {
            metadata_bytes: limits.metadata_bytes - domain.snapshot().resources.metadata_bytes,
            ..Resources::default()
        })
        .unwrap();
    let saturated = domain.snapshot().resources;
    assert!(matches!(
        owner.retain(),
        Err(CpuError::Quota("metadata_bytes"))
    ));
    assert!(matches!(
        owner.downgrade(),
        Err(CpuError::Quota("metadata_bytes"))
    ));
    assert!(matches!(
        weak.retain(),
        Err(CpuError::Quota("metadata_bytes"))
    ));
    assert!(matches!(
        weak.upgrade(),
        Err(CpuError::Quota("metadata_bytes"))
    ));
    let rejected = CpuAtomicStrong::new(native(&table)).unwrap_err();
    assert!(matches!(rejected.error, CpuError::Quota("metadata_bytes")));
    assert_eq!(domain.snapshot().resources, saturated);
    drop(rejected);
    drop(block);
    let value = owner.try_unwrap().unwrap();
    assert!(weak.upgrade().unwrap().is_none());
    drop((value, weak));
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn partial_payload_new_and_unwrap_preserve_missing_slots_and_original_leaf() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let table = layouts(&domain);
    let before = domain.snapshot().resources;
    let value = CpuValue::record(table.root(3).unwrap(), vec![native(&table)]).unwrap();
    let root = value.root_id();
    let field = value.take_field(None, 0).unwrap();
    let partial = domain.snapshot().resources;
    let rejected = CpuAtomicStrong::new(value).unwrap_err();
    assert_eq!(rejected.input.root_id(), root);
    assert!(rejected.input.take_field(None, 0).is_err());
    assert_eq!(domain.snapshot().resources, partial);
    assert!(
        rejected
            .input
            .replace_field(None, 0, field)
            .unwrap()
            .is_none()
    );
    let owner = CpuAtomicStrong::new(rejected.input).unwrap();
    let weak = owner.downgrade().unwrap();
    // A genuine descendant loan prevents whole extraction without losing owner.
    let loan = owner
        .native_core()
        .lease(CpuPermission::Read, 0..1)
        .unwrap();
    let owner_root = owner.root_id();
    let rejected = owner.try_unwrap().unwrap_err();
    assert_eq!(rejected.input.root_id(), owner_root);
    assert!(weak.upgrade().unwrap().is_some());
    drop(loan);
    let value = rejected.input.try_unwrap().unwrap();
    assert_eq!(value.root_id(), root);
    assert!(weak.upgrade().unwrap().is_none());
    drop((value, weak));
    assert_eq!(domain.snapshot().resources, before);
}

macro_rules! header_lifetime {
    ($test:ident, $strong:ident, $weak:ident, $make:ident, $ordinal:expr) => {
        #[test]
        fn $test() {
            let domain = CpuDomain::new(CpuLimits::default()).unwrap();
            let table = layouts(&domain);
            let baseline = domain.snapshot().resources;
            let retained = crate::test_allocator::RetainedBytes::new();
            let empty = $weak::empty(table.root($ordinal).unwrap()).unwrap();
            let root_bytes = domain.snapshot().resources.metadata_bytes - baseline.metadata_bytes;
            drop(empty);
            let payload = $make(&table);
            let payload_resources = domain.snapshot().resources;
            let owner = $strong::new(payload).unwrap();
            let new_resources = domain.snapshot().resources;
            let header_bytes =
                new_resources.metadata_bytes - payload_resources.metadata_bytes - root_bytes;
            let physical_debit = new_resources.metadata_bytes - baseline.metadata_bytes
                + new_resources.payload_bytes
                - baseline.payload_bytes;
            assert!(retained.bytes() <= physical_debit as i128);
            let weak = owner.downgrade().unwrap();
            let mut retired = owner.retire().expect("unique final strong");
            assert!(weak.upgrade().unwrap().is_none());
            assert_eq!(
                retired.payload_mut().value_type(),
                &table.root($ordinal).unwrap()
            );
            drop(weak);
            assert_eq!(
                domain.snapshot().resources.metadata_bytes,
                payload_resources.metadata_bytes + header_bytes
            );
            let pinned = domain.snapshot().resources;
            assert!(
                retained.bytes()
                    <= ((pinned.metadata_bytes - baseline.metadata_bytes)
                        + (pinned.payload_bytes - baseline.payload_bytes)) as i128
            );
            // The implicit weak and physical header remain charged after the last
            // explicit weak disappears, until terminal payload retirement ends.
            drop(retired);
            assert_eq!(domain.snapshot().resources, baseline);
            assert_eq!(retained.bytes(), 0);

            let owner = $strong::new($make(&table)).unwrap();
            let weak = owner.downgrade().unwrap();
            drop(owner);
            assert!(weak.upgrade().unwrap().is_none());
            assert_eq!(
                domain.snapshot().resources.metadata_bytes,
                baseline.metadata_bytes + root_bytes + header_bytes
            );
            assert!(
                retained.bytes()
                    <= (domain.snapshot().resources.metadata_bytes - baseline.metadata_bytes)
                        as i128
            );
            drop(weak);
            assert_eq!(domain.snapshot().resources, baseline);
            assert_eq!(retained.bytes(), 0);
        }
    };
}

header_lifetime!(
    local_header_survives_dead_weak_and_terminal_guard,
    CpuLocalStrong,
    CpuLocalWeak,
    local,
    0
);
header_lifetime!(
    atomic_local_header_survives_dead_weak_and_terminal_guard,
    CpuAtomicLocalStrong,
    CpuAtomicLocalWeak,
    confined,
    4
);
header_lifetime!(
    native_header_survives_dead_weak_and_terminal_guard,
    CpuAtomicStrong,
    CpuAtomicWeak,
    native,
    0
);

#[test]
fn work_exhaustion_precedes_count_transition_but_cleanup_needs_no_admission() {
    let limits = CpuLimits::default();
    let domain = CpuDomain::new(limits).unwrap();
    let table = layouts(&domain);
    let before = domain.snapshot().resources;
    let owner = CpuAtomicStrong::new(native(&table)).unwrap();
    let weak = owner.downgrade().unwrap();
    let live = domain.snapshot();
    domain.debit_work(limits.work - live.work).unwrap();
    let exhausted = domain.snapshot().resources;
    assert!(matches!(owner.retain(), Err(CpuError::Quota("work"))));
    assert!(matches!(owner.downgrade(), Err(CpuError::Quota("work"))));
    assert!(matches!(weak.retain(), Err(CpuError::Quota("work"))));
    assert!(matches!(weak.upgrade(), Err(CpuError::Quota("work"))));
    let owner_id = owner.root_id();
    let rejected = owner.try_unwrap().unwrap_err();
    assert_eq!(rejected.input.root_id(), owner_id);
    assert_eq!(domain.snapshot().resources, exhausted);
    drop((rejected, weak));
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn terminal_domain_cancellation_rejects_admission_without_stranding_counts() {
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let table = layouts(&domain);
    let owner = CpuAtomicStrong::new(native(&table)).unwrap();
    let weak = owner.downgrade().unwrap();
    let context = domain.new_context(None).unwrap();
    let site = SourceSite {
        unit: Arc::from("families.khan"),
        digest: [3; 32],
        span: Span::new(0, 1),
    };
    context.fail(
        Diagnostic::new("R001", "cancel domain", site.span),
        site,
        FailureKind::Domain,
    );
    assert!(context.is_cancelled());
    let before = domain.snapshot().resources;
    assert!(matches!(owner.retain(), Err(CpuError::Failed(_))));
    assert!(matches!(owner.downgrade(), Err(CpuError::Failed(_))));
    assert!(matches!(weak.retain(), Err(CpuError::Failed(_))));
    assert!(matches!(weak.upgrade(), Err(CpuError::Failed(_))));
    let owner_id = owner.root_id();
    let rejected = owner.try_unwrap().unwrap_err();
    assert_eq!(rejected.input.root_id(), owner_id);
    assert_eq!(domain.snapshot().resources, before);
    drop((rejected, weak));
    assert_eq!(domain.snapshot().resources.roots, 0);
    assert_eq!(domain.snapshot().resources.payload_bytes, 0);
}

#[test]
fn physical_payload_and_header_retire_once_during_real_thread_upgrade_drop_races() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<CpuAtomicStrong>();
    send_sync::<CpuAtomicWeak>();
    send_sync::<CpuAtomicRetired>();
    for _ in 0..16 {
        let domain = CpuDomain::new(CpuLimits::default()).unwrap();
        let table = layouts(&domain);
        let before = domain.snapshot().resources;
        let text = CpuText::new(&domain, "one original native payload".into()).unwrap();
        let payload_root = text.root_id();
        let owner =
            CpuAtomicStrong::new(CpuValue::text(table.root(1).unwrap(), text).unwrap()).unwrap();
        let weak = owner.downgrade().unwrap();
        let start = crate::task_runtime::Cancellation::new();
        thread::scope(|threads| {
            let release = ReleaseStart(start.clone());
            for _ in 0..4 {
                let weak = weak.retain().unwrap();
                let start = &start;
                threads.spawn(move || {
                    start.wait_cancelled();
                    for _ in 0..16 {
                        if let Some(owner) = weak.upgrade().unwrap() {
                            let second = owner.retain().unwrap();
                            let rejected = owner.try_unwrap().unwrap_err();
                            assert_eq!(rejected.input.ty(), second.ty());
                            drop((rejected, second));
                        }
                    }
                });
            }
            drop(release);
            drop(owner);
        });
        assert!(weak.upgrade().unwrap().is_none());
        assert_eq!(
            domain.snapshot().resources.payload_bytes,
            before.payload_bytes
        );
        assert!(domain.snapshot().resources.metadata_bytes > before.metadata_bytes);
        drop(weak);
        assert_eq!(domain.snapshot().resources, before);

        let text = CpuText::new(&domain, "unique across threads".into()).unwrap();
        let second_payload_root = text.root_id();
        assert_ne!(payload_root, second_payload_root);
        let owner =
            CpuAtomicStrong::new(CpuValue::text(table.root(1).unwrap(), text).unwrap()).unwrap();
        let second = owner.retain().unwrap();
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            drop(second);
            tx.send(()).unwrap();
        });
        rx.recv().unwrap();
        worker.join().unwrap();
        let payload = owner.try_unwrap().unwrap();
        assert_eq!(payload.root_id(), Some(second_payload_root));
        drop(payload);
        assert_eq!(domain.snapshot().resources, before);
    }
}

#[test]
fn charged_root_ceiling_rejects_long_before_the_unchanged_host_count_limit() {
    let limits = CpuLimits::default();
    let domain = CpuDomain::new(CpuLimits { roots: 8, ..limits }).unwrap();
    let table = layouts(&domain);
    let before = domain.snapshot().resources;
    let owner = CpuAtomicStrong::new(native(&table)).unwrap();
    let mut retained = Vec::new();
    for _ in 1..8 {
        retained.push(owner.retain().unwrap());
    }
    assert_eq!(domain.snapshot().resources.roots, 8);
    let saturated = domain.snapshot().resources;
    assert!(matches!(owner.retain(), Err(CpuError::Quota("roots"))));
    assert!(matches!(owner.downgrade(), Err(CpuError::Quota("roots"))));
    assert_eq!(domain.snapshot().resources, saturated);
    drop(retained);
    drop(owner.try_unwrap().unwrap());
    assert_eq!(domain.snapshot().resources, before);
}

macro_rules! rejected_physical_new {
    ($test:ident, $strong:ident, $weak:ident, $make:ident, $ordinal:expr) => {
        #[test]
        fn $test() {
            let limits = CpuLimits::default();
            let domain = CpuDomain::new(limits).unwrap();
            let table = layouts(&domain);
            let baseline = domain.snapshot().resources;
            let value = $make(&table);
            let original_root = value.root_id();
            let original_type = value.value_type().clone();
            let before_root = domain.snapshot().resources;
            let empty = $weak::empty(table.root($ordinal).unwrap()).unwrap();
            let root_bytes =
                domain.snapshot().resources.metadata_bytes - before_root.metadata_bytes;
            drop(empty);
            // Leave enough metadata for exactly the tentative obligation root.
            // The following physical counted block reservation must fail.
            let pressure = domain
                .reserve(Resources {
                    metadata_bytes: limits.metadata_bytes - before_root.metadata_bytes - root_bytes,
                    ..Resources::default()
                })
                .unwrap();
            let before = domain.snapshot().resources;
            let rejected = $strong::new(value).unwrap_err();
            assert!(matches!(rejected.error, CpuError::Quota("metadata_bytes")));
            assert_eq!(rejected.input.root_id(), original_root);
            assert_eq!(rejected.input.value_type(), &original_type);
            assert_eq!(domain.snapshot().resources, before);
            drop(pressure);
            let value = $strong::new(rejected.input).unwrap().try_unwrap().unwrap();
            assert_eq!(value.root_id(), original_root);
            drop((value, original_type));
            assert_eq!(domain.snapshot().resources, baseline);
        }
    };
}

rejected_physical_new!(
    local_physical_new_quota_preserves_payload,
    CpuLocalStrong,
    CpuLocalWeak,
    local,
    0
);
rejected_physical_new!(
    atomic_local_physical_new_quota_preserves_payload,
    CpuAtomicLocalStrong,
    CpuAtomicLocalWeak,
    confined,
    4
);
rejected_physical_new!(
    native_physical_new_quota_preserves_payload,
    CpuAtomicStrong,
    CpuAtomicWeak,
    native,
    0
);

#[test]
fn semantic_domain_identity_survives_all_obligations_and_rejects_foreign_leaf() {
    let first = CpuDomain::new(CpuLimits::default()).unwrap();
    let second = CpuDomain::new(CpuLimits::default()).unwrap();
    let first_table = layouts(&first);
    let second_table = layouts(&second);
    let first_before = first.snapshot().resources;
    let second_before = second.snapshot().resources;
    let text = CpuText::new(&first, "foreign leaf stays original".into()).unwrap();
    let original = text.root_id();
    let live = first.snapshot().resources;
    let rejected = CpuValue::text(second_table.root(1).unwrap(), text).unwrap_err();
    assert!(matches!(rejected.error, CpuError::Foreign));
    assert_eq!(rejected.input.root_id(), original);
    assert_eq!(first.snapshot().resources, live);
    assert_eq!(second.snapshot().resources, second_before);
    let owner =
        CpuAtomicStrong::new(CpuValue::text(first_table.root(1).unwrap(), rejected.input).unwrap())
            .unwrap();
    assert_eq!(owner.ty(), &first_table.root(1).unwrap());
    assert_ne!(owner.ty(), &second_table.root(1).unwrap());
    let weak = owner.downgrade().unwrap();
    let upgraded = thread::spawn(move || weak.upgrade().unwrap().unwrap())
        .join()
        .unwrap();
    assert_eq!(upgraded.ty(), &first_table.root(1).unwrap());
    let rejected = owner.try_unwrap().unwrap_err();
    drop(upgraded);
    let value = rejected.input.try_unwrap().unwrap();
    assert_eq!(value.root_id(), Some(original));
    drop(value);
    assert_eq!(first.snapshot().resources, first_before);
    assert_eq!(second.snapshot().resources, second_before);
}

macro_rules! obligation_loans {
    ($test:ident, $strong:ident, $make:ident) => {
        #[test]
        fn $test() {
            let domain = CpuDomain::new(CpuLimits::default()).unwrap();
            let table = layouts(&domain);
            let before = domain.snapshot().resources;
            let owner = $strong::new($make(&table)).unwrap();
            let weak = owner.downgrade().unwrap();
            let write = owner
                .native_core()
                .lease(CpuPermission::Write, 0..1)
                .unwrap();
            let claimed = domain.snapshot().resources;
            assert!(owner.payload().is_err());
            assert!(owner.retain().is_err());
            assert!(owner.downgrade().is_err());
            assert_eq!(domain.snapshot().resources, claimed);
            drop(write);
            let write = weak
                .native_core()
                .lease(CpuPermission::Write, 0..1)
                .unwrap();
            let claimed = domain.snapshot().resources;
            assert!(weak.retain().is_err());
            assert!(weak.upgrade().is_err());
            assert_eq!(domain.snapshot().resources, claimed);
            drop(write);
            assert!(weak.upgrade().unwrap().is_some());
            drop(owner.try_unwrap().unwrap());
            assert!(weak.upgrade().unwrap().is_none());
            drop(weak);
            assert_eq!(domain.snapshot().resources, before);
        }
    };
}

obligation_loans!(
    local_obligation_write_loan_blocks_new_aliases,
    CpuLocalStrong,
    local
);
obligation_loans!(
    atomic_local_obligation_write_loan_blocks_new_aliases,
    CpuAtomicLocalStrong,
    confined
);
obligation_loans!(
    native_obligation_write_loan_blocks_new_aliases,
    CpuAtomicStrong,
    native
);
