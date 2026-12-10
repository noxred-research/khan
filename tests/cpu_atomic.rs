//! Real native Rust consumers only; Khan source CPU admission remains closed.
#![cfg(all(
    not(target_family = "wasm"),
    target_has_atomic = "8",
    target_has_atomic = "32",
    target_has_atomic = "64",
    target_has_atomic = "ptr"
))]

use khan::cpu_atomic::{Atomic, ThreadAtomic};
use khan::cpu_atomic_contract::Order;
use khan::shared_runtime::AtomicShared;
use khan::task_runtime::{Cancellation, TaskOutcome, bounded_channel, scope};
use std::fs;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

fn n(value: usize) -> NonZeroUsize {
    NonZeroUsize::new(value).unwrap()
}

struct ReleaseStart(Cancellation);
impl Drop for ReleaseStart {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[test]
fn public_nominal_cells_remain_explicit_and_thread_cells_stay_usable_locally() {
    fn local_step(cell: ThreadAtomic<i32>) -> ThreadAtomic<i32> {
        assert_eq!(cell.fetch_add(1, Order::Relaxed), Ok(7));
        cell
    }
    let local = local_step(ThreadAtomic::new(7i32));
    let process = Atomic::new(local.load(Order::Relaxed).unwrap());
    assert_eq!(process.load(Order::Acquire), Ok(8));
    assert_eq!(local.load(Order::Relaxed), Ok(8));
    let local_shared = AtomicShared::new(ThreadAtomic::new(true));
    assert_eq!(local_shared.payload().fetch_not(Order::SeqCst), Ok(true));
    assert_eq!(local_shared.payload().load(Order::SeqCst), Ok(false));
}

#[test]
fn actual_task_and_channel_publish_same_atomic_cell_and_weak_alias() {
    let owner = AtomicShared::new(Atomic::new(17i32));
    let weak = owner.downgrade();
    let identity = owner.payload() as *const Atomic<i32>;
    let report = scope(n(2), |tasks| {
        let (sender, mut receiver) = bounded_channel(n(1), &tasks.cancellation());
        let writer = tasks
            .spawn(owner, move |owner, _| {
                assert_eq!(owner.payload().exchange(23, Order::Release), Ok(17));
                sender
                    .send(owner)
                    .unwrap_or_else(|_| panic!("publication failed"));
            })
            .ok()
            .unwrap();
        assert!(matches!(writer.join(), TaskOutcome::Completed(())));
        let received = receiver.receive().unwrap();
        assert_eq!(received.payload() as *const Atomic<i32>, identity);
        assert_eq!(received.payload().load(Order::Acquire), Ok(23));
        let reader = tasks
            .spawn((received, weak), |(owner, weak), _| {
                let alias = weak.upgrade().unwrap();
                assert!(std::ptr::eq(owner.payload(), alias.payload()));
                assert_eq!(
                    alias
                        .payload()
                        .compare_exchange(23, 29, Order::AcqRel, Order::Acquire),
                    Ok((23, true))
                );
                drop(alias);
                (owner, weak)
            })
            .ok()
            .unwrap();
        let (owner, weak) = match reader.join() {
            TaskOutcome::Completed(value) => value,
            _ => panic!("reader failed"),
        };
        assert_eq!(owner.payload().load(Order::Acquire), Ok(29));
        let cell = owner.try_unwrap().ok().unwrap();
        assert!(weak.upgrade().is_none());
        assert_eq!(cell.load(Order::Relaxed), Ok(29));
    });
    assert!(report.body.is_ok());
    assert_eq!(report.unjoined_panics, 0);
    assert_eq!(report.cleanup_panics, 0);
    assert!(!report.cancelled);
}

#[test]
fn release_acquire_handshake_orders_payload_through_real_shared_task_inputs() {
    struct Published {
        payload: Atomic<i64>,
        ready: Atomic<bool>,
        start: Cancellation,
    }
    let owner = AtomicShared::new(Published {
        payload: Atomic::new(0),
        ready: Atomic::new(false),
        start: Cancellation::new(),
    });
    let reader_input = owner.retain();
    let report = scope(n(2), |tasks| {
        let release = ReleaseStart(owner.payload().start.clone());
        let writer = tasks
            .spawn(owner, |owner, cancellation| {
                let state = owner.payload();
                state.start.wait_cancelled();
                for value in 1..=128 {
                    while state.ready.load(Order::Acquire).unwrap() {
                        assert!(!cancellation.is_cancelled(), "reader failed");
                        std::thread::yield_now();
                    }
                    state.payload.store(value, Order::Relaxed).unwrap();
                    state.ready.store(true, Order::Release).unwrap();
                }
                owner
            })
            .ok()
            .unwrap();
        let reader = tasks
            .spawn(reader_input, |owner, cancellation| {
                let state = owner.payload();
                state.start.wait_cancelled();
                let mut observed = Vec::new();
                for expected in 1..=128 {
                    while !state.ready.load(Order::Acquire).unwrap() {
                        assert!(!cancellation.is_cancelled(), "writer failed");
                        std::thread::yield_now();
                    }
                    let actual = state.payload.load(Order::Relaxed).unwrap();
                    assert_eq!(actual, expected);
                    observed.push(actual);
                    state.ready.store(false, Order::Release).unwrap();
                }
                observed
            })
            .ok()
            .unwrap();
        release.0.cancel();
        let observed = match reader.join() {
            TaskOutcome::Completed(observed) => observed,
            _ => panic!("reader failed"),
        };
        assert_eq!(observed, (1..=128).collect::<Vec<i64>>());
        let owner = match writer.join() {
            TaskOutcome::Completed(owner) => owner,
            _ => panic!("writer failed"),
        };
        assert_eq!(owner.payload().payload.load(Order::Acquire), Ok(128));
        assert_eq!(owner.payload().ready.load(Order::Acquire), Ok(false));
    });
    assert!(report.body.is_ok());
    assert_eq!(report.unjoined_panics, 0);
    assert_eq!(report.cleanup_panics, 0);
    assert!(!report.cancelled);
}

#[test]
fn concurrent_real_tasks_return_every_unique_old_value_and_exact_final_cell() {
    struct Counter {
        cell: Atomic<i64>,
        start: Cancellation,
    }
    let owner = AtomicShared::new(Counter {
        cell: Atomic::new(0),
        start: Cancellation::new(),
    });
    let report = scope(n(4), |tasks| {
        let release = ReleaseStart(owner.payload().start.clone());
        let mut children = Vec::new();
        for _ in 0..4 {
            children.push(
                tasks
                    .spawn(owner.retain(), |owner, _| {
                        let counter = owner.payload();
                        counter.start.wait_cancelled();
                        (0..256)
                            .map(|_| counter.cell.fetch_add(1, Order::Relaxed).unwrap())
                            .collect::<Vec<_>>()
                    })
                    .ok()
                    .unwrap(),
            );
        }
        release.0.cancel();
        let mut old = Vec::new();
        for child in children {
            match child.join() {
                TaskOutcome::Completed(values) => old.extend(values),
                _ => panic!("increment task failed"),
            }
        }
        old.sort_unstable();
        assert_eq!(old, (0..1024).collect::<Vec<i64>>());
        assert_eq!(owner.payload().cell.load(Order::Acquire), Ok(1024));
    });
    assert!(report.body.is_ok());
    assert_eq!(report.unjoined_panics, 0);
    assert_eq!(report.cleanup_panics, 0);
    assert!(!report.cancelled);
}

// Match task_runtime.rs's real rustc consumer convention. Each source imports
// actual runtime modules; no source-text assertion or test-only atomic hook.
static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "khan-cpu-atomic-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn compile(dir: &Path, name: &str, body: &str, executable: bool) -> std::process::Output {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let source = dir.join(format!("{name}.rs"));
    fs::write(&source, format!(
        "#[path = {:?}] mod cpu_atomic_contract;\n#[path = {:?}] mod cpu_atomic;\n#[path = {:?}] mod task_runtime;\n#[path = {:?}] mod shared_runtime;\nuse cpu_atomic::*;\nuse cpu_atomic_contract::*;\nuse task_runtime::*;\nuse shared_runtime::*;\nuse std::num::NonZeroUsize;\nfn n() -> NonZeroUsize {{ NonZeroUsize::new(2).unwrap() }}\n{body}\n",
        root.join("src/cpu_atomic_contract.rs"), root.join("runtime/cpu_atomic.rs"),
        root.join("runtime/task_runtime.rs"), root.join("runtime/shared_ownership.rs"),
    )).unwrap();
    let mut command = Command::new("rustc");
    command
        .arg(source)
        .args(["--edition=2024", "--crate-name", name]);
    if !executable {
        command.args(["--crate-type", "lib"]);
    }
    command.arg("-o").arg(dir.join(name)).output().unwrap()
}

#[test]
fn standalone_public_consumer_runs_real_atomic_task_and_channel() {
    let scratch = Scratch::new();
    let body = r#"
fn main() {
    let local = ThreadAtomic::new(3i32);
    assert_eq!(local.fetch_mul(7, Order::AcqRel), Ok(3));
    assert_eq!(local.load(Order::Acquire), Ok(21));
    let report = scope(n(), |tasks| {
        let (sender, mut receiver) = bounded_channel(n(), &tasks.cancellation());
        let owner = AtomicShared::new((Atomic::new(31i64), Atomic::new(false)));
        let task = tasks.spawn(owner, move |owner, _| {
            assert_eq!(owner.payload().0.fetch_add(6, Order::Relaxed), Ok(31));
            owner.payload().1.store(true, Order::Release).unwrap();
            sender.send(owner).unwrap_or_else(|_| panic!("send failed"));
        }).ok().unwrap();
        assert!(matches!(task.join(), TaskOutcome::Completed(())));
        let owner = receiver.receive().unwrap();
        assert_eq!(owner.payload().1.load(Order::Acquire), Ok(true));
        assert_eq!(owner.payload().0.load(Order::Relaxed), Ok(37));
    });
    assert!(report.body.is_ok());
    assert_eq!(report.unjoined_panics, 0);
}
"#;
    let result = compile(&scratch.0, "standalone_cpu_atomic", body, true);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let result = Command::new(scratch.0.join("standalone_cpu_atomic"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn real_compile_rejections_preserve_nominal_locality_and_operation_types() {
    let scratch = Scratch::new();
    let mut cases: Vec<(String, String, &str)> = Vec::new();
    for scalar in ["i32", "i64", "bool"] {
        let literal = if scalar == "bool" { "true" } else { "1" };
        cases.push((format!("local_{scalar}_spawn"), format!(
            "fn main() {{ scope(n(), |s| {{ let _ = s.spawn(ThreadAtomic::<{scalar}>::new({literal}), |input, _| {{ let _ = input.load(Order::Relaxed); }}); }}); }}"), "E0277"));
        cases.push((format!("local_{scalar}_channel"), format!(
            "fn main() {{ let c = Cancellation::new(); let _ = bounded_channel::<ThreadAtomic<{scalar}>>(n(), &c); }}"), "E0277"));
        cases.push((
            format!("local_{scalar}_share"),
            format!(
                "fn require<T: Sync>() {{}} fn main() {{ require::<ThreadAtomic<{scalar}>>(); }}"
            ),
            "E0277",
        ));
        cases.push((format!("local_{scalar}_shared_spawn"), format!(
            "fn main() {{ scope(n(), |s| {{ let _ = s.spawn(AtomicShared::new(ThreadAtomic::<{scalar}>::new({literal})), |input, _| {{ let _ = input.payload().load(Order::Relaxed); }}); }}); }}"), "E0277"));
        cases.push((format!("local_{scalar}_weak_channel"), format!(
            "fn main() {{ let c = Cancellation::new(); let _ = bounded_channel::<AtomicWeak<ThreadAtomic<{scalar}>>>(n(), &c); }}"), "E0277"));
    }
    for family in ["Atomic", "ThreadAtomic"] {
        for operation in ["add", "sub", "mul", "div", "rem", "shl", "shr"] {
            cases.push((format!("{}_bool_{operation}", family.to_lowercase()), format!(
                "fn main() {{ let cell = {family}::new(true); let _ = cell.fetch_{operation}(true, Order::Relaxed); }}"), "E0599"));
        }
        cases.push((format!("{}_bool_neg", family.to_lowercase()), format!(
            "fn main() {{ let cell = {family}::new(true); let _ = cell.fetch_neg(Order::Relaxed); }}"), "E0599"));
        cases.push((format!("{}_integer_not", family.to_lowercase()), format!(
            "fn main() {{ let cell = {family}::new(1i32); let _ = cell.fetch_not(Order::Relaxed); }}"), "E0599"));
        for scalar in ["u32", "u64", "i128", "f32", "f64", "usize"] {
            cases.push((
                format!("{}_{scalar}", family.to_lowercase()),
                format!("fn main() {{ let _ = {family}::<{scalar}>::new(0 as {scalar}); }}"),
                "E0277",
            ));
        }
    }
    cases.push(("local_nested_channel".into(),
        "struct Nested { cell: Option<ThreadAtomic<i32>> } fn main() { let c = Cancellation::new(); let _ = bounded_channel::<Nested>(n(), &c); }".into(), "E0277"));
    cases.push(("local_shared_capture".into(),
        "fn main() { let cell = ThreadAtomic::new(1i32); scope(n(), |s| { let _ = s.spawn(&cell, |cell, _| cell.load(Order::Relaxed)); }); }".into(), "E0277"));
    cases.push((
        "atomic_not_copy".into(),
        "fn require<T: Copy>() {} fn main() { require::<Atomic<i32>>(); }".into(),
        "E0277",
    ));
    cases.push((
        "thread_atomic_not_copy".into(),
        "fn require<T: Copy>() {} fn main() { require::<ThreadAtomic<i32>>(); }".into(),
        "E0277",
    ));
    cases.push((
        "no_scope_laundering".into(),
        "fn process(_: Atomic<i32>) {} fn main() { process(ThreadAtomic::new(1i32)); }".into(),
        "E0308",
    ));
    cases.push((
        "exact_scalar_type".into(),
        "fn main() { let cell = Atomic::new(1i32); let _ = cell.store(1i64, Order::Release); }"
            .into(),
        "E0308",
    ));
    for (name, body, diagnostic) in cases {
        let result = compile(&scratch.0, &name, &body, false);
        assert!(!result.status.success(), "{name} compiled unexpectedly");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(diagnostic), "{name}: {stderr}");
    }
}
