use super::*;
use crate::cpu_domain::CpuLimits;

fn domain() -> Arc<CpuDomain> {
    CpuDomain::new(CpuLimits::default()).unwrap()
}

#[test]
fn disjoint_exclusive_claims_do_not_exclude_unrelated_owner_ranges() {
    let domain = domain();
    let root = RootCore::new(&domain, 12).unwrap();
    let left = root.lease(CpuPermission::Write, 0..4).unwrap();
    let right = root.lease(CpuPermission::Write, 8..12).unwrap();
    assert!(root.owner_access(CpuPermission::Read, 2..3).is_err());
    assert!(root.owner_access(CpuPermission::Write, 4..8).is_ok());
    assert!(left.access(CpuPermission::Write, 1..4).is_ok());
    assert!(right.access(CpuPermission::Write, 8..9).is_ok());
    assert!(left.access(CpuPermission::Write, 3..5).is_err());
    assert!(root.lease(CpuPermission::Read, 3..5).is_err());
    drop((left, right));
    assert!(root.owner_exclusive().is_ok());
}

#[test]
fn read_delegation_cannot_escalate_or_write_through_a_shared_child() {
    let domain = domain();
    let root = RootCore::new(&domain, 8).unwrap();
    let parent = root.lease(CpuPermission::Write, 0..8).unwrap();
    let child = parent.reborrow(CpuPermission::Read, 2..6).unwrap();
    assert!(parent.access(CpuPermission::Read, 2..3).is_ok());
    assert!(parent.access(CpuPermission::Write, 2..3).is_err());
    assert!(parent.access(CpuPermission::Write, 0..2).is_ok());
    assert!(child.reborrow(CpuPermission::Write, 2..3).is_err());
    assert!(child.reborrow(CpuPermission::Read, 1..3).is_err());
    assert!(child.access(CpuPermission::Read, 2..6).is_ok());
}

#[test]
fn retired_parent_keeps_lineage_charged_but_not_false_range_protection() {
    let domain = domain();
    let root = RootCore::new(&domain, 16).unwrap();
    let parent = root.lease(CpuPermission::Write, 0..16).unwrap();
    let child = parent.reborrow(CpuPermission::Write, 4..8).unwrap();
    drop(parent);
    assert_eq!(domain.snapshot().resources.loans, 2);
    assert!(root.owner_access(CpuPermission::Write, 8..16).is_ok());
    assert!(root.owner_access(CpuPermission::Read, 5..6).is_err());
    assert!(root.owner_exclusive().is_err());
    assert!(child.access(CpuPermission::Write, 4..8).is_ok());
    drop(child);
    assert_eq!(domain.snapshot().resources.loans, 0);
    assert!(root.owner_exclusive().is_ok());
}

#[test]
fn reused_slot_rejects_stale_generation_before_access() {
    let domain = domain();
    let root = RootCore::new(&domain, 2).unwrap();
    let first = root.lease(CpuPermission::Read, 0..2).unwrap();
    let stale = first.key;
    drop(first);
    let current = root.lease(CpuPermission::Read, 0..2).unwrap();
    assert_eq!(stale.slot, current.key.slot);
    assert_ne!(stale.generation, current.key.generation);
    assert!(matches!(
        root.access(Some(stale), CpuPermission::Read, 0..1),
        Err(CpuError::Closed)
    ));
    assert!(current.access(CpuPermission::Read, 0..1).is_ok());
}

#[test]
fn conflict_and_loan_quota_rejection_leave_existing_authority_intact() {
    let domain = CpuDomain::new(CpuLimits {
        loans: 1,
        ..CpuLimits::default()
    })
    .unwrap();
    let root = RootCore::new(&domain, 8).unwrap();
    let first = root.lease(CpuPermission::Write, 0..4).unwrap();
    assert!(matches!(
        root.lease(CpuPermission::Read, 4..8),
        Err(CpuError::Quota(_))
    ));
    assert_eq!(domain.snapshot().resources.loans, 1);
    assert!(first.access(CpuPermission::Write, 0..4).is_ok());
    drop(first);
    let next = root.lease(CpuPermission::Write, 4..8).unwrap();
    assert!(next.access(CpuPermission::Write, 4..8).is_ok());
}

#[test]
fn empty_claim_still_prevents_reshape_and_range_arithmetic_rejects() {
    let domain = domain();
    let root = RootCore::new(&domain, 0).unwrap();
    let empty = root.lease(CpuPermission::Read, 0..0).unwrap();
    assert!(root.owner_exclusive().is_err());
    assert!(root.lease(CpuPermission::Read, 1..1).is_err());
    drop(empty);
    root.owner_exclusive().unwrap().set_extent(4);
    assert!(root.owner_access(CpuPermission::Read, 3..4).is_ok());
    assert!(
        root.owner_access(CpuPermission::Read, 4..usize::MAX)
            .is_err()
    );
    let reversed = Range { start: 3, end: 2 };
    assert!(root.owner_access(CpuPermission::Read, reversed).is_err());
}

#[test]
fn native_lease_pins_root_and_retires_last_charge_after_owner_drop() {
    let domain = domain();
    let before = domain.snapshot().resources;
    let root = RootCore::new(&domain, 8).unwrap();
    let id = root.id();
    let lease = root.lease(CpuPermission::Write, 0..8).unwrap();
    drop(root);
    assert_eq!(domain.snapshot().resources.roots, before.roots + 1);
    std::thread::spawn(move || {
        assert_eq!(lease.root_id(), id);
        assert!(lease.access(CpuPermission::Write, 0..8).is_ok());
    })
    .join()
    .unwrap();
    assert_eq!(domain.snapshot().resources, before);
}

#[test]
fn root_generations_do_not_alias_across_domains_or_retirement() {
    let a = domain();
    let b = domain();
    let first = RootCore::new(&a, 1).unwrap();
    let id = first.id();
    drop(first);
    let same_domain = RootCore::new(&a, 1).unwrap();
    let foreign = RootCore::new(&b, 1).unwrap();
    assert_ne!(id, same_domain.id());
    assert_ne!(id, foreign.id());
    assert_ne!(same_domain.id(), foreign.id());
}

#[test]
fn deep_delegated_retirement_is_iterative_and_allocation_free() {
    let domain = domain();
    let root = RootCore::new(&domain, 1).unwrap();
    let mut leases = Vec::with_capacity(512);
    leases.push(root.lease(CpuPermission::Read, 0..1).unwrap());
    for _ in 1..512 {
        let child = leases
            .last()
            .unwrap()
            .reborrow(CpuPermission::Read, 0..1)
            .unwrap();
        leases.push(child);
    }
    let leaf = leases.pop().unwrap();
    for lease in leases {
        drop(lease);
    }
    assert_eq!(domain.snapshot().resources.loans, 512);
    {
        let _no_alloc = crate::test_allocator::NoAlloc::new();
        drop(leaf);
    }
    assert_eq!(domain.snapshot().resources.loans, 0);
    assert!(root.owner_exclusive().is_ok());
}

#[test]
fn physical_metadata_remains_charged_until_last_native_pin_retires() {
    let domain = domain();
    let baseline = domain.snapshot().resources.metadata_bytes;
    let retained = crate::test_allocator::RetainedBytes::new();
    let root = RootCore::new(&domain, 8).unwrap();
    let lease = root.lease(CpuPermission::Read, 0..8).unwrap();
    let charged = domain.snapshot().resources.metadata_bytes;
    drop(root);
    assert!(retained.bytes() > 0);
    assert!(retained.bytes() <= (charged - baseline) as i128);
    assert_eq!(domain.snapshot().resources.metadata_bytes, charged);
    drop(lease);
    assert_eq!(retained.bytes(), 0);
    assert_eq!(domain.snapshot().resources.metadata_bytes, baseline);
}

#[test]
fn failed_metadata_admission_recovers_original_charged_input() {
    let domain = domain();
    let remaining = domain.limits().metadata_bytes - domain.snapshot().resources.metadata_bytes;
    let _hold = domain
        .reserve(Resources {
            metadata_bytes: remaining,
            ..Resources::default()
        })
        .unwrap();
    let baseline = domain.snapshot().resources;
    let input = String::from("original\0payload");
    let address = input.as_ptr();
    let rejected = Charged::new(&domain, input, Resources::default()).unwrap_err();
    assert!(matches!(rejected.error, CpuError::Quota(_)));
    assert_eq!(rejected.input.as_ptr(), address);
    assert_eq!(rejected.input, "original\0payload");
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn an_empty_interior_claim_has_no_conflicting_elements() {
    let domain = domain();
    let root = RootCore::new(&domain, 8).unwrap();
    let writer = root.lease(CpuPermission::Write, 0..8).unwrap();
    let empty = root.lease(CpuPermission::Read, 4..4).unwrap();
    assert!(writer.access(CpuPermission::Write, 0..8).is_ok());
    assert!(empty.access(CpuPermission::Read, 4..4).is_ok());
    assert!(root.owner_exclusive().is_err());
    drop(writer);
    assert!(root.owner_access(CpuPermission::Write, 0..8).is_ok());
    assert!(root.owner_exclusive().is_err());
    drop(empty);
    assert!(root.owner_exclusive().is_ok());
}

#[test]
fn simultaneous_parent_child_drop_retires_each_claim_once() {
    let domain = domain();
    let root = RootCore::new(&domain, 8).unwrap();
    let parent = root.lease(CpuPermission::Write, 0..8).unwrap();
    let child = parent.reborrow(CpuPermission::Read, 0..8).unwrap();
    let pause = Arc::new(std::sync::Barrier::new(2));
    let parent_pause = Arc::clone(&pause);
    let thread = std::thread::spawn(move || {
        RETIRE_AFTER_MARK.with(|slot| slot.set(Some(parent_pause)));
        drop(parent);
    });
    pause.wait();
    // Parent has marked itself dead and released the gate. Actual child Drop
    // now retires both records before the parent's own sweep resumes.
    drop(child);
    pause.wait();
    thread.join().unwrap();
    assert_eq!(domain.snapshot().resources.loans, 0);
    assert!(root.owner_exclusive().is_ok());
}

#[test]
fn native_read_operation_gates_overlap_before_either_operation_retires() {
    use std::sync::mpsc;
    use std::time::Duration;

    let root = RootCore::new(&domain(), 1).unwrap();
    let first_root = root.clone();
    let second_root = root.clone();
    let (held, holding) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let (attempt, attempting) = mpsc::channel();
    let (entered, entering) = mpsc::channel();
    let first = std::thread::spawn(move || {
        let _access = first_root.owner_access(CpuPermission::Read, 0..1).unwrap();
        held.send(()).unwrap();
        released.recv().unwrap();
    });
    holding.recv().unwrap();
    let second = std::thread::spawn(move || {
        attempt.send(()).unwrap();
        let _access = second_root.owner_access(CpuPermission::Read, 0..1).unwrap();
        entered.send(()).unwrap();
    });
    attempting.recv().unwrap();
    let overlapped = entering.recv_timeout(Duration::from_secs(2)).is_ok();
    // Release and join both real operations even when the old exclusive gate
    // cannot admit the second reader. A regression must fail, not deadlock.
    release.send(()).unwrap();
    let first_result = first.join();
    let second_result = second.join();
    first_result.unwrap();
    second_result.unwrap();
    assert!(overlapped, "read-only native operation gates serialized");
    assert!(root.owner_exclusive().is_ok());
}

#[test]
fn inline_atomic_bool_backing_is_fully_charged_through_its_last_physical_pin() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    let retained = crate::test_allocator::RetainedBytes::new();
    let backing = Charged::new_with_inline_payload(
        &domain,
        crate::cpu_atomic::Atomic::new(false),
        Resources::default(),
        std::mem::size_of::<bool>(),
    )
    .map_err(|rejected| rejected.error)
    .unwrap();
    let charged = domain.snapshot().resources;
    let physical_debit = charged.metadata_bytes - baseline.metadata_bytes + charged.payload_bytes
        - baseline.payload_bytes;
    assert!(retained.bytes() <= physical_debit as i128);
    assert_eq!(charged.payload_bytes - baseline.payload_bytes, 1);
    let pin = backing.clone();
    drop(backing);
    assert_eq!(domain.snapshot().resources, charged);
    pin.store(true, crate::cpu_atomic_contract::Order::SeqCst)
        .unwrap();
    assert!(pin.load(crate::cpu_atomic_contract::Order::SeqCst).unwrap());
    drop(pin);
    assert_eq!(retained.bytes(), 0);
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn failed_charged_extraction_preserves_the_exact_pin_and_paired_debit() {
    let domain = domain();
    let before = domain.snapshot().resources;
    let charged = Charged::new(&domain, String::from("kept"), Resources::default()).unwrap();
    let address = charged.as_ptr();
    let pin = charged.clone();
    let admitted = domain.snapshot().resources;
    let charged = match charged.try_into_retired() {
        Ok(_) => panic!("a shared backing cannot be consumed"),
        Err(charged) => charged,
    };
    assert_eq!(charged.as_ptr(), address);
    assert_eq!(&**charged, "kept");
    assert_eq!(domain.snapshot().resources, admitted);
    drop(pin);
    let mut retired = match charged.try_into_retired() {
        Ok(retired) => retired,
        Err(_) => panic!("the final backing must be recoverable"),
    };
    assert_eq!(retired.get_mut().as_ptr(), address);
    assert_eq!(domain.snapshot().resources, admitted);
    drop(retired);
    assert_eq!(domain.snapshot().resources, before);
}
