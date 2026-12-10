use super::*;
use crate::cpu_atomic_contract::Scope;
use crate::cpu_domain::CpuLimits;

struct ReleaseStart(crate::task_runtime::Cancellation);
impl Drop for ReleaseStart {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

fn domain() -> Arc<CpuDomain> {
    CpuDomain::new(CpuLimits::default()).unwrap()
}

#[test]
fn process_owners_and_leases_have_native_send_sync() {
    fn require<T: Send + Sync>() {}
    require::<CpuAtomicCell<i32>>();
    require::<CpuAtomicCell<i64>>();
    require::<CpuAtomicCell<bool>>();
    require::<CpuAtomicCellLease<i32>>();
    require::<CpuAtomicCellLease<i64>>();
    require::<CpuAtomicCellLease<bool>>();
}

#[test]
fn concurrent_read_leases_perform_real_updates_and_cas() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    let owner = CpuAtomicCell::new(&domain, 0i64).unwrap();
    let start = crate::task_runtime::Cancellation::new();
    std::thread::scope(|threads| {
        let release = ReleaseStart(start.clone());
        for _ in 0..4 {
            let lease = owner.lease(CpuPermission::Read).unwrap();
            let start = &start;
            threads.spawn(move || {
                start.wait_cancelled();
                for _ in 0..1000 {
                    lease.fetch_add(1, Order::AcqRel).unwrap();
                }
                for _ in 0..500 {
                    let mut expected = lease.load(Order::Acquire).unwrap();
                    loop {
                        let (observed, succeeded) = lease
                            .compare_exchange_weak(
                                expected,
                                expected + 1,
                                Order::AcqRel,
                                Order::Acquire,
                            )
                            .unwrap();
                        if succeeded {
                            break;
                        }
                        expected = observed;
                    }
                }
            });
        }
        release.0.cancel();
    });
    assert_eq!(owner.load(Order::Acquire).unwrap(), 6000);
    assert_eq!(
        owner
            .compare_exchange(6000, 9, Order::SeqCst, Order::SeqCst)
            .unwrap(),
        (6000, true),
    );
    assert_eq!(
        owner
            .compare_exchange(6000, 7, Order::SeqCst, Order::SeqCst)
            .unwrap(),
        (9, false),
    );
    assert_eq!(owner.load(Order::Relaxed).unwrap(), 9);
    drop(owner);
    assert_eq!(domain.snapshot().resources, baseline);
}

macro_rules! integer_semantics {
    ($cell:expr, $scalar:ty) => {{
        let cell = $cell;
        cell.store(<$scalar>::MAX, Order::Release).unwrap();
        assert_eq!(cell.fetch_add(1, Order::Relaxed).unwrap(), <$scalar>::MAX);
        assert_eq!(cell.load(Order::Acquire).unwrap(), <$scalar>::MIN);
        assert_eq!(cell.fetch_sub(1, Order::SeqCst).unwrap(), <$scalar>::MIN);
        assert_eq!(cell.fetch_mul(2, Order::Release).unwrap(), <$scalar>::MAX);
        assert_eq!(cell.load(Order::Relaxed).unwrap(), -2);
        assert_eq!(cell.fetch_neg(Order::AcqRel).unwrap(), -2);
        assert_eq!(cell.exchange(-21, Order::Acquire).unwrap(), 2);
        assert_eq!(cell.fetch_div(4, Order::SeqCst).unwrap(), -21);
        assert_eq!(cell.load(Order::Relaxed).unwrap(), -5);
        assert_eq!(cell.fetch_rem(3, Order::Relaxed).unwrap(), -5);
        assert_eq!(cell.load(Order::Relaxed).unwrap(), -2);
        assert_eq!(cell.fetch_shl(2, Order::AcqRel).unwrap(), -2);
        assert_eq!(cell.fetch_shr(1, Order::Acquire).unwrap(), -8);
        assert_eq!(cell.load(Order::Relaxed).unwrap(), -4);
        cell.store(0b1100, Order::Relaxed).unwrap();
        assert_eq!(cell.fetch_and(0b1010, Order::Relaxed).unwrap(), 0b1100);
        assert_eq!(cell.fetch_or(0b0011, Order::AcqRel).unwrap(), 0b1000);
        assert_eq!(cell.fetch_xor(0b1111, Order::SeqCst).unwrap(), 0b1011);
        assert_eq!(cell.load(Order::SeqCst).unwrap(), 0b0100);
        assert_eq!(
            cell.compare_exchange(4, 5, Order::Acquire, Order::Acquire)
                .unwrap(),
            (4, true),
        );
        assert_eq!(
            cell.compare_exchange(4, 8, Order::Relaxed, Order::Relaxed)
                .unwrap(),
            (5, false),
        );
        let mut observed = 5;
        loop {
            let (value, succeeded) = cell
                .compare_exchange_weak(observed, 6, Order::SeqCst, Order::SeqCst)
                .unwrap();
            if succeeded {
                assert_eq!(value, 5);
                break;
            }
            observed = value;
        }
        assert_eq!(cell.load(Order::Relaxed).unwrap(), 6);
    }};
}

#[test]
fn both_integer_widths_keep_canonical_results_on_every_carrier() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    integer_semantics!(CpuAtomicCell::new(&domain, 0i32).unwrap(), i32);
    integer_semantics!(CpuAtomicCell::new(&domain, 0i64).unwrap(), i64);
    let process32 = CpuAtomicCell::new(&domain, 0i32).unwrap();
    integer_semantics!(process32.lease(CpuPermission::Read).unwrap(), i32);
    assert_eq!(process32.load(Order::Relaxed).unwrap(), 6);
    let process64 = CpuAtomicCell::new(&domain, 0i64).unwrap();
    integer_semantics!(process64.lease(CpuPermission::Read).unwrap(), i64);
    assert_eq!(process64.load(Order::Relaxed).unwrap(), 6);
    integer_semantics!(CpuThreadAtomicCell::new(&domain, 0i32).unwrap(), i32);
    integer_semantics!(CpuThreadAtomicCell::new(&domain, 0i64).unwrap(), i64);
    drop((process32, process64));
    assert_eq!(domain.snapshot().resources, baseline);
}

macro_rules! boolean_semantics {
    ($cell:expr) => {{
        let cell = $cell;
        assert!(cell.load(Order::Acquire).unwrap());
        assert!(cell.fetch_not(Order::AcqRel).unwrap());
        assert!(!cell.fetch_or(true, Order::Release).unwrap());
        assert!(cell.fetch_and(false, Order::SeqCst).unwrap());
        assert!(!cell.fetch_xor(true, Order::Acquire).unwrap());
        assert!(cell.exchange(false, Order::Relaxed).unwrap());
        assert_eq!(
            cell.compare_exchange(false, true, Order::SeqCst, Order::Acquire)
                .unwrap(),
            (false, true),
        );
        cell.store(false, Order::Release).unwrap();
        assert!(!cell.load(Order::SeqCst).unwrap());
    }};
}

#[test]
fn boolean_cells_keep_boolean_results_and_read_mutation() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    boolean_semantics!(CpuAtomicCell::new(&domain, true).unwrap());
    let process = CpuAtomicCell::new(&domain, true).unwrap();
    boolean_semantics!(process.lease(CpuPermission::Read).unwrap());
    assert!(!process.load(Order::Relaxed).unwrap());
    boolean_semantics!(CpuThreadAtomicCell::new(&domain, true).unwrap());
    drop(process);
    assert_eq!(domain.snapshot().resources, baseline);
}

macro_rules! rejected_numeric_operations {
    ($cell:expr, $scalar:ty) => {{
        let cell = $cell;
        cell.store(<$scalar>::MIN, Order::Relaxed).unwrap();
        assert!(matches!(
            cell.load(Order::Release),
            Err(CpuCellError::Atomic(AtomicError::InvalidLoadOrder)),
        ));
        assert!(matches!(
            cell.store(9, Order::Acquire),
            Err(CpuCellError::Atomic(AtomicError::InvalidStoreOrder)),
        ));
        assert!(matches!(
            cell.compare_exchange(<$scalar>::MIN, 9, Order::Release, Order::Acquire),
            Err(CpuCellError::Atomic(
                AtomicError::InvalidCompareExchangeOrder
            )),
        ));
        assert!(matches!(
            cell.compare_exchange_weak(<$scalar>::MIN, 9, Order::Relaxed, Order::SeqCst),
            Err(CpuCellError::Atomic(
                AtomicError::InvalidCompareExchangeOrder
            )),
        ));
        assert!(matches!(
            cell.fetch_div(0, Order::SeqCst),
            Err(CpuCellError::Atomic(AtomicError::DivisionByZero)),
        ));
        assert!(matches!(
            cell.fetch_rem(0, Order::Relaxed),
            Err(CpuCellError::Atomic(AtomicError::DivisionByZero)),
        ));
        assert!(matches!(
            cell.fetch_div(-1, Order::Acquire),
            Err(CpuCellError::Atomic(AtomicError::DivisionOverflow)),
        ));
        assert!(matches!(
            cell.fetch_rem(-1, Order::AcqRel),
            Err(CpuCellError::Atomic(AtomicError::DivisionOverflow)),
        ));
        for count in [-1, <$scalar>::BITS as $scalar] {
            assert!(matches!(
                cell.fetch_shl(count, Order::Relaxed),
                Err(CpuCellError::Atomic(AtomicError::ShiftOutOfRange)),
            ));
            assert!(matches!(
                cell.fetch_shr(count, Order::SeqCst),
                Err(CpuCellError::Atomic(AtomicError::ShiftOutOfRange)),
            ));
        }
        assert_eq!(cell.load(Order::Acquire).unwrap(), <$scalar>::MIN);
    }};
}

#[test]
fn canonical_order_and_arithmetic_errors_leave_every_carrier_unchanged() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    rejected_numeric_operations!(CpuAtomicCell::new(&domain, 0i32).unwrap(), i32);
    rejected_numeric_operations!(CpuAtomicCell::new(&domain, 0i64).unwrap(), i64);
    let process32 = CpuAtomicCell::new(&domain, 0i32).unwrap();
    rejected_numeric_operations!(process32.lease(CpuPermission::Read).unwrap(), i32);
    assert_eq!(process32.load(Order::Relaxed).unwrap(), i32::MIN);
    let process64 = CpuAtomicCell::new(&domain, 0i64).unwrap();
    rejected_numeric_operations!(process64.lease(CpuPermission::Read).unwrap(), i64);
    assert_eq!(process64.load(Order::Relaxed).unwrap(), i64::MIN);
    rejected_numeric_operations!(CpuThreadAtomicCell::new(&domain, 0i32).unwrap(), i32);
    rejected_numeric_operations!(CpuThreadAtomicCell::new(&domain, 0i64).unwrap(), i64);
    drop((process32, process64));
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn write_descendants_suspend_owners_and_exclusive_ancestors() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    let owner = CpuAtomicCell::new(&domain, 3i64).unwrap();
    let parent = owner.lease(CpuPermission::Write).unwrap();
    assert!(matches!(
        owner.fetch_add(1, Order::Relaxed),
        Err(CpuCellError::Domain(_))
    ));
    assert!(owner.lease(CpuPermission::Read).is_err());
    assert_eq!(parent.fetch_add(1, Order::Relaxed).unwrap(), 3);
    let child = parent.reborrow(CpuPermission::Write).unwrap();
    assert_eq!(parent.permission(), CpuPermission::Write);
    assert_eq!(child.root_id(), owner.root_id());
    assert!(matches!(
        parent.load(Order::Relaxed),
        Err(CpuCellError::Domain(_))
    ));
    assert!(matches!(
        parent.store(99, Order::Release),
        Err(CpuCellError::Domain(_))
    ));
    assert!(parent.reborrow(CpuPermission::Read).is_err());
    assert_eq!(child.exchange(8, Order::AcqRel).unwrap(), 4);
    let shared = child.reborrow(CpuPermission::Read).unwrap();
    assert!(shared.reborrow(CpuPermission::Write).is_err());
    shared.store(9, Order::Release).unwrap();
    // Atomic mutation uses Read authority, so a Read descendant does not
    // suspend its parent. An exclusive descendant does suspend its ancestors.
    assert_eq!(child.fetch_add(1, Order::Relaxed).unwrap(), 9);
    assert_eq!(shared.load(Order::Acquire).unwrap(), 10);
    assert!(owner.root.owner_exclusive().is_err());
    drop((shared, child));
    assert_eq!(parent.fetch_add(1, Order::Relaxed).unwrap(), 10);
    drop(parent);
    assert_eq!(owner.load(Order::Relaxed).unwrap(), 11);
    assert!(owner.root.owner_exclusive().is_ok());
    drop(owner);
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn read_siblings_mutate_without_granting_exclusive_authority() {
    let domain = domain();
    let owner = CpuAtomicCell::new(&domain, 5i32).unwrap();
    let left = owner.lease(CpuPermission::Read).unwrap();
    let right = owner.lease(CpuPermission::Read).unwrap();
    assert!(left.reborrow(CpuPermission::Write).is_err());
    assert!(owner.lease(CpuPermission::Write).is_err());
    assert_eq!(left.fetch_add(1, Order::Relaxed).unwrap(), 5);
    assert_eq!(right.fetch_mul(2, Order::SeqCst).unwrap(), 6);
    assert_eq!(owner.fetch_sub(1, Order::AcqRel).unwrap(), 12);
    assert_eq!(left.load(Order::Acquire).unwrap(), 11);
    assert_eq!(right.load(Order::Acquire).unwrap(), 11);
}

#[test]
fn retained_child_keeps_original_native_allocation_and_all_ancestry_charges() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    let retained = crate::test_allocator::RetainedBytes::new();
    let owner = CpuAtomicCell::new(&domain, 12i64).unwrap();
    let id = owner.root_id();
    let address = std::ptr::from_ref(&*owner.backing) as usize;
    let parent = owner.lease(CpuPermission::Write).unwrap();
    let child = parent.reborrow(CpuPermission::Write).unwrap();
    let charged = domain.snapshot().resources;
    let moved_owner = owner;
    assert_eq!(std::ptr::from_ref(&*moved_owner.backing) as usize, address);
    drop((moved_owner, parent));
    assert_eq!(domain.snapshot().resources, charged);
    assert_eq!(child.root_id(), id);
    assert_eq!(std::ptr::from_ref(&*child.backing) as usize, address);
    assert_eq!(child.fetch_mul(3, Order::AcqRel).unwrap(), 12);
    assert_eq!(child.load(Order::Acquire).unwrap(), 36);
    assert!(retained.bytes() > 0);
    drop(child);
    assert_eq!(retained.bytes(), 0);
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn a_transferred_lease_survives_owner_and_parent_retirement() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    let owner = CpuAtomicCell::new(&domain, 10i32).unwrap();
    let id = owner.root_id();
    let parent = owner.lease(CpuPermission::Write).unwrap();
    let child = parent.reborrow(CpuPermission::Read).unwrap();
    drop((owner, parent));
    assert_eq!(domain.snapshot().resources.loans, baseline.loans + 2);
    std::thread::spawn(move || {
        assert_eq!(child.root_id(), id);
        assert_eq!(child.permission(), CpuPermission::Read);
        assert_eq!(child.fetch_mul(7, Order::AcqRel).unwrap(), 10);
        assert_eq!(child.load(Order::Acquire).unwrap(), 70);
    })
    .join()
    .unwrap();
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn admitted_numeric_operations_allocate_nothing() {
    let domain = domain();
    let owner = CpuAtomicCell::new(&domain, 0i64).unwrap();
    let lease = owner.lease(CpuPermission::Read).unwrap();
    let local = CpuThreadAtomicCell::new(&domain, 0i64).unwrap();
    {
        let _no_alloc = crate::test_allocator::NoAlloc::new();
        integer_semantics!(&owner, i64);
        integer_semantics!(&lease, i64);
        integer_semantics!(&local, i64);
    }
}

#[test]
fn every_scalar_payload_and_aligned_physical_metadata_stays_charged() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    let retained = crate::test_allocator::RetainedBytes::new();
    let flag = CpuAtomicCell::new(&domain, true).unwrap();
    let word = CpuAtomicCell::new(&domain, 1i32).unwrap();
    let wide = CpuAtomicCell::new(&domain, 2i64).unwrap();
    let local = CpuThreadAtomicCell::new(&domain, 3i64).unwrap();
    let charged = domain.snapshot().resources;
    assert_eq!(charged.roots - baseline.roots, 4);
    assert_eq!(
        charged.payload_bytes - baseline.payload_bytes,
        1 + 4 + 8 + 8
    );
    assert!(
        retained.bytes()
            <= (charged.metadata_bytes - baseline.metadata_bytes + charged.payload_bytes
                - baseline.payload_bytes) as i128,
    );
    let local_id = local.root_id();
    let moved = local;
    assert_eq!(moved.root_id(), local_id);
    assert_eq!(moved.fetch_add(1, Order::Relaxed).unwrap(), 3);
    drop((flag, word, wide, moved));
    assert_eq!(retained.bytes(), 0);
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn failed_constructor_admission_restores_every_partial_charge() {
    for resource in ["payload", "metadata", "roots"] {
        let domain = domain();
        let baseline = domain.snapshot().resources;
        let limits = domain.limits();
        let exhausted = match resource {
            "payload" => Resources {
                payload_bytes: limits.payload_bytes - baseline.payload_bytes,
                ..Resources::default()
            },
            "metadata" => Resources {
                metadata_bytes: limits.metadata_bytes - baseline.metadata_bytes,
                ..Resources::default()
            },
            "roots" => Resources {
                roots: limits.roots - baseline.roots,
                ..Resources::default()
            },
            _ => unreachable!(),
        };
        let hold = domain.reserve(exhausted).unwrap();
        let full = domain.snapshot().resources;
        assert!(matches!(
            CpuAtomicCell::new(&domain, 7i64),
            Err(CpuError::Quota(_))
        ));
        assert_eq!(domain.snapshot().resources, full);
        assert!(matches!(
            CpuThreadAtomicCell::new(&domain, 9i32),
            Err(CpuError::Quota(_))
        ));
        assert_eq!(domain.snapshot().resources, full);
        drop(hold);
        assert_eq!(domain.snapshot().resources, baseline);
    }
}

#[test]
fn loan_quota_failure_preserves_existing_cells_and_claims() {
    let domain = CpuDomain::new(CpuLimits {
        loans: 1,
        ..CpuLimits::default()
    })
    .unwrap();
    let baseline = domain.snapshot().resources;
    let owner = CpuAtomicCell::new(&domain, 17i32).unwrap();
    let first = owner.lease(CpuPermission::Read).unwrap();
    let charged = domain.snapshot().resources;
    assert!(matches!(
        owner.lease(CpuPermission::Read),
        Err(CpuError::Quota(_))
    ));
    assert!(matches!(
        first.reborrow(CpuPermission::Read),
        Err(CpuError::Quota(_))
    ));
    assert_eq!(domain.snapshot().resources, charged);
    assert_eq!(first.fetch_add(1, Order::Relaxed).unwrap(), 17);
    assert_eq!(owner.load(Order::Acquire).unwrap(), 18);
    drop((first, owner));
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn lease_metadata_failure_never_publishes_partial_authority() {
    let domain = domain();
    let owner = CpuAtomicCell::new(&domain, 29i64).unwrap();
    let remaining = domain.limits().metadata_bytes - domain.snapshot().resources.metadata_bytes;
    let hold = domain
        .reserve(Resources {
            metadata_bytes: remaining,
            ..Resources::default()
        })
        .unwrap();
    let full = domain.snapshot().resources;
    assert!(matches!(
        owner.lease(CpuPermission::Write),
        Err(CpuError::Quota(_))
    ));
    assert_eq!(domain.snapshot().resources, full);
    assert_eq!(owner.fetch_add(1, Order::Relaxed).unwrap(), 29);
    drop(hold);
    let lease = owner.lease(CpuPermission::Write).unwrap();
    assert_eq!(lease.load(Order::Relaxed).unwrap(), 30);
}

#[test]
fn exhausted_work_rejects_all_mutations_before_canonical_access() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    let process = CpuAtomicCell::new(&domain, 37i64).unwrap();
    let lease = process.lease(CpuPermission::Read).unwrap();
    let local = CpuThreadAtomicCell::new(&domain, 41i64).unwrap();
    let remaining = domain.limits().work - domain.snapshot().work;
    domain.debit_work(remaining).unwrap();
    let exhausted = domain.snapshot();
    assert!(matches!(
        process.fetch_add(9, Order::Relaxed),
        Err(CpuCellError::Domain(CpuError::Quota("work"))),
    ));
    assert!(matches!(
        lease.compare_exchange(37, 0, Order::SeqCst, Order::SeqCst),
        Err(CpuCellError::Domain(CpuError::Quota("work"))),
    ));
    assert!(matches!(
        local.store(0, Order::Release),
        Err(CpuCellError::Domain(CpuError::Quota("work"))),
    ));
    assert!(matches!(
        lease.reborrow(CpuPermission::Read),
        Err(CpuError::Quota("work"))
    ));
    assert!(matches!(
        CpuAtomicCell::new(&domain, 99i32),
        Err(CpuError::Quota("work"))
    ));
    assert!(matches!(
        CpuThreadAtomicCell::new(&domain, 99i32),
        Err(CpuError::Quota("work"))
    ));
    assert_eq!(domain.snapshot(), exhausted);
    // Inspect the canonical cells only inside this private test. The public
    // accessors must continue rejecting, without spending or refunding work.
    assert_eq!(process.backing.load(Order::Relaxed), Ok(37));
    assert_eq!(local.cell.load(Order::Relaxed), Ok(41));
    drop((process, lease, local));
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn native_storage_does_not_change_nominal_descriptors_or_legacy_authority() {
    use crate::ast::Type;
    use crate::type_context::{RawTypeTable, TypeContext, TypeContextLimits, TypeDefinition};

    for scalar in [Type::I32, Type::I64, Type::Bool] {
        let context = TypeContext::validate(
            &RawTypeTable {
                types: vec![
                    TypeDefinition::ProcessAtomic { scalar },
                    TypeDefinition::ThreadAtomic { scalar },
                ],
            },
            &TypeContextLimits::default(),
        )
        .unwrap();
        assert_eq!(
            context.cpu_atomic(Type::Defined(0)),
            Some((Scope::Process, scalar))
        );
        assert_eq!(
            context.cpu_atomic(Type::Defined(1)),
            Some((Scope::Thread, scalar))
        );
        assert_ne!(
            context.hash_of(Type::Defined(0)),
            context.hash_of(Type::Defined(1))
        );
        let process = context.capabilities(&context.type_id(0).unwrap()).unwrap();
        let thread = context.capabilities(&context.type_id(1).unwrap()).unwrap();
        assert!(!process.copy && process.transfer && process.share);
        assert!(!thread.copy && !thread.transfer && !thread.share);
        assert!(context.executable_owner(Type::Defined(0)).is_err());
        assert!(context.executable_owner(Type::Defined(1)).is_err());
        assert!(
            context
                .ownership_shape(Type::Defined(0), Default::default())
                .is_err()
        );
        assert!(
            context
                .ownership_shape(Type::Defined(1), Default::default())
                .is_err()
        );
    }
}
