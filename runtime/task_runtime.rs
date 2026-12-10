//! Typed native CPU tasks and consuming channels, not Khan source capabilities.
//! See docs/spec/task-runtime.md. This module contains no unsafe code.

use std::any::Any;
use std::collections::VecDeque;
use std::io;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, ScopedJoinHandle};

pub type PanicPayload = Box<dyn Any + Send + 'static>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // No user code runs under runtime locks. Recovery preserves teardown even
    // if an unexpected runtime unwind poisoned a lock.
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

struct Signal {
    cancelled: Mutex<bool>,
    changed: Condvar,
}

/// Cooperative cancellation and the wakeup gate shared by associated channels.
#[derive(Clone)]
pub struct Cancellation {
    signal: Arc<Signal>,
}

impl Default for Cancellation {
    fn default() -> Self {
        Self::new()
    }
}

impl Cancellation {
    pub fn new() -> Self {
        Self {
            signal: Arc::new(Signal {
                cancelled: Mutex::new(false),
                changed: Condvar::new(),
            }),
        }
    }

    pub fn cancel(&self) {
        *lock(&self.signal.cancelled) = true;
        self.signal.changed.notify_all();
    }

    pub fn is_cancelled(&self) -> bool {
        *lock(&self.signal.cancelled)
    }

    /// Blocks until a request arrives; does not terminate any thread.
    pub fn wait_cancelled(&self) {
        let mut cancelled = lock(&self.signal.cancelled);
        while !*cancelled {
            cancelled = self
                .signal
                .changed
                .wait(cancelled)
                .unwrap_or_else(|error| error.into_inner());
        }
    }
}

pub enum TaskOutcome<T> {
    Completed(T),
    Cancelled,
    Panicked(PanicPayload),
}

#[derive(Debug)]
pub enum SpawnFailure {
    Full,
    Cancelled,
    Closed,
    Thread(io::Error),
}

/// Admission and thread-creation failure return the original consumed input.
#[derive(Debug)]
pub struct SpawnError<T> {
    pub reason: SpawnFailure,
    pub input: T,
}

/// Body result and unobserved child failures are separate: inspect both.
pub struct ScopeReport<T> {
    pub body: Result<T, PanicPayload>,
    pub unjoined_panics: usize,
    pub cleanup_panics: usize,
    /// Explicit or fail-fast cancellation, excluding the routine teardown request.
    pub cancelled: bool,
}

trait Job: Send + Sync {
    fn wait(&self);
    fn discard(&self) -> (bool, bool);
}

struct TaskSlot<'scope, T> {
    thread: Mutex<Option<ScopedJoinHandle<'scope, ()>>>,
    result: Mutex<Option<TaskOutcome<T>>>,
}

impl<T: Send> Job for TaskSlot<'_, T> {
    fn wait(&self) {
        // Hold this lock through join to serialize a child join with teardown.
        // The worker uses only the separate result lock, so it cannot deadlock.
        let mut handle = lock(&self.thread);
        if let Some(thread) = handle.take()
            && let Err(panic) = thread.join()
        {
            *lock(&self.result) = Some(TaskOutcome::Panicked(panic));
        }
    }

    fn discard(&self) -> (bool, bool) {
        let result = lock(&self.result).take();
        let panicked = matches!(&result, Some(TaskOutcome::Panicked(_)));
        let cleanup_panicked = match catch_unwind(AssertUnwindSafe(|| drop(result))) {
            Ok(()) => false,
            Err(payload) => {
                // A panic payload may itself have a hostile destructor. Treat a
                // second cleanup unwind as fatal rather than skipping later jobs.
                let guard = AbortOnUnwind;
                drop(payload);
                std::mem::forget(guard);
                true
            }
        };
        (panicked, cleanup_panicked)
    }
}

struct AbortOnUnwind;
impl Drop for AbortOnUnwind {
    fn drop(&mut self) {
        std::process::abort();
    }
}

fn run_task<T, R, F>(input: T, run: F, cancellation: &Cancellation) -> TaskOutcome<R>
where
    F: FnOnce(T, Cancellation) -> R,
{
    match catch_unwind(AssertUnwindSafe(|| {
        if cancellation.is_cancelled() {
            drop(input);
            drop(run);
            TaskOutcome::Cancelled
        } else {
            TaskOutcome::Completed(run(input, cancellation.clone()))
        }
    })) {
        Ok(result) => result,
        Err(panic) => {
            cancellation.cancel();
            TaskOutcome::Panicked(panic)
        }
    }
}

struct Entry<'scope> {
    job: Option<Arc<dyn Job + 'scope>>,
    occupied: bool,
}

struct Registry<'scope> {
    entries: Vec<Entry<'scope>>,
    accepting: bool,
}

/// Affine result handle. Drop/forget does not detach its scope-owned job.
#[must_use]
pub struct Task<'scope, T: Send> {
    slot: Arc<TaskSlot<'scope, T>>,
    registry: Arc<Mutex<Registry<'scope>>>,
    index: usize,
}

impl<T: Send> Task<'_, T> {
    pub fn join(self) -> TaskOutcome<T> {
        self.slot.wait();
        let result = lock(&self.slot.result)
            .take()
            .expect("task result consumed once");
        let mut registry = lock(&self.registry);
        // During teardown entries have already moved to the scope's join list.
        if registry.accepting {
            registry.entries[self.index] = Entry {
                job: None,
                occupied: false,
            };
        }
        result
    }
}

/// Each admitted, unjoined task occupies one slot, even after it finishes.
pub struct TaskScope<'scope, 'env: 'scope> {
    threads: &'scope thread::Scope<'scope, 'env>,
    registry: Arc<Mutex<Registry<'scope>>>,
    cancellation: Cancellation,
}

impl<'scope, 'env> TaskScope<'scope, 'env> {
    pub fn cancellation(&self) -> Cancellation {
        self.cancellation.clone()
    }

    /// Move exactly one input to a native thread. Rejection returns that input.
    /// `run` is consumed on every path and receives the scope cancellation token.
    pub fn spawn<T, R, F>(&self, input: T, run: F) -> Result<Task<'scope, R>, SpawnError<T>>
    where
        T: Send + 'scope,
        R: Send + 'env,
        F: FnOnce(T, Cancellation) -> R + Send + 'scope,
    {
        let mut registry = lock(&self.registry);
        let reason = if !registry.accepting {
            Some(SpawnFailure::Closed)
        } else if self.cancellation.is_cancelled() {
            Some(SpawnFailure::Cancelled)
        } else {
            None
        };
        if let Some(reason) = reason {
            return Err(SpawnError { reason, input });
        }
        let Some(index) = registry.entries.iter().position(|entry| !entry.occupied) else {
            return Err(SpawnError {
                reason: SpawnFailure::Full,
                input,
            });
        };
        registry.entries[index].occupied = true;
        drop(registry);
        let input = Arc::new(Mutex::new(Some(input)));
        let incoming = input.clone();
        let slot = Arc::new(TaskSlot {
            thread: Mutex::new(None),
            result: Mutex::new(None),
        });
        let output = slot.clone();
        let cancellation = self.cancellation.clone();
        let thread = thread::Builder::new().spawn_scoped(self.threads, move || {
            let input = lock(&incoming).take().expect("one task input");
            let result = run_task(input, run, &cancellation);
            *lock(&output.result) = Some(result);
        });
        match thread {
            Ok(thread) => {
                *lock(&slot.thread) = Some(thread);
                lock(&self.registry).entries[index].job = Some(slot.clone());
                Ok(Task {
                    slot,
                    registry: self.registry.clone(),
                    index,
                })
            }
            Err(error) => {
                lock(&self.registry).entries[index].occupied = false;
                Err(SpawnError {
                    reason: SpawnFailure::Thread(error),
                    input: lock(&input).take().expect("unpublished task input"),
                })
            }
        }
    }
}

/// Joins all children before returning, including dropped and forgotten handles.
/// Teardown requests cancellation on every exit, including a body panic.
pub fn scope<'env, F, R>(limit: NonZeroUsize, body: F) -> ScopeReport<R>
where
    F: for<'scope> FnOnce(&TaskScope<'scope, 'env>) -> R,
{
    thread::scope(|threads| {
        let registry = Arc::new(Mutex::new(Registry {
            entries: (0..limit.get())
                .map(|_| Entry {
                    job: None,
                    occupied: false,
                })
                .collect(),
            accepting: true,
        }));
        let scope = TaskScope {
            threads,
            registry,
            cancellation: Cancellation::new(),
        };
        let body = catch_unwind(AssertUnwindSafe(|| body(&scope)));
        let cancelled = scope.cancellation.is_cancelled();
        let jobs = {
            let mut registry = lock(&scope.registry);
            registry.accepting = false;
            std::mem::take(&mut registry.entries)
        };
        scope.cancellation.cancel();
        // Join all jobs before dropping any unclaimed result. A child may join
        // another task while teardown is joining it; its result remains rooted.
        for job in jobs.iter().filter_map(|entry| entry.job.as_ref()) {
            job.wait();
        }
        let mut unjoined_panics = 0;
        let mut cleanup_panics = 0;
        for job in jobs.into_iter().filter_map(|entry| entry.job) {
            let (panicked, cleanup_panicked) = job.discard();
            unjoined_panics += usize::from(panicked);
            cleanup_panics += usize::from(cleanup_panicked);
        }
        ScopeReport {
            body,
            unjoined_panics,
            cleanup_panics,
            cancelled,
        }
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum SendFailure {
    Full,
    Closed,
    Disconnected,
    Cancelled,
}

#[derive(Debug)]
pub struct SendError<T> {
    pub reason: SendFailure,
    pub input: T,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReceiveError {
    Empty,
    Closed,
    Disconnected,
    Cancelled,
}

struct ChannelState<T> {
    queue: VecDeque<T>,
    senders: usize,
    receiver: bool,
    closed: bool,
    #[cfg(test)]
    waiting_senders: usize,
    #[cfg(test)]
    waiting_receivers: usize,
}

struct Channel<T> {
    state: Mutex<ChannelState<T>>,
    cancellation: Cancellation,
    capacity: usize,
    #[cfg(test)]
    blocked: Condvar,
}

/// Explicit `fork` duplicates the endpoint, never a payload owner.
#[must_use]
pub struct Sender<T: Send> {
    channel: Arc<Channel<T>>,
}

/// Unique consuming receiver; no Clone/Copy or implicit payload retention.
#[must_use]
pub struct Receiver<T: Send> {
    channel: Arc<Channel<T>>,
}

/// Creates a bounded FIFO with one receiver and one sender. No rendezvous mode.
pub fn bounded_channel<T: Send>(
    capacity: NonZeroUsize,
    cancellation: &Cancellation,
) -> (Sender<T>, Receiver<T>) {
    let channel = Arc::new(Channel {
        state: Mutex::new(ChannelState {
            queue: VecDeque::with_capacity(capacity.get()),
            senders: 1,
            receiver: true,
            closed: false,
            #[cfg(test)]
            waiting_senders: 0,
            #[cfg(test)]
            waiting_receivers: 0,
        }),
        cancellation: cancellation.clone(),
        capacity: capacity.get(),
        #[cfg(test)]
        blocked: Condvar::new(),
    });
    (
        Sender {
            channel: channel.clone(),
        },
        Receiver { channel },
    )
}

impl<T: Send> Sender<T> {
    pub fn fork(&self) -> Self {
        let _gate = lock(&self.channel.cancellation.signal.cancelled);
        let mut state = lock(&self.channel.state);
        state.senders = state
            .senders
            .checked_add(1)
            .expect("channel sender count overflow");
        Self {
            channel: self.channel.clone(),
        }
    }

    /// Graceful close: rejects sends, wakes waiters, preserves FIFO for draining.
    pub fn close(&self) {
        let _gate = lock(&self.channel.cancellation.signal.cancelled);
        lock(&self.channel.state).closed = true;
        self.channel.cancellation.signal.changed.notify_all();
    }

    pub fn send(&self, input: T) -> Result<(), SendError<T>> {
        self.send_inner(input, true)
    }

    pub fn try_send(&self, input: T) -> Result<(), SendError<T>> {
        self.send_inner(input, false)
    }

    fn send_inner(&self, input: T, blocking: bool) -> Result<(), SendError<T>> {
        let signal = &self.channel.cancellation.signal;
        let mut gate = lock(&signal.cancelled);
        loop {
            let mut state = lock(&self.channel.state);
            let reason = if !state.receiver {
                Some(SendFailure::Disconnected)
            } else if state.closed {
                Some(SendFailure::Closed)
            } else if *gate {
                Some(SendFailure::Cancelled)
            } else if state.queue.len() < self.channel.capacity {
                state.queue.push_back(input);
                signal.changed.notify_all();
                return Ok(());
            } else if !blocking {
                Some(SendFailure::Full)
            } else {
                None
            };
            if let Some(reason) = reason {
                return Err(SendError { reason, input });
            }
            #[cfg(test)]
            {
                state.waiting_senders += 1;
                self.channel.blocked.notify_all();
            }
            drop(state);
            gate = signal
                .changed
                .wait(gate)
                .unwrap_or_else(|error| error.into_inner());
            #[cfg(test)]
            {
                lock(&self.channel.state).waiting_senders -= 1;
            }
        }
    }
}

impl<T: Send> Drop for Sender<T> {
    fn drop(&mut self) {
        let signal = &self.channel.cancellation.signal;
        let _gate = lock(&signal.cancelled);
        lock(&self.channel.state).senders -= 1;
        signal.changed.notify_all();
    }
}

impl<T: Send> Receiver<T> {
    pub fn receive(&mut self) -> Result<T, ReceiveError> {
        self.receive_inner(true)
    }

    pub fn try_receive(&mut self) -> Result<T, ReceiveError> {
        self.receive_inner(false)
    }

    fn receive_inner(&mut self, blocking: bool) -> Result<T, ReceiveError> {
        let signal = &self.channel.cancellation.signal;
        let mut gate = lock(&signal.cancelled);
        loop {
            let mut state = lock(&self.channel.state);
            if !state.receiver {
                return Err(ReceiveError::Closed);
            }
            if *gate {
                return Err(ReceiveError::Cancelled);
            }
            if let Some(value) = state.queue.pop_front() {
                signal.changed.notify_all();
                return Ok(value);
            }
            if state.closed {
                return Err(ReceiveError::Closed);
            }
            if state.senders == 0 {
                return Err(ReceiveError::Disconnected);
            }
            if !blocking {
                return Err(ReceiveError::Empty);
            }
            #[cfg(test)]
            {
                state.waiting_receivers += 1;
                self.channel.blocked.notify_all();
            }
            drop(state);
            gate = signal
                .changed
                .wait(gate)
                .unwrap_or_else(|error| error.into_inner());
            #[cfg(test)]
            {
                lock(&self.channel.state).waiting_receivers -= 1;
            }
        }
    }

    /// Disconnect and retire every queued owner outside runtime locks.
    pub fn close(&mut self) {
        let queue = {
            let signal = &self.channel.cancellation.signal;
            let _gate = lock(&signal.cancelled);
            let mut state = lock(&self.channel.state);
            state.receiver = false;
            let queue = std::mem::take(&mut state.queue);
            signal.changed.notify_all();
            queue
        };
        drop(queue);
    }
}

impl<T: Send> Drop for Receiver<T> {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
#[path = "task_runtime_tests.rs"]
mod tests;
