//! Native primitive owning storage and affine range leases.
//!
//! Moves preserve actual allocations. Leases contain only native backing and
//! checked permission records, never evaluator views or local count machinery.
//! This host component does not admit source CPU tasks, aggregate/family
//! carriers, a compiler type authority, or the proposed native worker ABI.

use crate::cpu_domain::{CpuDomain, CpuError, Reservation, Resources};
use std::fmt;
use std::mem::size_of;
use std::ops::{Deref, Range};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

#[path = "cpu_storage_buffers.rs"]
mod buffers;
#[path = "cpu_storage_cells.rs"]
mod cells;
#[path = "cpu_storage_octets.rs"]
mod octets;
pub(crate) use buffers::CpuBufferPin;
pub use buffers::{CpuBuffer, CpuBufferLease};
pub(crate) use cells::CpuAtomicPin;
pub use cells::{CpuAtomicCell, CpuAtomicCellLease, CpuCellError, CpuThreadAtomicCell};
pub use octets::{CpuBytes, CpuBytesLease, CpuText, CpuTextLease};
pub(crate) use octets::{CpuBytesPin, CpuTextPin};

/// Nonreused allocation-generation identity. It grants no access by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CpuRootId(u64);

/// Permission on an absolute half-open native storage range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuPermission {
    Read,
    Write,
}

/// A failed consuming operation returns its original input unchanged.
#[derive(Debug)]
pub struct Rejected<T> {
    pub error: CpuError,
    pub input: T,
}

// Every physical pin keeps the charge alongside the allocation. In particular,
// no naked Arc or Weak escapes this wrapper and leaves accounting behind.
pub(crate) struct Charged<T> {
    value: Arc<T>,
    _charge: Arc<Reservation>,
}

// The final native pin may drain a recursive value before releasing its debit.
// Value storage drops before accounting, even after its original Arc is freed.
pub(crate) struct ChargedRetired<T> {
    value: T,
    _charge: Arc<Reservation>,
}

impl<T> ChargedRetired<T> {
    pub(crate) fn get_mut(&mut self) -> &mut T {
        &mut self.value
    }

    /// Release this wrapper's debit; the returned value retains its own accounting.
    pub(crate) fn into_inner(self) -> T {
        self.value
    }
}

impl<T> Clone for Charged<T> {
    fn clone(&self) -> Self {
        Self {
            value: Arc::clone(&self.value),
            _charge: Arc::clone(&self._charge),
        }
    }
}

impl<T> Deref for Charged<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T: fmt::Debug> fmt::Debug for Charged<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.value.fmt(f)
    }
}

impl<T> Charged<T> {
    pub(crate) fn into_retired(self) -> Option<ChargedRetired<T>> {
        let Self { value, _charge } = self;
        Arc::into_inner(value).map(|value| ChargedRetired { value, _charge })
    }

    /// Recover unique storage without losing a shared pin or its paired debit.
    pub(crate) fn try_into_retired(self) -> Result<ChargedRetired<T>, Self> {
        let Self { value, _charge } = self;
        match Arc::try_unwrap(value) {
            Ok(value) => Ok(ChargedRetired { value, _charge }),
            Err(value) => Err(Self { value, _charge }),
        }
    }

    pub(crate) fn new(
        domain: &Arc<CpuDomain>,
        value: T,
        resources: Resources,
    ) -> Result<Self, Rejected<T>> {
        Self::new_with_inline_payload(domain, value, resources, 0)
    }

    pub(crate) fn new_with_inline_payload(
        domain: &Arc<CpuDomain>,
        value: T,
        mut resources: Resources,
        inline_payload_bytes: usize,
    ) -> Result<Self, Rejected<T>> {
        let Some(payload_bytes) = resources.payload_bytes.checked_add(inline_payload_bytes) else {
            return Err(Rejected {
                error: CpuError::Overflow("native inline payload"),
                input: value,
            });
        };
        resources.payload_bytes = payload_bytes;
        Self::new_with_precharged_inline_payload(domain, value, resources, inline_payload_bytes)
    }

    // An owning root may already debit inline scalar bytes. Exclude those bytes
    // from backing metadata without charging the same payload a second time.
    pub(crate) fn new_with_precharged_inline_payload(
        domain: &Arc<CpuDomain>,
        value: T,
        mut resources: Resources,
        inline_payload_bytes: usize,
    ) -> Result<Self, Rejected<T>> {
        if inline_payload_bytes > size_of::<T>() {
            return Err(Rejected {
                error: CpuError::Invalid("inline native payload size"),
                input: value,
            });
        }
        // Count words and alignment belong to both physical Arc allocations.
        // A one-byte AtomicBool still occupies an aligned native allocation.
        let overhead = size_of::<(usize, usize, T)>()
            .checked_add(size_of::<(usize, usize, Reservation)>())
            .and_then(|n| n.checked_sub(inline_payload_bytes));
        let Some(bytes) = overhead.and_then(|n| resources.metadata_bytes.checked_add(n)) else {
            return Err(Rejected {
                error: CpuError::Overflow("native storage metadata"),
                input: value,
            });
        };
        resources.metadata_bytes = bytes;
        match domain.reserve(resources) {
            Ok(reservation) => Ok(Self {
                value: Arc::new(value),
                _charge: Arc::new(reservation),
            }),
            Err(error) => Err(Rejected {
                error,
                input: value,
            }),
        }
    }
}

static NEXT_ROOT: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub(crate) struct RootCore(Charged<RootRecord>);

struct RootRecord {
    domain: Arc<CpuDomain>,
    id: CpuRootId,
    state: RwLock<RootState>,
}

struct RootState {
    extent: usize,
    next_generation: u64,
    slots: Vec<Option<Loan>>,
    _storage: Option<StorageCharge>,
}

struct StorageCharge {
    _base: Reservation,
    _extra: Option<Reservation>,
}

// Declared outside the root gate. Empty retired storage and all tentative or
// retired reservations must release only after that gate has unlocked.
#[derive(Default)]
struct SlotStaging {
    slots: Vec<Option<Loan>>,
    charge: Option<StorageCharge>,
    retired: Option<StorageCharge>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LoanKey {
    slot: usize,
    generation: u64,
}

// Data loans protect the projected value. Stability loans pin an ancestor slot
// without excluding disjoint descendants which use different terminal roots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoanKind {
    Data,
    Stability,
}

struct Loan {
    generation: u64,
    range: Range<usize>,
    permission: CpuPermission,
    kind: LoanKind,
    parent: Option<LoanKey>,
    children: usize,
    live: bool,
    _reservation: Reservation,
}

/// A gate for one leaf operation, never a guest reference or public guard.
pub(crate) struct RootAccess<'a> {
    state: AccessState<'a>,
}

enum AccessState<'a> {
    Read {
        _guard: RwLockReadGuard<'a, RootState>,
    },
    Write(RwLockWriteGuard<'a, RootState>),
}

impl RootAccess<'_> {
    pub(crate) fn set_extent(&mut self, extent: usize) {
        let AccessState::Write(state) = &mut self.state else {
            panic!("native reshape requires exclusive owner gate");
        };
        state.extent = extent;
    }
}

/// Affine loan authority. The primitive-specific lease separately pins backing.
pub(crate) struct CoreLease {
    root: RootCore,
    key: LoanKey,
    range: Range<usize>,
    permission: CpuPermission,
    kind: LoanKind,
}

impl fmt::Debug for RootCore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("RootCore").field(&self.id()).finish()
    }
}

impl fmt::Debug for CoreLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CoreLease")
            .field("root", &self.root.id())
            .field("key", &self.key)
            .field("range", &self.range)
            .field("permission", &self.permission)
            .finish()
    }
}

// Validation is read-only until all checks and debits succeed. Batch small
// debits so a deep ancestry walk remains bounded without a mutex per edge.
struct ValidationWork<'a> {
    domain: &'a Arc<CpuDomain>,
    pending: u64,
}

impl<'a> ValidationWork<'a> {
    fn new(domain: &'a Arc<CpuDomain>) -> Self {
        Self { domain, pending: 0 }
    }
    fn step(&mut self) -> Result<(), CpuError> {
        self.pending += 1;
        if self.pending == 256 {
            self.finish()?;
        }
        Ok(())
    }
    fn finish(&mut self) -> Result<(), CpuError> {
        let pending = std::mem::take(&mut self.pending);
        if pending != 0 {
            self.domain.debit_work(pending)?;
        }
        Ok(())
    }
}

fn bounds(range: &Range<usize>, extent: usize) -> Result<(), CpuError> {
    if range.start > range.end || range.end > extent {
        Err(CpuError::Invalid("native storage range"))
    } else {
        Ok(())
    }
}

fn overlaps(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < a.end && b.start < b.end && a.start < b.end && b.start < a.end
}

fn allows(held: CpuPermission, requested: CpuPermission) -> bool {
    held == CpuPermission::Write || requested == CpuPermission::Read
}

impl RootState {
    fn loan(&self, key: LoanKey) -> Option<&Loan> {
        self.slots
            .get(key.slot)
            .and_then(Option::as_ref)
            .filter(|loan| loan.generation == key.generation)
    }

    fn loan_mut(&mut self, key: LoanKey) -> Option<&mut Loan> {
        self.slots
            .get_mut(key.slot)
            .and_then(Option::as_mut)
            .filter(|loan| loan.generation == key.generation)
    }

    fn is_ancestor(
        &self,
        ancestor: LoanKey,
        mut descendant: LoanKey,
        work: &mut ValidationWork<'_>,
    ) -> Result<bool, CpuError> {
        while let Some(parent) = self.loan(descendant).and_then(|loan| loan.parent) {
            work.step()?;
            if parent == ancestor {
                return Ok(true);
            }
            // Generations strictly increase at delegation, ruling out cycles.
            if parent.generation >= descendant.generation {
                return Err(CpuError::Invalid("native loan ancestry"));
            }
            descendant = parent;
        }
        Ok(false)
    }

    fn validate_access(
        &self,
        authority: Option<LoanKey>,
        permission: CpuPermission,
        range: &Range<usize>,
        kind: LoanKind,
        work: &mut ValidationWork<'_>,
    ) -> Result<(), CpuError> {
        work.step()?;
        bounds(range, self.extent)?;
        if let Some(key) = authority {
            let own = self
                .loan(key)
                .filter(|loan| loan.live)
                .ok_or(CpuError::Closed)?;
            if range.start < own.range.start
                || range.end > own.range.end
                || !allows(own.permission, permission)
            {
                return Err(CpuError::Invalid("native loan permission"));
            }
        }
        for (slot, loan) in self.slots.iter().enumerate() {
            work.step()?;
            let Some(loan) = loan else { continue };
            if !loan.live || !overlaps(range, &loan.range) {
                continue;
            }
            if kind == LoanKind::Stability && loan.kind == LoanKind::Stability {
                continue;
            }
            let other = LoanKey {
                slot,
                generation: loan.generation,
            };
            if authority == Some(other)
                || (permission == CpuPermission::Read && loan.permission == CpuPermission::Read)
            {
                continue;
            }
            if let Some(own) = authority
                && self.is_ancestor(other, own, work)?
            {
                continue;
            }
            return Err(CpuError::Invalid("overlapping native loan"));
        }
        Ok(())
    }

    fn prepare_slot(
        &mut self,
        domain: &Arc<CpuDomain>,
        staging: &mut SlotStaging,
    ) -> Result<usize, CpuError> {
        if let Some(index) = self.slots.iter().position(Option::is_none) {
            return Ok(index);
        }
        if self.slots.len() == self.slots.capacity() {
            let ceiling = domain.limits().loans;
            let capacity = self.slots.capacity().saturating_mul(2).max(4).min(ceiling);
            if capacity <= self.slots.len() {
                return Err(CpuError::Quota("native loan slots"));
            }
            let bytes = capacity
                .checked_mul(size_of::<Option<Loan>>())
                .ok_or(CpuError::Overflow("native loan storage"))?;
            staging.charge = Some(StorageCharge {
                _base: domain.reserve(Resources {
                    metadata_bytes: bytes,
                    ..Resources::default()
                })?,
                _extra: None,
            });
            staging
                .slots
                .try_reserve_exact(capacity)
                .map_err(|_| CpuError::Quota("native loan allocation"))?;
            let extra_bytes = staging
                .slots
                .capacity()
                .checked_sub(capacity)
                .and_then(|n| n.checked_mul(size_of::<Option<Loan>>()))
                .ok_or(CpuError::Overflow("native loan capacity"))?;
            if extra_bytes != 0 {
                staging
                    .charge
                    .as_mut()
                    .unwrap_or_else(|| std::process::abort())
                    ._extra = Some(domain.reserve(Resources {
                    metadata_bytes: extra_bytes,
                    ..Resources::default()
                })?);
            }
            staging.slots.append(&mut self.slots);
            std::mem::swap(&mut self.slots, &mut staging.slots);
            staging.retired = self._storage.replace(
                staging
                    .charge
                    .take()
                    .unwrap_or_else(|| std::process::abort()),
            );
        }
        self.slots.push(None);
        Ok(self.slots.len() - 1)
    }
}

impl RootCore {
    pub(crate) fn new(domain: &Arc<CpuDomain>, extent: usize) -> Result<Self, CpuError> {
        Self::new_with_payload(domain, extent, 0)
    }

    pub(crate) fn new_with_payload(
        domain: &Arc<CpuDomain>,
        extent: usize,
        payload_bytes: usize,
    ) -> Result<Self, CpuError> {
        domain.debit_work(1)?;
        let id = NEXT_ROOT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| CpuError::Overflow("native root generation"))?;
        Charged::new(
            domain,
            RootRecord {
                domain: Arc::clone(domain),
                id: CpuRootId(id),
                state: RwLock::new(RootState {
                    extent,
                    next_generation: 1,
                    slots: Vec::new(),
                    _storage: None,
                }),
            },
            Resources {
                roots: 1,
                payload_bytes,
                ..Resources::default()
            },
        )
        .map(Self)
        .map_err(|rejected| rejected.error)
    }

    pub(crate) fn id(&self) -> CpuRootId {
        self.0.id
    }
    pub(crate) fn domain(&self) -> &Arc<CpuDomain> {
        &self.0.domain
    }

    fn read(&self) -> Result<RwLockReadGuard<'_, RootState>, CpuError> {
        self.0
            .state
            .read()
            .map_err(|_| CpuError::Invalid("poisoned native root"))
    }

    fn write(&self) -> Result<RwLockWriteGuard<'_, RootState>, CpuError> {
        self.0
            .state
            .write()
            .map_err(|_| CpuError::Invalid("poisoned native root"))
    }

    fn access(
        &self,
        authority: Option<LoanKey>,
        permission: CpuPermission,
        range: Range<usize>,
    ) -> Result<RootAccess<'_>, CpuError> {
        self.access_kind(authority, permission, range, LoanKind::Data)
    }

    fn access_kind(
        &self,
        authority: Option<LoanKey>,
        permission: CpuPermission,
        range: Range<usize>,
        kind: LoanKind,
    ) -> Result<RootAccess<'_>, CpuError> {
        let state = self.read()?;
        let mut work = ValidationWork::new(self.domain());
        let result = state.validate_access(authority, permission, &range, kind, &mut work);
        work.finish()?;
        result?;
        Ok(RootAccess {
            state: AccessState::Read { _guard: state },
        })
    }

    pub(crate) fn owner_access(
        &self,
        permission: CpuPermission,
        range: Range<usize>,
    ) -> Result<RootAccess<'_>, CpuError> {
        self.access(None, permission, range)
    }

    pub(crate) fn owner_exclusive(&self) -> Result<RootAccess<'_>, CpuError> {
        let state = self.write()?;
        self.domain().debit_work(
            u64::try_from(state.slots.len())
                .map_err(|_| CpuError::Overflow("native loan scan"))?
                .saturating_add(1),
        )?;
        if state.slots.iter().any(Option::is_some) {
            return Err(CpuError::Invalid("native root has live leases"));
        }
        Ok(RootAccess {
            state: AccessState::Write(state),
        })
    }

    pub(crate) fn lease(
        &self,
        permission: CpuPermission,
        range: Range<usize>,
    ) -> Result<CoreLease, CpuError> {
        self.prepare_lease(None, permission, range, LoanKind::Data)
    }

    pub(crate) fn project(
        &self,
        permission: CpuPermission,
        range: Range<usize>,
        kind: LoanKind,
    ) -> Result<CoreLease, CpuError> {
        self.prepare_lease(None, permission, range, kind)
    }

    fn prepare_lease(
        &self,
        parent: Option<LoanKey>,
        permission: CpuPermission,
        range: Range<usize>,
        kind: LoanKind,
    ) -> Result<CoreLease, CpuError> {
        // Declare before the root gate: rejection unlocks before refund/wake.
        let mut staging = SlotStaging::default();
        let reservation = self.domain().reserve(Resources {
            loans: 1,
            ..Resources::default()
        })?;
        let mut state = self.write()?;
        let mut work = ValidationWork::new(self.domain());
        let result = state.validate_access(parent, permission, &range, kind, &mut work);
        work.finish()?;
        result?;
        let generation = state.next_generation;
        let next_generation = generation
            .checked_add(1)
            .ok_or(CpuError::Overflow("native loan generation"))?;
        if let Some(key) = parent {
            state
                .loan(key)
                .ok_or(CpuError::Closed)?
                .children
                .checked_add(1)
                .ok_or(CpuError::Overflow("native loan children"))?;
        }
        let slot = state.prepare_slot(self.domain(), &mut staging)?;
        if let Some(key) = parent {
            state.loan_mut(key).ok_or(CpuError::Closed)?.children += 1;
        }
        state.next_generation = next_generation;
        state.slots[slot] = Some(Loan {
            generation,
            range: range.clone(),
            permission,
            kind,
            parent,
            children: 0,
            live: true,
            _reservation: reservation,
        });
        Ok(CoreLease {
            root: self.clone(),
            key: LoanKey { slot, generation },
            range,
            permission,
            kind,
        })
    }
}

impl CoreLease {
    pub(crate) fn root_id(&self) -> CpuRootId {
        self.root.id()
    }
    pub(crate) fn range(&self) -> Range<usize> {
        self.range.clone()
    }
    pub(crate) fn permission(&self) -> CpuPermission {
        self.permission
    }
    pub(crate) fn kind(&self) -> LoanKind {
        self.kind
    }

    pub(crate) fn projection_access(
        &self,
        permission: CpuPermission,
        range: Range<usize>,
    ) -> Result<RootAccess<'_>, CpuError> {
        self.root
            .access_kind(Some(self.key), permission, range, self.kind)
    }

    pub(crate) fn project(
        &self,
        permission: CpuPermission,
        range: Range<usize>,
        kind: LoanKind,
    ) -> Result<Self, CpuError> {
        self.root
            .prepare_lease(Some(self.key), permission, range, kind)
    }

    pub(crate) fn access(
        &self,
        permission: CpuPermission,
        range: Range<usize>,
    ) -> Result<RootAccess<'_>, CpuError> {
        self.root.access(Some(self.key), permission, range)
    }
    pub(crate) fn reborrow(
        &self,
        permission: CpuPermission,
        range: Range<usize>,
    ) -> Result<Self, CpuError> {
        self.root
            .prepare_lease(Some(self.key), permission, range, LoanKind::Data)
    }
}

#[cfg(test)]
thread_local! {
    // Deterministic scheduling of the unlocked mark/sweep boundary. The hook
    // changes no state or result and cannot affect another test's thread.
    static RETIRE_AFTER_MARK: std::cell::Cell<Option<Arc<std::sync::Barrier>>> =
        const { std::cell::Cell::new(None) };
}

impl Drop for CoreLease {
    fn drop(&mut self) {
        {
            let mut state = self
                .root
                .0
                .state
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(loan) = state.loan_mut(self.key) else {
                std::process::abort()
            };
            loan.live = false;
        }
        #[cfg(test)]
        RETIRE_AFTER_MARK.with(|pause| {
            if let Some(barrier) = pause.take() {
                barrier.wait();
                barrier.wait();
            }
        });
        let mut key = Some(self.key);
        while let Some(current) = key {
            let retired = {
                let mut state = self
                    .root
                    .0
                    .state
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let Some(loan) = state.loan(current) else {
                    // Another unlocked sweep can retire this exact generation
                    // first. Never touch a replacement occupying its old slot.
                    break;
                };
                if loan.live || loan.children != 0 {
                    break;
                }
                let retired = state.slots[current.slot]
                    .take()
                    .unwrap_or_else(|| std::process::abort());
                if let Some(parent) = retired.parent {
                    let Some(ancestor) = state.loan_mut(parent) else {
                        std::process::abort()
                    };
                    ancestor.children = ancestor
                        .children
                        .checked_sub(1)
                        .unwrap_or_else(|| std::process::abort());
                }
                retired
            };
            key = retired.parent;
            // Refund and wake only after releasing the root gate. Parent chains
            // retire iteratively, with no allocation or recursive Arc teardown.
            drop(retired);
        }
    }
}

#[cfg(test)]
#[path = "cpu_storage_tests.rs"]
mod tests;
