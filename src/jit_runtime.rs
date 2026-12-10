//! Invocation-local checked native callbacks. The sole caller is the admitted ORC
//! wrapper; no context pointer, token, or callback address is a public guest ABI.

use crate::abi_errors::{self, AbiError, Origin};
use crate::{Diagnostic, Span, eval::RunLimits};
use std::ffi::c_void;
use std::fmt::{self, Write as _};
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
#[path = "../runtime/buffer_heap.rs"]
#[cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "Unregistered standalone partial and returned-view helpers share this heap."
    )
)]
mod buffer_heap;
use buffer_heap::Heap;
#[path = "../runtime/scalar_text.rs"]
mod scalar_text;
use scalar_text::ScalarText;
#[path = "jit_shared_runtime.rs"]
mod jit_shared_runtime;
#[allow(
    dead_code,
    reason = "Standalone entry points share the counted kernel."
)]
mod shared_native {
    include!("../runtime/shared_kernel.rs");
    include!("../runtime/shared_checked.rs");
}
use jit_shared_runtime::*;

const MAX_CALL_DEPTH: usize = 16;
const MAX_STEPS: usize = 10_000_000;
const MAX_OUTPUT_BYTES: usize = 1_048_576;
pub(crate) const MAX_OUTPUT_CHUNK_BYTES: usize = scalar_text::CAPACITY;
const MAX_TRACE: usize = 4096;

pub(crate) struct RuntimeContext<'a> {
    heap: Heap,
    shared: *mut shared_native::Invocation,
    output: String,
    writer: Option<&'a mut dyn Write>,
    max_output: usize,
    max_steps: usize,
    max_depth: usize,
    steps: usize,
    depth: usize,
    span: Span,
    failure: Option<(i32, Span)>,
    releases: Vec<usize>,
    trace_truncated: bool,
    observed_trace: usize,
    #[cfg(test)]
    shared_count_limit: usize,
}
impl<'a> RuntimeContext<'a> {
    pub(crate) fn new(limits: &RunLimits) -> Result<Self, Diagnostic> {
        Self::with_writer(limits, None)
    }
    pub(crate) fn with_writer(
        limits: &RunLimits,
        writer: Option<&'a mut dyn Write>,
    ) -> Result<Self, Diagnostic> {
        let mut output = String::new();
        let max_output = limits.max_output_bytes.min(MAX_OUTPUT_BYTES);
        output
            .try_reserve_exact(max_output)
            .map_err(|_| runtime_diagnostic(105, Span::default()))?;
        let mut releases = Vec::new();
        releases
            .try_reserve_exact(MAX_TRACE)
            .map_err(|_| runtime_diagnostic(105, Span::default()))?;
        let heap_limit = limits.max_heap_bytes.min(buffer_heap::MAX_BYTES);
        let mut heap = if heap_limit == buffer_heap::MAX_BYTES {
            Heap::new()
        } else {
            Heap::with_limits(heap_limit, buffer_heap::MAX_HANDLES)
        }
        .map_err(|code| runtime_diagnostic(code, Span::default()))?;
        heap.release_trace_begin();
        Ok(Self {
            heap,
            shared: std::ptr::null_mut(),
            output,
            writer,
            max_output,
            max_steps: limits.max_steps.min(MAX_STEPS),
            max_depth: limits.max_call_depth.min(MAX_CALL_DEPTH),
            steps: 0,
            depth: 0,
            span: Span::default(),
            failure: None,
            releases,
            trace_truncated: false,
            observed_trace: 0,
            #[cfg(test)]
            shared_count_limit: isize::MAX as usize,
        })
    }
    pub(crate) fn as_opaque_ptr(&mut self) -> *mut c_void {
        (self as *mut Self).cast()
    }
    #[cfg(test)]
    pub(crate) fn set_shared_count_limit_for_test(&mut self, limit: usize) {
        assert!(
            self.shared.is_null(),
            "count ceiling is fixed before shared entry"
        );
        self.shared_count_limit = limit.clamp(1, isize::MAX as usize);
    }
    /// Complete emitted chunks. A failing supplied writer can have observed a
    /// shorter physical prefix of the failing chunk, which remains in that writer.
    pub(crate) fn output(&self) -> &str {
        &self.output
    }
    pub(crate) fn steps(&self) -> usize {
        self.steps
    }
    pub(crate) fn diagnostic(&self) -> Option<Diagnostic> {
        self.failure.map(|(code, span)| {
            if code == 202 {
                Diagnostic::new(
                    "TX102",
                    format!(
                        "invalid UTF-8 at byte {}",
                        self.heap.octet_failure_offset().unwrap_or(0)
                    ),
                    span,
                )
            } else {
                runtime_diagnostic(code, span)
            }
        })
    }
    pub(crate) fn releases(&self) -> &[usize] {
        &self.releases
    }
    pub(crate) fn trace_truncated(&self) -> bool {
        self.trace_truncated
    }
    pub(crate) fn live_bytes(&self) -> usize {
        self.heap.live_bytes()
    }
    pub(crate) fn live_handles(&self) -> usize {
        self.heap.live_handles()
    }
    pub(crate) fn finish_cleanup(&mut self) {
        if !self.shared.is_null() {
            let invocation = std::mem::replace(&mut self.shared, std::ptr::null_mut());
            // SAFETY: generated code has returned; no guest frame, loan or pin
            // survives. Artifact/code remain held by the synchronous host.
            let status = unsafe {
                shared_native::checked_set_heap(invocation, (&mut self.heap as *mut Heap).cast());
                shared_native::checked_close(
                    invocation,
                    shared_native::CheckedClosePolicy::DrainOwnedInventory,
                )
            };
            if status != 0 {
                self.fail(status, self.span);
            }
        }
        self.heap.drain_with(|_| {});
        self.sync_trace();
    }
    fn sync_trace(&mut self) {
        let count = self.heap.release_trace_count();
        while self.observed_trace < count {
            let bytes = self.heap.release_trace_bytes_at(self.observed_trace as i64) as usize;
            self.record_release(bytes);
            self.observed_trace += 1;
        }
        self.trace_truncated |= self.heap.release_trace_overflow();
    }
    fn fail(&mut self, code: i32, span: Span) {
        if self.failure.is_none() {
            self.failure = Some((normalize_code(code), span));
        }
    }
    fn emit(&mut self, value: impl fmt::Display, newline: u8) -> Result<(), i32> {
        if newline > 1 {
            return Err(106);
        }
        let mut text = ScalarText {
            bytes: [0; MAX_OUTPUT_CHUNK_BYTES],
            length: 0,
        };
        write!(text, "{value}").map_err(|_| 102)?;
        if newline != 0 {
            text.write_char('\n').map_err(|_| 102)?;
        }
        if text.length > self.max_output.saturating_sub(self.output.len()) {
            return Err(102);
        }
        let bytes = &text.bytes[..text.length];
        // Reservation was made before entering generated code; no allocation is
        // needed here. Stream prefixes survive a later I/O failure or trap.
        if let Some(writer) = &mut self.writer {
            writer.write_all(bytes).map_err(|_| 104)?;
        }
        self.output
            .push_str(std::str::from_utf8(bytes).map_err(|_| 106)?);
        Ok(())
    }
    fn record_release(&mut self, bytes: usize) {
        if self.releases.len() < MAX_TRACE {
            self.releases.push(bytes);
        } else {
            self.trace_truncated = true;
        }
    }
}
impl Drop for RuntimeContext<'_> {
    fn drop(&mut self) {
        self.finish_cleanup();
    }
}
/// The row of a runtime or Wasm-side code; any other value is the stale/invalid-ownership row (R106).
fn runtime_row(code: i32) -> &'static AbiError {
    u32::try_from(code)
        .ok()
        .and_then(abi_errors::lookup)
        .filter(|row| row.origin != Origin::Binding)
        .or_else(|| abi_errors::lookup(106))
        .expect("the ABI error table has a row for R106")
}
fn normalize_code(code: i32) -> i32 {
    i32::try_from(runtime_row(code).code).expect("table codes fit i32")
}
fn runtime_diagnostic(code: i32, span: Span) -> Diagnostic {
    let row = runtime_row(code);
    Diagnostic::new(
        row.diagnostic.expect("runtime rows carry a diagnostic"),
        row.message,
        span,
    )
}
// Context pointers are minted by the synchronous host invocation and never
// accepted as a public API input. All callbacks finish before that borrow ends.
fn context<'a>(pointer: *mut c_void) -> Option<&'a mut RuntimeContext<'a>> {
    if pointer.is_null() {
        return None;
    }
    // SAFETY: the trusted wrapper exclusively owns this valid context during
    // its synchronous call. No callback stores or returns this reference.
    Some(unsafe { &mut *pointer.cast::<RuntimeContext<'a>>() })
}
fn callback<T: Default>(
    pointer: *mut c_void,
    panic_code: i32,
    operation: impl FnOnce(&mut RuntimeContext<'_>) -> Result<T, i32>,
) -> T {
    callback_inner(pointer, panic_code, false, operation)
}
fn cleanup_callback<T: Default>(
    pointer: *mut c_void,
    panic_code: i32,
    operation: impl FnOnce(&mut RuntimeContext<'_>) -> Result<T, i32>,
) -> T {
    callback_inner(pointer, panic_code, true, operation)
}
fn callback_inner<T: Default>(
    pointer: *mut c_void,
    panic_code: i32,
    cleanup: bool,
    operation: impl FnOnce(&mut RuntimeContext<'_>) -> Result<T, i32>,
) -> T {
    let Some(context) = context(pointer) else {
        return T::default();
    };
    if context.failure.is_some() && !cleanup {
        return T::default();
    }
    let value = match catch_unwind(AssertUnwindSafe(|| operation(context))) {
        Ok(Ok(value)) => value,
        Ok(Err(code)) => {
            context.fail(code, context.span);
            T::default()
        }
        Err(payload) => {
            context.fail(panic_code, context.span);
            // A supplied writer can panic with a custom payload whose Drop
            // also panics. Drop that first payload inside a second guard. Never
            // drop a secondary payload at the C boundary: its destructor is
            // arbitrary host code too. At most one secondary payload is leaked
            // for this failed invocation; the sticky error disables callbacks.
            if let Err(secondary) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
                std::mem::forget(secondary);
            }
            T::default()
        }
    };
    context.sync_trace();
    value
}
pub(crate) extern "C" fn khan_jit_tick(pointer: *mut c_void, start: i32, end: i32) -> i32 {
    callback(pointer, 106, |context| {
        context.span = Span::new(start as u32 as usize, end as u32 as usize);
        if context.steps >= context.max_steps {
            return Err(100);
        }
        context.steps += 1;
        Ok(())
    });
    khan_jit_status(pointer)
}
pub(crate) extern "C" fn khan_jit_enter(pointer: *mut c_void, start: i32, end: i32) -> i32 {
    callback(pointer, 106, |context| {
        context.span = Span::new(start as u32 as usize, end as u32 as usize);
        if context.depth >= context.max_depth {
            return Err(101);
        }
        context.depth += 1;
        Ok(())
    });
    khan_jit_status(pointer)
}
pub(crate) extern "C" fn khan_jit_leave(pointer: *mut c_void) {
    if let Some(context) = context(pointer) {
        if context.depth == 0 {
            context.fail(106, context.span);
        } else {
            context.depth -= 1;
        }
    }
}
pub(crate) extern "C" fn khan_jit_status(pointer: *mut c_void) -> i32 {
    context(pointer).map_or(106, |context| context.failure.map_or(0, |(code, _)| code))
}
pub(crate) extern "C" fn khan_jit_fail(pointer: *mut c_void, code: i32, start: i32, end: i32) {
    if let Some(context) = context(pointer) {
        context.fail(code, Span::new(start as u32 as usize, end as u32 as usize));
    }
}
macro_rules! printer {
    ($name:ident, $type:ty) => {
        pub(crate) extern "C" fn $name(pointer: *mut c_void, value: $type, newline: u8) {
            callback(pointer, 104, |context| context.emit(value, newline));
        }
    };
}
printer!(khan_jit_print_i64, i64);
printer!(khan_jit_print_i32, i32);
printer!(khan_jit_print_f32, f32);
printer!(khan_jit_print_f64, f64);
pub(crate) extern "C" fn khan_jit_print_bool(pointer: *mut c_void, value: u8, newline: u8) {
    callback(pointer, 104, |context| {
        if value > 1 {
            return Err(106);
        }
        context.emit(value != 0, newline)
    });
}
pub(crate) extern "C" fn khan_jit_buffer_new(pointer: *mut c_void, length: i64) -> i64 {
    callback(pointer, 106, |context| context.heap.allocate(length))
}
pub(crate) extern "C" fn khan_jit_buffer_move(pointer: *mut c_void, handle: i64) -> i64 {
    callback(pointer, 106, |context| context.heap.move_owner(handle))
}
pub(crate) extern "C" fn khan_jit_buffer_len(pointer: *mut c_void, handle: i64) -> i64 {
    callback(pointer, 106, |context| context.heap.length(handle))
}
pub(crate) extern "C" fn khan_jit_buffer_get(pointer: *mut c_void, handle: i64, index: i64) -> i64 {
    callback(pointer, 106, |context| context.heap.get(handle, index))
}
pub(crate) extern "C" fn khan_jit_buffer_set(
    pointer: *mut c_void,
    handle: i64,
    index: i64,
    value: i64,
) {
    callback(pointer, 106, |context| {
        context.heap.set(handle, index, value)
    });
}
pub(crate) extern "C" fn khan_jit_buffer_drop(pointer: *mut c_void, handle: i64, conditional: u8) {
    cleanup_callback(pointer, 106, |context| {
        if conditional > 1 {
            return Err(106);
        }
        context.heap.drop_owner(handle, conditional != 0)
    });
}
macro_rules! float_cast {
    ($name:ident, $float:ty, $int:ty, $minimum:expr, $maximum:expr) => {
        pub(crate) extern "C" fn $name(pointer: *mut c_void, value: $float) -> $int {
            callback(pointer, 106, |_| {
                let number = value as f64;
                if !number.is_finite() || !($minimum..$maximum).contains(&number.trunc()) {
                    return Err(4);
                }
                Ok(value as $int)
            })
        }
    };
}
float_cast!(khan_jit_cast_f32_i32, f32, i32, -2147483648.0, 2147483648.0);
float_cast!(khan_jit_cast_f64_i32, f64, i32, -2147483648.0, 2147483648.0);
float_cast!(
    khan_jit_cast_f32_i64,
    f32,
    i64,
    -9223372036854775808.0,
    9223372036854775808.0
);
float_cast!(
    khan_jit_cast_f64_i64,
    f64,
    i64,
    -9223372036854775808.0,
    9223372036854775808.0
);

/// Copy nonoverlapping aggregate storage emitted by the LLVM backend.
///
/// # Safety
/// For nonzero `length`, both pointers must be valid for `length` bytes.
/// The destination must be writable and must not overlap the source.
pub(crate) unsafe extern "C" fn compiler_memcpy(
    destination: *mut c_void,
    source: *const c_void,
    length: usize,
) -> *mut c_void {
    if length != 0 {
        // SAFETY: compiler-generated aggregate copies satisfy the pointer,
        // extent and nonoverlap requirements above.
        unsafe {
            std::ptr::copy_nonoverlapping(source.cast::<u8>(), destination.cast::<u8>(), length);
        }
    }
    destination
}

pub(crate) struct RuntimeSymbol {
    pub(crate) name: &'static str,
    pub(crate) address: usize,
    pub(crate) prototype: &'static str,
}
pub(crate) fn symbols() -> [RuntimeSymbol; 43] {
    macro_rules! symbol {
        ($name:ident,$prototype:literal) => {
            RuntimeSymbol {
                name: stringify!($name),
                address: $name as *const () as usize,
                prototype: $prototype,
            }
        };
    }
    [
        symbol!(khan_jit_tick, "i32 (ptr, i32, i32)"),
        symbol!(khan_jit_enter, "i32 (ptr, i32, i32)"),
        symbol!(khan_jit_leave, "void (ptr)"),
        symbol!(khan_jit_status, "i32 (ptr)"),
        symbol!(khan_jit_fail, "void (ptr, i32, i32, i32)"),
        symbol!(khan_jit_print_i64, "void (ptr, i64, i8 zeroext)"),
        symbol!(khan_jit_print_i32, "void (ptr, i32, i8 zeroext)"),
        symbol!(khan_jit_print_bool, "void (ptr, i8 zeroext, i8 zeroext)"),
        symbol!(khan_jit_print_f32, "void (ptr, float, i8 zeroext)"),
        symbol!(khan_jit_print_f64, "void (ptr, double, i8 zeroext)"),
        symbol!(khan_jit_buffer_new, "i64 (ptr, i64)"),
        symbol!(khan_jit_buffer_move, "i64 (ptr, i64)"),
        symbol!(khan_jit_buffer_len, "i64 (ptr, i64)"),
        symbol!(khan_jit_buffer_get, "i64 (ptr, i64, i64)"),
        symbol!(khan_jit_buffer_set, "void (ptr, i64, i64, i64)"),
        symbol!(khan_jit_buffer_drop, "void (ptr, i64, i8 zeroext)"),
        symbol!(khan_jit_cast_f32_i32, "i32 (ptr, float)"),
        symbol!(khan_jit_cast_f32_i64, "i64 (ptr, float)"),
        symbol!(khan_jit_cast_f64_i32, "i32 (ptr, double)"),
        symbol!(khan_jit_cast_f64_i64, "i64 (ptr, double)"),
        symbol!(khan_jit_shared_open_v1, "i32 (ptr, ptr)"),
        symbol!(khan_jit_shared_new_v1, "i32 (ptr, i32, ptr, ptr)"),
        symbol!(khan_jit_shared_retain_v1, "i32 (ptr, i32, ptr, ptr)"),
        symbol!(khan_jit_shared_downgrade_v1, "i32 (ptr, i32, ptr, ptr)"),
        symbol!(khan_jit_shared_weak_empty_v1, "i32 (ptr, i32, ptr)"),
        symbol!(khan_jit_shared_weak_retain_v1, "i32 (ptr, i32, ptr, ptr)"),
        symbol!(khan_jit_shared_upgrade_v1, "i32 (ptr, i32, ptr, i32, ptr)"),
        symbol!(
            khan_jit_shared_unwrap_v1,
            "i32 (ptr, i32, ptr, i32, ptr, ptr)"
        ),
        symbol!(khan_jit_shared_payload_v1, "i32 (ptr, i32, ptr, ptr)"),
        symbol!(khan_jit_shared_release_v1, "i32 (ptr, i32, ptr)"),
        symbol!(khan_jit_shared_drop_value_v1, "i32 (ptr, i32, ptr, ptr)"),
        symbol!(khan_jit_octets_new_v1, "i64 (ptr, i32, ptr, i64)"),
        symbol!(khan_jit_octets_move_v1, "i64 (ptr, i64, i32)"),
        symbol!(khan_jit_octets_drop_v1, "void (ptr, i64, i32, i8 zeroext)"),
        symbol!(khan_jit_octets_view_len_v1, "i64 (ptr, i64, i32)"),
        symbol!(khan_jit_octets_view_byte_v1, "i64 (ptr, i64, i32, i64)"),
        symbol!(khan_jit_octets_view_scalars_v1, "i64 (ptr, i64)"),
        symbol!(khan_jit_octets_view_scalar_v1, "i64 (ptr, i64, i64)"),
        symbol!(
            khan_jit_octets_view_copy_v1,
            "i64 (ptr, i64, i32, i64, i64)"
        ),
        symbol!(khan_jit_octets_convert_v1, "i64 (ptr, i64, i32)"),
        symbol!(khan_jit_octets_view_print_v1, "void (ptr, i64)"),
        symbol!(
            khan_jit_octets_view_begin_v1,
            "i64 (ptr, i64, i32, i64, i64)"
        ),
        symbol!(khan_jit_octets_view_end_v1, "void (ptr, i64)"),
    ]
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval::RunLimits;

    #[test]
    fn first_failure_and_source_are_sticky_and_callbacks_stop_effects() {
        let limits = RunLimits {
            max_steps: 1,
            ..RunLimits::default()
        };
        let mut context = RuntimeContext::new(&limits).unwrap();
        let pointer = context.as_opaque_ptr();
        assert_eq!(khan_jit_tick(pointer, 3, 9), 0);
        assert_eq!(khan_jit_tick(pointer, 10, 15), 100);
        khan_jit_fail(pointer, 12, 20, 30);
        khan_jit_print_i64(pointer, 42, 1);
        assert_eq!(khan_jit_buffer_new(pointer, 2), 0);
        assert_eq!(context.diagnostic().unwrap().code, "R100");
        assert_eq!(context.diagnostic().unwrap().span, crate::Span::new(10, 15));
        assert_eq!(context.output(), "");
        assert_eq!(context.steps(), 1);
    }
    #[test]
    fn all_scalar_formatting_uses_the_reference_display_including_extremes() {
        let mut context = RuntimeContext::new(&RunLimits::default()).unwrap();
        let pointer = context.as_opaque_ptr();
        let mut expected = String::new();
        for value in [
            f64::MAX,
            f64::MIN,
            f64::from_bits(1),
            -f64::from_bits(1),
            -0.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ] {
            khan_jit_print_f64(pointer, value, 1);
            expected.push_str(&format!("{value}\n"));
        }
        for value in [f32::MAX, f32::from_bits(1), -0.0, f32::NAN] {
            khan_jit_print_f32(pointer, value, 1);
            expected.push_str(&format!("{value}\n"));
        }
        khan_jit_print_i64(pointer, i64::MIN, 1);
        khan_jit_print_i32(pointer, i32::MIN, 1);
        khan_jit_print_bool(pointer, 1, 1);
        expected.push_str(&format!("{}\n{}\ntrue\n", i64::MIN, i32::MIN));
        assert_eq!(context.diagnostic(), None);
        assert_eq!(context.output(), expected);
    }
    #[test]
    fn output_quota_reserves_whole_operation_and_preserves_prior_effects() {
        let limits = RunLimits {
            max_output_bytes: 3,
            ..RunLimits::default()
        };
        let mut context = RuntimeContext::new(&limits).unwrap();
        let pointer = context.as_opaque_ptr();
        khan_jit_tick(pointer, 1, 2);
        khan_jit_print_i64(pointer, 7, 1);
        khan_jit_tick(pointer, 3, 4);
        khan_jit_print_i64(pointer, 8, 1);
        assert_eq!(context.output(), "7\n");
        assert_eq!(context.diagnostic().unwrap().code, "R102");
        assert_eq!(context.diagnostic().unwrap().span, Span::new(3, 4));
    }
    #[test]
    fn compiler_cleanup_after_buffer_error_retires_owners_and_preserves_failure() {
        let limits = RunLimits {
            max_heap_bytes: 24,
            ..RunLimits::default()
        };
        let mut context = RuntimeContext::new(&limits).unwrap();
        let pointer = context.as_opaque_ptr();
        let older = khan_jit_buffer_new(pointer, 1);
        let newer = khan_jit_buffer_new(pointer, 2);
        let moved = khan_jit_buffer_move(pointer, older);
        khan_jit_buffer_set(pointer, moved, 0, 42);
        assert_eq!(khan_jit_buffer_get(pointer, moved, 0), 42);
        khan_jit_tick(pointer, 5, 8);
        assert_eq!(khan_jit_buffer_get(pointer, moved, -1), 0);
        let original = context.diagnostic().unwrap();
        assert_eq!(original.code, "R005");
        assert_eq!(original.span, Span::new(5, 8));
        let pointer = context.as_opaque_ptr();
        khan_jit_buffer_drop(pointer, newer, 0);
        assert_eq!((context.live_bytes(), context.live_handles()), (8, 1));
        assert_eq!(context.releases(), [16]);
        let pointer = context.as_opaque_ptr();
        // Invalid cleanup cannot replace the original diagnostic or release twice.
        khan_jit_buffer_drop(pointer, newer, 0);
        assert_eq!(context.diagnostic(), Some(original.clone()));
        assert_eq!(context.releases(), [16]);
        let pointer = context.as_opaque_ptr();
        khan_jit_buffer_set(pointer, moved, 0, 99);
        khan_jit_print_i64(pointer, 99, 1);
        assert_eq!(khan_jit_buffer_new(pointer, 1), 0);
        assert_eq!(context.heap.get(moved, 0), Ok(42));
        assert_eq!(context.output(), "");
        // Explicit cleanup retired newer; terminal drain owns only moved.
        context.finish_cleanup();
        assert_eq!(context.releases().len(), 2);
        assert_eq!(
            context
                .releases()
                .iter()
                .filter(|&&bytes| bytes == 8)
                .count(),
            1
        );
        assert_eq!(
            context
                .releases()
                .iter()
                .filter(|&&bytes| bytes == 16)
                .count(),
            1
        );
        assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
        context.finish_cleanup();
        assert_eq!(context.releases().len(), 2);
        assert_eq!(context.diagnostic(), Some(original));
        let mut fresh = RuntimeContext::new(&limits).unwrap();
        let pointer = fresh.as_opaque_ptr();
        let buffer = khan_jit_buffer_new(pointer, 3);
        assert_ne!(buffer, 0);
        khan_jit_buffer_set(pointer, buffer, 0, 7);
        assert_eq!(khan_jit_buffer_get(pointer, buffer, 0), 7);
        assert_eq!(fresh.diagnostic(), None);
    }
    #[test]
    fn depth_reserved_before_call_obeys_caller_limit_and_hard_native_limit() {
        for (requested, allowed) in [(0, 0), (2, 2), (128, 16)] {
            let limits = RunLimits {
                max_call_depth: requested,
                ..RunLimits::default()
            };
            let mut context = RuntimeContext::new(&limits).unwrap();
            let pointer = context.as_opaque_ptr();
            for _ in 0..allowed {
                assert_eq!(khan_jit_enter(pointer, 1, 2), 0);
            }
            assert_eq!(khan_jit_enter(pointer, 3, 4), 101);
            for _ in 0..allowed {
                khan_jit_leave(pointer);
            }
            assert_eq!(context.depth, 0);
            assert_eq!(context.diagnostic().unwrap().span, Span::new(3, 4));
        }
    }
    #[test]
    fn cast_callbacks_check_truncated_range_and_nonfinite_before_conversion() {
        for value in [-2147483648.75, 2147483647.75, -0.0] {
            let mut context = RuntimeContext::new(&RunLimits::default()).unwrap();
            assert_eq!(
                khan_jit_cast_f64_i32(context.as_opaque_ptr(), value),
                value as i32
            );
            assert_eq!(context.diagnostic(), None);
        }
        for value in [f64::NAN, f64::INFINITY, 2147483648.0, -2147483649.0] {
            let mut context = RuntimeContext::new(&RunLimits::default()).unwrap();
            let pointer = context.as_opaque_ptr();
            khan_jit_tick(pointer, 8, 12);
            assert_eq!(khan_jit_cast_f64_i32(pointer, value), 0);
            assert_eq!(context.diagnostic().unwrap().code, "R004");
            assert_eq!(context.diagnostic().unwrap().span, Span::new(8, 12));
        }
        let mut context = RuntimeContext::new(&RunLimits::default()).unwrap();
        assert_eq!(
            khan_jit_cast_f32_i64(context.as_opaque_ptr(), -9223372036854775808.0),
            i64::MIN
        );
        assert_eq!(context.diagnostic(), None);
        assert_eq!(
            khan_jit_cast_f64_i64(context.as_opaque_ptr(), 9223372036854775808.0),
            0
        );
        assert_eq!(context.diagnostic().unwrap().code, "R004");
    }
    #[test]
    fn output_writer_failures_and_panics_return_without_unwinding_ffi() {
        struct FailingWriter {
            bytes: Vec<u8>,
            panic: bool,
        }
        impl std::io::Write for FailingWriter {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if self.bytes.is_empty() {
                    self.bytes.extend_from_slice(&bytes[..1]);
                    return Ok(1);
                }
                assert!(!self.panic, "deliberate writer panic");
                Err(std::io::Error::other("deliberate writer failure"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        for panic in [false, true] {
            let mut writer = FailingWriter {
                bytes: Vec::new(),
                panic,
            };
            {
                let mut context =
                    RuntimeContext::with_writer(&RunLimits::default(), Some(&mut writer)).unwrap();
                let pointer = context.as_opaque_ptr();
                khan_jit_tick(pointer, 4, 6);
                khan_jit_print_i64(pointer, 123, 1);
                assert_eq!(context.diagnostic().unwrap().code, "R104");
                assert_eq!(context.diagnostic().unwrap().span, Span::new(4, 6));
                assert_eq!(context.output(), "");
                let pointer = context.as_opaque_ptr();
                khan_jit_print_i64(pointer, 9, 1);
            }
            assert_eq!(writer.bytes, b"1");
        }
    }
    #[test]
    fn allocation_and_stale_token_errors_return_neutral_values_with_source() {
        let limits = RunLimits {
            max_heap_bytes: 8,
            ..RunLimits::default()
        };
        let mut context = RuntimeContext::new(&limits).unwrap();
        let pointer = context.as_opaque_ptr();
        let handle = khan_jit_buffer_new(pointer, 1);
        khan_jit_buffer_set(pointer, handle, 0, 42);
        khan_jit_tick(pointer, 7, 9);
        assert_eq!(khan_jit_buffer_new(pointer, 1), 0);
        assert_eq!(context.diagnostic().unwrap().code, "R105");
        assert_eq!(context.diagnostic().unwrap().span, Span::new(7, 9));
        assert_eq!(context.heap.get(handle, 0), Ok(42));
        context.finish_cleanup();
        assert_eq!(context.releases(), [8]);
        let mut fresh = RuntimeContext::new(&limits).unwrap();
        let pointer = fresh.as_opaque_ptr();
        let old = khan_jit_buffer_new(pointer, 1);
        let moved = khan_jit_buffer_move(pointer, old);
        khan_jit_buffer_drop(pointer, old, 1);
        assert_eq!(fresh.live_handles(), 1);
        let pointer = fresh.as_opaque_ptr();
        khan_jit_tick(pointer, 12, 17);
        assert_eq!(khan_jit_buffer_len(pointer, old), 0);
        assert_eq!(fresh.diagnostic().unwrap().code, "R106");
        assert_eq!(fresh.diagnostic().unwrap().span, Span::new(12, 17));
        assert_eq!(fresh.heap.length(moved), Ok(1));
        fresh.finish_cleanup();
        assert_eq!(fresh.releases(), [8]);
    }
    #[test]
    fn cleanup_trace_has_a_fixed_reservation_and_reports_truncation() {
        let mut context = RuntimeContext::new(&RunLimits::default()).unwrap();
        let pointer = context.as_opaque_ptr();
        for _ in 0..MAX_TRACE + 1 {
            let handle = khan_jit_buffer_new(pointer, 0);
            khan_jit_buffer_drop(pointer, handle, 0);
        }
        assert_eq!(context.releases().len(), MAX_TRACE);
        assert!(context.trace_truncated());
        assert_eq!(context.live_handles(), 0);
        assert_eq!(context.diagnostic(), None);
    }
    #[test]
    fn every_checked_status_preserves_original_source_and_stops_io() {
        for (status, code) in [
            (1, "R001"),
            (2, "R002"),
            (3, "R003"),
            (4, "R004"),
            (5, "R005"),
            (12, "R012"),
            (100, "R100"),
            (101, "R101"),
            (102, "R102"),
            (104, "R104"),
            (105, "R105"),
            (106, "R106"),
            (120, "R120"),
            (121, "R121"),
            (122, "R122"),
            (123, "R123"),
            (124, "R124"),
            (125, "R125"),
            (126, "R126"),
            (201, "TX101"),
            (202, "TX102"),
            (203, "TX103"),
            (204, "R100"),
        ] {
            let mut context = RuntimeContext::new(&RunLimits::default()).unwrap();
            let pointer = context.as_opaque_ptr();
            khan_jit_fail(pointer, status, u32::MAX as i32, u32::MAX as i32);
            khan_jit_print_i64(pointer, 1, 0);
            assert_eq!(khan_jit_status(pointer), status);
            assert_eq!(context.diagnostic().unwrap().code, code);
            assert_eq!(
                context.diagnostic().unwrap().span,
                Span::new(u32::MAX as usize, u32::MAX as usize)
            );
            assert_eq!(context.output(), "");
        }
    }
    #[test]
    fn panic_payload_destructor_cannot_escape_the_callback_boundary() {
        struct PanickingPayload;
        impl Drop for PanickingPayload {
            fn drop(&mut self) {
                panic!("panic payload destructor");
            }
        }
        let mut context = RuntimeContext::new(&RunLimits::default()).unwrap();
        let pointer = context.as_opaque_ptr();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            callback::<()>(pointer, 104, |_| std::panic::panic_any(PanickingPayload));
        }));
        assert!(result.is_ok(), "panic escaped callback cleanup");
        assert_eq!(context.diagnostic().unwrap().code, "R104");
    }

    #[test]
    fn runtime_diagnostics_are_exactly_the_abi_error_table_rows() {
        for row in abi_errors::TABLE
            .iter()
            .filter(|r| r.origin != Origin::Binding)
        {
            let code = i32::try_from(row.code).unwrap();
            let diagnostic = runtime_diagnostic(code, Span::default());
            assert_eq!(Some(diagnostic.code), row.diagnostic, "{code}");
            assert_eq!(diagnostic.message, row.message, "{code}");
            assert_eq!(normalize_code(code), code);
        }
        // The Wasm memset wrapper's fill-range failure has its own diagnostic instead of falling into R106.
        let fill = runtime_diagnostic(103, Span::default());
        assert_eq!(fill.code, "R103");
        assert!(fill.message.contains("memory fill"), "{}", fill.message);
        // Unlisted and host-side (binding) codes still fold into the stale/invalid-ownership row.
        for code in [-1, 0, 6, 107, 119, 127, 205, 4096, 4103, i32::MAX] {
            assert_eq!(
                runtime_diagnostic(code, Span::default()).code,
                "R106",
                "{code}"
            );
            assert_eq!(normalize_code(code), 106);
        }
    }
}
