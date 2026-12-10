//! Executable assertions for task-runtime.md (host task/channel runtime, native
//! CPU domain/output components, private CPU source front end) and the memory
//! ADRs K004/K005/K006. Each test names the rule ids it pins.
#![cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]

use khan::cpu_domain::{CpuDomain, CpuError, CpuLimits, FailureKind, Resources, SourceSite};
use khan::cpu_output::CpuOutputProducer;
use khan::shared_runtime::{AtomicShared, AtomicWeak, LocalShared};
use khan::task_runtime::{
    Cancellation, ReceiveError, SendFailure, SpawnFailure, TaskOutcome, bounded_channel, scope,
};
use khan::{Diagnostic, Span};
use std::cell::RefCell;
use std::fs;
use std::io::{self, Write};
use std::num::NonZeroUsize;
use std::os::unix::process::ExitStatusExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;

fn n(value: usize) -> NonZeroUsize {
    NonZeroUsize::new(value).unwrap()
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "khan-spec-task-runtime-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Compile one standalone Rust program that `#[path]`-includes the real runtime
/// sources, with extra rustc flags.
fn rustc(
    dir: &Path,
    name: &str,
    body: &str,
    executable: bool,
    flags: &[&str],
) -> std::process::Output {
    let runtime = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime");
    let source = dir.join(format!("{name}.rs"));
    fs::write(
        &source,
        format!(
            "#[path = {:?}] mod task_runtime;\n#[path = {:?}] mod shared_runtime;\n#[allow(unused_imports)] use task_runtime::*;\n#[allow(unused_imports)] use shared_runtime::*;\n#[allow(unused_imports)] use std::num::NonZeroUsize;\n#[allow(dead_code)] fn n() -> NonZeroUsize {{ NonZeroUsize::new(2).unwrap() }}\n{body}\n",
            runtime.join("task_runtime.rs"),
            runtime.join("shared_ownership.rs")
        ),
    )
    .unwrap();
    let mut command = Command::new("rustc");
    command
        .arg(&source)
        .args(["--edition=2024", "--crate-name", name])
        .args(flags);
    if !executable {
        command.args(["--crate-type", "lib"]);
    }
    command.arg("-o").arg(dir.join(name)).output().unwrap()
}

fn build_binary(dir: &Path, name: &str, body: &str, flags: &[&str]) -> PathBuf {
    let result = rustc(dir, name, body, true, flags);
    assert!(
        result.status.success(),
        "{name} failed to compile: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    dir.join(name)
}

fn site(start: usize) -> SourceSite {
    SourceSite {
        unit: Arc::from("spec/worker.kh"),
        digest: [41; 32],
        span: Span::new(start, start + 3),
    }
}

fn completed<T>(outcome: TaskOutcome<T>) -> T {
    match outcome {
        TaskOutcome::Completed(value) => value,
        TaskOutcome::Cancelled => panic!("task was cancelled"),
        TaskOutcome::Panicked(_) => panic!("task panicked"),
    }
}

// ---------------------------------------------------------------------------
// TASKRT-010: spawn failure recovery and destructor unwinds.
// ---------------------------------------------------------------------------

const ABORT_AND_FAILURE_PROGRAM: &str = r#"
use std::sync::atomic::{AtomicUsize, Ordering};
struct Bomb;
impl Drop for Bomb {
    fn drop(&mut self) { panic!("second panic during unwinding"); }
}
struct Hostile;
impl Drop for Hostile {
    fn drop(&mut self) { std::panic::panic_any(Hostile); }
}
struct Inert;
static LEFT: AtomicUsize = AtomicUsize::new(1);
struct Flaky;
impl Drop for Flaky {
    fn drop(&mut self) {
        if LEFT.swap(0, Ordering::SeqCst) == 1 { std::panic::panic_any(Inert); }
    }
}
fn main() {
    std::panic::set_hook(Box::new(|_| {}));
    let scenario = std::env::args().nth(1).unwrap();
    match scenario.as_str() {
        "thread_failure" => {
            let report = scope(NonZeroUsize::new(1).unwrap(), |tasks| {
                for round in 0..2 {
                    let input = Box::new(41 + round);
                    let identity = &*input as *const i32 as usize;
                    match tasks.spawn(input, |input, _| *input) {
                        Ok(_) => panic!("thread creation unexpectedly succeeded"),
                        Err(error) => {
                            assert!(matches!(error.reason, SpawnFailure::Thread(_)), "{:?}", error.reason);
                            assert_eq!(&*error.input as *const i32 as usize, identity);
                            assert_eq!(*error.input, 41 + round);
                        }
                    }
                }
            });
            assert!(report.body.is_ok());
            println!("THREAD_FAILURE_RECOVERED");
        }
        "double_panic_in_closure" => {
            let _ = scope(NonZeroUsize::new(1).unwrap(), |tasks| {
                let task = tasks.spawn((), |_, _| { let _bomb = Bomb; panic!("first panic"); }).ok().unwrap();
                let _ = task.join();
            });
            println!("SURVIVED");
        }
        "hostile_cleanup_payload" => {
            let started = std::sync::Barrier::new(2);
            let _ = scope(NonZeroUsize::new(1).unwrap(), |tasks| {
                let _task = tasks.spawn(&started, |started, _| -> () { started.wait(); std::panic::panic_any(Hostile) }).ok().unwrap();
                started.wait();
            });
            println!("SURVIVED");
        }
        "recoverable_cleanup_unwind" => {
            let started = std::sync::Barrier::new(2);
            let report = scope(NonZeroUsize::new(1).unwrap(), |tasks| {
                let _task = tasks.spawn(&started, |started, _| -> () { started.wait(); std::panic::panic_any(Flaky) }).ok().unwrap();
                started.wait();
            });
            println!("unjoined={} cleanup={}", report.unjoined_panics, report.cleanup_panics);
        }
        "task_panic" => {
            let _ = scope(NonZeroUsize::new(1).unwrap(), |tasks| {
                let task = tasks.spawn((), |_, _| panic!("task panic")).ok().unwrap();
                let _ = task.join();
            });
            println!("SURVIVED");
        }
        other => panic!("unknown scenario {other}"),
    }
}
"#;

#[test]
fn spawn_returns_the_original_input_when_thread_creation_fails_and_closure_destructor_unwind_is_a_panic()
 {
    // TASKRT-010. A process limited to one task for its user cannot create a native thread,
    // which is an ordinary OS creation failure.
    let scratch = Scratch::new();
    let binary = build_binary(&scratch.0, "scenarios", ABORT_AND_FAILURE_PROGRAM, &[]);
    let output = Command::new("sh")
        .args(["-c", "ulimit -u 1 && exec \"$0\" \"$@\""])
        .arg(&binary)
        .arg("thread_failure")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "THREAD_FAILURE_RECOVERED",
        "two consecutive failed spawns in a one-slot scope: input recovered, slot released"
    );

    // A destructor unwind of the consumed closure is a panic out of spawn, never an
    // `Err(SpawnError)`.
    struct PanicOnDrop;
    impl Drop for PanicOnDrop {
        fn drop(&mut self) {
            panic!("closure destructor");
        }
    }
    let report = scope(n(1), |tasks| {
        tasks.cancellation().cancel();
        let guard = PanicOnDrop;
        catch_unwind(AssertUnwindSafe(|| {
            tasks
                .spawn(5, move |input, _| {
                    let _keep = &guard;
                    input
                })
                .map(|task| task.join())
                .map_err(|error| error.reason)
        }))
    });
    match report.body.expect("scope body returned") {
        Err(payload) => assert_eq!(
            payload.downcast_ref::<&str>().copied(),
            Some("closure destructor")
        ),
        Ok(_) => panic!("closure destructor unwind must escape spawn as a panic"),
    }
}

// ---------------------------------------------------------------------------
// TASKRT-016: spawn_scoped under thread::scope; not a pool; nested scopes.
// ---------------------------------------------------------------------------

#[test]
fn tasks_run_on_fresh_native_threads_without_pooling_and_independent_scopes_nest() {
    let caller = thread::current().id();
    let release = Barrier::new(2);
    let report = scope(n(1), |tasks| {
        let first = completed(
            tasks
                .spawn((), |_, _| thread::current().id())
                .ok()
                .unwrap()
                .join(),
        );
        let second = completed(
            tasks
                .spawn((), |_, _| thread::current().id())
                .ok()
                .unwrap()
                .join(),
        );
        assert_ne!(first, caller, "work runs off the calling thread");
        assert_ne!(second, caller);
        assert_ne!(
            first, second,
            "sequential tasks never reuse a pooled worker"
        );
        // The outer scope's only slot is held by this running child while the child
        // opens its own independent, separately bounded scope and runs two tasks.
        let holder = tasks
            .spawn(&release, |release, _| {
                let inner = scope(n(2), |inner| {
                    let a = inner.spawn(6, |value, _| value * 7).ok().unwrap();
                    let b = inner.spawn(10, |value, _| value + 1).ok().unwrap();
                    (completed(a.join()), completed(b.join()))
                });
                assert_eq!(inner.unjoined_panics, 0);
                release.wait();
                inner.body.ok().unwrap()
            })
            .ok()
            .unwrap();
        let rejected = tasks.spawn(0, |value, _| value).err().unwrap();
        assert!(matches!(rejected.reason, SpawnFailure::Full));
        // A nested independent scope in the body is also legal while the outer scope is full.
        let nested = scope(n(1), |inner| {
            completed(
                inner
                    .spawn(3, |value, _| value * value)
                    .ok()
                    .unwrap()
                    .join(),
            )
        });
        assert_eq!(nested.body.ok(), Some(9));
        release.wait();
        completed(holder.join())
    });
    assert_eq!(report.body.ok(), Some((42, 11)));
    assert_eq!(report.unjoined_panics, 0);
    assert_eq!(report.cleanup_panics, 0);
}

// ---------------------------------------------------------------------------
// TASKRT-029: double panic / panic=abort / cleanup payload abort.
// ---------------------------------------------------------------------------

#[test]
fn double_panic_panic_abort_and_hostile_cleanup_payload_abort_but_a_single_cleanup_unwind_is_counted()
 {
    // TASKRT-029.
    let scratch = Scratch::new();
    let unwind = build_binary(
        &scratch.0,
        "scenarios_unwind",
        ABORT_AND_FAILURE_PROGRAM,
        &[],
    );
    let abort_mode = build_binary(
        &scratch.0,
        "scenarios_abort",
        ABORT_AND_FAILURE_PROGRAM,
        &["-C", "panic=abort"],
    );
    let run = |binary: &Path, scenario: &str| Command::new(binary).arg(scenario).output().unwrap();
    const SIGABRT: i32 = 6;
    for (binary, scenario) in [
        (&unwind, "double_panic_in_closure"),
        (&unwind, "hostile_cleanup_payload"),
        (&abort_mode, "task_panic"),
    ] {
        let output = run(binary, scenario);
        assert_eq!(
            output.status.signal(),
            Some(SIGABRT),
            "{scenario}: expected process abort, got {:?} / stdout {}",
            output.status,
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(
            !String::from_utf8_lossy(&output.stdout).contains("SURVIVED"),
            "{scenario} returned to the caller"
        );
    }
    // Contrast: one catchable destructor unwind is a counted cleanup panic, not an abort.
    let output = run(&unwind, "recoverable_cleanup_unwind");
    assert!(output.status.success(), "{:?}", output.status);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "unjoined=1 cleanup=1"
    );
    // And an ordinary caught task panic under unwinding is a recoverable Panicked outcome.
    let output = run(&unwind, "task_panic");
    assert!(output.status.success(), "{:?}", output.status);
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "SURVIVED");
}

// ---------------------------------------------------------------------------
// TASKRT-046 / TASKRT-130: caller-thread output dispatcher with real workers.
// ---------------------------------------------------------------------------

struct CallerWriter {
    bytes: Rc<RefCell<Vec<u8>>>,
    caller: thread::ThreadId,
}
impl Write for CallerWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert_eq!(
            thread::current().id(),
            self.caller,
            "writer stays on the caller"
        );
        assert!(bytes.len() <= 512);
        self.bytes.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn total(resources: Resources) -> usize {
    resources.jobs
        + resources.scopes
        + resources.channels
        + resources.endpoints
        + resources.queue_slots
        + resources.roots
        + resources.loans
        + resources.payload_bytes
        + resources.metadata_bytes
        + resources.threads
        + resources.stack_bytes
        + resources.output_chunks
        + resources.pending_output_bytes
}

#[test]
fn moved_thirty_two_element_owner_sums_992_across_two_threads_with_caller_thread_output() {
    // TASKRT-046 (first consumer) and TASKRT-130 (caller dispatches until every thread joined).
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let root = domain.new_context(None).unwrap();
    let child_context = domain.new_context(None).unwrap();
    let (mut root_output, mut dispatcher) =
        CpuOutputProducer::new(domain.clone(), root.clone()).unwrap();
    let mut child_output = root_output.fork(child_context).unwrap();
    let launch = domain
        .reserve(Resources {
            jobs: 2,
            threads: 2,
            ..Resources::default()
        })
        .unwrap();
    let caller = thread::current().id();
    let execution = thread::spawn(move || {
        let buffer: Vec<i64> = (0..32).collect();
        let allocation = buffer.as_ptr() as usize;
        let first: i64 = buffer.iter().sum();
        root_output
            .print(&format!("root sum {first}\u{0}"), site(1))
            .unwrap();
        let report = scope(n(1), |tasks| {
            let task = tasks
                .spawn(buffer, move |buffer, _| {
                    let second: i64 = buffer.iter().sum();
                    child_output
                        .print(&format!("child sum {second} é\u{0}"), site(10))
                        .unwrap();
                    (buffer, second)
                })
                .ok()
                .unwrap();
            completed(task.join())
        });
        assert_eq!(report.unjoined_panics, 0);
        let (buffer, second) = report.body.ok().unwrap();
        assert_eq!(buffer.as_ptr() as usize, allocation, "moved, never copied");
        assert_eq!(buffer.len(), 32);
        root_output.print("done", site(20)).unwrap();
        first + second
    });
    let bytes = Rc::new(RefCell::new(Vec::new()));
    let mut writer = CallerWriter {
        bytes: bytes.clone(),
        caller,
    };
    let report = dispatcher.run(&mut writer);
    let sum = execution.join().unwrap();
    drop(launch);
    assert_eq!(sum, 992);
    assert!(report.failure.is_none());
    assert_eq!(
        report.acknowledged.as_slice(),
        "root sum 496\u{0}child sum 496 é\u{0}done".as_bytes()
    );
    assert_eq!(bytes.borrow().as_slice(), report.acknowledged.as_slice());
    drop(dispatcher);
    let live = domain.snapshot().resources;
    assert_eq!(
        (live.jobs, live.threads),
        (0, 0),
        "job/thread counts retired"
    );
    assert_eq!(live.pending_output_bytes, 0);
    assert_eq!(live.output_chunks, 0);
    assert_eq!(live.queue_slots, 0);
    assert!(
        total(live) > 0,
        "the acknowledged history stays charged while its owner lives"
    );
    drop(report);
    drop(root);
    let after = domain.snapshot().resources;
    assert_eq!(after.payload_bytes, 0);
    assert!(
        total(after) < total(live),
        "dropping the report owner releases the history charge"
    );
}

#[test]
fn failing_writer_leaves_600_physical_bytes_but_only_512_acknowledged_and_both_threads_join() {
    // TASKRT-046 (second consumer).
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let root = domain.new_context(None).unwrap();
    let child = domain.new_context(None).unwrap();
    let (mut producer, mut dispatcher) =
        CpuOutputProducer::new(domain.clone(), root.clone()).unwrap();
    let child_producer = producer.fork(child.clone()).unwrap();
    let execution = thread::spawn(move || {
        let helper = thread::spawn(move || drop(child_producer));
        let error = producer.print(&"a".repeat(1024), site(100)).unwrap_err();
        helper.join().unwrap();
        error
    });
    struct Failing {
        physical: Vec<u8>,
        calls: usize,
    }
    impl Write for Failing {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.calls += 1;
            let reachable = self.physical.len();
            if reachable >= 600 {
                return Err(io::Error::other("sink failed"));
            }
            // Accept whole chunks until the physical sink holds exactly 600 'a' bytes.
            let accept = bytes.len().min(600 - reachable);
            self.physical.extend_from_slice(&bytes[..accept]);
            Ok(accept)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Failing {
        physical: Vec::new(),
        calls: 0,
    };
    let report = dispatcher.run(&mut writer);
    let CpuError::Failed(worker_failure) = execution.join().unwrap() else {
        panic!("the producer observed the original writer failure")
    };
    let failure = report.failure.as_ref().expect("writer failure retained");
    assert_eq!(
        writer.physical,
        vec![b'a'; 600],
        "the sink holds 600 physical bytes"
    );
    assert_eq!(
        report.acknowledged.as_slice(),
        vec![b'a'; 512].as_slice(),
        "only the complete first chunk is acknowledged"
    );
    assert_eq!(failure.diagnostic().code, "R104");
    assert_eq!(failure.ticket(), worker_failure.ticket());
    assert_eq!(failure.site().span, Span::new(100, 103));
    assert_eq!(failure.origin(), Some(root.id()));
    assert!(matches!(failure.kind(), FailureKind::Writer));
    assert_eq!(root.failure().unwrap().ticket(), failure.ticket());
    drop(dispatcher);
    let held = total(domain.snapshot().resources);
    assert!(held > 0, "moved history and the failure stay charged");
    let acknowledged = report.acknowledged;
    assert_eq!(acknowledged.as_slice().len(), 512);
    assert_eq!(total(domain.snapshot().resources), held);
    drop(acknowledged);
    assert!(total(domain.snapshot().resources) < held);
}

// ---------------------------------------------------------------------------
// TASKRT-059: RunLimits vs native output ceiling (reference execution).
// ---------------------------------------------------------------------------

fn checked(source: &str, profile: khan::check::LanguageProfile) -> khan::CheckedProgram {
    khan::generics::compile_with_profile(source, &Default::default(), &Default::default(), profile)
        .unwrap()
}

#[test]
fn native_reference_output_uses_the_lesser_of_the_run_limit_and_the_native_ceiling() {
    // TASKRT-059 (also TASKRT-130: the caller-owned, non-Send writer is serviced on the caller).
    use khan::eval::{self, RunLimits};
    use khan::reference_image::ReferenceImage;
    let source = "fn main() { 0 while { dup 250000 < } { dup println 1 + } drop }";
    // Reference limit lower than the native ceiling (1 MiB): the reference limit wins.
    let small = RunLimits {
        max_output_bytes: 100,
        max_steps: 50_000_000,
        ..RunLimits::default()
    };
    let program = khan::compile(source).unwrap();
    let mut direct = Vec::new();
    let direct_error =
        eval::execute_with_writer(&program, "main", vec![], &small, &mut direct).unwrap_err();
    let image = ReferenceImage::from_checked(program.clone(), "main", &small).unwrap();
    let bytes = Rc::new(RefCell::new(Vec::new()));
    let mut writer = CallerWriter {
        bytes: bytes.clone(),
        caller: thread::current().id(),
    };
    let report = khan::reference_native::execute(image, &small, &mut writer).unwrap();
    let failure = report.failure.as_ref().expect("reference limit enforced");
    assert_eq!(failure.diagnostic().code, direct_error.code);
    assert!(report.acknowledged.as_slice().len() <= 100);
    assert_eq!(report.acknowledged.as_slice(), direct.as_slice());
    assert_eq!(bytes.borrow().as_slice(), direct.as_slice());
    // Reference limit above the ceiling (4 MiB): the native ceiling (1 MiB) wins while the
    // direct reference writer keeps its original behavior and succeeds.
    let large = RunLimits {
        max_output_bytes: 4 * 1024 * 1024,
        max_steps: 50_000_000,
        ..RunLimits::default()
    };
    let mut direct = Vec::new();
    eval::execute_with_writer(&program, "main", vec![], &large, &mut direct)
        .expect("existing direct reference writer API is unchanged");
    assert!(
        direct.len() > 1_048_576,
        "program output exceeds the native ceiling"
    );
    let image = ReferenceImage::from_checked(program, "main", &large).unwrap();
    let mut sink = Vec::new();
    let report = khan::reference_native::execute(image, &large, &mut sink).unwrap();
    assert!(report.failure.is_some(), "native ceiling enforced");
    let ack = report.acknowledged.as_slice();
    assert!(
        ack.len() <= 1_048_576 && ack.len() > 1_048_576 - 16,
        "{}",
        ack.len()
    );
    assert_eq!(
        ack,
        &direct[..ack.len()],
        "acknowledged output is an exact prefix"
    );
    assert_eq!(sink, ack);
}

// ---------------------------------------------------------------------------
// TASKRT-086 / TASKRT-123 / TASKRT-128: CPU domain cancellation, failures, cleanup.
// ---------------------------------------------------------------------------

#[test]
fn ancestor_cancellation_flows_down_and_nested_failure_propagates_to_the_enclosing_worker_siblings()
{
    // TASKRT-086.
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let outer = domain.open_scope(None).unwrap();
    let inner = domain.open_scope(Some(outer.id())).unwrap();
    let unrelated = domain.open_scope(None).unwrap();
    inner.cancel();
    assert!(inner.is_cancelled());
    assert!(
        !outer.is_cancelled(),
        "a nested request never cancels its ancestor"
    );
    assert!(!unrelated.is_cancelled());
    let inner_two = domain.open_scope(Some(outer.id())).unwrap();
    let worker = domain.new_context(Some(outer.id())).unwrap();
    let sibling = domain.new_context(Some(outer.id())).unwrap();
    let nested_child = domain.new_context(Some(inner_two.id())).unwrap();
    let other_scope_context = domain.new_context(Some(unrelated.id())).unwrap();
    outer.cancel();
    assert!(
        inner_two.is_cancelled(),
        "ancestor cancellation propagates downward"
    );
    assert!(nested_child.is_cancelled());
    assert!(worker.is_cancelled() && sibling.is_cancelled());
    assert!(!other_scope_context.is_cancelled() && !unrelated.is_cancelled());
    assert!(matches!(
        domain.open_scope(Some(outer.id())),
        Err(CpuError::Cancelled)
    ));
    assert!(matches!(
        domain.new_context(Some(inner_two.id())),
        Err(CpuError::Cancelled)
    ));

    // Failure in a nested scope cancels only that scope; propagating it into the
    // enclosing worker then cancels that worker's sibling domain with the same ticket.
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let outer = domain.open_scope(None).unwrap();
    let nested = domain.open_scope(Some(outer.id())).unwrap();
    let worker = domain.new_context(Some(outer.id())).unwrap();
    let sibling = domain.new_context(Some(outer.id())).unwrap();
    let child = domain.new_context(Some(nested.id())).unwrap();
    let failure = child.fail(
        Diagnostic::new("R100", "child trap", Span::new(7, 9)),
        site(7),
        FailureKind::Source,
    );
    assert!(nested.is_cancelled() && child.is_cancelled());
    assert!(
        !outer.is_cancelled() && !worker.is_cancelled() && !sibling.is_cancelled(),
        "the nested failure alone does not reach the ancestor"
    );
    let propagated = domain.propagate(&worker, &failure).unwrap();
    assert_eq!(propagated.ticket(), failure.ticket());
    assert_eq!(propagated.origin(), Some(child.id()));
    assert_eq!(propagated.diagnostic().code, "R100");
    assert!(outer.is_cancelled());
    assert!(
        sibling.is_cancelled(),
        "the worker's sibling domain is cancelled"
    );
    assert!(
        domain.check().is_ok(),
        "an ordinary failure is not a domain failure"
    );
}

#[test]
fn ordinary_failures_request_sibling_cancellation_stay_first_sticky_and_unhandled_until_observed() {
    // TASKRT-123.
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let scope_a = domain.open_scope(None).unwrap();
    let scope_b = domain.open_scope(None).unwrap();
    let a1 = domain.new_context(Some(scope_a.id())).unwrap();
    let a2 = domain.new_context(Some(scope_a.id())).unwrap();
    let b1 = domain.new_context(Some(scope_b.id())).unwrap();
    let first = a1.fail(
        Diagnostic::new("R100", "bounds", Span::new(1, 2)),
        site(1),
        FailureKind::Source,
    );
    assert!(
        a2.is_cancelled(),
        "siblings of the failing task are cancelled"
    );
    assert!(!b1.is_cancelled(), "other scopes are untouched");
    let again = a1.fail(
        Diagnostic::new("R102", "later", Span::new(30, 31)),
        site(30),
        FailureKind::Source,
    );
    assert_eq!(
        again.ticket(),
        first.ticket(),
        "first substantive diagnostic is sticky"
    );
    assert_eq!(again.diagnostic().code, "R100");
    let second = b1.fail(
        Diagnostic::new("R103", "other", Span::new(5, 6)),
        site(5),
        FailureKind::Source,
    );
    assert!(second.ticket() > first.ticket(), "tickets are monotonic");
    assert_eq!(domain.primary_failure().unwrap().ticket(), first.ticket());
    domain.observe(&first).unwrap();
    assert_eq!(
        domain.primary_failure().unwrap().ticket(),
        second.ticket(),
        "an observed failure is handled; the next unhandled one becomes primary"
    );
    assert_eq!(second.site().span, Span::new(5, 8));
    // Quota exhaustion is a source failure at the exact site and shuts the domain down.
    let limited = CpuDomain::new(CpuLimits {
        work: 10,
        ..CpuLimits::default()
    })
    .unwrap();
    let scope = limited.open_scope(None).unwrap();
    let worker = limited.new_context(Some(scope.id())).unwrap();
    let neighbor = limited.new_context(None).unwrap();
    worker.debit_work(10, &site(90)).unwrap();
    let CpuError::Failed(exhausted) = worker.debit_work(1, &site(91)).unwrap_err() else {
        panic!("work exhaustion is a source failure")
    };
    assert_eq!(exhausted.diagnostic().code, "cpu-work-exhausted");
    assert_eq!(exhausted.site().span, Span::new(91, 94));
    assert!(
        neighbor.is_cancelled(),
        "the domain shut down for every context"
    );
    assert!(matches!(limited.check(), Err(CpuError::Failed(_))));
    // Host child panic: joined panic is observed and cancels the sibling.
    let report = scope_with_panicking_child();
    assert_eq!(report.0, "boom");
    assert!(report.1);
}

fn scope_with_panicking_child() -> (String, bool) {
    let sibling_saw_cancel = AtomicBool::new(false);
    let started = Barrier::new(3);
    let report = scope(n(2), |tasks| {
        let sibling = tasks
            .spawn(
                (&sibling_saw_cancel, &started),
                |(flag, started), cancellation| {
                    started.wait();
                    cancellation.wait_cancelled();
                    flag.store(true, Ordering::SeqCst);
                },
            )
            .ok()
            .unwrap();
        let bad = tasks
            .spawn(&started, |started, _| {
                started.wait();
                panic!("boom");
            })
            .ok()
            .unwrap();
        started.wait();
        let message = match bad.join() {
            TaskOutcome::Panicked(payload) => payload.downcast_ref::<&str>().unwrap().to_string(),
            _ => panic!("expected Panicked"),
        };
        completed(sibling.join());
        message
    });
    assert!(
        sibling_saw_cancel.load(Ordering::SeqCst),
        "the panic cancelled the sibling"
    );
    assert_eq!(
        report.unjoined_panics, 0,
        "a joined panic is not also unjoined"
    );
    (report.body.ok().unwrap(), report.cancelled)
}

#[test]
fn cleanup_failure_is_nonsuppressible_keeps_reservations_and_no_successful_result_follows() {
    // TASKRT-128 (domain half; no quarantine API exists).
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let context = domain.new_context(None).unwrap();
    let held = domain
        .reserve(Resources {
            payload_bytes: 4096,
            roots: 1,
            ..Resources::default()
        })
        .unwrap();
    let before = domain.snapshot().resources;
    assert_eq!((before.payload_bytes, before.roots), (4096, 1));
    let cleanup = context.fail(
        Diagnostic::new("R105", "cleanup failed", Span::new(3, 4)),
        site(3),
        FailureKind::Cleanup,
    );
    assert!(cleanup.is_nonsuppressible());
    assert!(
        matches!(domain.observe(&cleanup), Err(CpuError::Failed(_))),
        "dropping a handled outcome cannot clear a cleanup failure"
    );
    assert!(
        matches!(domain.check(), Err(CpuError::Failed(_))),
        "no success after failed teardown"
    );
    assert!(
        matches!(domain.check(), Err(CpuError::Failed(_))),
        "no retry clears it"
    );
    assert_eq!(domain.primary_failure().unwrap().ticket(), cleanup.ticket());
    let after = domain.snapshot().resources;
    assert_eq!(
        (after.payload_bytes, after.roots),
        (4096, 1),
        "reservations stay charged until retired"
    );
    drop(held);
    assert_eq!(domain.snapshot().resources.payload_bytes, 0);
    // Host scope: a result destructor panic is counted, every later job's cleanup still runs.
    struct Counted(Arc<AtomicUsize>, bool);
    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
            if self.1 {
                panic!("result destructor");
            }
        }
    }
    let drops = Arc::new(AtomicUsize::new(0));
    let started = Barrier::new(3);
    let report = scope(n(2), |tasks| {
        let panicking = Counted(drops.clone(), true);
        let quiet = Counted(drops.clone(), false);
        let _first = tasks
            .spawn((&started, panicking), |(started, input), _| {
                started.wait();
                input
            })
            .ok()
            .unwrap();
        let _second = tasks
            .spawn((&started, quiet), |(started, input), _| {
                started.wait();
                input
            })
            .ok()
            .unwrap();
        started.wait();
        7
    });
    assert_eq!(report.body.ok(), Some(7));
    assert_eq!(
        report.cleanup_panics, 1,
        "a successful body alone does not mean clean teardown"
    );
    assert_eq!(
        drops.load(Ordering::SeqCst),
        2,
        "the later result was still destroyed once"
    );
}

// ---------------------------------------------------------------------------
// TASKRT-133: output cancellation and writer failure boundaries.
// ---------------------------------------------------------------------------

#[test]
fn output_cancellation_rejects_pending_requests_without_io_failure_and_writer_panic_is_guarded() {
    // TASKRT-133.
    let limits = CpuLimits {
        output_chunks: 1,
        pending_output_bytes: 4,
        ..CpuLimits::default()
    };
    let domain = CpuDomain::new(limits).unwrap();
    let scope = domain.open_scope(None).unwrap();
    let context = domain.new_context(Some(scope.id())).unwrap();
    let (mut producer, mut dispatcher) =
        CpuOutputProducer::new(domain.clone(), context.clone()).unwrap();
    let pending = thread::spawn(move || producer.print("abcd", site(1)));
    // Wait (without sleeping) until the request holds its pending-byte reservation.
    loop {
        let epoch = domain.wake().epoch();
        if domain.snapshot().resources.pending_output_bytes == 4 {
            break;
        }
        domain.wake().wait_after(epoch);
    }
    scope.cancel();
    let mut sink = Vec::new();
    let report = dispatcher.run(&mut sink);
    assert!(matches!(pending.join().unwrap(), Err(CpuError::Cancelled)));
    assert!(sink.is_empty(), "nothing was written");
    assert!(report.acknowledged.as_slice().is_empty());
    assert!(report.failure.is_none(), "no I/O failure is invented");
    assert!(context.failure().is_none());
    assert!(domain.primary_failure().is_none());

    // A successful in-flight write may acknowledge despite cancellation raised inside it.
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let scope = domain.open_scope(None).unwrap();
    let context = domain.new_context(Some(scope.id())).unwrap();
    let (mut producer, mut dispatcher) = CpuOutputProducer::new(domain, context).unwrap();
    let execution = thread::spawn(move || producer.print("committed", site(2)));
    struct CancelWriter<'a>(&'a khan::cpu_domain::CpuScope, Vec<u8>);
    impl Write for CancelWriter<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.1.extend_from_slice(bytes);
            self.0.cancel();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = CancelWriter(&scope, Vec::new());
    let report = dispatcher.run(&mut writer);
    execution.join().unwrap().unwrap();
    assert_eq!(report.acknowledged.as_slice(), b"committed");
    assert_eq!(writer.1, b"committed");
    assert!(report.failure.is_none());

    // A panicking writer never unwinds out of the dispatcher: it becomes R104 and the
    // producer's later output is refused.
    let domain = CpuDomain::new(CpuLimits::default()).unwrap();
    let context = domain.new_context(None).unwrap();
    let (mut producer, mut dispatcher) =
        CpuOutputProducer::new(domain.clone(), context.clone()).unwrap();
    let execution = thread::spawn(move || {
        let first = producer.print("x", site(60));
        let second = producer.print("y", site(70));
        (first, second)
    });
    struct PanickingWriter;
    impl Write for PanickingWriter {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            panic!("writer panic");
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let report = dispatcher.run(&mut PanickingWriter);
    let (first, second) = execution.join().unwrap();
    assert!(matches!(first, Err(CpuError::Failed(_))));
    assert!(matches!(second, Err(CpuError::Failed(_))));
    let failure = report.failure.expect("writer panic is a writer failure");
    assert_eq!(failure.diagnostic().code, "R104");
    assert!(matches!(failure.kind(), FailureKind::Writer));
    assert_eq!(failure.site().span, Span::new(60, 63));
    assert!(report.acknowledged.as_slice().is_empty());
    assert!(failure.is_nonsuppressible());
}

// ---------------------------------------------------------------------------
// TASKRT-115: bounded channel capacity and quota ceilings.
// ---------------------------------------------------------------------------

#[test]
fn channels_are_bounded_fifo_single_receiver_and_capped_by_the_domain_allowances() {
    // TASKRT-115 (host component and domain ceilings).
    let cancellation = Cancellation::new();
    // No rendezvous mode: capacity 1 accepts a send with no receiver waiting.
    let (sender, mut receiver) = bounded_channel(n(1), &cancellation);
    sender.try_send(Box::new(7)).unwrap();
    let identity;
    {
        let input = Box::new(8);
        identity = &*input as *const i32;
        let rejected = sender.try_send(input).unwrap_err();
        assert_eq!(rejected.reason, SendFailure::Full, "no unbounded queue");
        assert_eq!(&*rejected.input as *const i32, identity, "no message copy");
    }
    assert_eq!(*receiver.try_receive().unwrap(), 7);
    assert_eq!(
        receiver.try_receive().unwrap_err(),
        ReceiveError::Empty,
        "one message is consumed exactly once (no broadcast)"
    );
    // Queued messages never exceed capacity and arrive in successful enqueue order.
    let (sender, mut receiver) = bounded_channel(n(3), &cancellation);
    for value in [10, 20, 30] {
        sender.try_send(value).unwrap();
    }
    assert_eq!(sender.try_send(40).unwrap_err().reason, SendFailure::Full);
    assert_eq!(receiver.try_receive().unwrap(), 10);
    sender.try_send(40).unwrap();
    assert_eq!(
        [
            receiver.try_receive().unwrap(),
            receiver.try_receive().unwrap(),
            receiver.try_receive().unwrap()
        ],
        [20, 30, 40]
    );
    // Domain ceilings: per-channel 4096, total queue slots 8192, 64 channels, 4096 endpoints.
    let ceiling = CpuLimits::default();
    assert_eq!(
        (
            ceiling.channel_capacity,
            ceiling.queue_slots,
            ceiling.channels,
            ceiling.endpoints
        ),
        (4096, 8192, 64, 4096)
    );
    for (name, limits) in [
        (
            "channel_capacity",
            CpuLimits {
                channel_capacity: 4097,
                ..ceiling
            },
        ),
        (
            "queue_slots",
            CpuLimits {
                queue_slots: 8193,
                ..ceiling
            },
        ),
        (
            "channels",
            CpuLimits {
                channels: 65,
                ..ceiling
            },
        ),
        (
            "endpoints",
            CpuLimits {
                endpoints: 4097,
                ..ceiling
            },
        ),
    ] {
        match CpuDomain::new(limits) {
            Err(CpuError::Invalid(field)) => assert_eq!(field, name),
            other => panic!("{name}: caller limits may lower, never raise: {other:?}"),
        }
    }
    let domain = CpuDomain::new(CpuLimits {
        queue_slots: 8,
        channels: 2,
        ..ceiling
    })
    .unwrap();
    let slots = domain
        .reserve(Resources {
            queue_slots: 8,
            channels: 2,
            ..Resources::default()
        })
        .unwrap();
    assert!(matches!(
        domain.reserve(Resources {
            queue_slots: 1,
            ..Resources::default()
        }),
        Err(CpuError::Quota("queue_slots"))
    ));
    assert!(matches!(
        domain.reserve(Resources {
            channels: 1,
            ..Resources::default()
        }),
        Err(CpuError::Quota("channels"))
    ));
    drop(slots);
    let _again = domain
        .reserve(Resources {
            queue_slots: 8,
            ..Resources::default()
        })
        .unwrap();
}

#[test]
fn receivers_are_unique_and_affine_so_no_competing_receive_or_fork_exists() {
    // TASKRT-115 / TASKRT-085 host half: no receiver clone/fork, sender fork is explicit endpoint
    // duplication, a moved sender cannot be reused.
    let scratch = Scratch::new();
    for (name, body, code) in [
        (
            "clone_receiver",
            "fn require<T: Clone>() {} fn main() { require::<Receiver<i32>>(); }",
            "E0277",
        ),
        (
            "clone_sender",
            "fn require<T: Clone>() {} fn main() { require::<Sender<i32>>(); }",
            "E0277",
        ),
        (
            "copy_task",
            "fn require<T: Copy>() {} fn main() { require::<Task<'static, i32>>(); }",
            "E0277",
        ),
        (
            "reuse_moved_sender",
            "fn main() { let c = Cancellation::new(); let (tx, _rx) = bounded_channel::<i32>(n(), &c); drop(tx); let _ = tx.send(1); }",
            "E0382",
        ),
        (
            "fork_receiver",
            "fn main() { let c = Cancellation::new(); let (_tx, rx) = bounded_channel::<i32>(n(), &c); let _ = rx.fork(); }",
            "E0599",
        ),
    ] {
        let result = rustc(&scratch.0, name, body, false, &[]);
        assert!(!result.status.success(), "{name} compiled unexpectedly");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(code), "{name}: {stderr}");
    }
}

// ---------------------------------------------------------------------------
// TASKRT-120 / TASKRT-121 / TASKRT-122: admission order, slot custody, cancellation.
// ---------------------------------------------------------------------------

#[test]
fn admission_rejection_precedence_checks_cancelled_before_full_and_returns_the_input() {
    // TASKRT-120 (host: Cancelled, Full; Closed is only reachable from a teardown-time spawn
    // that the borrowed `&TaskScope` cannot make from outside; Thread is covered by TASKRT-010).
    let report = scope(n(1), |tasks| {
        let blocker = tasks
            .spawn((), |_, cancellation| {
                cancellation.wait_cancelled();
            })
            .ok()
            .unwrap();
        // The only slot is occupied by the running blocker: Full.
        let full = tasks.spawn(Box::new(1), |input, _| *input).err().unwrap();
        assert!(matches!(full.reason, SpawnFailure::Full));
        assert_eq!(*full.input, 1);
        // Cancellation is checked before Full: the slot is still occupied.
        tasks.cancellation().cancel();
        let cancelled = tasks.spawn(Box::new(2), |input, _| *input).err().unwrap();
        assert!(matches!(cancelled.reason, SpawnFailure::Cancelled));
        assert_eq!(*cancelled.input, 2);
        // The blocker may be cancelled before or after it starts; either way it is joinable.
        assert!(!matches!(blocker.join(), TaskOutcome::Panicked(_)));
    });
    assert!(report.body.is_ok());
    assert!(report.cancelled);
    assert_eq!(report.unjoined_panics, 0);
}

#[test]
fn completed_and_dropped_tasks_keep_their_slot_until_join_and_join_waits_for_the_native_child() {
    // TASKRT-121 (slot custody; nonreused task identity/admission sequence are not part of the
    // host API).
    let report = scope(n(2), |tasks| {
        let cancellation = Cancellation::new();
        let (done_a, mut seen_a) = bounded_channel(n(1), &cancellation);
        let (done_b, mut seen_b) = bounded_channel(n(1), &cancellation);
        let a = tasks
            .spawn(done_a, |done, _| {
                done.send(()).unwrap();
                1
            })
            .ok()
            .unwrap();
        let b = tasks
            .spawn(done_b, |done, _| {
                done.send(()).unwrap();
                2
            })
            .ok()
            .unwrap();
        seen_a.receive().unwrap();
        seen_b.receive().unwrap();
        // Both children have finished (or are finishing), yet both slots stay occupied.
        let full = tasks.spawn((), |_, _| 3).err().unwrap();
        assert!(matches!(full.reason, SpawnFailure::Full));
        drop(a);
        std::mem::forget(b);
        let still_full = tasks.spawn((), |_, _| 3).err().unwrap();
        assert!(
            matches!(still_full.reason, SpawnFailure::Full),
            "dropping or forgetting a handle never frees admission"
        );
    });
    assert!(report.body.is_ok());

    let finished = AtomicBool::new(false);
    let report = scope(n(1), |tasks| {
        let cancellation = Cancellation::new();
        let (tx, mut rx) = bounded_channel::<()>(n(1), &cancellation);
        let task = tasks
            .spawn((&finished, tx), |(finished, tx), _| {
                // Blocked until the body sends nothing: wait for the disconnect-free signal.
                let _tx = tx;
                finished.store(true, Ordering::SeqCst);
                42
            })
            .ok()
            .unwrap();
        // join waits for the native child: the flag is set before the closure returns.
        assert_eq!(completed(task.join()), 42);
        assert!(finished.load(Ordering::SeqCst));
        assert_eq!(rx.receive().unwrap_err(), ReceiveError::Disconnected);
        // The joined slot is reusable, and the registry did not grow.
        let again = tasks.spawn((), |_, _| 43).ok().unwrap();
        let full = tasks.spawn((), |_, _| 44).err().unwrap();
        assert!(matches!(full.reason, SpawnFailure::Full));
        completed(again.join())
    });
    assert_eq!(report.body.ok(), Some(43));
}

#[test]
fn running_tasks_observe_cancellation_cooperatively_and_a_valid_return_stays_completed() {
    // TASKRT-122 (host half). The pre-start check is asserted only as an invariant here: a
    // child either never runs and destroys its packet, or runs; the guaranteed pre-start
    // outcome is covered through admission (TASKRT-120).
    let started = Barrier::new(2);
    let report = scope(n(1), |tasks| {
        let task = tasks
            .spawn(&started, |started, cancellation| {
                started.wait();
                cancellation.wait_cancelled();
                7
            })
            .ok()
            .unwrap();
        started.wait();
        tasks.cancellation().cancel();
        assert_eq!(
            completed(task.join()),
            7,
            "cooperative exit keeps the typed result"
        );
    });
    assert!(report.cancelled);
    // Self-cancel then return: still Completed, never relabeled Cancelled.
    let report = scope(n(1), |tasks| {
        let task = tasks
            .spawn((), |_, cancellation| {
                cancellation.cancel();
                9
            })
            .ok()
            .unwrap();
        completed(task.join())
    });
    assert_eq!(report.body.ok(), Some(9));
    assert!(report.cancelled, "an explicit request is recorded");
    // Routine teardown alone does not label a normal body cancelled.
    let report = scope(n(1), |tasks| {
        completed(tasks.spawn((), |_, _| 1).ok().unwrap().join())
    });
    assert!(!report.cancelled);
    // Race invariant: cancelled children never run user code and destroy input + closure once.
    let mut cancelled_seen = 0;
    for _ in 0..64 {
        let ran = Arc::new(AtomicUsize::new(0));
        let drops = Arc::new(AtomicUsize::new(0));
        struct Probe(Arc<AtomicUsize>);
        impl Drop for Probe {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let outcome = scope(n(1), |tasks| {
            let captured = Probe(drops.clone());
            let seen = ran.clone();
            let task = tasks
                .spawn(Probe(drops.clone()), move |input, _| {
                    seen.fetch_add(1, Ordering::SeqCst);
                    drop(input);
                    drop(captured);
                })
                .ok()
                .unwrap();
            tasks.cancellation().cancel();
            task.join()
        });
        match outcome.body.ok().unwrap() {
            TaskOutcome::Cancelled => {
                cancelled_seen += 1;
                assert_eq!(
                    ran.load(Ordering::SeqCst),
                    0,
                    "no user code after cancellation"
                );
            }
            TaskOutcome::Completed(()) => assert_eq!(ran.load(Ordering::SeqCst), 1),
            TaskOutcome::Panicked(_) => panic!("unexpected panic"),
        }
        assert_eq!(
            drops.load(Ordering::SeqCst),
            2,
            "input and closure destroyed exactly once"
        );
    }
    let _ = cancelled_seen;
}

// ---------------------------------------------------------------------------
// Private CPU source profile (front end only): `cpu-concurrency-experiment-0`.
// ---------------------------------------------------------------------------

use khan::check::LanguageProfile;
use khan::source::Limits;

const CPU_HEADER: &str = "effects [allocation trap nontermination-possible]";
const SPAWN_ARMS: &str = "task.spawn.match { drop } { drop } { drop } { drop } { drop } { drop }";

fn cpu(source: &str) -> Result<khan::check::CheckedProgram, Diagnostic> {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::CpuConcurrencyExperiment0,
    )
}

fn cpu_main(body: &str) -> String {
    format!("fn main() {CPU_HEADER} {{ {body} }}")
}

#[track_caller]
fn reject(source: &str, code: &str, fragments: &[&str]) {
    let error = match cpu(source) {
        Ok(_) => panic!("accepted unexpectedly:\n{source}"),
        Err(error) => error,
    };
    assert_eq!(error.code, code, "{error}\n{source}");
    for fragment in fragments {
        assert!(error.message.contains(fragment), "{error}\n{source}");
    }
}

#[track_caller]
fn accept(source: &str) {
    if let Err(error) = cpu(source) {
        panic!("rejected: {error}\n{source}");
    }
}

#[test]
fn scope_binder_is_fresh_never_a_value_and_type_expressions_cover_the_selected_data_set() {
    // TASKRT-079.
    for ty in [
        "i64",
        "Text",
        "Bytes",
        "Buffer<i64>",
        "Atomic[i64]",
        "AtomicShared[i64]",
        "AtomicWeak[i64]",
        "AtomicShared[AtomicWeak[i64]]",
    ] {
        accept(&cpu_main(&format!(
            "1 task.scope s {{ 2 channel.new s [{ty}] drop drop }}"
        )));
    }
    // Family and ThreadAtomic spellings parse as type expressions; their capability is refused.
    for ty in ["ThreadAtomic[i64]", "LocalWeak[i64]", "LocalShared[i64]"] {
        reject(
            &cpu_main(&format!(
                "1 task.scope s {{ 2 channel.new s [{ty}] drop drop }}"
            )),
            "G002",
            &[ty, "Transfer"],
        );
    }
    // Fresh binder: cannot shadow a live binding, declaration, type or an enclosing scope name.
    for source in [
        cpu_main("1 let s 1 task.scope s { }"),
        format!("fn s() effects [] {{}} {}", cpu_main("1 task.scope s { }")),
        format!("record s {{ x i64 }} {}", cpu_main("1 task.scope s { }")),
        cpu_main("1 task.scope s { 1 task.scope s { } }"),
    ] {
        reject(&source, "G001", &["task scope binder is not fresh"]);
    }
    // Not a value (cannot be captured or pushed) and not rebindable inside its own scope.
    reject(
        &cpu_main("1 task.scope s { s }"),
        "E0203",
        &["unknown word or binding s"],
    );
    reject(
        &cpu_main("1 task.scope s { 2 channel.new s [i64] let s drop drop }"),
        "E0202",
        &["duplicate or reserved binding s"],
    );
    // Sequential scopes may reuse a name: the binder ends with its lexical block.
    accept(&cpu_main("1 task.scope a { } 1 task.scope a { }"));
    // Scope operations require a scope in lexical position.
    reject(
        &cpu_main("2 channel.new s [i64] drop drop"),
        "G001",
        &["CPU operation references no active lexical scope"],
    );
}

#[test]
fn worker_inputs_are_the_whole_explicit_capture_list_with_explicit_interfaces() {
    // TASKRT-080 (rejection halves that do not depend on the resource checker).
    reject(
        &format!(
            "fn w() -> i64 effects [] {{ x }}\nfn main() {CPU_HEADER} {{ 1 let x 1 task.scope s {{ task.spawn s w [] {SPAWN_ARMS} }} }}"
        ),
        "E0203",
        &["unknown word or binding x"],
    );
    reject(
        &format!(
            "word w infer {{ 1 }}\nfn main() {CPU_HEADER} {{ 1 task.scope s {{ task.spawn s w [] {SPAWN_ARMS} }} }}"
        ),
        "CPU001",
        &["worker requires an explicit complete interface, effects and exact type arguments"],
    );
    // Inputs come from stack values in declaration order, lowest first: the written inputs
    // must be present.
    reject(
        &format!(
            "fn w(a i64) -> i64 effects [] {{ a }}\nfn main() {CPU_HEADER} {{ 1 task.scope s {{ task.spawn s w [] {SPAWN_ARMS} }} }}"
        ),
        "E0204",
        &["operand stack underflow"],
    );
    reject(
        &format!(
            "fn w(a i64, b bool) effects [] {{}}\nfn main() {CPU_HEADER} {{ 1 task.scope s {{ true 5 task.spawn s w [] {SPAWN_ARMS} }} }}"
        ),
        "E0205",
        &["nominal/ground types differ: i64 and bool"],
    );
}

#[test]
fn typed_stack_interfaces_scope_limit_prefix_result_and_control_escape() {
    // TASKRT-082 (typing half; positive spawn lowering is blocked by O300 at this commit).
    reject(
        &cpu_main("true task.scope s { }"),
        "E0205",
        &["nominal/ground types differ: bool and i64"],
    );
    // The incoming prefix survives and the escaping result suffix is published after teardown.
    accept(&format!(
        "fn main() -> i64 {CPU_HEADER} {{ 7 1 task.scope s {{ }} }}"
    ));
    accept(&format!(
        "fn main() -> i64 {CPU_HEADER} {{ 1 task.scope s {{ 5 }} }}"
    ));
    // task.join consumes exactly one Task.
    reject(
        &cpu_main("1 task.scope s { 5 task.join }"),
        "G001",
        &["task.join requires the exact Task interface"],
    );
    // No control escapes its scope through a staged result.
    reject(
        &cpu_main("1 task.scope s { 2 channel.new s [i64] } drop drop"),
        "E0300",
        &["CPU scope control escapes through a staged result or prefix"],
    );
}

#[test]
fn task_error_and_every_control_are_affine_opaque_and_unfabricable() {
    // TASKRT-084 / TASKRT-085 (source half).
    // dup/over/implicit copy reject for Sender/Receiver pairs, Task and TaskError.
    reject(
        &cpu_main("1 task.scope s { 2 channel.new s [i64] dup drop drop drop }"),
        "E0205",
        &["control sort cannot be used as a data type"],
    );
    reject(
        &cpu_main("1 task.scope s { 2 channel.new s [i64] over drop drop drop drop }"),
        "E0205",
        &["control sort cannot be used as a data type"],
    );
    reject(
        &format!(
            "fn w() effects [] {{}}\n{}",
            cpu_main(
                "1 task.scope s { task.spawn s w [] task.spawn.match { dup drop drop } { drop } { drop } { drop } { drop } { drop } }"
            )
        ),
        "E0205",
        &["control sort cannot be used as a data type"],
    );
    reject(
        &format!(
            "fn w() effects [] {{}}\n{}",
            cpu_main(
                "1 task.scope s { task.spawn s w [] task.spawn.match { task.join task.join.match { } { } { dup drop drop } } { drop } { drop } { drop } { drop } { drop } }"
            )
        ),
        "E0205",
        &["control sort cannot be used as a data type"],
    );
    // A receiver has no fork operation; no source word fabricates a TaskError.
    reject(
        &cpu_main(
            "1 task.scope s { 2 channel.new s [i64] channel.receiver.fork [i64] drop drop drop }",
        ),
        "E0100",
        &[],
    );
    reject(
        &cpu_main("TaskError drop"),
        "E0203",
        &["unknown word or binding TaskError"],
    );
    // Controls and TaskError never become record fields or channel messages.
    reject(
        "record Bad {value TaskError}\nfn main() effects [] {}",
        "E0103",
        &[],
    );
    reject(
        &cpu_main("1 task.scope s { 2 channel.new s [TaskError] drop drop }"),
        "E0103",
        &[],
    );
}

#[test]
fn control_and_channel_message_capabilities_follow_the_transfer_closure() {
    // TASKRT-087 / TASKRT-091 / TASKRT-115 (message types) / K004-AC03(i)(ii).
    // Data closure admitted: owned Text/Bytes/Buffer, complete records, atomic families.
    accept(
        "record R { t Text, b Bytes }\nfn main() effects [allocation trap nontermination-possible] { 1 task.scope s { 2 channel.new s [R] drop drop } }",
    );
    // Local families, ThreadAtomic and records/atomic wrappers containing them are not Transfer.
    for (prefix, ty, shown) in [
        ("", "LocalShared[i64]", "LocalShared[i64]"),
        ("", "LocalWeak[i64]", "LocalWeak[i64]"),
        ("", "ThreadAtomic[i64]", "ThreadAtomic[i64]"),
        (
            "",
            "AtomicShared[LocalWeak[i64]]",
            "AtomicShared[LocalWeak[i64]]",
        ),
        (
            "",
            "AtomicWeak[LocalShared[i64]]",
            "AtomicWeak[LocalShared[i64]]",
        ),
        ("record R { t LocalShared[i64] }\n", "R", "type R"),
    ] {
        reject(
            &format!(
                "{prefix}{}",
                cpu_main(&format!(
                    "1 task.scope s {{ 2 channel.new s [{ty}] drop drop }}"
                ))
            ),
            "G002",
            &[shown, "does not prove the required Transfer capability"],
        );
    }
    // Controls never substitute for a data binder, even under a Transfer bound.
    reject(
        &format!(
            "word id generic [T] where [T Transfer] [T -- T] effects [] {{}}\n{}",
            cpu_main(
                "1 task.scope s { 2 channel.new s [i64] generic.call id [Sender[i64]] drop drop }"
            )
        ),
        "E0103",
        &[],
    );
    // An atomic strong/weak never makes a non-shareable payload shareable, in either direction
    // of the ADR fixtures; atomic payloads that are Transfer pass.
    accept(&cpu_main(
        "1 task.scope s { 2 channel.new s [AtomicShared[i64]] drop drop }",
    ));
}

#[test]
fn spawn_of_confined_owners_names_the_type_and_the_missing_capability() {
    // K004-AC03(i) via spawn; TASKRT-091 (local families cannot cross).
    for (decl, param_ty, make, shown) in [
        (
            "fn w(take x LocalShared[i64]) effects [trap nontermination-possible] { x local.shared.drop [i64] }",
            "LocalShared[i64]",
            "5 local.shared.new [i64]",
            "LocalShared[i64]",
        ),
        (
            "fn w(take x LocalWeak[i64]) effects [trap] { x drop }",
            "LocalWeak[i64]",
            "local.weak.empty [i64]",
            "LocalWeak[i64]",
        ),
        (
            "fn w(take x ThreadAtomic[i64]) effects [trap nontermination-possible] { x drop }",
            "ThreadAtomic[i64]",
            "5 atomic.new [i64] scope.thread",
            "ThreadAtomic[i64]",
        ),
        (
            "fn w(take x AtomicShared[LocalShared[i64]]) effects [trap nontermination-possible] { x atomic.shared.drop [LocalShared[i64]] }",
            "AtomicShared[LocalShared[i64]]",
            "5 local.shared.new [i64] atomic.shared.new [LocalShared[i64]]",
            "AtomicShared[LocalShared[i64]]",
        ),
    ] {
        let _ = param_ty;
        let source = format!(
            "{decl}\nfn main() {CPU_HEADER} {{ 1 task.scope s {{ {make} task.spawn s w [] {SPAWN_ARMS} }} }}"
        );
        let error = cpu(&source).expect_err("confined owner cannot be moved to a task");
        assert_eq!(error.code, "G002", "{error}");
        assert!(error.message.contains(shown), "{error}");
        assert!(error.message.contains("Transfer"), "{error}");
    }
}

#[test]
fn control_captures_must_move_borrowing_a_control_across_a_launch_is_excluded() {
    // TASKRT-088.
    reject(
        &format!(
            "fn w(in x Sender[i64]) effects [] {{}}\n{}",
            cpu_main(&format!(
                "1 task.scope s {{ 2 channel.new s [i64] let r let t t task.spawn s w [] {SPAWN_ARMS} r drop t drop }}"
            ))
        ),
        "O107",
        &["CPU control captures must move; borrowed or Copy controls are excluded"],
    );
    // Narrowing an exclusive endpoint loan cannot authorize an operation that needs it.
    reject(
        "fn narrow(inout receiver Receiver[i64]) -> in receiver Receiver[i64] effects [] { receiver }\nfn main() -> i64 effects [allocation trap nontermination-possible] { 1 task.scope jobs { 1 channel.new jobs [i64] let receiver let sender receiver narrow channel.receiver.close [i64] receiver drop sender drop } 0 }",
        "E0300",
        &["exclusive CPU endpoint access exceeds its input permission"],
    );
}

#[test]
fn borrowed_capture_roots_returned_control_loans_and_initialized_inout_are_proved() {
    // TASKRT-095 / TASKRT-096 / TASKRT-097 / TASKRT-101 / TASKRT-102 (rejection halves; the
    // positive OUTER_CAPTURE program is blocked by an O300 budget failure at this commit).
    // 095: joining early does not authorize a body-local capture root.
    reject(
        "fn size(in b Buffer<i64>) -> i64 effects [] { b buffer.len }\nfn main() -> i64 effects [allocation trap nontermination-possible] {\n    1 task.scope jobs {\n        3 buffer.new let b\n        b task.spawn jobs size []\n        task.spawn.match { task.join task.join.match {} { 0 } { drop 0 } } { 0 } { 0 } { 0 } { 0 } { 0 }\n        b buffer.drop\n    }\n}",
        "K006",
        &["CPU capture binding must strictly enclose its target scope"],
    );
    // 096/102: an admitted capture protects its root until the affine join.
    reject(
        "fn touch(inout buffer Buffer<i64>) -> i64 effects [] { 0 }\nfn main() -> i64 effects [allocation trap nontermination-possible] {\n    3 buffer.new let buffer\n    1 task.scope jobs {\n        buffer task.spawn jobs touch [] let launch\n        buffer buffer.len drop\n        launch task.spawn.match { task.join task.join.match {} { 0 } { drop 0 } } { 0 } { 0 } { 0 } { 0 } { 0 }\n    }\n    buffer buffer.drop\n}",
        "E0300",
        &[
            "O101",
            "access conflicts with a live loan or persistent asynchronous lease",
        ],
    );
    // 097: a worker that returns normally must leave every inout input initialized.
    reject(
        "record Slot { data Buffer<i64> }\nfn remove(inout slot Slot) -> i64 effects [] {\n    slot field.take Slot data buffer.drop\n    0\n}\nfn main() -> i64 effects [allocation trap nontermination-possible] {\n    3 buffer.new record.new Slot let slot\n    1 task.scope jobs {\n        slot task.spawn jobs remove []\n        task.spawn.match { task.join task.join.match {} { 0 } { drop 0 } } { 0 } { 0 } { 0 } { 0 } { 0 }\n    }\n    slot drop\n}",
        "E0300",
        &["O104", "failed output requires explicit reinitialization"],
    );
    // 101: a returned control loan keeps its exact input, scope, ancestry and permission.
    reject(
        "fn wrong(in first Sender[i64], in second Sender[i64]) -> in first Sender[i64] effects [] {\n    second\n}\nfn main() effects [] {}",
        "E0300",
        &["CPU returned control loan changes input, scope, ancestry or permission"],
    );
    reject(
        "fn wrong(take sender Sender[i64]) -> in sender Sender[i64] effects [] { sender }\nfn main() effects [] {}",
        "RL004",
        &["returned control loan requires its whole explicit input and exact permission"],
    );
}

// ---------------------------------------------------------------------------
// ADR-K004 / ADR-K005 / ADR-K006 obligations.
// ---------------------------------------------------------------------------

#[test]
fn k004_unsupported_alias_and_ownership_shapes_are_rejected_conservatively() {
    // ADR-K004-011: self-referential owners, escaping inferred loans, inexpressible aliases.
    let compile_profile = |source: &str, profile: LanguageProfile| {
        khan::generics::compile_with_profile(
            source,
            &Limits::default(),
            &Default::default(),
            profile,
        )
        .map(|_| ())
    };
    for (source, profile, code) in [
        (
            "record Node { next Node, v i64 }\nfn main() effects [] { }",
            LanguageProfile::DataTypesExperiment0,
            "DT001",
        ),
        (
            "record A { b B } record B { a A }\nfn main() effects [] { }",
            LanguageProfile::DataTypesExperiment0,
            "DT001",
        ),
        (
            "record Node { next Node, v i64 }\nfn main() effects [allocation trap] { }",
            LanguageProfile::SharedOwnershipExperiment0,
            "ST001",
        ),
    ] {
        let error = compile_profile(source, profile).unwrap_err();
        assert_eq!(error.code, code, "{error}");
    }
    // Returned loans stay disabled without their explicit profile (no inferred escaping loan).
    let error = khan::compile("fn f(in b Buffer<i64>) -> in b Buffer<i64> { b }\nfn main() { }")
        .map(|_| ())
        .unwrap_err();
    assert_eq!(error.code, "RL002", "{error}");
    assert!(
        error.message.contains("returned-loans-experiment-0"),
        "{error}"
    );
    // A borrowed input cannot be returned as an owner.
    let error = khan::compile("fn f(in b Buffer<i64>) -> Buffer<i64> { b }\nfn main() { }")
        .map(|_| ())
        .unwrap_err();
    assert_eq!(error.code, "E0300", "{error}");
    assert!(
        error
            .message
            .contains("borrowed input cannot be moved, dropped or returned as an owner")
    );
    // The same owner passed as both an exclusive and a shared loan is an alias the checker
    // refuses.
    let error = khan::compile(
        "fn two(inout a Buffer<i64>, in b Buffer<i64>) { }\nfn main() { 3 buffer.new let b  b b two b buffer.drop }",
    )
    .map(|_| ())
    .unwrap_err();
    assert_eq!(error.code, "E0300", "{error}");
    assert!(error.message.contains("O101"), "{error}");
}

#[test]
fn forgotten_task_handle_keeps_its_host_borrow_so_host_mutation_is_rejected_until_join() {
    // ADR-K004-002~SharedOwn (host runtime half): a forgotten asynchronous handle followed by a
    // host mutation.
    let scratch = Scratch::new();
    let mutate_while_borrowed = r#"
fn main() {
    let mut value = 0;
    scope(n(), |tasks| {
        let task = tasks.spawn(&mut value, |value, _| { *value = 83; }).ok().unwrap();
        std::mem::forget(task);
        value = 5;
    });
}
"#;
    let result = rustc(
        &scratch.0,
        "mutate_while_borrowed",
        mutate_while_borrowed,
        false,
        &[],
    );
    assert!(
        !result.status.success(),
        "host mutation under a forgotten handle compiled"
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("E0506") || stderr.contains("E0499") || stderr.contains("E0503"),
        "{stderr}"
    );
    // After the scope retired every native job, the host observes the child's write and may
    // mutate again.
    let mut value = 0;
    let started = Barrier::new(2);
    let report = scope(n(1), |tasks| {
        let task = tasks
            .spawn((&mut value, &started), |(value, started), cancellation| {
                started.wait();
                cancellation.wait_cancelled();
                *value = 83;
            })
            .ok()
            .unwrap();
        started.wait();
        std::mem::forget(task);
    });
    assert!(report.body.is_ok());
    assert_eq!(
        value, 83,
        "the scope joined the forgotten child before returning"
    );
    value = 84;
    assert_eq!(value, 84);
}

#[test]
fn k005_shared_families_are_opt_in_distinct_and_never_grant_mutation_or_shareability() {
    // ADR-K005-003 / ADR-K005-005 / ADR-K005-012 / ADR-K005-015.
    use khan::eval::{self, RunLimits};
    let profile = LanguageProfile::SharedOwnershipExperiment0;
    for family in ["local", "atomic"] {
        let source = format!(
            r#"
            record Bundle {{ text Text, marker i64 }}
            fn main() effects [allocation trap nontermination-possible host-io] {{
                "hé" 29 record.new Bundle
                {family}.shared.new[Bundle] let bundle
                bundle {family}.shared.downgrade[Bundle] let weak
                weak {family}.weak.upgrade.match[Bundle]
                    {{ {family}.shared.drop[Bundle] 1 println }}
                    {{ 2 println }}
                bundle {family}.shared.drop[Bundle]
                weak {family}.weak.upgrade.match[Bundle]
                    {{ {family}.shared.drop[Bundle] 3 println }}
                    {{ 4 println }}
                weak {family}.weak.drop[Bundle]
            }}
            "#
        );
        // Opt-in: other profiles do not accept the constructors.
        for other in [
            LanguageProfile::Legacy,
            LanguageProfile::TextBytesExperiment0,
        ] {
            assert!(
                khan::generics::compile_with_profile(
                    &source,
                    &Limits::default(),
                    &Default::default(),
                    other
                )
                .is_err(),
                "{family} shared ownership must be explicit opt-in"
            );
        }
        let program = checked(&source, profile);
        let result = eval::execute(&program, "main", vec![], &RunLimits::default()).unwrap();
        assert_eq!(
            result.output, "1\n4\n",
            "{family}: weak upgrade succeeds while strong lives and fails after the last strong drop"
        );
    }
    // 005: the two representations are distinct nominal types; no implicit conversion.
    for (param, make, drop_) in [
        (
            "AtomicShared[i64]",
            "local.shared.new [i64]",
            "local.shared.drop [i64]",
        ),
        (
            "LocalShared[i64]",
            "atomic.shared.new [i64]",
            "atomic.shared.drop [i64]",
        ),
    ] {
        let source = format!(
            "fn need(in a {param}) effects [] {{}}\nfn main() effects [allocation trap nontermination-possible] {{ 7 {make} let l l need l {drop_} }}"
        );
        let error = khan::generics::compile_with_profile(
            &source,
            &Limits::default(),
            &Default::default(),
            profile,
        )
        .map(|_| ())
        .unwrap_err();
        assert_eq!(error.code, "E0205", "{error}");
        assert!(
            error.message.contains("nominal/ground types differ"),
            "{error}"
        );
    }
    // The host families are distinct types too: only Atomic* crosses threads, and counts never
    // grant mutation or shareability.
    let scratch = Scratch::new();
    for (name, body, code) in [
        (
            "local_cross_thread",
            "fn main() { scope(n(), |s| { let _ = s.spawn(LocalShared::new(1), |input, _| input); }); }",
            "E0277",
        ),
        (
            "local_weak_cross_thread",
            "fn main() { scope(n(), |s| { let _ = s.spawn(LocalWeak::<i32>::empty(), |input, _| input); }); }",
            "E0277",
        ),
        (
            "atomic_of_cell_cross_thread",
            "fn main() { scope(n(), |s| { let _ = s.spawn(AtomicShared::new(std::cell::Cell::new(1)), |input, _| input); }); }",
            "E0277",
        ),
        (
            "atomic_of_local_cross_thread",
            "fn main() { scope(n(), |s| { let _ = s.spawn(AtomicShared::new(LocalShared::new(1)), |input, _| input); }); }",
            "E0277",
        ),
        (
            "atomic_payload_is_immutable",
            "fn main() { let owner = AtomicShared::new(String::new()); owner.payload().push_str(\"x\"); }",
            "E0596",
        ),
        (
            "local_payload_is_immutable",
            "fn main() { let owner = LocalShared::new(String::new()); owner.payload().push_str(\"x\"); }",
            "E0596",
        ),
        (
            "local_to_atomic_is_not_a_conversion",
            "fn need(_: AtomicShared<i32>) {} fn main() { need(LocalShared::new(1)); }",
            "E0308",
        ),
    ] {
        let result = rustc(&scratch.0, name, body, false, &[]);
        assert!(!result.status.success(), "{name} compiled unexpectedly");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(code), "{name}: {stderr}");
    }
}

#[test]
fn shared_cycles_leak_safely_weak_back_edges_free_and_dead_weak_upgrade_is_none() {
    // ADR-K005-015 (documented cycle and Weak behavior), ADR-K005-005 (no tracing collector).
    struct Node {
        drops: Arc<AtomicUsize>,
        strong: Mutex<Option<AtomicShared<Node>>>,
        weak: Mutex<Option<AtomicWeak<Node>>>,
    }
    impl Drop for Node {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }
    let node = |drops: &Arc<AtomicUsize>| {
        AtomicShared::new(Node {
            drops: drops.clone(),
            strong: Mutex::new(None),
            weak: Mutex::new(None),
        })
    };
    // Strong cycle: both owners released, yet nothing is destroyed (no collector).
    let drops = Arc::new(AtomicUsize::new(0));
    let a = node(&drops);
    let b = node(&drops);
    let probe = a.downgrade();
    *a.payload().strong.lock().unwrap() = Some(b.retain());
    *b.payload().strong.lock().unwrap() = Some(a.retain());
    a.release();
    b.release();
    assert_eq!(
        drops.load(Ordering::SeqCst),
        0,
        "a strong cycle leaks safely"
    );
    let survivor = probe
        .upgrade()
        .expect("the leaked cycle is still alive and safe to read");
    // Break the cycle explicitly to leave no leak in the test process.
    let held_b = survivor.payload().strong.lock().unwrap().take().unwrap();
    let held_a = held_b.payload().strong.lock().unwrap().take().unwrap();
    survivor.release();
    held_b.release();
    held_a.release();
    assert_eq!(drops.load(Ordering::SeqCst), 2);
    assert!(
        probe.upgrade().is_none(),
        "a dead weak never resurrects its payload"
    );
    probe.release();
    // Weak back-edge: releasing the owners destroys both nodes.
    let drops = Arc::new(AtomicUsize::new(0));
    let parent = node(&drops);
    let child = node(&drops);
    *child.payload().weak.lock().unwrap() = Some(parent.downgrade());
    *parent.payload().strong.lock().unwrap() = Some(child.retain());
    let watcher = parent.downgrade();
    assert!(
        watcher.upgrade().is_some(),
        "weak upgrade succeeds while a strong owner lives"
    );
    child.release();
    parent.release();
    assert_eq!(
        drops.load(Ordering::SeqCst),
        2,
        "the weak back-edge lets the cycle die"
    );
    assert!(watcher.upgrade().is_none());
    watcher.release();
    let released = AtomicWeak::<Node>::empty();
    assert!(released.upgrade().is_none());
    // The local family has the same ownership state machine but is confined: its weak handle
    // also upgrades to nothing after the last strong owner.
    let local = LocalShared::new(5);
    let weak = local.downgrade();
    assert_eq!(*weak.upgrade().unwrap().payload(), 5);
    assert_eq!(local.try_unwrap().ok(), Some(5));
    assert!(weak.upgrade().is_none());
    weak.release();
}

#[test]
fn reference_count_overflow_is_a_defined_abort_with_diagnostic_never_a_wrap() {
    // ADR-K005-009. The production ceiling cannot be reached by retaining 2^63 handles, so the
    // repository's standalone corpus (test-private per-allocation ceiling) is compiled with
    // `rustc --test` and its terminal-case scenario is executed: every overflow site aborts
    // with SIGABRT and the `reference-count-overflow` diagnostic.
    assert_eq!(khan::shared_runtime::COUNT_LIMIT, usize::MAX >> 1);
    assert_eq!(khan::shared_runtime::COUNT_BITS, usize::BITS);
    let scratch = Scratch::new();
    let runtime = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime/shared_ownership.rs");
    let binary = scratch.0.join("shared_ownership_corpus");
    let compiled = Command::new("rustc")
        .arg("--edition=2024")
        .arg("--test")
        .arg(&runtime)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let run = Command::new(&binary)
        .args(["--exact", "tests::terminal_cases"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        run.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        stdout.contains("test tests::terminal_cases ... ok"),
        "{stdout}"
    );
    assert!(stdout.contains("1 passed"), "{stdout}");
}

#[test]
fn cpu_only_executable_needs_only_libc_runtime_no_gpu_driver_and_no_collector() {
    // ADR-K005-007 (K005-AC04).
    let scratch = Scratch::new();
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/buffers.kh");
    let khan_bin = env!("CARGO_BIN_EXE_khan");
    for (label, flags) in [("default", &[][..]), ("llvm", &["--experimental-llvm"][..])] {
        let executable = scratch.0.join(format!("buffers-{label}"));
        let build = Command::new(khan_bin)
            .arg("build")
            .arg(&source)
            .args(flags)
            .arg("-o")
            .arg(&executable)
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{label}: {}",
            String::from_utf8_lossy(&build.stderr)
        );
        let readelf = Command::new("readelf")
            .arg("-d")
            .arg(&executable)
            .output()
            .unwrap();
        assert!(
            readelf.status.success(),
            "readelf is required: {:?}",
            readelf.status
        );
        let dynamic = String::from_utf8_lossy(&readelf.stdout);
        let needed: Vec<&str> = dynamic
            .lines()
            .filter(|line| line.contains("(NEEDED)"))
            .filter_map(|line| line.split('[').nth(1)?.strip_suffix(']'))
            .collect();
        assert!(!needed.is_empty(), "{label}: {dynamic}");
        for library in &needed {
            assert!(
                [
                    "libc.so.6",
                    "libm.so.6",
                    "libgcc_s.so.1",
                    "ld-linux-x86-64.so.2"
                ]
                .contains(library),
                "{label}: unexpected runtime dependency {library} in {needed:?}"
            );
        }
        for library in &needed {
            let stem = library
                .trim_start_matches("lib")
                .split('.')
                .next()
                .unwrap()
                .to_lowercase();
            let driver = ["cuda", "nvidia", "hip", "amdgpu", "vulkan", "opencl"]
                .iter()
                .any(|name| stem.contains(name));
            let collector = stem == "gc" || stem.starts_with("gc-") || stem.contains("boehm");
            assert!(!driver && !collector, "{label}: {library} in {needed:?}");
        }
        // The executable runs with no driver or collector search path available.
        let run = Command::new(&executable).env_clear().output().unwrap();
        assert!(run.status.success(), "{label}: {:?}", run.status);
        assert_eq!(
            String::from_utf8_lossy(&run.stdout),
            "10\n4\n4\n",
            "{label}"
        );
    }
}

#[test]
fn exported_generic_transfer_bounds_are_stated_in_signatures_and_checked_across_packages() {
    // ADR-K004-003~TaskMem (K004-AC03(iii)) / TASKRT-094 (conjunctive exported where-bounds).
    use khan::modules::{self, ModuleLimits, ModuleSource};
    use std::collections::BTreeMap;
    let unit = |id: &str, name: &str, text: &str, routes: &[(&str, &str)]| ModuleSource {
        id: id.into(),
        name: name.into(),
        text: text.into(),
        imports: routes
            .iter()
            .map(|(p, id)| ((*p).into(), (*id).into()))
            .collect::<BTreeMap<_, _>>(),
    };
    let limits = ModuleLimits {
        language_profile: LanguageProfile::CpuConcurrencyExperiment0,
        ..ModuleLimits::default()
    };
    let dependency = unit(
        "dependency",
        "dep",
        "module dep; pub word relay generic [T] where [T Transfer] [T -- T] effects [] {}",
        &[],
    );
    for (argument, setup, expected) in [
        (
            "LocalShared[i64]",
            "5 local.shared.new [i64]",
            Some("LocalShared[i64]"),
        ),
        (
            "AtomicShared[LocalShared[i64]]",
            "5 local.shared.new [i64] atomic.shared.new [LocalShared[i64]]",
            Some("AtomicShared[LocalShared[i64]]"),
        ),
        (
            "ThreadAtomic[i64]",
            "5 atomic.new [i64] scope.thread",
            Some("ThreadAtomic[i64]"),
        ),
    ] {
        let root = unit(
            "root",
            "main",
            &format!(
                "module main; use dep as d; fn main() effects [allocation trap nontermination-possible] {{ {setup} generic.call d.relay [{argument}] drop }}"
            ),
            &[("dep", "dependency")],
        );
        let error = modules::compile_package("root", &[root, dependency.clone()], &limits)
            .map(|_| ())
            .expect_err("a non-Transfer instantiation of an exported Transfer-bounded word");
        assert_eq!(error.diagnostic.code, "G002", "{error}");
        let shown = expected.unwrap();
        assert!(error.diagnostic.message.contains(shown), "{error}");
        assert!(error.diagnostic.message.contains("Transfer"), "{error}");
    }
}

#[test]
fn raw_ast_and_raw_kir_cannot_mint_cpu_executable_authority() {
    // TASKRT-141 / TASKRT-139 (independent verification refuses raw typed graphs).
    let source = cpu_main("1 task.scope s { 2 channel.new s [i64] drop drop }");
    let limits = Limits::default();
    let tokens = khan::lexer::lex(&source, &limits).unwrap();
    // Syntax alone is not a checking certificate: a raw parsed program is refused by the
    // checker's source-authority gate when it did not come from the identity-bearing route.
    let parsed = khan::parser::parse_with_profile(
        &tokens,
        &limits,
        LanguageProfile::CpuConcurrencyExperiment0,
    )
    .expect("valid CPU syntax");
    let raw = khan::check::check_with_profile(
        parsed,
        &limits,
        LanguageProfile::CpuConcurrencyExperiment0,
    );
    let raw = raw.expect_err("a raw AST cannot mint CPU source authority");
    assert_eq!(raw.code, "CPU001");
    assert_eq!(
        raw.message,
        "CPU profile requires original-source checking authority"
    );
    // The original source route is accepted and lowers to verified KIR, but a raw program graph
    // extracted from that IR is refused by the public verifier.
    let checked = cpu(&source).expect("original source has the private front-end route");
    assert_eq!(
        checked.profile(),
        LanguageProfile::CpuConcurrencyExperiment0
    );
    let ir = khan::kir::lower(&checked).expect("verified CPU front-end IR");
    assert!(ir.resource_ir().functions().contains_key("main"));
    let refused = khan::kir::verify(ir.into_program(), &Default::default());
    let refused = refused
        .map(|_| ())
        .expect_err("raw typed graphs are not executable CPU authority");
    assert_eq!(refused.code, "K006");
    assert_eq!(
        refused.message,
        "shared source profile requires original-source executable authority"
    );
}
