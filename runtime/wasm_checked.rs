// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Private checked Wasm runtime. Only authenticated generated code calls callbacks.
#![allow(dead_code)]
#[cfg(all(khan_wasm_atomic, not(target_feature = "atomics")))]
compile_error!("Atomic checked runtime requires real Wasm atomics and rebuilt matching std");
#[cfg(all(
    not(khan_wasm_atomic),
    target_feature = "atomics",
    target_arch = "wasm32"
))]
compile_error!("Local checked runtime must not enable Wasm atomics");
use std::alloc::{Layout, alloc, dealloc};
use std::ffi::c_void;
use std::fmt::{self, Write as _};
use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
mod buffer_heap;
use buffer_heap::{Heap, OctetKind};
mod scalar_text;
use scalar_text::ScalarText;
mod native {
    include!("shared_kernel.rs");
    include!("shared_checked.rs");
}
#[repr(C)]
pub struct SourceRange {
    start: u32,
    end: u32,
}
#[cfg(test)]
mod test_allocator;
mod wasm_checked_callbacks;
#[cfg(test)]
mod wasm_checked_tests;
#[cfg(not(test))]
const TARGET_TRIPLE: &str = env!("KHAN_SHARED_TARGET_TRIPLE");
#[cfg(not(test))]
const TARGET_LAYOUT: &str = env!("KHAN_SHARED_TARGET_DATALAYOUT");
#[cfg(test)]
const TARGET_TRIPLE: &str = "test-native-triple";
#[cfg(test)]
const TARGET_LAYOUT: &str = "test-native-layout";

const MAX_STEPS: u64 = 10_000_000;
const MAX_DEPTH: u32 = 16;
const MAX_OUTPUT: usize = 1_048_576;
const MAX_INPUTS: usize = 16_384;
const CHUNK: usize = scalar_text::CAPACITY;
static BOOTSTRAP_STATUS: AtomicI32 = AtomicI32::new(0);
static ACTIVE_CONTEXT: AtomicUsize = AtomicUsize::new(0);
#[cfg(khan_wasm_atomic)]
const BOOTSTRAP_BYTES: usize = 9 * 1024 * 1024;
#[cfg(not(khan_wasm_atomic))]
const BOOTSTRAP_BYTES: usize = 64 * 1024;
#[repr(C, align(16))]
struct Bootstrap([u8; BOOTSTRAP_BYTES]);
static mut BOOTSTRAP: Bootstrap = Bootstrap([0; BOOTSTRAP_BYTES]);
static BOOTSTRAP_USED: AtomicUsize = AtomicUsize::new(0);

#[repr(C, align(8))]
#[derive(Default)]
pub struct Report {
    version: u32,
    status: u32,
    source: u32,
    start: u32,
    end: u32,
    flags: u32,
    error_offset: u64,
    steps: u64,
    output_bytes: u64,
    resource_bytes: u64,
    owners: u32,
    views: u32,
}
const _: () = {
    assert!(std::mem::size_of::<Report>() == 64);
    assert!(std::mem::align_of::<Report>() == 8);
};
struct Context {
    // The hook address never changes. Each operation takes its own heap lock.
    heap: Mutex<Heap>,
    shared: *mut native::Invocation,
    sources: &'static [SourceRange],
    inputs: Vec<u64>,
    outputs: Vec<u64>,
    report: Report,
    output: String,
    max_output: usize,
    max_steps: u64,
    max_depth: u32,
    resource_limit: usize,
    handle_limit: usize,
    steps: u64,
    depth: u32,
    start: u32,
    end: u32,
    failure: i32,
    uncertain: bool,
    finished: bool,
}
impl Context {
    fn heap<T>(&self, operation: impl FnOnce(&mut Heap) -> Result<T, i32>) -> Result<T, i32> {
        operation(&mut *self.heap.lock().map_err(|_| 125)?)
    }
    fn fail(&mut self, code: i32) {
        let code = match code {
            1..=5 | 12 | 100..=102 | 104..=106 | 120..=126 | 201..=204 => code,
            _ => 106,
        };
        if matches!(code, 125 | 126) {
            self.uncertain = true;
        }
        if self.failure == 0 {
            self.failure = code;
            self.report.status = code as u32;
            let source = self
                .sources
                .partition_point(|range| range.start <= self.start)
                .checked_sub(1)
                .and_then(|i| self.sources.get(i).map(|range| (i, range)))
                .filter(|(_, range)| {
                    self.start <= self.end && self.start <= range.end && self.end <= range.end
                });
            if let Some((index, source)) = source {
                self.report.source = index as u32;
                self.report.start = self.start - source.start;
                self.report.end = self.end - source.start;
            } else {
                self.report.source = u32::MAX;
                self.report.start = 0;
                self.report.end = 0;
            }
            if code == 202 {
                match self.heap(|heap| Ok(heap.octet_failure_offset())) {
                    Ok(Some(offset)) => {
                        self.report.error_offset = offset as u64;
                        self.report.flags |= 1;
                    }
                    Err(_) => self.uncertain = true,
                    _ => {}
                }
            }
        }
    }
    fn emit_chunk(&mut self, text: &str) -> Result<(), i32> {
        if text.len() > CHUNK {
            return Err(106);
        }
        if text.len() > self.max_output.saturating_sub(self.output.len()) {
            return Err(102);
        }
        // SAFETY: immutable complete UTF-8 chunk remains live through synchronous
        // acknowledgement. No heap, kernel, registry or output lock is held.
        if unsafe { khan_wasm_output_v1(text.as_ptr(), text.len() as u32) } != 0 {
            return Err(104);
        }
        // Capacity was reserved before source entry; failed chunks never commit.
        self.output.push_str(text);
        Ok(())
    }
    fn emit(&mut self, value: impl fmt::Display, newline: u8) -> Result<(), i32> {
        if newline > 1 {
            return Err(106);
        }
        let mut text = ScalarText {
            bytes: [0; CHUNK],
            length: 0,
        };
        write!(text, "{value}").map_err(|_| 102)?;
        if newline != 0 {
            text.write_char('\n').map_err(|_| 102)?;
        }
        self.emit_chunk(std::str::from_utf8(&text.bytes[..text.length]).map_err(|_| 106)?)
    }
    fn finish(&mut self) -> i32 {
        if self.finished {
            return self.failure;
        }
        // A terminal invariant failure cannot authorize speculative traversal.
        if self.depth != 0 {
            self.fail(125);
        }
        if !self.uncertain && !self.shared.is_null() {
            let invocation = self.shared;
            // SAFETY: entry returned, every frame, loan, callback and pin ended.
            // Immutable hook data and generated artifact remain live throughout.
            let status = unsafe {
                native::checked_close(
                    invocation,
                    native::CheckedClosePolicy::RetainInvocationOnError,
                )
            };
            if status == 0 {
                self.shared = ptr::null_mut();
            } else {
                self.uncertain = true;
                self.fail(status);
            }
        }
        if !self.uncertain {
            if let Err(code) = self.heap(|heap| {
                heap.drain_with(|_| {});
                Ok(())
            }) {
                self.fail(code);
            }
        }
        match self.heap(|heap| {
            Ok((
                heap.live_bytes(),
                heap.live_handles(),
                heap.live_octet_views(),
            ))
        }) {
            Ok((bytes, owners, views)) => {
                self.report.resource_bytes = bytes as u64;
                self.report.owners = owners as u32;
                self.report.views = views as u32;
            }
            Err(code) => self.fail(code),
        }
        if self.uncertain {
            self.report.flags |= 2;
        }
        self.report.status = self.failure as u32;
        self.report.steps = self.steps;
        self.report.output_bytes = self.output.len() as u64;
        if self.failure != 0 || self.uncertain {
            self.outputs.fill(0);
        }
        self.finished = true;
        self.failure
    }
}
#[cfg(not(test))]
#[link(wasm_import_module = "env")]
unsafe extern "C" {
    fn khan_wasm_output_v1(address: *const u8, length: u32) -> i32;
}
#[cfg(test)]
unsafe fn khan_wasm_output_v1(address: *const u8, length: u32) -> i32 {
    // SAFETY: tests exercise the same complete extent supplied by emit_chunk.
    wasm_checked_tests::acknowledge(unsafe { std::slice::from_raw_parts(address, length as usize) })
}
fn context<'a>(pointer: *mut c_void) -> Option<&'a mut Context> {
    if pointer.is_null() || ACTIVE_CONTEXT.load(Ordering::Acquire) != pointer as usize {
        return None;
    }
    // SAFETY: private loader serializes entry/lifecycle calls. Generated callbacks
    // borrow only this executing Worker's context, never another Worker's state.
    Some(unsafe { &mut *pointer.cast::<Context>() })
}
fn callback<T: Default>(
    pointer: *mut c_void,
    cleanup: bool,
    operation: impl FnOnce(&mut Context) -> Result<T, i32>,
) -> T {
    let Some(context) = context(pointer) else {
        return T::default();
    };
    if context.finished || context.uncertain || (!cleanup && context.failure != 0) {
        return T::default();
    }
    match operation(context) {
        Ok(value) => value,
        Err(code) => {
            if cleanup {
                context.uncertain = true;
            }
            context.fail(code);
            T::default()
        }
    }
}
fn cells(capacity: usize) -> Result<Vec<u64>, i32> {
    let mut cells = Vec::new();
    cells.try_reserve_exact(capacity.max(1)).map_err(|_| 105)?;
    cells.resize(capacity, 0);
    Ok(cells)
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_context_new_v1(
    steps: u64,
    depth: u32,
    resource_bytes: u32,
    handles: u32,
    output_bytes: u32,
    input_capacity: u32,
    output_capacity: u32,
) -> *mut c_void {
    BOOTSTRAP_STATUS.store(0, Ordering::Release);
    if ACTIVE_CONTEXT
        .compare_exchange(0, usize::MAX, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        BOOTSTRAP_STATUS.store(125, Ordering::Release);
        return ptr::null_mut();
    }
    let create = || -> Result<*mut Context, i32> {
        if steps > MAX_STEPS
            || depth > MAX_DEPTH
            || resource_bytes as usize > buffer_heap::MAX_BYTES
            || handles as usize > buffer_heap::MAX_HANDLES
            || output_bytes as usize > MAX_OUTPUT
            || input_capacity as usize > MAX_INPUTS
            || output_capacity > 1
        {
            return Err(105);
        }
        let heap = Heap::with_limits(resource_bytes as usize, handles as usize)?;
        let mut output = String::new();
        output
            .try_reserve_exact(output_bytes as usize)
            .map_err(|_| 105)?;
        let inputs = cells(input_capacity as usize)?;
        let outputs = cells(output_capacity as usize)?;
        // SAFETY: allocate exact nonzero Context layout and test failure before write.
        let pointer = unsafe { alloc(Layout::new::<Context>()) }.cast::<Context>();
        if pointer.is_null() {
            return Err(105);
        }
        // SAFETY: unique correctly aligned allocation is initialized exactly once.
        unsafe {
            pointer.write(Context {
                heap: Mutex::new(heap),
                shared: ptr::null_mut(),
                sources: &[],
                inputs,
                outputs,
                report: Report {
                    version: 1,
                    source: u32::MAX,
                    ..Report::default()
                },
                output,
                max_output: output_bytes as usize,
                max_steps: steps,
                max_depth: depth,
                resource_limit: resource_bytes as usize,
                handle_limit: handles as usize,
                steps: 0,
                depth: 0,
                start: 0,
                end: 0,
                failure: 0,
                uncertain: false,
                finished: false,
            });
        }
        Ok(pointer)
    };
    match create() {
        Ok(pointer) => {
            ACTIVE_CONTEXT.store(pointer as usize, Ordering::Release);
            pointer.cast()
        }
        Err(code) => {
            ACTIVE_CONTEXT.store(0, Ordering::Release);
            BOOTSTRAP_STATUS.store(code, Ordering::Release);
            ptr::null_mut()
        }
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_context_inputs_v1(pointer: *mut c_void) -> *mut u64 {
    context(pointer).map_or(ptr::null_mut(), |c| c.inputs.as_mut_ptr())
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_context_outputs_v1(pointer: *mut c_void) -> *mut u64 {
    context(pointer).map_or(ptr::null_mut(), |c| c.outputs.as_mut_ptr())
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_context_report_v1(pointer: *mut c_void) -> *const Report {
    context(pointer).map_or(ptr::null(), |c| {
        if !c.finished {
            c.report.steps = c.steps;
            c.report.output_bytes = c.output.len() as u64;
            match c.heap(|heap| {
                Ok((
                    heap.live_bytes(),
                    heap.live_handles(),
                    heap.live_octet_views(),
                ))
            }) {
                Ok((bytes, owners, views)) => {
                    c.report.resource_bytes = bytes as u64;
                    c.report.owners = owners as u32;
                    c.report.views = views as u32;
                }
                Err(code) => c.fail(code),
            }
            if c.uncertain {
                c.report.flags |= 2;
            }
        }
        &c.report
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_context_finish_v1(pointer: *mut c_void) -> i32 {
    context(pointer).map_or(125, |c| c.finish())
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_context_drop_v1(pointer: *mut c_void) -> i32 {
    let Some(c) = context(pointer) else {
        return 125;
    };
    if !c.finished {
        return 125;
    }
    if c.uncertain {
        // Retain potentially referenced heap, controls and hook address. Host must
        // quarantine full instance reservation until independent quiescence.
        return if c.failure == 0 { 125 } else { c.failure };
    }
    ACTIVE_CONTEXT.store(0, Ordering::Release);
    // SAFETY: finish ended all users and successful close unlinked counted state.
    unsafe {
        ptr::drop_in_place(pointer.cast::<Context>());
        dealloc(pointer.cast(), Layout::new::<Context>());
    }
    0
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_bootstrap_status_v1() -> i32 {
    BOOTSTRAP_STATUS.load(Ordering::Acquire)
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_bootstrap_alloc_v1(bytes: u32, alignment: u32) -> *mut u8 {
    let alignment = alignment as usize;
    if bytes == 0 || !alignment.is_power_of_two() || alignment > 65536 {
        BOOTSTRAP_STATUS.store(105, Ordering::Release);
        return ptr::null_mut();
    }
    let base = (&raw mut BOOTSTRAP).cast::<u8>() as usize;
    let mut used = BOOTSTRAP_USED.load(Ordering::Acquire);
    loop {
        let Some(start) = base
            .checked_add(used)
            .and_then(|p| p.checked_add(alignment - 1))
            .map(|p| p & !(alignment - 1))
        else {
            BOOTSTRAP_STATUS.store(105, Ordering::Release);
            return ptr::null_mut();
        };
        let Some(end) = start
            .checked_sub(base)
            .and_then(|n| n.checked_add(bytes as usize))
            .filter(|n| *n <= BOOTSTRAP_BYTES)
        else {
            BOOTSTRAP_STATUS.store(105, Ordering::Release);
            return ptr::null_mut();
        };
        match BOOTSTRAP_USED.compare_exchange_weak(used, end, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return start as *mut u8,
            Err(current) => used = current,
        }
    }
}
