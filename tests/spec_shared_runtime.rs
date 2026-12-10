//! Executed assertions for the typed host shared-ownership runtime component
//! (`shared-runtime.md`) and its count/teardown rules in `shared-ownership.md`
//! sections 7.1-7.3, 8 and SH-P15.
//!
//! These tests drive the public `khan::shared_runtime` and `khan::shared_payload`
//! APIs only. A per-thread counting global allocator makes "no allocation during
//! teardown", "one control allocation per share" and deallocation order observable
//! without any test-only hook in the runtime.
#![cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]

use khan::shared_payload::{
    AtomicLocalStrong, AtomicStrong, ConfinedEdge, Error, Family, Limits, LocalPayload,
    LocalStrong, LocalWeak as PayloadLocalWeak, PayloadType, ScalarKind, ScalarValue, Strength,
    TransferEdge, TransferPayload,
};
use khan::shared_runtime::{AtomicShared, AtomicWeak, LocalShared, LocalWeak};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, sync_channel};
use std::thread;
use std::time::Duration;

// ---------------------------------------------------------------------------
// Observation allocator
// ---------------------------------------------------------------------------

const LOG_CAPACITY: usize = 64;
const WINDOW_BASE: usize = 40_000;
const WINDOW_STRIDE: usize = 1_024;
const WINDOWS: usize = 8;

thread_local! {
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
    static LOGGING: Cell<bool> = const { Cell::new(false) };
    static LOG_LEN: Cell<usize> = const { Cell::new(0) };
    static LOG: [Cell<usize>; LOG_CAPACITY] = const { [const { Cell::new(0) }; LOG_CAPACITY] };
}
/// Process-wide count of deallocations whose layout size lies in a test's private
/// size window. Each test that uses a window owns a distinct window index.
static WINDOW_FREES: [AtomicUsize; WINDOWS] = [const { AtomicUsize::new(0) }; WINDOWS];

struct Observing;
unsafe impl GlobalAlloc for Observing {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|count| count.set(count.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|count| count.set(count.get() + 1));
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|count| count.set(count.get() + 1));
        unsafe { System.realloc(pointer, layout, size) }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        let size = layout.size();
        if (WINDOW_BASE..WINDOW_BASE + WINDOWS * WINDOW_STRIDE).contains(&size) {
            WINDOW_FREES[(size - WINDOW_BASE) / WINDOW_STRIDE].fetch_add(1, Ordering::SeqCst);
        }
        let _ = LOGGING.try_with(|logging| {
            if logging.get() {
                let _ = LOG_LEN.try_with(|length| {
                    let at = length.get();
                    if at < LOG_CAPACITY {
                        let _ = LOG.try_with(|log| log[at].set(size));
                        length.set(at + 1);
                    }
                });
            }
        });
        unsafe { System.dealloc(pointer, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Observing = Observing;

fn allocations() -> usize {
    ALLOCATIONS.with(Cell::get)
}
/// Runs `body`, returning its result, the number of allocations performed on this
/// thread and the in-order sizes of every deallocation on this thread.
fn observe<R>(body: impl FnOnce() -> R) -> (R, usize, Vec<usize>) {
    LOG_LEN.with(|length| length.set(0));
    let before = allocations();
    LOGGING.with(|logging| logging.set(true));
    let result = body();
    LOGGING.with(|logging| logging.set(false));
    let used = allocations() - before;
    let frees =
        LOG_LEN.with(|length| LOG.with(|log| log[..length.get()].iter().map(Cell::get).collect()));
    (result, used, frees)
}
fn window_frees(window: usize) -> usize {
    WINDOW_FREES[window].load(Ordering::SeqCst)
}
/// Padding that places a `Guarded`/`Paused` payload plus its control header
/// strictly inside window `window`.
const fn pad(window: usize) -> usize {
    WINDOW_BASE + window * WINDOW_STRIDE + 272
}

// ---------------------------------------------------------------------------
// shared-runtime.md:127-133 -- Limits defaults and admission boundaries
// ---------------------------------------------------------------------------

#[test]
fn default_limits_are_the_documented_values_and_gate_admission_at_them() {
    // `Limits` defaults to 1,000,000 owned nodes, 64 MiB of logical owned-storage
    // bytes and 1,000,000 logical type nodes.
    assert_eq!(
        Limits::default(),
        Limits {
            max_nodes: 1_000_000,
            max_bytes: 64 * 1024 * 1024,
            max_type_nodes: 1_000_000,
        }
    );
    let limits = Limits::default();

    // Bytes include the owned capacity, inclusively: exactly 64 MiB of capacity is
    // admitted, one byte more is refused and returned untouched.
    const LIMIT: usize = 64 * 1024 * 1024;
    let full = LocalPayload::bytes(vec![0u8; LIMIT], limits).unwrap();
    assert_eq!(full.view().bytes().unwrap().len(), LIMIT);
    let rejected = LocalPayload::bytes(vec![0u8; LIMIT + 1], limits).unwrap_err();
    assert_eq!(rejected.error, Error::ByteLimit);
    assert_eq!(rejected.input.len(), LIMIT + 1);
    // Buffer capacity is charged as capacity times size_of::<i64>() plus carrier
    // metadata, so a buffer of exactly 64 MiB of capacity is already over the limit.
    let buffer = LocalPayload::buffer_i64(vec![0i64; LIMIT / 8 - 1024], limits).unwrap();
    assert_eq!(buffer.view().buffer_i64().unwrap().len(), LIMIT / 8 - 1024);
    let rejected = LocalPayload::buffer_i64(vec![0i64; LIMIT / 8], limits).unwrap_err();
    assert_eq!(rejected.error, Error::ByteLimit);
    assert_eq!(rejected.input.len(), LIMIT / 8);
    // Component metadata is charged too: a record around a full-size leaf no longer
    // fits although the leaf alone did.
    let ty = PayloadType::record(&[full.ty().clone()], limits).unwrap();
    let rejected = LocalPayload::record(ty, vec![full], limits).unwrap_err();
    assert_eq!(rejected.error, Error::ByteLimit);
    assert_eq!(rejected.input.len(), 1);

    // Logical type nodes: a record counts itself plus every field type, so
    // 999,999 scalar fields is exactly the ceiling and 1,000,000 exceeds it.
    let field = PayloadType::scalar(ScalarKind::I64);
    let at_limit = PayloadType::record(&vec![field.clone(); 999_999], limits).unwrap();
    assert_eq!(at_limit.logical_nodes(), 1_000_000);
    assert_eq!(
        PayloadType::record(&vec![field; 1_000_000], limits).unwrap_err(),
        Error::TypeLimit
    );
}

// ---------------------------------------------------------------------------
// shared-runtime.md:107-111 -- construction allocation shape
// ---------------------------------------------------------------------------

#[test]
fn primitive_carriers_add_no_allocation_and_sharing_adds_exactly_one_control_block() {
    let limits = Limits::default();
    // Already-owned inputs: construction of every primitive carrier allocates nothing.
    let text = String::from("already owned text");
    let bytes = vec![1u8, 2, 3, 4];
    let buffer = vec![5i64, 6, 7];
    let ((text, bytes, buffer, scalar), used, _) = observe(|| {
        (
            LocalPayload::text(text, limits).unwrap(),
            LocalPayload::bytes(bytes, limits).unwrap(),
            LocalPayload::buffer_i64(buffer, limits).unwrap(),
            LocalPayload::scalar(ScalarValue::I64(9), limits).unwrap(),
        )
    });
    assert_eq!(used, 0, "primitive carrier construction allocated");
    assert_eq!(text.view().text(), Some("already owned text"));
    assert_eq!(bytes.view().bytes(), Some(&[1, 2, 3, 4][..]));
    assert_eq!(buffer.view().buffer_i64(), Some(&[5, 6, 7][..]));
    assert_eq!(scalar.view().scalar(), Some(ScalarValue::I64(9)));

    // Sharing the primitive adds one typed host control allocation, in every
    // strong family.
    let (local, used, _) = observe(|| LocalStrong::new(text, limits).unwrap());
    assert_eq!(used, 1, "LocalStrong::new control allocations");
    let (atomic_local, used, _) = observe(|| AtomicLocalStrong::new(bytes, limits).unwrap());
    assert_eq!(used, 1, "AtomicLocalStrong::new control allocations");
    let transfer_scalar = TransferPayload::scalar(ScalarValue::Bool(true), limits).unwrap();
    let (atomic, used, _) = observe(|| AtomicStrong::new(transfer_scalar, limits).unwrap());
    assert_eq!(used, 1, "AtomicStrong::new control allocations");

    // Retain/downgrade/upgrade/release of shared handles allocate nothing.
    let ((), used, _) = observe(|| {
        let twin = local.retain();
        let weak = local.downgrade();
        let up = weak.upgrade().unwrap();
        drop((twin, weak, up));
    });
    assert_eq!(used, 0, "count traffic allocated");

    // Aggregates and shared edges reserve their boxed continuation before
    // publication, so retiring them allocates nothing.
    let edge_ty = PayloadType::shared(Family::Local, Strength::Strong, local.ty(), limits).unwrap();
    let edge = LocalPayload::edge(edge_ty, ConfinedEdge::LocalStrong(local), limits).unwrap();
    let atomic_edge_ty =
        PayloadType::shared(Family::Atomic, Strength::Strong, atomic_local.ty(), limits).unwrap();
    let atomic_edge = LocalPayload::edge(
        atomic_edge_ty,
        ConfinedEdge::AtomicStrong(atomic_local),
        limits,
    )
    .unwrap();
    let transfer_edge_ty =
        PayloadType::shared(Family::Atomic, Strength::Strong, atomic.ty(), limits).unwrap();
    let transfer_edge =
        TransferPayload::edge(transfer_edge_ty, TransferEdge::Strong(atomic), limits).unwrap();
    let fields = vec![edge, atomic_edge];
    let record_ty = PayloadType::record(
        &fields.iter().map(|f| f.ty().clone()).collect::<Vec<_>>(),
        limits,
    )
    .unwrap();
    let record = LocalPayload::record(record_ty, fields, limits).unwrap();
    let ((), used, _) = observe(|| drop(record));
    assert_eq!(used, 0, "aggregate/edge teardown allocated");
    let ((), used, _) = observe(|| drop(transfer_edge));
    assert_eq!(used, 0, "transfer edge teardown allocated");
}

// ---------------------------------------------------------------------------
// shared-ownership.md:738 (SH-P15) -- teardown beyond host recursion depth
// ---------------------------------------------------------------------------

#[test]
fn deep_mixed_unique_and_shared_chain_retires_iteratively_without_allocation() {
    // 256 KiB of stack cannot hold 60,000 recursive destructor frames.
    thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let limits = Limits::default();
            let leaf =
                LocalStrong::new(LocalPayload::text("bottom".into(), limits).unwrap(), limits)
                    .unwrap();
            let observer: PayloadLocalWeak = leaf.downgrade();
            let leaf_ty =
                PayloadType::shared(Family::Local, Strength::Strong, leaf.ty(), limits).unwrap();
            let mut value =
                LocalPayload::edge(leaf_ty, ConfinedEdge::LocalStrong(leaf), limits).unwrap();
            for index in 0..60_000 {
                value = match index % 3 {
                    0 => {
                        let ty = PayloadType::record(&[value.ty().clone()], limits).unwrap();
                        LocalPayload::record(ty, vec![value], limits).unwrap()
                    }
                    1 => {
                        let owner = AtomicLocalStrong::new(value, limits).unwrap();
                        let ty = PayloadType::shared(
                            Family::Atomic,
                            Strength::Strong,
                            owner.ty(),
                            limits,
                        )
                        .unwrap();
                        LocalPayload::edge(ty, ConfinedEdge::AtomicStrong(owner), limits).unwrap()
                    }
                    _ => {
                        let owner = LocalStrong::new(value, limits).unwrap();
                        let ty = PayloadType::shared(
                            Family::Local,
                            Strength::Strong,
                            owner.ty(),
                            limits,
                        )
                        .unwrap();
                        LocalPayload::edge(ty, ConfinedEdge::LocalStrong(owner), limits).unwrap()
                    }
                };
            }
            assert!(observer.upgrade().is_some(), "chain keeps the leaf alive");
            let ((), used, _) = observe(|| drop(value));
            assert_eq!(used, 0, "teardown of the deep chain allocated");
            assert!(observer.upgrade().is_none(), "leaf payload was destroyed");
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn deep_transferable_chain_retires_iteratively_without_allocation() {
    thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let limits = Limits::default();
            let owner = AtomicStrong::new(
                TransferPayload::scalar(ScalarValue::I64(101), limits).unwrap(),
                limits,
            )
            .unwrap();
            let observer = owner.downgrade();
            let ty =
                PayloadType::shared(Family::Atomic, Strength::Strong, owner.ty(), limits).unwrap();
            let mut value = TransferPayload::edge(ty, TransferEdge::Strong(owner), limits).unwrap();
            for _ in 0..50_000 {
                let owner = AtomicStrong::new(value, limits).unwrap();
                let ty = PayloadType::shared(Family::Atomic, Strength::Strong, owner.ty(), limits)
                    .unwrap();
                value = TransferPayload::edge(ty, TransferEdge::Strong(owner), limits).unwrap();
            }
            let ((), used, _) = observe(|| drop(value));
            assert_eq!(used, 0, "transferable chain teardown allocated");
            assert!(observer.upgrade().is_none());
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn schema_chain_longer_than_host_stack_retires_without_allocation() {
    thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let limits = Limits::default();
            let mut ty = PayloadType::text();
            for _ in 0..60_000 {
                ty = PayloadType::record(&[ty], limits).unwrap();
            }
            let ((), used, _) = observe(|| drop(ty));
            assert_eq!(used, 0, "schema teardown allocated");
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn strong_cycles_leak_safely_and_weak_back_edges_do_not() {
    // SH-20 / SH-P10: a strong cycle keeps every payload alive after the external
    // handle drops and nothing destroys it; no traversal tries to collect it.
    struct Cyclic {
        next: RefCell<Option<LocalShared<Cyclic>>>,
        drops: &'static AtomicUsize,
    }
    impl Drop for Cyclic {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }
    static CYCLE_DROPS: AtomicUsize = AtomicUsize::new(0);
    let a = LocalShared::new(Cyclic {
        next: RefCell::new(None),
        drops: &CYCLE_DROPS,
    });
    let b = LocalShared::new(Cyclic {
        next: RefCell::new(Some(a.retain())),
        drops: &CYCLE_DROPS,
    });
    *a.payload().next.borrow_mut() = Some(b.retain());
    let observer = a.downgrade();
    a.release();
    b.release();
    assert_eq!(CYCLE_DROPS.load(Ordering::SeqCst), 0, "cycle was collected");
    let revived = observer.upgrade();
    assert!(revived.is_some(), "payload of a strong cycle is still live");
    // The test's own upgrade handle is not part of the cycle and drops cleanly
    // without destroying the cycle's payloads.
    drop(revived);
    assert_eq!(CYCLE_DROPS.load(Ordering::SeqCst), 0);

    // A weak back-edge instead lets final strong release destroy every payload.
    struct Parent {
        child: RefCell<Option<LocalShared<Child>>>,
        drops: &'static AtomicUsize,
    }
    struct Child {
        parent: LocalWeak<Parent>,
        drops: &'static AtomicUsize,
    }
    impl Drop for Parent {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }
    impl Drop for Child {
        fn drop(&mut self) {
            assert!(self.parent.upgrade().is_none(), "parent already closed");
            self.drops.fetch_add(100, Ordering::SeqCst);
        }
    }
    static WEAK_DROPS: AtomicUsize = AtomicUsize::new(0);
    let parent = LocalShared::new(Parent {
        child: RefCell::new(None),
        drops: &WEAK_DROPS,
    });
    let child = LocalShared::new(Child {
        parent: parent.downgrade(),
        drops: &WEAK_DROPS,
    });
    *parent.payload().child.borrow_mut() = Some(child);
    parent.release();
    assert_eq!(
        WEAK_DROPS.load(Ordering::SeqCst),
        101,
        "each payload destroyed once"
    );
}

// ---------------------------------------------------------------------------
// shared-ownership.md:689 (SH-17) -- reverse initialized field order
// ---------------------------------------------------------------------------

#[test]
fn payload_aggregates_tear_down_in_reverse_initialized_field_order() {
    let limits = Limits::default();
    // Three owned byte buffers with distinct capacities; their deallocation order
    // is the field teardown order.
    let bytes = |capacity: usize| {
        let mut vector = Vec::with_capacity(capacity);
        vector.push(1u8);
        LocalPayload::bytes(vector, limits).unwrap()
    };
    let fields = vec![bytes(1_000), bytes(2_000), bytes(3_000)];
    let ty = PayloadType::record(
        &fields.iter().map(|f| f.ty().clone()).collect::<Vec<_>>(),
        limits,
    )
    .unwrap();
    let record = LocalPayload::record(ty, fields, limits).unwrap();
    let ((), _, frees) = observe(|| drop(record));
    let order: Vec<usize> = frees
        .into_iter()
        .filter(|size| [1_000, 2_000, 3_000].contains(size))
        .collect();
    assert_eq!(
        order,
        [3_000, 2_000, 1_000],
        "record fields tear down in reverse order"
    );

    // Only the active variant's fields exist, and they too tear down in reverse.
    let fields = vec![bytes(1_000), bytes(2_000), bytes(3_000)];
    let types: Vec<_> = fields.iter().map(|f| f.ty().clone()).collect();
    let ty = PayloadType::variant(&[vec![], types], limits).unwrap();
    let variant = LocalPayload::variant(ty, 1, fields, limits).unwrap();
    let ((), _, frees) = observe(|| drop(variant));
    let order: Vec<usize> = frees
        .into_iter()
        .filter(|size| [1_000, 2_000, 3_000].contains(size))
        .collect();
    assert_eq!(
        order,
        [3_000, 2_000, 1_000],
        "active variant fields tear down in reverse order"
    );
}

// ---------------------------------------------------------------------------
// Count/ordering behavior of the generic host API (SH-11/14/15/17,
// shared-runtime.md:181-187)
// ---------------------------------------------------------------------------

macro_rules! lifecycle_tests {
    ($module:ident, $Strong:ident, $Weak:ident, $window:expr) => {
        mod $module {
            use super::*;

            /// A payload sized into this family's private deallocation window.
            struct Guarded {
                me: RefCell<Option<$Weak<Guarded>>>,
                destroyed: &'static AtomicUsize,
                _pad: [u8; pad($window)],
            }
            fn guarded(destroyed: &'static AtomicUsize) -> Guarded {
                Guarded {
                    me: RefCell::new(None),
                    destroyed,
                    _pad: [0; pad($window)],
                }
            }
            thread_local! {
                static DURING: Cell<Option<(bool, bool, usize)>> = const { Cell::new(None) };
            }
            impl Drop for Guarded {
                fn drop(&mut self) {
                    // Final strong release closes upgrades BEFORE the payload
                    // destructor runs; a weak held by the payload itself observes it.
                    let me = self.me.take().unwrap();
                    let missed = me.upgrade().is_none();
                    // Retaining a dead weak is legal because the existing weak pins
                    // the control block.
                    let extra = me.retain();
                    me.release();
                    extra.release();
                    // Releasing every explicit weak during destruction must not
                    // free the control block: the single implicit weak is held.
                    DURING.with(|cell| cell.set(Some((missed, true, window_frees($window)))));
                    self.destroyed.fetch_add(1, Ordering::SeqCst);
                }
            }

            #[test]
            fn implicit_weak_pins_control_through_destruction_and_zero_never_resurrects() {
                static DESTROYED: AtomicUsize = AtomicUsize::new(0);
                let before = window_frees($window);
                let strong = $Strong::new(guarded(&DESTROYED));
                *strong.payload().me.borrow_mut() = Some(strong.downgrade());
                let watcher = strong.downgrade();
                assert!(watcher.upgrade().is_some(), "live payload upgrades");
                strong.release();
                // The destructor ran exactly once and saw: upgrade miss, legal weak
                // retain, and an unfreed control block even after dropping the weak
                // it owned.
                assert_eq!(DESTROYED.load(Ordering::SeqCst), 1);
                let (missed, _, frees_in_drop) = DURING.with(Cell::take).unwrap();
                assert!(missed, "upgrade observed zero before destruction began");
                assert_eq!(
                    frees_in_drop, before,
                    "control block freed while the implicit weak was held"
                );
                // The outstanding explicit weak still pins the dead control block.
                assert_eq!(window_frees($window), before, "control freed early");
                for _ in 0..8 {
                    assert!(watcher.upgrade().is_none(), "zero never resurrects");
                }
                let again = watcher.retain();
                assert!(again.upgrade().is_none());
                watcher.release();
                assert_eq!(window_frees($window), before, "one explicit weak remains");
                again.release();
                assert_eq!(
                    window_frees($window),
                    before + 1,
                    "control freed exactly once, after the last weak"
                );
                assert_eq!(
                    DESTROYED.load(Ordering::SeqCst),
                    1,
                    "payload destroyed once"
                );
            }

            #[test]
            fn failed_unwrap_changes_no_count_and_extraction_does_not_destroy() {
                static DESTROYED: AtomicUsize = AtomicUsize::new(0);
                struct Counted(&'static AtomicUsize, u32);
                impl Drop for Counted {
                    fn drop(&mut self) {
                        self.0.fetch_add(1, Ordering::SeqCst);
                    }
                }
                let first = $Strong::new(Counted(&DESTROYED, 7));
                let second = first.retain();
                let weak = first.downgrade();
                let address = first.payload() as *const Counted;
                // Two strong handles: unwrap fails and returns the same obligation.
                let first = match first.try_unwrap() {
                    Ok(_) => panic!("unwrap of a shared payload succeeded"),
                    Err(same) => same,
                };
                assert_eq!(first.payload() as *const Counted, address);
                assert_eq!(DESTROYED.load(Ordering::SeqCst), 0);
                // The failed unwrap neither retained nor released: releasing the
                // other strong makes this one unique again, and the weak still hits.
                second.release();
                assert!(weak.upgrade().is_some());
                let value = match first.try_unwrap() {
                    Ok(value) => value,
                    Err(_) => panic!("unique strong failed to unwrap"),
                };
                // Extraction moved the payload out without destroying it...
                assert_eq!(DESTROYED.load(Ordering::SeqCst), 0);
                assert_eq!(value.1, 7);
                // ...and strong ownership ended: weak observers miss while the
                // extracted value is alive.
                assert!(weak.upgrade().is_none());
                drop(value);
                assert_eq!(DESTROYED.load(Ordering::SeqCst), 1);
                weak.release();
            }
        }
    };
}

lifecycle_tests!(local_family, LocalShared, LocalWeak, 0);
lifecycle_tests!(atomic_family, AtomicShared, AtomicWeak, 1);

// ---------------------------------------------------------------------------
// Cross-thread schedules (SH-C03, SH-C10): atomic family only
// ---------------------------------------------------------------------------

const CROSS_WINDOW: usize = 2;

struct Paused {
    entered: std::sync::mpsc::SyncSender<()>,
    resume: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    destroyed: &'static AtomicUsize,
    _pad: [u8; pad(CROSS_WINDOW)],
}
impl Drop for Paused {
    fn drop(&mut self) {
        self.entered.send(()).unwrap();
        self.resume
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(20))
            .expect("teardown was never resumed");
        self.destroyed.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn paused_final_teardown_keeps_control_alive_while_other_threads_miss_and_release() {
    static DESTROYED: AtomicUsize = AtomicUsize::new(0);
    let before = window_frees(CROSS_WINDOW);
    let (entered_tx, entered_rx) = sync_channel(1);
    let (resume_tx, resume_rx) = channel();
    let strong = AtomicShared::new(Paused {
        entered: entered_tx,
        resume: std::sync::Mutex::new(resume_rx),
        destroyed: &DESTROYED,
        _pad: [0; pad(CROSS_WINDOW)],
    });
    let weak_for_b = strong.downgrade();
    let spare = strong.downgrade();
    // Thread A owns the final strong and starts payload destruction (S = 0).
    let finisher = thread::spawn(move || strong.release());
    entered_rx
        .recv_timeout(Duration::from_secs(20))
        .expect("destructor never started");
    // Thread B: the miss is allowed before teardown completes, retaining a dead
    // weak stays legal, and neither releasing every explicit weak nor observing zero
    // frees the block or counts as destructor completion.
    let observer = thread::spawn(move || {
        assert!(weak_for_b.upgrade().is_none(), "zero miss during teardown");
        let extra = weak_for_b.retain();
        weak_for_b.release();
        extra.release();
    });
    observer.join().unwrap();
    spare.release();
    assert_eq!(
        DESTROYED.load(Ordering::SeqCst),
        0,
        "miss is not completion"
    );
    assert_eq!(
        window_frees(CROSS_WINDOW),
        before,
        "control block freed while payload teardown was paused"
    );
    resume_tx.send(()).unwrap();
    finisher.join().unwrap();
    assert_eq!(DESTROYED.load(Ordering::SeqCst), 1);
    assert_eq!(
        window_frees(CROSS_WINDOW),
        before + 1,
        "control block freed exactly once after teardown"
    );
}

#[test]
fn unwrap_wins_against_upgrade_without_destruction_and_upgrade_wins_without_unwrap() {
    // SH-C04 outcomes. Schedule 1: unwrap claims 1 -> 0 first; the upgrade misses
    // while the extracted value is alive and nothing was destroyed.
    static DESTROYED: AtomicUsize = AtomicUsize::new(0);
    struct Counted(&'static AtomicUsize);
    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let owner = AtomicShared::new(Counted(&DESTROYED));
    let weak = owner.downgrade();
    let extracted = match owner.try_unwrap() {
        Ok(value) => value,
        Err(_) => panic!("sole strong must unwrap"),
    };
    assert!(weak.upgrade().is_none());
    assert_eq!(DESTROYED.load(Ordering::SeqCst), 0);
    drop(extracted);
    assert_eq!(DESTROYED.load(Ordering::SeqCst), 1);
    weak.release();

    // Schedule 2: the upgrade increments first and its strong outlives the
    // attempted unwrap, which returns the original obligation (StillShared).
    static DESTROYED_2: AtomicUsize = AtomicUsize::new(0);
    let owner = AtomicShared::new(Counted(&DESTROYED_2));
    let weak = owner.downgrade();
    let winner = weak.upgrade().expect("upgrade before unwrap succeeds");
    let owner = match owner.try_unwrap() {
        Ok(_) => panic!("unwrap succeeded beside a live upgraded strong"),
        Err(same) => same,
    };
    assert_eq!(DESTROYED_2.load(Ordering::SeqCst), 0);
    drop(owner);
    assert_eq!(
        DESTROYED_2.load(Ordering::SeqCst),
        0,
        "upgraded strong still pins"
    );
    drop(winner);
    assert_eq!(DESTROYED_2.load(Ordering::SeqCst), 1);
    assert!(weak.upgrade().is_none());
    weak.release();
}
