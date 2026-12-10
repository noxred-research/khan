use super::*;
use crate::cpu_domain::CpuLimits;

fn domain() -> Arc<CpuDomain> {
    CpuDomain::new(CpuLimits::default()).unwrap()
}

#[test]
fn text_adoption_moves_and_kind_roundtrips_keep_original_allocation() {
    let domain = domain();
    let mut input = String::with_capacity(137);
    input.push_str("native\0é🦀");
    let address = input.as_ptr() as usize;
    let capacity = input.capacity();
    let owner = CpuText::new(&domain, input).unwrap();
    let root = owner.root_id();
    assert_eq!(owner.capacity(), capacity);
    assert_eq!(domain.snapshot().resources.payload_bytes, capacity);
    let owner = std::thread::spawn(move || owner).join().unwrap();
    assert_eq!(owner.root_id(), root);
    let lease = owner.lease(0..owner.len()).unwrap();
    assert_eq!(lease.as_str().unwrap(), "native\0é🦀");
    assert_eq!(lease.as_str().unwrap().as_ptr() as usize, address);
    assert_eq!(lease.as_slice().unwrap().as_ptr() as usize, address);
    drop(lease);
    let bytes = owner.into_bytes().unwrap();
    assert_eq!(bytes.root_id(), root);
    assert_eq!(bytes.capacity(), capacity);
    let lease = bytes.lease(0..bytes.len()).unwrap();
    assert_eq!(lease.as_slice().unwrap(), "native\0é🦀".as_bytes());
    assert_eq!(lease.as_slice().unwrap().as_ptr() as usize, address);
    drop(lease);
    let text = bytes.into_text().unwrap();
    assert_eq!(text.root_id(), root);
    assert_eq!(text.capacity(), capacity);
    assert_eq!(
        text.lease(0..text.len())
            .unwrap()
            .as_str()
            .unwrap()
            .as_ptr() as usize,
        address
    );
}

#[test]
fn vec_backed_text_roundtrip_keeps_capacity_and_charges_validation_work() {
    let domain = domain();
    let mut input = Vec::with_capacity(211);
    input.extend_from_slice("A\0é🦀Z".as_bytes());
    let address = input.as_ptr() as usize;
    let capacity = input.capacity();
    let len = input.len();
    let bytes = CpuBytes::new(&domain, input).unwrap();
    let root = bytes.root_id();
    let bytes = std::thread::spawn(move || bytes).join().unwrap();
    let text = bytes.into_text().unwrap();
    assert_eq!(text.root_id(), root);
    assert_eq!(text.capacity(), capacity);
    assert!(domain.snapshot().work >= len as u64);
    let lease = text.lease(2..8).unwrap();
    assert_eq!(lease.as_str().unwrap(), "é🦀");
    assert_eq!(lease.as_slice().unwrap().as_ptr() as usize, address + 2);
    let child = lease.sublease(2..6).unwrap();
    assert_eq!(child.range(), 4..8);
    assert_eq!(child.as_str().unwrap(), "🦀");
    drop(child);
    drop(lease);
    let bytes = text.into_bytes().unwrap();
    assert_eq!(bytes.root_id(), root);
    assert_eq!(bytes.capacity(), capacity);
    assert_eq!(
        bytes.lease(0..len).unwrap().as_slice().unwrap().as_ptr() as usize,
        address
    );
}

#[test]
fn malformed_utf8_conversion_recovers_exact_owner_and_allocation() {
    for invalid in [
        vec![0xff],
        vec![0xc0, 0x80],
        vec![0xe2, 0x82],
        vec![0xed, 0xa0, 0x80],
        vec![0xf4, 0x90, 0x80, 0x80],
        vec![b'a', 0, 0x80, b'z'],
    ] {
        let domain = domain();
        let mut input = Vec::with_capacity(127);
        input.extend_from_slice(&invalid);
        let address = input.as_ptr() as usize;
        let capacity = input.capacity();
        let owner = CpuBytes::new(&domain, input).unwrap();
        let root = owner.root_id();
        let resources = domain.snapshot().resources;
        let rejection = owner.into_text().unwrap_err();
        assert!(matches!(rejection.error, CpuError::Invalid("UTF-8")));
        let owner = rejection.input;
        assert_eq!(owner.root_id(), root);
        assert_eq!(owner.capacity(), capacity);
        assert_eq!(domain.snapshot().resources, resources);
        let lease = owner.lease(0..owner.len()).unwrap();
        assert_eq!(lease.as_slice().unwrap(), invalid.as_slice());
        assert_eq!(lease.as_slice().unwrap().as_ptr() as usize, address);
        drop(lease);
        let rejection = owner.into_text().unwrap_err();
        assert_eq!(rejection.input.root_id(), root);
        assert!(domain.snapshot().work >= (invalid.len() * 2) as u64);
    }
}

#[test]
fn text_ranges_enforce_unicode_scalar_boundaries_and_keep_nul() {
    let domain = domain();
    let owner = CpuText::new(&domain, "a\0é𐀀z".to_owned()).unwrap();
    assert_eq!(owner.len(), 9);
    assert!(!owner.is_empty());
    for boundary in [0, 1, 2, 4, 8, 9] {
        let lease = owner.lease(boundary..boundary).unwrap();
        assert!(lease.is_empty());
        assert_eq!(lease.as_str().unwrap(), "");
    }
    for range in [
        3..3,
        5..5,
        6..6,
        7..7,
        0..3,
        4..7,
        10..10,
        Range { start: 5, end: 4 },
        0..usize::MAX,
    ] {
        let before = domain.snapshot().resources;
        assert!(matches!(owner.lease(range), Err(CpuError::Invalid(_))));
        assert_eq!(domain.snapshot().resources, before);
    }
    let lease = owner.lease(1..9).unwrap();
    assert_eq!(lease.as_str().unwrap(), "\0é𐀀z");
    let nul = lease.sublease(0..1).unwrap();
    assert_eq!(nul.as_str().unwrap().as_bytes(), &[0]);
    let scalar = lease.sublease(3..7).unwrap();
    assert_eq!(scalar.range(), 4..8);
    assert_eq!(scalar.as_str().unwrap(), "𐀀");
    for range in [
        2..3,
        3..6,
        9..9,
        Range { start: 4, end: 3 },
        usize::MAX..usize::MAX,
    ] {
        let before = domain.snapshot().resources;
        assert!(matches!(lease.sublease(range), Err(CpuError::Invalid(_))));
        assert_eq!(domain.snapshot().resources, before);
    }
}

#[test]
fn bytes_ranges_check_bounds_and_relative_sublease_coordinates() {
    let domain = domain();
    let owner = CpuBytes::new(&domain, vec![0xff, 0, 1, 2, 3, 4]).unwrap();
    let parent = owner.lease(1..5).unwrap();
    assert_eq!(parent.len(), 4);
    assert!(!parent.is_empty());
    assert_eq!(parent.permission(), CpuPermission::Read);
    let child = parent.sublease(1..3).unwrap();
    assert_eq!(child.range(), 2..4);
    assert_eq!(child.as_slice().unwrap(), &[1, 2]);
    assert_eq!(child.root_id(), owner.root_id());
    let empty = child.sublease(2..2).unwrap();
    assert!(empty.is_empty());
    assert_eq!(empty.range(), 4..4);
    assert_eq!(empty.as_slice().unwrap(), b"");
    for range in [Range { start: 5, end: 4 }, 0..7, usize::MAX..usize::MAX] {
        let before = domain.snapshot().resources;
        assert!(owner.lease(range).is_err());
        assert_eq!(domain.snapshot().resources, before);
    }
    for range in [Range { start: 3, end: 2 }, 0..5, usize::MAX..usize::MAX] {
        let before = domain.snapshot().resources;
        assert!(parent.sublease(range).is_err());
        assert_eq!(domain.snapshot().resources, before);
    }
}

#[test]
fn immutable_claims_overlap_but_exclude_overlapping_writers() {
    let domain = domain();
    let owner = CpuBytes::new(&domain, vec![10, 20, 30, 40, 50, 60]).unwrap();
    let first = owner.lease(1..5).unwrap();
    let second = owner.lease(2..6).unwrap();
    assert_eq!(first.as_slice().unwrap(), &[20, 30, 40, 50]);
    assert_eq!(second.as_slice().unwrap(), &[30, 40, 50, 60]);
    assert!(
        owner
            .storage
            .root
            .owner_access(CpuPermission::Read, 2..3)
            .is_ok()
    );
    assert!(
        owner
            .storage
            .root
            .owner_access(CpuPermission::Write, 2..3)
            .is_err()
    );
    assert!(
        owner
            .storage
            .root
            .lease(CpuPermission::Write, 2..3)
            .is_err()
    );
    assert!(
        owner
            .storage
            .root
            .owner_access(CpuPermission::Write, 0..1)
            .is_ok()
    );
    drop(first);
    drop(second);
    let writer = owner
        .storage
        .root
        .lease(CpuPermission::Write, 2..4)
        .unwrap();
    assert!(owner.lease(3..5).is_err());
    assert!(owner.lease(0..2).is_ok());
    assert!(writer.reborrow(CpuPermission::Read, 2..3).is_ok());
    drop(writer);
    assert_eq!(
        owner.lease(0..6).unwrap().as_slice().unwrap(),
        &[10, 20, 30, 40, 50, 60]
    );
}

#[test]
fn conversion_conflicts_recover_owners_even_for_empty_or_retained_loans() {
    let domain = domain();
    let text = CpuText::new(&domain, "hello".to_owned()).unwrap();
    let root = text.root_id();
    let parent = text.lease(0..5).unwrap();
    let child = parent.sublease(2..2).unwrap();
    drop(parent);
    let rejected = text.into_bytes().unwrap_err();
    let text = rejected.input;
    assert_eq!(text.root_id(), root);
    assert_eq!(child.permission(), CpuPermission::Read);
    assert_eq!(child.as_str().unwrap(), "");
    drop(child);
    let bytes = text.into_bytes().unwrap();
    let lease = bytes.lease(0..0).unwrap();
    let rejected = bytes.into_text().unwrap_err();
    let bytes = rejected.input;
    assert_eq!(bytes.root_id(), root);
    assert_eq!(bytes.len(), 5);
    drop(lease);
    let text = bytes.into_text().unwrap();
    assert_eq!(text.root_id(), root);
    assert_eq!(text.lease(0..5).unwrap().as_str().unwrap(), "hello");
}

#[test]
fn retired_parent_only_protects_surviving_child_range() {
    let domain = domain();
    let owner = CpuBytes::new(&domain, vec![1, 2, 3, 4, 5, 6]).unwrap();
    let parent = owner.lease(0..6).unwrap();
    let child = parent.sublease(2..4).unwrap();
    drop(parent);
    assert!(
        owner
            .storage
            .root
            .owner_access(CpuPermission::Write, 0..2)
            .is_ok()
    );
    assert!(
        owner
            .storage
            .root
            .owner_access(CpuPermission::Write, 4..6)
            .is_ok()
    );
    assert!(
        owner
            .storage
            .root
            .owner_access(CpuPermission::Write, 2..3)
            .is_err()
    );
    assert!(owner.storage.root.owner_exclusive().is_err());
    assert_eq!(child.as_slice().unwrap(), &[3, 4]);
    drop(child);
    assert!(owner.storage.root.owner_exclusive().is_ok());
}

#[test]
fn extracted_cross_thread_child_keeps_payload_root_and_ancestry_charged() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    let mut input = Vec::with_capacity(333);
    input.extend_from_slice(&[10, 20, 30, 40, 50]);
    let address = input.as_ptr() as usize;
    let capacity = input.capacity();
    let owner = CpuBytes::new(&domain, input).unwrap();
    let root = owner.root_id();
    let parent = owner.lease(0..5).unwrap();
    let child = parent.sublease(1..4).unwrap();
    drop(parent);
    drop(owner);
    let live = domain.snapshot().resources;
    assert_eq!(live.payload_bytes, baseline.payload_bytes + capacity);
    assert_eq!(live.roots, baseline.roots + 1);
    assert_eq!(live.loans, baseline.loans + 2);
    assert!(live.metadata_bytes > baseline.metadata_bytes);
    let child = std::thread::spawn(move || {
        assert_eq!(child.root_id(), root);
        assert_eq!(child.as_slice().unwrap(), &[20, 30, 40]);
        assert_eq!(child.as_slice().unwrap().as_ptr() as usize, address + 1);
        let grandchild = child.sublease(1..3).unwrap();
        drop(child);
        assert_eq!(grandchild.as_slice().unwrap(), &[30, 40]);
        grandchild
    })
    .join()
    .unwrap();
    assert_eq!(
        domain.snapshot().resources.payload_bytes,
        baseline.payload_bytes + capacity
    );
    assert_eq!(domain.snapshot().resources.loans, baseline.loans + 3);
    drop(child);
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn text_child_survives_owner_and_parent_drop_across_threads() {
    let domain = domain();
    let baseline = domain.snapshot().resources;
    let mut input = String::with_capacity(99);
    input.push_str("xé\0🦀z");
    let address = input.as_ptr() as usize;
    let owner = CpuText::new(&domain, input).unwrap();
    let root = owner.root_id();
    let parent = owner.lease(1..8).unwrap();
    let child = parent.sublease(2..7).unwrap();
    drop(owner);
    drop(parent);
    std::thread::spawn(move || {
        assert_eq!(child.root_id(), root);
        assert_eq!(child.range(), 3..8);
        assert_eq!(child.as_str().unwrap(), "\0🦀");
        assert_eq!(child.as_str().unwrap().as_ptr() as usize, address + 3);
    })
    .join()
    .unwrap();
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn payload_quota_accounts_spare_capacity_and_recovers_constructor_input() {
    let mut bytes = Vec::with_capacity(64);
    bytes.extend_from_slice(&[7, 0, 9]);
    let address = bytes.as_ptr() as usize;
    let capacity = bytes.capacity();
    let domain = CpuDomain::new(CpuLimits {
        payload_bytes: capacity - 1,
        ..CpuLimits::default()
    })
    .unwrap();
    let baseline = domain.snapshot().resources;
    let rejected = CpuBytes::new(&domain, bytes).unwrap_err();
    assert!(matches!(rejected.error, CpuError::Quota("payload_bytes")));
    assert_eq!(rejected.input, vec![7, 0, 9]);
    assert_eq!(rejected.input.capacity(), capacity);
    assert_eq!(rejected.input.as_ptr() as usize, address);
    assert_eq!(domain.snapshot().resources, baseline);

    let mut text = String::with_capacity(64);
    text.push_str("é\0");
    let address = text.as_ptr() as usize;
    let capacity = text.capacity();
    let rejected = CpuText::new(&domain, text).unwrap_err();
    assert!(matches!(rejected.error, CpuError::Quota("payload_bytes")));
    assert_eq!(rejected.input, "é\0");
    assert_eq!(rejected.input.capacity(), capacity);
    assert_eq!(rejected.input.as_ptr() as usize, address);
    assert_eq!(domain.snapshot().resources, baseline);
}

#[test]
fn root_and_metadata_admission_fail_without_losing_original_input() {
    let domain = CpuDomain::new(CpuLimits {
        roots: 0,
        ..CpuLimits::default()
    })
    .unwrap();
    let baseline = domain.snapshot().resources;
    let input = vec![1, 2, 3];
    let address = input.as_ptr() as usize;
    let rejected = CpuBytes::new(&domain, input).unwrap_err();
    assert!(matches!(rejected.error, CpuError::Quota("roots")));
    assert_eq!(rejected.input.as_ptr() as usize, address);
    assert_eq!(rejected.input, vec![1, 2, 3]);
    assert_eq!(domain.snapshot().resources, baseline);

    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let occupied = domain
        .reserve(Resources {
            metadata_bytes: domain.limits().metadata_bytes
                - domain.snapshot().resources.metadata_bytes,
            ..Resources::default()
        })
        .unwrap();
    let baseline = domain.snapshot().resources;
    let input = "metadata".to_owned();
    let address = input.as_ptr() as usize;
    let rejected = CpuText::new(&domain, input).unwrap_err();
    assert!(matches!(rejected.error, CpuError::Quota("metadata_bytes")));
    assert_eq!(rejected.input.as_ptr() as usize, address);
    assert_eq!(rejected.input, "metadata");
    assert_eq!(domain.snapshot().resources, baseline);
    drop(occupied);
}

#[test]
fn loan_quota_failure_preserves_existing_claim_and_accounting() {
    let domain = CpuDomain::new(CpuLimits {
        loans: 1,
        ..CpuLimits::default()
    })
    .unwrap();
    let owner = CpuBytes::new(&domain, vec![5, 6, 7]).unwrap();
    let parent = owner.lease(0..3).unwrap();
    let before = domain.snapshot().resources;
    assert!(matches!(owner.lease(0..0), Err(CpuError::Quota("loans"))));
    assert!(matches!(
        parent.sublease(1..2),
        Err(CpuError::Quota("loans"))
    ));
    assert_eq!(domain.snapshot().resources, before);
    assert_eq!(parent.as_slice().unwrap(), &[5, 6, 7]);
    drop(parent);
    assert_eq!(owner.lease(1..2).unwrap().as_slice().unwrap(), &[6]);
}

#[test]
fn work_quota_rejects_before_utf8_scan_and_recovers_owner() {
    let domain = CpuDomain::new(CpuLimits {
        work: 128,
        ..CpuLimits::default()
    })
    .unwrap();
    let mut input = Vec::with_capacity(77);
    input.resize(4096, b'x');
    let address = input.as_ptr() as usize;
    let capacity = input.capacity();
    let owner = CpuBytes::new(&domain, input).unwrap();
    let root = owner.root_id();
    let before = domain.snapshot().resources;
    let rejected = owner.into_text().unwrap_err();
    assert!(matches!(rejected.error, CpuError::Quota("work")));
    let owner = rejected.input;
    assert_eq!(owner.root_id(), root);
    assert_eq!(owner.capacity(), capacity);
    assert_eq!(owner.storage.backing.as_slice(), &[b'x'; 4096]);
    assert_eq!(owner.storage.backing.as_slice().as_ptr() as usize, address);
    assert_eq!(domain.snapshot().resources, before);
    assert!(domain.snapshot().work < 4096);
}

#[test]
fn str_access_reuses_validated_utf8_with_small_remaining_work_budget() {
    let text_domain = CpuDomain::new(CpuLimits {
        work: 512,
        ..CpuLimits::default()
    })
    .unwrap();
    let text = CpuText::new(&text_domain, "x".repeat(4096)).unwrap();
    let lease = text.lease(0..4096).unwrap();
    for _ in 0..16 {
        assert_eq!(lease.as_str().unwrap().len(), 4096);
    }

    let bytes_domain = CpuDomain::new(CpuLimits {
        work: 4608,
        ..CpuLimits::default()
    })
    .unwrap();
    let text = CpuBytes::new(&bytes_domain, vec![b'x'; 4096])
        .unwrap()
        .into_text()
        .unwrap();
    let lease = text.lease(0..4096).unwrap();
    let resources = bytes_domain.snapshot().resources;
    for _ in 0..16 {
        assert_eq!(lease.as_str().unwrap().len(), 4096);
    }
    assert_eq!(bytes_domain.snapshot().resources, resources);
    drop(lease);
    let text = text.into_bytes().unwrap().into_text().unwrap();
    assert_eq!(text.lease(0..4096).unwrap().as_str().unwrap().len(), 4096);
}

#[test]
fn empty_allocated_owners_keep_spare_capacity_and_empty_claims() {
    let domain = domain();
    let input = String::with_capacity(87);
    let address = input.as_ptr() as usize;
    let capacity = input.capacity();
    let text = CpuText::new(&domain, input).unwrap();
    assert!(text.is_empty());
    assert_eq!(text.capacity(), capacity);
    let lease = text.lease(0..0).unwrap();
    assert_eq!(lease.as_str().unwrap().as_ptr() as usize, address);
    let rejected = text.into_bytes().unwrap_err();
    drop(lease);
    let bytes = rejected.input.into_bytes().unwrap();
    assert!(bytes.is_empty());
    assert_eq!(bytes.capacity(), capacity);
    assert_eq!(
        bytes.lease(0..0).unwrap().as_slice().unwrap().as_ptr() as usize,
        address
    );
    assert_eq!(domain.snapshot().resources.payload_bytes, capacity);
}

#[test]
fn immutable_native_types_derive_send_and_sync_from_their_contents() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<CpuText>();
    assert_send_sync::<CpuBytes>();
    assert_send_sync::<CpuTextLease>();
    assert_send_sync::<CpuBytesLease>();
}
