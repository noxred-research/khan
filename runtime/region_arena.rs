//! Single-threaded region arena and arena-to-heap promotion (P003-T02, K005-AC02).
//!
//! Proposed host component; it does not enable Khan source regions or an erased ABI.
//! A [`Region`] owns initialized values in chunked bump storage. Every value is
//! destroyed at most once, in reverse registration order, when the region is reset
//! or dropped. A loan of region storage is an ordinary Rust borrow of the region, so
//! it cannot outlive the region, survive `reset`, or be moved out by the borrow
//! checker. The only ways to erase that bound are the audited capabilities listed
//! in `docs/spec/region-arenas.md`. Promotion copies a value out of a region into
//! ordinary owned storage and requires a `'static` result.
//!
//! Safe allocation admits two kinds of value and nothing else:
//! * `alloc`/`try_alloc` accept any `'static` value, with or without drop glue. Such a
//!   value cannot hold a loan of the region, so its destructor can never observe
//!   storage that was already destroyed.
//! * `alloc_pod`/`try_alloc_pod` accept a value with no drop glue that may borrow the
//!   region (including cycles through `Cell`), because nothing runs when it dies.
//!
//! Anything else (a destructor that borrows the region) needs the explicit
//! `BorrowingDestructor` capability.

use super::{AtomicShared, AtomicWeak, LocalShared, LocalWeak, terminate};
use std::alloc::{Layout, alloc, dealloc};
use std::cell::{Cell, RefCell, UnsafeCell};
use std::fmt;
use std::marker::PhantomData;
use std::mem::{ManuallyDrop, needs_drop};
use std::ptr::{self, NonNull};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_REGION: AtomicU64 = AtomicU64::new(1);

/// Smallest alignment of any chunk; larger requests allocate a larger-aligned chunk.
const CHUNK_ALIGN: usize = 16;

/// Deterministic region ceilings. Every ceiling is checked before storage is
/// acquired or a value is moved in; a refused allocation returns the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegionLimits {
    /// Total bytes of chunk storage the region may hold.
    pub max_bytes: usize,
    /// Live registered or pod objects, including zero-sized ones.
    pub max_objects: usize,
    /// Preferred size of a new chunk (a larger value gets a chunk of its own size).
    pub chunk_bytes: usize,
    /// Retained audit records; a capability use beyond this is refused.
    pub max_audit_records: usize,
}

impl Default for RegionLimits {
    fn default() -> Self {
        Self {
            max_bytes: 64 * 1024 * 1024,
            max_objects: 1 << 20,
            chunk_bytes: 4096,
            max_audit_records: 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionError {
    /// Zero ceiling, or a chunk preference that no chunk layout can satisfy.
    InvalidLimits,
    ObjectQuota,
    ByteQuota,
    /// The host allocator refused storage, or a size/layout computation overflowed.
    Allocation,
    /// A destructor is running; the region admits no new storage or capability.
    Destroying,
    /// The audit log is full. The capability use was refused, not performed unaudited.
    AuditQuota,
    /// The address is not inside this region's storage, or the loan belongs to another region.
    ForeignLoan,
    /// The loan was issued before the latest `reset`.
    StaleLoan,
    /// A zero-sized value has no storage address to identify.
    ZeroSized,
}

/// A refused allocation returns the incoming value untouched; no destructor ran.
#[derive(Debug)]
pub struct Rejected<T> {
    pub error: RegionError,
    pub value: T,
}

/// The unsafe or lifetime-erasing operations. See the specification table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    /// Convert a loan into a lifetime-free [`RawLoan`].
    RawEscape,
    /// Resolve a [`RawLoan`] back into a reference (unsafe).
    RawResolve,
    /// Mark uninitialized region storage as an initialized value (unsafe).
    UninitStorage,
    /// Register a destructor that borrows the region (unsafe).
    BorrowingDestructor,
}

/// One attempt to use a capability. Attempts are recorded before they act, so a
/// refused or failing use is still visible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditRecord {
    /// Region-local, strictly increasing from zero, never reset.
    pub sequence: u64,
    pub region: u64,
    pub generation: u64,
    pub capability: Capability,
    /// Caller-supplied static call-site label.
    pub site: &'static str,
}

/// Synchronous observer of capability attempts.
pub type AuditHook = Box<dyn Fn(&AuditRecord)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Open,
    Destroying,
}

struct Chunk {
    base: NonNull<u8>,
    layout: Layout,
    used: usize,
}

struct DropEntry {
    ptr: *mut u8,
    drop: unsafe fn(*mut u8),
}

struct Inner {
    chunks: Vec<Chunk>,
    drops: Vec<DropEntry>,
    /// Drop-list slots promised to uninitialized slots: `drops.len() + pending <= capacity`.
    pending: usize,
    chunk_total: usize,
    objects: usize,
    audit: Vec<AuditRecord>,
}

struct AbortOnUnwind;
impl Drop for AbortOnUnwind {
    fn drop(&mut self) {
        terminate(b"region arena: destructor-failure\n")
    }
}

unsafe fn drop_erased<T>(ptr: *mut u8) {
    unsafe { ptr::drop_in_place(ptr.cast::<T>()) }
}

/// Chunked bump region. Not `Send` and not `Sync`: its values may be thread-confined.
pub struct Region {
    id: u64,
    generation: Cell<u64>,
    state: Cell<State>,
    sequence: Cell<u64>,
    limits: RegionLimits,
    inner: UnsafeCell<Inner>,
    hook: RefCell<Option<AuditHook>>,
    local: PhantomData<Rc<()>>,
}

impl fmt::Debug for Region {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Region")
            .field("id", &self.id)
            .field("generation", &self.generation.get())
            .field("objects", &self.objects())
            .field("bytes", &self.bytes())
            .finish()
    }
}

impl Default for Region {
    fn default() -> Self {
        Self::new()
    }
}

// Region allocation hands out `&mut T` from `&self` by design: each call yields a
// distinct, never-reused storage cell, and `reset` needs `&mut self`.
#[allow(clippy::mut_from_ref)]
impl Region {
    pub fn new() -> Self {
        Self::with_limits(RegionLimits::default()).expect("default region limits are valid")
    }

    pub fn with_limits(limits: RegionLimits) -> Result<Self, RegionError> {
        if limits.max_bytes == 0 || limits.chunk_bytes == 0 || limits.max_objects == 0 {
            return Err(RegionError::InvalidLimits);
        }
        Ok(Self {
            id: NEXT_REGION.fetch_add(1, Ordering::Relaxed),
            generation: Cell::new(0),
            state: Cell::new(State::Open),
            sequence: Cell::new(0),
            limits,
            inner: UnsafeCell::new(Inner {
                chunks: Vec::new(),
                drops: Vec::new(),
                pending: 0,
                chunk_total: 0,
                objects: 0,
                audit: Vec::new(),
            }),
            hook: RefCell::new(None),
            local: PhantomData,
        })
    }

    /// Process-unique identity, never reused by another region.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Incremented by every `reset`; loans of an earlier generation are stale.
    pub fn generation(&self) -> u64 {
        self.generation.get()
    }

    pub fn objects(&self) -> usize {
        unsafe { (*self.inner.get()).objects }
    }

    /// Bytes of chunk storage currently held (the quantity `max_bytes` bounds).
    pub fn bytes(&self) -> usize {
        unsafe { (*self.inner.get()).chunk_total }
    }

    /// Values with destructors currently registered.
    pub fn registered(&self) -> usize {
        unsafe { (*self.inner.get()).drops.len() }
    }

    /// Place `value`, destroying it at reset or drop. Refusal returns the value.
    pub fn try_alloc<T: 'static>(&self, value: T) -> Result<&mut T, Rejected<T>> {
        self.place(value, needs_drop::<T>())
    }

    /// Terminal on refusal: the value is forgotten, never destroyed, and the process
    /// aborts with a diagnostic (the SH-19 allocation-trap policy).
    pub fn alloc<T: 'static>(&self, value: T) -> &mut T {
        self.try_alloc(value).unwrap_or_else(refused)
    }

    /// Place a value with no drop glue that may borrow this region. A type that
    /// needs drop is a compile-time error: its destructor could observe storage
    /// already destroyed.
    pub fn try_alloc_pod<'r, T: 'r>(&'r self, value: T) -> Result<&'r mut T, Rejected<T>> {
        const {
            assert!(
                !needs_drop::<T>(),
                "alloc_pod requires a type without drop glue"
            )
        };
        self.place(value, false)
    }

    pub fn alloc_pod<'r, T: 'r>(&'r self, value: T) -> &'r mut T {
        self.try_alloc_pod(value).unwrap_or_else(refused)
    }

    /// Reserve storage for a later in-place initialization. The slot reserves its
    /// destructor-list entry now, so `UninitSlot::write` cannot fail.
    pub fn alloc_uninit<T: 'static>(&self) -> Result<UninitSlot<'_, T>, RegionError> {
        let ptr = self.reserve::<T>(true, true)?;
        Ok(UninitSlot { region: self, ptr })
    }

    /// Capability `BorrowingDestructor`. Place a value whose destructor may borrow
    /// the region.
    ///
    /// # Safety
    /// `T`'s destructor must not read or write any region value allocated *after*
    /// `T` (those are destroyed first), nor any storage after the region frees it,
    /// nor re-enter this region. A panicking destructor aborts.
    pub unsafe fn alloc_borrowing<'r, T: 'r>(
        &'r self,
        value: T,
        site: &'static str,
    ) -> Result<&'r mut T, Rejected<T>> {
        if let Err(error) = self.audit(Capability::BorrowingDestructor, site) {
            return Err(Rejected { error, value });
        }
        self.place(value, needs_drop::<T>())
    }

    fn place<T>(&self, value: T, register: bool) -> Result<&mut T, Rejected<T>> {
        match self.reserve::<T>(register, false) {
            Ok(ptr) => {
                // Storage and the list slot were reserved above; nothing below can
                // fail or run user code before the value is registered.
                unsafe {
                    ptr.as_ptr().write(value);
                    if register {
                        self.register(ptr.as_ptr().cast(), drop_erased::<T>);
                    }
                    Ok(&mut *ptr.as_ptr())
                }
            }
            Err(error) => Err(Rejected { error, value }),
        }
    }

    /// Check state and quotas, then reserve storage for one `T` (and one list slot).
    /// `pending` promises the list slot to a later `register` instead of using it now.
    fn reserve<T>(&self, register: bool, pending: bool) -> Result<NonNull<T>, RegionError> {
        if self.state.get() != State::Open {
            return Err(RegionError::Destroying);
        }
        // No user code runs while this exclusive access is live; the region is !Sync.
        let inner = unsafe { &mut *self.inner.get() };
        if inner.objects >= self.limits.max_objects {
            return Err(RegionError::ObjectQuota);
        }
        if register || pending {
            let need = inner
                .pending
                .checked_add(1)
                .ok_or(RegionError::Allocation)?;
            inner
                .drops
                .try_reserve(need)
                .map_err(|_| RegionError::Allocation)?;
        }
        let layout = Layout::new::<T>();
        let ptr = if layout.size() == 0 {
            NonNull::<T>::dangling()
        } else {
            self.bump(inner, layout)?.cast::<T>()
        };
        inner.objects += 1;
        if pending {
            inner.pending += 1;
        }
        Ok(ptr)
    }

    fn bump(&self, inner: &mut Inner, layout: Layout) -> Result<NonNull<u8>, RegionError> {
        if let Some(chunk) = inner.chunks.last_mut() {
            let address = chunk.base.as_ptr().addr();
            let start = chunk
                .used
                .checked_add(address)
                .ok_or(RegionError::Allocation)?;
            let padding = start.wrapping_neg() & (layout.align() - 1);
            if let Some(offset) = chunk.used.checked_add(padding)
                && let Some(end) = offset.checked_add(layout.size())
                && end <= chunk.layout.size()
            {
                chunk.used = end;
                // In-bounds by the check above, derived from the chunk's own allocation.
                return Ok(unsafe { NonNull::new_unchecked(chunk.base.as_ptr().add(offset)) });
            }
        }
        let remaining = self.limits.max_bytes - inner.chunk_total;
        if layout.size() > remaining {
            return Err(RegionError::ByteQuota);
        }
        let size = self.limits.chunk_bytes.min(remaining).max(layout.size());
        let chunk_layout = Layout::from_size_align(size, layout.align().max(CHUNK_ALIGN))
            .map_err(|_| RegionError::Allocation)?;
        inner
            .chunks
            .try_reserve(1)
            .map_err(|_| RegionError::Allocation)?;
        // Nonzero size: a zero-sized request never reaches the allocator.
        let raw = unsafe { alloc(chunk_layout) };
        let base = NonNull::new(raw).ok_or(RegionError::Allocation)?;
        inner.chunk_total += size;
        inner.chunks.push(Chunk {
            base,
            layout: chunk_layout,
            used: layout.size(),
        });
        Ok(base)
    }

    /// Append a destructor entry whose slot was reserved by `reserve`.
    ///
    /// # Safety
    /// `ptr` addresses an initialized value that `drop` destroys exactly once.
    unsafe fn register(&self, ptr: *mut u8, drop: unsafe fn(*mut u8)) {
        let inner = unsafe { &mut *self.inner.get() };
        debug_assert!(inner.drops.len() < inner.drops.capacity());
        inner.drops.push(DropEntry { ptr, drop });
    }

    /// Destroy every registered value in reverse registration order.
    fn destroy_values(&self) {
        self.state.set(State::Destroying);
        loop {
            // The exclusive access ends before the destructor runs.
            let entry = unsafe { (*self.inner.get()).drops.pop() };
            let Some(entry) = entry else { break };
            // Any unwind aborts before the next destructor or storage release.
            let guard = AbortOnUnwind;
            unsafe { (entry.drop)(entry.ptr) };
            std::mem::forget(guard);
        }
    }

    /// Destroy all values in reverse order, release all chunks but the first and
    /// reuse the region. `&mut self` proves no loan is live; `RawLoan`s of the old
    /// generation become stale.
    pub fn reset(&mut self) {
        self.destroy_values();
        let inner = self.inner.get_mut();
        inner.pending = 0;
        inner.objects = 0;
        for chunk in inner.chunks.drain(1..) {
            unsafe { dealloc(chunk.base.as_ptr(), chunk.layout) };
        }
        inner.chunk_total = 0;
        if let Some(first) = inner.chunks.first_mut() {
            first.used = 0;
            inner.chunk_total = first.layout.size();
        }
        self.generation.set(self.generation.get() + 1);
        self.state.set(State::Open);
    }

    fn audit(&self, capability: Capability, site: &'static str) -> Result<(), RegionError> {
        if self.state.get() != State::Open {
            return Err(RegionError::Destroying);
        }
        let sequence = self.sequence.get();
        let record = AuditRecord {
            sequence,
            region: self.id,
            generation: self.generation.get(),
            capability,
            site,
        };
        {
            let inner = unsafe { &mut *self.inner.get() };
            if inner.audit.len() >= self.limits.max_audit_records {
                return Err(RegionError::AuditQuota);
            }
            inner
                .audit
                .try_reserve(1)
                .map_err(|_| RegionError::Allocation)?;
            inner.audit.push(record.clone());
        }
        self.sequence.set(sequence + 1);
        // The record is retained before the hook runs. No region access is live here.
        if let Some(hook) = &*self.hook.borrow() {
            hook(&record);
        }
        Ok(())
    }

    /// Every capability attempt so far, oldest first.
    pub fn audit_log(&self) -> Vec<AuditRecord> {
        unsafe { (*self.inner.get()).audit.clone() }
    }

    /// Install or clear the synchronous audit hook. It runs after the record is
    /// retained and before the capability acts; it must not call this method.
    pub fn set_audit_hook(&self, hook: Option<AuditHook>) {
        *self.hook.borrow_mut() = hook;
    }

    /// Capability `RawEscape`: erase the region bound from a loan of this region.
    /// Performing it is safe; it is audited because it defeats escape rejection.
    pub fn escape_raw<T>(&self, loan: &T, site: &'static str) -> Result<RawLoan<T>, RegionError> {
        self.audit(Capability::RawEscape, site)?;
        if size_of::<T>() == 0 {
            return Err(RegionError::ZeroSized);
        }
        let inner = unsafe { &*self.inner.get() };
        let address = ptr::from_ref(loan).addr();
        for chunk in &inner.chunks {
            let start = chunk.base.as_ptr().addr();
            if address >= start && address - start + size_of::<T>() <= chunk.used {
                // Derived from the chunk allocation itself, not from the shared borrow.
                let ptr = unsafe { chunk.base.as_ptr().add(address - start) }.cast::<T>();
                return Ok(RawLoan {
                    ptr: unsafe { NonNull::new_unchecked(ptr) },
                    region: self.id,
                    generation: self.generation.get(),
                    local: PhantomData,
                });
            }
        }
        Err(RegionError::ForeignLoan)
    }

    /// Capability `RawResolve`. Identity and generation are checked at run time.
    ///
    /// # Safety
    /// `raw` must come from `escape_raw::<T>` of a live `T` in this region, and no
    /// `&mut` to that value may be live or used while the returned reference is.
    pub unsafe fn resolve<'r, T>(
        &'r self,
        raw: RawLoan<T>,
        site: &'static str,
    ) -> Result<&'r T, RegionError> {
        self.audit(Capability::RawResolve, site)?;
        if raw.region != self.id {
            return Err(RegionError::ForeignLoan);
        }
        if raw.generation != self.generation.get() {
            return Err(RegionError::StaleLoan);
        }
        Ok(unsafe { &*raw.ptr.as_ptr() })
    }
}

fn refused<T, R>(rejected: Rejected<T>) -> R {
    // Preserve the abort-before-user-destruction rule: no destructor runs.
    std::mem::forget(rejected.value);
    match rejected.error {
        RegionError::ObjectQuota | RegionError::ByteQuota => {
            terminate(b"region arena: quota-exhausted\n")
        }
        _ => terminate(b"region arena: allocation-failure\n"),
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        self.destroy_values();
        for chunk in self.inner.get_mut().chunks.drain(..) {
            unsafe { dealloc(chunk.base.as_ptr(), chunk.layout) };
        }
    }
}

/// Reserved storage for one `T` whose destructor entry is already reserved.
/// Dropping an unused slot releases only the reservation; no value is destroyed.
#[must_use]
pub struct UninitSlot<'r, T: 'static> {
    region: &'r Region,
    ptr: NonNull<T>,
}

impl<'r, T: 'static> UninitSlot<'r, T> {
    /// Safe initialization; registers the value exactly as `Region::alloc` would,
    /// at this moment in the destruction order.
    pub fn write(self, value: T) -> &'r mut T {
        let this = ManuallyDrop::new(self);
        unsafe {
            this.ptr.as_ptr().write(value);
            this.finish()
        }
    }

    /// Address for in-place initialization by foreign or unsafe code.
    pub fn as_mut_ptr(&mut self) -> *mut T {
        self.ptr.as_ptr()
    }

    /// Capability `UninitStorage`. Register the slot's value without writing it.
    ///
    /// # Safety
    /// The storage behind `as_mut_ptr` holds a fully initialized, valid `T`.
    pub unsafe fn assume_init(self, site: &'static str) -> Result<&'r mut T, RegionError> {
        // An audit refusal leaves the slot unused and releases its reservation.
        self.region.audit(Capability::UninitStorage, site)?;
        let this = ManuallyDrop::new(self);
        Ok(unsafe { this.finish() })
    }

    /// # Safety
    /// The slot's value is initialized and its reservation is consumed here.
    unsafe fn finish(&self) -> &'r mut T {
        let inner = unsafe { &mut *self.region.inner.get() };
        inner.pending -= 1;
        if needs_drop::<T>() {
            unsafe {
                self.region
                    .register(self.ptr.as_ptr().cast(), drop_erased::<T>)
            };
        }
        unsafe { &mut *self.ptr.as_ptr() }
    }
}

impl<T: 'static> Drop for UninitSlot<'_, T> {
    fn drop(&mut self) {
        unsafe { (*self.region.inner.get()).pending -= 1 };
    }
}

/// Lifetime-free address of a region value. It grants no access by itself; only
/// `Region::resolve` of the issuing region and generation turns it back into a
/// reference. Not `Send`.
pub struct RawLoan<T> {
    ptr: NonNull<T>,
    region: u64,
    generation: u64,
    local: PhantomData<Rc<T>>,
}
impl<T> Clone for RawLoan<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for RawLoan<T> {}
impl<T> fmt::Debug for RawLoan<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawLoan")
            .field("region", &self.region)
            .field("generation", &self.generation)
            .finish()
    }
}

/// Deep structural copy that owns all of its storage and borrows nothing.
///
/// `'static` is the escape check: a value holding a loan of a region cannot be
/// promoted, so a promoted copy never depends on the region. An implementation
/// must produce a value equal to `self`, share no mutable storage with it, retain
/// (never steal) any shared handle it contains, and not recurse without bound.
/// Dropping the original, or the region, never affects the copy.
pub trait Promote: Sized + 'static {
    fn promote(&self) -> Self;
}

/// Copy a region value into ordinary storage. The original stays valid and owned by
/// the region.
pub fn promote<T: Promote>(loan: &T) -> T {
    loan.promote()
}

pub fn promote_boxed<T: Promote>(loan: &T) -> Box<T> {
    Box::new(loan.promote())
}

pub fn promote_shared<T: Promote>(loan: &T) -> LocalShared<T> {
    LocalShared::new(loan.promote())
}

pub fn promote_atomic<T: Promote + Send + Sync>(loan: &T) -> AtomicShared<T> {
    AtomicShared::new(loan.promote())
}

macro_rules! promote_copy {
    ($($ty:ty),*) => {$(
        impl Promote for $ty {
            fn promote(&self) -> Self {
                *self
            }
        }
    )*};
}
promote_copy!(
    (),
    bool,
    char,
    i8,
    i16,
    i32,
    i64,
    i128,
    isize,
    u8,
    u16,
    u32,
    u64,
    u128,
    usize,
    f32,
    f64
);

impl Promote for String {
    fn promote(&self) -> Self {
        self.as_str().to_owned()
    }
}
impl<T: Promote> Promote for Vec<T> {
    fn promote(&self) -> Self {
        self.iter().map(Promote::promote).collect()
    }
}
impl<T: Promote> Promote for Box<T> {
    fn promote(&self) -> Self {
        Box::new((**self).promote())
    }
}
impl<T: Promote> Promote for Option<T> {
    fn promote(&self) -> Self {
        self.as_ref().map(Promote::promote)
    }
}
impl<T: Promote, const N: usize> Promote for [T; N] {
    fn promote(&self) -> Self {
        std::array::from_fn(|index| self[index].promote())
    }
}
macro_rules! promote_tuple {
    ($(($($name:ident $index:tt),+)),*) => {$(
        impl<$($name: Promote),+> Promote for ($($name,)+) {
            fn promote(&self) -> Self {
                ($(self.$index.promote(),)+)
            }
        }
    )*};
}
promote_tuple!((A 0), (A 0, B 1), (A 0, B 1, C 2), (A 0, B 1, C 2, D 3));

/// Promotion of a shared handle retains it: the copy names the same payload and
/// keeps it alive after the region is gone.
impl<T: 'static> Promote for LocalShared<T> {
    fn promote(&self) -> Self {
        self.retain()
    }
}
impl<T: 'static> Promote for LocalWeak<T> {
    fn promote(&self) -> Self {
        self.retain()
    }
}
impl<T: 'static> Promote for AtomicShared<T> {
    fn promote(&self) -> Self {
        self.retain()
    }
}
impl<T: 'static> Promote for AtomicWeak<T> {
    fn promote(&self) -> Self {
        self.retain()
    }
}

#[cfg(test)]
#[path = "region_arena_tests.rs"]
mod tests;
