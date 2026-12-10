//! Affine, process-local shared ownership runtime component.
//!
//! This Rust API does not enable Khan source shared/weak constructors or an erased ABI.
//! Handles have explicit `retain`, no `Clone`/`Copy`, and only immutable payload access.
//! Publication of atomic handles requires external synchronization. Count orderings
//! protect lifetime, not arbitrary payload mutation. See docs/spec/shared-runtime.md.

use std::alloc::{Layout, alloc, dealloc};
use std::cell::{Cell, UnsafeCell};
use std::io::Write;
use std::marker::PhantomData;
use std::mem::{ManuallyDrop, align_of, size_of};
use std::ptr::{self, NonNull};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(not(any(target_pointer_width = "32", target_pointer_width = "64")))]
compile_error!("shared runtime requires 32-bit or 64-bit counts");
#[cfg(not(target_has_atomic = "ptr"))]
compile_error!("atomic shared runtime requires coherent pointer-width CPU atomics");

/// Production ceiling includes the single implicit weak obligation.
pub const COUNT_LIMIT: usize = usize::MAX >> 1;
pub const COUNT_BITS: u32 = usize::BITS;

#[cold]
fn terminate(message: &'static [u8]) -> ! {
    // Best-effort static diagnostic; failure still terminates without unwinding.
    let _ = std::io::stderr().write_all(message);
    std::process::abort()
}

fn overflow() -> ! {
    terminate(b"shared ownership: reference-count-overflow\n")
}

struct AbortOnUnwind;
impl Drop for AbortOnUnwind {
    fn drop(&mut self) {
        terminate(b"shared ownership: destructor-failure\n")
    }
}

struct Block<C, T> {
    strong: C,
    weak: C,
    payload: UnsafeCell<ManuallyDrop<T>>,
    #[cfg(test)]
    limit: usize,
    #[cfg(test)]
    probe: Option<std::sync::Arc<TestProbe>>,
}

impl<C, T> Block<C, T> {
    fn limit(&self) -> usize {
        #[cfg(test)]
        {
            self.limit
        }
        #[cfg(not(test))]
        {
            COUNT_LIMIT
        }
    }

    fn payload_ptr(&self) -> *mut T {
        self.payload.get().cast::<T>()
    }
}

fn block_layout<C, T>() -> Layout {
    Layout::from_size_align(size_of::<Block<C, T>>(), align_of::<Block<C, T>>())
        .unwrap_or_else(|_| terminate(b"shared ownership: allocation-failure (layout)\n"))
}

fn try_allocate<C, T>(value: T, strong: C, weak: C) -> Result<NonNull<Block<C, T>>, T> {
    let layout = block_layout::<C, T>();
    // The header is nonempty, even for a zero-sized payload. No owner escapes
    // before this infallible initialization; no user callback runs in between.
    let raw = unsafe { alloc(layout) }.cast::<Block<C, T>>();
    let Some(pointer) = NonNull::new(raw) else {
        return Err(value);
    };
    unsafe {
        pointer.as_ptr().write(Block {
            strong,
            weak,
            payload: UnsafeCell::new(ManuallyDrop::new(value)),
            #[cfg(test)]
            limit: COUNT_LIMIT,
            #[cfg(test)]
            probe: None,
        });
    }
    Ok(pointer)
}

fn allocate<C, T>(value: T, strong: C, weak: C) -> NonNull<Block<C, T>> {
    match try_allocate(value, strong, weak) {
        Ok(pointer) => pointer,
        Err(value) => {
            // Preserve the infallible host API's abort-before-user-destruction rule.
            std::mem::forget(value);
            terminate(b"shared ownership: allocation-failure\n")
        }
    }
}

// Caller owns the final weak transition, after payload destruction/extraction.
unsafe fn free_block<C, T>(pointer: NonNull<Block<C, T>>) {
    #[cfg(test)]
    if let Some(probe) = unsafe { &pointer.as_ref().probe } {
        probe.frees.fetch_add(1, Ordering::Relaxed);
    }
    // ManuallyDrop prevents a second payload destructor. Drop test metadata only.
    unsafe {
        ptr::drop_in_place(pointer.as_ptr());
        dealloc(pointer.as_ptr().cast(), block_layout::<C, T>());
    }
}

unsafe fn destroy_payload<C, T>(pointer: NonNull<Block<C, T>>) {
    // Any unwind aborts before returning to caller cleanup or releasing the
    // implicit weak. No catch-and-resume or destructor retry is possible.
    let guard = AbortOnUnwind;
    unsafe {
        ptr::drop_in_place(pointer.as_ref().payload_ptr());
    }
    std::mem::forget(guard);
}

fn local_increment(counter: &Cell<usize>, limit: usize) {
    let current = counter.get();
    if current == 0 {
        terminate(b"shared ownership: invalid zero-count increment\n");
    }
    if current >= limit {
        overflow();
    }
    counter.set(current + 1);
}

/// Thread-confined affine strong owner. Its payload may be borrowed, never mutated.
#[must_use]
pub struct LocalShared<T> {
    pointer: NonNull<Block<Cell<usize>, T>>,
    // Rc is a zero-sized locality marker, not the ownership implementation.
    local: PhantomData<Rc<T>>,
}

/// Thread-confined affine weak obligation, including typed allocation-free empties.
#[must_use]
pub struct LocalWeak<T> {
    pointer: Option<NonNull<Block<Cell<usize>, T>>>,
    local: PhantomData<Rc<T>>,
}

impl<T> LocalShared<T> {
    pub fn new(value: T) -> Self {
        Self {
            pointer: allocate(value, Cell::new(1), Cell::new(1)),
            local: PhantomData,
        }
    }

    pub(crate) fn allocation_size() -> usize {
        block_layout::<Cell<usize>, T>().size()
    }

    pub(crate) fn try_new(value: T) -> Result<Self, T> {
        try_allocate(value, Cell::new(1), Cell::new(1)).map(|pointer| Self {
            pointer,
            local: PhantomData,
        })
    }

    /// Initialize an unpublished allocation. The closure cannot observe the
    /// handle, and unwind drops the initialized payload through the normal owner.
    pub(crate) fn try_new_initialized(
        value: T,
        initialize: impl FnOnce(&mut T),
    ) -> Result<Self, T> {
        let owner = Self::try_new(value)?;
        // No handle, weak reference, or payload reference has been published.
        initialize(unsafe { &mut *owner.pointer.as_ref().payload_ptr() });
        Ok(owner)
    }

    /// Consumes one strong obligation, retaining the implicit weak on final release.
    /// The returned guard has exclusive payload access because strong zero is terminal.
    pub(crate) fn retire(self) -> Option<LocalRetired<T>> {
        let this = ManuallyDrop::new(self);
        let block = unsafe { this.pointer.as_ref() };
        let old = block.strong.get();
        block.strong.set(old - 1);
        (old == 1).then(|| LocalRetired {
            pointer: this.pointer,
            local: PhantomData,
        })
    }

    /// The returned reference borrows this exact strong obligation.
    pub fn payload(&self) -> &T {
        unsafe { &*self.pointer.as_ref().payload_ptr() }
    }

    pub fn retain(&self) -> Self {
        let block = unsafe { self.pointer.as_ref() };
        local_increment(&block.strong, block.limit());
        Self {
            pointer: self.pointer,
            local: PhantomData,
        }
    }

    pub fn downgrade(&self) -> LocalWeak<T> {
        let block = unsafe { self.pointer.as_ref() };
        local_increment(&block.weak, block.limit());
        LocalWeak {
            pointer: Some(self.pointer),
            local: PhantomData,
        }
    }

    /// Failure returns this exact handle, without releasing or retaining it.
    pub fn try_unwrap(self) -> Result<T, Self> {
        let pointer = self.pointer;
        let block = unsafe { pointer.as_ref() };
        if block.strong.get() != 1 {
            return Err(self);
        }
        block.strong.set(0);
        let this = ManuallyDrop::new(self);
        let value = unsafe { block.payload_ptr().read() };
        unsafe {
            local_release_weak(this.pointer);
        }
        Ok(value)
    }

    pub fn release(self) {
        drop(self);
    }
}

impl<T> LocalWeak<T> {
    pub fn empty() -> Self {
        Self {
            pointer: None,
            local: PhantomData,
        }
    }

    pub fn retain(&self) -> Self {
        if let Some(pointer) = self.pointer {
            let block = unsafe { pointer.as_ref() };
            local_increment(&block.weak, block.limit());
        }
        Self {
            pointer: self.pointer,
            local: PhantomData,
        }
    }

    pub fn upgrade(&self) -> Option<LocalShared<T>> {
        let pointer = self.pointer?;
        let block = unsafe { pointer.as_ref() };
        if block.strong.get() == 0 {
            return None;
        }
        local_increment(&block.strong, block.limit());
        Some(LocalShared {
            pointer,
            local: PhantomData,
        })
    }

    pub fn release(self) {
        drop(self);
    }
}

unsafe fn local_release_weak<T>(pointer: NonNull<Block<Cell<usize>, T>>) {
    let block = unsafe { pointer.as_ref() };
    let old = block.weak.get();
    block.weak.set(old - 1);
    if old == 1 {
        unsafe {
            free_block(pointer);
        }
    }
}

impl<T> Drop for LocalShared<T> {
    fn drop(&mut self) {
        let block = unsafe { self.pointer.as_ref() };
        let old = block.strong.get();
        block.strong.set(old - 1);
        if old == 1 {
            unsafe {
                destroy_payload(self.pointer);
                local_release_weak(self.pointer);
            }
        }
    }
}

impl<T> Drop for LocalWeak<T> {
    fn drop(&mut self) {
        if let Some(pointer) = self.pointer {
            unsafe {
                local_release_weak(pointer);
            }
        }
    }
}

/// Affine strong owner with checked CPU atomic lifetime accounting.
#[must_use]
pub struct AtomicShared<T> {
    pointer: NonNull<Block<AtomicUsize, T>>,
    payload_type: PhantomData<T>,
}

/// Affine atomic weak obligation. Even empty/dead weak types require both
/// payload Send and Sync before they can cross or be shared across threads.
#[must_use]
pub struct AtomicWeak<T> {
    pointer: Option<NonNull<Block<AtomicUsize, T>>>,
    payload_type: PhantomData<T>,
}

// Both bounds are necessary: upgrade/extraction/final destruction can run on
// another thread. NonNull suppresses automatic Send/Sync for all other T.
unsafe impl<T: Send + Sync> Send for AtomicShared<T> {}
unsafe impl<T: Send + Sync> Sync for AtomicShared<T> {}
unsafe impl<T: Send + Sync> Send for AtomicWeak<T> {}
unsafe impl<T: Send + Sync> Sync for AtomicWeak<T> {}

fn atomic_increment(counter: &AtomicUsize, limit: usize, success: Ordering, upgrade: bool) -> bool {
    let mut current = counter.load(Ordering::Relaxed);
    loop {
        if current == 0 {
            if upgrade {
                return false;
            }
            terminate(b"shared ownership: invalid zero-count increment\n");
        }
        if current >= limit {
            overflow();
        }
        match counter.compare_exchange_weak(current, current + 1, success, Ordering::Relaxed) {
            Ok(_) => return true,
            Err(observed) => current = observed,
        }
    }
}

impl<T> AtomicShared<T> {
    pub fn new(value: T) -> Self {
        Self {
            pointer: allocate(value, AtomicUsize::new(1), AtomicUsize::new(1)),
            payload_type: PhantomData,
        }
    }

    pub(crate) fn allocation_size() -> usize {
        block_layout::<AtomicUsize, T>().size()
    }

    pub(crate) fn try_new(value: T) -> Result<Self, T> {
        try_allocate(value, AtomicUsize::new(1), AtomicUsize::new(1)).map(|pointer| Self {
            pointer,
            payload_type: PhantomData,
        })
    }

    /// Like the local constructor, initialization precedes handle publication.
    /// Pointer-width atomics do not change the unpublished allocation invariant.
    pub(crate) fn try_new_initialized(
        value: T,
        initialize: impl FnOnce(&mut T),
    ) -> Result<Self, T> {
        let owner = Self::try_new(value)?;
        initialize(unsafe { &mut *owner.pointer.as_ref().payload_ptr() });
        Ok(owner)
    }

    /// Like ordinary final release, but defers destruction and implicit weak release.
    pub(crate) fn retire(self) -> Option<AtomicRetired<T>> {
        let this = ManuallyDrop::new(self);
        let block = unsafe { this.pointer.as_ref() };
        if block.strong.fetch_sub(1, Ordering::Release) != 1 {
            return None;
        }
        block.strong.load(Ordering::Acquire);
        Some(AtomicRetired {
            pointer: this.pointer,
            payload_type: PhantomData,
        })
    }

    pub fn payload(&self) -> &T {
        unsafe { &*self.pointer.as_ref().payload_ptr() }
    }

    pub fn retain(&self) -> Self {
        let block = unsafe { self.pointer.as_ref() };
        atomic_increment(&block.strong, block.limit(), Ordering::Relaxed, false);
        Self {
            pointer: self.pointer,
            payload_type: PhantomData,
        }
    }

    pub fn downgrade(&self) -> AtomicWeak<T> {
        let block = unsafe { self.pointer.as_ref() };
        atomic_increment(&block.weak, block.limit(), Ordering::Relaxed, false);
        AtomicWeak {
            pointer: Some(self.pointer),
            payload_type: PhantomData,
        }
    }

    pub fn try_unwrap(self) -> Result<T, Self> {
        let pointer = self.pointer;
        let block = unsafe { pointer.as_ref() };
        if block
            .strong
            .compare_exchange(1, 0, Ordering::AcqRel, Ordering::Relaxed)
            .is_err()
        {
            return Err(self);
        }
        let this = ManuallyDrop::new(self);
        let value = unsafe { block.payload_ptr().read() };
        unsafe {
            atomic_release_weak(this.pointer);
        }
        Ok(value)
    }

    pub fn release(self) {
        drop(self);
    }
}

impl<T> AtomicWeak<T> {
    pub fn empty() -> Self {
        Self {
            pointer: None,
            payload_type: PhantomData,
        }
    }

    pub fn retain(&self) -> Self {
        if let Some(pointer) = self.pointer {
            let block = unsafe { pointer.as_ref() };
            atomic_increment(&block.weak, block.limit(), Ordering::Relaxed, false);
        }
        Self {
            pointer: self.pointer,
            payload_type: PhantomData,
        }
    }

    pub fn upgrade(&self) -> Option<AtomicShared<T>> {
        let pointer = self.pointer?;
        let block = unsafe { pointer.as_ref() };
        if !atomic_increment(&block.strong, block.limit(), Ordering::Acquire, true) {
            return None;
        }
        Some(AtomicShared {
            pointer,
            payload_type: PhantomData,
        })
    }

    pub fn release(self) {
        drop(self);
    }
}

unsafe fn atomic_release_weak<T>(pointer: NonNull<Block<AtomicUsize, T>>) {
    let block = unsafe { pointer.as_ref() };
    if block.weak.fetch_sub(1, Ordering::Release) == 1 {
        // Read our terminal zero from the release sequence before freeing.
        // Acquire loads also expose this synchronization to race detectors.
        block.weak.load(Ordering::Acquire);
        unsafe {
            free_block(pointer);
        }
    }
}

impl<T> Drop for AtomicShared<T> {
    fn drop(&mut self) {
        let block = unsafe { self.pointer.as_ref() };
        if block.strong.fetch_sub(1, Ordering::Release) == 1 {
            // The implicit weak keeps this counter alive through payload teardown.
            // This load acquires all releases in the terminal strong sequence.
            block.strong.load(Ordering::Acquire);
            unsafe {
                destroy_payload(self.pointer);
                atomic_release_weak(self.pointer);
            }
        }
    }
}

impl<T> Drop for AtomicWeak<T> {
    fn drop(&mut self) {
        if let Some(pointer) = self.pointer {
            unsafe {
                atomic_release_weak(pointer);
            }
        }
    }
}

/// Exclusive final-release continuation. No payload reference can outlive its borrow.
/// Dropping the guard destroys the payload before discharging its implicit weak.
pub(crate) struct LocalRetired<T> {
    pointer: NonNull<Block<Cell<usize>, T>>,
    local: PhantomData<Rc<T>>,
}

impl<T> LocalRetired<T> {
    pub(crate) fn payload_mut(&mut self) -> &mut T {
        // Strong zero is terminal; the guard owns the sole payload destruction right.
        unsafe { &mut *self.pointer.as_ref().payload_ptr() }
    }
}

impl<T> Drop for LocalRetired<T> {
    fn drop(&mut self) {
        unsafe {
            destroy_payload(self.pointer);
            local_release_weak(self.pointer);
        }
    }
}

pub(crate) struct AtomicRetired<T> {
    pointer: NonNull<Block<AtomicUsize, T>>,
    payload_type: PhantomData<T>,
}

// A retired guard owns T exclusively, like Box<T>; no descriptor authorizes transfer.
// Sync also requires T: Sync because a shared guard can expose a shared payload borrow.
unsafe impl<T: Send + Sync> Send for AtomicRetired<T> {}
unsafe impl<T: Send + Sync> Sync for AtomicRetired<T> {}

impl<T> AtomicRetired<T> {
    pub(crate) fn payload_mut(&mut self) -> &mut T {
        unsafe { &mut *self.pointer.as_ref().payload_ptr() }
    }
}

impl<T> Drop for AtomicRetired<T> {
    fn drop(&mut self) {
        unsafe {
            destroy_payload(self.pointer);
            atomic_release_weak(self.pointer);
        }
    }
}

/// Region arenas and arena-to-heap promotion. See docs/spec/region-arenas.md.
#[path = "region_arena.rs"]
pub mod region;

#[cfg(test)]
struct TestProbe {
    frees: AtomicUsize,
}

#[cfg(test)]
#[path = "shared_ownership_tests.rs"]
mod tests;
