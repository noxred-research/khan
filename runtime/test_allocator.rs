// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! One allocator for reference evaluator and native heap tests. Counting and
//! injected failure state are thread local; production never includes this file.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    /// The evaluator counts only allocations after its diagnostic is published.
    pub(crate) static TRACK: Cell<bool> = const { Cell::new(false) };
    pub(crate) static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
    static TRACK_RETAINED_BYTES: Cell<bool> = const { Cell::new(false) };
    static RETAINED_BYTES: Cell<i128> = const { Cell::new(0) };
    /// The evaluator's fallible-boundary tests reject exactly one next call.
    pub(crate) static FAIL_NEXT: Cell<bool> = const { Cell::new(false) };
    static STATE: Cell<State> = const { Cell::new(State { until_failure: None, total: 0 }) };
}
#[derive(Clone, Copy)]
struct State {
    until_failure: Option<usize>,
    total: usize,
}
struct Allocator;
#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

fn permit() -> bool {
    if TRACK.try_with(Cell::get).unwrap_or(false) {
        let _ = ALLOCATIONS.try_with(|count| count.set(count.get().saturating_add(1)));
    }
    let fail_once = FAIL_NEXT
        .try_with(|flag| flag.replace(false))
        .unwrap_or(false);
    STATE
        .try_with(|cell| {
            let mut state = cell.get();
            state.total = state.total.saturating_add(1);
            let permitted = match state.until_failure {
                None => true,
                Some(0) => false,
                Some(n) => {
                    state.until_failure = Some(n - 1);
                    true
                }
            };
            cell.set(state);
            permitted && !fail_once
        })
        .unwrap_or(!fail_once)
}

fn track_retained_bytes(delta: i128) {
    if TRACK_RETAINED_BYTES.try_with(Cell::get).unwrap_or(false) {
        let _ = RETAINED_BYTES.try_with(|bytes| {
            bytes.set(bytes.get().saturating_add(delta));
        });
    }
}
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if permit() {
            let pointer = unsafe { System.alloc(layout) };
            if !pointer.is_null() {
                track_retained_bytes(layout.size() as i128);
            }
            pointer
        } else {
            std::ptr::null_mut()
        }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if permit() {
            let pointer = unsafe { System.alloc_zeroed(layout) };
            if !pointer.is_null() {
                track_retained_bytes(layout.size() as i128);
            }
            pointer
        } else {
            std::ptr::null_mut()
        }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if permit() {
            let pointer = unsafe { System.realloc(ptr, layout, size) };
            if !pointer.is_null() {
                track_retained_bytes(size as i128 - layout.size() as i128);
            }
            pointer
        } else {
            std::ptr::null_mut()
        }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        track_retained_bytes(-(layout.size() as i128));
        unsafe { System.dealloc(ptr, layout) }
    }
}
/// Persistent failure after `n` calls; clear before formatting test assertions.
pub(crate) fn fail_after(n: Option<usize>) {
    STATE.with(|cell| {
        let mut state = cell.get();
        state.until_failure = n;
        cell.set(state);
    });
}
pub(crate) struct NoAlloc {
    before: usize,
}
impl NoAlloc {
    pub(crate) fn new() -> Self {
        Self {
            before: STATE.with(|cell| cell.get().total),
        }
    }
}
impl Drop for NoAlloc {
    fn drop(&mut self) {
        assert_eq!(
            STATE.with(|cell| cell.get().total),
            self.before,
            "allocation during commit/drain"
        );
    }
}

/// Measures successful allocation sizes minus deallocation sizes on this thread.
/// Allocations made before this scope can produce a negative delta when freed.
pub(crate) struct RetainedBytes {
    _thread: std::marker::PhantomData<*mut ()>,
}

impl RetainedBytes {
    pub(crate) fn new() -> Self {
        assert!(!TRACK_RETAINED_BYTES.with(Cell::get));
        RETAINED_BYTES.with(|bytes| bytes.set(0));
        TRACK_RETAINED_BYTES.with(|tracking| tracking.set(true));
        Self {
            _thread: std::marker::PhantomData,
        }
    }

    pub(crate) fn bytes(&self) -> i128 {
        RETAINED_BYTES.with(Cell::get)
    }
}

impl Drop for RetainedBytes {
    fn drop(&mut self) {
        TRACK_RETAINED_BYTES.with(|tracking| tracking.set(false));
    }
}
