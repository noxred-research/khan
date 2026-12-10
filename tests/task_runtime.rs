//! Native Rust consumers only. These do not enable Khan source task capabilities.
#![cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]

use khan::shared_runtime::{AtomicShared, AtomicWeak};
use khan::task_runtime::{
    Cancellation, ReceiveError, SendFailure, TaskOutcome, bounded_channel, scope,
};
use std::fs;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};

fn n(value: usize) -> NonZeroUsize {
    NonZeroUsize::new(value).unwrap()
}
static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "khan-task-runtime-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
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
    let runtime = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime");
    let source = dir.join(format!("{name}.rs"));
    fs::write(&source, format!(
        "#[path = {:?}] mod task_runtime;\n#[path = {:?}] mod shared_runtime;\nuse task_runtime::*;\nuse shared_runtime::*;\nuse std::num::NonZeroUsize;\nfn n() -> NonZeroUsize {{ NonZeroUsize::new(2).unwrap() }}\n{body}\n",
        runtime.join("task_runtime.rs"), runtime.join("shared_ownership.rs"))).unwrap();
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
fn public_atomic_owners_and_weak_handles_cross_actual_task_and_channel() {
    let owner = AtomicShared::new(String::from("immutable"));
    let weak = owner.downgrade();
    let report = scope(n(2), |tasks| {
        let (sender, mut receiver) = bounded_channel(n(1), &tasks.cancellation());
        let publish = tasks
            .spawn(owner, move |owner, _| {
                sender.send(owner).unwrap_or_else(|_| panic!("send failed"));
            })
            .ok()
            .unwrap();
        match publish.join() {
            TaskOutcome::Completed(()) => (),
            _ => panic!("publication failed"),
        }
        let received = receiver.receive().unwrap();
        assert_eq!(received.payload(), "immutable");
        let extraction = tasks
            .spawn((received, weak), |(owner, weak), _| {
                assert_eq!(weak.upgrade().unwrap().payload(), "immutable");
                let payload = owner.try_unwrap().ok().unwrap();
                assert!(weak.upgrade().is_none());
                payload
            })
            .ok()
            .unwrap();
        match extraction.join() {
            TaskOutcome::Completed(value) => value,
            _ => panic!("extraction failed"),
        }
    });
    assert_eq!(report.body.ok().as_deref(), Some("immutable"));
    assert_eq!(report.unjoined_panics, 0);
    let report = scope(n(1), |tasks| {
        let task = tasks
            .spawn(AtomicWeak::<String>::empty(), |weak, _| {
                weak.upgrade().is_none()
            })
            .ok()
            .unwrap();
        assert!(matches!(task.join(), TaskOutcome::Completed(true)));
    });
    assert!(report.body.is_ok());
}

#[test]
fn public_borrowed_children_cannot_escape_dropped_or_forgotten_handles() {
    for forget in [false, true] {
        let mut value = 0;
        let started = Barrier::new(2);
        let report = scope(n(1), |tasks| {
            let task = tasks
                .spawn(&mut value, |value, cancellation| {
                    started.wait();
                    cancellation.wait_cancelled();
                    *value = 83;
                })
                .ok()
                .unwrap();
            started.wait();
            if forget {
                std::mem::forget(task);
            } else {
                drop(task);
            }
        });
        assert!(report.body.is_ok());
        assert_eq!(value, 83);
    }
}

#[test]
fn public_channel_returns_same_allocation_and_disconnect_drains_fifo() {
    let cancellation = Cancellation::new();
    let (sender, mut receiver) = bounded_channel(n(1), &cancellation);
    let fork = sender.fork();
    sender.send(Box::new(89)).unwrap();
    let input = Box::new(97);
    let identity = input.as_ref() as *const i32;
    let rejected = fork.try_send(input).unwrap_err();
    assert_eq!(rejected.reason, SendFailure::Full);
    assert_eq!(rejected.input.as_ref() as *const i32, identity);
    drop(sender);
    drop(fork);
    assert_eq!(*receiver.receive().unwrap(), 89);
    assert_eq!(receiver.receive().unwrap_err(), ReceiveError::Disconnected);
}

#[test]
fn standalone_consumer_runs_real_borrowed_and_atomic_transfers() {
    let scratch = Scratch::new();
    let body = r#"
fn main() {
    let mut borrowed = 101;
    let report = scope(n(), |tasks| {
        let task = tasks.spawn(&mut borrowed, |input, _| { *input += 2; }).ok().unwrap();
        assert!(matches!(task.join(), TaskOutcome::Completed(())));
        // Moving a unique Cell is legal; sharing AtomicShared<Cell> is not.
        let (cell_sender, mut cell_receiver) = bounded_channel(n(), &tasks.cancellation());
        let cell_task = tasks.spawn(std::cell::Cell::new(113), move |cell, _| {
            cell.set(127);
            cell_sender.send(cell).unwrap();
        }).ok().unwrap();
        assert!(matches!(cell_task.join(), TaskOutcome::Completed(())));
        assert_eq!(cell_receiver.receive().unwrap().get(), 127);
        let (sender, mut receiver) = bounded_channel(n(), &tasks.cancellation());
        let input = AtomicShared::new(vec![107, 109]);
        let weak = input.downgrade();
        let task = tasks.spawn((input, weak), move |(owner, weak), _| {
            assert_eq!(weak.upgrade().unwrap().payload(), &[107, 109]);
            sender.send(owner).unwrap_or_else(|_| panic!("publication failed"));
            weak
        }).ok().unwrap();
        let weak = match task.join() { TaskOutcome::Completed(weak) => weak, _ => panic!("join failed") };
        let received = receiver.receive().unwrap();
        assert_eq!(received.try_unwrap().ok().unwrap(), [107, 109]);
        assert!(weak.upgrade().is_none());
    });
    assert!(report.body.is_ok());
    assert_eq!(report.unjoined_panics, 0);
    assert_eq!(borrowed, 103);
}
"#;
    let result = compile(&scratch.0, "standalone_tasks", body, true);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let result = Command::new(scratch.0.join("standalone_tasks"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn host_capability_affinity_and_scope_lifetime_compile_rejections() {
    let scratch = Scratch::new();
    let mut cases: Vec<(String, String, &str)> = Vec::new();
    for family in ["LocalShared", "LocalWeak"] {
        let input = if family == "LocalShared" {
            "LocalShared::new(1)"
        } else {
            "LocalWeak::<i32>::empty()"
        };
        cases.push((
            format!("{}_spawn", family.to_lowercase()),
            format!(
                "fn main() {{ scope(n(), |s| {{ let _ = s.spawn({input}, |input, _| input); }}); }}"
            ),
            "E0277",
        ));
        cases.push((format!("{}_channel", family.to_lowercase()), format!(
            "fn main() {{ let c = Cancellation::new(); let (tx, _) = bounded_channel::<{family}<i32>>(n(), &c); let _ = tx.send({input}); }}"), "E0277"));
    }
    for family in ["AtomicShared", "AtomicWeak"] {
        let input = if family == "AtomicShared" {
            "AtomicShared::new(std::cell::Cell::new(1))"
        } else {
            "AtomicWeak::<std::cell::Cell<i32>>::empty()"
        };
        cases.push((
            format!("{}_cell_spawn", family.to_lowercase()),
            format!(
                "fn main() {{ scope(n(), |s| {{ let _ = s.spawn({input}, |input, _| input); }}); }}"
            ),
            "E0277",
        ));
        cases.push((format!("{}_cell_channel", family.to_lowercase()), format!(
            "fn main() {{ let c = Cancellation::new(); let _ = bounded_channel::<{family}<std::cell::Cell<i32>>>(n(), &c); }}"), "E0277"));
    }
    cases.push(("nested_local_spawn".into(),
        "fn main() { scope(n(), |s| { let _ = s.spawn(AtomicShared::new(LocalShared::new(1)), |input, _| input); }); }".into(), "E0277"));
    cases.push(("nested_local_channel".into(),
        "fn main() { let c = Cancellation::new(); let _ = bounded_channel::<AtomicShared<LocalShared<i32>>>(n(), &c); }".into(), "E0277"));
    cases.push(("non_send_closure".into(),
        "fn main() { let local = std::rc::Rc::new(1); scope(n(), |s| { let _ = s.spawn(1, move |input, _| input + *local); }); }".into(), "E0277"));
    cases.push(("non_send_result".into(),
        "fn main() { scope(n(), |s| { let _ = s.spawn(1, |input, _| std::rc::Rc::new(input)); }); }".into(), "E0277"));
    let guard_source = r#"
struct JoinOnDrop<'scope>(Option<Task<'scope, usize>>);
impl Drop for JoinOnDrop<'_> {
    fn drop(&mut self) { let _ = self.0.take().unwrap().join(); }
}
fn main() {
    scope(n(), |tasks| {
        let first = tasks.spawn(131usize, |value, _| value).ok().unwrap();
        let second = tasks.spawn(first, |dependency, _| JoinOnDrop(Some(dependency))).ok().unwrap();
        drop(second);
    });
}
"#;
    let rejected = compile(
        &scratch.0,
        "scope_bound_result_destructor_join",
        guard_source,
        false,
    );
    assert!(
        !rejected.status.success(),
        "scope-bound task controls entered an abandoned result"
    );
    cases.push(("join_twice".into(),
        "fn main() { scope(n(), |s| { let task = s.spawn(1, |input, _| input).ok().unwrap(); let _ = task.join(); let _ = task.join(); }); }".into(), "E0382"));
    cases.push(("send_moved_owner".into(),
        "fn main() { let c = Cancellation::new(); let (tx, _) = bounded_channel(n(), &c); let owner = AtomicShared::new(1); let _ = tx.send(owner); owner.release(); }".into(), "E0382"));
    let rejected = compile(
        &scratch.0,
        "escaped_task",
        "fn main() { let _escaped = scope(n(), |s| s.spawn(1, |input, _| input).ok().unwrap()); }",
        false,
    );
    assert!(!rejected.status.success(), "task escaped its native scope");
    cases.push(("escaped_borrowed_channel".into(),
        "fn main() { let escaped; { let mut value = 1; let c = Cancellation::new(); let (tx, rx) = bounded_channel(n(), &c); tx.send(&mut value).unwrap(); escaped = rx; } drop(escaped); }".into(), "E0597"));
    cases.push(("atomic_mutation_authority".into(),
        "fn main() { scope(n(), |s| { let _ = s.spawn(AtomicShared::new(String::new()), |owner, _| owner.payload().push_str(\"not allowed\")); }); }".into(), "E0596"));
    cases.push((
        "clone_task".into(),
        "fn require<T: Clone>() {} fn main() { require::<Task<'static, i32>>(); }".into(),
        "E0277",
    ));
    cases.push((
        "clone_receiver".into(),
        "fn require<T: Clone>() {} fn main() { require::<Receiver<i32>>(); }".into(),
        "E0277",
    ));
    for (name, body, diagnostic) in cases {
        let result = compile(&scratch.0, &name, &body, false);
        assert!(!result.status.success(), "{name} compiled unexpectedly");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(diagnostic), "{name}: {stderr}");
    }
}
