use super::*;
use std::sync::{Arc, Barrier, OnceLock, mpsc};
use std::thread;

struct Value {
    text: String,
    drops: Arc<AtomicUsize>,
}
impl Drop for Value {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}
fn value() -> (Value, Arc<AtomicUsize>) {
    let drops = Arc::new(AtomicUsize::new(0));
    (
        Value {
            text: "initialized payload".into(),
            drops: drops.clone(),
        },
        drops,
    )
}
fn probe() -> Arc<TestProbe> {
    Arc::new(TestProbe {
        frees: AtomicUsize::new(0),
    })
}
fn local<T>(value: T, limit: usize, probe: &Arc<TestProbe>) -> LocalShared<T> {
    let mut owner = LocalShared::new(value);
    // Private fixture metadata changes before any publication or retain.
    unsafe {
        owner.pointer.as_mut().limit = limit;
        owner.pointer.as_mut().probe = Some(probe.clone());
    }
    owner
}
fn atomic<T>(value: T, limit: usize, probe: &Arc<TestProbe>) -> AtomicShared<T> {
    let mut owner = AtomicShared::new(value);
    unsafe {
        owner.pointer.as_mut().limit = limit;
        owner.pointer.as_mut().probe = Some(probe.clone());
    }
    owner
}
fn frees(probe: &TestProbe) -> usize {
    probe.frees.load(Ordering::SeqCst)
}

#[test]
fn local_lifetime_weak_phases_and_exact_unwrap() {
    let (payload, drops) = value();
    let control = probe();
    let first = local(payload, COUNT_LIMIT, &control);
    let second = first.retain();
    let view = first.payload();
    assert_eq!(view.text, "initialized payload");
    second.release();
    assert_eq!(view.text, "initialized payload");
    let weak = first.downgrade();
    let upgraded = weak.upgrade().unwrap();
    let identity = first.pointer;
    let failed = first.try_unwrap().err().unwrap();
    assert_eq!(failed.pointer, identity);
    assert_eq!(unsafe { failed.pointer.as_ref().strong.get() }, 2);
    assert_eq!(failed.payload().text, "initialized payload");
    upgraded.release();
    let mut extracted = failed.try_unwrap().ok().unwrap();
    extracted.text.push_str(" extracted");
    assert!(weak.upgrade().is_none());
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    assert_eq!(frees(&control), 0);
    let dead = weak.retain();
    weak.release();
    assert_eq!(frees(&control), 0);
    dead.release();
    assert_eq!(frees(&control), 1);
    assert_eq!(extracted.text, "initialized payload extracted");
    drop(extracted);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn atomic_lifetime_weak_phases_and_exact_unwrap() {
    let (payload, drops) = value();
    let control = probe();
    let first = atomic(payload, COUNT_LIMIT, &control);
    let second = first.retain();
    let view = first.payload();
    second.release();
    assert_eq!(view.text, "initialized payload");
    let weak = first.downgrade();
    let upgraded = weak.upgrade().unwrap();
    let identity = first.pointer;
    let failed = first.try_unwrap().err().unwrap();
    assert_eq!(failed.pointer, identity);
    assert_eq!(
        unsafe { failed.pointer.as_ref().strong.load(Ordering::Relaxed) },
        2
    );
    assert_eq!(failed.payload().text, "initialized payload");
    upgraded.release();
    let mut extracted = failed.try_unwrap().ok().unwrap();
    extracted.text.push_str(" extracted");
    assert!(weak.upgrade().is_none());
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    assert_eq!(frees(&control), 0);
    let dead = weak.retain();
    weak.release();
    assert_eq!(frees(&control), 0);
    dead.release();
    assert_eq!(frees(&control), 1);
    drop(extracted);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn isolated_destruction_and_empty_weak() {
    let empty = LocalWeak::<String>::empty();
    assert!(empty.upgrade().is_none());
    assert!(empty.retain().upgrade().is_none());
    let empty = AtomicWeak::<String>::empty();
    assert!(empty.upgrade().is_none());
    assert!(empty.retain().upgrade().is_none());
    let (payload, drops) = value();
    let control = probe();
    let owner = local(payload, COUNT_LIMIT, &control);
    let weak = owner.downgrade();
    owner.release();
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert_eq!(frees(&control), 0);
    assert!(weak.upgrade().is_none());
    drop(weak.retain());
    weak.release();
    assert_eq!(frees(&control), 1);
    let (payload, drops) = value();
    let control = probe();
    let owner = atomic(payload, COUNT_LIMIT, &control);
    let weak = owner.downgrade();
    owner.release();
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert_eq!(frees(&control), 0);
    assert!(weak.upgrade().is_none());
    weak.release();
    assert_eq!(frees(&control), 1);
}

#[test]
fn exact_small_ceiling_boundaries() {
    assert_eq!(COUNT_LIMIT, (1usize << (COUNT_BITS - 1)) - 1);
    let control = probe();
    let owner = local(41, 3, &control);
    let second = owner.retain();
    let third = second.retain();
    assert_eq!(unsafe { owner.pointer.as_ref().strong.get() }, 3);
    third.release();
    let weak = owner.downgrade();
    let weak2 = weak.retain();
    assert_eq!(unsafe { owner.pointer.as_ref().weak.get() }, 3);
    let upgraded = weak.upgrade().unwrap();
    assert_eq!(*upgraded.payload(), 41);
    assert_eq!(unsafe { owner.pointer.as_ref().strong.get() }, 3);
    drop((owner, second, upgraded, weak, weak2));
    assert_eq!(frees(&control), 1);
    let control = probe();
    let owner = atomic(43, 3, &control);
    let second = owner.retain();
    let third = second.retain();
    assert_eq!(
        unsafe { owner.pointer.as_ref().strong.load(Ordering::Relaxed) },
        3
    );
    third.release();
    let weak = owner.downgrade();
    let weak2 = weak.retain();
    assert_eq!(
        unsafe { owner.pointer.as_ref().weak.load(Ordering::Relaxed) },
        3
    );
    let upgraded = weak.upgrade().unwrap();
    assert_eq!(*upgraded.payload(), 43);
    assert_eq!(
        unsafe { owner.pointer.as_ref().strong.load(Ordering::Relaxed) },
        3
    );
    drop((owner, second, upgraded, weak, weak2));
    assert_eq!(frees(&control), 1);
}

#[test]
fn upgrade_wins_and_drop_wins_schedules() {
    for upgrade_first in [true, false] {
        let (payload, drops) = value();
        let control = probe();
        let owner = atomic(payload, COUNT_LIMIT, &control);
        let weak = owner.downgrade();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel();
        let observer = thread::spawn(move || {
            if !upgrade_first {
                go_rx.recv().unwrap();
            }
            let result = weak.upgrade();
            ready_tx.send(result.is_some()).unwrap();
            if upgrade_first {
                go_rx.recv().unwrap();
            }
            if let Some(strong) = result {
                assert_eq!(strong.payload().text, "initialized payload");
                strong.release();
            }
            weak.release();
        });
        if upgrade_first {
            assert!(ready_rx.recv().unwrap());
            owner.release();
            assert_eq!(drops.load(Ordering::SeqCst), 0);
            go_tx.send(()).unwrap();
        } else {
            owner.release();
            assert_eq!(drops.load(Ordering::SeqCst), 1);
            go_tx.send(()).unwrap();
            assert!(!ready_rx.recv().unwrap());
        }
        observer.join().unwrap();
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        assert_eq!(frees(&control), 1);
    }
}

#[test]
fn unwrap_upgrade_live_handle_schedules() {
    for upgrade_first in [true, false] {
        let (payload, drops) = value();
        let control = probe();
        let owner = atomic(payload, COUNT_LIMIT, &control);
        let weak = owner.downgrade();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel();
        let observer = thread::spawn(move || {
            if !upgrade_first {
                go_rx.recv().unwrap();
            }
            let result = weak.upgrade();
            ready_tx.send(result.is_some()).unwrap();
            if upgrade_first {
                go_rx.recv().unwrap();
            }
            if let Some(strong) = result {
                assert_eq!(strong.payload().text, "initialized payload");
                strong.release();
            }
            weak.release();
        });
        if upgrade_first {
            assert!(ready_rx.recv().unwrap());
            let identity = owner.pointer;
            let failed = owner.try_unwrap().err().unwrap();
            assert_eq!(failed.pointer, identity);
            assert_eq!(failed.payload().text, "initialized payload");
            failed.release();
            assert_eq!(drops.load(Ordering::SeqCst), 0);
            go_tx.send(()).unwrap();
        } else {
            let extracted = owner.try_unwrap().ok().unwrap();
            go_tx.send(()).unwrap();
            assert!(!ready_rx.recv().unwrap());
            assert_eq!(drops.load(Ordering::SeqCst), 0);
            assert_eq!(extracted.text, "initialized payload");
            drop(extracted);
        }
        observer.join().unwrap();
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        assert_eq!(frees(&control), 1);
    }
    // Upgrade may succeed, release its new obligation, then unwrap may succeed.
    let owner = AtomicShared::new(String::from("both, sequentially"));
    let weak = owner.downgrade();
    thread::spawn(move || weak.upgrade().unwrap().release())
        .join()
        .unwrap();
    assert_eq!(owner.try_unwrap().ok().unwrap(), "both, sequentially");
}

struct PausedDrop {
    entered: mpsc::Sender<()>,
    finish: Arc<std::sync::atomic::AtomicBool>,
    drops: Arc<AtomicUsize>,
}
impl Drop for PausedDrop {
    fn drop(&mut self) {
        self.entered.send(()).unwrap();
        while !self.finish.load(Ordering::Acquire) {
            thread::yield_now();
        }
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn zero_is_not_destructor_completion_and_implicit_weak_pins_control() {
    let control = probe();
    let drops = Arc::new(AtomicUsize::new(0));
    let (entered_tx, entered_rx) = mpsc::channel();
    let finish = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let owner = atomic(
        PausedDrop {
            entered: entered_tx,
            finish: finish.clone(),
            drops: drops.clone(),
        },
        COUNT_LIMIT,
        &control,
    );
    let weak = owner.downgrade();
    let destructor = thread::spawn(move || owner.release());
    entered_rx.recv().unwrap();
    assert!(weak.upgrade().is_none());
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    assert_eq!(frees(&control), 0);
    weak.release();
    assert_eq!(frees(&control), 0);
    finish.store(true, Ordering::Release);
    destructor.join().unwrap();
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert_eq!(frees(&control), 1);
}

#[test]
fn simultaneous_final_releases_and_upgrade_fan_in() {
    // Fixed before execution: 64 repetitions, 8 independently owned weak handles.
    for _ in 0..64 {
        let (payload, drops) = value();
        let control = probe();
        let owner = atomic(payload, COUNT_LIMIT, &control);
        let second = owner.retain();
        let barrier = Arc::new(Barrier::new(3));
        let a = barrier.clone();
        let b = barrier.clone();
        let first_drop = thread::spawn(move || {
            a.wait();
            owner.release();
        });
        let second_drop = thread::spawn(move || {
            b.wait();
            second.release();
        });
        barrier.wait();
        first_drop.join().unwrap();
        second_drop.join().unwrap();
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        assert_eq!(frees(&control), 1);

        let (payload, drops) = value();
        let control = probe();
        let owner = atomic(payload, COUNT_LIMIT, &control);
        let barrier = Arc::new(Barrier::new(9));
        let observers: Vec<_> = (0..8)
            .map(|_| {
                let weak = owner.downgrade();
                let barrier = barrier.clone();
                thread::spawn(move || {
                    barrier.wait();
                    for _ in 0..32 {
                        if let Some(strong) = weak.upgrade() {
                            assert_eq!(strong.payload().text, "initialized payload");
                            strong.release();
                        }
                    }
                    weak
                })
            })
            .collect();
        barrier.wait();
        owner.release();
        let weak_handles = observers
            .into_iter()
            .map(|observer| observer.join().unwrap())
            .collect::<Vec<_>>();
        // All upgrading threads must finish before zero becomes mandatory.
        for weak in weak_handles {
            assert!(weak.upgrade().is_none());
            weak.release();
        }
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        assert_eq!(frees(&control), 1);
    }
}

#[test]
fn simultaneous_unwrap_upgrade_keeps_winning_upgrade_live() {
    // 128 races. Observer holds success until the extraction claim completes.
    for _ in 0..128 {
        let (payload, drops) = value();
        let control = probe();
        let owner = atomic(payload, COUNT_LIMIT, &control);
        let weak = owner.downgrade();
        let barrier = Arc::new(Barrier::new(2));
        let other = barrier.clone();
        let (result_tx, result_rx) = mpsc::channel();
        let (finish_tx, finish_rx) = mpsc::channel();
        let observer = thread::spawn(move || {
            other.wait();
            let upgraded = weak.upgrade();
            result_tx.send(upgraded.is_some()).unwrap();
            finish_rx.recv().unwrap();
            if let Some(strong) = upgraded {
                assert_eq!(strong.payload().text, "initialized payload");
                strong.release();
            }
            weak.release();
        });
        barrier.wait();
        let result = owner.try_unwrap();
        let upgraded = result_rx.recv().unwrap();
        assert_eq!(result.is_ok(), !upgraded);
        match result {
            Ok(payload) => {
                assert_eq!(payload.text, "initialized payload");
                assert_eq!(drops.load(Ordering::SeqCst), 0);
                drop(payload);
            }
            Err(owner) => owner.release(),
        }
        finish_tx.send(()).unwrap();
        observer.join().unwrap();
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        assert_eq!(frees(&control), 1);
    }
}

#[test]
fn publication_and_final_release_visibility() {
    // These fields use independently lawful Rust atomic mutation. They are not
    // automatically admitted Khan interior-mutability payloads.
    struct Writes {
        a: AtomicUsize,
        b: AtomicUsize,
        seen: Arc<AtomicUsize>,
    }
    impl Drop for Writes {
        fn drop(&mut self) {
            self.seen.store(
                self.a.load(Ordering::Relaxed) + self.b.load(Ordering::Relaxed),
                Ordering::SeqCst,
            );
        }
    }
    let seen = Arc::new(AtomicUsize::new(0));
    let owner = AtomicShared::new(Writes {
        a: AtomicUsize::new(0),
        b: AtomicUsize::new(0),
        seen: seen.clone(),
    });
    let second = owner.retain();
    let a = thread::spawn(move || {
        owner.payload().a.store(17, Ordering::Relaxed);
        owner.release();
    });
    let b = thread::spawn(move || {
        second.payload().b.store(23, Ordering::Relaxed);
        second.release();
    });
    a.join().unwrap();
    b.join().unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 40);

    let owner = AtomicShared::new(String::from("channel-published"));
    let weak = owner.downgrade();
    let (tx, rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        let weak: AtomicWeak<String> = rx.recv().unwrap();
        assert_eq!(weak.upgrade().unwrap().payload(), "channel-published");
    });
    tx.send(weak).unwrap();
    reader.join().unwrap();
    owner.release();

    // Relaxed completion flag controls the schedule but contributes no
    // release/acquire publication edge. Successful upgrade supplies Acquire.
    let owner = AtomicShared::new(AtomicUsize::new(0));
    let writer = owner.retain();
    let weak = owner.downgrade();
    let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let signal = completed.clone();
    let thread = thread::spawn(move || {
        writer.payload().store(1, Ordering::Relaxed);
        writer.release();
        signal.store(true, Ordering::Relaxed);
    });
    while !completed.load(Ordering::Relaxed) {
        thread::yield_now();
    }
    let reader = weak.upgrade().unwrap();
    assert_eq!(reader.payload().load(Ordering::Relaxed), 1);
    reader.release();
    thread.join().unwrap();
    drop((owner, weak));
}

#[test]
fn weak_back_edges_and_intentional_leaks_stay_safe() {
    struct LocalNode {
        parent: Cell<Option<LocalWeak<LocalNode>>>,
        drops: Arc<AtomicUsize>,
    }
    impl Drop for LocalNode {
        fn drop(&mut self) {
            let weak = self.parent.take().unwrap();
            assert!(weak.upgrade().is_none());
            weak.release();
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }
    let drops = Arc::new(AtomicUsize::new(0));
    let control = probe();
    let node = local(
        LocalNode {
            parent: Cell::new(None),
            drops: drops.clone(),
        },
        COUNT_LIMIT,
        &control,
    );
    node.payload().parent.set(Some(node.downgrade()));
    node.release();
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert_eq!(frees(&control), 1);

    struct AtomicNode {
        parent: OnceLock<AtomicWeak<AtomicNode>>,
        drops: Arc<AtomicUsize>,
    }
    impl Drop for AtomicNode {
        fn drop(&mut self) {
            assert!(self.parent.get().unwrap().upgrade().is_none());
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }
    let drops = Arc::new(AtomicUsize::new(0));
    let control = probe();
    let node = atomic(
        AtomicNode {
            parent: OnceLock::new(),
            drops: drops.clone(),
        },
        COUNT_LIMIT,
        &control,
    );
    assert!(node.payload().parent.set(node.downgrade()).is_ok());
    thread::spawn(move || node.release()).join().unwrap();
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert_eq!(frees(&control), 1);

    let (payload, drops) = value();
    let owner = LocalShared::new(payload);
    let weak = owner.downgrade();
    std::mem::forget(owner);
    let live = weak.upgrade().unwrap();
    assert_eq!(live.payload().text, "initialized payload");
    live.release();
    weak.release();
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    let (payload, drops) = value();
    let owner = AtomicShared::new(payload);
    let weak = owner.downgrade();
    std::mem::forget(owner);
    let live = thread::spawn(move || weak.upgrade().unwrap())
        .join()
        .unwrap();
    assert_eq!(live.payload().text, "initialized payload");
    live.release();
    assert_eq!(drops.load(Ordering::SeqCst), 0);
}

#[test]
fn retained_strong_cycles_leak_without_early_destruction() {
    struct LocalCycle {
        back: Cell<Option<LocalShared<LocalCycle>>>,
        value: usize,
        drops: Arc<AtomicUsize>,
    }
    impl Drop for LocalCycle {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }
    let drops = Arc::new(AtomicUsize::new(0));
    let control = probe();
    let owner = local(
        LocalCycle {
            back: Cell::new(None),
            value: 79,
            drops: drops.clone(),
        },
        COUNT_LIMIT,
        &control,
    );
    owner.payload().back.set(Some(owner.retain()));
    let weak = owner.downgrade();
    owner.release();
    let live = weak.upgrade().unwrap();
    assert_eq!(live.payload().value, 79);
    live.release();
    weak.release();
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    assert_eq!(frees(&control), 0);

    struct AtomicCycle {
        back: OnceLock<AtomicShared<AtomicCycle>>,
        value: usize,
        drops: Arc<AtomicUsize>,
    }
    impl Drop for AtomicCycle {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }
    let drops = Arc::new(AtomicUsize::new(0));
    let control = probe();
    let owner = atomic(
        AtomicCycle {
            back: OnceLock::new(),
            value: 83,
            drops: drops.clone(),
        },
        COUNT_LIMIT,
        &control,
    );
    assert!(owner.payload().back.set(owner.retain()).is_ok());
    let weak = owner.downgrade();
    thread::spawn(move || owner.release()).join().unwrap();
    let live = weak.upgrade().unwrap();
    assert_eq!(live.payload().value, 83);
    live.release();
    weak.release();
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    assert_eq!(frees(&control), 0);
}

#[test]
fn zero_size_and_overaligned_payloads() {
    #[repr(align(4096))]
    struct Aligned(u64);
    let local = LocalShared::new(Aligned(71));
    assert_eq!(local.payload() as *const _ as usize % 4096, 0);
    assert_eq!(local.try_unwrap().ok().unwrap().0, 71);
    let atomic = AtomicShared::new(Aligned(73));
    assert_eq!(atomic.payload() as *const _ as usize % 4096, 0);
    assert_eq!(atomic.try_unwrap().ok().unwrap().0, 73);
    LocalShared::new(()).release();
    AtomicShared::new(()).release();
}

#[test]
fn terminal_cases() {
    const ENV: &str = "KHAN_SHARED_TERMINAL_CASE";
    if let Ok(case) = std::env::var(ENV) {
        let control = probe();
        match case.as_str() {
            "local-retain" => {
                let owner = local(1, 2, &control);
                let _held = owner.retain();
                let _overflow = owner.retain();
            }
            "local-downgrade" => {
                let owner = local(1, 2, &control);
                let _held = owner.downgrade();
                let _overflow = owner.downgrade();
            }
            "local-weak-retain" | "local-dead-weak-retain" => {
                let owner = local(1, 2, &control);
                let weak = owner.downgrade();
                if case == "local-dead-weak-retain" {
                    owner.release();
                    let _held = weak.retain();
                    let _overflow = weak.retain();
                } else {
                    let _overflow = weak.retain();
                }
            }
            "local-upgrade" => {
                let owner = local(1, 2, &control);
                let weak = owner.downgrade();
                let _held = owner.retain();
                let _overflow = weak.upgrade();
            }
            "atomic-retain" => {
                let owner = atomic(1, 2, &control);
                let _held = owner.retain();
                let _overflow = owner.retain();
            }
            "atomic-downgrade" => {
                let owner = atomic(1, 2, &control);
                let _held = owner.downgrade();
                let _overflow = owner.downgrade();
            }
            "atomic-weak-retain" | "atomic-dead-weak-retain" => {
                let owner = atomic(1, 2, &control);
                let weak = owner.downgrade();
                if case == "atomic-dead-weak-retain" {
                    owner.release();
                    let _held = weak.retain();
                    let _overflow = weak.retain();
                } else {
                    let _overflow = weak.retain();
                }
            }
            "atomic-upgrade" => {
                let owner = atomic(1, 2, &control);
                let weak = owner.downgrade();
                let _held = owner.retain();
                let _overflow = weak.upgrade();
            }
            "atomic-overflow-race" => {
                let owner = atomic(1, 2, &control);
                let barrier = Arc::new(Barrier::new(3));
                let threads: Vec<_> = (0..2).map(|_| (barrier.clone(), &owner)).collect();
                thread::scope(|scope| {
                    for (barrier, borrowed) in threads {
                        scope.spawn(move || {
                            barrier.wait();
                            let held = borrowed.retain();
                            // A successful contender never releases before
                            // the other contender encounters the ceiling.
                            loop {
                                std::hint::black_box(&held);
                                thread::park();
                            }
                        });
                    }
                    barrier.wait();
                });
            }
            "local-destructor" | "atomic-destructor" => {
                struct Panics;
                impl Drop for Panics {
                    fn drop(&mut self) {
                        eprintln!("PAYLOAD_DROP_ONCE");
                        panic!("payload destructor rejected");
                    }
                }
                struct CallerCleanup;
                impl Drop for CallerCleanup {
                    fn drop(&mut self) {
                        eprintln!("RESUMED_CALLER_CLEANUP");
                    }
                }
                let _outer = CallerCleanup;
                let _caught = std::panic::catch_unwind(|| {
                    if case == "local-destructor" {
                        LocalShared::new(Panics).release();
                    } else {
                        AtomicShared::new(Panics).release();
                    }
                });
                eprintln!("RESUMED_AFTER_CATCH");
            }
            _ => panic!("unknown terminal fixture"),
        }
        panic!("terminal operation returned");
    }
    let cases = [
        "local-retain",
        "local-downgrade",
        "local-weak-retain",
        "local-dead-weak-retain",
        "local-upgrade",
        "atomic-retain",
        "atomic-downgrade",
        "atomic-weak-retain",
        "atomic-dead-weak-retain",
        "atomic-upgrade",
        "atomic-overflow-race",
        "local-destructor",
        "atomic-destructor",
    ];
    let selector = format!(
        "{}::terminal_cases",
        module_path!()
            .split_once("::")
            .expect("test module below crate root")
            .1
    );
    for case in cases {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", selector.as_str(), "--nocapture"])
            .env(ENV, case)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{case} unexpectedly returned");
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(output.status.signal(), Some(6), "{case}: {output:?}");
        }
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        let expected = if case.ends_with("destructor") {
            "destructor-failure"
        } else {
            "reference-count-overflow"
        };
        assert!(diagnostic.contains(expected), "{case}: {diagnostic}");
        assert!(!diagnostic.contains("terminal operation returned"));
        if case.ends_with("destructor") {
            assert_eq!(diagnostic.matches("PAYLOAD_DROP_ONCE").count(), 1);
            assert!(!diagnostic.contains("RESUMED_CALLER_CLEANUP"));
            assert!(!diagnostic.contains("RESUMED_AFTER_CATCH"));
        }
    }
}

#[test]
fn retirement_preserves_terminal_zero_and_implicit_weak_until_guard_drop() {
    let (payload, drops) = value();
    let control = probe();
    let owner = local(payload, COUNT_LIMIT, &control);
    let other = owner.retain();
    assert!(other.retire().is_none());
    assert_eq!(owner.payload().text, "initialized payload");
    let weak = owner.downgrade();
    let mut retired = owner.retire().unwrap();
    assert!(weak.upgrade().is_none());
    drop(weak);
    assert_eq!(frees(&control), 0);
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    retired.payload_mut().text.push_str(" retired");
    assert_eq!(retired.payload_mut().text, "initialized payload retired");
    drop(retired);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert_eq!(frees(&control), 1);

    let (payload, drops) = value();
    let control = probe();
    let owner = atomic(payload, COUNT_LIMIT, &control);
    let other = owner.retain();
    assert!(other.retire().is_none());
    let weak = owner.downgrade();
    let mut retired = owner.retire().unwrap();
    thread::spawn(move || {
        assert!(weak.upgrade().is_none());
        drop(weak);
    })
    .join()
    .unwrap();
    assert_eq!(frees(&control), 0);
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    retired.payload_mut().text.push_str(" retired");
    drop(retired);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert_eq!(frees(&control), 1);
}

#[test]
fn atomic_retirement_acquires_published_payload_and_survives_cross_thread_weak_release() {
    let (payload, drops) = value();
    let control = probe();
    let owner = atomic(payload, COUNT_LIMIT, &control);
    let weak = owner.downgrade();
    let mut retired = thread::spawn(move || owner.retire().unwrap())
        .join()
        .unwrap();
    assert_eq!(retired.payload_mut().text, "initialized payload");
    assert!(weak.upgrade().is_none());
    drop(weak);
    assert_eq!(frees(&control), 0);
    drop(retired);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert_eq!(frees(&control), 1);
}
