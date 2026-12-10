// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Exact checked CPU callback shapes under the private Wasm namespace.
use super::*;

#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_checked_status(pointer: *mut c_void) -> i32 {
    context(pointer).map_or(125, |c| c.failure)
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_checked_tick(pointer: *mut c_void, start: i32, end: i32) -> i32 {
    callback(pointer, false, |c| {
        c.start = start as u32;
        c.end = end as u32;
        if c.steps >= c.max_steps {
            return Err(100);
        }
        c.steps += 1;
        Ok(())
    });
    khan_wasm_checked_status(pointer)
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_checked_enter(pointer: *mut c_void, start: i32, end: i32) -> i32 {
    callback(pointer, false, |c| {
        c.start = start as u32;
        c.end = end as u32;
        if c.depth >= c.max_depth {
            return Err(101);
        }
        c.depth += 1;
        Ok(())
    });
    khan_wasm_checked_status(pointer)
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_checked_leave(pointer: *mut c_void) {
    if let Some(c) = context(pointer) {
        if c.finished {
            return;
        }
        if c.depth == 0 {
            c.fail(125);
        } else {
            c.depth -= 1;
        }
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_checked_fail(pointer: *mut c_void, code: i32, start: i32, end: i32) {
    if let Some(c) = context(pointer) {
        if c.finished {
            return;
        }
        c.start = start as u32;
        c.end = end as u32;
        c.fail(code);
    }
}
// Called only by original-source-aware generated code, never by the host.
// The compiler retains this immutable original-source table for module lifetime.
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_checked_sources_v1(
    pointer: *mut c_void,
    ranges: *const SourceRange,
    count: u32,
) -> i32 {
    callback(pointer, false, |c| {
        if count == 0
            || count > 4096
            || ranges.is_null()
            || (ranges as usize) % 4 != 0
            || !c.sources.is_empty()
        {
            return Err(125);
        }
        // SAFETY: authenticated generated code supplies its exact immutable
        // compiler-owned array. No host pointer or claimed extent reaches here.
        let ranges = unsafe { std::slice::from_raw_parts(ranges, count as usize) };
        for (index, range) in ranges.iter().enumerate() {
            if range.start > range.end || (index != 0 && ranges[index - 1].end > range.start) {
                return Err(125);
            }
        }
        c.sources = ranges;
        Ok(())
    });
    khan_wasm_checked_status(pointer)
}
macro_rules! printer {
    ($name:ident, $ty:ty) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn $name(pointer: *mut c_void, value: $ty, newline: u8) {
            callback(pointer, false, |c| c.emit(value, newline));
        }
    };
}
printer!(khan_wasm_checked_print_i64, i64);
printer!(khan_wasm_checked_print_i32, i32);
printer!(khan_wasm_checked_print_f32, f32);
printer!(khan_wasm_checked_print_f64, f64);
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_checked_print_bool(pointer: *mut c_void, value: u8, newline: u8) {
    callback(pointer, false, |c| {
        if value > 1 {
            return Err(106);
        }
        c.emit(value != 0, newline)
    });
}
macro_rules! buffer_value {
    ($name:ident, $method:ident, $( $arg:ident : $ty:ty ),+) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn $name(pointer: *mut c_void, $( $arg: $ty ),+) -> i64 {
            callback(pointer, false, |c| c.heap(|heap| heap.$method($( $arg ),+)))
        }
    };
}
buffer_value!(khan_wasm_checked_buffer_new, allocate, length: i64);
buffer_value!(khan_wasm_checked_buffer_move, move_owner, token: i64);
buffer_value!(khan_wasm_checked_buffer_len, length, token: i64);
buffer_value!(khan_wasm_checked_buffer_get, get, token: i64, index: i64);
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_checked_buffer_set(
    pointer: *mut c_void,
    token: i64,
    index: i64,
    value: i64,
) {
    callback(pointer, false, |c| {
        c.heap(|heap| heap.set(token, index, value))
    });
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_checked_buffer_drop(pointer: *mut c_void, token: i64, conditional: u8) {
    callback(pointer, true, |c| {
        if conditional > 1 {
            return Err(106);
        }
        c.heap(|heap| heap.drop_owner(token, conditional != 0))
    });
}
macro_rules! float_cast {
    ($name:ident, $float:ty, $int:ty, $minimum:expr, $maximum:expr) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn $name(pointer: *mut c_void, value: $float) -> $int {
            callback(pointer, false, |_| {
                let number = value as f64;
                if !number.is_finite() || !($minimum..$maximum).contains(&number.trunc()) {
                    return Err(4);
                }
                Ok(value as $int)
            })
        }
    };
}
float_cast!(
    khan_wasm_checked_cast_f32_i32,
    f32,
    i32,
    -2147483648.0,
    2147483648.0
);
float_cast!(
    khan_wasm_checked_cast_f64_i32,
    f64,
    i32,
    -2147483648.0,
    2147483648.0
);
float_cast!(
    khan_wasm_checked_cast_f32_i64,
    f32,
    i64,
    -9223372036854775808.0,
    9223372036854775808.0
);
float_cast!(
    khan_wasm_checked_cast_f64_i64,
    f64,
    i64,
    -9223372036854775808.0,
    9223372036854775808.0
);

fn kind(value: u32) -> Result<OctetKind, i32> {
    match value {
        1 => Ok(OctetKind::Text),
        2 => Ok(OctetKind::Bytes),
        _ => Err(106),
    }
}
// SAFETY: immutable hook data points at the stable Context heap mutex; owner
// retains it until successful quiescent close, or quarantines the whole instance.
unsafe fn heap_hook<'a>(data: *mut c_void) -> Result<std::sync::MutexGuard<'a, Heap>, i32> {
    unsafe { &*data.cast::<Mutex<Heap>>() }
        .lock()
        .map_err(|_| 125)
}
unsafe fn initialize(data: *mut c_void) -> Result<(), i32> {
    // SAFETY: hook contract retains the mutex and acquires exclusive heap access.
    unsafe { heap_hook(data)? }.shared_enable_octet_views()
}
unsafe fn octet(data: *mut c_void, token: i64, value: u32, release: bool) -> Result<(), i32> {
    let value = kind(value)?;
    // SAFETY: hook contract grants one synchronized heap operation.
    let mut heap = unsafe { heap_hook(data)? };
    if release {
        heap.octet_drop(token, value, false)
    } else {
        heap.shared_octet_validate(token, value)
    }
}
unsafe fn buffer(data: *mut c_void, token: i64, release: bool) -> Result<(), i32> {
    // SAFETY: hook contract grants one synchronized heap operation.
    let mut heap = unsafe { heap_hook(data)? };
    if release {
        heap.drop_owner(token, false)
    } else {
        heap.shared_buffer_validate(token)
    }
}
unsafe fn reserve(data: *mut c_void, bytes: usize) -> Result<(), i32> {
    // SAFETY: hook contract retains stable mutex for this bounded operation.
    unsafe { heap_hook(data)? }.reserve_external(bytes)
}
unsafe fn release(data: *mut c_void, bytes: usize, allocated: bool) {
    // SAFETY: one successful reservation is discharged while owner is live.
    // A poisoned lock is already terminal; retaining quota is safer than guessing.
    if let Ok(mut heap) = unsafe { heap_hook(data) } {
        heap.release_external(bytes, allocated);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_checked_shared_open_v1(
    pointer: *mut c_void,
    artifact: *const native::Artifact,
) -> i32 {
    callback(pointer, false, |c| {
        if !c.shared.is_null() || artifact.is_null() {
            return Err(125);
        }
        // SAFETY: generated immutable tables and strings have compiler-owned
        // provenance and stay live for the complete module lifetime.
        unsafe {
            let a = &*artifact;
            if a.group_count > buffer_heap::MAX_HANDLES as u64 {
                return Err(120);
            }
            let triple = std::slice::from_raw_parts(
                a.target_triple,
                usize::try_from(a.target_triple_bytes).map_err(|_| 123)?,
            );
            let layout = std::slice::from_raw_parts(
                a.data_layout,
                usize::try_from(a.data_layout_bytes).map_err(|_| 123)?,
            );
            if triple != TARGET_TRIPLE.as_bytes() || layout != TARGET_LAYOUT.as_bytes() {
                return Err(123);
            }
            if !cfg!(khan_wasm_atomic) {
                if a.atomic_bits != 32 {
                    return Err(123);
                }
                for index in 0..a.group_count as usize {
                    if (*a.groups.add(index)).family != 0 {
                        return Err(123);
                    }
                }
            }
        }
        let limits = native::Limits {
            max_slots: c.handle_limit.max(1) as u64,
            max_owned_bytes: c.resource_limit as u64,
            max_metadata_bytes: buffer_heap::MAX_BYTES as u64,
            max_work: c.max_steps,
        };
        let hooks = native::HeapHooks {
            data: (&c.heap as *const Mutex<Heap>).cast_mut().cast(),
            initialize,
            octet,
            buffer,
            reserve,
            release,
            checked: true,
            #[cfg(test)]
            count_limit: isize::MAX as usize,
        };
        // SAFETY: this private synchronous source invocation retains exact
        // artifact/code and stable synchronized hooks. No heap lock is held.
        let status = unsafe { native::open(artifact, &limits, &mut c.shared, hooks) };
        if status == 0 { Ok(()) } else { Err(status) }
    });
    khan_wasm_checked_status(pointer)
}
fn shared_call(
    pointer: *mut c_void,
    cleanup: bool,
    operation: impl FnOnce(*mut native::Invocation) -> i32,
) -> i32 {
    callback(pointer, cleanup, |c| {
        if c.shared.is_null() {
            return Err(125);
        }
        let status = operation(c.shared);
        if status == 0 { Ok(()) } else { Err(status) }
    });
    khan_wasm_checked_status(pointer)
}
macro_rules! shared_adapter {
    ($name:ident, $kernel:ident, $cleanup:literal, $( $arg:ident : $ty:ty ),+ $(,)?) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn $name(pointer: *mut c_void, $( $arg: $ty ),+) -> i32 {
            shared_call(pointer, $cleanup, |invocation| {
                // SAFETY: authenticated generated code supplies exact retained
                // storage, row, active-arm and affine ownership contracts.
                unsafe { native::$kernel(invocation, $( $arg ),+) }
            })
        }
    };
}
shared_adapter!(khan_wasm_checked_shared_new_v1, khan_shared_new_v1, false, row: u32, source: *const native::Span, out: *mut native::Handle);
shared_adapter!(khan_wasm_checked_shared_retain_v1, khan_shared_retain_v1, false, row: u32, input: *const native::Handle, out: *mut native::Handle);
shared_adapter!(khan_wasm_checked_shared_downgrade_v1, khan_shared_downgrade_v1, false, row: u32, input: *const native::Handle, out: *mut native::Handle);
shared_adapter!(khan_wasm_checked_shared_weak_empty_v1, khan_shared_weak_empty_v1, false, row: u32, out: *mut native::Handle);
shared_adapter!(khan_wasm_checked_shared_weak_retain_v1, khan_shared_weak_retain_v1, false, row: u32, input: *const native::Handle, out: *mut native::Handle);
shared_adapter!(khan_wasm_checked_shared_upgrade_v1, khan_shared_upgrade_v1, false, row: u32, input: *const native::Handle, outcome_row: u32, outcome: *const native::Span);
shared_adapter!(khan_wasm_checked_shared_unwrap_v1, khan_shared_unwrap_v1, false, row: u32, input: *const native::Handle, outcome_row: u32, outcome: *const native::Span, state: *const native::Span);
shared_adapter!(khan_wasm_checked_shared_payload_v1, khan_shared_payload_v1, false, row: u32, input: *const native::Handle, out: *mut *const u8);
shared_adapter!(khan_wasm_checked_shared_release_v1, khan_shared_release_v1, true, row: u32, input: *const native::Handle);
shared_adapter!(khan_wasm_checked_shared_drop_value_v1, khan_shared_drop_value_v1, true, row: u32, value: *const native::Span, frame: *const native::Span);

#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_checked_octets_new_v1(
    pointer: *mut c_void,
    value: u32,
    bytes: *const u8,
    length: i64,
) -> i64 {
    callback(pointer, false, |c| {
        let value = kind(value)?;
        let length = usize::try_from(length).map_err(|_| 105)?;
        if length > buffer_heap::MAX_BYTES {
            return Err(105);
        }
        let bytes = if length == 0 {
            &[]
        } else {
            if bytes.is_null() || (bytes as usize).checked_add(length).is_none() {
                return Err(106);
            }
            // SAFETY: admitted generated literal remains live for this operation.
            unsafe { std::slice::from_raw_parts(bytes, length) }
        };
        c.heap(|heap| heap.allocate_octets(value, bytes))
    })
}
macro_rules! octet_value {
    ($name:ident, $method:ident, $( $arg:ident : $ty:ty ),+; $( $pass:expr ),+) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn $name(pointer: *mut c_void, $( $arg: $ty ),+) -> i64 {
            callback(pointer, false, |c| c.heap(|heap| heap.$method($( $pass ),+)))
        }
    };
}
octet_value!(khan_wasm_checked_octets_move_v1, octet_move, token: i64, value: u32; token, kind(value)?);
octet_value!(khan_wasm_checked_octets_view_len_v1, view_len, token: i64, value: u32; token, kind(value)?);
octet_value!(khan_wasm_checked_octets_view_byte_v1, view_byte, token: i64, value: u32, index: i64; token, kind(value)?, index);
octet_value!(khan_wasm_checked_octets_view_scalars_v1, view_scalars, token: i64; token);
octet_value!(khan_wasm_checked_octets_view_scalar_v1, view_scalar, token: i64, index: i64; token, index);
octet_value!(khan_wasm_checked_octets_view_copy_v1, view_copy, token: i64, value: u32, start: i64, end: i64; token, kind(value)?, start, end);
octet_value!(khan_wasm_checked_octets_convert_v1, octet_convert, token: i64, value: u32; token, kind(value)?);
octet_value!(khan_wasm_checked_octets_view_begin_v1, octet_view_begin, token: i64, value: u32, start: i64, end: i64; token, kind(value)?, start, end);
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_checked_octets_drop_v1(
    pointer: *mut c_void,
    token: i64,
    value: u32,
    conditional: u8,
) {
    callback(pointer, true, |c| {
        if conditional > 1 {
            return Err(106);
        }
        c.heap(|heap| heap.octet_drop(token, kind(value)?, conditional != 0))
    });
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_checked_octets_view_end_v1(pointer: *mut c_void, token: i64) {
    callback(pointer, true, |c| c.heap(|heap| heap.octet_view_end(token)));
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_wasm_checked_octets_view_print_v1(pointer: *mut c_void, token: i64) {
    callback(pointer, false, |c| {
        // Acquire/validate/charge once. The compiler's immutable source loan
        // keeps payload storage live throughout this synchronous callback.
        let (address, length) = c.heap(|heap| {
            let mut extent = (ptr::null(), 0);
            heap.view_print(token, |bytes| {
                extent = (bytes.as_ptr(), bytes.len());
                Ok(())
            })?;
            Ok(extent)
        })?;
        if length > c.max_output.saturating_sub(c.output.len()) {
            return Err(102);
        }
        if length == 0 {
            return Ok(());
        }
        // SAFETY: exact immutable extent was authenticated under the heap lock.
        // No source mutation/drop/reentry can run before this callback returns.
        let text = std::str::from_utf8(unsafe { std::slice::from_raw_parts(address, length) })
            .map_err(|_| 106)?;
        let mut start = 0;
        while start < text.len() {
            let mut end = start.saturating_add(CHUNK).min(text.len());
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            c.emit_chunk(&text[start..end])?;
            start = end;
        }
        Ok(())
    });
}
