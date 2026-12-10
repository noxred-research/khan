// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Host unit tests for real checked heap and lifecycle; Wasm integration is linked separately.
use super::wasm_checked_callbacks::*;
use super::*;
use std::cell::RefCell;
static SERIAL: Mutex<()> = Mutex::new(());
thread_local! {
    static WRITER: RefCell<(Vec<Vec<u8>>, Option<usize>)> = const { RefCell::new((Vec::new(), None)) };
}
pub(super) fn acknowledge(bytes: &[u8]) -> i32 {
    WRITER.with(|writer| {
        let mut writer = writer.borrow_mut();
        if writer.1 == Some(writer.0.len()) {
            return 104;
        }
        writer.0.push(bytes.to_vec());
        0
    })
}
fn create() -> *mut c_void {
    let pointer = khan_wasm_context_new_v1(MAX_STEPS, MAX_DEPTH, 1024 * 1024, 32, 4096, 1, 1);
    assert!(!pointer.is_null());
    pointer
}
#[test]
fn failure_preserves_original_source_and_finish_drains_real_buffer_owners() {
    let _serial = SERIAL.lock().unwrap();
    let pointer = create();
    static RANGES: [SourceRange; 2] = [
        SourceRange { start: 0, end: 100 },
        SourceRange {
            start: 101,
            end: 200,
        },
    ];
    assert_eq!(khan_wasm_checked_sources_v1(pointer, RANGES.as_ptr(), 2), 0);
    let owner = khan_wasm_checked_buffer_new(pointer, 3);
    khan_wasm_checked_buffer_set(pointer, owner, 1, 42);
    assert_eq!(khan_wasm_checked_buffer_get(pointer, owner, 1), 42);
    assert_eq!(khan_wasm_checked_tick(pointer, 123, 129), 0);
    khan_wasm_checked_fail(pointer, 12, 123, 129);
    khan_wasm_checked_fail(pointer, 5, 1, 2);
    assert_eq!(khan_wasm_checked_buffer_new(pointer, 3), 0);
    // SAFETY: private getter designates this test's retained report allocation.
    let report = unsafe { &*khan_wasm_context_report_v1(pointer) };
    assert_eq!(
        (report.status, report.source, report.start, report.end),
        (12, 1, 22, 28)
    );
    assert_eq!((report.resource_bytes, report.owners), (24, 1));
    assert_eq!(khan_wasm_context_finish_v1(pointer), 12);
    let report = unsafe { &*khan_wasm_context_report_v1(pointer) };
    assert_eq!(
        (
            report.resource_bytes,
            report.owners,
            report.views,
            report.flags
        ),
        (0, 0, 0, 0)
    );
    assert_eq!(khan_wasm_context_drop_v1(pointer), 0);
}
#[test]
fn text_output_commits_only_complete_acknowledged_unicode_chunks() {
    let _serial = SERIAL.lock().unwrap();
    WRITER.with(|writer| *writer.borrow_mut() = (Vec::new(), Some(1)));
    let pointer = create();
    context(pointer)
        .unwrap()
        .heap(|heap| heap.shared_enable_octet_views())
        .unwrap();
    let text = "é".repeat(600);
    let owner = khan_wasm_checked_octets_new_v1(pointer, 1, text.as_ptr(), text.len() as i64);
    let view = khan_wasm_checked_octets_view_begin_v1(pointer, owner, 1, 0, text.len() as i64);
    assert!(view > 0);
    khan_wasm_checked_octets_view_print_v1(pointer, view);
    assert_eq!(khan_wasm_checked_status(pointer), 104);
    assert_eq!(context(pointer).unwrap().output.len(), CHUNK);
    WRITER.with(|writer| {
        let writer = writer.borrow();
        assert_eq!(writer.0.len(), 1);
        assert_eq!(std::str::from_utf8(&writer.0[0]).unwrap(), &text[..CHUNK]);
    });
    khan_wasm_checked_octets_view_end_v1(pointer, view);
    khan_wasm_checked_octets_drop_v1(pointer, owner, 1, 0);
    assert_eq!(khan_wasm_context_finish_v1(pointer), 104);
    let report = unsafe { &*khan_wasm_context_report_v1(pointer) };
    assert_eq!(
        (
            report.output_bytes,
            report.resource_bytes,
            report.owners,
            report.views,
            report.flags
        ),
        (512, 0, 0, 0, 0)
    );
    assert_eq!(khan_wasm_context_drop_v1(pointer), 0);
    WRITER.with(|writer| *writer.borrow_mut() = (Vec::new(), None));
}
#[test]
fn cleanup_uncertainty_does_not_replace_first_diagnostic_or_free_context() {
    let _serial = SERIAL.lock().unwrap();
    let pointer = create();
    let stale = khan_wasm_checked_buffer_new(pointer, 3);
    khan_wasm_checked_buffer_drop(pointer, stale, 0);
    let owner = khan_wasm_checked_buffer_new(pointer, 3);
    assert_ne!(owner, stale);
    khan_wasm_checked_buffer_set(pointer, owner, 1, 42);
    khan_wasm_checked_fail(pointer, 12, 3, 4);
    khan_wasm_checked_buffer_drop(pointer, stale, 0);
    assert_eq!(khan_wasm_context_finish_v1(pointer), 12);
    let report = unsafe { &*khan_wasm_context_report_v1(pointer) };
    assert_eq!(
        (report.status, report.source, report.flags),
        (12, u32::MAX, 2)
    );
    assert_eq!(
        (report.resource_bytes, report.owners, report.views),
        (24, 1, 0)
    );
    assert_ne!(khan_wasm_context_drop_v1(pointer), 0);
    assert!(!khan_wasm_context_report_v1(pointer).is_null());
    // The stale-token operation cannot touch this fixture's issued live owner.
    // All calls ended and no counted invocation or loan exists. Releasing this
    // independently quiescent complete test owner is not a strict-finish retry.
    let c = context(pointer).unwrap();
    assert!(c.shared.is_null());
    assert_eq!(c.heap(|heap| heap.get(owner, 1)).unwrap(), 42);
    assert_eq!(c.heap(|heap| Ok(heap.live_handles())).unwrap(), 1);
    c.uncertain = false;
    assert_eq!(khan_wasm_context_drop_v1(pointer), 0);
}
#[test]
fn creation_rejects_raised_ceilings_and_live_context_reentry() {
    let _serial = SERIAL.lock().unwrap();
    assert!(khan_wasm_context_new_v1(MAX_STEPS + 1, MAX_DEPTH, 0, 0, 0, 0, 0).is_null());
    assert_eq!(khan_wasm_bootstrap_status_v1(), 105);
    let pointer = create();
    assert!(khan_wasm_context_new_v1(1, 1, 0, 0, 0, 0, 0).is_null());
    assert_eq!(khan_wasm_bootstrap_status_v1(), 125);
    assert_eq!(khan_wasm_context_drop_v1(pointer), 125);
    assert_eq!(khan_wasm_context_finish_v1(pointer), 0);
    assert_eq!(khan_wasm_context_drop_v1(pointer), 0);
}
