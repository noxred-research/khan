// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Internal synchronous buffer ABI. Tokens are generation/slot IDs, not pointers.
//! Source/KIR verification establishes modes; arbitrary foreign calls are unsafe.
use std::sync::{Mutex, OnceLock};
#[path = "buffer_heap.rs"]
mod buffer_heap;
use buffer_heap::OctetKind;
use buffer_heap::{Heap, Result};
static HEAP: OnceLock<Result<Mutex<Heap>>> = OnceLock::new();
/// Reserve lexical octet-view metadata before private shared source entry.
pub(super) fn shared_initialize() -> Result<()> {
    if HEAP.get().is_none() {
        // Do not cache a failed allocation: no source operation has committed.
        // A concurrent successful initializer may win; its heap is authoritative.
        let candidate = Heap::new().map(Mutex::new)?;
        let _ = HEAP.set(Ok(candidate));
    }
    let heap = HEAP.get().ok_or(106)?.as_ref().map_err(|code| *code)?;
    let mut guard = heap.lock().map_err(|_| 106)?;
    guard.shared_enable_octet_views()
}
/// Shared glue never calls an exported failure wrapper while holding its gate.
pub(super) fn shared_octet(token: i64, kind: u32, release: bool) -> Result<()> {
    let kind = match kind {
        1 => OctetKind::Text,
        2 => OctetKind::Bytes,
        _ => return Err(106),
    };
    let heap = HEAP.get().ok_or(106)?.as_ref().map_err(|code| *code)?;
    let mut guard = heap.lock().map_err(|_| 106)?;
    if release {
        guard.octet_drop(token, kind, false)
    } else {
        guard.shared_octet_validate(token, kind)
    }
}
/// Buffer cleanup preserves the original ordinary-heap token and accounting.
pub(super) fn shared_buffer(token: i64, release: bool) -> Result<()> {
    let heap = HEAP.get().ok_or(106)?.as_ref().map_err(|code| *code)?;
    let mut guard = heap.lock().map_err(|_| 106)?;
    if release {
        guard.drop_owner(token, false)
    } else {
        guard.shared_buffer_validate(token)
    }
}
fn with_octet_heap<T>(operation: impl FnOnce(&mut Heap) -> Result<T>) -> T {
    let (result, offset) = match HEAP.get_or_init(|| Heap::new().map(Mutex::new)) {
        Ok(heap) => match heap.lock() {
            Ok(mut guard) => {
                let result = operation(&mut guard);
                (result, guard.octet_failure_offset())
            }
            Err(_) => (Err(106), None),
        },
        Err(code) => (Err(*code), None),
    };
    // The guard must be gone before failure triggers terminal heap drain.
    match result {
        Ok(value) => value,
        Err(code) => super::fail_octets(code, offset),
    }
}
fn octet_kind(kind: u32) -> OctetKind {
    match kind {
        1 => OctetKind::Text,
        2 => OctetKind::Bytes,
        _ => super::khan_fail(106),
    }
}
fn octet_extent(address: usize, length: i64) -> Result<usize> {
    let length = usize::try_from(length).map_err(|_| 105)?;
    if length > buffer_heap::MAX_BYTES {
        return Err(105);
    }
    if length != 0 && (address == 0 || address.checked_add(length).is_none()) {
        return Err(106);
    }
    Ok(length)
}
/// # Safety
/// Nonempty bytes must point to compiler-owned readable storage of exactly
/// length bytes for this call. Arbitrary foreign addresses are not validated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_octets_new_v1(kind: u32, bytes: *const u8, length: i64) -> i64 {
    let kind = octet_kind(kind);
    let length = match octet_extent(bytes as usize, length) {
        Ok(n) => n,
        Err(code) => super::khan_fail(code),
    };
    let data = if length == 0 {
        &[][..]
    } else {
        if bytes.is_null() {
            super::khan_fail(106);
        }
        // SAFETY: checked length/null and the documented private pointer contract.
        unsafe { std::slice::from_raw_parts(bytes, length) }
    };
    with_octet_heap(|heap| heap.allocate_octets(kind, data))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_move_v1(token: i64, kind: u32) -> i64 {
    let kind = octet_kind(kind);
    with_octet_heap(|heap| heap.octet_move(token, kind))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_drop_v1(token: i64, kind: u32, conditional: u8) {
    let kind = octet_kind(kind);
    if conditional > 1 {
        super::khan_fail(106);
    }
    with_octet_heap(|heap| heap.octet_drop(token, kind, conditional != 0));
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_len_v1(token: i64, kind: u32) -> i64 {
    let kind = octet_kind(kind);
    with_octet_heap(|heap| heap.octet_len(token, kind))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_byte_v1(token: i64, kind: u32, index: i64) -> i64 {
    let kind = octet_kind(kind);
    with_octet_heap(|heap| heap.octet_byte(token, kind, index))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_scalars_v1(token: i64) -> i64 {
    with_octet_heap(|heap| heap.octet_scalars(token))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_scalar_v1(token: i64, index: i64) -> i64 {
    with_octet_heap(|heap| heap.octet_scalar(token, index))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_copy_v1(token: i64, kind: u32, start: i64, end: i64) -> i64 {
    let kind = octet_kind(kind);
    with_octet_heap(|heap| heap.octet_copy(token, kind, start, end))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_convert_v1(token: i64, kind: u32) -> i64 {
    let kind = octet_kind(kind);
    with_octet_heap(|heap| heap.octet_convert(token, kind))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_print_v1(token: i64) {
    with_octet_heap(|heap| heap.octet_print(token, super::emit_octet_bytes));
}
pub(super) fn terminal_cleanup() {
    if let Some(Ok(heap)) = HEAP.get() {
        let mut guard = heap.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.drain_with(|_| {});
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_runtime_live_buffer_bytes() -> u64 {
    match HEAP.get() {
        Some(Ok(heap)) => heap.lock().unwrap_or_else(|p| p.into_inner()).live_bytes() as u64,
        _ => 0,
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_runtime_live_buffer_handles() -> u64 {
    match HEAP.get() {
        Some(Ok(heap)) => heap
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .live_handles() as u64,
        _ => 0,
    }
}
fn with_heap<T>(operation: impl FnOnce(&mut Heap) -> Result<T>) -> T {
    let result = match HEAP.get_or_init(|| Heap::new().map(Mutex::new)) {
        Ok(heap) => match heap.lock() {
            Ok(mut guard) => operation(&mut guard),
            Err(_) => Err(106),
        },
        Err(code) => Err(*code),
    };
    match result {
        Ok(value) => value,
        Err(code) => super::khan_fail(code),
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_returned_tick_v1() {
    with_heap(|heap| heap.returned_tick());
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_returned_enter_v1() {
    with_heap(|heap| heap.returned_enter());
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_returned_leave_v1() {
    with_heap(|heap| heap.returned_leave());
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_returned_adopt_v1(token: i64) {
    with_heap(|heap| heap.returned_adopt(token));
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_returned_borrow_v1(source: i64, target: i64, mode: u32) -> i64 {
    with_heap(|heap| heap.returned_borrow(source, target, mode))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_returned_move_v1(token: i64, mode: u32) -> i64 {
    with_heap(|heap| heap.returned_move(token, mode))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_returned_end_v1(token: i64, conditional: u8) {
    if conditional > 1 {
        super::khan_fail(106);
    }
    with_heap(|heap| heap.returned_end(token, conditional != 0));
}
/// # Safety
/// The compiler supplies immutable aligned i64 relationship scratch for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_returned_handoff_v2(wire: *const i64, count: i64) {
    let length = match usize::try_from(count) {
        Ok(length) if length <= 262144 && !wire.is_null() && (wire as usize).is_multiple_of(8) => {
            length
        }
        _ => super::khan_fail(106),
    };
    if (wire as usize)
        .checked_add(length * std::mem::size_of::<i64>())
        .is_none()
    {
        super::khan_fail(106);
    }
    // SAFETY: bounded extent and private compiler-owned scratch contract.
    let wire = unsafe { std::slice::from_raw_parts(wire, length) };
    with_heap(|heap| heap.returned_handoff(wire));
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_runtime_live_returned_views() -> u64 {
    match HEAP.get() {
        Some(Ok(heap)) => heap
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .live_returned_views() as u64,
        _ => 0,
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_buffer_new(length: i64) -> i64 {
    with_heap(|heap| heap.allocate(length))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_buffer_move(handle: i64) -> i64 {
    with_heap(|heap| heap.move_owner(handle))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_buffer_len(handle: i64) -> i64 {
    with_heap(|heap| heap.length(handle))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_buffer_get(handle: i64, index: i64) -> i64 {
    with_heap(|heap| heap.get(handle, index))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_buffer_set(handle: i64, index: i64, value: i64) {
    with_heap(|heap| heap.set(handle, index, value))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_buffer_drop(handle: i64, conditional: u8) {
    if conditional > 1 {
        super::khan_fail(106);
    }
    with_heap(|heap| heap.drop_owner(handle, conditional != 0));
}

/// Internal owning-record contract v1. Scratch belongs to the compiler and
/// contains exactly `count` aligned writable i64s; foreign callers are unsafe.
/// Validation and heap reservation complete before any token is overwritten.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_owning_record_rekey_v1(tokens: *mut i64, count: i64) {
    let Ok(count) = usize::try_from(count) else {
        super::khan_fail(105)
    };
    if count > buffer_heap::MAX_HANDLES {
        super::khan_fail(105);
    }
    if count == 0 {
        return;
    }
    if tokens.is_null() || !(tokens as usize).is_multiple_of(std::mem::align_of::<i64>()) {
        super::khan_fail(106);
    }
    // SAFETY: private ABI requires compiler-owned scratch of the checked size.
    let scratch = unsafe { std::slice::from_raw_parts_mut(tokens, count) };
    let committed = with_heap(|heap| heap.rekey_group(scratch));
    scratch.copy_from_slice(&committed);
}

/// Compiler-static immutable descriptor table; registration precedes buffers.
/// The foreign/native boundary is unsafe: the checked pointer must still denote
/// readable memory for the entire call, as in the existing private scratch ABI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_partial_types_register_v1(table: *const u8, table_bytes: i64) -> i64 {
    let length = partial_pointer(table as usize, table_bytes, 64);
    // SAFETY: caller supplies compiler-static readable table of checked length.
    let wire = unsafe { std::slice::from_raw_parts(table, length) };
    if partial_version(wire, true, 1).is_err() {
        super::khan_fail(106);
    }
    with_heap(|heap| heap.partial_register(wire))
}

/// # Safety
/// The table must denote the compiler-owned immutable v2 typed descriptor.
/// This distinct context transition is required before lexical-view issuance.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_partial_types_register_views_v1(
    table: *const u8,
    table_bytes: i64,
    max_bytes: i64,
    max_owners: i64,
    max_views: i64,
    max_work: i64,
) -> i64 {
    let length = partial_pointer(table as usize, table_bytes, 64);
    // SAFETY: private compiler table pointer contract above, length checked.
    let wire = unsafe { std::slice::from_raw_parts(table, length) };
    if partial_version(wire, true, 2).is_err() {
        super::khan_fail(106);
    }
    with_heap(|heap| {
        heap.partial_register_views(
            wire,
            usize::try_from(max_bytes).map_err(|_| 105)?,
            usize::try_from(max_owners).map_err(|_| 105)?,
            usize::try_from(max_views).map_err(|_| 105)?,
            u64::try_from(max_work).map_err(|_| 105)?,
        )
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_view_begin_v1(token: i64, kind: u32, start: i64, end: i64) -> i64 {
    let kind = octet_kind(kind);
    with_octet_heap(|heap| heap.octet_view_begin(token, kind, start, end))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_view_end_v1(token: i64) {
    with_octet_heap(|heap| heap.octet_view_end(token));
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_view_len_v1(token: i64, kind: u32) -> i64 {
    let kind = octet_kind(kind);
    with_octet_heap(|heap| heap.view_len(token, kind))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_view_byte_v1(token: i64, kind: u32, at: i64) -> i64 {
    let kind = octet_kind(kind);
    with_octet_heap(|heap| heap.view_byte(token, kind, at))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_view_scalars_v1(token: i64) -> i64 {
    with_octet_heap(|heap| heap.view_scalars(token))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_view_scalar_v1(token: i64, at: i64) -> i64 {
    with_octet_heap(|heap| heap.view_scalar(token, at))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_view_copy_v1(token: i64, kind: u32, start: i64, end: i64) -> i64 {
    let kind = octet_kind(kind);
    with_octet_heap(|heap| heap.view_copy(token, kind, start, end))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_octets_view_print_v1(token: i64) {
    with_octet_heap(|heap| heap.view_print(token, super::emit_octet_bytes));
}

#[unsafe(no_mangle)]
pub extern "C" fn khan_views_tick_v1() {
    with_octet_heap(|heap| heap.views_tick());
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_views_enter_v1() {
    with_octet_heap(|heap| heap.views_enter());
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_views_leave_v1() {
    with_octet_heap(|heap| heap.views_leave());
}
/// Compiler-owned bounded writable scratch; all fields and output ranges are
/// decoded and reserved under the heap lock before host or scratch publication.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_partial_owner_txn_v1(request: *mut u8, request_bytes: i64) {
    let length = partial_pointer(request as usize, request_bytes, 128);
    // SAFETY: compiler owns writable, exclusive scratch for the checked range.
    let wire = unsafe { std::slice::from_raw_parts_mut(request, length) };
    if partial_version(wire, false, 1).is_err() {
        super::khan_fail(106);
    }
    with_heap(|heap| heap.partial_transaction(wire));
}
fn partial_version(wire: &[u8], table: bool, version: u16) -> Result<()> {
    let magic = match (table, version) {
        (true, 1) => 0x3154504bu32,
        (true, 2) => 0x3254504b,
        (false, 1) => 0x3158504b,
        (false, 2) => 0x3258504b,
        _ => return Err(106),
    };
    if wire.get(..4) != Some(magic.to_le_bytes().as_slice())
        || wire.get(4..6) != Some(version.to_le_bytes().as_slice())
    {
        return Err(106);
    }
    Ok(())
}
/// # Safety
/// Table is compiler-static, aligned, readable storage for the bounded length.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_partial_types_register_v2(table: *const u8, table_bytes: i64) -> i64 {
    let length = partial_pointer(table as usize, table_bytes, 64);
    // SAFETY: the private caller supplies readable table storage of checked size.
    let wire = unsafe { std::slice::from_raw_parts(table, length) };
    if partial_version(wire, true, 2).is_err() {
        super::khan_fail(106);
    }
    with_heap(|heap| heap.partial_register(wire))
}
/// # Safety
/// Table is compiler-owned immutable version-two descriptor storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_partial_types_register_returned_v1(
    table: *const u8,
    table_bytes: i64,
) -> i64 {
    let length = partial_pointer(table as usize, table_bytes, 64);
    // SAFETY: bounded extent and private immutable descriptor contract.
    let wire = unsafe { std::slice::from_raw_parts(table, length) };
    if partial_version(wire, true, 2).is_err() {
        super::khan_fail(106);
    }
    with_heap(|heap| heap.partial_register_returned(wire))
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_returned_record_reserve_v1(row: u32) {
    with_heap(|heap| heap.returned_record_reserve(row));
}
/// # Safety
/// Payload is an exclusive compiler-owned aggregate scratch cell of the exact
/// descriptor geometry. Mode two additionally requires a real issuer receipt.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_returned_record_sync_v1(
    payload: *mut u8,
    bytes: i64,
    row: u32,
    mode: u8,
) {
    let length = partial_pointer(payload as usize, bytes, 16);
    if length > 4096 || mode > 2 {
        super::khan_fail(105);
    }
    // SAFETY: checked private aggregate extent, alignment and exclusive scratch contract.
    let payload = unsafe { std::slice::from_raw_parts_mut(payload, length) };
    with_heap(|heap| heap.returned_record_sync(payload, row, mode));
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_runtime_live_returned_record_bytes() -> u64 {
    match HEAP.get() {
        Some(Ok(heap)) => heap
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .live_returned_record_bytes() as u64,
        _ => 0,
    }
}
/// # Safety
/// Request is compiler-owned, aligned exclusive scratch for the bounded length.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_partial_owner_txn_v2(request: *mut u8, request_bytes: i64) {
    let length = partial_pointer(request as usize, request_bytes, 128);
    // SAFETY: the private caller supplies exclusive writable scratch of checked size.
    let wire = unsafe { std::slice::from_raw_parts_mut(request, length) };
    if partial_version(wire, false, 2).is_err() {
        super::khan_fail(106);
    }
    with_heap(|heap| heap.partial_transaction(wire));
}
#[cfg(test)]
mod partial_version_tests {
    use super::*;
    #[test]
    fn octet_extent_rejects_wrapping_or_null_ranges_before_slice_construction() {
        assert_eq!(octet_extent(usize::MAX - 2, 7), Err(106));
        assert_eq!(octet_extent(0, 1), Err(106));
        assert_eq!(octet_extent(0, 0), Ok(0));
        assert_eq!(octet_extent(1, -1), Err(105));
        assert_eq!(octet_extent(1, buffer_heap::MAX_BYTES as i64 + 1), Err(105));
        assert_eq!(octet_extent(8, 7), Ok(7));
    }
    #[test]
    fn exported_contracts_never_accept_a_different_version_or_wire_kind() {
        for table in [true, false] {
            for version in [1u16, 2] {
                let magic = match (table, version) {
                    (true, 1) => 0x3154504bu32,
                    (true, 2) => 0x3254504b,
                    (false, 1) => 0x3158504b,
                    _ => 0x3258504b,
                };
                let mut wire = [0; 8];
                wire[..4].copy_from_slice(&magic.to_le_bytes());
                wire[4..6].copy_from_slice(&version.to_le_bytes());
                assert_eq!(partial_version(&wire, table, version), Ok(()));
                assert_eq!(partial_version(&wire, table, 3 - version), Err(106));
                assert_eq!(partial_version(&wire, !table, version), Err(106));
            }
        }
    }
}
fn partial_pointer(address: usize, bytes: i64, minimum: usize) -> usize {
    if !cfg!(target_endian = "little") || !cfg!(target_pointer_width = "64") {
        super::khan_fail(106);
    }
    let Ok(length) = usize::try_from(bytes) else {
        super::khan_fail(105)
    };
    if length < minimum || length > 1 << 20 {
        super::khan_fail(105);
    }
    if address == 0 || !address.is_multiple_of(8) || address.checked_add(length).is_none() {
        super::khan_fail(106);
    }
    length
}

/// Scalar observation only; no aggregate foreign capability is exposed.
#[unsafe(no_mangle)]
pub extern "C" fn khan_runtime_live_partial_roots() -> u64 {
    match HEAP.get() {
        Some(Ok(heap)) => heap
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .live_partial_roots() as u64,
        _ => 0,
    }
}

/// Private test observation. Fixed storage records first 4096 releases and a
/// separate overflow bit; it is never ownership or mode authority.
#[unsafe(no_mangle)]
pub extern "C" fn khan_runtime_release_trace_begin() {
    with_heap(|heap| {
        heap.release_trace_begin();
        Ok(())
    });
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_runtime_release_trace_count() -> u64 {
    match HEAP.get() {
        Some(Ok(heap)) => heap
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .release_trace_count() as u64,
        _ => 0,
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_runtime_release_trace_bytes_at(index: i64) -> i64 {
    match HEAP.get() {
        Some(Ok(heap)) => heap
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .release_trace_bytes_at(index),
        _ => -1,
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn khan_runtime_release_trace_overflow() -> u8 {
    match HEAP.get() {
        Some(Ok(heap)) => u8::from(
            heap.lock()
                .unwrap_or_else(|p| p.into_inner())
                .release_trace_overflow(),
        ),
        _ => 0,
    }
}
#[cfg(test)]
mod partial_ffi_tests {
    use super::*;
    #[test]
    fn compiler_table_and_transaction_use_actual_private_native_exports() {
        // Partial ABI registration persists for this process and excludes shared
        // octet storage. Run the complete export fixture in its own process.
        const CHILD: &str = "KHAN_PARTIAL_FFI_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let path = module_path!()
                .split_once("::")
                .map_or(module_path!(), |(_, tail)| tail);
            let test =
                format!("{path}::compiler_table_and_transaction_use_actual_private_native_exports");
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &test, "--nocapture"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "partial ABI fixture failed:\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let _runtime = super::super::RUNTIME_TEST_LOCK.lock().unwrap();
        khan_runtime_release_trace_begin();
        let fixture = include_bytes!("canonical-fixture.bin");
        let mut aligned = vec![0u64; fixture.len().div_ceil(8)];
        // SAFETY: allocated aligned backing storage outlives these byte views.
        let table = unsafe {
            std::slice::from_raw_parts_mut(aligned.as_mut_ptr().cast::<u8>(), fixture.len())
        };
        table.copy_from_slice(fixture);
        assert_eq!(
            unsafe { khan_partial_types_register_v1(table.as_ptr(), fixture.len() as i64) },
            1
        );
        let leaf = khan_buffer_new(1);
        // CREATE Pair(Buffer, i64), capacity 1. This is the real compiler fixture,
        // whose canonically sorted rows are Pair=0, Buffer=3 and i64=6.
        let mut scratch = [0u64; 26];
        let request =
            unsafe { std::slice::from_raw_parts_mut(scratch.as_mut_ptr().cast::<u8>(), 208) };
        fn w32(b: &mut [u8], at: usize, value: u32) {
            b[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        fn w64(b: &mut [u8], at: usize, value: u64) {
            b[at..at + 8].copy_from_slice(&value.to_le_bytes());
        }
        w32(request, 0, 0x3158504b);
        request[4] = 1;
        request[6] = 1;
        w32(request, 8, 208);
        w64(request, 16, 1);
        w32(request, 28, 1);
        w32(request, 56, 128);
        w32(request, 60, 2);
        w32(request, 64, 176);
        w32(request, 128, 1);
        w32(request, 132, 3);
        w64(request, 136, leaf as u64);
        w32(request, 156, 6);
        unsafe { khan_partial_owner_txn_v1(request.as_mut_ptr(), request.len() as i64) };
        assert_eq!(u32::from_le_bytes(request[104..108].try_into().unwrap()), 1);
        assert_eq!(
            u64::from_le_bytes(request[72..80].try_into().unwrap()),
            (1 << 62) | 4096
        );
        assert_eq!(
            u64::from_le_bytes(request[184..192].try_into().unwrap()),
            leaf as u64
        );
        assert_eq!(
            u64::from_le_bytes(request[192..200].try_into().unwrap()),
            leaf as u64 + 4096
        );
        terminal_cleanup();
        assert_eq!(khan_runtime_live_buffer_bytes(), 0);
        assert_eq!(khan_runtime_live_buffer_handles(), 0);
        assert_eq!(khan_runtime_live_partial_roots(), 0);
        assert_eq!(khan_runtime_release_trace_count(), 1);
        assert_eq!(khan_runtime_release_trace_bytes_at(0), 8);
        assert_eq!(khan_runtime_release_trace_bytes_at(1), -1);
        assert_eq!(khan_runtime_release_trace_overflow(), 0);
    }
}
