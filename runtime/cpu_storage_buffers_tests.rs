use super::*;
use crate::cpu_domain::CpuLimits;
use std::sync::Barrier;
use std::thread;

fn domain() -> Arc<CpuDomain> {
    CpuDomain::new(CpuLimits::default()).unwrap()
}

fn address(buffer: &CpuBuffer) -> usize {
    let _access = buffer.core.owner_exclusive().unwrap();
    lock(&buffer.storage).values.as_ptr() as usize
}

fn values(buffer: &CpuBuffer) -> Vec<i64> {
    (0..buffer.len())
        .map(|index| buffer.get(index).unwrap())
        .collect()
}

#[test]
fn owner_and_lease_derive_native_thread_traits_and_moves_preserve_original_allocation() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<CpuBuffer>();
    send_sync::<CpuBufferLease>();

    let domain = domain();
    let baseline = domain.snapshot().resources;
    let mut input = Vec::with_capacity(19);
    input.extend([i64::MIN, 0, i64::MAX]);
    let pointer = input.as_ptr() as usize;
    let capacity = input.capacity();
    let buffer = CpuBuffer::new(&domain, input).unwrap();
    let root = buffer.root_id();
    assert_eq!(address(&buffer), pointer);
    assert_eq!(buffer.capacity(), capacity);
    assert_eq!(buffer.len(), 3);
    assert!(!buffer.is_empty());
    let buffer = thread::spawn(move || {
        assert_eq!(buffer.root_id(), root);
        assert_eq!(address(&buffer), pointer);
        assert_eq!(buffer.capacity(), capacity);
        assert_eq!(buffer.get(0).unwrap(), i64::MIN);
        buffer.set(1, -73).unwrap();
        buffer
    })
    .join()
    .unwrap();
    assert_eq!(address(&buffer), pointer);
    assert_eq!(values(&buffer), [i64::MIN, -73, i64::MAX]);
    drop(buffer);
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn disjoint_exclusive_leases_write_on_two_real_threads() {
    let domain = domain();
    let buffer = CpuBuffer::new(&domain, vec![0; 64]).unwrap();
    let root = buffer.root_id();
    let left = buffer.lease(CpuPermission::Write, 0..32).unwrap();
    let right = buffer.lease(CpuPermission::Write, 32..64).unwrap();
    assert_eq!(left.root_id(), root);
    assert_eq!(right.root_id(), root);
    assert_eq!(left.permission(), CpuPermission::Write);
    assert_eq!(right.range(), 32..64);
    let start = Barrier::new(2);
    thread::scope(|scope| {
        let start = &start;
        let left = scope.spawn(move || {
            start.wait();
            for round in 0..8 {
                for index in 0..left.len() {
                    left.set(index, round * 100 + index as i64).unwrap();
                }
            }
            left
        });
        let right = scope.spawn(move || {
            start.wait();
            for round in 0..8 {
                for index in 0..right.len() {
                    right.set(index, -(round * 100 + index as i64)).unwrap();
                }
            }
            right
        });
        let left = left.join().unwrap();
        let right = right.join().unwrap();
        assert_eq!(left.get(31).unwrap(), 731);
        assert_eq!(right.get(31).unwrap(), -731);
        drop((left, right));
    });
    for index in 0..32 {
        assert_eq!(buffer.get(index).unwrap(), 700 + index as i64);
        assert_eq!(buffer.get(index + 32).unwrap(), -(700 + index as i64));
    }
}

#[test]
fn overlapping_claims_and_owner_access_reject_without_mutation() {
    let domain = domain();
    let buffer = CpuBuffer::new(&domain, vec![10, 20, 30, 40]).unwrap();
    let writer = buffer.lease(CpuPermission::Write, 1..3).unwrap();
    assert!(buffer.lease(CpuPermission::Read, 0..2).is_err());
    assert!(buffer.lease(CpuPermission::Write, 2..4).is_err());
    assert!(buffer.get(1).is_err());
    assert!(buffer.set(1, 999).is_err());
    assert_eq!(writer.get(0).unwrap(), 20);
    assert_eq!(writer.get(1).unwrap(), 30);
    buffer.set(0, 11).unwrap();
    assert_eq!(buffer.get(3).unwrap(), 40);
    drop(writer);
    let first = buffer.lease(CpuPermission::Read, 0..3).unwrap();
    let second = buffer.lease(CpuPermission::Read, 1..4).unwrap();
    assert_eq!(buffer.get(1).unwrap(), 20);
    assert!(buffer.set(1, 999).is_err());
    assert!(first.set(1, 999).is_err());
    assert!(first.reborrow(CpuPermission::Write, 1..2).is_err());
    assert!(buffer.lease(CpuPermission::Write, 2..3).is_err());
    assert_eq!(second.get(0).unwrap(), 20);
    drop((first, second));
    assert_eq!(values(&buffer), [11, 20, 30, 40]);
}

#[test]
fn checked_element_ranges_and_empty_claims_preserve_boundaries() {
    let domain = domain();
    let mut buffer = CpuBuffer::new(&domain, vec![3, 5, 8]).unwrap();
    let pointer = address(&buffer);
    let capacity = buffer.capacity();
    for range in [
        3..4,
        Range { start: 2, end: 1 },
        0..usize::MAX,
        usize::MAX..usize::MAX,
    ] {
        assert!(buffer.lease(CpuPermission::Read, range).is_err());
    }
    assert!(buffer.get(3).is_err());
    assert!(buffer.set(3, 99).is_err());
    assert!(buffer.get(usize::MAX).is_err());
    assert!(buffer.set(usize::MAX, 99).is_err());
    for permission in [CpuPermission::Read, CpuPermission::Write] {
        let empty = buffer.lease(permission, 3..3).unwrap();
        assert_eq!(empty.len(), 0);
        assert!(empty.is_empty());
        assert!(empty.get(0).is_err());
        assert!(empty.set(0, 99).is_err());
        assert!(empty.get(usize::MAX).is_err());
        assert!(buffer.resize(3, 0).is_err());
        assert!(buffer.resize(0, 0).is_err());
        assert!(buffer.resize(capacity + 1, 0).is_err());
        assert_eq!(buffer.len(), 3);
        assert_eq!(buffer.capacity(), capacity);
        drop(empty);
    }
    assert_eq!(address(&buffer), pointer);
    assert_eq!(values(&buffer), [3, 5, 8]);
    buffer.resize(0, 0).unwrap();
    assert!(buffer.is_empty());
    assert_eq!(buffer.capacity(), capacity);
    assert!(buffer.get(0).is_err());
    let empty = buffer.lease(CpuPermission::Read, 0..0).unwrap();
    assert!(empty.is_empty());
}

#[test]
fn relative_indices_absolute_subranges_and_retired_parent_obey_lineage() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    let mut buffer = CpuBuffer::new(&domain, vec![1, 2, 3, 4, 5, 6]).unwrap();
    let parent = buffer.lease(CpuPermission::Write, 1..5).unwrap();
    assert_eq!(parent.len(), 4);
    assert_eq!(parent.get(0).unwrap(), 2);
    assert_eq!(parent.get(3).unwrap(), 5);
    assert!(parent.get(4).is_err());
    assert!(parent.set(usize::MAX, 9).is_err());
    assert!(parent.reborrow(CpuPermission::Read, 0..2).is_err());
    assert!(parent.reborrow(CpuPermission::Read, 4..6).is_err());
    let child = parent.reborrow(CpuPermission::Write, 2..4).unwrap();
    assert_eq!(child.range(), 2..4);
    assert_eq!(child.root_id(), buffer.root_id());
    assert!(parent.get(1).is_err());
    assert!(parent.set(1, 99).is_err());
    parent.set(0, 12).unwrap();
    child.set(0, 23).unwrap();
    child.set(1, 34).unwrap();
    drop(parent);
    buffer.set(1, 102).unwrap();
    buffer.set(4, 105).unwrap();
    assert!(buffer.set(2, 999).is_err());
    assert!(buffer.resize(6, 0).is_err());
    assert_eq!(child.get(0).unwrap(), 23);
    assert_eq!(child.get(1).unwrap(), 34);
    assert!(domain.snapshot().resources.loans >= 2);
    drop(child);
    buffer.resize(6, 0).unwrap();
    assert_eq!(values(&buffer), [1, 102, 23, 34, 105, 6]);
    drop(buffer);
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn read_children_allow_parent_reads_but_block_parent_writes() {
    let domain = domain();
    let buffer = CpuBuffer::new(&domain, vec![7, 11, 13]).unwrap();
    let parent = buffer.lease(CpuPermission::Write, 0..3).unwrap();
    let child = parent.reborrow(CpuPermission::Read, 1..2).unwrap();
    let sibling = parent.reborrow(CpuPermission::Read, 1..2).unwrap();
    assert_eq!(parent.get(1).unwrap(), 11);
    assert!(parent.set(1, 77).is_err());
    assert!(child.set(0, 77).is_err());
    parent.set(0, 17).unwrap();
    assert_eq!(sibling.get(0).unwrap(), 11);
    drop((child, sibling));
    parent.set(1, 19).unwrap();
    drop(parent);
    assert_eq!(values(&buffer), [17, 19, 13]);
}

#[test]
fn resize_preserves_root_reuses_capacity_and_reconciles_replacement_charge() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    let mut input = Vec::with_capacity(8);
    input.extend([2, 3, 5]);
    let mut buffer = CpuBuffer::new(&domain, input).unwrap();
    let root = buffer.root_id();
    let pointer = address(&buffer);
    let capacity = buffer.capacity();
    buffer.resize(capacity, 41).unwrap();
    assert_eq!(address(&buffer), pointer);
    assert_eq!(buffer.capacity(), capacity);
    assert_eq!(buffer.get(2).unwrap(), 5);
    assert_eq!(buffer.get(capacity - 1).unwrap(), 41);
    buffer.resize(2, 0).unwrap();
    assert_eq!(address(&buffer), pointer);
    assert_eq!(buffer.capacity(), capacity);
    buffer.resize(capacity + 5, i64::MIN).unwrap();
    assert_eq!(buffer.root_id(), root);
    assert_ne!(address(&buffer), pointer);
    assert!(buffer.capacity() >= capacity + 5);
    assert_eq!(buffer.len(), capacity + 5);
    assert_eq!(buffer.get(0).unwrap(), 2);
    assert_eq!(buffer.get(1).unwrap(), 3);
    for index in 2..buffer.len() {
        assert_eq!(buffer.get(index).unwrap(), i64::MIN);
    }
    assert_eq!(
        domain.snapshot().resources.payload_bytes - baseline.payload_bytes,
        buffer.capacity() * size_of::<i64>()
    );
    let lease = buffer.lease(CpuPermission::Read, 0..buffer.len()).unwrap();
    drop(buffer);
    assert_eq!(lease.root_id(), root);
    assert_eq!(lease.get(2).unwrap(), i64::MIN);
    drop(lease);
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn failed_resize_admits_old_plus_new_peak_and_changes_no_backing_state() {
    let domain = CpuDomain::new(CpuLimits {
        payload_bytes: 64,
        ..CpuLimits::default()
    })
    .unwrap();
    let mut input = Vec::with_capacity(4);
    input.extend([13, 21, 34]);
    let mut buffer = CpuBuffer::new(&domain, input).unwrap();
    let pointer = address(&buffer);
    let capacity = buffer.capacity();
    let root = buffer.root_id();
    let before = domain.snapshot().resources;
    assert!(matches!(
        buffer.resize(6, 55),
        Err(CpuError::Quota("payload_bytes"))
    ));
    assert_eq!(domain.snapshot().resources, before);
    assert_eq!(buffer.root_id(), root);
    assert_eq!(buffer.len(), 3);
    assert_eq!(buffer.capacity(), capacity);
    assert_eq!(address(&buffer), pointer);
    assert_eq!(values(&buffer), [13, 21, 34]);
    buffer.resize(4, 55).unwrap();
    assert_eq!(address(&buffer), pointer);
    assert_eq!(values(&buffer), [13, 21, 34, 55]);
}

#[test]
fn work_failure_precedes_in_place_initialization_and_leaves_values_unchanged() {
    let domain = CpuDomain::new(CpuLimits {
        work: 32,
        ..CpuLimits::default()
    })
    .unwrap();
    let mut input = Vec::with_capacity(128);
    input.extend([89, 144]);
    let mut buffer = CpuBuffer::new(&domain, input).unwrap();
    let pointer = address(&buffer);
    let before = domain.snapshot().resources;
    assert!(matches!(
        buffer.resize(100, 0),
        Err(CpuError::Quota("work"))
    ));
    assert_eq!(buffer.len(), 2);
    assert_eq!(buffer.capacity(), 128);
    assert_eq!(domain.snapshot().resources, before);
    assert_eq!(address(&buffer), pointer);
    assert_eq!(values(&buffer), [89, 144]);
}

#[test]
fn rejected_constructors_return_original_values_address_and_spare_capacity() {
    for limits in [
        CpuLimits {
            roots: 0,
            ..CpuLimits::default()
        },
        CpuLimits {
            payload_bytes: 8,
            ..CpuLimits::default()
        },
    ] {
        let domain = CpuDomain::new(limits).unwrap();
        let baseline = domain.snapshot().resources;
        let mut input = Vec::with_capacity(9);
        input.extend([i64::MIN, i64::MAX]);
        let pointer = input.as_ptr() as usize;
        let capacity = input.capacity();
        let rejected = CpuBuffer::new(&domain, input).unwrap_err();
        assert!(matches!(rejected.error, CpuError::Quota(_)));
        assert_eq!(rejected.input.as_ptr() as usize, pointer);
        assert_eq!(rejected.input.capacity(), capacity);
        assert_eq!(rejected.input, [i64::MIN, i64::MAX]);
        assert_eq!(domain.snapshot().resources, baseline);
    }
}

#[test]
fn backing_metadata_quota_failure_recovers_input_after_root_admission() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    let probe = RootCore::new(&domain, 0).unwrap();
    let root_metadata = domain.snapshot().resources.metadata_bytes - baseline.metadata_bytes;
    drop(probe);
    let held = domain
        .reserve(Resources {
            metadata_bytes: domain.limits().metadata_bytes
                - baseline.metadata_bytes
                - root_metadata,
            ..Resources::default()
        })
        .unwrap();
    let before = domain.snapshot().resources;
    let mut input = Vec::with_capacity(11);
    input.extend([4, 8]);
    let pointer = input.as_ptr() as usize;
    let capacity = input.capacity();
    let rejected = CpuBuffer::new(&domain, input).unwrap_err();
    assert!(matches!(rejected.error, CpuError::Quota("metadata_bytes")));
    assert_eq!(rejected.input.as_ptr() as usize, pointer);
    assert_eq!(rejected.input.capacity(), capacity);
    assert_eq!(rejected.input, [4, 8]);
    assert_eq!(domain.snapshot().resources, before);
    drop(held);
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn extracted_lease_pins_backing_and_all_metadata_until_last_real_drop() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    let retained = crate::test_allocator::RetainedBytes::new();
    let mut input = Vec::with_capacity(257);
    input.extend([233, 377, 610]);
    let capacity_bytes = input.capacity() * size_of::<i64>();
    let buffer = CpuBuffer::new(&domain, input).unwrap();
    let root = buffer.root_id();
    let parent = buffer.lease(CpuPermission::Write, 0..3).unwrap();
    let lease = parent.reborrow(CpuPermission::Read, 1..3).unwrap();
    drop(parent);
    drop(buffer);
    let pinned = domain.snapshot().resources;
    assert_eq!(pinned.roots - baseline.roots, 1);
    assert!(pinned.loans - baseline.loans >= 2);
    assert_eq!(
        pinned.payload_bytes - baseline.payload_bytes,
        capacity_bytes
    );
    let physical = retained.bytes();
    let charged = pinned.payload_bytes - baseline.payload_bytes + pinned.metadata_bytes
        - baseline.metadata_bytes;
    assert!(physical > 0);
    assert!(
        physical <= charged as i128,
        "{physical} bytes survive but only {charged} bytes stay charged"
    );
    assert_eq!(lease.root_id(), root);
    assert_eq!(lease.get(0).unwrap(), 377);
    assert_eq!(lease.get(1).unwrap(), 610);
    drop(lease);
    assert_eq!(domain.snapshot().resources, baseline);
    assert_eq!(retained.bytes(), 0);
}

#[test]
fn extracted_write_lease_survives_owner_drop_and_moves_to_real_thread() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    let buffer = CpuBuffer::new(&domain, vec![1, 2, 3]).unwrap();
    let root = buffer.root_id();
    let lease = buffer.lease(CpuPermission::Write, 1..3).unwrap();
    drop(buffer);
    let lease = thread::spawn(move || {
        assert_eq!(lease.root_id(), root);
        lease.set(0, 987).unwrap();
        assert_eq!(lease.get(0).unwrap(), 987);
        assert_eq!(lease.get(1).unwrap(), 3);
        lease
    })
    .join()
    .unwrap();
    assert_eq!(domain.snapshot().resources.roots, baseline.roots + 1);
    assert_eq!(lease.get(0).unwrap(), 987);
    drop(lease);
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn allocation_failure_refunds_precharge_without_mutating_existing_buffer() {
    let domain = domain();
    let mut buffer = CpuBuffer::new(&domain, vec![1597, 2584]).unwrap();
    let pointer = address(&buffer);
    let capacity = buffer.capacity();
    let root = buffer.root_id();
    let before = domain.snapshot().resources;
    crate::test_allocator::fail_after(Some(0));
    let result = buffer.resize(capacity + 100, 0);
    crate::test_allocator::fail_after(None);
    assert!(matches!(result, Err(CpuError::Quota("payload_bytes"))));
    assert_eq!(domain.snapshot().resources, before);
    assert_eq!(buffer.root_id(), root);
    assert_eq!(buffer.capacity(), capacity);
    assert_eq!(buffer.len(), 2);
    assert_eq!(address(&buffer), pointer);
    assert_eq!(values(&buffer), [1597, 2584]);
}

#[test]
fn lease_moves_keep_original_vector_allocation_after_owner_retirement() {
    let domain = domain();
    let mut input = Vec::with_capacity(73);
    input.extend([4181, 6765, 10946]);
    let pointer = input.as_ptr() as usize;
    let capacity = input.capacity();
    let buffer = CpuBuffer::new(&domain, input).unwrap();
    let lease = buffer.lease(CpuPermission::Write, 1..3).unwrap();
    drop(buffer);
    let lease = thread::spawn(move || {
        {
            let _access = lease.claim.access(CpuPermission::Read, 1..3).unwrap();
            let data = lock(&lease.storage);
            assert_eq!(data.values.as_ptr() as usize, pointer);
            assert_eq!(data.values.capacity(), capacity);
        }
        lease.set(0, i64::MAX).unwrap();
        lease
    })
    .join()
    .unwrap();
    assert_eq!(lease.get(0).unwrap(), i64::MAX);
    assert_eq!(lease.get(1).unwrap(), 10946);
}

#[test]
fn empty_input_needs_no_payload_allowance_and_huge_resize_is_bounded() {
    let domain = CpuDomain::new(CpuLimits {
        payload_bytes: 0,
        ..CpuLimits::default()
    })
    .unwrap();
    let baseline = domain.snapshot().resources;
    let mut buffer = CpuBuffer::new(&domain, Vec::new()).unwrap();
    let root = buffer.root_id();
    assert!(buffer.is_empty());
    assert_eq!(buffer.capacity(), 0);
    assert!(buffer.resize(usize::MAX, i64::MAX).is_err());
    assert!(buffer.resize(1, i64::MIN).is_err());
    assert_eq!(buffer.root_id(), root);
    assert!(buffer.is_empty());
    assert_eq!(buffer.capacity(), 0);
    assert_eq!(
        domain.snapshot().resources.payload_bytes,
        baseline.payload_bytes
    );
    buffer.resize(0, 0).unwrap();
    let empty = buffer.lease(CpuPermission::Write, 0..0).unwrap();
    drop(buffer);
    assert!(empty.is_empty());
    assert!(empty.get(0).is_err());
    drop(empty);
    assert_eq!(domain.snapshot().resources, baseline);
}
