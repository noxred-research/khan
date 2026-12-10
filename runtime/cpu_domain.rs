//! Thread-safe, invocation-wide CPU accounting and error authority.
//!
//! These host components do not authorize source execution. Reservations describe
//! actual retained storage (including allocation capacity), not logical lengths.
//! Callers must reserve before publishing storage and retain the token until its
//! real retirement; neither moving an owner nor completing a worker releases it.
//! Retired scope registry entries retain their physical allocation charge until
//! weak retirement; logical scope counts still retire with the last strong pin.

use crate::{Diagnostic, Span};
use std::fmt;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuLimits {
    pub jobs: usize,
    pub scopes: usize,
    pub channels: usize,
    pub endpoints: usize,
    pub channel_capacity: usize,
    pub queue_slots: usize,
    pub roots: usize,
    pub loans: usize,
    pub payload_bytes: usize,
    pub metadata_bytes: usize,
    pub output_bytes: usize,
    pub output_chunks: usize,
    pub pending_output_bytes: usize,
    pub frames: usize,
    pub thread_stack_bytes: usize,
    pub native_stack_bytes: usize,
    pub threads: usize,
    pub work: u64,
}

impl Default for CpuLimits {
    fn default() -> Self {
        Self {
            jobs: 64,
            scopes: 64,
            channels: 64,
            endpoints: 4096,
            channel_capacity: 4096,
            queue_slots: 8192,
            roots: 4096,
            loans: 8192,
            payload_bytes: 16 * 1024 * 1024,
            metadata_bytes: 8 * 1024 * 1024,
            output_bytes: 1024 * 1024,
            output_chunks: 64,
            pending_output_bytes: 32 * 1024,
            frames: 16,
            thread_stack_bytes: 8 * 1024 * 1024,
            native_stack_bytes: 520 * 1024 * 1024,
            threads: 65,
            work: 10_000_000,
        }
    }
}

impl CpuLimits {
    fn validate(&self) -> Result<(), CpuError> {
        let hard = Self::default();
        macro_rules! ceiling {
            ($($field:ident),+ $(,)?) => {$(
                if self.$field > hard.$field {
                    return Err(CpuError::Invalid(stringify!($field)));
                }
            )+};
        }
        ceiling!(
            jobs,
            scopes,
            channels,
            endpoints,
            channel_capacity,
            queue_slots,
            roots,
            loans,
            payload_bytes,
            metadata_bytes,
            output_bytes,
            output_chunks,
            pending_output_bytes,
            frames,
            thread_stack_bytes,
            native_stack_bytes,
            threads,
            work
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Resources {
    pub jobs: usize,
    pub scopes: usize,
    pub channels: usize,
    pub endpoints: usize,
    pub queue_slots: usize,
    pub roots: usize,
    pub loans: usize,
    pub payload_bytes: usize,
    pub metadata_bytes: usize,
    pub threads: usize,
    pub stack_bytes: usize,
    pub output_chunks: usize,
    pub pending_output_bytes: usize,
}

impl Resources {
    fn checked_reserve(self, add: Self, limits: &CpuLimits) -> Result<Self, CpuError> {
        let mut next = self;
        macro_rules! field {
            ($field:ident, $limit:ident) => {
                next.$field = self
                    .$field
                    .checked_add(add.$field)
                    .ok_or(CpuError::Overflow(stringify!($field)))?;
                if next.$field > limits.$limit {
                    return Err(CpuError::Quota(stringify!($field)));
                }
            };
        }
        field!(jobs, jobs);
        field!(scopes, scopes);
        field!(channels, channels);
        field!(endpoints, endpoints);
        field!(queue_slots, queue_slots);
        field!(roots, roots);
        field!(loans, loans);
        field!(payload_bytes, payload_bytes);
        field!(metadata_bytes, metadata_bytes);
        field!(threads, threads);
        field!(stack_bytes, native_stack_bytes);
        field!(output_chunks, output_chunks);
        field!(pending_output_bytes, pending_output_bytes);
        Ok(next)
    }

    fn release(&mut self, retired: Self) {
        macro_rules! field {
            ($($field:ident),+ $(,)?) => {$(
                self.$field = self.$field.checked_sub(retired.$field)
                    .unwrap_or_else(|| std::process::abort());
            )+};
        }
        field!(
            jobs,
            scopes,
            channels,
            endpoints,
            queue_slots,
            roots,
            loans,
            payload_bytes,
            metadata_bytes,
            threads,
            stack_bytes,
            output_chunks,
            pending_output_bytes
        );
    }
}

#[derive(Clone, Debug)]
pub enum CpuError {
    Invalid(&'static str),
    Quota(&'static str),
    Overflow(&'static str),
    Foreign,
    Closed,
    Cancelled,
    Failed(Failure),
}

impl fmt::Display for CpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(name) => write!(f, "invalid CPU limit or operation: {name}"),
            Self::Quota(name) => write!(f, "CPU quota exhausted: {name}"),
            Self::Overflow(name) => write!(f, "CPU count overflow: {name}"),
            Self::Foreign => f.write_str("foreign CPU domain identity"),
            Self::Closed => f.write_str("closed CPU identity"),
            Self::Cancelled => f.write_str("CPU cancellation requested"),
            Self::Failed(failure) => failure.diagnostic().fmt(f),
        }
    }
}

impl std::error::Error for CpuError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Failed(failure) => Some(failure.diagnostic()),
            _ => None,
        }
    }
}

// No user callback runs under these private locks. Poison therefore means an
// uncertain runtime invariant, not a recoverable source error.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|_| std::process::abort())
}

/// Shared epoch protocol: read the epoch, check the external predicate, then
/// wait_after that epoch. Mutators change the predicate before notifying.
#[derive(Debug, Default)]
pub struct WakeSignal {
    epoch: Mutex<u64>,
    changed: Condvar,
}

impl WakeSignal {
    pub fn epoch(&self) -> u64 {
        *lock(&self.epoch)
    }

    pub fn notify(&self) {
        let mut epoch = lock(&self.epoch);
        *epoch = epoch
            .checked_add(1)
            .unwrap_or_else(|| std::process::abort());
        self.changed.notify_all();
    }

    pub fn wait_after(&self, observed: u64) {
        let mut epoch = lock(&self.epoch);
        while *epoch == observed {
            epoch = self
                .changed
                .wait(epoch)
                .unwrap_or_else(|_| std::process::abort());
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuSnapshot {
    pub resources: Resources,
    pub work: u64,
    pub output_bytes: usize,
}

struct Accounting {
    limits: CpuLimits,
    ledger: Mutex<CpuSnapshot>,
}

impl Accounting {
    fn reserve(
        self: &Arc<Self>,
        wake: &Arc<WakeSignal>,
        resources: Resources,
    ) -> Result<Reservation, CpuError> {
        let mut ledger = lock(&self.ledger);
        let next = ledger.resources.checked_reserve(resources, &self.limits)?;
        ledger.resources = next;
        Ok(Reservation {
            accounting: Arc::clone(self),
            wake: Arc::clone(wake),
            resources,
        })
    }
}

/// Move-only ownership of a live debit. Forgetting a token honestly retains its
/// debit. Accounting has no back-reference to the domain or its error records.
#[must_use]
pub struct Reservation {
    accounting: Arc<Accounting>,
    wake: Arc<WakeSignal>,
    resources: Resources,
}

impl Reservation {
    pub fn resources(&self) -> Resources {
        self.resources
    }
}

impl fmt::Debug for Reservation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reservation")
            .field("resources", &self.resources)
            .finish()
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        lock(&self.accounting.ledger)
            .resources
            .release(self.resources);
        self.wake.notify();
    }
}

/// Captured provenance only. This value is not an authenticated executable image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceSite {
    pub unit: Arc<str>,
    pub digest: [u8; 32],
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    Source,
    Runtime,
    Domain,
    Writer,
    Cleanup,
}

struct FailurePayload {
    diagnostic: Diagnostic,
    site: SourceSite,
    kind: FailureKind,
    _storage: Option<Reservation>,
}

struct FailureData {
    domain: u64,
    origin: OnceLock<CpuContextId>,
    ticket: AtomicU64,
    payload: OnceLock<FailurePayload>,
    nonsuppressible: AtomicBool,
    _storage: Option<Reservation>,
}

struct FailureStatus {
    observed: AtomicBool,
    _storage: Option<Reservation>,
}

/// Immutable diagnostic identity plus bounded observation state for the context
/// receiving this occurrence. Propagation shares the original diagnostic data.
#[derive(Clone)]
pub struct Failure {
    data: Arc<FailureData>,
    status: Arc<FailureStatus>,
}

impl Failure {
    fn payload(&self) -> &FailurePayload {
        self.data
            .payload
            .get()
            .unwrap_or_else(|| std::process::abort())
    }

    pub fn ticket(&self) -> u64 {
        self.data.ticket.load(Ordering::Acquire)
    }
    /// Original context identity, independent of propagation and slot reuse.
    /// Context-free terminal preflight failures have no context identity.
    pub fn origin(&self) -> Option<CpuContextId> {
        self.data.origin.get().copied()
    }
    pub fn diagnostic(&self) -> &Diagnostic {
        &self.payload().diagnostic
    }
    pub fn site(&self) -> &SourceSite {
        &self.payload().site
    }
    pub fn kind(&self) -> FailureKind {
        self.payload().kind
    }

    pub fn is_nonsuppressible(&self) -> bool {
        self.data.nonsuppressible.load(Ordering::Acquire)
    }

    fn is_unhandled(&self) -> bool {
        self.is_nonsuppressible() || !self.status.observed.load(Ordering::Acquire)
    }
}

impl fmt::Debug for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Failure")
            .field("ticket", &self.ticket())
            .field("origin", &self.origin())
            .field("diagnostic", self.diagnostic())
            .field("site", self.site())
            .field("kind", &self.kind())
            .field("nonsuppressible", &self.is_nonsuppressible())
            .finish()
    }
}

/// A diagnostic and all retained variable storage prepared before an irreversible
/// operation. Publishing assigns its ticket and fills a preallocated error shell.
#[derive(Debug)]
pub struct PreparedFailure {
    context: CpuContext,
    diagnostic: Diagnostic,
    site: SourceSite,
    kind: FailureKind,
    storage: Reservation,
}

impl PreparedFailure {
    pub fn publish(self) -> Failure {
        let domain = Arc::clone(self.context.domain());
        domain.publish(self)
    }
}

/// Domain-qualified provenance only; this identity grants no execution authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CpuContextId {
    domain: u64,
    generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CpuScopeId {
    domain: u64,
    generation: u64,
}

struct ScopeInner {
    domain: Arc<CpuDomain>,
    id: CpuScopeId,
    parent: Option<Arc<ScopeInner>>,
    cancelled: AtomicBool,
    _storage: Reservation,
    _physical_storage: Arc<Reservation>,
}

impl ScopeInner {
    fn is_cancelled(&self) -> bool {
        if self.domain.cancelled.load(Ordering::Acquire) {
            return true;
        }
        let mut scope = Some(self);
        while let Some(current) = scope {
            if current.cancelled.load(Ordering::Acquire) {
                return true;
            }
            scope = current.parent.as_deref();
        }
        false
    }
}

/// A context or child scope pins this scope and all its ancestors. Dropping the
/// public handle therefore never detaches dependent cancellation identities.
#[derive(Clone)]
pub struct CpuScope {
    inner: Arc<ScopeInner>,
}

impl CpuScope {
    pub fn id(&self) -> CpuScopeId {
        self.inner.id
    }

    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::Release);
        self.inner.domain.wake.notify();
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }
}

impl fmt::Debug for CpuScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuScope").field("id", &self.id()).finish()
    }
}

struct ScopeSlot {
    generation: u64,
    scope: Weak<ScopeInner>,
    // Field order retires the weak allocation before its physical charge.
    _physical_storage: Option<Arc<Reservation>>,
}

impl ScopeSlot {
    fn empty() -> Self {
        Self {
            generation: 0,
            scope: Weak::new(),
            _physical_storage: None,
        }
    }
}

struct ContextSlot {
    generation: u64,
    active: bool,
    failure: Option<Failure>,
}

struct ContextInner {
    domain: Arc<CpuDomain>,
    generation: u64,
    slot: usize,
    scope: Option<Arc<ScopeInner>>,
    status: Arc<FailureStatus>,
    failure_data: Arc<FailureData>,
    _storage: Reservation,
}

impl Drop for ContextInner {
    fn drop(&mut self) {
        let retired = {
            let mut state = lock(&self.domain.state);
            let slot = &mut state.contexts[self.slot];
            if slot.generation != self.generation {
                std::process::abort();
            }
            slot.active = false;
            if slot
                .failure
                .as_ref()
                .is_none_or(|failure| !failure.is_unhandled())
            {
                slot.failure.take()
            } else {
                None
            }
        };
        drop(retired);
        self.domain.wake.notify();
    }
}

#[derive(Clone)]
pub struct CpuContext {
    inner: Arc<ContextInner>,
}

impl CpuContext {
    pub fn id(&self) -> CpuContextId {
        CpuContextId {
            domain: self.inner.domain.identity,
            generation: self.inner.generation,
        }
    }

    pub fn domain(&self) -> &Arc<CpuDomain> {
        &self.inner.domain
    }
    pub fn scope(&self) -> Option<CpuScopeId> {
        self.inner.scope.as_ref().map(|scope| scope.id)
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.domain.cancelled.load(Ordering::Acquire)
            || self
                .inner
                .scope
                .as_ref()
                .is_some_and(|scope| scope.is_cancelled())
    }

    pub fn failure(&self) -> Option<Failure> {
        lock(&self.inner.domain.state).contexts[self.inner.slot]
            .failure
            .clone()
    }

    /// The first context diagnostic stays sticky. A later writer/domain/cleanup
    /// error still gets its separate nonsuppressible record and is returned here;
    /// failure() continues to return the original context diagnostic.
    pub fn fail(&self, diagnostic: Diagnostic, site: SourceSite, kind: FailureKind) -> Failure {
        if !matches!(
            kind,
            FailureKind::Domain | FailureKind::Writer | FailureKind::Cleanup
        ) && let Some(first) = self.failure()
        {
            return first;
        }
        match self.prepare_failure(diagnostic, site, kind) {
            Ok(prepared) => prepared.publish(),
            Err(_) => self.inner.domain.exhausted(self),
        }
    }

    pub fn prepare_failure(
        &self,
        diagnostic: Diagnostic,
        site: SourceSite,
        kind: FailureKind,
    ) -> Result<PreparedFailure, CpuError> {
        let bytes = diagnostic
            .message
            .capacity()
            .checked_add(site.unit.len())
            .and_then(|n| n.checked_add(ARC_HEADER))
            .ok_or(CpuError::Overflow("metadata_bytes"))?;
        let storage = self
            .inner
            .domain
            .accounting
            .reserve(&self.inner.domain.wake, metadata(bytes))?;
        Ok(PreparedFailure {
            context: self.clone(),
            diagnostic,
            site,
            kind,
            storage,
        })
    }

    pub fn publish_prepared(&self, prepared: PreparedFailure) -> Result<Failure, CpuError> {
        if !Arc::ptr_eq(&self.inner, &prepared.context.inner) {
            return Err(CpuError::Foreign);
        }
        Ok(prepared.publish())
    }

    /// Fuel exhaustion is an invocation-wide shutdown, not merely a rejected
    /// operation that leaves channel/output waiters asleep.
    pub fn debit_work(&self, amount: u64, site: &SourceSite) -> Result<(), CpuError> {
        match self.inner.domain.debit_work(amount) {
            Ok(()) => Ok(()),
            Err(CpuError::Quota("work") | CpuError::Overflow("work")) => {
                let first = self.fail(
                    Diagnostic::new(
                        "cpu-work-exhausted",
                        "CPU work allowance exhausted",
                        site.span,
                    ),
                    site.clone(),
                    FailureKind::Source,
                );
                let failure = self.inner.domain.escalate(&first)?;
                Err(CpuError::Failed(failure))
            }
            Err(error) => Err(error),
        }
    }
}

impl fmt::Debug for CpuContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuContext")
            .field("generation", &self.inner.generation)
            .field("scope", &self.scope())
            .finish()
    }
}

struct DomainState {
    next_generation: u64,
    next_ticket: u64,
    scopes: Vec<ScopeSlot>,
    contexts: Vec<ContextSlot>,
    domain_failure: Option<Failure>,
    writer_failure: Option<Failure>,
    cleanup_failure: Option<Failure>,
    terminal_active: bool,
}

pub struct CpuDomain {
    identity: u64,
    accounting: Arc<Accounting>,
    wake: Arc<WakeSignal>,
    state: Mutex<DomainState>,
    cancelled: AtomicBool,
    terminal: Failure,
    domain_shell: Failure,
    writer_shell: Failure,
    cleanup_shell: Failure,
}

impl fmt::Debug for CpuDomain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuDomain")
            .field("identity", &self.identity)
            .field("limits", self.limits())
            .finish()
    }
}

static NEXT_DOMAIN: AtomicU64 = AtomicU64::new(1);
const ARC_HEADER: usize = 2 * size_of::<usize>();

fn metadata(bytes: usize) -> Resources {
    Resources {
        metadata_bytes: bytes,
        ..Resources::default()
    }
}

fn checked_size(count: usize, width: usize) -> Result<usize, CpuError> {
    count
        .checked_mul(width)
        .ok_or(CpuError::Overflow("metadata_bytes"))
}

impl CpuDomain {
    pub fn new(limits: CpuLimits) -> Result<Arc<Self>, CpuError> {
        limits.validate()?;
        let identity = NEXT_DOMAIN
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .map_err(|_| CpuError::Overflow("domain identity"))?;
        // At most one root, one context per admitted job/execution thread, and
        // one scope-body context per live scope. Slots are reused after observed
        // retirement, not consumed by a growing historical failure log.
        let context_capacity = limits
            .jobs
            .checked_add(limits.threads)
            .and_then(|n| n.checked_add(limits.scopes))
            .and_then(|n| n.checked_add(1))
            .ok_or(CpuError::Overflow("contexts"))?;
        let control_bytes = size_of::<Self>()
            + size_of::<Accounting>()
            + size_of::<WakeSignal>()
            + 3 * ARC_HEADER
            + 4 * (size_of::<FailureData>() + size_of::<FailureStatus>() + 2 * ARC_HEADER);
        const TERMINAL_MESSAGE: &str = "CPU diagnostic metadata or identity exhausted";
        const TERMINAL_UNIT: &str = "<cpu-domain>";
        let requested = control_bytes
            .checked_add(checked_size(limits.scopes, size_of::<ScopeSlot>())?)
            .and_then(|n| n.checked_add(context_capacity.checked_mul(size_of::<ContextSlot>())?))
            .and_then(|n| n.checked_add(TERMINAL_MESSAGE.len() + TERMINAL_UNIT.len() + ARC_HEADER))
            .ok_or(CpuError::Overflow("metadata_bytes"))?;
        // Check the preflight peak before allocating. Recheck actual Vec
        // capacities below; no allocation is published if either check fails.
        if requested > limits.metadata_bytes {
            return Err(CpuError::Quota("metadata_bytes"));
        }
        let mut scopes = Vec::with_capacity(limits.scopes);
        scopes.resize_with(limits.scopes, ScopeSlot::empty);
        let mut contexts = Vec::with_capacity(context_capacity);
        contexts.resize_with(context_capacity, || ContextSlot {
            generation: 0,
            active: false,
            failure: None,
        });
        let terminal_diagnostic =
            Diagnostic::new("cpu-domain-exhausted", TERMINAL_MESSAGE, Span::default());
        let terminal_site = SourceSite {
            unit: Arc::from(TERMINAL_UNIT),
            digest: [0; 32],
            span: Span::default(),
        };
        let base_bytes = control_bytes
            .checked_add(checked_size(scopes.capacity(), size_of::<ScopeSlot>())?)
            .and_then(|n| n.checked_add(contexts.capacity().checked_mul(size_of::<ContextSlot>())?))
            .and_then(|n| n.checked_add(terminal_diagnostic.message.capacity()))
            .and_then(|n| n.checked_add(terminal_site.unit.len() + ARC_HEADER))
            .ok_or(CpuError::Overflow("metadata_bytes"))?;
        if base_bytes > limits.metadata_bytes {
            return Err(CpuError::Quota("metadata_bytes"));
        }
        let accounting = Arc::new(Accounting {
            limits,
            ledger: Mutex::new(CpuSnapshot {
                resources: metadata(base_bytes),
                work: 0,
                output_bytes: 0,
            }),
        });
        let terminal = failure_shell(identity, true);
        if terminal
            .data
            .payload
            .set(FailurePayload {
                diagnostic: terminal_diagnostic,
                site: terminal_site,
                kind: FailureKind::Domain,
                _storage: None,
            })
            .is_err()
        {
            std::process::abort();
        }
        Ok(Arc::new(Self {
            identity,
            accounting,
            wake: Arc::new(WakeSignal::default()),
            state: Mutex::new(DomainState {
                next_generation: 1,
                next_ticket: 1,
                scopes,
                contexts,
                domain_failure: None,
                writer_failure: None,
                cleanup_failure: None,
                terminal_active: false,
            }),
            cancelled: AtomicBool::new(false),
            terminal,
            domain_shell: failure_shell(identity, true),
            writer_shell: failure_shell(identity, true),
            cleanup_shell: failure_shell(identity, true),
        }))
    }

    pub fn limits(&self) -> &CpuLimits {
        &self.accounting.limits
    }
    pub fn wake(&self) -> &WakeSignal {
        &self.wake
    }

    pub fn reserve(self: &Arc<Self>, resources: Resources) -> Result<Reservation, CpuError> {
        self.check()?;
        self.accounting.reserve(&self.wake, resources)
    }

    /// Charge performed work from the one cumulative ledger. The caller records
    /// a returned quota error with its actual source site before source resumes.
    pub fn debit_work(&self, amount: u64) -> Result<(), CpuError> {
        self.check()?;
        let result = {
            let mut ledger = lock(&self.accounting.ledger);
            match ledger.work.checked_add(amount) {
                None => Err(CpuError::Overflow("work")),
                Some(next) if next > self.accounting.limits.work => Err(CpuError::Quota("work")),
                Some(next) => {
                    ledger.work = next;
                    Ok(())
                }
            }
        };
        if result.is_err() {
            self.wake.notify();
        }
        result
    }

    /// Charge the complete print before publishing its first chunk. No later
    /// cancellation, failed write, or resource-token retirement refunds bytes.
    pub fn reserve_output_bytes(&self, amount: usize) -> Result<(), CpuError> {
        self.check()?;
        let result = {
            let mut ledger = lock(&self.accounting.ledger);
            match ledger.output_bytes.checked_add(amount) {
                None => Err(CpuError::Overflow("output_bytes")),
                Some(next) if next > self.accounting.limits.output_bytes => {
                    Err(CpuError::Quota("output_bytes"))
                }
                Some(next) => {
                    ledger.output_bytes = next;
                    Ok(())
                }
            }
        };
        if result.is_err() {
            self.wake.notify();
        }
        result
    }

    pub fn snapshot(&self) -> CpuSnapshot {
        *lock(&self.accounting.ledger)
    }

    /// Ordinary handled or pending child errors do not poison unrelated scopes.
    /// Only nonsuppressible domain errors take this nonreturning-source edge.
    pub fn check(&self) -> Result<(), CpuError> {
        let state = lock(&self.state);
        match self.terminal_failure(&state) {
            Some(failure) => Err(CpuError::Failed(failure)),
            None => Ok(()),
        }
    }

    fn terminal_failure(&self, state: &DomainState) -> Option<Failure> {
        let mut first = None;
        for failure in [
            &state.domain_failure,
            &state.writer_failure,
            &state.cleanup_failure,
        ] {
            choose_earliest(&mut first, failure.as_ref());
        }
        if state.terminal_active {
            choose_earliest(&mut first, Some(&self.terminal));
        }
        first
    }

    fn generation(&self, state: &mut DomainState) -> Result<u64, CpuError> {
        let generation = state.next_generation;
        state.next_generation = generation
            .checked_add(1)
            .ok_or(CpuError::Overflow("generation"))?;
        Ok(generation)
    }

    fn scope_in(&self, state: &DomainState, id: CpuScopeId) -> Result<Arc<ScopeInner>, CpuError> {
        if id.domain != self.identity {
            return Err(CpuError::Foreign);
        }
        state
            .scopes
            .iter()
            .find(|slot| slot.generation == id.generation)
            .and_then(|slot| slot.scope.upgrade())
            .ok_or(CpuError::Closed)
    }

    pub fn open_scope(self: &Arc<Self>, parent: Option<CpuScopeId>) -> Result<CpuScope, CpuError> {
        loop {
            // Declare pins before the gate so error unwinding releases the gate
            // before dropping any ancestor or allocation ownership.
            let parent_scope;
            let logical_storage;
            let physical_storage;
            let mut state = lock(&self.state);
            if let Some(failure) = self.terminal_failure(&state) {
                return Err(CpuError::Failed(failure));
            }
            parent_scope = parent.map(|id| self.scope_in(&state, id)).transpose()?;
            if parent_scope
                .as_ref()
                .is_some_and(|scope| scope.is_cancelled())
            {
                return Err(CpuError::Cancelled);
            }
            let index = state
                .scopes
                .iter()
                .position(|slot| slot.scope.strong_count() == 0)
                .ok_or(CpuError::Quota("scopes"))?;
            if state.scopes[index]._physical_storage.is_some() {
                let retired = std::mem::replace(&mut state.scopes[index], ScopeSlot::empty());
                drop(state);
                drop(parent_scope);
                drop(retired);
                continue;
            }
            let generation = self.generation(&mut state)?;
            logical_storage = self.accounting.reserve(
                &self.wake,
                Resources {
                    scopes: 1,
                    ..Resources::default()
                },
            )?;
            physical_storage = Arc::new(self.accounting.reserve(
                &self.wake,
                metadata(
                    size_of::<ScopeInner>() + ARC_HEADER + size_of::<Reservation>() + ARC_HEADER,
                ),
            )?);
            let scope = Arc::new(ScopeInner {
                domain: Arc::clone(self),
                id: CpuScopeId {
                    domain: self.identity,
                    generation,
                },
                parent: parent_scope,
                cancelled: AtomicBool::new(false),
                _physical_storage: Arc::clone(&physical_storage),
                _storage: logical_storage,
            });
            state.scopes[index] = ScopeSlot {
                generation,
                scope: Arc::downgrade(&scope),
                _physical_storage: Some(physical_storage),
            };
            return Ok(CpuScope { inner: scope });
        }
    }

    pub fn new_context(
        self: &Arc<Self>,
        scope: Option<CpuScopeId>,
    ) -> Result<CpuContext, CpuError> {
        let scope_pin;
        let mut state = lock(&self.state);
        if let Some(failure) = self.terminal_failure(&state) {
            return Err(CpuError::Failed(failure));
        }
        scope_pin = scope.map(|id| self.scope_in(&state, id)).transpose()?;
        if scope_pin.as_ref().is_some_and(|scope| scope.is_cancelled()) {
            return Err(CpuError::Cancelled);
        }
        // Reuse requires completed ContextInner::drop, not a zero Arc count:
        // Arc reaches zero before Drop can acquire this gate. An unhandled
        // retired error remains an obligation until observation.
        let index = state
            .contexts
            .iter()
            .position(|slot| {
                !slot.active
                    && slot
                        .failure
                        .as_ref()
                        .is_none_or(|failure| !failure.is_unhandled())
            })
            .ok_or(CpuError::Quota("contexts"))?;
        let generation = self.generation(&mut state)?;
        let storage = self
            .accounting
            .reserve(&self.wake, metadata(size_of::<ContextInner>() + ARC_HEADER))?;
        let failure_storage = self
            .accounting
            .reserve(&self.wake, metadata(size_of::<FailureData>() + ARC_HEADER))?;
        let status_storage = self.accounting.reserve(
            &self.wake,
            metadata(size_of::<FailureStatus>() + ARC_HEADER),
        )?;
        let status = Arc::new(FailureStatus {
            observed: AtomicBool::new(false),
            _storage: Some(status_storage),
        });
        let failure_data = Arc::new(FailureData {
            domain: self.identity,
            origin: OnceLock::from(CpuContextId {
                domain: self.identity,
                generation,
            }),
            ticket: AtomicU64::new(0),
            payload: OnceLock::new(),
            nonsuppressible: AtomicBool::new(false),
            _storage: Some(failure_storage),
        });
        let context = Arc::new(ContextInner {
            domain: Arc::clone(self),
            generation,
            slot: index,
            scope: scope_pin,
            status,
            failure_data,
            _storage: storage,
        });
        state.contexts[index] = ContextSlot {
            generation,
            active: true,
            failure: None,
        };
        Ok(CpuContext { inner: context })
    }

    fn exhausted(&self, context: &CpuContext) -> Failure {
        let mut state = lock(&self.state);
        self.activate_terminal(&mut state, context.id());
        if state.contexts[context.inner.slot].failure.is_none() {
            state.contexts[context.inner.slot].failure = Some(self.terminal.clone());
        }
        self.cancelled.store(true, Ordering::Release);
        drop(state);
        self.wake.notify();
        self.terminal.clone()
    }

    fn activate_terminal(&self, state: &mut DomainState, origin: CpuContextId) {
        if !state.terminal_active {
            if self.terminal.data.origin.set(origin).is_err() {
                std::process::abort();
            }
            let ticket = state.next_ticket;
            state.next_ticket = ticket.saturating_add(1);
            self.terminal.data.ticket.store(ticket, Ordering::Release);
            state.terminal_active = true;
        }
    }

    fn publish(&self, prepared: PreparedFailure) -> Failure {
        let PreparedFailure {
            context,
            diagnostic,
            site,
            kind,
            storage,
        } = prepared;
        let mut state = lock(&self.state);
        let old = state.contexts[context.inner.slot].failure.clone();
        let terminal_kind = matches!(
            kind,
            FailureKind::Domain | FailureKind::Writer | FailureKind::Cleanup
        );
        if !terminal_kind && let Some(failure) = old.as_ref() {
            return failure.clone();
        }
        let existing = match kind {
            FailureKind::Domain => state.domain_failure.as_ref(),
            FailureKind::Writer => state.writer_failure.as_ref(),
            FailureKind::Cleanup => state.cleanup_failure.as_ref(),
            _ => None,
        };
        if let Some(failure) = existing.cloned() {
            if old.is_none() {
                state.contexts[context.inner.slot].failure = Some(failure.clone());
            }
            drop(state);
            self.wake.notify();
            return failure;
        }
        let failure = match state.next_ticket.checked_add(1) {
            Some(next) => {
                let ticket = state.next_ticket;
                state.next_ticket = next;
                let shell = match kind {
                    FailureKind::Domain => self.domain_shell.clone(),
                    FailureKind::Writer => self.writer_shell.clone(),
                    FailureKind::Cleanup => self.cleanup_shell.clone(),
                    _ => Failure {
                        data: Arc::clone(&context.inner.failure_data),
                        status: Arc::clone(&context.inner.status),
                    },
                };
                if shell.data.origin.get().is_none() && shell.data.origin.set(context.id()).is_err()
                {
                    std::process::abort();
                }
                if shell
                    .data
                    .payload
                    .set(FailurePayload {
                        diagnostic,
                        site,
                        kind,
                        _storage: Some(storage),
                    })
                    .is_err()
                {
                    std::process::abort();
                }
                shell.data.ticket.store(ticket, Ordering::Release);
                shell
            }
            None => {
                self.activate_terminal(&mut state, context.id());
                self.terminal.clone()
            }
        };
        if old.is_none() {
            state.contexts[context.inner.slot].failure = Some(failure.clone());
        }
        match kind {
            FailureKind::Domain => state.domain_failure = Some(failure.clone()),
            FailureKind::Writer => state.writer_failure = Some(failure.clone()),
            FailureKind::Cleanup => state.cleanup_failure = Some(failure.clone()),
            _ if context.inner.scope.is_none() => {
                failure.data.nonsuppressible.store(true, Ordering::Release);
                choose_earliest(&mut state.domain_failure, Some(&failure));
            }
            _ => {}
        }
        if failure.is_nonsuppressible() {
            self.cancelled.store(true, Ordering::Release);
        } else if let Some(scope) = &context.inner.scope {
            scope.cancelled.store(true, Ordering::Release);
        }
        drop(state);
        self.wake.notify();
        failure
    }

    /// Observe this receiving context's ordinary failure occurrence. An already
    /// propagated occurrence in another context keeps its own unhandled state.
    pub fn observe(&self, failure: &Failure) -> Result<(), CpuError> {
        if failure.data.domain != self.identity {
            return Err(CpuError::Foreign);
        }
        let retired = {
            let mut state = lock(&self.state);
            if failure.is_nonsuppressible() {
                return Err(CpuError::Failed(failure.clone()));
            }
            failure.status.observed.store(true, Ordering::Release);
            let mut retired = None;
            for slot in &mut state.contexts {
                if !slot.active
                    && slot
                        .failure
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(&current.status, &failure.status))
                {
                    retired = slot.failure.take();
                    break;
                }
            }
            retired
        };
        drop(retired);
        self.wake.notify();
        Ok(())
    }

    pub fn propagate(&self, context: &CpuContext, failure: &Failure) -> Result<Failure, CpuError> {
        if context.inner.domain.identity != self.identity || failure.data.domain != self.identity {
            return Err(CpuError::Foreign);
        }
        let mut state = lock(&self.state);
        let slot = &mut state.contexts[context.inner.slot];
        let propagated = match &slot.failure {
            Some(first) => first.clone(),
            None => {
                let propagated = Failure {
                    data: Arc::clone(&failure.data),
                    status: Arc::clone(&context.inner.status),
                };
                slot.failure = Some(propagated.clone());
                propagated
            }
        };
        propagated.status.observed.store(false, Ordering::Release);
        if context.inner.scope.is_none() || propagated.is_nonsuppressible() {
            propagated
                .data
                .nonsuppressible
                .store(true, Ordering::Release);
            choose_earliest(&mut state.domain_failure, Some(&propagated));
            self.cancelled.store(true, Ordering::Release);
        } else if let Some(scope) = &context.inner.scope {
            scope.cancelled.store(true, Ordering::Release);
        }
        drop(state);
        self.wake.notify();
        Ok(propagated)
    }

    /// Promote an unsafe failed-inout/uncertain-state boundary without minting
    /// a replacement ticket, diagnostic, or source site.
    pub fn escalate(&self, failure: &Failure) -> Result<Failure, CpuError> {
        if failure.data.domain != self.identity {
            return Err(CpuError::Foreign);
        }
        let mut state = lock(&self.state);
        failure.data.nonsuppressible.store(true, Ordering::Release);
        choose_earliest(&mut state.domain_failure, Some(failure));
        self.cancelled.store(true, Ordering::Release);
        drop(state);
        self.wake.notify();
        Ok(failure.clone())
    }

    pub fn primary_failure(&self) -> Option<Failure> {
        let state = lock(&self.state);
        let mut first = self.terminal_failure(&state);
        for slot in &state.contexts {
            if let Some(failure) = &slot.failure
                && failure.is_unhandled()
            {
                choose_earliest(&mut first, Some(failure));
            }
        }
        first
    }
}

fn choose_earliest(first: &mut Option<Failure>, candidate: Option<&Failure>) {
    if let Some(candidate) = candidate
        && first
            .as_ref()
            .is_none_or(|current| candidate.ticket() < current.ticket())
    {
        *first = Some(candidate.clone());
    }
}

fn failure_shell(domain: u64, nonsuppressible: bool) -> Failure {
    Failure {
        data: Arc::new(FailureData {
            domain,
            origin: OnceLock::new(),
            ticket: AtomicU64::new(0),
            payload: OnceLock::new(),
            nonsuppressible: AtomicBool::new(nonsuppressible),
            _storage: None,
        }),
        status: Arc::new(FailureStatus {
            observed: AtomicBool::new(false),
            _storage: None,
        }),
    }
}

#[cfg(test)]
#[path = "cpu_domain_tests.rs"]
mod tests;
