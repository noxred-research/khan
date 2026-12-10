use super::*;
use crate::Span;
use crate::cpu_domain::CpuLimits;
use crate::task_runtime::{self, Cancellation, TaskOutcome};
use std::cell::RefCell;
use std::io;
use std::num::NonZeroUsize;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

fn site(start: usize) -> SourceSite {
    SourceSite {
        unit: Arc::from("captured/worker.kh"),
        digest: [73; 32],
        span: Span::new(start, start + 3),
    }
}

fn limits() -> CpuLimits {
    CpuLimits {
        output_bytes: 4096,
        output_chunks: 2,
        pending_output_bytes: 1024,
        ..CpuLimits::default()
    }
}

fn output(
    limits: CpuLimits,
) -> (
    Arc<CpuDomain>,
    CpuContext,
    CpuOutputProducer,
    CpuOutputDispatcher,
) {
    let domain = CpuDomain::new(limits).unwrap();
    let root = domain.new_context(None).unwrap();
    let (producer, dispatcher) = CpuOutputProducer::new(domain.clone(), root.clone()).unwrap();
    (domain, root, producer, dispatcher)
}

fn wait_queued(shared: &Shared, count: usize) {
    loop {
        let epoch = shared.domain.wake().epoch();
        if lock(&shared.queue).len == count {
            return;
        }
        shared.domain.wake().wait_after(epoch);
    }
}

struct LocalWriter {
    bytes: Rc<RefCell<Vec<u8>>>,
    chunks: Rc<RefCell<Vec<Vec<u8>>>>,
    caller: thread::ThreadId,
}

impl Write for LocalWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert_eq!(thread::current().id(), self.caller);
        assert!(bytes.len() <= CHUNK_BYTES);
        assert!(std::str::from_utf8(bytes).is_ok());
        self.chunks.borrow_mut().push(bytes.to_vec());
        self.bytes.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn caller_dispatches_non_send_writer_while_root_and_children_join_and_wait_on_channels() {
    let (domain, _, mut root, mut dispatcher) = output(limits());
    let mut child = root.fork(domain.new_context(None).unwrap()).unwrap();
    let child_text = format!("{}\0{}", "é".repeat(255), "🦀".repeat(130));
    let expected_child = child_text.clone();
    let execution = thread::spawn(move || {
        root.print("root:start|", site(1)).unwrap();
        let report = task_runtime::scope(NonZeroUsize::new(1).unwrap(), |scope| {
            let cancellation = Cancellation::new();
            let (ready, mut ready_rx) =
                task_runtime::bounded_channel(NonZeroUsize::new(1).unwrap(), &cancellation);
            let (resume, mut resume_rx) =
                task_runtime::bounded_channel(NonZeroUsize::new(1).unwrap(), &cancellation);
            let task = scope
                .spawn((), move |(), _| {
                    child.print(&child_text, site(10)).unwrap();
                    ready.send(()).unwrap();
                    resume_rx.receive().unwrap();
                    child.print("|child:end|", site(20)).unwrap();
                })
                .unwrap_or_else(|_| panic!("child admission failed"));
            ready_rx.receive().unwrap();
            root.print("|root:middle|", site(30)).unwrap();
            resume.send(()).unwrap();
            assert!(matches!(task.join(), TaskOutcome::Completed(())));
        });
        assert!(report.body.is_ok());
        assert_eq!(report.unjoined_panics, 0);
        assert_eq!(report.cleanup_panics, 0);
        root.print("root:end", site(40)).unwrap();
    });
    let bytes = Rc::new(RefCell::new(Vec::new()));
    let chunks = Rc::new(RefCell::new(Vec::new()));
    let mut writer = LocalWriter {
        bytes: bytes.clone(),
        chunks: chunks.clone(),
        caller: thread::current().id(),
    };
    let report = dispatcher.run(&mut writer);
    execution.join().unwrap();
    let expected = format!("root:start|{expected_child}|root:middle||child:end|root:end");
    assert_eq!(report.acknowledged.as_slice(), expected.as_bytes());
    assert_eq!(bytes.borrow().as_slice(), report.acknowledged.as_slice());
    assert!(report.failure.is_none());
    assert!(chunks.borrow().iter().any(|chunk| chunk.contains(&0)));
    assert!(chunks.borrow().iter().any(|chunk| chunk.len() > 500));
}

#[test]
fn pending_capacity_includes_executing_write_and_pressure_waits_without_losing_chunks() {
    let mut configured = limits();
    configured.output_chunks = 1;
    configured.pending_output_bytes = 4;
    let (domain, _, mut first, mut dispatcher) = output(configured);
    let mut second = first.fork(domain.new_context(None).unwrap()).unwrap();
    let shared = first.shared.clone();
    let first_thread = thread::spawn(move || first.print("abcdEFGH", site(1)));
    wait_queued(&shared, 1);
    let (started, started_rx) = mpsc::channel();
    let second_thread = thread::spawn(move || {
        started.send(()).unwrap();
        second.print("12345678", site(10))
    });
    started_rx.recv().unwrap();
    struct InspectWriter {
        domain: Arc<CpuDomain>,
        bytes: Vec<u8>,
    }
    impl Write for InspectWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let live = self.domain.snapshot().resources;
            assert_eq!(live.output_chunks, 1);
            assert_eq!(live.pending_output_bytes, bytes.len());
            assert!(bytes.len() <= 4);
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = InspectWriter {
        domain: domain.clone(),
        bytes: Vec::new(),
    };
    let report = dispatcher.run(&mut writer);
    first_thread.join().unwrap().unwrap();
    second_thread.join().unwrap().unwrap();
    assert_eq!(report.acknowledged.as_slice(), writer.bytes.as_slice());
    let chunks: Vec<_> = writer.bytes.as_chunks::<4>().0.iter().collect();
    let first_a = chunks.iter().position(|chunk| *chunk == b"abcd").unwrap();
    let first_b = chunks.iter().position(|chunk| *chunk == b"EFGH").unwrap();
    let second_a = chunks.iter().position(|chunk| *chunk == b"1234").unwrap();
    let second_b = chunks.iter().position(|chunk| *chunk == b"5678").unwrap();
    assert!(first_a < first_b);
    assert!(second_a < second_b);
    assert_eq!(domain.snapshot().resources.pending_output_bytes, 0);
    assert_eq!(domain.snapshot().resources.output_chunks, 0);
    assert_eq!(domain.snapshot().output_bytes, 16);
}

#[test]
fn full_print_quota_rejects_before_first_output_and_never_refunds_completed_prints() {
    let mut configured = limits();
    configured.output_bytes = 3;
    let (domain, _, mut producer, mut dispatcher) = output(configured);
    assert!(matches!(
        producer.print("four", site(1)),
        Err(CpuError::Quota(_))
    ));
    assert_eq!(lock(&producer.shared.queue).len, 0);
    assert_eq!(domain.snapshot().output_bytes, 0);
    let execution = thread::spawn(move || {
        producer.print("a\0b", site(10)).unwrap();
        assert!(matches!(
            producer.print("x", site(20)),
            Err(CpuError::Quota(_))
        ));
    });
    let mut sink = Vec::new();
    let report = dispatcher.run(&mut sink);
    execution.join().unwrap();
    assert_eq!(report.acknowledged.as_slice(), b"a\0b");
    assert_eq!(sink, b"a\0b");
    assert_eq!(domain.snapshot().output_bytes, 3);
}

#[test]
fn scalar_that_cannot_fit_pending_limit_rejects_without_publishing_a_prefix() {
    let mut configured = limits();
    configured.pending_output_bytes = 3;
    let (_, _, mut producer, mut dispatcher) = output(configured);
    assert!(matches!(
        producer.print("prefix🦀", site(1)),
        Err(CpuError::Quota(_))
    ));
    drop(producer);
    let mut sink = Vec::new();
    assert!(dispatcher.run(&mut sink).acknowledged.as_slice().is_empty());
    assert!(sink.is_empty());
}

#[test]
fn scope_cancellation_rejects_queued_output_and_wakes_capacity_waiter_without_io_error() {
    let mut configured = limits();
    configured.output_chunks = 1;
    configured.pending_output_bytes = 4;
    let domain = CpuDomain::new(configured).unwrap();
    let scope = domain.open_scope(None).unwrap();
    let context = domain.new_context(Some(scope.id())).unwrap();
    let (mut first, mut dispatcher) =
        CpuOutputProducer::new(domain.clone(), context.clone()).unwrap();
    let mut second = first
        .fork(domain.new_context(Some(scope.id())).unwrap())
        .unwrap();
    let shared = first.shared.clone();
    let a = thread::spawn(move || first.print("abcd", site(1)));
    wait_queued(&shared, 1);
    let b = thread::spawn(move || second.print("efgh", site(10)));
    scope.cancel();
    let mut sink = Vec::new();
    let report = dispatcher.run(&mut sink);
    assert!(matches!(a.join().unwrap(), Err(CpuError::Cancelled)));
    assert!(matches!(b.join().unwrap(), Err(CpuError::Cancelled)));
    assert!(sink.is_empty());
    assert!(report.acknowledged.as_slice().is_empty());
    assert!(report.failure.is_none());
    assert!(context.failure().is_none());
    assert!(domain.primary_failure().is_none());
}

#[test]
fn cancellation_during_successful_writer_callback_still_acknowledges_committed_chunk() {
    let domain = CpuDomain::new(limits()).unwrap();
    let scope = domain.open_scope(None).unwrap();
    let context = domain.new_context(Some(scope.id())).unwrap();
    let (mut producer, mut dispatcher) = CpuOutputProducer::new(domain, context).unwrap();
    let execution = thread::spawn(move || producer.print("committed", site(1)));
    struct CancelWriter<'a> {
        scope: &'a crate::cpu_domain::CpuScope,
        bytes: Vec<u8>,
    }
    impl Write for CancelWriter<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.bytes.extend_from_slice(bytes);
            self.scope.cancel();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = CancelWriter {
        scope: &scope,
        bytes: Vec::new(),
    };
    let report = dispatcher.run(&mut writer);
    execution.join().unwrap().unwrap();
    assert_eq!(report.acknowledged.as_slice(), b"committed");
    assert_eq!(writer.bytes, b"committed");
    assert!(report.failure.is_none());
}

#[test]
fn partial_writer_failure_preserves_acknowledged_prefix_and_exact_emitting_provenance() {
    let (domain, context, mut producer, mut dispatcher) = output(limits());
    let execution = thread::spawn(move || {
        producer.print("good", site(1)).unwrap();
        let error = producer.print("broken", site(100)).unwrap_err();
        assert!(matches!(
            producer.print("unreachable", site(200)),
            Err(CpuError::Failed(_))
        ));
        error
    });
    struct PartialWriter {
        bytes: Vec<u8>,
        failed: bool,
    }
    impl Write for PartialWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.failed {
                return Err(io::Error::other("sink failed"));
            }
            if self.bytes.len() == 4 {
                self.bytes.extend_from_slice(&bytes[..2]);
                self.failed = true;
                return Ok(2);
            }
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = PartialWriter {
        bytes: Vec::new(),
        failed: false,
    };
    let report = dispatcher.run(&mut writer);
    let CpuError::Failed(worker_failure) = execution.join().unwrap() else {
        panic!("missing original writer failure")
    };
    let failure = report.failure.unwrap();
    assert_eq!(report.acknowledged.as_slice(), b"good");
    assert_eq!(writer.bytes, b"goodbr");
    assert_eq!(failure.ticket(), worker_failure.ticket());
    assert_eq!(failure.diagnostic().code, "R104");
    assert_eq!(failure.site().unit.as_ref(), "captured/worker.kh");
    assert_eq!(failure.site().digest, [73; 32]);
    assert_eq!(failure.site().span, Span::new(100, 103));
    assert_eq!(failure.diagnostic().span, Span::new(100, 103));
    assert!(matches!(failure.kind(), FailureKind::Writer));
    assert_eq!(context.failure().unwrap().ticket(), failure.ticket());
    assert!(domain.observe(&failure).is_err());
    assert!(matches!(domain.check(), Err(CpuError::Failed(_))));
}

#[test]
fn failed_writer_rejects_queued_unwritten_chunks_and_waits_for_producer_cleanup() {
    let (domain, _, mut first, mut dispatcher) = output(limits());
    let mut second = first.fork(domain.new_context(None).unwrap()).unwrap();
    let shared = first.shared.clone();
    let cleanups = Arc::new(AtomicUsize::new(0));
    struct Cleanup(Arc<AtomicUsize>);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let clean_a = cleanups.clone();
    let a = thread::spawn(move || {
        let _cleanup = Cleanup(clean_a);
        first.print("first", site(1))
    });
    wait_queued(&shared, 1);
    let clean_b = cleanups.clone();
    let b = thread::spawn(move || {
        let _cleanup = Cleanup(clean_b);
        second.print("second", site(10))
    });
    wait_queued(&shared, 2);
    struct FailingWriter(usize);
    impl Write for FailingWriter {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            self.0 += 1;
            Err(io::Error::other("failed"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = FailingWriter(0);
    let report = dispatcher.run(&mut writer);
    let CpuError::Failed(first_failure) = a.join().unwrap().unwrap_err() else {
        panic!("missing failure")
    };
    let CpuError::Failed(second_failure) = b.join().unwrap().unwrap_err() else {
        panic!("missing failure")
    };
    assert_eq!(writer.0, 1);
    assert_eq!(first_failure.ticket(), second_failure.ticket());
    assert_eq!(report.failure.unwrap().ticket(), first_failure.ticket());
    assert!(report.acknowledged.as_slice().is_empty());
    assert_eq!(cleanups.load(Ordering::SeqCst), 2);
    assert_eq!(domain.snapshot().resources.pending_output_bytes, 0);
}

#[test]
fn writer_panic_and_hostile_payload_destructor_do_not_escape_or_skip_cleanup() {
    let (_, _, mut producer, mut dispatcher) = output(limits());
    let retired = Arc::new(AtomicUsize::new(0));
    let cleaned = retired.clone();
    let execution = thread::spawn(move || {
        let result = producer.print("panic", site(70));
        cleaned.fetch_add(1, Ordering::SeqCst);
        result
    });
    struct HostilePayload(Arc<AtomicUsize>);
    impl Drop for HostilePayload {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
            panic!("panic payload destructor");
        }
    }
    struct PanicWriter(Arc<AtomicUsize>);
    impl Write for PanicWriter {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            std::panic::panic_any(HostilePayload(self.0.clone()));
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let destroyed = Arc::new(AtomicUsize::new(0));
    let report = dispatcher.run(&mut PanicWriter(destroyed.clone()));
    assert!(matches!(
        execution.join().unwrap(),
        Err(CpuError::Failed(_))
    ));
    assert_eq!(destroyed.load(Ordering::SeqCst), 1);
    assert_eq!(retired.load(Ordering::SeqCst), 1);
    assert!(report.acknowledged.as_slice().is_empty());
    let failure = report.failure.unwrap();
    assert_eq!(failure.diagnostic().code, "R104");
    assert_eq!(failure.site().span, Span::new(70, 73));
}

fn writer_failure_is_latched_before_payload_drop(panic_payload: bool) {
    let (domain, context, mut producer, mut dispatcher) = output(limits());
    let execution = thread::spawn(move || producer.print("failed", site(70)));
    let observed = Arc::new(Mutex::new(None));
    struct DropObservation {
        cancelled: bool,
        primary: Option<Failure>,
        competing: Failure,
    }
    struct CompetingFailure {
        context: CpuContext,
        observed: Arc<Mutex<Option<DropObservation>>>,
    }
    impl std::fmt::Debug for CompetingFailure {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("hostile writer payload")
        }
    }
    impl std::fmt::Display for CompetingFailure {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("hostile writer payload")
        }
    }
    impl std::error::Error for CompetingFailure {}
    impl Drop for CompetingFailure {
        fn drop(&mut self) {
            let cancelled = self.context.is_cancelled();
            let original = self.context.domain().primary_failure();
            let competing = self.context.fail(
                Diagnostic::new("R104", "competing writer failure", site(900).span),
                site(900),
                FailureKind::Writer,
            );
            *lock(&self.observed) = Some(DropObservation {
                cancelled,
                primary: original,
                competing,
            });
        }
    }
    struct HostileWriter {
        payload: Option<CompetingFailure>,
        panic_payload: bool,
    }
    impl Write for HostileWriter {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            let payload = self.payload.take().unwrap();
            if self.panic_payload {
                std::panic::panic_any(payload);
            }
            Err(io::Error::other(payload))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let report = dispatcher.run(&mut HostileWriter {
        payload: Some(CompetingFailure {
            context: context.clone(),
            observed: observed.clone(),
        }),
        panic_payload,
    });
    let CpuError::Failed(worker_failure) = execution.join().unwrap().unwrap_err() else {
        panic!("missing writer failure");
    };
    let failure = report.failure.unwrap();
    assert_eq!(failure.site().span, site(70).span);
    assert_eq!(failure.ticket(), worker_failure.ticket());
    assert_eq!(failure.ticket(), domain.primary_failure().unwrap().ticket());
    let DropObservation {
        cancelled,
        primary: original,
        competing,
    } = lock(&observed).take().unwrap();
    assert!(cancelled, "payload drop ran before domain cancellation");
    let original = original.expect("payload drop ran before failure publication");
    assert_eq!(original.site().span, site(70).span);
    assert_eq!(original.ticket(), failure.ticket());
    assert_eq!(competing.ticket(), failure.ticket());
}

#[test]
fn writer_error_publishes_original_failure_before_hostile_payload_drop() {
    writer_failure_is_latched_before_payload_drop(false);
}

#[test]
fn writer_panic_publishes_original_failure_before_hostile_payload_drop() {
    writer_failure_is_latched_before_payload_drop(true);
}

#[test]
fn dropping_dispatcher_settles_pending_ack_and_wakes_capacity_waiter() {
    let mut configured = limits();
    configured.output_chunks = 1;
    let (domain, _, mut first, dispatcher) = output(configured);
    let mut second = first.fork(domain.new_context(None).unwrap()).unwrap();
    let shared = first.shared.clone();
    let a = thread::spawn(move || first.print("a", site(1)));
    wait_queued(&shared, 1);
    let b = thread::spawn(move || second.print("b", site(10)));
    drop(dispatcher);
    assert!(matches!(a.join().unwrap(), Err(CpuError::Closed)));
    assert!(matches!(b.join().unwrap(), Err(CpuError::Closed)));
    assert_eq!(domain.snapshot().resources.pending_output_bytes, 0);
    assert_eq!(domain.snapshot().resources.output_chunks, 0);
}

#[test]
fn foreign_context_rejects_without_charging_output_endpoint_metadata() {
    let (domain, _, producer, _) = output(limits());
    let foreign = CpuDomain::new(limits()).unwrap().new_context(None).unwrap();
    let before = domain.snapshot().resources.metadata_bytes;
    assert!(matches!(producer.fork(foreign), Err(CpuError::Foreign)));
    assert_eq!(domain.snapshot().resources.metadata_bytes, before);
}

#[test]
fn history_capacity_stays_charged_until_extracted_owner_retirement() {
    let (domain, _, mut producer, mut dispatcher) = output(limits());
    let execution = thread::spawn(move || producer.print("stored", site(1)));
    let mut report = dispatcher.run(&mut Vec::new());
    execution.join().unwrap().unwrap();
    drop(dispatcher);
    let retained = domain.snapshot().resources.metadata_bytes;
    assert_eq!(report.acknowledged.as_slice(), b"stored");
    let capacity = report.acknowledged.capacity();
    assert!(capacity >= 6 && capacity < limits().output_bytes);
    let acknowledged = std::mem::take(&mut report.acknowledged);
    drop(report);
    assert_eq!(
        domain.snapshot().resources.metadata_bytes,
        retained,
        "moving output out must retain its capacity charge"
    );
    assert_eq!(acknowledged.as_ref(), b"stored");
    drop(acknowledged);
    assert_eq!(
        retained - domain.snapshot().resources.metadata_bytes,
        capacity
    );
    assert_eq!(domain.snapshot().output_bytes, 6);
}

#[test]
fn observed_context_failure_still_blocks_resumption_after_committed_ack() {
    for _ in 0..256 {
        let domain = CpuDomain::new(limits()).unwrap();
        let scope = domain.open_scope(None).unwrap();
        let context = domain.new_context(Some(scope.id())).unwrap();
        let (mut producer, mut dispatcher) =
            CpuOutputProducer::new(domain.clone(), context.clone()).unwrap();
        let resumed = Arc::new(AtomicUsize::new(0));
        let effects = resumed.clone();
        let execution = thread::spawn(move || {
            let result = producer.print("committed", site(1));
            if result.is_ok() {
                effects.fetch_add(1, Ordering::SeqCst);
            }
            result
        });
        struct FailContextWriter {
            context: CpuContext,
            bytes: Vec<u8>,
        }
        impl Write for FailContextWriter {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.bytes.extend_from_slice(bytes);
                let failure = self.context.fail(
                    Diagnostic::new("R001", "division by zero", site(90).span),
                    site(90),
                    FailureKind::Source,
                );
                self.context.domain().observe(&failure).unwrap();
                thread::yield_now();
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut writer = FailContextWriter {
            context: context.clone(),
            bytes: Vec::new(),
        };
        let report = dispatcher.run(&mut writer);
        let CpuError::Failed(failure) = execution.join().unwrap().unwrap_err() else {
            panic!("failed context resumed after ACK");
        };
        assert_eq!(failure.diagnostic().code, "R001");
        assert_eq!(failure.ticket(), context.failure().unwrap().ticket());
        assert_eq!(resumed.load(Ordering::SeqCst), 0);
        assert_eq!(report.acknowledged.as_slice(), b"committed");
        assert_eq!(writer.bytes, b"committed");
        assert!(report.failure.is_none());
    }
}

#[test]
fn zero_pending_allowances_allow_empty_print_but_reject_nonempty_print() {
    let mut configured = limits();
    configured.output_chunks = 0;
    configured.pending_output_bytes = 0;
    let (_, _, mut producer, mut dispatcher) = output(configured);
    producer.print("", site(1)).unwrap();
    assert!(matches!(
        producer.print("x", site(10)),
        Err(CpuError::Quota(_))
    ));
    drop(producer);
    let mut sink = Vec::new();
    let report = dispatcher.run(&mut sink);
    assert!(report.acknowledged.as_slice().is_empty());
    assert!(sink.is_empty());
}

#[test]
fn writer_failure_keeps_original_source_when_callback_exhausts_remaining_metadata() {
    let (domain, _, mut producer, mut dispatcher) = output(limits());
    let execution = thread::spawn(move || producer.print(&"x".repeat(513), site(102)));
    struct ExhaustingWriter {
        domain: Arc<CpuDomain>,
        held: Option<Reservation>,
        held_extra: Option<Reservation>,
        bytes: Vec<u8>,
    }
    impl Write for ExhaustingWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.held.is_none() {
                let available = self.domain.limits().metadata_bytes
                    - self.domain.snapshot().resources.metadata_bytes;
                // Leave exactly the next geometric growth reservation. Any
                // repeated per-chunk preparation would consume this allowance.
                self.held = Some(self.domain.reserve(metadata(available - 1024)).unwrap());
                self.bytes.extend_from_slice(bytes);
                return Ok(bytes.len());
            }
            let available = self.domain.limits().metadata_bytes
                - self.domain.snapshot().resources.metadata_bytes;
            self.held_extra = Some(self.domain.reserve(metadata(available)).unwrap());
            self.bytes.push(bytes[0]);
            Err(io::Error::other("sink failed after committing one byte"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = ExhaustingWriter {
        domain: domain.clone(),
        held: None,
        held_extra: None,
        bytes: Vec::new(),
    };
    let report = dispatcher.run(&mut writer);
    let CpuError::Failed(worker_failure) = execution.join().unwrap().unwrap_err() else {
        panic!("missing original writer failure");
    };
    let failure = report.failure.unwrap();
    assert_eq!(failure.ticket(), worker_failure.ticket());
    assert_eq!(failure.diagnostic().code, "R104");
    assert_eq!(failure.site().span, Span::new(102, 105));
    assert_eq!(failure.site().digest, [73; 32]);
    assert_eq!(writer.bytes, vec![b'x'; 513]);
    assert_eq!(report.acknowledged.as_slice(), &[b'x'; 512]);
    assert_eq!(domain.snapshot().resources.output_chunks, 0);
}

#[test]
fn tiny_output_grows_only_actual_history_under_tight_metadata_budget() {
    let (domain, _, mut producer, mut dispatcher) = output(limits());
    let shared = producer.shared.clone();
    let execution = thread::spawn(move || producer.print("abc", site(1)));
    wait_queued(&shared, 1);
    let spare = domain.limits().metadata_bytes - domain.snapshot().resources.metadata_bytes;
    let _held = domain.reserve(metadata(spare - 4)).unwrap();
    let mut sink = Vec::new();
    let report = dispatcher.run(&mut sink);
    execution.join().unwrap().unwrap();
    assert_eq!(sink, b"abc");
    assert_eq!(report.acknowledged.as_slice(), b"abc");
    assert_eq!(report.acknowledged.capacity(), 4);
    assert!(report.failure.is_none());
}

#[test]
fn history_growth_quota_preserves_ack_prefix_and_reports_original_non_io_source_error() {
    let (domain, _, mut producer, mut dispatcher) = output(limits());
    let execution = thread::spawn(move || producer.print(&"q".repeat(513), site(211)));
    struct TightWriter {
        domain: Arc<CpuDomain>,
        held: Option<Reservation>,
        bytes: Vec<u8>,
        calls: usize,
    }
    impl Write for TightWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.calls += 1;
            self.bytes.extend_from_slice(bytes);
            let spare = self.domain.limits().metadata_bytes
                - self.domain.snapshot().resources.metadata_bytes;
            self.held = Some(self.domain.reserve(metadata(spare)).unwrap());
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = TightWriter {
        domain: domain.clone(),
        held: None,
        bytes: Vec::new(),
        calls: 0,
    };
    let report = dispatcher.run(&mut writer);
    let CpuError::Failed(failure) = execution.join().unwrap().unwrap_err() else {
        panic!("history quota lost original source failure");
    };
    assert_eq!(failure.diagnostic().code, "R105");
    assert_eq!(failure.site().span, Span::new(211, 214));
    assert_eq!(failure.site().digest, [73; 32]);
    assert_eq!(domain.primary_failure().unwrap().ticket(), failure.ticket());
    assert_eq!(writer.calls, 1);
    assert_eq!(writer.bytes, vec![b'q'; 512]);
    assert_eq!(report.acknowledged.as_slice(), &[b'q'; 512]);
    assert_eq!(domain.snapshot().resources.output_chunks, 0);
    assert_eq!(domain.snapshot().resources.pending_output_bytes, 0);
}

#[test]
fn producer_has_send_but_not_sync_boundary() {
    fn send<T: Send>() {}
    send::<CpuOutputProducer>();
    trait AmbiguousIfSync<A> {
        fn marker() {}
    }
    impl<T: ?Sized> AmbiguousIfSync<()> for T {}
    impl<T: ?Sized + Sync> AmbiguousIfSync<u8> for T {}
    let _ = <CpuOutputProducer as AmbiguousIfSync<_>>::marker;
}
