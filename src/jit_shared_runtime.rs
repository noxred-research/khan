//! Recoverable adapters over the single native counted kernel and ordinary heap.
use super::{
    Heap, RuntimeContext, buffer_heap::OctetKind, callback, cleanup_callback, khan_jit_status,
    shared_native as native,
};
use std::ffi::c_void;

fn kind(value: u32) -> Result<OctetKind, i32> {
    match value {
        1 => Ok(OctetKind::Text),
        2 => Ok(OctetKind::Bytes),
        _ => Err(106),
    }
}

unsafe fn initialize(data: *mut c_void) -> Result<(), i32> {
    // SAFETY: the checked owner lends this heap for the complete kernel call.
    unsafe { &mut *data.cast::<Heap>() }.shared_enable_octet_views()
}
unsafe fn octet(data: *mut c_void, token: i64, value: u32, release: bool) -> Result<(), i32> {
    // SAFETY: kernel calls this hook only within its refreshed exclusive borrow.
    let heap = unsafe { &mut *data.cast::<Heap>() };
    let value = kind(value)?;
    if release {
        heap.octet_drop(token, value, false)
    } else {
        heap.shared_octet_validate(token, value)
    }
}
unsafe fn buffer(data: *mut c_void, token: i64, release: bool) -> Result<(), i32> {
    // SAFETY: kernel calls this hook only within its refreshed exclusive borrow.
    let heap = unsafe { &mut *data.cast::<Heap>() };
    if release {
        heap.drop_owner(token, false)
    } else {
        heap.shared_buffer_validate(token)
    }
}
unsafe fn reserve(data: *mut c_void, bytes: usize) -> Result<(), i32> {
    // SAFETY: the invocation owner retains the refreshed exclusive heap borrow.
    unsafe { &mut *data.cast::<Heap>() }.reserve_external(bytes)
}
unsafe fn release(data: *mut c_void, bytes: usize, allocated: bool) {
    // SAFETY: this discharges exactly one successful kernel heap reservation.
    unsafe { &mut *data.cast::<Heap>() }.release_external(bytes, allocated);
}

pub(super) extern "C" fn khan_jit_shared_open_v1(
    pointer: *mut c_void,
    artifact: *const native::Artifact,
) -> i32 {
    callback(pointer, 125, |context| {
        if !context.shared.is_null() {
            return Err(125);
        }
        let limits = native::Limits {
            max_slots: super::buffer_heap::MAX_HANDLES as u64,
            max_owned_bytes: super::buffer_heap::MAX_BYTES as u64,
            max_metadata_bytes: super::buffer_heap::MAX_BYTES as u64,
            max_work: context.max_steps as u64,
        };
        let hooks = native::HeapHooks {
            data: (&mut context.heap as *mut Heap).cast(),
            initialize,
            octet,
            buffer,
            reserve,
            release,
            checked: true,
            #[cfg(test)]
            count_limit: context.shared_count_limit,
        };
        // SAFETY: the checked wrapper retains its immutable artifact and code;
        // context exclusively owns both the output pointer and heap for this call.
        let status = unsafe { native::open(artifact, &limits, &mut context.shared, hooks) };
        if status == 0 { Ok(()) } else { Err(status) }
    });
    khan_jit_status(pointer)
}

fn shared_call(
    pointer: *mut c_void,
    cleanup: bool,
    operation: impl FnOnce(*mut native::Invocation) -> i32,
) -> i32 {
    let run = |context: &mut RuntimeContext<'_>| {
        if context.shared.is_null() {
            return Err(125);
        }
        // SAFETY: only this synchronous callback accesses the invocation; the
        // fresh heap borrow remains live through the operation and all pin drops.
        unsafe {
            native::checked_set_heap(context.shared, (&mut context.heap as *mut Heap).cast())
        };
        let status = operation(context.shared);
        if status == 0 { Ok(()) } else { Err(status) }
    };
    if cleanup {
        cleanup_callback(pointer, 126, run);
    } else {
        callback(pointer, 125, run);
    }
    khan_jit_status(pointer)
}

macro_rules! shared_adapter {
    ($name:ident, $kernel:ident, $cleanup:literal, $( $arg:ident : $ty:ty ),+ $(,)?) => {
        pub(super) extern "C" fn $name(pointer: *mut c_void, $( $arg: $ty ),+) -> i32 {
            shared_call(pointer, $cleanup, |invocation| {
                // SAFETY: admitted code supplies the original native kernel's
                // exact retained storage, row and affine ownership contracts.
                unsafe { native::$kernel(invocation, $( $arg ),+) }
            })
        }
    };
}
shared_adapter!(khan_jit_shared_new_v1, khan_shared_new_v1, false, row: u32, source: *const native::Span, out: *mut native::Handle);
shared_adapter!(khan_jit_shared_retain_v1, khan_shared_retain_v1, false, row: u32, input: *const native::Handle, out: *mut native::Handle);
shared_adapter!(khan_jit_shared_downgrade_v1, khan_shared_downgrade_v1, false, row: u32, input: *const native::Handle, out: *mut native::Handle);
shared_adapter!(khan_jit_shared_weak_empty_v1, khan_shared_weak_empty_v1, false, row: u32, out: *mut native::Handle);
shared_adapter!(khan_jit_shared_weak_retain_v1, khan_shared_weak_retain_v1, false, row: u32, input: *const native::Handle, out: *mut native::Handle);
shared_adapter!(khan_jit_shared_upgrade_v1, khan_shared_upgrade_v1, false, row: u32, input: *const native::Handle, outcome_row: u32, outcome: *const native::Span);
shared_adapter!(khan_jit_shared_unwrap_v1, khan_shared_unwrap_v1, false, row: u32, input: *const native::Handle, outcome_row: u32, outcome: *const native::Span, state: *const native::Span);
shared_adapter!(khan_jit_shared_payload_v1, khan_shared_payload_v1, false, row: u32, input: *const native::Handle, out: *mut *const u8);
shared_adapter!(khan_jit_shared_release_v1, khan_shared_release_v1, true, row: u32, input: *const native::Handle);
shared_adapter!(khan_jit_shared_drop_value_v1, khan_shared_drop_value_v1, true, row: u32, value: *const native::Span, frame: *const native::Span);

pub(super) extern "C" fn khan_jit_octets_new_v1(
    pointer: *mut c_void,
    value: u32,
    bytes: *const u8,
    length: i64,
) -> i64 {
    callback(pointer, 106, |context| {
        let value = kind(value)?;
        let length = usize::try_from(length).map_err(|_| 105)?;
        if length > super::buffer_heap::MAX_BYTES {
            return Err(105);
        }
        let bytes = if length == 0 {
            &[]
        } else {
            if bytes.is_null() || (bytes as usize).checked_add(length).is_none() {
                return Err(106);
            }
            // SAFETY: admitted generated code retains its complete byte literal.
            unsafe { std::slice::from_raw_parts(bytes, length) }
        };
        context.heap.allocate_octets(value, bytes)
    })
}
pub(super) extern "C" fn khan_jit_octets_move_v1(
    pointer: *mut c_void,
    token: i64,
    value: u32,
) -> i64 {
    callback(pointer, 106, |context| {
        context.heap.octet_move(token, kind(value)?)
    })
}
pub(super) extern "C" fn khan_jit_octets_drop_v1(
    pointer: *mut c_void,
    token: i64,
    value: u32,
    conditional: u8,
) {
    cleanup_callback(pointer, 106, |context| {
        if conditional > 1 {
            return Err(106);
        }
        context
            .heap
            .octet_drop(token, kind(value)?, conditional != 0)
    });
}
pub(super) extern "C" fn khan_jit_octets_view_len_v1(
    pointer: *mut c_void,
    token: i64,
    value: u32,
) -> i64 {
    callback(pointer, 106, |context| {
        context.heap.view_len(token, kind(value)?)
    })
}
pub(super) extern "C" fn khan_jit_octets_view_byte_v1(
    pointer: *mut c_void,
    token: i64,
    value: u32,
    index: i64,
) -> i64 {
    callback(pointer, 106, |context| {
        context.heap.view_byte(token, kind(value)?, index)
    })
}
pub(super) extern "C" fn khan_jit_octets_view_scalars_v1(pointer: *mut c_void, token: i64) -> i64 {
    callback(pointer, 106, |context| context.heap.view_scalars(token))
}
pub(super) extern "C" fn khan_jit_octets_view_scalar_v1(
    pointer: *mut c_void,
    token: i64,
    index: i64,
) -> i64 {
    callback(pointer, 106, |context| {
        context.heap.view_scalar(token, index)
    })
}
pub(super) extern "C" fn khan_jit_octets_view_copy_v1(
    pointer: *mut c_void,
    token: i64,
    value: u32,
    start: i64,
    end: i64,
) -> i64 {
    callback(pointer, 106, |context| {
        context.heap.view_copy(token, kind(value)?, start, end)
    })
}
pub(super) extern "C" fn khan_jit_octets_convert_v1(
    pointer: *mut c_void,
    token: i64,
    value: u32,
) -> i64 {
    callback(pointer, 106, |context| {
        context.heap.octet_convert(token, kind(value)?)
    })
}
pub(super) extern "C" fn khan_jit_octets_view_print_v1(pointer: *mut c_void, token: i64) {
    callback(pointer, 104, |context| {
        let RuntimeContext {
            heap,
            output,
            writer,
            max_output,
            ..
        } = context;
        heap.view_print(token, |bytes| {
            if bytes.len() > max_output.saturating_sub(output.len()) {
                return Err(102);
            }
            let text = std::str::from_utf8(bytes).map_err(|_| 106)?;
            if let Some(writer) = writer {
                let mut start = 0;
                while start < text.len() {
                    let mut end = start
                        .saturating_add(super::MAX_OUTPUT_CHUNK_BYTES)
                        .min(text.len());
                    while !text.is_char_boundary(end) {
                        end -= 1;
                    }
                    let chunk = &text[start..end];
                    writer.write_all(chunk.as_bytes()).map_err(|_| 104)?;
                    // Commit each complete acknowledged UTF-8 transport chunk.
                    output.push_str(chunk);
                    start = end;
                }
            } else {
                output.push_str(text);
            }
            Ok(())
        })
    });
}

pub(super) extern "C" fn khan_jit_octets_view_begin_v1(
    pointer: *mut c_void,
    token: i64,
    value: u32,
    start: i64,
    end: i64,
) -> i64 {
    callback(pointer, 106, |context| {
        context
            .heap
            .octet_view_begin(token, kind(value)?, start, end)
    })
}

pub(super) extern "C" fn khan_jit_octets_view_end_v1(pointer: *mut c_void, token: i64) {
    cleanup_callback(pointer, 106, |context| context.heap.octet_view_end(token));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Span, eval::RunLimits, test_allocator::NoAlloc};

    #[repr(C)]
    #[derive(Clone, Copy)]
    union CountedArm {
        handle: native::Handle,
        text: i64,
    }

    #[repr(C)]
    struct CountedOutcome {
        tag: u32,
        padding: u32,
        arm: CountedArm,
    }

    impl Default for CountedOutcome {
        fn default() -> Self {
            Self {
                tag: 0,
                padding: 0,
                arm: CountedArm {
                    handle: native::Handle::default(),
                },
            }
        }
    }

    struct CountedFixture {
        _rows: Box<[native::Row]>,
        _groups: Box<[native::Group]>,
        artifact: native::Artifact,
    }

    // SAFETY: the kernel preflights disjoint, aligned, initialized source and
    // empty destination storage for these exact immutable fixture rows.
    unsafe extern "C" fn counted_move(
        row: u32,
        source: *mut u8,
        destination: *mut u8,
        _: *mut u8,
    ) -> i32 {
        unsafe {
            match row {
                0 => destination.cast::<i64>().write(source.cast::<i64>().read()),
                1 | 2 => destination
                    .cast::<native::Handle>()
                    .write(source.cast::<native::Handle>().read()),
                3 | 4 => destination
                    .cast::<CountedOutcome>()
                    .write(source.cast::<CountedOutcome>().read()),
                _ => return 126,
            }
        }
        0
    }

    // SAFETY: the exact outcome row supplies exclusive aligned destination
    // storage and only the selected initialized source. Zero state is unused.
    unsafe extern "C" fn counted_outcome(
        row: u32,
        tag: u32,
        handle: *const native::Handle,
        payload: *mut u8,
        destination: *mut u8,
        _: *mut u8,
    ) -> i32 {
        if !matches!(row, 3 | 4) || tag > 1 {
            return 126;
        }
        let arm = if (row == 3 && tag == 0) || (row == 4 && tag == 1) {
            if handle.is_null() {
                return 126;
            }
            // SAFETY: Present/StillShared provides an initialized strong handle.
            CountedArm {
                handle: unsafe { handle.read() },
            }
        } else if row == 4 {
            if payload.is_null() {
                return 126;
            }
            // SAFETY: Extracted exclusively provides this fixture's i64 payload.
            CountedArm {
                text: unsafe { payload.cast::<i64>().read() },
            }
        } else {
            CountedArm {
                handle: native::Handle::default(),
            }
        };
        // SAFETY: the kernel retains this exact empty CountedOutcome allocation.
        unsafe {
            destination.cast::<CountedOutcome>().write(CountedOutcome {
                tag,
                padding: 0,
                arm,
            })
        };
        0
    }

    // SAFETY: row binds initialized payload storage, exclusive zeroed u64
    // continuation storage, and a distinct writable Action. No callback reentry.
    unsafe extern "C" fn counted_drop_step(
        row: u32,
        payload: *mut u8,
        frame: *mut u8,
        out: *mut native::Action,
    ) -> i32 {
        // SAFETY: every fixture row reserves this exact aligned frame.
        let cursor = unsafe { &mut *frame.cast::<u64>() };
        let mut action = native::Action::default();
        if *cursor == 0 {
            let (active_row, data) = match row {
                0..=2 => (row, payload),
                3 | 4 => {
                    // SAFETY: these two rows bind an initialized CountedOutcome.
                    let outcome = unsafe { &*payload.cast::<CountedOutcome>() };
                    if outcome.tag > 1 {
                        return 126;
                    }
                    if row == 3 && outcome.tag == 1 {
                        // SAFETY: out is distinct writable Action storage.
                        unsafe { out.write(action) };
                        return 0;
                    }
                    (
                        if row == 4 && outcome.tag == 0 { 0 } else { 1 },
                        (&raw const outcome.arm).cast::<u8>().cast_mut(),
                    )
                }
                _ => return 126,
            };
            if active_row == 0 {
                action.opcode = 2;
                action.octet_kind = 1;
                // SAFETY: the selected active row contains an initialized token.
                action.octet = unsafe { data.cast::<i64>().read() };
            } else {
                action.opcode = 1;
                action.expected_row = active_row;
                // SAFETY: the selected active arm contains an initialized handle.
                action.handle = unsafe { data.cast::<native::Handle>().read() };
            }
            *cursor = 1;
        }
        // SAFETY: out is distinct writable Action storage.
        unsafe { out.write(action) };
        0
    }

    impl CountedFixture {
        fn new(family: u32) -> Self {
            assert!(matches!(family, 0 | 2));
            let identity = b"checked counted text fixture";
            let rows = (0..5)
                .map(|kind| native::Row {
                    size: match kind {
                        0 => std::mem::size_of::<i64>(),
                        1 | 2 => std::mem::size_of::<native::Handle>(),
                        _ => std::mem::size_of::<CountedOutcome>(),
                    } as u64,
                    align: 8,
                    state_size: 0,
                    state_align: 1,
                    frame_size: 8,
                    frame_align: 8,
                    kind,
                    group: if kind == 0 { u32::MAX } else { 0 },
                    move_value: Some(counted_move),
                    write_outcome: Some(counted_outcome),
                    drop_step: Some(counted_drop_step),
                    identity: identity.as_ptr(),
                    identity_bytes: identity.len() as u64,
                })
                .collect::<Vec<_>>()
                .into_boxed_slice();
            let groups = vec![native::Group {
                payload_row: 0,
                strong_row: 1,
                weak_row: 2,
                upgrade_row: 3,
                unwrap_row: 4,
                family,
            }]
            .into_boxed_slice();
            let artifact = native::Artifact {
                version: 2,
                pointer_bits: usize::BITS,
                little_endian: u32::from(cfg!(target_endian = "little")),
                atomic_bits: usize::BITS,
                target_triple: b"test-native-triple".as_ptr(),
                target_triple_bytes: 18,
                data_layout: b"test-native-layout".as_ptr(),
                data_layout_bytes: 18,
                identity: identity.as_ptr(),
                identity_bytes: identity.len() as u64,
                rows: rows.as_ptr(),
                row_count: rows.len() as u64,
                groups: groups.as_ptr(),
                group_count: groups.len() as u64,
                runtime_version: 1,
                allocator_version: 1,
                failure_version: 1,
            };
            Self {
                _rows: rows,
                _groups: groups,
                artifact,
            }
        }
    }

    // SAFETY: this uses the same initialized fixture rows and cursor contract as
    // counted_drop_step, but row zero owns a Buffer rather than an octet.
    unsafe extern "C" fn buffer_drop_step(
        row: u32,
        payload: *mut u8,
        frame: *mut u8,
        out: *mut native::Action,
    ) -> i32 {
        // SAFETY: caller retains the exact fixture payload, frame and action.
        let status = unsafe { counted_drop_step(row, payload, frame, out) };
        if status == 0 {
            // SAFETY: the delegated callback initialized this exclusive Action.
            let action = unsafe { &mut *out };
            if action.opcode == 2 {
                action.opcode = 3;
                action.octet_kind = 0;
            }
        }
        status
    }

    impl CountedFixture {
        fn buffer(family: u32) -> Self {
            let mut fixture = Self::new(family);
            for row in &mut fixture._rows {
                row.drop_step = Some(buffer_drop_step);
            }
            // Publish fresh shared provenance after final descriptor mutation.
            fixture.artifact.rows = fixture._rows.as_ptr();
            fixture
        }
    }

    #[test]
    fn buffer_hooks_preserve_token_allocation_and_exact_ordinary_charges_through_unwrap() {
        for family in [0, 2] {
            let fixture = CountedFixture::buffer(family);
            let mut context = RuntimeContext::new(&RunLimits::default()).unwrap();
            assert_eq!(
                khan_jit_shared_open_v1(context.as_opaque_ptr(), &fixture.artifact),
                0
            );
            let mut token = context.heap.allocate(3).unwrap();
            context.heap.set(token, 1, 73).unwrap();
            let original = token;
            let mut strong = native::Handle::default();
            assert_eq!(
                khan_jit_shared_new_v1(
                    context.as_opaque_ptr(),
                    1,
                    &counted_storage(&mut token),
                    &mut strong
                ),
                0
            );
            let control_bytes = context.live_bytes() - 24;
            assert!(control_bytes > 0);
            assert_eq!(context.live_handles(), 2);
            let mut retained = native::Handle::default();
            let mut weak = native::Handle::default();
            assert_eq!(
                khan_jit_shared_retain_v1(context.as_opaque_ptr(), 1, &strong, &mut retained),
                0
            );
            assert_eq!(
                khan_jit_shared_downgrade_v1(context.as_opaque_ptr(), 1, &strong, &mut weak),
                0
            );
            let mut outcome = CountedOutcome::default();
            let mut state = 0u8;
            assert_eq!(
                khan_jit_shared_unwrap_v1(
                    context.as_opaque_ptr(),
                    1,
                    &strong,
                    4,
                    &counted_storage(&mut outcome),
                    &counted_storage(&mut state)
                ),
                0
            );
            assert_eq!(outcome.tag, 1);
            // SAFETY: StillShared initializes the handle arm.
            assert_eq!(unsafe { outcome.arm.handle }, strong);
            assert_eq!(
                khan_jit_shared_release_v1(context.as_opaque_ptr(), 1, &retained),
                0
            );
            let mut payload = std::ptr::null();
            assert_eq!(
                khan_jit_shared_payload_v1(context.as_opaque_ptr(), 1, &strong, &mut payload),
                0
            );
            // SAFETY: strong remains live while reading its initialized Buffer token.
            assert_eq!(unsafe { payload.cast::<i64>().read() }, original);
            assert_eq!(context.heap.length(original), Ok(3));
            assert_eq!(context.heap.get(original, 1), Ok(73));
            {
                let _no_alloc = NoAlloc::new();
                assert_eq!(
                    khan_jit_shared_unwrap_v1(
                        context.as_opaque_ptr(),
                        1,
                        &strong,
                        4,
                        &counted_storage(&mut outcome),
                        &counted_storage(&mut state)
                    ),
                    0
                );
            }
            assert_eq!(outcome.tag, 0);
            // SAFETY: Extracted initializes the original token arm.
            let extracted = unsafe { outcome.arm.text };
            assert_eq!(extracted, original);
            assert_eq!(
                (context.live_bytes(), context.live_handles()),
                (24 + control_bytes, 2)
            );
            assert_eq!(context.heap.get(extracted, 1), Ok(73));
            assert_eq!(
                khan_jit_shared_upgrade_v1(
                    context.as_opaque_ptr(),
                    2,
                    &weak,
                    3,
                    &counted_storage(&mut outcome)
                ),
                0
            );
            assert_eq!(outcome.tag, 1);
            assert_eq!(
                khan_jit_shared_release_v1(context.as_opaque_ptr(), 2, &weak),
                0
            );
            assert_eq!((context.live_bytes(), context.live_handles()), (24, 1));
            let moved = context.heap.move_owner(extracted).unwrap();
            assert_ne!(moved, original);
            assert_eq!(context.heap.get(original, 1), Err(106));
            context.heap.drop_owner(moved, false).unwrap();
            context.finish_cleanup();
            assert_eq!(context.releases(), [control_bytes, 24]);
            assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
            assert_eq!(context.diagnostic(), None);
        }
    }

    #[test]
    fn buffer_hooks_sweep_once_after_trap_without_allocating_or_losing_diagnostic() {
        for family in [0, 2] {
            let fixture = CountedFixture::buffer(family);
            let mut context = RuntimeContext::new(&RunLimits::default()).unwrap();
            assert_eq!(
                khan_jit_shared_open_v1(context.as_opaque_ptr(), &fixture.artifact),
                0
            );
            let mut token = context.heap.allocate(2).unwrap();
            let mut strong = native::Handle::default();
            assert_eq!(
                khan_jit_shared_new_v1(
                    context.as_opaque_ptr(),
                    1,
                    &counted_storage(&mut token),
                    &mut strong
                ),
                0
            );
            let control_bytes = context.live_bytes() - 16;
            let mut weak = native::Handle::default();
            assert_eq!(
                khan_jit_shared_downgrade_v1(context.as_opaque_ptr(), 1, &strong, &mut weak),
                0
            );
            super::super::khan_jit_fail(context.as_opaque_ptr(), 12, 7, 19);
            let original = context.diagnostic().unwrap();
            {
                let _no_alloc = NoAlloc::new();
                context.finish_cleanup();
                context.finish_cleanup();
            }
            assert_eq!(context.diagnostic(), Some(original));
            assert_eq!(context.releases(), [16, control_bytes]);
            assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
            assert_eq!(context.heap.get(token, 0), Err(106));
        }
    }

    #[test]
    fn buffer_hooks_reject_wrong_stale_borrowed_and_octet_tokens_before_publication() {
        for family in [0, 2] {
            for case in 0..6 {
                let fixture = CountedFixture::buffer(family);
                let mut context = RuntimeContext::new(&RunLimits::default()).unwrap();
                assert_eq!(
                    khan_jit_shared_open_v1(context.as_opaque_ptr(), &fixture.artifact),
                    0
                );
                let owner = context.heap.allocate(1).unwrap();
                context.heap.set(owner, 0, 41).unwrap();
                let mut token = match case {
                    0 => 0,
                    1 => -1,
                    2 => {
                        context.heap.move_owner(owner).unwrap();
                        owner
                    }
                    3 => {
                        context.heap.returned_borrow(owner, owner, 0).unwrap();
                        owner
                    }
                    4 => context.heap.allocate_octets(OctetKind::Text, b"x").unwrap(),
                    5 => context
                        .heap
                        .allocate_octets(OctetKind::Bytes, b"x")
                        .unwrap(),
                    _ => unreachable!(),
                };
                let before = (context.live_bytes(), context.live_handles());
                let mut out = native::Handle::default();
                assert_eq!(
                    khan_jit_shared_new_v1(
                        context.as_opaque_ptr(),
                        1,
                        &counted_storage(&mut token),
                        &mut out
                    ),
                    126
                );
                assert_eq!(out, native::Handle::default());
                assert_eq!((context.live_bytes(), context.live_handles()), before);
                // Failed validation frees only the unpublished control allocation.
                assert_eq!(context.releases().len(), 1);
                assert!(context.releases()[0] > 0);
                let original = context.diagnostic().unwrap();
                assert_eq!(original.code, "R126");
                context.finish_cleanup();
                assert_eq!(context.diagnostic(), Some(original));
                assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
            }
        }
    }

    #[test]
    fn buffer_hooks_reserve_control_in_addition_to_exact_ordinary_heap_quota() {
        for family in [0, 2] {
            let fixture = CountedFixture::buffer(family);
            let mut probe = RuntimeContext::new(&RunLimits::default()).unwrap();
            assert_eq!(
                khan_jit_shared_open_v1(probe.as_opaque_ptr(), &fixture.artifact),
                0
            );
            let mut token = probe.heap.allocate(1).unwrap();
            let mut strong = native::Handle::default();
            assert_eq!(
                khan_jit_shared_new_v1(
                    probe.as_opaque_ptr(),
                    1,
                    &counted_storage(&mut token),
                    &mut strong
                ),
                0
            );
            let exact = probe.live_bytes();
            probe.finish_cleanup();
            for short in [false, true] {
                let limits = RunLimits {
                    max_heap_bytes: exact - usize::from(short),
                    ..RunLimits::default()
                };
                let mut context = RuntimeContext::new(&limits).unwrap();
                assert_eq!(
                    khan_jit_shared_open_v1(context.as_opaque_ptr(), &fixture.artifact),
                    0
                );
                let mut token = context.heap.allocate(1).unwrap();
                context.heap.set(token, 0, 91).unwrap();
                let mut strong = native::Handle::default();
                let status = khan_jit_shared_new_v1(
                    context.as_opaque_ptr(),
                    1,
                    &counted_storage(&mut token),
                    &mut strong,
                );
                if short {
                    assert_eq!(status, 120);
                    assert_eq!(strong, native::Handle::default());
                    assert_eq!((context.live_bytes(), context.live_handles()), (8, 1));
                    assert_eq!(context.heap.get(token, 0), Ok(91));
                    assert!(context.releases().is_empty());
                } else {
                    assert_eq!(status, 0);
                    assert_eq!((context.live_bytes(), context.live_handles()), (exact, 2));
                    assert_eq!(
                        khan_jit_shared_release_v1(context.as_opaque_ptr(), 1, &strong),
                        0
                    );
                    assert_eq!(context.releases(), [8, exact - 8]);
                }
                context.finish_cleanup();
                assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
            }
        }
    }

    #[test]
    fn buffer_artifact_version_one_rejects_without_opening_or_touching_heap() {
        let mut fixture = CountedFixture::buffer(0);
        fixture.artifact.version = 1;
        let mut context = RuntimeContext::new(&RunLimits::default()).unwrap();
        assert_eq!(
            khan_jit_shared_open_v1(context.as_opaque_ptr(), &fixture.artifact),
            123
        );
        assert!(context.shared.is_null());
        assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
        assert!(context.releases().is_empty());
    }
    #[test]
    fn buffer_extracted_outcome_and_zero_length_owners_release_once_without_allocation() {
        for family in [0, 2] {
            for length in [0, 2] {
                let fixture = CountedFixture::buffer(family);
                let mut context = RuntimeContext::new(&RunLimits::default()).unwrap();
                assert_eq!(
                    khan_jit_shared_open_v1(context.as_opaque_ptr(), &fixture.artifact),
                    0
                );
                let mut token = context.heap.allocate(length).unwrap();
                let mut strong = native::Handle::default();
                assert_eq!(
                    khan_jit_shared_new_v1(
                        context.as_opaque_ptr(),
                        1,
                        &counted_storage(&mut token),
                        &mut strong
                    ),
                    0
                );
                let ordinary_bytes = length as usize * std::mem::size_of::<i64>();
                let control_bytes = context.live_bytes() - ordinary_bytes;
                let mut outcome = CountedOutcome::default();
                let mut state = 0u8;
                let mut frame = 0u64;
                {
                    let _no_alloc = NoAlloc::new();
                    assert_eq!(
                        khan_jit_shared_unwrap_v1(
                            context.as_opaque_ptr(),
                            1,
                            &strong,
                            4,
                            &counted_storage(&mut outcome),
                            &counted_storage(&mut state)
                        ),
                        0
                    );
                    assert_eq!(outcome.tag, 0);
                    assert_eq!(
                        khan_jit_shared_drop_value_v1(
                            context.as_opaque_ptr(),
                            4,
                            &counted_storage(&mut outcome),
                            &counted_storage(&mut frame)
                        ),
                        0
                    );
                }
                assert_eq!(context.releases(), [control_bytes, ordinary_bytes]);
                assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
                context.finish_cleanup();
                assert_eq!(context.releases(), [control_bytes, ordinary_bytes]);
                assert_eq!(context.diagnostic(), None);
            }
        }
    }

    fn counted_storage<T>(value: &mut T) -> native::Span {
        native::Span {
            data: (value as *mut T).cast(),
            bytes: std::mem::size_of::<T>() as u64,
        }
    }

    #[test]
    fn counted_hooks_refresh_relocated_heap_and_release_local_and_atomic_text_once() {
        for family in [0, 2] {
            let fixture = CountedFixture::new(family);
            let mut context = RuntimeContext::new(&RunLimits::default()).unwrap();
            assert_eq!(
                khan_jit_shared_open_v1(context.as_opaque_ptr(), &fixture.artifact),
                0
            );
            let mut text = khan_jit_octets_new_v1(context.as_opaque_ptr(), 1, "A\0λ".as_ptr(), 4);
            assert_ne!(text, 0);
            let source = counted_storage(&mut text);
            let mut strong = native::Handle::default();
            assert_eq!(
                khan_jit_shared_new_v1(context.as_opaque_ptr(), 1, &source, &mut strong),
                0
            );
            assert_eq!(strong.family, family as u8);
            let control_bytes = context.live_bytes() - 4;
            assert!(control_bytes > 0);
            let mut retained = native::Handle::default();
            assert_eq!(
                khan_jit_shared_retain_v1(context.as_opaque_ptr(), 1, &strong, &mut retained),
                0
            );
            let mut weak = native::Handle::default();
            assert_eq!(
                khan_jit_shared_downgrade_v1(context.as_opaque_ptr(), 1, &strong, &mut weak),
                0
            );
            let old_address = (&raw const context).addr();
            let mut context = Box::new(context);
            assert_ne!(old_address, (&raw const *context).addr());
            assert_eq!(context.live_bytes(), control_bytes + 4);
            let token = {
                let mut payload = std::ptr::null();
                assert_eq!(
                    khan_jit_shared_payload_v1(context.as_opaque_ptr(), 1, &strong, &mut payload),
                    0
                );
                // SAFETY: the fresh payload pointer denotes row0's live i64;
                // both strong obligations remain alive throughout all views.
                unsafe { payload.cast::<i64>().read() }
            };
            assert_eq!(token, text);
            let parent = khan_jit_octets_view_begin_v1(context.as_opaque_ptr(), token, 1, 1, 4);
            let child = khan_jit_octets_view_begin_v1(context.as_opaque_ptr(), parent, 1, 1, 3);
            assert_ne!(parent, 0);
            assert_ne!(child, 0);
            assert_eq!(
                khan_jit_octets_view_byte_v1(context.as_opaque_ptr(), parent, 1, 0),
                0
            );
            assert_eq!(
                khan_jit_octets_view_scalars_v1(context.as_opaque_ptr(), parent),
                2
            );
            assert_eq!(
                khan_jit_octets_view_scalar_v1(context.as_opaque_ptr(), child, 0),
                'λ' as i64
            );
            khan_jit_octets_view_print_v1(context.as_opaque_ptr(), parent);
            assert_eq!(context.output(), "\0λ");
            assert!(context.releases().is_empty());
            khan_jit_octets_view_end_v1(context.as_opaque_ptr(), child);
            khan_jit_octets_view_end_v1(context.as_opaque_ptr(), parent);
            assert_eq!(
                khan_jit_shared_release_v1(context.as_opaque_ptr(), 1, &retained),
                0
            );
            assert!(context.releases().is_empty());
            assert_eq!(
                khan_jit_shared_release_v1(context.as_opaque_ptr(), 1, &strong),
                0
            );
            assert_eq!(context.releases(), [4]);
            assert_eq!(
                (context.live_bytes(), context.live_handles()),
                (control_bytes, 1)
            );
            assert_eq!(
                khan_jit_shared_release_v1(context.as_opaque_ptr(), 2, &weak),
                0
            );
            assert_eq!(context.releases(), [4, control_bytes]);
            assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
            assert!(!context.shared.is_null());
            context.finish_cleanup();
            context.finish_cleanup();
            assert!(context.shared.is_null());
            assert_eq!(context.diagnostic(), None);
            assert_eq!(context.releases(), [4, control_bytes]);
            assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
        }
    }

    #[test]
    fn counted_hooks_sweep_local_and_atomic_text_once_after_sticky_r012() {
        for family in [0, 2] {
            let fixture = CountedFixture::new(family);
            let mut context = RuntimeContext::new(&RunLimits::default()).unwrap();
            assert_eq!(
                khan_jit_shared_open_v1(context.as_opaque_ptr(), &fixture.artifact),
                0
            );
            let mut text = khan_jit_octets_new_v1(context.as_opaque_ptr(), 1, "A\0λ".as_ptr(), 4);
            assert_ne!(text, 0);
            let source = counted_storage(&mut text);
            let mut strong = native::Handle::default();
            assert_eq!(
                khan_jit_shared_new_v1(context.as_opaque_ptr(), 1, &source, &mut strong),
                0
            );
            let mut retained = native::Handle::default();
            assert_eq!(
                khan_jit_shared_retain_v1(context.as_opaque_ptr(), 1, &strong, &mut retained),
                0
            );
            let mut weak = native::Handle::default();
            assert_eq!(
                khan_jit_shared_downgrade_v1(context.as_opaque_ptr(), 1, &strong, &mut weak),
                0
            );
            let control_bytes = context.live_bytes() - 4;
            assert!(control_bytes > 0);
            let old_address = (&raw const context).addr();
            let mut context = Box::new(context);
            assert_ne!(old_address, (&raw const *context).addr());
            let token = {
                let mut payload = std::ptr::null();
                assert_eq!(
                    khan_jit_shared_payload_v1(context.as_opaque_ptr(), 1, &strong, &mut payload),
                    0
                );
                // SAFETY: the fresh pointer denotes row0's live i64 token.
                unsafe { payload.cast::<i64>().read() }
            };
            assert_eq!(token, text);
            let parent = khan_jit_octets_view_begin_v1(context.as_opaque_ptr(), token, 1, 1, 4);
            let child = khan_jit_octets_view_begin_v1(context.as_opaque_ptr(), parent, 1, 1, 3);
            assert_ne!(parent, 0);
            assert_ne!(child, 0);
            assert_eq!(
                khan_jit_octets_view_scalars_v1(context.as_opaque_ptr(), parent),
                2
            );
            assert_eq!(
                khan_jit_octets_view_scalar_v1(context.as_opaque_ptr(), child, 0),
                'λ' as i64
            );
            khan_jit_octets_view_print_v1(context.as_opaque_ptr(), parent);
            assert_eq!(context.output(), "\0λ");
            super::super::khan_jit_fail(context.as_opaque_ptr(), 12, 23, 31);
            let mut blocked = native::Handle::default();
            assert_eq!(
                khan_jit_shared_retain_v1(context.as_opaque_ptr(), 1, &strong, &mut blocked),
                12
            );
            assert_eq!(blocked, native::Handle::default());
            let original = context.diagnostic().unwrap();
            assert_eq!(original.code, "R012");
            assert_eq!(original.span, Span::new(23, 31));
            assert_eq!(context.live_bytes(), control_bytes + 4);
            assert!(context.releases().is_empty());
            assert_eq!(
                khan_jit_octets_new_v1(context.as_opaque_ptr(), 1, b"x".as_ptr(), 1),
                0
            );
            khan_jit_octets_view_print_v1(context.as_opaque_ptr(), child);
            // Both strong obligations stay alive until lexical views have ended.
            khan_jit_octets_view_end_v1(context.as_opaque_ptr(), child);
            khan_jit_octets_view_end_v1(context.as_opaque_ptr(), parent);
            assert_eq!(context.heap.view_len(child, OctetKind::Text), Err(106));
            assert_eq!(context.heap.view_len(parent, OctetKind::Text), Err(106));
            assert_eq!(context.output(), "\0λ");
            assert!(context.releases().is_empty());
            assert!(!context.shared.is_null());
            assert_eq!(
                khan_jit_shared_release_v1(context.as_opaque_ptr(), 1, &retained),
                12
            );
            // Leave the original strong and weak counts for terminal inventory.
            context.finish_cleanup();
            assert!(context.shared.is_null());
            assert_eq!(context.diagnostic(), Some(original.clone()));
            assert_eq!(context.releases(), [4, control_bytes]);
            assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
            context.finish_cleanup();
            assert_eq!(context.diagnostic(), Some(original));
            assert_eq!(context.releases(), [4, control_bytes]);
            assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
        }
    }

    #[test]
    fn counted_outcome_glue_upgrades_and_unwraps_local_and_atomic_text() {
        for family in [0, 2] {
            let fixture = CountedFixture::new(family);
            let mut context = RuntimeContext::new(&RunLimits::default()).unwrap();
            assert_eq!(
                khan_jit_shared_open_v1(context.as_opaque_ptr(), &fixture.artifact),
                0
            );
            let mut text = khan_jit_octets_new_v1(context.as_opaque_ptr(), 1, "A\0λ".as_ptr(), 4);
            assert_ne!(text, 0);
            let source = counted_storage(&mut text);
            let mut strong = native::Handle::default();
            assert_eq!(
                khan_jit_shared_new_v1(context.as_opaque_ptr(), 1, &source, &mut strong),
                0
            );
            let control_bytes = context.live_bytes() - 4;
            assert!(control_bytes > 0);
            let mut retained = native::Handle::default();
            assert_eq!(
                khan_jit_shared_retain_v1(context.as_opaque_ptr(), 1, &strong, &mut retained),
                0
            );
            let mut weak = native::Handle::default();
            assert_eq!(
                khan_jit_shared_downgrade_v1(context.as_opaque_ptr(), 1, &strong, &mut weak),
                0
            );
            let mut shared = CountedOutcome::default();
            let destination = counted_storage(&mut shared);
            let mut state = 0u8;
            let state_span = counted_storage(&mut state);
            assert_eq!(
                khan_jit_shared_unwrap_v1(
                    context.as_opaque_ptr(),
                    1,
                    &strong,
                    4,
                    &destination,
                    &state_span,
                ),
                0
            );
            assert_eq!(shared.tag, 1);
            // SAFETY: StillShared selects the initialized strong-handle arm.
            assert_eq!(unsafe { shared.arm.handle }, strong);
            let mut frame = 0u64;
            let destination = counted_storage(&mut shared);
            let frame_span = counted_storage(&mut frame);
            assert_eq!(
                khan_jit_shared_drop_value_v1(
                    context.as_opaque_ptr(),
                    4,
                    &destination,
                    &frame_span,
                ),
                0
            );
            assert!(context.releases().is_empty());

            let mut present = CountedOutcome::default();
            let destination = counted_storage(&mut present);
            assert_eq!(
                khan_jit_shared_upgrade_v1(context.as_opaque_ptr(), 2, &weak, 3, &destination,),
                0
            );
            assert_eq!(present.tag, 0);
            // SAFETY: Present selects the initialized strong-handle arm.
            assert_eq!(unsafe { present.arm.handle }, retained);
            let destination = counted_storage(&mut present);
            let frame_span = counted_storage(&mut frame);
            assert_eq!(
                khan_jit_shared_drop_value_v1(
                    context.as_opaque_ptr(),
                    3,
                    &destination,
                    &frame_span,
                ),
                0
            );
            assert!(context.releases().is_empty());

            let mut extracted = CountedOutcome::default();
            let destination = counted_storage(&mut extracted);
            let state_span = counted_storage(&mut state);
            assert_eq!(
                khan_jit_shared_unwrap_v1(
                    context.as_opaque_ptr(),
                    1,
                    &retained,
                    4,
                    &destination,
                    &state_span,
                ),
                0
            );
            assert_eq!(extracted.tag, 0);
            // SAFETY: Extracted selects the initialized i64 text-token arm.
            let token = unsafe { extracted.arm.text };
            assert_eq!(token, text);
            assert_eq!(
                khan_jit_octets_view_scalars_v1(context.as_opaque_ptr(), token),
                3
            );
            assert_eq!(
                khan_jit_octets_view_scalar_v1(context.as_opaque_ptr(), token, 2),
                'λ' as i64
            );
            assert!(context.releases().is_empty());
            assert_eq!(context.live_bytes(), control_bytes + 4);

            let mut absent = CountedOutcome::default();
            let destination = counted_storage(&mut absent);
            assert_eq!(
                khan_jit_shared_upgrade_v1(context.as_opaque_ptr(), 2, &weak, 3, &destination,),
                0
            );
            assert_eq!(absent.tag, 1);
            let destination = counted_storage(&mut absent);
            let frame_span = counted_storage(&mut frame);
            assert_eq!(
                khan_jit_shared_drop_value_v1(
                    context.as_opaque_ptr(),
                    3,
                    &destination,
                    &frame_span,
                ),
                0
            );
            assert!(context.releases().is_empty());
            let destination = counted_storage(&mut extracted);
            let frame_span = counted_storage(&mut frame);
            assert_eq!(
                khan_jit_shared_drop_value_v1(
                    context.as_opaque_ptr(),
                    4,
                    &destination,
                    &frame_span,
                ),
                0
            );
            assert_eq!(context.releases(), [4]);
            assert_eq!(
                (context.live_bytes(), context.live_handles()),
                (control_bytes, 1)
            );
            assert_eq!(
                khan_jit_shared_release_v1(context.as_opaque_ptr(), 2, &weak),
                0
            );
            assert_eq!(context.releases(), [4, control_bytes]);
            assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
            assert!(!context.shared.is_null());
            context.finish_cleanup();
            context.finish_cleanup();
            assert!(context.shared.is_null());
            assert_eq!(context.diagnostic(), None);
            assert_eq!(context.releases(), [4, control_bytes]);
            assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
        }
    }

    fn octet_context(limits: &RunLimits) -> RuntimeContext<'static> {
        let mut context = RuntimeContext::new(limits).unwrap();
        // Shared open performs this admission before generated octet operations.
        context.heap.shared_enable_octet_views().unwrap();
        context
    }

    #[test]
    fn text_writer_failure_commits_utf8_chunks_but_not_a_partial_failed_chunk() {
        let prefix = "x".repeat(511);
        let payload = format!("{prefix}λ\0{}", "y".repeat(300));
        let mut physical = [0u8; 512];
        let mut writer = std::io::Cursor::new(physical.as_mut_slice());
        {
            let mut context =
                RuntimeContext::with_writer(&RunLimits::default(), Some(&mut writer)).unwrap();
            context.heap.shared_enable_octet_views().unwrap();
            let text = khan_jit_octets_new_v1(
                context.as_opaque_ptr(),
                1,
                payload.as_ptr(),
                payload.len() as i64,
            );
            super::super::khan_jit_tick(context.as_opaque_ptr(), 19, 27);
            khan_jit_octets_view_print_v1(context.as_opaque_ptr(), text);
            let failure = context.diagnostic().unwrap();
            assert_eq!(failure.code, "R104");
            assert_eq!(failure.span, Span::new(19, 27));
            assert_eq!(context.output(), prefix);
            khan_jit_octets_drop_v1(context.as_opaque_ptr(), text, 1, 0);
            context.finish_cleanup();
            assert_eq!(context.diagnostic(), Some(failure));
            assert_eq!(context.releases(), [payload.len()]);
            assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
        }
        // The failed second packet physically wrote half of λ. Only the
        // complete first UTF-8 packet belongs to the acknowledged output.
        assert_eq!(writer.position(), 512);
        assert_eq!(physical.as_slice(), &payload.as_bytes()[..512]);
    }

    #[test]
    fn every_octet_adapter_uses_the_invocation_heap() {
        let mut context = octet_context(&RunLimits::default());
        let pointer = context.as_opaque_ptr();
        let literal = "aé";
        let text = khan_jit_octets_new_v1(pointer, 1, literal.as_ptr(), literal.len() as i64);
        assert_ne!(text, 0);
        assert_eq!(khan_jit_octets_view_len_v1(pointer, text, 1), 3);
        assert_eq!(khan_jit_octets_view_byte_v1(pointer, text, 1, 1), 0xc3);
        assert_eq!(khan_jit_octets_view_scalars_v1(pointer, text), 2);
        assert_eq!(khan_jit_octets_view_scalar_v1(pointer, text, 1), 'é' as i64);
        let copy = khan_jit_octets_view_copy_v1(pointer, text, 1, 1, 3);
        let moved = khan_jit_octets_move_v1(pointer, copy, 1);
        assert_ne!(moved, copy);
        assert_eq!(khan_jit_octets_convert_v1(pointer, moved, 1), moved);
        assert_eq!(khan_jit_octets_convert_v1(pointer, moved, 2), moved);
        khan_jit_octets_view_print_v1(pointer, moved);
        assert_eq!(context.output(), "é");
        let pointer = context.as_opaque_ptr();
        khan_jit_octets_drop_v1(pointer, copy, 1, 1);
        khan_jit_octets_drop_v1(pointer, moved, 1, 0);
        khan_jit_octets_drop_v1(pointer, text, 1, 0);
        assert_eq!(context.diagnostic(), None);
        assert_eq!(context.live_bytes(), 0);
        assert_eq!(context.live_handles(), 0);
        assert_eq!(context.releases(), [2, 3]);
    }

    #[test]
    fn octet_output_commits_complete_chunks_and_view_cleanup_survives_sticky_failure() {
        let limits = RunLimits {
            max_output_bytes: 3,
            ..RunLimits::default()
        };
        let mut context = octet_context(&limits);
        let pointer = context.as_opaque_ptr();
        let text = khan_jit_octets_new_v1(pointer, 1, "aéz".as_ptr(), 4);
        let parent = khan_jit_octets_view_begin_v1(pointer, text, 1, 1, 3);
        let child = khan_jit_octets_view_begin_v1(pointer, parent, 1, 0, 2);
        assert_ne!(child, 0);
        khan_jit_octets_view_print_v1(pointer, child);
        super::super::khan_jit_tick(pointer, 8, 13);
        khan_jit_octets_view_print_v1(pointer, child);
        let original = context.diagnostic().unwrap();
        assert_eq!(context.output(), "é");
        assert_eq!(original.code, "R102");
        assert_eq!(original.span, Span::new(8, 13));
        let bytes = context.live_bytes();
        let pointer = context.as_opaque_ptr();
        assert_eq!(khan_jit_octets_convert_v1(pointer, text, 1), 0);
        assert_eq!(khan_jit_octets_view_begin_v1(pointer, child, 1, 0, 2), 0);
        assert_eq!(khan_jit_octets_view_copy_v1(pointer, child, 1, 0, 2), 0);
        assert_eq!(khan_jit_octets_new_v1(pointer, 1, b"x".as_ptr(), 1), 0);
        khan_jit_octets_view_print_v1(pointer, child);
        assert_eq!(context.live_bytes(), bytes);
        assert_eq!(context.output(), "é");
        let pointer = context.as_opaque_ptr();
        // Compiler cleanup ends children before their parent, even after failure.
        {
            let _no_alloc = NoAlloc::new();
            khan_jit_octets_view_end_v1(pointer, child);
            khan_jit_octets_view_end_v1(pointer, parent);
            khan_jit_octets_drop_v1(pointer, text, 1, 0);
        }
        assert_eq!(context.heap.view_len(child, OctetKind::Text), Err(106));
        assert_eq!(context.heap.view_len(parent, OctetKind::Text), Err(106));
        assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
        assert_eq!(context.releases(), [4]);
        let pointer = context.as_opaque_ptr();
        // Repeated invalid cleanup neither releases twice nor replaces R102.
        khan_jit_octets_view_end_v1(pointer, child);
        khan_jit_octets_drop_v1(pointer, text, 1, 0);
        {
            let _no_alloc = NoAlloc::new();
            context.finish_cleanup();
            context.finish_cleanup();
        }
        assert_eq!(context.releases(), [4]);
        assert_eq!(context.diagnostic(), Some(original));
        let mut fresh = octet_context(&limits);
        let pointer = fresh.as_opaque_ptr();
        let text = khan_jit_octets_new_v1(pointer, 1, "ok".as_ptr(), 2);
        let view = khan_jit_octets_view_begin_v1(pointer, text, 1, 0, 2);
        khan_jit_octets_view_print_v1(pointer, view);
        khan_jit_octets_view_end_v1(pointer, view);
        khan_jit_octets_drop_v1(pointer, text, 1, 0);
        assert_eq!(fresh.output(), "ok");
        assert_eq!(fresh.diagnostic(), None);
        assert_eq!((fresh.live_bytes(), fresh.live_handles()), (0, 0));
    }

    #[test]
    fn octet_failures_keep_typed_diagnostics_and_utf8_offset() {
        for (bytes, code) in [(&[b'a', 0xff][..], "TX102"), (&b"ok"[..], "TX101")] {
            let mut context = octet_context(&RunLimits::default());
            let pointer = context.as_opaque_ptr();
            super::super::khan_jit_tick(pointer, 4, 9);
            let text = khan_jit_octets_new_v1(pointer, 1, bytes.as_ptr(), bytes.len() as i64);
            if code == "TX101" {
                khan_jit_octets_view_scalar_v1(pointer, text, 99);
            }
            let diagnostic = context.diagnostic().unwrap();
            assert_eq!(diagnostic.code, code);
            assert_eq!(diagnostic.span, Span::new(4, 9));
            if code == "TX102" {
                assert_eq!(diagnostic.message, "invalid UTF-8 at byte 1");
            }
            context.finish_cleanup();
            assert_eq!(context.live_handles(), 0);
        }
        let mut context = octet_context(&RunLimits::default());
        let pointer = context.as_opaque_ptr();
        let text = khan_jit_octets_new_v1(pointer, 1, "é".as_ptr(), 2);
        khan_jit_octets_view_copy_v1(pointer, text, 1, 0, 1);
        assert_eq!(context.diagnostic().unwrap().code, "TX103");
        context.finish_cleanup();
        assert_eq!(context.live_bytes(), 0);
    }

    #[test]
    fn nested_views_keep_unicode_nul_extents_and_copy_into_independent_owners() {
        let mut context = octet_context(&RunLimits::default());
        let pointer = context.as_opaque_ptr();
        let literal = "aé\0🦀z";
        let owner = khan_jit_octets_new_v1(pointer, 1, literal.as_ptr(), literal.len() as i64);
        let parent = khan_jit_octets_view_begin_v1(pointer, owner, 1, 1, 8);
        let child = khan_jit_octets_view_begin_v1(pointer, parent, 1, 2, 7);
        assert_ne!(child, 0);
        assert_eq!(khan_jit_octets_view_len_v1(pointer, owner, 1), 9);
        assert_eq!(khan_jit_octets_view_len_v1(pointer, parent, 1), 7);
        assert_eq!(khan_jit_octets_view_len_v1(pointer, child, 1), 5);
        assert_eq!(khan_jit_octets_view_byte_v1(pointer, child, 1, 0), 0);
        assert_eq!(khan_jit_octets_view_byte_v1(pointer, child, 1, 1), 0xf0);
        assert_eq!(khan_jit_octets_view_scalars_v1(pointer, child), 2);
        assert_eq!(khan_jit_octets_view_scalar_v1(pointer, child, 0), 0);
        assert_eq!(
            khan_jit_octets_view_scalar_v1(pointer, child, 1),
            '🦀' as i64
        );
        let copy = khan_jit_octets_view_copy_v1(pointer, child, 1, 0, 5);
        assert_ne!(copy, 0);
        assert_eq!(khan_jit_octets_convert_v1(pointer, copy, 1), copy);
        assert_eq!(khan_jit_octets_view_byte_v1(pointer, copy, 2, 0), 0);
        let bytes = khan_jit_octets_view_begin_v1(pointer, copy, 2, 1, 5);
        assert_eq!(khan_jit_octets_view_len_v1(pointer, bytes, 2), 4);
        let decoded = khan_jit_octets_view_copy_v1(pointer, bytes, 2, 0, 4);
        assert_eq!(khan_jit_octets_convert_v1(pointer, decoded, 2), decoded);
        khan_jit_octets_view_print_v1(pointer, child);
        khan_jit_octets_view_print_v1(pointer, decoded);
        assert_eq!(context.output(), "\0🦀🦀");
        let pointer = context.as_opaque_ptr();
        khan_jit_octets_view_end_v1(pointer, child);
        khan_jit_octets_view_end_v1(pointer, parent);
        khan_jit_octets_drop_v1(pointer, owner, 1, 0);
        // Copies remain readable after the original owner has gone.
        assert_eq!(khan_jit_octets_view_byte_v1(pointer, bytes, 2, 0), 0xf0);
        khan_jit_octets_view_end_v1(pointer, bytes);
        khan_jit_octets_drop_v1(pointer, copy, 2, 0);
        khan_jit_octets_drop_v1(pointer, decoded, 1, 0);
        assert_eq!(context.diagnostic(), None);
        assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
        assert_eq!(context.releases().len(), 3);
        assert_eq!(context.releases().iter().sum::<usize>(), 18);
    }

    #[test]
    fn view_callbacks_report_extent_kind_and_unicode_boundaries() {
        type Operation = fn(*mut c_void, i64) -> i64;
        let cases: &[(Operation, &str)] = &[
            (
                |p, v| khan_jit_octets_view_begin_v1(p, v, 1, -1, 3),
                "TX101",
            ),
            (|p, v| khan_jit_octets_view_begin_v1(p, v, 1, 0, 4), "TX101"),
            (|p, v| khan_jit_octets_view_begin_v1(p, v, 1, 2, 1), "TX101"),
            (|p, v| khan_jit_octets_view_begin_v1(p, v, 1, 1, 3), "TX103"),
            (|p, v| khan_jit_octets_view_begin_v1(p, v, 2, 0, 3), "R106"),
            (|p, v| khan_jit_octets_view_len_v1(p, v, 99), "R106"),
            (|p, v| khan_jit_octets_view_byte_v1(p, v, 1, 3), "TX101"),
            (|p, v| khan_jit_octets_view_scalar_v1(p, v, 2), "TX101"),
            (|p, v| khan_jit_octets_view_copy_v1(p, v, 1, 0, 1), "TX103"),
        ];
        for &(operation, code) in cases {
            let mut context = octet_context(&RunLimits::default());
            let pointer = context.as_opaque_ptr();
            let owner = khan_jit_octets_new_v1(pointer, 1, "aé\0z".as_ptr(), 5);
            let view = khan_jit_octets_view_begin_v1(pointer, owner, 1, 1, 4);
            super::super::khan_jit_tick(pointer, 4, 9);
            assert_eq!(operation(pointer, view), 0);
            let original = context.diagnostic().unwrap();
            assert_eq!(original.code, code);
            assert_eq!(original.span, Span::new(4, 9));
            let pointer = context.as_opaque_ptr();
            khan_jit_octets_view_end_v1(pointer, view);
            khan_jit_octets_drop_v1(pointer, owner, 1, 0);
            context.finish_cleanup();
            assert_eq!(context.diagnostic(), Some(original));
            assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
            assert_eq!(context.releases(), [5]);
        }
    }

    #[test]
    fn lexical_views_cannot_be_moved_converted_or_dropped_as_owners() {
        type Operation = fn(*mut c_void, i64);
        let operations: &[Operation] = &[
            |p, v| {
                khan_jit_octets_move_v1(p, v, 1);
            },
            |p, v| {
                khan_jit_octets_convert_v1(p, v, 1);
            },
            |p, v| khan_jit_octets_drop_v1(p, v, 1, 0),
        ];
        for &operation in operations {
            for operate_on_owner in [false, true] {
                let mut context = octet_context(&RunLimits::default());
                let pointer = context.as_opaque_ptr();
                let owner = khan_jit_octets_new_v1(pointer, 1, b"ok".as_ptr(), 2);
                let view = khan_jit_octets_view_begin_v1(pointer, owner, 1, 0, 2);
                super::super::khan_jit_tick(pointer, 6, 11);
                operation(pointer, if operate_on_owner { owner } else { view });
                let original = context.diagnostic().unwrap();
                assert_eq!(original.code, "R106");
                assert_eq!(original.span, Span::new(6, 11));
                assert_eq!(context.live_bytes(), 2);
                assert!(context.releases().is_empty());
                let pointer = context.as_opaque_ptr();
                khan_jit_octets_view_end_v1(pointer, view);
                khan_jit_octets_drop_v1(pointer, owner, 1, 0);
                context.finish_cleanup();
                assert_eq!(context.diagnostic(), Some(original));
                assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
                assert_eq!(context.releases(), [2]);
            }
        }
    }

    #[test]
    fn ending_parent_with_live_child_fails_and_terminal_cleanup_drains_both() {
        let mut context = octet_context(&RunLimits::default());
        let pointer = context.as_opaque_ptr();
        let owner = khan_jit_octets_new_v1(pointer, 1, b"abc".as_ptr(), 3);
        let parent = khan_jit_octets_view_begin_v1(pointer, owner, 1, 0, 3);
        let child = khan_jit_octets_view_begin_v1(pointer, parent, 1, 1, 2);
        assert_ne!(child, 0);
        super::super::khan_jit_tick(pointer, 12, 18);
        khan_jit_octets_view_end_v1(pointer, parent);
        let original = context.diagnostic().unwrap();
        assert_eq!(original.code, "R106");
        assert_eq!(original.span, Span::new(12, 18));
        assert_eq!(context.heap.view_len(parent, OctetKind::Text), Ok(3));
        assert_eq!(context.heap.view_len(child, OctetKind::Text), Ok(1));
        assert_eq!(context.live_bytes(), 3);
        assert!(context.releases().is_empty());
        {
            let _no_alloc = NoAlloc::new();
            context.finish_cleanup();
            context.finish_cleanup();
        }
        assert_eq!(context.heap.view_len(parent, OctetKind::Text), Err(106));
        assert_eq!(context.heap.view_len(child, OctetKind::Text), Err(106));
        assert_eq!(context.diagnostic(), Some(original));
        assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
        assert_eq!(context.releases(), [3]);
    }
}
