//! Caller-thread output dispatch for native CPU components, not source admission.
//!
//! Move the root producer to its execution thread. Keep the dispatcher and its
//! possibly non-Send writer on the caller, and dispatch before joining producers.

use crate::Diagnostic;
use crate::cpu_domain::{
    CpuContext, CpuDomain, CpuError, Failure, FailureKind, PreparedFailure, Reservation, Resources,
    SourceSite,
};
use std::cell::Cell;
use std::io::Write;
use std::marker::PhantomData;
use std::mem::size_of;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard};

const CHUNK_BYTES: usize = 512;
const QUEUE_SLOTS: usize = 64;
const WRITER_MESSAGE: &str = "output I/O failed";
const HISTORY_MESSAGE: &str = "output history allocation or metadata budget exhausted";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

#[derive(Default)]
struct Completion {
    result: Option<Result<(), CpuError>>,
    failure: Option<PreparedFailure>,
    history_failure: Option<PreparedFailure>,
}

type Acknowledgement = Mutex<Completion>;

struct Request {
    bytes: [u8; CHUNK_BYTES],
    len: usize,
    context: CpuContext,
    acknowledgement: Arc<Acknowledgement>,
    reservation: Reservation,
}

struct Queue {
    slots: [Option<Request>; QUEUE_SLOTS],
    head: usize,
    len: usize,
    producers: usize,
    closed: bool,
}

impl Queue {
    fn push(&mut self, request: Request) {
        assert!(self.len < QUEUE_SLOTS, "reserved output queue slot");
        self.slots[(self.head + self.len) % QUEUE_SLOTS] = Some(request);
        self.len += 1;
    }

    fn pop(&mut self) -> Option<Request> {
        if self.len == 0 {
            return None;
        }
        let request = self.slots[self.head].take();
        self.head = (self.head + 1) % QUEUE_SLOTS;
        self.len -= 1;
        request
    }
}

struct Shared {
    domain: Arc<CpuDomain>,
    queue: Mutex<Queue>,
    _reservation: Reservation,
}

/// One affine execution-thread output endpoint. Only one chunk can await ACK.
///
/// The endpoint is Send, but deliberately not Sync or Clone. Forking retains
/// a checked context from this exact domain rather than copying an endpoint.
#[must_use]
pub struct CpuOutputProducer {
    shared: Arc<Shared>,
    context: CpuContext,
    acknowledgement: Arc<Acknowledgement>,
    _reservation: Reservation,
    _not_sync: PhantomData<Cell<()>>,
}

/// Caller-owned, single-use dispatcher. No writer is retained or sent to workers.
#[must_use]
pub struct CpuOutputDispatcher {
    shared: Arc<Shared>,
    history: Vec<u8>,
    history_reservation: Option<Reservation>,
    history_extra_reservation: Option<Reservation>,
    failure: Option<Failure>,
}

/// Acknowledged bytes and the live reservations for their allocation capacity.
///
/// Moving this owner also moves its charges. Only immutable bytes are exposed;
/// dropping the owner retires the allocation before releasing its reservations.
#[derive(Debug, Default)]
#[must_use]
pub struct OutputBytes {
    // Field order keeps capacity charged until the allocation has retired.
    bytes: Vec<u8>,
    _history_reservation: Option<Reservation>,
    _history_extra_reservation: Option<Reservation>,
}

impl OutputBytes {
    /// Borrow the fully acknowledged output without transferring its allocation.
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes
    }

    /// Return the actual allocation capacity retained by this owner.
    pub fn capacity(&self) -> usize {
        self.bytes.capacity()
    }
}

impl AsRef<[u8]> for OutputBytes {
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

/// Fully acknowledged output and the original nonsuppressible writer failure.
///
/// A failed partial chunk may exist in the physical sink, but not in this history.
/// Moving `acknowledged` out retains its allocation charge independently of the
/// report; the charge retires only when that byte owner retires.
pub struct OutputReport {
    pub acknowledged: OutputBytes,
    pub failure: Option<Failure>,
}

fn metadata(bytes: usize) -> Resources {
    Resources {
        metadata_bytes: bytes,
        ..Resources::default()
    }
}

fn arc_bytes<T>() -> Result<usize, CpuError> {
    size_of::<T>()
        .checked_add(2 * size_of::<usize>())
        .ok_or(CpuError::Overflow("output metadata"))
}

fn check_context(context: &CpuContext) -> Result<(), CpuError> {
    context.domain().check()?;
    if let Some(failure) = context.failure() {
        return Err(CpuError::Failed(failure));
    }
    if context.is_cancelled() {
        return Err(CpuError::Cancelled);
    }
    Ok(())
}

impl CpuOutputProducer {
    /// Precharge fixed queue storage and the root endpoint; history grows lazily.
    pub fn new(
        domain: Arc<CpuDomain>,
        root: CpuContext,
    ) -> Result<(Self, CpuOutputDispatcher), CpuError> {
        if !Arc::ptr_eq(&domain, root.domain()) {
            return Err(CpuError::Foreign);
        }
        check_context(&root)?;
        let queue_reservation = domain.reserve(metadata(arc_bytes::<Shared>()?))?;
        let producer_reservation = Self::reserve_endpoint(&domain)?;
        let shared = Arc::new(Shared {
            domain,
            queue: Mutex::new(Queue {
                slots: std::array::from_fn(|_| None),
                head: 0,
                len: 0,
                producers: 1,
                closed: false,
            }),
            _reservation: queue_reservation,
        });
        let producer = Self {
            shared: shared.clone(),
            context: root,
            acknowledgement: Arc::new(Mutex::new(Completion::default())),
            _reservation: producer_reservation,
            _not_sync: PhantomData,
        };
        let dispatcher = CpuOutputDispatcher {
            shared,
            history: Vec::new(),
            history_reservation: None,
            history_extra_reservation: None,
            failure: None,
        };
        Ok((producer, dispatcher))
    }

    fn reserve_endpoint(domain: &Arc<CpuDomain>) -> Result<Reservation, CpuError> {
        let bytes = arc_bytes::<Acknowledgement>()?
            .checked_add(size_of::<Self>())
            .ok_or(CpuError::Overflow("output endpoint metadata"))?;
        domain.reserve(metadata(bytes))
    }

    /// Create another affine producer, rejecting foreign context identity first.
    pub fn fork(&self, context: CpuContext) -> Result<Self, CpuError> {
        if !Arc::ptr_eq(&self.shared.domain, context.domain()) {
            return Err(CpuError::Foreign);
        }
        check_context(&context)?;
        if lock(&self.shared.queue).closed {
            return Err(CpuError::Closed);
        }
        let reservation = Self::reserve_endpoint(&self.shared.domain)?;
        let acknowledgement = Arc::new(Mutex::new(Completion::default()));
        {
            let mut queue = lock(&self.shared.queue);
            if queue.closed {
                return Err(CpuError::Closed);
            }
            queue.producers = queue
                .producers
                .checked_add(1)
                .ok_or(CpuError::Overflow("output producers"))?;
        }
        self.shared.domain.wake().notify();
        Ok(Self {
            shared: self.shared.clone(),
            context,
            acknowledgement,
            _reservation: reservation,
            _not_sync: PhantomData,
        })
    }

    /// Charge a complete print before enqueueing any UTF-8-preserving chunk.
    ///
    /// Each chunk waits for its actual ACK. A dispatcher must run concurrently;
    /// the caller must not join this thread while withholding output dispatch.
    pub fn print(&mut self, text: &str, site: SourceSite) -> Result<(), CpuError> {
        check_context(&self.context)?;
        if lock(&self.shared.queue).closed {
            return Err(CpuError::Closed);
        }
        let limits = self.shared.domain.limits();
        let chunk_limit = CHUNK_BYTES.min(limits.pending_output_bytes);
        if !text.is_empty() {
            if limits.output_chunks == 0 {
                return Err(CpuError::Quota("output_chunks"));
            }
            if chunk_limit == 0
                || (chunk_limit < 4 && text.chars().any(|scalar| scalar.len_utf8() > chunk_limit))
            {
                return Err(CpuError::Quota("pending_output_bytes"));
            }
        }
        self.shared.domain.reserve_output_bytes(text.len())?;
        if text.is_empty() {
            return Ok(());
        }
        // Prepare once per print, not once per chunk. The endpoint's prepaid
        // completion cell retains this record across every successful chunk ACK.
        let diagnostic_allocation = self
            .shared
            .domain
            .reserve(metadata(WRITER_MESSAGE.len() + HISTORY_MESSAGE.len()))?;
        let failure = self.context.prepare_failure(
            Diagnostic::new("R104", WRITER_MESSAGE, site.span),
            site.clone(),
            FailureKind::Writer,
        )?;
        let history_failure = self.context.prepare_failure(
            Diagnostic::new("R105", HISTORY_MESSAGE, site.span),
            site,
            FailureKind::Runtime,
        )?;
        drop(diagnostic_allocation);
        let previous = lock(&self.acknowledgement).failure.replace(failure);
        assert!(previous.is_none(), "one active print per producer");
        let previous = lock(&self.acknowledgement)
            .history_failure
            .replace(history_failure);
        assert!(
            previous.is_none(),
            "one history failure record per active print"
        );
        let result = (|| {
            let mut remaining = text;
            while !remaining.is_empty() {
                let mut len = remaining.len().min(chunk_limit);
                while !remaining.is_char_boundary(len) {
                    len -= 1;
                }
                self.write_chunk(&remaining.as_bytes()[..len])?;
                remaining = &remaining[len..];
            }
            Ok(())
        })();
        let prepared = lock(&self.acknowledgement).failure.take();
        drop(prepared);
        let prepared = lock(&self.acknowledgement).history_failure.take();
        drop(prepared);
        result
    }

    fn write_chunk(&mut self, bytes: &[u8]) -> Result<(), CpuError> {
        let domain = &self.shared.domain;
        let reservation = loop {
            let epoch = domain.wake().epoch();
            check_context(&self.context)?;
            if lock(&self.shared.queue).closed {
                return Err(CpuError::Closed);
            }
            match domain.reserve(Resources {
                output_chunks: 1,
                pending_output_bytes: bytes.len(),
                ..Resources::default()
            }) {
                Ok(reservation) => break reservation,
                Err(CpuError::Quota("output_chunks" | "pending_output_bytes")) => {
                    domain.wake().wait_after(epoch);
                }
                Err(error) => return Err(error),
            }
        };
        let mut chunk = [0; CHUNK_BYTES];
        chunk[..bytes.len()].copy_from_slice(bytes);
        let request = Request {
            bytes: chunk,
            len: bytes.len(),
            context: self.context.clone(),
            acknowledgement: self.acknowledgement.clone(),
            reservation,
        };
        {
            let mut queue = lock(&self.shared.queue);
            if queue.closed {
                // Retire the request and its reservation outside the queue gate.
                drop(queue);
                drop(request);
                return Err(CpuError::Closed);
            }
            queue.push(request);
        }
        domain.wake().notify();
        loop {
            let epoch = domain.wake().epoch();
            let result = lock(&self.acknowledgement).result.take();
            if let Some(result) = result {
                result?;
                // Read sticky failures after taking the committed ACK and after
                // releasing its gate. Cancellation alone cannot undo that ACK.
                domain.check()?;
                return self
                    .context
                    .failure()
                    .map_or(Ok(()), |failure| Err(CpuError::Failed(failure)));
            }
            // Cancellation wakes the dispatcher too. Wait for actual settlement,
            // because an already executing successful write may still ACK.
            domain.wake().wait_after(epoch);
        }
    }
}

impl Drop for CpuOutputProducer {
    fn drop(&mut self) {
        {
            let mut queue = lock(&self.shared.queue);
            queue.producers -= 1;
        }
        self.shared.domain.wake().notify();
    }
}

impl CpuOutputDispatcher {
    /// Dispatch on this caller thread until all producers and ACKs retire.
    ///
    /// Writer failure closes output, but does not skip completion draining.
    /// Calling again returns no new output and never invokes the writer again.
    pub fn run(&mut self, writer: &mut dyn Write) -> OutputReport {
        loop {
            let epoch = self.shared.domain.wake().epoch();
            let request = {
                let mut queue = lock(&self.shared.queue);
                match queue.pop() {
                    Some(request) => Some(request),
                    None if queue.producers == 0 || queue.closed => break,
                    None => None,
                }
            };
            let Some(mut request) = request else {
                self.shared.domain.wake().wait_after(epoch);
                continue;
            };
            let result = if let Some(failure) = &self.failure {
                Err(CpuError::Failed(failure.clone()))
            } else {
                match check_context(&request.context) {
                    Err(error) => Err(error),
                    Ok(()) => self.dispatch(writer, &mut request),
                }
            };
            self.settle(request, result);
        }
        lock(&self.shared.queue).closed = true;
        self.shared.domain.wake().notify();
        let acknowledged = OutputBytes {
            bytes: std::mem::take(&mut self.history),
            _history_reservation: self.history_reservation.take(),
            _history_extra_reservation: self.history_extra_reservation.take(),
        };
        OutputReport {
            acknowledged,
            failure: self.failure.clone(),
        }
    }

    fn dispatch(&mut self, writer: &mut dyn Write, request: &mut Request) -> Result<(), CpuError> {
        if let Err(error) = self.reserve_history(request.len) {
            return match error {
                CpuError::Quota(_) | CpuError::Overflow(_) => {
                    let prepared = lock(&request.acknowledgement)
                        .history_failure
                        .take()
                        .expect("one prepared history failure per active print");
                    Err(CpuError::Failed(prepared.publish()))
                }
                error => Err(error),
            };
        }
        let result = catch_unwind(AssertUnwindSafe(|| {
            writer.write_all(&request.bytes[..request.len])
        }));
        if matches!(&result, Ok(Ok(()))) {
            self.history
                .extend_from_slice(&request.bytes[..request.len]);
            return Ok(());
        }
        // Preparation reserved diagnostic storage and the physical terminal
        // shell before the callback. Publish and latch cancellation before any
        // arbitrary host payload destructor can block or publish another error.
        let prepared = lock(&request.acknowledgement)
            .failure
            .take()
            .expect("one active print per output request");
        let failure = prepared.publish();
        self.failure = Some(failure.clone());
        match result {
            Ok(Err(error)) => {
                // An io::Error may own an arbitrary host error destructor too.
                if let Err(payload) = catch_unwind(AssertUnwindSafe(|| drop(error))) {
                    dispose_panic(payload);
                }
            }
            Err(payload) => dispose_panic(payload),
            Ok(Ok(())) => unreachable!("successful write already acknowledged"),
        }
        Err(CpuError::Failed(failure))
    }

    fn reserve_history(&mut self, additional: usize) -> Result<(), CpuError> {
        let needed = self
            .history
            .len()
            .checked_add(additional)
            .ok_or(CpuError::Overflow("output history"))?;
        if needed <= self.history.capacity() {
            return Ok(());
        }
        let ceiling = self.shared.domain.limits().output_bytes;
        if needed > ceiling {
            return Err(CpuError::Quota("output history"));
        }
        let capacity = needed
            .checked_next_power_of_two()
            .unwrap_or(ceiling)
            .min(ceiling);
        // Keep the old allocation and its charge until replacement storage is
        // fully accounted. Allocation/quota failure must preserve the ACK prefix.
        let reservation = self.shared.domain.reserve(metadata(capacity))?;
        let mut history = Vec::new();
        history
            .try_reserve_exact(capacity)
            .map_err(|_| CpuError::Quota("output history allocation"))?;
        let extra = history.capacity() - capacity;
        let extra_reservation = if extra == 0 {
            None
        } else {
            Some(self.shared.domain.reserve(metadata(extra))?)
        };
        history.extend_from_slice(&self.history);
        let old_history = std::mem::replace(&mut self.history, history);
        drop(old_history);
        self.history_reservation = Some(reservation);
        self.history_extra_reservation = extra_reservation;
        Ok(())
    }

    fn settle(&self, request: Request, result: Result<(), CpuError>) {
        let Request {
            acknowledgement,
            reservation,
            ..
        } = request;
        lock(&acknowledgement).result = Some(result);
        drop(reservation);
        self.shared.domain.wake().notify();
    }
}

impl Drop for CpuOutputDispatcher {
    fn drop(&mut self) {
        lock(&self.shared.queue).closed = true;
        self.shared.domain.wake().notify();
        loop {
            let request = lock(&self.shared.queue).pop();
            let Some(request) = request else { break };
            self.settle(request, Err(CpuError::Closed));
        }
    }
}

fn dispose_panic(payload: Box<dyn std::any::Any + Send>) {
    // Match the checked runtime: a panic-payload destructor must not escape a
    // host callback boundary. A secondary hostile payload is deliberately leaked.
    if let Err(secondary) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
        std::mem::forget(secondary);
    }
}

#[cfg(test)]
#[path = "cpu_output_tests.rs"]
mod tests;
