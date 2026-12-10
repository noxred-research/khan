use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::cell::UnsafeCell;
use std::mem::{align_of, size_of};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Mutex, RwLock};
use std::thread::ThreadId;

type Result<T, E = i32> = std::result::Result<T, E>;
const NONE: u32 = u32::MAX;
const COUNT_LIMIT: usize = isize::MAX as usize;
const LIVE: u8 = 1;
const RETIRING: u8 = 2;
const EXTRACTING: u8 = 3;
const DESTROYED: u8 = 4;
const EXTRACTED: u8 = 5;
const QUARANTINED: u8 = 6;

#[repr(C, align(8))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Handle {
    pub slot: u32,
    pub type_row: u32,
    pub generation: u64,
    pub issuer: u32,
    pub family: u8,
    pub strength: u8,
    pub reserved: [u8; 2],
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Span {
    pub data: *mut u8,
    pub bytes: u64,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Limits {
    pub max_slots: u64,
    pub max_owned_bytes: u64,
    pub max_metadata_bytes: u64,
    pub max_work: u64,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Action {
    pub opcode: u32,
    pub expected_row: u32,
    pub handle: Handle,
    pub octet: i64,
    pub octet_kind: u32,
    pub reserved: u32,
}
const _: () = {
    assert!(size_of::<Handle>() == 24 && align_of::<Handle>() == 8);
    assert!(std::mem::offset_of!(Handle, slot) == 0);
    assert!(std::mem::offset_of!(Handle, type_row) == 4);
    assert!(std::mem::offset_of!(Handle, generation) == 8);
    assert!(std::mem::offset_of!(Handle, issuer) == 16);
    assert!(std::mem::offset_of!(Handle, family) == 20);
    assert!(std::mem::offset_of!(Handle, strength) == 21);
    assert!(std::mem::offset_of!(Handle, reserved) == 22);
    assert!(size_of::<Action>() == 48 && align_of::<Action>() == 8);
    assert!(size_of::<AtomicUsize>() == size_of::<usize>());
};
/// Destructively transfer one authenticated target row without retain/rekey.
///
/// # Safety
/// Source and destination must be live, disjoint, row-sized/aligned allocations;
/// source is initialized and destination has no owner. State has the row's
/// reserved extent/alignment. The callback matches this exact immutable row,
/// never unwinds, allocates, calls failure wrappers or re-enters the runtime.
pub type Move = unsafe extern "C" fn(u32, *mut u8, *mut u8, *mut u8) -> i32;
/// Initialize an actual target outcome arm, publishing its tag last.
///
/// # Safety
/// The authenticated outcome row determines all sizes/alignment. Destination and
/// state are exclusive, live, preflighted storage; tag 0/1 selects only its
/// initialized source. Present/StillShared receives a live strong identity;
/// Extracted receives exclusively claimed payload storage. No other pointer is
/// dereferenced, including zero-state sentinel pointers. Move callback rules apply.
pub type Outcome = unsafe extern "C" fn(u32, u32, *const Handle, *mut u8, *mut u8, *mut u8) -> i32;
/// Advance an allocation-free closed-layout cleanup cursor by one action.
///
/// # Safety
/// Payload is live row storage; only the active arm may be read. Frame is its
/// reserved, initialized, exclusively driven continuation and action is writable
/// `Action` storage. The row-bound callback does not mutate payload, recurse into
/// shared children, allocate, unwind, re-enter or invoke exported failure wrappers.
pub type DropStep = unsafe extern "C" fn(u32, *mut u8, *mut u8, *mut Action) -> i32;
#[repr(C)]
pub struct Row {
    pub size: u64,
    pub align: u64,
    pub state_size: u64,
    pub state_align: u64,
    pub frame_size: u64,
    pub frame_align: u64,
    pub kind: u32,
    pub group: u32,
    pub move_value: Option<Move>,
    pub write_outcome: Option<Outcome>,
    pub drop_step: Option<DropStep>,
    pub identity: *const u8,
    pub identity_bytes: u64,
}
#[repr(C)]
pub struct Group {
    pub payload_row: u32,
    pub strong_row: u32,
    pub weak_row: u32,
    pub upgrade_row: u32,
    pub unwrap_row: u32,
    pub family: u32,
}
#[repr(C)]
pub struct Artifact {
    pub version: u32,
    pub pointer_bits: u32,
    pub little_endian: u32,
    pub atomic_bits: u32,
    pub target_triple: *const u8,
    pub target_triple_bytes: u64,
    pub data_layout: *const u8,
    pub data_layout_bytes: u64,
    pub identity: *const u8,
    pub identity_bytes: u64,
    pub rows: *const Row,
    pub row_count: u64,
    pub groups: *const Group,
    pub group_count: u64,
    pub runtime_version: u64,
    pub allocator_version: u64,
    pub failure_version: u64,
}

// One allocator and one stop domain per linked runtime, not per artifact.
static ISSUER: Mutex<u32> = Mutex::new(0);
static STOP: RwLock<()> = RwLock::new(());
static STOPPING: AtomicBool = AtomicBool::new(false);
static POISON: AtomicBool = AtomicBool::new(false);
struct InvocationHead(*mut Invocation);
// SAFETY: only CONTEXTS' mutex owner reads or mutates this list head. Linked
// invocations stay allocated until exclusive close unlinks them under that lock.
unsafe impl Send for InvocationHead {}
static CONTEXTS: Mutex<InvocationHead> = Mutex::new(InvocationHead(ptr::null_mut()));

struct Slot {
    generation: u64,
    control: *mut Control,
    pins: usize,
    published: bool,
    pending: bool,
    exhausted: bool,
}
struct Registry {
    slots: Vec<Slot>,
    owned_bytes: usize,
    metadata_bytes: usize,
    work: u64,
}
/// Rust-only heap dispatch. The owner refreshes `data` before each exclusive
/// checked call; no process-global or thread-local invocation dispatch exists.
#[derive(Clone, Copy)]
pub(super) struct HeapHooks {
    pub data: *mut std::ffi::c_void,
    pub initialize: unsafe fn(*mut std::ffi::c_void) -> Result<()>,
    pub octet: unsafe fn(*mut std::ffi::c_void, i64, u32, bool) -> Result<()>,
    pub buffer: unsafe fn(*mut std::ffi::c_void, i64, bool) -> Result<()>,
    pub reserve: unsafe fn(*mut std::ffi::c_void, usize) -> Result<()>,
    pub release: unsafe fn(*mut std::ffi::c_void, usize, bool),
    pub checked: bool,
    #[cfg(test)]
    pub count_limit: usize,
}
pub struct Invocation {
    artifact: *const Artifact,
    issuer: u32,
    creator: ThreadId,
    limits: Limits,
    registry: Mutex<Registry>,
    failed: AtomicBool,
    next: UnsafeCell<*mut Invocation>,
    heap: UnsafeCell<HeapHooks>,
}
impl Invocation {
    fn heap(&self) -> HeapHooks {
        // SAFETY: standalone hooks are immutable. Checked hooks are refreshed
        // only by the exclusive synchronous owner, outside all kernel calls.
        unsafe { *self.heap.get() }
    }
    fn octet(&self, token: i64, kind: u32, release: bool) -> Result<()> {
        let heap = self.heap();
        // SAFETY: the caller retains the refreshed heap through kernel cleanup.
        unsafe { (heap.octet)(heap.data, token, kind, release) }
    }
    fn buffer(&self, token: i64, release: bool) -> Result<()> {
        let heap = self.heap();
        // SAFETY: the caller retains the refreshed heap through kernel cleanup.
        unsafe { (heap.buffer)(heap.data, token, release) }
    }
    fn count_limit(&self) -> usize {
        #[cfg(test)]
        {
            self.heap().count_limit
        }
        #[cfg(not(test))]
        {
            COUNT_LIMIT
        }
    }
}

// SAFETY: Registry's raw control pointers refer only to allocations it owns.
// All registry mutation and pointer publication/reclamation hold its Mutex;
// pointers used after unlocking have a counted Pin that postpones deallocation.
unsafe impl Send for Registry {}
// SAFETY: Artifact tables/glue remain immutable and live through context leaks.
// Registry mutation is mutex-protected, failure is atomic, and list linkage is
// protected by CONTEXTS. Local rows authenticate creator-thread confinement;
// Atomic rows use Counts' reviewed atomic operations, not Local raw accesses.
unsafe impl Send for Invocation {}
// SAFETY: Sharing Invocation grants no direct payload/counter mutation. Access is
// through the stop gate, registry pins and authenticated row-family dispatch;
// the same synchronization and Local-confinement invariants as Send apply.
unsafe impl Sync for Invocation {}
// Atomic counts follow the reviewed lifecycle, not a generic publication API:
// relaxed retain increments; acquire upgrade; release decrements with an acquire
// terminal load before teardown/free; one non-weak acq_rel extraction CAS.
// The implicit weak and operation Pin keep each acquired count object allocated.
struct Counts {
    strong: AtomicUsize,
    weak: AtomicUsize,
    atomic: bool,
    #[cfg(test)]
    limit: usize,
}
impl Counts {
    fn new(atomic: bool, limit: usize) -> Self {
        #[cfg(not(test))]
        let _ = limit;
        Self {
            strong: AtomicUsize::new(1),
            weak: AtomicUsize::new(1),
            atomic,
            #[cfg(test)]
            limit,
        }
    }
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
    /// # Safety
    /// For Local counts the creator thread must have exclusive access; no atomic
    /// access may overlap ordinary accesses. A strong/weak header pin keeps this
    /// Counts storage live through the operation.
    unsafe fn load(&self, weak: bool) -> usize {
        if self.atomic {
            if weak {
                self.weak.load(Ordering::Relaxed)
            } else {
                self.strong.load(Ordering::Relaxed)
            }
        } else {
            // SAFETY: the caller guarantees Local confinement and pinned storage.
            unsafe {
                *if weak {
                    self.weak.as_ptr()
                } else {
                    self.strong.as_ptr()
                }
            }
        }
    }
    /// # Safety
    /// The header is pinned. Local counts are accessed only by their creator
    /// thread, without concurrent atomic or ordinary accesses.
    unsafe fn increment(&self, weak: bool, upgrade: bool) -> Result<bool> {
        if !self.atomic {
            // A Local allocation never performs concurrent atomic accesses to
            // this storage; its owning thread uses ordinary pointer-width counts.
            let cell = if weak {
                self.weak.as_ptr()
            } else {
                self.strong.as_ptr()
            };
            // SAFETY: the caller guarantees exclusive Local count access.
            let n = unsafe { *cell };
            if n == 0 {
                return if upgrade { Ok(false) } else { Err(122) };
            }
            if n >= self.limit() {
                return Err(121);
            }
            // SAFETY: same exclusive Local access; ceiling checked before mutation.
            unsafe { *cell = n + 1 };
            return Ok(true);
        }
        let count = if weak { &self.weak } else { &self.strong };
        let mut n = count.load(Ordering::Relaxed);
        loop {
            if n == 0 {
                return if upgrade { Ok(false) } else { Err(122) };
            }
            if n >= self.limit() {
                return Err(121);
            }
            match count.compare_exchange_weak(
                n,
                n + 1,
                if upgrade {
                    Ordering::Acquire
                } else {
                    Ordering::Relaxed
                },
                Ordering::Relaxed,
            ) {
                Ok(_) => return Ok(true),
                Err(observed) => n = observed,
            }
        }
    }
    /// # Safety
    /// Consume one authentic counted obligation while the header remains pinned.
    /// Local counts require creator-thread exclusive access; no duplicate bits
    /// may manufacture an additional decrement obligation.
    unsafe fn decrement(&self, weak: bool) -> Result<bool> {
        if !self.atomic {
            let cell = if weak {
                self.weak.as_ptr()
            } else {
                self.strong.as_ptr()
            };
            // SAFETY: the caller guarantees exclusive Local counter access.
            let n = unsafe { *cell };
            if n == 0 {
                return Err(125);
            }
            // SAFETY: the same exclusive access holds; positive n cannot underflow.
            unsafe { *cell = n - 1 };
            return Ok(n == 1);
        }
        let count = if weak { &self.weak } else { &self.strong };
        let old = count.fetch_sub(1, Ordering::Release);
        if old == 0 {
            return Err(125);
        }
        if old == 1 {
            if count.load(Ordering::Acquire) != 0 {
                return Err(126);
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }
    /// # Safety
    /// The caller consumes an authentic unloaned strong obligation and pins the
    /// header. Local counts require creator-thread exclusive access.
    unsafe fn extract(&self) -> Result<bool> {
        if !self.atomic {
            // SAFETY: the caller guarantees exclusive Local strong-count access.
            let n = unsafe { *self.strong.as_ptr() };
            if n == 0 {
                return Err(122);
            }
            if n != 1 {
                return Ok(false);
            }
            // SAFETY: same exclusive access; this is the unique Local claim.
            unsafe { *self.strong.as_ptr() = 0 };
            Ok(true)
        } else {
            match self
                .strong
                .compare_exchange(1, 0, Ordering::AcqRel, Ordering::Relaxed)
            {
                Ok(_) => Ok(true),
                Err(0) => Err(122),
                Err(_) => Ok(false),
            }
        }
    }
}
struct Control {
    counts: Counts,
    phase: AtomicU8,
    slot: u32,
    group: u32,
    generation: u64,
    layout: Layout,
    payload_offset: usize,
    state_offset: usize,
    frame_offset: usize,
    payload_bytes: usize,
    metadata_bytes: usize,
    retire_parent: UnsafeCell<*mut Control>,
}
impl Control {
    /// # Safety
    /// Base is the original live combined-allocation pointer, not a pointer
    /// rederived from a header reference. A held Pin retains the initialized
    /// header and its immutable validated payload offset.
    unsafe fn payload(base: *mut Self) -> *mut u8 {
        // SAFETY: the caller retains the original allocation provenance and Pin;
        // Layout::extend placed this offset inside that complete allocation.
        unsafe { base.cast::<u8>().add((*base).payload_offset) }
    }
    /// # Safety
    /// Base retains the original combined-allocation provenance and a live Pin;
    /// its initialized immutable state offset belongs to the reserved layout.
    unsafe fn state(base: *mut Self) -> *mut u8 {
        // SAFETY: offset arithmetic uses the original allocation-base pointer,
        // never authority widened from a header-sized shared reference.
        unsafe { base.cast::<u8>().add((*base).state_offset) }
    }
    /// # Safety
    /// Base retains the original combined-allocation provenance and a live Pin;
    /// its initialized immutable frame offset belongs to the reserved layout.
    unsafe fn frame(base: *mut Self) -> *mut u8 {
        // SAFETY: the original reserved allocation covers the complete frame;
        // a zero-sized trailing address is never dereferenced.
        unsafe { base.cast::<u8>().add((*base).frame_offset) }
    }
}
struct Pin<'a> {
    ctx: &'a Invocation,
    control: *mut Control,
    index: usize,
}
impl Pin<'_> {
    fn control(&self) -> &Control {
        // SAFETY: a Pin keeps its initialized registry Control live until Drop
        // finishes detaching/freeing it; only its own final Drop can end liveness.
        unsafe { &*self.control }
    }
}
impl Drop for Pin<'_> {
    fn drop(&mut self) {
        let mut reg = match self.ctx.registry.lock() {
            Ok(reg) => reg,
            Err(_) => {
                self.ctx.failed.store(true, Ordering::Release);
                return;
            }
        };
        let slot = &mut reg.slots[self.index];
        if slot.control != self.control || slot.pins == 0 {
            self.ctx.failed.store(true, Ordering::Release);
            return;
        }
        slot.pins -= 1;
        if slot.pins == 0 && slot.pending && !self.ctx.failed.load(Ordering::Acquire) {
            let control = self.control();
            let layout = control.layout;
            let payload = control.payload_bytes;
            let metadata = control.metadata_bytes;
            slot.control = ptr::null_mut();
            slot.published = false;
            slot.pending = false;
            reg.owned_bytes -= payload;
            reg.metadata_bytes -= metadata;
            // SAFETY: the last pin owns the pending allocation under the registry
            // lock. Payload teardown/extraction has finished and exact original
            // layout is retained; slot is detached before physical deallocation.
            unsafe { dealloc(self.control.cast(), layout) };
            // SAFETY: the invocation owner retains its heap through all pins.
            unsafe { (self.ctx.heap().release)(self.ctx.heap().data, layout.size(), true) };
        }
    }
}

fn extent(address: usize, bytes: usize, align: usize) -> Result<(usize, usize)> {
    if align == 0 || !align.is_power_of_two() || address == 0 || !address.is_multiple_of(align) {
        return Err(125);
    }
    let end = address
        .checked_add(bytes)
        .filter(|_| bytes <= isize::MAX as usize)
        .ok_or(125)?;
    Ok((address, end))
}
fn disjoint(a: (usize, usize), b: (usize, usize)) -> Result<()> {
    if a.0 != a.1 && b.0 != b.1 && a.0 < b.1 && b.0 < a.1 {
        Err(125)
    } else {
        Ok(())
    }
}
fn object<T>(pointer: *const T) -> Result<(usize, usize)> {
    extent(pointer as usize, size_of::<T>(), align_of::<T>())
}
/// # Safety
/// Pointer denotes a live initialized Span for this call. Its data allocation is
/// live for its full declared extent/alignment and writable exclusively where
/// used for output/move/scratch; checks do not establish that provenance.
unsafe fn span(pointer: *const Span, size: u64, align: u64) -> Result<(Span, (usize, usize))> {
    object(pointer)?;
    // SAFETY: the caller supplies a live initialized Span descriptor.
    let value = unsafe { *pointer };
    if value.bytes < size {
        return Err(125);
    }
    let n = usize::try_from(value.bytes).map_err(|_| 125)?;
    let align = usize::try_from(align).map_err(|_| 125)?;
    let region = extent(value.data as usize, n, align)?;
    disjoint(region, object(pointer)?)?;
    Ok((value, region))
}
/// # Safety
/// Pointer denotes an immutable initialized byte allocation of len bytes which
/// remains live and unmodified for the returned lifetime; extent checks alone
/// cannot supply that lifetime.
unsafe fn bytes<'a>(pointer: *const u8, len: u64) -> Result<&'a [u8]> {
    let n = usize::try_from(len).map_err(|_| 125)?;
    extent(pointer as usize, n, 1)?;
    // SAFETY: the caller guarantees the complete readable allocation and lifetime.
    Ok(unsafe { std::slice::from_raw_parts(pointer, n) })
}
fn row(ctx: &Invocation, index: u32) -> Result<&Row> {
    // SAFETY: Invocation retains its validated immutable artifact and all nested
    // tables for at least its own lifetime, including leak-safe retained contexts.
    let artifact = unsafe { &*ctx.artifact };
    if u64::from(index) >= artifact.row_count {
        return Err(122);
    }
    // SAFETY: validated rows allocation contains row_count initialized entries;
    // index was bounded and table lifetime is tied to this invocation reference.
    Ok(unsafe { &*artifact.rows.add(index as usize) })
}
fn group(ctx: &Invocation, index: u32) -> Result<&Group> {
    // SAFETY: the retained validated artifact is immutable for ctx's lifetime.
    let artifact = unsafe { &*ctx.artifact };
    if u64::from(index) >= artifact.group_count {
        return Err(125);
    }
    // SAFETY: index is within the validated, retained initialized group array.
    Ok(unsafe { &*artifact.groups.add(index as usize) })
}
fn handle_row(ctx: &Invocation, index: u32, strong: bool) -> Result<(&Row, &Group)> {
    let r = row(ctx, index)?;
    if r.kind != if strong { 1 } else { 2 } {
        return Err(122);
    }
    let g = group(ctx, r.group)?;
    if index != if strong { g.strong_row } else { g.weak_row } {
        return Err(122);
    }
    if g.family == 0 && ctx.creator != std::thread::current().id() {
        return Err(122);
    }
    Ok((r, g))
}
fn authenticate<'a>(
    ctx: &'a Invocation,
    expected: u32,
    input: &Handle,
    strong: bool,
) -> Result<Option<Pin<'a>>> {
    if input.issuer != ctx.issuer || input.reserved != [0, 0] || input.type_row != expected {
        return Err(122);
    }
    let (r, g) = handle_row(ctx, expected, strong)?;
    if input.family != g.family as u8 + if strong { 0 } else { 1 }
        || input.strength != if strong { 1 } else { 2 }
    {
        return Err(122);
    }
    if input.slot == 0 {
        return if !strong && input.generation == 0 {
            Ok(None)
        } else {
            Err(122)
        };
    }
    if input.generation == 0 {
        return Err(122);
    }
    let index = input.slot as usize - 1;
    let mut reg = ctx.registry.lock().map_err(|_| 125)?;
    let slot = reg.slots.get_mut(index).ok_or(122)?;
    if !slot.published
        || slot.pending
        || slot.control.is_null()
        || slot.generation != input.generation
    {
        return Err(122);
    }
    // All reads of a control begin after its pin has been acquired.
    slot.pins = slot
        .pins
        .checked_add(1)
        .filter(|n| *n <= COUNT_LIMIT)
        .ok_or(125)?;
    let control = slot.control;
    drop(reg);
    let pin = Pin {
        ctx,
        control,
        index,
    };
    let c = pin.control();
    if c.group != r.group || c.slot != input.slot || c.generation != input.generation {
        return Err(122);
    }
    let phase = c.phase.load(Ordering::Acquire);
    if !(LIVE..=EXTRACTED).contains(&phase) {
        return Err(125);
    }
    // SAFETY: this Pin retains the header; handle_row established Local creator
    // confinement before any count access (Atomic families use only atomics).
    let count = unsafe { c.counts.load(!strong) };
    if strong && (count == 0 || phase != LIVE) {
        return Err(122);
    }
    if !strong && count == 0 {
        return Err(122);
    }
    Ok(Some(pin))
}
/// # Safety
/// Input is live initialized Handle storage for this call and is not concurrently
/// mutated. Its address/extent checks do not authenticate a counted obligation.
unsafe fn read_handle(input: *const Handle) -> Result<Handle> {
    object(input)?;
    // SAFETY: the caller guarantees the live initialized Handle object.
    Ok(unsafe { *input })
}
fn output_handle(out: *mut Handle, input: Option<*const Handle>) -> Result<()> {
    let output = object(out)?;
    if let Some(input) = input {
        disjoint(output, object(input)?)?;
    }
    Ok(())
}
fn control_region(pin: &Pin<'_>) -> Result<(usize, usize)> {
    let c = pin.control();
    extent(pin.control as usize, c.layout.size(), c.layout.align())
}
/// # Safety
/// Out is writable aligned Handle storage, exclusively held and preflighted;
/// publishing value transfers the newly created obligation to that storage.
unsafe fn write_handle(out: *mut Handle, value: Handle) {
    // SAFETY: caller preflighted and exclusively owns the destination object.
    unsafe { ptr::write(out, value) };
}
fn transformed(input: Handle, row: u32, family: u8, strength: u8) -> Handle {
    Handle {
        type_row: row,
        family,
        strength,
        ..input
    }
}
fn admission() -> Result<std::sync::RwLockReadGuard<'static, ()>> {
    if STOPPING.load(Ordering::Acquire) || POISON.load(Ordering::Acquire) {
        return Err(125);
    }
    let permit = STOP.read().map_err(|_| 125)?;
    if STOPPING.load(Ordering::Acquire) || POISON.load(Ordering::Acquire) {
        return Err(125);
    }
    Ok(permit)
}
/// # Safety
/// Context was returned by open, remains live and is not concurrently closed.
/// Operation may only use validated table entries and pinned controls; it must
/// return without holding heap/registry/output guards before terminal handling.
unsafe fn call(ctx: *mut Invocation, operation: impl FnOnce(&Invocation) -> Result<()>) -> i32 {
    // Initialize per-thread runtime state before any ownership commit.
    let _thread = std::thread::current().id();
    if object(ctx).is_err() {
        return 125;
    }
    // SAFETY: the caller retains this open invocation throughout this ABI call;
    // admission excludes terminal preparation before accessing context state.
    let ctx = unsafe { &*ctx };
    let permit = if ctx.heap().checked {
        None
    } else {
        match admission() {
            Ok(permit) => Some(permit),
            Err(status) => return status,
        }
    };
    if ctx.failed.load(Ordering::Acquire) {
        return 125;
    }
    let result = operation(ctx);
    if matches!(result, Err(126)) {
        ctx.failed.store(true, Ordering::Release);
        if !ctx.heap().checked {
            POISON.store(true, Ordering::Release);
        }
    }
    drop(permit);
    match result {
        Ok(()) => 0,
        Err(status) => status,
    }
}

/// # Safety
/// Artifact and every described byte/table allocation are initialized, immutable
/// compiler-owned storage retained with its callback code through invocation
/// closure or leaks. Counts describe real allocation extents, not foreign claims.
unsafe fn validate_artifact(
    artifact: *const Artifact,
    limits: Limits,
    checked: bool,
) -> Result<usize> {
    object(artifact)?;
    // SAFETY: the caller guarantees a live initialized Artifact object.
    let a = unsafe { &*artifact };
    if a.version != 2
        || a.runtime_version != 1
        || a.allocator_version != 1
        || a.failure_version != 1
        || a.pointer_bits != usize::BITS
        || a.atomic_bits != usize::BITS
        || a.little_endian != u32::from(cfg!(target_endian = "little"))
        || !matches!(usize::BITS, 32 | 64)
        || !cfg!(target_has_atomic = "ptr")
    {
        return Err(123);
    }
    // SAFETY: artifact contract retains the declared immutable byte arrays.
    let triple = unsafe { bytes(a.target_triple, a.target_triple_bytes)? };
    // SAFETY: same contract covers the complete DataLayout byte array.
    let layout = unsafe { bytes(a.data_layout, a.data_layout_bytes)? };
    #[cfg(not(test))]
    let expected = (
        option_env!("KHAN_SHARED_TARGET_TRIPLE"),
        option_env!("KHAN_SHARED_TARGET_DATALAYOUT"),
    );
    #[cfg(test)]
    let expected = (Some("test-native-triple"), Some("test-native-layout"));
    if !checked {
        match expected {
            (Some(t), Some(d)) if triple == t.as_bytes() && layout == d.as_bytes() => {}
            _ => return Err(123),
        }
    } else if triple.is_empty() || layout.is_empty() {
        return Err(123);
    }
    // SAFETY: artifact identity is an immutable live byte allocation by contract.
    let identity = unsafe { bytes(a.identity, a.identity_bytes)? };
    if identity.is_empty()
        || a.row_count == 0
        || a.row_count > u32::MAX as u64
        || a.group_count > u32::MAX as u64
    {
        return Err(125);
    }
    let rows = usize::try_from(a.row_count).map_err(|_| 120)?;
    let groups = usize::try_from(a.group_count).map_err(|_| 120)?;
    let row_bytes = rows.checked_mul(size_of::<Row>()).ok_or(120)?;
    let group_bytes = groups.checked_mul(size_of::<Group>()).ok_or(120)?;
    extent(a.rows as usize, row_bytes, align_of::<Row>())?;
    extent(a.groups as usize, group_bytes, align_of::<Group>())?;
    let mut metadata = size_of::<Invocation>()
        .checked_add(row_bytes)
        .and_then(|n| n.checked_add(group_bytes))
        .and_then(|n| n.checked_add(usize::try_from(a.identity_bytes).ok()?))
        .and_then(|n| n.checked_add(triple.len()))
        .and_then(|n| n.checked_add(layout.len()))
        .ok_or(120)?;
    for i in 0..rows {
        // SAFETY: caller retains an initialized row_count-entry array; i is bounded.
        let r = unsafe { &*a.rows.add(i) };
        for (size, align) in [
            (r.size, r.align),
            (r.state_size, r.state_align),
            (r.frame_size, r.frame_align),
        ] {
            Layout::from_size_align(
                usize::try_from(size).map_err(|_| 120)?,
                usize::try_from(align).map_err(|_| 120)?,
            )
            .map_err(|_| 120)?;
        }
        if r.size % r.align != 0 {
            return Err(123);
        }
        // SAFETY: each row's identity allocation is immutable and retained too.
        let identity = unsafe { bytes(r.identity, r.identity_bytes)? };
        if r.move_value.is_none()
            || r.write_outcome.is_none()
            || r.drop_step.is_none()
            || identity.is_empty()
            || r.kind > 4
        {
            return Err(125);
        }
        metadata = metadata
            .checked_add(usize::try_from(r.identity_bytes).map_err(|_| 120)?)
            .ok_or(120)?;
        if r.kind == 0 {
            if r.group != NONE {
                return Err(125);
            }
        } else if r.group as usize >= groups {
            return Err(125);
        }
        if matches!(r.kind, 1 | 2) && (r.size != 24 || r.align != 8) {
            return Err(123);
        }
        if r.kind != 0 {
            // SAFETY: r.group was bounded by groups above; backing array is live.
            let g = unsafe { &*a.groups.add(r.group as usize) };
            let companion = match r.kind {
                1 => g.strong_row,
                2 => g.weak_row,
                3 => g.upgrade_row,
                4 => g.unwrap_row,
                _ => return Err(125),
            };
            if companion != i as u32 {
                return Err(125);
            }
        }
    }
    for i in 0..groups {
        // SAFETY: i is within caller-retained initialized group storage.
        let g = unsafe { &*a.groups.add(i) };
        if !matches!(g.family, 0 | 2) || g.payload_row as usize >= rows {
            return Err(125);
        }
        if (g.upgrade_row != NONE && (g.strong_row == NONE || g.weak_row == NONE))
            || (g.unwrap_row != NONE && g.strong_row == NONE)
        {
            return Err(125);
        }
        for (index, kind) in [
            (g.strong_row, 1),
            (g.weak_row, 2),
            (g.upgrade_row, 3),
            (g.unwrap_row, 4),
        ] {
            if index == NONE {
                continue;
            }
            if index as usize >= rows {
                return Err(125);
            }
            // SAFETY: index was bounded and the initialized row array is retained.
            let r = unsafe { &*a.rows.add(index as usize) };
            if r.kind != kind || r.group != i as u32 {
                return Err(125);
            }
            if kind >= 3 {
                // SAFETY: payload_row was bounded above; immutable array is live.
                let payload = unsafe { &*a.rows.add(g.payload_row as usize) };
                let arm_align = if kind == 3 { 8 } else { payload.align.max(8) };
                let arm_size = if kind == 3 { 24 } else { payload.size.max(24) };
                let offset = 4u64.checked_add(arm_align - 1).ok_or(120)? & !(arm_align - 1);
                let total = offset.checked_add(arm_size).ok_or(120)?;
                if r.align < arm_align || r.size < total || (kind == 3 && r.state_size != 0) {
                    return Err(125);
                }
            }
        }
    }
    if limits.max_slots == 0 || limits.max_slots >= u32::MAX as u64 {
        return Err(124);
    }
    let slots = usize::try_from(limits.max_slots).map_err(|_| 120)?;
    metadata = metadata
        .checked_add(slots.checked_mul(size_of::<Slot>()).ok_or(120)?)
        .ok_or(120)?;
    if metadata as u64 > limits.max_metadata_bytes {
        return Err(120);
    }
    Ok(metadata)
}
fn issue(counter: &mut u32) -> Result<u32> {
    let next = counter.checked_add(1).ok_or(124)?;
    *counter = next;
    Ok(next)
}
/// Open a private invocation before checked source entry.
///
/// # Safety
/// Artifact satisfies validate_artifact's retained-table/glue contract. Limits
/// points to an initialized Limits; out is exclusively writable pointer storage
/// containing no invocation. All are live and correctly aligned throughout the
/// call. The caller must keep the artifact alive even if leaked controls retain
/// the invocation. Numeric checks cannot establish any pointer's provenance.
pub(super) unsafe fn open(
    artifact: *const Artifact,
    limits: *const Limits,
    out: *mut *mut Invocation,
    heap: HeapHooks,
) -> i32 {
    let _permit = if heap.checked {
        None
    } else {
        match admission() {
            Ok(permit) => Some(permit),
            Err(status) => return status,
        }
    };
    let result = (|| -> Result<()> {
        let out_region = object(out)?;
        disjoint(out_region, object(limits)?)?;
        disjoint(out_region, object(artifact)?)?;
        // SAFETY: the caller supplies initialized, live Limits storage.
        let limits = unsafe { *limits };
        // SAFETY: the ABI caller retains all artifact tables and callback code.
        let metadata = unsafe { validate_artifact(artifact, limits, heap.checked)? };
        // SAFETY: the caller retains the invocation-local heap or standalone heap.
        unsafe { (heap.initialize)(heap.data) }
            .map_err(|status| if status == 105 { 120 } else { 125 })?;
        let issuer = issue(&mut *ISSUER.lock().map_err(|_| 125)?)?;
        let capacity = usize::try_from(limits.max_slots).map_err(|_| 120)?;
        let mut slots = Vec::new();
        slots.try_reserve_exact(capacity).map_err(|_| 120)?;
        for _ in 0..capacity {
            slots.push(Slot {
                generation: 0,
                control: ptr::null_mut(),
                pins: 0,
                published: false,
                pending: false,
                exhausted: false,
            });
        }
        let mut contexts = CONTEXTS.lock().map_err(|_| 125)?;
        // SAFETY: this nonzero Layout is the exact Invocation allocation request.
        let memory = unsafe { alloc_zeroed(Layout::new::<Invocation>()) }.cast::<Invocation>();
        if memory.is_null() {
            return Err(120);
        }
        // SAFETY: allocation succeeded with exact size/alignment; initialize it
        // once before publishing either the context-list link or output pointer.
        unsafe {
            ptr::write(
                memory,
                Invocation {
                    artifact,
                    issuer,
                    creator: std::thread::current().id(),
                    limits,
                    registry: Mutex::new(Registry {
                        slots,
                        owned_bytes: 0,
                        metadata_bytes: metadata,
                        work: 0,
                    }),
                    failed: AtomicBool::new(false),
                    next: UnsafeCell::new(contexts.0),
                    heap: UnsafeCell::new(heap),
                },
            )
        };
        contexts.0 = memory;
        // SAFETY: caller grants exclusive writable pointer storage; preflight
        // checked its extent/disjointness before any allocation/publication.
        unsafe { ptr::write(out, memory) };
        Ok(())
    })();
    match result {
        Ok(()) => 0,
        Err(status) => status,
    }
}
/// Close a normally completed private invocation, retaining leak-safe cycles.
///
/// # Safety
/// Ctx is an open live invocation returned by open. Every participating user,
/// operation pin and source loan has ended, and no concurrent call/close may
/// access ctx after this exclusive close begins. The artifact remains retained
/// if any control leaks; the pointer must never be reused after physical close.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_shared_invocation_close_v1(ctx: *mut Invocation) -> i32 {
    let _permit = match admission() {
        Ok(permit) => permit,
        Err(status) => return status,
    };
    let result = (|| -> Result<()> {
        object(ctx)?;
        // SAFETY: caller grants exclusive closure of this still-live invocation.
        let context = unsafe { &*ctx };
        if context.failed.load(Ordering::Acquire) {
            return Err(125);
        }
        let mut contexts = CONTEXTS.lock().map_err(|_| 125)?;
        let registry = context.registry.lock().map_err(|_| 125)?;
        // Cycles and forgotten obligations deliberately retain their context.
        if registry.slots.iter().any(|slot| !slot.control.is_null()) {
            return Ok(());
        }
        drop(registry);
        let mut link: *mut *mut Invocation = &mut contexts.0;
        loop {
            // SAFETY: link is the locked list head or a next field in a live
            // linked Invocation; CONTEXTS excludes concurrent unlink/free.
            let address = unsafe { *link };
            if address.is_null() || address == ctx {
                break;
            }
            // SAFETY: open published this allocation and the list lock retains
            // it. Only this lock permits interior mutation of the next link,
            // including while another operation holds a shared Invocation.
            link = unsafe { (*address).next.get() };
        }
        // SAFETY: link still denotes the locked head or retained next field.
        if unsafe { *link }.is_null() {
            return Err(125);
        }
        // SAFETY: both links belong to the locked list. UnsafeCell permits the
        // predecessor's link update without invalidating its concurrent users.
        unsafe { *link = *context.next.get() };
        // SAFETY: no users/pins/loans remain, registry is empty and ctx has been
        // unlinked. This is its original initialized object and exact layout.
        unsafe {
            ptr::drop_in_place(ctx);
            dealloc(ctx.cast(), Layout::new::<Invocation>());
        }
        Ok(())
    })();
    match result {
        Ok(()) => 0,
        Err(status) => status,
    }
}

fn control_layout(r: &Row) -> Result<(Layout, usize, usize, usize)> {
    let payload = Layout::from_size_align(
        usize::try_from(r.size).map_err(|_| 120)?,
        usize::try_from(r.align).map_err(|_| 120)?,
    )
    .map_err(|_| 120)?;
    let state = Layout::from_size_align(
        usize::try_from(r.state_size).map_err(|_| 120)?,
        usize::try_from(r.state_align).map_err(|_| 120)?,
    )
    .map_err(|_| 120)?;
    let frame = Layout::from_size_align(
        usize::try_from(r.frame_size).map_err(|_| 120)?,
        usize::try_from(r.frame_align).map_err(|_| 120)?,
    )
    .map_err(|_| 120)?;
    let (layout, p) = Layout::new::<Control>().extend(payload).map_err(|_| 120)?;
    let (layout, s) = layout.extend(state).map_err(|_| 120)?;
    let (layout, f) = layout.extend(frame).map_err(|_| 120)?;
    Ok((layout.pad_to_align(), p, s, f))
}
fn reserve<'a>(ctx: &'a Invocation, group_index: u32, r: &Row) -> Result<Pin<'a>> {
    let atomic = group(ctx, group_index)?.family == 2;
    let (layout, p, s, f) = control_layout(r)?;
    let payload_bytes = usize::try_from(r.size).map_err(|_| 120)?;
    let metadata_bytes = layout.size().checked_sub(payload_bytes).ok_or(120)?;
    let mut reg = ctx.registry.lock().map_err(|_| 125)?;
    if reg
        .owned_bytes
        .checked_add(payload_bytes)
        .filter(|n| *n as u64 <= ctx.limits.max_owned_bytes)
        .is_none()
        || reg
            .metadata_bytes
            .checked_add(metadata_bytes)
            .filter(|n| *n as u64 <= ctx.limits.max_metadata_bytes)
            .is_none()
    {
        return Err(120);
    }
    let index = reg
        .slots
        .iter()
        .position(|slot| slot.control.is_null() && !slot.exhausted)
        .ok_or(124)?;
    let slot = &mut reg.slots[index];
    let generation = match slot.generation.checked_add(1) {
        Some(generation) => generation,
        None => {
            slot.exhausted = true;
            return Err(124);
        }
    };
    slot.generation = generation;
    let heap = ctx.heap();
    // SAFETY: exclusive checked callers retain the refreshed heap for this call.
    unsafe { (heap.reserve)(heap.data, layout.size())? };
    // SAFETY: control_layout checked the nonzero combined allocation layout.
    let control = unsafe { alloc_zeroed(layout) }.cast::<Control>();
    if control.is_null() {
        // SAFETY: undo the exact preallocation reservation; no control exists.
        unsafe { (heap.release)(heap.data, layout.size(), false) };
        return Err(120);
    }
    // SAFETY: newly allocated storage has the exact Control header layout and
    // reserved offsets; no slot or caller can observe it before initialization.
    unsafe {
        ptr::write(
            control,
            Control {
                counts: Counts::new(atomic, ctx.count_limit()),
                phase: AtomicU8::new(LIVE),
                slot: index as u32 + 1,
                group: group_index,
                generation,
                layout,
                payload_offset: p,
                state_offset: s,
                frame_offset: f,
                payload_bytes,
                metadata_bytes,
                retire_parent: UnsafeCell::new(ptr::null_mut()),
            },
        )
    };
    slot.control = control;
    slot.pins = 1;
    slot.pending = false;
    slot.published = false;
    reg.owned_bytes += payload_bytes;
    reg.metadata_bytes += metadata_bytes;
    Ok(Pin {
        ctx,
        control,
        index,
    })
}
fn discard(pin: &Pin<'_>) -> Result<()> {
    let mut reg = pin.ctx.registry.lock().map_err(|_| 125)?;
    let slot = &mut reg.slots[pin.index];
    if slot.control != pin.control || slot.published {
        return Err(125);
    }
    slot.pending = true;
    Ok(())
}
/// # Safety
/// Index/r are the same authenticated row. Payload is live initialized row
/// storage (only active fields may be read), frame is its exclusive initialized
/// continuation, and both have their reserved extent/alignment. The caller owns
/// an ABI permit and the row callback satisfies DropStep's no-reentry contract.
unsafe fn step(r: &Row, index: u32, payload: *mut u8, frame: *mut u8) -> Result<Action> {
    let mut action = Action::default();
    let callback = r.drop_step.ok_or(126)?;
    // SAFETY: the caller ties live payload/frame storage to this exact row;
    // action is initialized exclusive stack storage valid for the callback.
    let status = unsafe { callback(index, payload, frame, &mut action) };
    if status != 0
        || action.reserved != 0
        || action.opcode > 3
        || action.opcode == 3 && action.octet_kind != 0
    {
        return Err(126);
    }
    Ok(action)
}
/// # Safety
/// Payload is caller-retained initialized storage for index's target row; frame
/// is exclusive row-sized/aligned reserved scratch. No payload owner may move or
/// mutate concurrently. The invocation's ABI permit remains held throughout.
unsafe fn validate_value(
    ctx: &Invocation,
    index: u32,
    payload: *mut u8,
    frame: *mut u8,
) -> Result<()> {
    let r = row(ctx, index)?;
    // SAFETY: caller supplies the row's live exclusive frame allocation.
    unsafe { ptr::write_bytes(frame, 0, r.frame_size as usize) };
    loop {
        {
            let mut reg = ctx.registry.lock().map_err(|_| 125)?;
            if reg.work >= ctx.limits.max_work {
                return Err(120);
            }
            reg.work += 1;
        }
        // SAFETY: validation retains the exact row payload and exclusive cursor;
        // generated DropStep only reads active fields and advances frame state.
        let action = unsafe { step(r, index, payload, frame)? };
        match action.opcode {
            0 => break,
            1 => {
                let strong = match row(ctx, action.expected_row)?.kind {
                    1 => true,
                    2 => false,
                    _ => return Err(126),
                };
                let _pin = authenticate(ctx, action.expected_row, &action.handle, strong)?;
            }
            2 => ctx
                .octet(action.octet, action.octet_kind, false)
                .map_err(|_| 126)?,
            3 => ctx.buffer(action.octet, false).map_err(|_| 126)?,
            _ => return Err(126),
        }
    }
    // SAFETY: the same exclusive live frame remains available after the scan.
    unsafe { ptr::write_bytes(frame, 0, r.frame_size as usize) };
    Ok(())
}
/// Move a source owner into a new shared allocation.
///
/// # Safety
/// Ctx satisfies the live-invocation contract. Initialized_source is a live Span
/// over the exact initialized payload row with exclusive destructive-move access;
/// its owner has no outstanding loans. Out is exclusive uninitialized Handle
/// storage. Descriptor, source, output and scratch do not overlap live owners;
/// successful publication consumes the source obligation without retain/rekey.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_shared_new_v1(
    ctx: *mut Invocation,
    strong_row: u32,
    initialized_source: *const Span,
    out: *mut Handle,
) -> i32 {
    let operation = |ctx: &Invocation| {
        let (wrapper, g) = handle_row(ctx, strong_row, true)?;
        let payload = row(ctx, g.payload_row)?;
        // SAFETY: the ABI caller supplies the complete live source descriptor
        // and exact exclusive initialized payload allocation.
        let (source, region) = unsafe { span(initialized_source, payload.size, payload.align)? };
        output_handle(out, None)?;
        disjoint(region, object(out)?)?;
        disjoint(object(initialized_source)?, object(out)?)?;
        let pin = reserve(ctx, wrapper.group, payload)?;
        let c = pin.control();
        // SAFETY: source is retained by the ABI caller; c.frame is the newly
        // reserved exclusive continuation with this payload row's layout.
        if let Err(status) =
            unsafe { validate_value(ctx, g.payload_row, source.data, Control::frame(pin.control)) }
        {
            discard(&pin)?;
            return Err(status);
        }
        // Source transfer is the commit point. Failed glue is never retried or
        // discarded: the reserved slot inventories this partial allocation.
        let callback = payload.move_value.ok_or(126)?;
        // SAFETY: full source/leaf preflight succeeded; the unpublished pin owns
        // disjoint initialized header and reserved destination/state. Row-bound
        // move glue transfers once without allocation, reentry or unwinding.
        if unsafe {
            callback(
                g.payload_row,
                source.data,
                Control::payload(pin.control),
                Control::state(pin.control),
            )
        } != 0
        {
            return Err(126);
        }
        let mut reg = ctx.registry.lock().map_err(|_| 126)?;
        let slot = &mut reg.slots[pin.index];
        slot.published = true;
        // SAFETY: out is exclusive preflighted empty Handle storage; the source
        // transfer committed and the slot is now published with its initial owner.
        unsafe {
            write_handle(
                out,
                Handle {
                    slot: c.slot,
                    type_row: strong_row,
                    generation: c.generation,
                    issuer: ctx.issuer,
                    family: g.family as u8,
                    strength: 1,
                    reserved: [0, 0],
                },
            )
        };
        drop(reg);
        Ok(())
    };
    // SAFETY: the ABI caller retains this open context for the complete operation.
    unsafe { call(ctx, operation) }
}
/// Borrow a strong obligation to create one additional strong obligation.
///
/// # Safety
/// Ctx is a live open invocation for the entire call. Input is initialized live
/// Handle storage denoting an authentic strong obligation; Local stays confined.
/// Out is exclusive empty Handle storage. Input/output allocations remain live,
/// disjoint and correctly aligned; pointer checks do not establish provenance.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_shared_retain_v1(
    ctx: *mut Invocation,
    expected: u32,
    input: *const Handle,
    out: *mut Handle,
) -> i32 {
    let operation = |ctx: &Invocation| {
        output_handle(out, Some(input))?;
        // SAFETY: the ABI caller retains the initialized input Handle object.
        let value = unsafe { read_handle(input)? };
        let pin = authenticate(ctx, expected, &value, true)?.ok_or(122)?;
        disjoint(object(out)?, control_region(&pin)?)?;
        // SAFETY: authentication pins the header and establishes Local confinement;
        // the borrowed strong remains counted through this checked increment.
        unsafe { pin.control().counts.increment(false, false)? };
        // SAFETY: exclusive empty out was preflighted before count mutation.
        unsafe { write_handle(out, value) };
        Ok(())
    };
    // SAFETY: caller retains the open context until this operation returns.
    unsafe { call(ctx, operation) }
}
/// Borrow a strong obligation to create an explicit weak obligation.
///
/// # Safety
/// The live-context, authentic input, Local-confinement and exclusive empty
/// output storage obligations of retain apply. The original strong stays live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_shared_downgrade_v1(
    ctx: *mut Invocation,
    expected: u32,
    input: *const Handle,
    out: *mut Handle,
) -> i32 {
    let operation = |ctx: &Invocation| {
        output_handle(out, Some(input))?;
        // SAFETY: caller retains the initialized input Handle for this call.
        let value = unsafe { read_handle(input)? };
        let pin = authenticate(ctx, expected, &value, true)?.ok_or(122)?;
        let g = group(ctx, pin.control().group)?;
        handle_row(ctx, g.weak_row, false)?;
        disjoint(object(out)?, control_region(&pin)?)?;
        // SAFETY: authenticated Pin retains the header; Local creator confinement
        // holds and the existing strong keeps the implicit weak live.
        unsafe { pin.control().counts.increment(true, false)? };
        // SAFETY: exclusive empty out was fully preflighted before the increment.
        unsafe { write_handle(out, transformed(value, g.weak_row, g.family as u8 + 1, 2)) };
        Ok(())
    };
    // SAFETY: caller keeps ctx open and live for the entire call.
    unsafe { call(ctx, operation) }
}
/// Create an affine typed empty weak obligation without a registry slot.
///
/// # Safety
/// Ctx is live and open; out is exclusive writable empty Handle storage for this
/// call. The authenticated weak row determines family and Local confinement.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_shared_weak_empty_v1(
    ctx: *mut Invocation,
    weak_row: u32,
    out: *mut Handle,
) -> i32 {
    let operation = |ctx: &Invocation| {
        output_handle(out, None)?;
        let (_, g) = handle_row(ctx, weak_row, false)?;
        // SAFETY: out is exclusive empty storage preflighted for a Handle.
        unsafe {
            write_handle(
                out,
                Handle {
                    type_row: weak_row,
                    issuer: ctx.issuer,
                    family: g.family as u8 + 1,
                    strength: 2,
                    ..Handle::default()
                },
            )
        };
        Ok(())
    };
    // SAFETY: caller retains this live open context throughout the operation.
    unsafe { call(ctx, operation) }
}
/// Borrow a live, dead-header or typed-empty weak to create another weak.
///
/// # Safety
/// Ctx and input are live throughout the call; input denotes an authentic affine
/// weak obligation. Out is exclusive empty Handle storage, disjoint from input.
/// Local confinement still applies to empty/dead weak obligations.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_shared_weak_retain_v1(
    ctx: *mut Invocation,
    expected: u32,
    input: *const Handle,
    out: *mut Handle,
) -> i32 {
    let operation = |ctx: &Invocation| {
        output_handle(out, Some(input))?;
        // SAFETY: caller supplies initialized retained Handle storage.
        let value = unsafe { read_handle(input)? };
        if let Some(pin) = authenticate(ctx, expected, &value, false)? {
            disjoint(object(out)?, control_region(&pin)?)?;
            // SAFETY: authentication pins this retained weak header and checks
            // Local confinement; dead weak retention never accesses payload.
            unsafe { pin.control().counts.increment(true, false)? };
        }
        // SAFETY: exclusive empty output was preflighted before any increment.
        unsafe { write_handle(out, value) };
        Ok(())
    };
    // SAFETY: caller retains the open invocation through the operation.
    unsafe { call(ctx, operation) }
}
/// # Safety
/// Input and output Span descriptors remain live; output describes exclusive
/// empty outcome storage for the complete authenticated row, not just one arm.
/// The caller guarantees real writable allocation provenance and lifetime.
unsafe fn outcome_preflight(
    ctx: &Invocation,
    outcome_row: u32,
    expected: u32,
    kind: u32,
    input: *const Handle,
    output: *const Span,
) -> Result<(&Row, Span, (usize, usize))> {
    let r = row(ctx, outcome_row)?;
    let e = row(ctx, expected)?;
    if r.kind != kind || r.group != e.group {
        return Err(125);
    }
    let g = group(ctx, r.group)?;
    if outcome_row
        != if kind == 3 {
            g.upgrade_row
        } else {
            g.unwrap_row
        }
    {
        return Err(125);
    }
    // SAFETY: caller provides the complete exclusive live outcome allocation.
    let (storage, region) = unsafe { span(output, r.size, r.align)? };
    disjoint(region, object(input)?)?;
    disjoint(object(output)?, object(input)?)?;
    Ok((r, storage, region))
}
/// Borrow a weak and initialize the actual Present/Absent outcome.
///
/// # Safety
/// Ctx and authentic input weak remain live, including typed-empty/dead cases.
/// Outcome describes exclusive empty storage for the whole row, with descriptor
/// and input disjoint. All allocations and glue are retained throughout; Local
/// confinement applies. The incoming weak is preserved on both outcomes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_shared_upgrade_v1(
    ctx: *mut Invocation,
    expected: u32,
    input: *const Handle,
    outcome_row: u32,
    outcome: *const Span,
) -> i32 {
    let operation = |ctx: &Invocation| {
        // SAFETY: the ABI caller retains the complete exclusive outcome storage
        // and descriptors; this preflight occurs before any count claim.
        let (r, storage, region) =
            unsafe { outcome_preflight(ctx, outcome_row, expected, 3, input, outcome)? };
        // Upgrade has no scratch argument. Its callback only writes an optional
        // handle, so admission requires no callback state for this row.
        if r.state_size != 0 {
            return Err(125);
        }
        // SAFETY: caller retains initialized input Handle storage.
        let value = unsafe { read_handle(input)? };
        let pin = authenticate(ctx, expected, &value, false)?;
        let (_, g) = handle_row(ctx, expected, false)?;
        handle_row(ctx, g.strong_row, true)?;
        let mut present = false;
        if let Some(pin) = &pin {
            let c = pin.control();
            disjoint(region, control_region(pin)?)?;
            // SAFETY: header pin and Local confinement are authenticated; the
            // acquire increment claims only a positive strong count.
            present = unsafe { c.counts.increment(false, true)? };
        }
        let strong = transformed(value, g.strong_row, g.family as u8, 1);
        let callback = r.write_outcome.ok_or(126)?;
        // SAFETY: whole outcome storage was preflighted; Present's stack Handle
        // is backed by the successful increment, Absent has no source pointer.
        // This row requires zero state; its aligned sentinel is never accessed.
        let status = unsafe {
            callback(
                outcome_row,
                if present { 0 } else { 1 },
                if present { &strong } else { ptr::null() },
                ptr::null_mut(),
                storage.data,
                ptr::without_provenance_mut(r.state_align as usize),
            )
        };
        if status != 0 {
            return Err(126);
        }
        Ok(())
    };
    // SAFETY: caller retains the open context through this operation.
    unsafe { call(ctx, operation) }
}
/// # Safety
/// C is pinned and the caller exclusively owns its completed retirement/extraction.
/// No payload action remains; its implicit weak is still counted. Local header
/// access stays on the creator thread.
unsafe fn finish_payload(ctx: &Invocation, c: &Control, extracted: bool) -> Result<()> {
    c.phase.store(
        if extracted { EXTRACTED } else { DESTROYED },
        Ordering::Release,
    );
    // SAFETY: the exclusive teardown winner discharges exactly its implicit weak
    // after terminal phase publication, while a Pin keeps metadata allocated.
    if unsafe { c.counts.decrement(true) }.map_err(|_| 126)? {
        // SAFETY: same pin/confinement holds after the last weak decrement.
        unsafe { mark_pending(ctx, c)? };
    }
    Ok(())
}
/// # Safety
/// C remains pinned through registry bookkeeping; caller observed final weak
/// completion and maintains Local creator confinement. No other cleanup owns C.
unsafe fn mark_pending(ctx: &Invocation, c: &Control) -> Result<()> {
    let phase = c.phase.load(Ordering::Acquire);
    if !matches!(phase, DESTROYED | EXTRACTED) {
        return Err(126);
    }
    // SAFETY: caller pins the header and preserves Local confinement; terminal
    // counts cannot resurrect and both count objects remain allocated.
    if unsafe { c.counts.load(false) } != 0 {
        return Err(126);
    }
    // SAFETY: same pinned/confined header; preserve short-circuit count checks.
    if unsafe { c.counts.load(true) } != 0 {
        return Err(126);
    }
    let mut reg = ctx.registry.lock().map_err(|_| 126)?;
    let slot = reg.slots.get_mut(c.slot as usize - 1).ok_or(126)?;
    if !ptr::eq(slot.control, c) || !slot.published || slot.pending {
        return Err(126);
    }
    slot.pending = true;
    Ok(())
}
/// Consume an unloaned strong, extracting T or returning the exact same owner.
///
/// # Safety
/// Ctx/input are live; input is an authentic unloaned strong obligation.
/// Precommit errors preserve that owner. Status 0 consumes the input and
/// transfers the resulting obligation. Status 126 after the claim is terminal:
/// never retry, assume rollback, or clean the input as an unchanged owner.
/// Outcome and move_state describe exclusive live reserved allocations for both
/// arms and all move continuations, disjoint from source, each other and
/// descriptors. Generated glue/code remains retained and follows the
/// no-allocation/no-reentry contract after the nonspurious uniqueness claim.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_shared_unwrap_v1(
    ctx: *mut Invocation,
    expected: u32,
    input: *const Handle,
    outcome_row: u32,
    outcome: *const Span,
    move_state: *const Span,
) -> i32 {
    let operation = |ctx: &Invocation| {
        // SAFETY: caller provides complete exclusive whole-outcome storage.
        let (r, storage, region) =
            unsafe { outcome_preflight(ctx, outcome_row, expected, 4, input, outcome)? };
        let (_, g) = handle_row(ctx, expected, true)?;
        let payload = row(ctx, g.payload_row)?;
        // SAFETY: caller provides exclusive reserved state allocation and a live
        // descriptor; both payload and outcome requirements are checked.
        let (state, state_region) = unsafe {
            span(
                move_state,
                payload.state_size.max(r.state_size),
                payload.state_align.max(r.state_align),
            )?
        };
        disjoint(region, state_region)?;
        disjoint(state_region, object(input)?)?;
        disjoint(state_region, object(outcome)?)?;
        disjoint(region, object(move_state)?)?;
        disjoint(object(move_state)?, object(input)?)?;
        // SAFETY: caller retains initialized authentic unloaned input storage.
        let value = unsafe { read_handle(input)? };
        let pin = authenticate(ctx, expected, &value, true)?.ok_or(122)?;
        let c = pin.control();
        let allocation_region = control_region(&pin)?;
        disjoint(region, allocation_region)?;
        disjoint(state_region, allocation_region)?;
        // SAFETY: full exclusive scratch extent is live by caller contract and
        // checked disjoint from input, output, descriptors and control allocation.
        unsafe { ptr::write_bytes(state.data, 0, state.bytes as usize) };
        // SAFETY: authenticated pinned strong is unloaned and consumed exactly
        // once by this ABI call; Local creator confinement is authenticated.
        let extracted = unsafe { c.counts.extract()? };
        if extracted {
            c.phase.store(EXTRACTING, Ordering::Release);
        }
        let callback = r.write_outcome.ok_or(126)?;
        // SAFETY: whole row and scratch were preflighted before the claim. Only
        // the winning extractor accesses T; failed extraction passes the exact
        // unchanged strong obligation. Row-bound callback cannot allocate/unwind.
        let status = unsafe {
            callback(
                outcome_row,
                if extracted { 0 } else { 1 },
                if extracted { ptr::null() } else { &value },
                if extracted {
                    Control::payload(pin.control)
                } else {
                    ptr::null_mut()
                },
                storage.data,
                state.data,
            )
        };
        if status != 0 {
            return Err(126);
        }
        if extracted {
            // SAFETY: this claimant finished the only payload move; its header
            // remains pinned and the implicit weak has not yet been discharged.
            unsafe { finish_payload(ctx, c, true)? };
        }
        Ok(())
    };
    // SAFETY: caller retains the open invocation throughout this ABI operation.
    unsafe { call(ctx, operation) }
}
/// Resolve immutable payload storage without retaining or replacing its owner.
///
/// # Safety
/// Ctx/input remain live and input denotes an authentic strong obligation. Out
/// is exclusive writable pointer storage. The SAME input strong must remain
/// immutably loaned until the last projected access, without drop/move/unwrap/
/// overwrite/reparent. Returned address cannot outlive that loan, invocation or
/// artifact; the operation Pin alone does not extend the source payload loan.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_shared_payload_v1(
    ctx: *mut Invocation,
    expected: u32,
    input: *const Handle,
    out: *mut *const u8,
) -> i32 {
    let operation = |ctx: &Invocation| {
        disjoint(object(out)?, object(input)?)?;
        // SAFETY: caller retains the initialized strong Handle object.
        let value = unsafe { read_handle(input)? };
        let pin = authenticate(ctx, expected, &value, true)?.ok_or(122)?;
        disjoint(object(out)?, control_region(&pin)?)?;
        // SAFETY: the authenticated Pin retains the original complete allocation
        // pointer; the source strong loan keeps the returned payload storage live.
        let payload = unsafe { Control::payload(pin.control) }.cast_const();
        // SAFETY: out is caller-owned live exclusive pointer storage and was
        // preflighted disjoint. The caller's original strong loan outlasts Pin.
        unsafe { ptr::write(out, payload) };
        Ok(())
    };
    // SAFETY: caller retains the open context throughout resolution.
    unsafe { call(ctx, operation) }
}

// The retirement winner exclusively owns each preallocated frame. Parents keep
// their operation pin and implicit weak until the complete child continuation
// finishes. Child links replace recursion and an allocating work queue.
/// # Safety
/// Value denotes exactly one authentic affine obligation consumed by this call.
/// Caller holds the ABI permit. Returned Pin, if any, exclusively owns the
/// retirement continuation until drain completes (or inventory is quarantined).
unsafe fn consume<'a>(
    ctx: &'a Invocation,
    expected: u32,
    value: &Handle,
) -> Result<Option<Pin<'a>>> {
    let strong = match row(ctx, expected)?.kind {
        1 => true,
        2 => false,
        _ => return Err(122),
    };
    let Some(pin) = authenticate(ctx, expected, value, strong)? else {
        return Ok(None);
    };
    let c = pin.control();
    if strong {
        // SAFETY: authentication pins and confines the header; the caller gives
        // exactly one strong obligation, and only old=1 wins payload retirement.
        if unsafe { c.counts.decrement(false)? } {
            c.phase.store(RETIRING, Ordering::Release);
            let g = group(ctx, c.group).map_err(|_| 126)?;
            let r = row(ctx, g.payload_row).map_err(|_| 126)?;
            // SAFETY: the unique retirement winner exclusively owns the reserved
            // frame and parent link; its implicit weak and Pin keep storage live.
            unsafe {
                ptr::write_bytes(Control::frame(pin.control), 0, r.frame_size as usize);
                *c.retire_parent.get() = ptr::null_mut();
            }
            return Ok(Some(pin));
        }
    } else {
        // SAFETY: authentic weak is consumed once under its header Pin; Local
        // confinement is established even when the payload is already dead.
        if unsafe { c.counts.decrement(true)? } {
            // SAFETY: last weak still owns this operation Pin through bookkeeping.
            unsafe { mark_pending(ctx, c)? };
        }
    }
    Ok(None)
}
/// # Safety
/// Root is the unique retirement Pin returned by consume. Caller holds an ABI
/// permit and drives no other cursor for this root/descendants. Every suspended
/// parent keeps its Pin and implicit weak; transferred child Pins are resumed
/// exactly once and released only after their payload continuation completes.
unsafe fn drain(ctx: &Invocation, root: &Pin<'_>, exclusive: bool) -> Result<()> {
    let mut current = root.control;
    loop {
        // SAFETY: current is root's held Pin or a child Pin transferred into the
        // continuation chain; no registry slot can free/reuse it before resumption.
        let c = unsafe { &*current };
        let g = group(ctx, c.group).map_err(|_| 126)?;
        let r = row(ctx, g.payload_row).map_err(|_| 126)?;
        // SAFETY: this unique retirement cursor exclusively owns the reserved
        // row frame and active payload; descriptor/code remain retained by ctx.
        let action = unsafe {
            step(
                r,
                g.payload_row,
                Control::payload(current),
                Control::frame(current),
            )?
        };
        match action.opcode {
            0 => {
                // SAFETY: only this retirement cursor accesses its parent link.
                let parent = unsafe { *c.retire_parent.get() };
                // SAFETY: Done completed every child/action under the retained Pin
                // and implicit weak; only this winner discharges that weak.
                if exclusive {
                    c.phase.store(DESTROYED, Ordering::Release);
                    return Ok(());
                }
                unsafe { finish_payload(ctx, c, false)? };
                if current == root.control {
                    return Ok(());
                }
                let pin = Pin {
                    ctx,
                    control: current,
                    index: c.slot as usize - 1,
                };
                drop(pin);
                current = parent;
                if current.is_null() {
                    return Err(126);
                }
            }
            1 => {
                if exclusive {
                    // All controls remain inventoried until every payload cursor
                    // finishes. Nested aliases need no count claim during close.
                    continue;
                }
                // SAFETY: row-bound glue reports the exact nested affine
                // obligation once; its parent payload stays pinned and suspended.
                if let Some(child) =
                    unsafe { consume(ctx, action.expected_row, &action.handle) }.map_err(|_| 126)?
                {
                    // SAFETY: newly won child's exclusive retirement link is
                    // reserved; child's Pin and suspended parent Pin both remain.
                    unsafe { *child.control().retire_parent.get() = current };
                    current = child.control;
                    std::mem::forget(child);
                }
            }
            2 => ctx
                .octet(action.octet, action.octet_kind, true)
                .map_err(|_| 126)?,
            3 => ctx.buffer(action.octet, true).map_err(|_| 126)?,
            _ => return Err(126),
        }
    }
}
/// Consume one strong/weak obligation, with iterative final-strong cleanup.
///
/// # Safety
/// Ctx and initialized input Handle storage remain live for this call; input
/// denotes exactly one authentic affine obligation (including typed-empty weak).
/// The consumed strong has no source loans. Local obligations remain confined.
/// Source must not retry a successful release or retry cleanup after status 126.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_shared_release_v1(
    ctx: *mut Invocation,
    expected: u32,
    input: *const Handle,
) -> i32 {
    let operation = |ctx: &Invocation| {
        // SAFETY: caller retains the initialized input object throughout the call.
        let value = unsafe { read_handle(input)? };
        // SAFETY: caller transfers exactly one authentic unloaned obligation;
        // authentication pins/confines its header before the count mutation.
        if let Some(pin) = unsafe { consume(ctx, expected, &value)? } {
            // SAFETY: consume returned the unique retirement Pin and reserved
            // continuation; this operation keeps its ABI permit through draining.
            unsafe { drain(ctx, &pin, false)? };
        }
        Ok(())
    };
    // SAFETY: caller retains the open context throughout cleanup.
    unsafe { call(ctx, operation) }
}
/// Consume one ordinary generated value through the same closed cleanup driver.
///
/// # Safety
/// Ctx remains open. Value/frame are live Span descriptors for the exact row and
/// exclusive reserved target storage, disjoint from descriptors and each other.
/// Value's active owning leaves are authentic unloaned affine obligations; no
/// other code may drop/move/mutate them. Frame exists before cleanup starts.
/// Generated callbacks satisfy DropStep; failure after consumption is terminal.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_shared_drop_value_v1(
    ctx: *mut Invocation,
    index: u32,
    value: *const Span,
    frame: *const Span,
) -> i32 {
    let operation = |ctx: &Invocation| {
        let r = row(ctx, index)?;
        // SAFETY: caller retains complete initialized row storage exclusively.
        let (value_span, value_region) = unsafe { span(value, r.size, r.align)? };
        // SAFETY: caller reserves live exclusive row continuation storage.
        let (frame_span, frame_region) = unsafe { span(frame, r.frame_size, r.frame_align)? };
        disjoint(value_region, frame_region)?;
        disjoint(value_region, object(frame)?)?;
        disjoint(frame_region, object(value)?)?;
        // SAFETY: row-sized scratch is live/exclusive and preflighted disjoint.
        unsafe { ptr::write_bytes(frame_span.data, 0, r.frame_size as usize) };
        loop {
            // SAFETY: exact row payload and exclusive continuation remain live
            // through this operation's ABI permit; only actual active arms read.
            let action = unsafe { step(r, index, value_span.data, frame_span.data)? };
            match action.opcode {
                0 => return Ok(()),
                1 => {
                    // SAFETY: generated action transfers this exact child
                    // obligation once; parent storage remains live and suspended.
                    if let Some(pin) = unsafe { consume(ctx, action.expected_row, &action.handle) }
                        .map_err(|_| 126)?
                    {
                        // SAFETY: consume grants the unique reserved child cursor;
                        // ABI permit and parent storage last through completion.
                        unsafe { drain(ctx, &pin, false)? };
                    }
                }
                2 => ctx
                    .octet(action.octet, action.octet_kind, true)
                    .map_err(|_| 126)?,
                3 => ctx.buffer(action.octet, true).map_err(|_| 126)?,
                _ => return Err(126),
            }
        }
    };
    // SAFETY: caller retains the live open context throughout ordinary cleanup.
    unsafe { call(ctx, operation) }
}

/// Called only after every ABI permit and heap/output guard has left. This
/// deliberately leaks partial inventory until process exit; it never traverses
/// payloads, runs glue, frees contexts, or reuses an identity.
pub(super) fn terminal_prepare() {
    // Block new readers before waiting for exclusivity, regardless of the OS
    // reader/writer priority policy. Existing coherent operations may finish.
    STOPPING.store(true, Ordering::Release);
    let _exclusive = STOP
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    POISON.store(true, Ordering::Release);
    let contexts = CONTEXTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut current = contexts.0;
    while !current.is_null() {
        // SAFETY: exclusive STOP halts all ABI users; CONTEXTS retains each
        // initialized linked invocation and prevents close/unlink/free.
        let ctx = unsafe { &*current };
        ctx.failed.store(true, Ordering::Release);
        let mut reg = ctx
            .registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for slot in &mut reg.slots {
            if !slot.control.is_null() {
                // SAFETY: occupied registry slots retain initialized Control
                // allocations, including unpublished/pending inventory; no ABI
                // operation or Pin drop can reclaim them under exclusive STOP.
                unsafe { (*slot.control).phase.store(QUARANTINED, Ordering::Release) };
                slot.published = false;
                slot.pending = false;
            }
        }
        // SAFETY: CONTEXTS retains the complete list and guards every next link.
        current = unsafe { *ctx.next.get() };
    }
}
