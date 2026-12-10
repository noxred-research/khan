use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

type Log = Rc<RefCell<Vec<u32>>>;

struct Tracked {
    id: u32,
    log: Log,
}
impl Drop for Tracked {
    fn drop(&mut self) {
        self.log.borrow_mut().push(self.id);
    }
}
fn log() -> Log {
    Rc::new(RefCell::new(Vec::new()))
}
fn tracked(id: u32, log: &Log) -> Tracked {
    Tracked {
        id,
        log: log.clone(),
    }
}

#[repr(align(64))]
struct Wide(u8);
struct Zst;
thread_local! {
    static ZST_DROPS: Cell<u32> = const { Cell::new(0) };
}
struct DropZst;
impl Drop for DropZst {
    fn drop(&mut self) {
        ZST_DROPS.with(|drops| drops.set(drops.get() + 1));
    }
}

#[test]
fn values_keep_their_contents_alignment_and_addresses() {
    let region = Region::new();
    let a = region.alloc(7u8);
    let b = region.alloc(0x1122_3344_5566_7788u64);
    let c = region.alloc(Wide(9));
    let d = region.alloc([1u16, 2, 3]);
    let e = region.alloc(String::from("owned text"));
    let z = region.alloc(Zst);
    assert_eq!((*a, *b, c.0, *d), (7, 0x1122_3344_5566_7788, 9, [1, 2, 3]));
    assert_eq!(e.as_str(), "owned text");
    assert_eq!(ptr::from_ref(&*b).addr() % align_of::<u64>(), 0);
    assert_eq!(ptr::from_ref(&*c).addr() % 64, 0);
    assert_eq!(ptr::from_mut(z).addr() % align_of::<Zst>(), 0);
    // Distinct live objects never overlap: write through every loan.
    *a = 8;
    *b += 1;
    d[2] = 30;
    e.push('!');
    assert_eq!(
        (*a, *b, d[2], e.as_str()),
        (8, 0x1122_3344_5566_7789, 30, "owned text!")
    );
    assert_eq!(region.objects(), 6);
    assert_eq!(region.registered(), 1);
}

#[test]
fn many_small_and_large_values_span_chunks_without_moving_earlier_values() {
    let region = Region::with_limits(RegionLimits {
        chunk_bytes: 64,
        ..RegionLimits::default()
    })
    .unwrap();
    let first = region.alloc(0xAAAA_BBBB_CCCC_DDDDu64);
    let first_address = ptr::from_ref(&*first).addr();
    let mut loans = Vec::new();
    for index in 0..200u64 {
        loans.push(region.alloc(index));
    }
    let big = region.alloc([0xEEu8; 1000]);
    for (index, loan) in loans.iter().enumerate() {
        assert_eq!(**loan, index as u64);
    }
    assert_eq!(ptr::from_ref(&*first).addr(), first_address);
    assert_eq!(*first, 0xAAAA_BBBB_CCCC_DDDD);
    assert!(big.iter().all(|byte| *byte == 0xEE));
    assert!(region.bytes() >= 200 * 8 + 1000);
}

#[test]
fn destruction_is_reverse_registration_order_exactly_once() {
    let events = log();
    {
        let region = Region::new();
        region.alloc(tracked(1, &events));
        region.alloc(5u32);
        region.alloc(tracked(2, &events));
        region.alloc(tracked(3, &events));
        assert!(events.borrow().is_empty());
    }
    assert_eq!(*events.borrow(), [3, 2, 1]);
}

#[test]
fn zero_sized_values_use_no_storage_but_count_and_are_destroyed() {
    ZST_DROPS.with(|drops| drops.set(0));
    {
        let region = Region::new();
        region.alloc(DropZst);
        region.alloc(DropZst);
        region.alloc(Zst);
        assert_eq!(
            (region.objects(), region.registered(), region.bytes()),
            (3, 2, 0)
        );
        assert_eq!(ZST_DROPS.with(Cell::get), 0);
    }
    assert_eq!(ZST_DROPS.with(Cell::get), 2);
}

#[test]
fn a_destroying_region_refuses_storage_and_capabilities() {
    let region = Region::new();
    let value = region.alloc(1u32);
    region.state.set(State::Destroying);
    assert_eq!(
        region.try_alloc(2u32).unwrap_err().error,
        RegionError::Destroying
    );
    assert_eq!(
        region.try_alloc_pod(2u32).unwrap_err().error,
        RegionError::Destroying
    );
    assert_eq!(
        region.alloc_uninit::<u32>().err(),
        Some(RegionError::Destroying)
    );
    assert_eq!(
        region.escape_raw(&*value, "destroying").unwrap_err(),
        RegionError::Destroying
    );
    assert!(
        region.audit_log().is_empty(),
        "a refused use is not recorded as performed"
    );
    region.state.set(State::Open);
    assert_eq!(*region.alloc(3u32), 3);
}

#[test]
fn reset_destroys_in_order_reuses_storage_and_advances_the_generation() {
    let events = log();
    let mut region = Region::with_limits(RegionLimits {
        chunk_bytes: 32,
        ..RegionLimits::default()
    })
    .unwrap();
    for id in 0..10 {
        region.alloc(tracked(id, &events));
    }
    let held = region.bytes();
    assert!(held > 32);
    let generation = region.generation();
    region.reset();
    assert_eq!(*events.borrow(), [9, 8, 7, 6, 5, 4, 3, 2, 1, 0]);
    assert_eq!(region.generation(), generation + 1);
    assert_eq!((region.objects(), region.registered()), (0, 0));
    assert_eq!(region.bytes(), 32, "only the first chunk is retained");
    events.borrow_mut().clear();
    region.alloc(tracked(10, &events));
    region.alloc(tracked(11, &events));
    drop(region);
    assert_eq!(*events.borrow(), [11, 10], "reset does not double destroy");
}

#[test]
fn quotas_refuse_before_acting_and_return_the_value_unharmed() {
    let events = log();
    let region = Region::with_limits(RegionLimits {
        max_objects: 2,
        ..RegionLimits::default()
    })
    .unwrap();
    region.alloc(1u8);
    region.alloc(2u8);
    let refused = region.try_alloc(tracked(5, &events)).err().unwrap();
    assert_eq!(refused.error, RegionError::ObjectQuota);
    assert!(
        events.borrow().is_empty(),
        "refusal never destroys the value"
    );
    assert_eq!(refused.value.id, 5);
    drop(refused);
    assert_eq!(*events.borrow(), [5]);

    let region = Region::with_limits(RegionLimits {
        max_bytes: 64,
        chunk_bytes: 32,
        ..RegionLimits::default()
    })
    .unwrap();
    region.alloc([0u8; 40]);
    assert_eq!(region.bytes(), 40);
    assert_eq!(
        region.try_alloc([0u8; 25]).unwrap_err().error,
        RegionError::ByteQuota
    );
    region.alloc([0u8; 24]);
    assert_eq!(region.bytes(), 64);
    assert_eq!(
        region.try_alloc(1u8).unwrap_err().error,
        RegionError::ByteQuota
    );
    for limits in [
        RegionLimits {
            max_bytes: 0,
            ..RegionLimits::default()
        },
        RegionLimits {
            chunk_bytes: 0,
            ..RegionLimits::default()
        },
        RegionLimits {
            max_objects: 0,
            ..RegionLimits::default()
        },
    ] {
        assert_eq!(
            Region::with_limits(limits).unwrap_err(),
            RegionError::InvalidLimits
        );
    }
}

#[test]
fn pod_values_may_borrow_the_region_and_form_cycles_through_cells() {
    struct Node<'r> {
        value: u32,
        next: Cell<Option<&'r Node<'r>>>,
    }
    let region = Region::new();
    let a = region.alloc_pod(Node {
        value: 1,
        next: Cell::new(None),
    });
    let b = region.alloc_pod(Node {
        value: 2,
        next: Cell::new(Some(a)),
    });
    a.next.set(Some(b));
    assert_eq!(a.next.get().unwrap().value, 2);
    assert_eq!(b.next.get().unwrap().next.get().unwrap().value, 2);
    assert_eq!(region.registered(), 0, "pod values register no destructor");
}

#[test]
fn promotion_is_an_exact_independent_copy_that_outlives_the_region() {
    let events = log();
    let promoted;
    let boxed;
    {
        let region = Region::new();
        let value = region.alloc((
            String::from("alpha"),
            vec![1i64, 2, 3],
            Some(vec![String::from("x"), String::from("y")]),
            [1.5f64, f64::from_bits(0x7ff8_dead_beef_0001), -0.0],
        ));
        let counted = region.alloc(tracked(7, &events));
        promoted = promote(&*value);
        boxed = promote_boxed(&value.1);
        // The copy is independent: mutating the original afterwards changes nothing.
        value.0.push_str("-mutated");
        value.1[0] = 100;
        value.2.as_mut().unwrap().clear();
        assert_eq!(promoted.0, "alpha");
        assert_eq!(promoted.1, [1, 2, 3]);
        assert_eq!(promoted.2.as_deref().unwrap(), ["x", "y"]);
        assert_eq!(*boxed, [1, 2, 3]);
        let _ = counted;
    }
    // The region is gone; the copy still reads, bit for bit.
    assert_eq!(promoted.0, "alpha");
    assert_eq!(promoted.3[1].to_bits(), 0x7ff8_dead_beef_0001);
    assert_eq!(promoted.3[2].to_bits(), (-0.0f64).to_bits());
    assert_eq!(
        *events.borrow(),
        [7],
        "the region destroyed its own value once"
    );
    // Promotion of a destructor-bearing type produces an independently owned value.
    let region = Region::new();
    let original = region.alloc(vec![String::from("p")]);
    let copy = promote(&*original);
    drop(region);
    assert_eq!(copy, ["p"]);
}

#[test]
fn shared_handles_promote_by_retain_and_keep_the_payload_alive() {
    let events = log();
    let weak;
    let escaped_strong;
    let escaped_weak;
    {
        let region = Region::new();
        let strong = region.alloc(LocalShared::new(tracked(1, &events)));
        let downgraded = region.alloc(strong.downgrade());
        escaped_strong = promote(&*strong);
        escaped_weak = promote(&*downgraded);
        assert!(std::ptr::eq(escaped_strong.payload(), strong.payload()));
        weak = downgraded.retain();
        // The region's own handles are released at region end; payload survives.
    }
    assert!(events.borrow().is_empty());
    assert!(weak.upgrade().is_some());
    assert!(escaped_weak.upgrade().is_some());
    escaped_strong.release();
    assert_eq!(*events.borrow(), [1]);
    assert!(weak.upgrade().is_none() && escaped_weak.upgrade().is_none());
    weak.release();
    escaped_weak.release();

    let region = Region::new();
    let atomic = region.alloc(AtomicShared::new(String::from("shared across")));
    let copy = promote_atomic(&*atomic);
    let again = promote(&*atomic);
    drop(region);
    assert!(std::ptr::eq(again.payload(), copy.payload().payload()));
    assert_eq!(again.payload(), "shared across");
    let wrapped = promote_shared(&5u32);
    assert_eq!(*wrapped.payload(), 5);
}

struct Link {
    name: &'static str,
    events: Log,
    next: RefCell<Option<LocalShared<Link>>>,
    parent: RefCell<LocalWeak<Link>>,
}
impl Drop for Link {
    fn drop(&mut self) {
        self.events
            .borrow_mut()
            .push(self.name.as_bytes()[0] as u32);
    }
}
fn link(name: &'static str, events: &Log) -> LocalShared<Link> {
    LocalShared::new(Link {
        name,
        events: events.clone(),
        next: RefCell::new(None),
        parent: RefCell::new(LocalWeak::empty()),
    })
}

#[test]
fn weak_edges_break_cycles_and_strong_cycles_survive_the_region_until_broken() {
    // Weak back edge: parent -> child strong, child -> parent weak.
    let events = log();
    let probe;
    {
        let region = Region::new();
        let parent = region.alloc(link("p", &events));
        let child = link("c", &events);
        *child.payload().parent.borrow_mut() = parent.downgrade();
        *parent.payload().next.borrow_mut() = Some(child);
        probe = parent.downgrade();
        assert!(probe.upgrade().is_some());
    }
    // The region's only strong handle fell: the payload and its child were
    // destroyed (parent first, then the child it owned), and the weak edge is dead.
    assert_eq!(*events.borrow(), [b'p' as u32, b'c' as u32]);
    assert!(probe.upgrade().is_none());
    probe.release();

    // Strong cycle: both links keep each other alive after the region died.
    let events = log();
    let outside;
    {
        let region = Region::new();
        let a = region.alloc(link("a", &events));
        let b = region.alloc(link("b", &events));
        *a.payload().next.borrow_mut() = Some(b.retain());
        *b.payload().next.borrow_mut() = Some(a.retain());
        outside = a.downgrade();
    }
    assert!(
        events.borrow().is_empty(),
        "a strong cycle is not collected"
    );
    let keep = outside.upgrade().expect("cycle keeps the payload alive");
    // Break the cycle explicitly; nothing leaks and each payload dies once.
    let other = keep.payload().next.borrow_mut().take().unwrap();
    other.payload().next.borrow_mut().take();
    drop(other);
    assert_eq!(
        *events.borrow(),
        [b'b' as u32],
        "b died after its last strong handle"
    );
    drop(keep);
    assert_eq!(*events.borrow(), [b'b' as u32, b'a' as u32]);
    assert!(outside.upgrade().is_none());
    outside.release();
}

#[test]
fn a_final_release_destroys_its_payload_at_the_handles_place_in_the_order() {
    let events = log();
    let outside;
    {
        let region = Region::new();
        region.alloc(tracked(1, &events));
        let shared = region.alloc(LocalShared::new(tracked(2, &events)));
        region.alloc(tracked(3, &events));
        outside = shared.retain();
        assert!(events.borrow().is_empty());
    }
    // The region released its handle in its slot; the retained one keeps payload 2.
    assert_eq!(*events.borrow(), [3, 1]);
    drop(outside);
    assert_eq!(*events.borrow(), [3, 1, 2]);

    let events = log();
    {
        let region = Region::new();
        region.alloc(tracked(1, &events));
        region.alloc(LocalShared::new(tracked(2, &events)));
        region.alloc(tracked(3, &events));
    }
    assert_eq!(
        *events.borrow(),
        [3, 2, 1],
        "sole handle: payload dies at its slot"
    );
}

#[test]
fn raw_loans_are_audited_checked_and_die_with_their_generation() {
    let mut region = Region::new();
    let value = region.alloc(41u64);
    let outside = 9u64;
    let raw = region.escape_raw(&*value, "test:escape").unwrap();
    assert_eq!(
        region.escape_raw(&outside, "test:foreign").unwrap_err(),
        RegionError::ForeignLoan
    );
    assert_eq!(
        region.escape_raw(&Zst, "test:zst").unwrap_err(),
        RegionError::ZeroSized
    );
    let read = unsafe { region.resolve(raw, "test:resolve") }.unwrap();
    assert_eq!(*read, 41);
    // A different region refuses the loan, whatever its address.
    let other = Region::new();
    assert_eq!(
        unsafe { other.resolve(raw, "test:other") }.unwrap_err(),
        RegionError::ForeignLoan
    );
    region.reset();
    assert_eq!(
        unsafe { region.resolve(raw, "test:stale") }.unwrap_err(),
        RegionError::StaleLoan
    );
    let log = region.audit_log();
    let summary: Vec<_> = log
        .iter()
        .map(|r| (r.sequence, r.capability, r.site))
        .collect();
    assert_eq!(
        summary,
        [
            (0, Capability::RawEscape, "test:escape"),
            (1, Capability::RawEscape, "test:foreign"),
            (2, Capability::RawEscape, "test:zst"),
            (3, Capability::RawResolve, "test:resolve"),
            (4, Capability::RawResolve, "test:stale"),
        ]
    );
    assert_eq!(log[3].generation, 0);
    assert_eq!(log[4].generation, 1);
    assert!(log.iter().all(|record| record.region == region.id()));
    assert_ne!(region.id(), other.id());
    assert_eq!(other.audit_log().len(), 1);
}

#[test]
fn audit_hook_runs_after_retention_and_the_log_bound_refuses_capability_use() {
    let region = Region::with_limits(RegionLimits {
        max_audit_records: 2,
        ..RegionLimits::default()
    })
    .unwrap();
    let seen: Rc<RefCell<Vec<(u64, &'static str)>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    region.set_audit_hook(Some(Box::new(move |record| {
        sink.borrow_mut().push((record.sequence, record.site));
    })));
    let value = region.alloc(1u32);
    region.escape_raw(&*value, "one").unwrap();
    region.escape_raw(&*value, "two").unwrap();
    assert_eq!(
        region.escape_raw(&*value, "three").unwrap_err(),
        RegionError::AuditQuota
    );
    let refused = unsafe { region.alloc_borrowing(tracked(1, &log()), "four") }
        .err()
        .unwrap();
    assert_eq!(refused.error, RegionError::AuditQuota);
    assert_eq!(*seen.borrow(), [(0, "one"), (1, "two")]);
    assert_eq!(region.audit_log().len(), 2);
    assert_eq!(
        region.registered(),
        0,
        "the refused capability stored nothing"
    );
}

#[test]
fn uninitialized_slots_register_at_initialization_and_reserve_their_list_entry() {
    let events = log();
    {
        let region = Region::new();
        let mut late = region.alloc_uninit::<Tracked>().unwrap();
        let unused = region.alloc_uninit::<Tracked>().unwrap();
        let early = region
            .alloc_uninit::<Tracked>()
            .unwrap()
            .write(tracked(1, &events));
        // Force many list growths between reservation and initialization.
        for index in 0..500u32 {
            region.alloc(tracked(1000 + index, &events));
        }
        let _ = early;
        unsafe { late.as_mut_ptr().write(tracked(2, &events)) };
        let value = unsafe { late.assume_init("test:late") }.unwrap();
        assert_eq!(value.id, 2);
        drop(unused);
        assert!(events.borrow().is_empty());
        assert_eq!(region.registered(), 502);
    }
    let order = events.borrow();
    assert_eq!(order.len(), 502, "an unused slot destroys nothing");
    assert_eq!((order[0], order[1], order[501]), (2, 1499, 1));
}
