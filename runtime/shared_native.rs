// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Private, trusted-compiler native ownership ABI. Aggregate pointers denote live
//! compiler storage, not arbitrary foreign memory. Pointer checks establish the
//! layout contract only; they cannot establish address provenance.
//!
//! # Trusted ABI storage contract
//! Every non-null ABI pointer is supplied by checked generated code, points into
//! a live allocation of the stated target layout, and remains valid for the
//! entire call. Descriptors and callback code are immutable and outlive their
//! invocation, including deliberately leaked controls. Writable output/scratch
//! storage is exclusively accessible and initially contains no live obligation.
//! Handle inputs denote affine obligations; a bit-copy is not a retain. Local
//! obligations stay on their invocation's creator thread. Close requires all
//! users and source loans to have ended. Null, extent and alignment checks only
//! reject malformed contracts; they cannot prove pointer provenance or liveness.
#![deny(unsafe_op_in_unsafe_fn)]
include!("shared_kernel.rs");

/// Open the standalone physical ABI with its process-wide ordinary heap.
///
/// # Safety
/// Artifact, limits and output obey the retained storage contract above.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn khan_shared_invocation_open_v1(
    artifact: *const Artifact,
    limits: *const Limits,
    out: *mut *mut Invocation,
) -> i32 {
    unsafe fn initialize(_: *mut std::ffi::c_void) -> Result<()> {
        super::buffers::shared_initialize()
    }
    unsafe fn octet(_: *mut std::ffi::c_void, token: i64, kind: u32, release: bool) -> Result<()> {
        super::buffers::shared_octet(token, kind, release)
    }
    unsafe fn buffer(_: *mut std::ffi::c_void, token: i64, release: bool) -> Result<()> {
        super::buffers::shared_buffer(token, release)
    }
    unsafe fn reserve(_: *mut std::ffi::c_void, _: usize) -> Result<()> {
        Ok(())
    }
    unsafe fn release(_: *mut std::ffi::c_void, _: usize, _: bool) {}
    // SAFETY: the caller retains the complete physical ABI artifact and storage.
    unsafe {
        open(
            artifact,
            limits,
            out,
            HeapHooks {
                data: ptr::null_mut(),
                initialize,
                octet,
                buffer,
                reserve,
                release,
                checked: false,
                #[cfg(test)]
                count_limit: COUNT_LIMIT,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_allocator::{NoAlloc, fail_after};
    use std::sync::{Arc, Barrier};

    use super::super::RUNTIME_TEST_LOCK as SERIAL;
    static PAUSE: AtomicBool = AtomicBool::new(false);
    static ENTERED: AtomicBool = AtomicBool::new(false);
    static RESUME: AtomicBool = AtomicBool::new(false);

    #[repr(C, align(8))]
    #[derive(Default)]
    struct TestOutcome {
        tag: u32,
        padding: u32,
        arm: [u8; 32],
    }
    #[repr(C)]
    struct Pair {
        child: Handle,
        text: i64,
    }
    struct Fixture {
        _rows: Box<[Row]>,
        _groups: Box<[Group]>,
        artifact: Artifact,
    }
    fn physical_size(row: u32) -> usize {
        match row {
            0 | 9 | 19 => 8,
            1 | 2 | 5 | 6 | 10 | 11 | 15 | 16 | 20 | 21 => 24,
            14 => 32,
            _ => 40,
        }
    }
    /// # Safety
    /// Runtime preflights disjoint live storage for this fixture's exact row;
    /// source is initialized and destination is empty. Fixture retains glue.
    unsafe extern "C" fn move_value(
        row: u32,
        source: *mut u8,
        destination: *mut u8,
        _: *mut u8,
    ) -> i32 {
        // SAFETY: runtime supplies this row's preflighted disjoint live ranges.
        unsafe { ptr::copy_nonoverlapping(source, destination, physical_size(row)) };
        0
    }
    /// # Safety
    /// Runtime reserves a writable aligned TestOutcome and supplies only the
    /// selected initialized handle/payload source, disjoint from destination.
    unsafe extern "C" fn outcome(
        row: u32,
        tag: u32,
        handle: *const Handle,
        payload: *mut u8,
        destination: *mut u8,
        _: *mut u8,
    ) -> i32 {
        // SAFETY: fixture rows bind exact writable/aligned TestOutcome storage.
        let value = unsafe { &mut *destination.cast::<TestOutcome>() };
        if tag > 1 {
            return 126;
        }
        let upgrade = matches!(row, 3 | 7 | 12 | 17 | 22);
        if upgrade && tag == 0 || !upgrade && tag == 1 {
            if handle.is_null() {
                return 126;
            }
            // SAFETY: selected source is an initialized Handle; destination arm
            // has 32 bytes and is disjoint, writable and correctly aligned.
            unsafe { ptr::copy_nonoverlapping(handle.cast::<u8>(), value.arm.as_mut_ptr(), 24) };
        } else if !upgrade {
            if payload.is_null() {
                return 126;
            }
            // SAFETY: fixture payload row selects initialized 8/32-byte storage;
            // the exclusive 32-byte arm is large enough and disjoint.
            unsafe {
                ptr::copy_nonoverlapping(
                    payload,
                    value.arm.as_mut_ptr(),
                    if row == 18 { 32 } else { 8 },
                )
            };
        }
        value.tag = tag;
        0
    }
    /// # Safety
    /// Payload follows this fixture row's active initialized layout. Runtime
    /// exclusively supplies its reserved u64 frame and writable Action object.
    unsafe extern "C" fn drop_step(
        row: u32,
        payload: *mut u8,
        frame: *mut u8,
        out: *mut Action,
    ) -> i32 {
        // SAFETY: fixture declares an exclusive initialized aligned u64 frame.
        let cursor = unsafe { &mut *frame.cast::<u64>() };
        // SAFETY: runtime supplies a distinct initialized writable Action object.
        let action = unsafe { &mut *out };
        *action = Action::default();
        if row == 0 {
            if PAUSE.load(Ordering::Acquire) {
                ENTERED.store(true, Ordering::Release);
                while !RESUME.load(Ordering::Acquire) {
                    std::thread::yield_now();
                }
            }
            return 0;
        }
        let mut index = row;
        let mut data = payload;
        if matches!(row, 3 | 4 | 7 | 8 | 12 | 13 | 17 | 18 | 22 | 23) {
            // SAFETY: these rows bind initialized aligned TestOutcome storage;
            // arm selection below follows only the actual validated tag.
            let value = unsafe { &*payload.cast::<TestOutcome>() };
            if value.tag > 1 {
                return 126;
            }
            let upgrade = matches!(row, 3 | 7 | 12 | 17 | 22);
            if upgrade && value.tag == 1 {
                return 0;
            }
            data = value.arm.as_ptr().cast_mut();
            index = match (row, value.tag) {
                (4, 1) | (3, 0) => 1,
                (8, 1) | (7, 0) => 5,
                (13, 1) | (12, 0) => 10,
                (18, 1) | (17, 0) => 15,
                (23, 1) | (22, 0) => 20,
                (4, 0) | (8, 0) => 0,
                (13, 0) => 9,
                (18, 0) => 14,
                (23, 0) => 19,
                _ => return 126,
            };
        }
        match index {
            0 => {}
            9 | 19 if *cursor == 0 => {
                action.opcode = 2;
                // SAFETY: active fixture row is an initialized i64 octet token.
                action.octet = unsafe { *data.cast::<i64>() };
                action.octet_kind = if index == 9 { 1 } else { 2 };
            }
            14 if *cursor < 2 => {
                // SAFETY: row14 binds live initialized Pair storage in this arm.
                let pair = unsafe { &*data.cast::<Pair>() };
                if *cursor == 0 {
                    action.opcode = 2;
                    action.octet = pair.text;
                    action.octet_kind = 1;
                } else {
                    action.opcode = 1;
                    action.expected_row = pair.child.type_row;
                    action.handle = pair.child;
                }
            }
            1 | 2 | 5 | 6 | 10 | 11 | 15 | 16 | 20 | 21 if *cursor == 0 => {
                action.opcode = 1;
                action.expected_row = index;
                // SAFETY: the selected active row has exact initialized Handle
                // storage and runtime keeps the parent payload alive.
                action.handle = unsafe { *data.cast::<Handle>() };
            }
            _ => {}
        }
        *cursor += 1;
        0
    }
    impl Fixture {
        fn new() -> Self {
            assert_eq!(super::super::buffers::shared_initialize(), Ok(()));
            let kinds = [
                (0, NONE),
                (1, 0),
                (2, 0),
                (3, 0),
                (4, 0),
                (1, 1),
                (2, 1),
                (3, 1),
                (4, 1),
                (0, NONE),
                (1, 2),
                (2, 2),
                (3, 2),
                (4, 2),
                (0, NONE),
                (1, 3),
                (2, 3),
                (3, 3),
                (4, 3),
                (0, NONE),
                (1, 4),
                (2, 4),
                (3, 4),
                (4, 4),
            ];
            let rows = kinds
                .into_iter()
                .enumerate()
                .map(|(i, (kind, group))| Row {
                    size: physical_size(i as u32) as u64,
                    align: 8,
                    state_size: 0,
                    state_align: 1,
                    frame_size: 8,
                    frame_align: 8,
                    kind,
                    group,
                    move_value: Some(move_value),
                    write_outcome: Some(outcome),
                    drop_step: Some(drop_step),
                    identity: b"test canonical source identity".as_ptr(),
                    identity_bytes: 30,
                })
                .collect::<Vec<_>>()
                .into_boxed_slice();
            let groups = [
                Group {
                    payload_row: 0,
                    strong_row: 1,
                    weak_row: 2,
                    upgrade_row: 3,
                    unwrap_row: 4,
                    family: 0,
                },
                Group {
                    payload_row: 0,
                    strong_row: 5,
                    weak_row: 6,
                    upgrade_row: 7,
                    unwrap_row: 8,
                    family: 2,
                },
                Group {
                    payload_row: 9,
                    strong_row: 10,
                    weak_row: 11,
                    upgrade_row: 12,
                    unwrap_row: 13,
                    family: 0,
                },
                Group {
                    payload_row: 14,
                    strong_row: 15,
                    weak_row: 16,
                    upgrade_row: 17,
                    unwrap_row: 18,
                    family: 0,
                },
                Group {
                    payload_row: 19,
                    strong_row: 20,
                    weak_row: 21,
                    upgrade_row: 22,
                    unwrap_row: 23,
                    family: 0,
                },
            ]
            .into_iter()
            .collect::<Vec<_>>()
            .into_boxed_slice();
            let artifact = Artifact {
                version: 2,
                pointer_bits: usize::BITS,
                little_endian: u32::from(cfg!(target_endian = "little")),
                atomic_bits: usize::BITS,
                target_triple: b"test-native-triple".as_ptr(),
                target_triple_bytes: 18,
                data_layout: b"test-native-layout".as_ptr(),
                data_layout_bytes: 18,
                identity: b"test full closure identity".as_ptr(),
                identity_bytes: 26,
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
        /// # Safety
        /// Self and its boxed descriptors must outlive the invocation, all users
        /// and any leaked controls. Test callers close every nonterminal context.
        unsafe fn open(&self, slots: u64) -> *mut Invocation {
            let limits = Limits {
                max_slots: slots,
                max_owned_bytes: 1 << 20,
                max_metadata_bytes: 1 << 24,
                max_work: 1 << 20,
            };
            let mut ctx = ptr::null_mut();
            // SAFETY: fixture owns live descriptor arrays/code; limits and output
            // are distinct initialized stack objects retained through this call.
            assert_eq!(
                unsafe { khan_shared_invocation_open_v1(&self.artifact, &limits, &mut ctx) },
                0
            );
            ctx
        }
    }
    fn storage<T>(value: &mut T) -> Span {
        Span {
            data: (value as *mut T).cast(),
            bytes: size_of::<T>() as u64,
        }
    }
    /// # Safety
    /// Ctx is a live fixture invocation; row is its scalar strong companion and
    /// Local operations stay on its creator. Returned Handle owns one obligation.
    unsafe fn new_scalar(ctx: *mut Invocation, row: u32, mut scalar: i64) -> Handle {
        let source = storage(&mut scalar);
        let mut handle = Handle::default();
        // SAFETY: exact scalar source and empty Handle are disjoint live stack
        // objects; the caller retains the fixture context and descriptor table.
        assert_eq!(
            unsafe { khan_shared_new_v1(ctx, row, &source, &mut handle) },
            0
        );
        handle
    }
    /// # Safety
    /// Ctx is live and value is an authentic fixture obligation; Local stays
    /// creator-confined, and the returned count observation grants no ownership.
    unsafe fn snapshot(ctx: *mut Invocation, value: &Handle) -> (usize, usize, u8) {
        // SAFETY: caller retains the initialized open fixture invocation.
        let context = unsafe { &*ctx };
        let pin = authenticate(context, value.type_row, value, value.strength == 1)
            .unwrap()
            .unwrap();
        let c = pin.control();
        // SAFETY: authenticated Pin keeps counts live and checks Local confinement.
        unsafe {
            (
                c.counts.load(false),
                c.counts.load(true),
                c.phase.load(Ordering::Acquire),
            )
        }
    }
    /// # Safety
    /// Ctx remains an open initialized fixture invocation for this observation.
    unsafe fn live_slots(ctx: *mut Invocation) -> usize {
        // SAFETY: caller retains this fixture context; registry access is locked.
        unsafe { &*ctx }
            .registry
            .lock()
            .unwrap()
            .slots
            .iter()
            .filter(|slot| !slot.control.is_null())
            .count()
    }
    /// # Safety
    /// Value is the initialized exact fixture row with unloaned affine leaves.
    /// Caller retains ctx/table and exclusively transfers value to cleanup.
    unsafe fn ordinary_drop<T>(ctx: *mut Invocation, row: u32, value: &mut T) -> i32 {
        let value = storage(value);
        let mut cursor = 0u64;
        let frame = storage(&mut cursor);
        // SAFETY: typed value and u64 frame are live aligned disjoint stack
        // allocations; fixture row sizes match T and caller grants its ownership.
        unsafe { khan_shared_drop_value_v1(ctx, row, &value, &frame) }
    }

    #[test]
    fn exact_counts_outcomes_failed_unwrap_and_dead_weak() {
        let _serial = SERIAL.lock().unwrap();
        // SAFETY: this serialized fixture owns descriptors through close, uses
        // disjoint typed stack buffers, and transfers each counted obligation
        // once. Arm reads follow successful runtime tags with alignment eight.
        unsafe {
            let fixture = Fixture::new();
            let ctx = fixture.open(8);
            let strong = new_scalar(ctx, 1, 0x1234);
            let mut other = Handle::default();
            let mut weak = Handle::default();
            assert_eq!(khan_shared_retain_v1(ctx, 1, &strong, &mut other), 0);
            assert_eq!(khan_shared_downgrade_v1(ctx, 1, &strong, &mut weak), 0);
            assert_eq!(snapshot(ctx, &strong), (2, 2, LIVE));
            let mut value = TestOutcome::default();
            let mut scratch = 0u64;
            let state = storage(&mut scratch);
            assert_eq!(
                khan_shared_unwrap_v1(ctx, 1, &strong, 4, &storage(&mut value), &state),
                0
            );
            assert_eq!(value.tag, 1);
            assert_eq!(*value.arm.as_ptr().cast::<Handle>(), strong);
            assert_eq!(snapshot(ctx, &strong), (2, 2, LIVE));
            assert_eq!(khan_shared_release_v1(ctx, 1, &other), 0);
            assert_eq!(
                khan_shared_unwrap_v1(ctx, 1, &strong, 4, &storage(&mut value), &state),
                0
            );
            assert_eq!(value.tag, 0);
            assert_eq!(*value.arm.as_ptr().cast::<i64>(), 0x1234);
            assert_eq!(snapshot(ctx, &weak), (0, 1, EXTRACTED));
            let mut dead_copy = Handle::default();
            assert_eq!(khan_shared_weak_retain_v1(ctx, 2, &weak, &mut dead_copy), 0);
            assert_eq!(snapshot(ctx, &weak), (0, 2, EXTRACTED));
            assert_eq!(
                khan_shared_upgrade_v1(ctx, 2, &weak, 3, &storage(&mut value)),
                0
            );
            assert_eq!(value.tag, 1);
            assert_eq!(khan_shared_release_v1(ctx, 2, &weak), 0);
            assert_eq!(khan_shared_release_v1(ctx, 2, &dead_copy), 0);
            let mut empty = Handle::default();
            assert_eq!(khan_shared_weak_empty_v1(ctx, 2, &mut empty), 0);
            assert_eq!((empty.slot, empty.generation), (0, 0));
            assert_eq!(
                khan_shared_upgrade_v1(ctx, 2, &empty, 3, &storage(&mut value)),
                0
            );
            assert_eq!(value.tag, 1);
            assert_eq!(khan_shared_release_v1(ctx, 2, &empty), 0);
            assert_eq!(live_slots(ctx), 0);
            assert_eq!(khan_shared_invocation_close_v1(ctx), 0);
        }
    }
    #[test]
    fn identity_slot_generation_count_ceiling_and_output_preflight() {
        let _serial = SERIAL.lock().unwrap();
        // SAFETY: all inspected allocations are live fixture/stack storage.
        // Malformed outputs are rejected before access; direct Local count edits
        // are creator-confined under a Pin and restored before consuming owners.
        unsafe {
            let fixture = Fixture::new();
            let ctx = fixture.open(1);
            let foreign = fixture.open(1);
            let strong = new_scalar(ctx, 1, 7);
            let mut output = Handle::default();
            assert_eq!(khan_shared_retain_v1(foreign, 1, &strong, &mut output), 122);
            let mut malformed = strong;
            malformed.reserved[0] = 1;
            assert_eq!(khan_shared_retain_v1(ctx, 1, &malformed, &mut output), 122);
            assert_eq!(khan_shared_retain_v1(ctx, 5, &strong, &mut output), 122);
            assert_eq!(khan_shared_retain_v1(ctx, 1, &strong, ptr::null_mut()), 125);
            assert_eq!(
                khan_shared_retain_v1(ctx, 1, &strong, (&strong as *const Handle).cast_mut()),
                125
            );
            let mut small = 0u64;
            let small_span = storage(&mut small);
            assert_eq!(
                khan_shared_unwrap_v1(ctx, 1, &strong, 4, &small_span, &small_span),
                125
            );
            assert_eq!(snapshot(ctx, &strong), (1, 1, LIVE));
            let pin = authenticate(&*ctx, 1, &strong, true).unwrap().unwrap();
            *(*pin.control).counts.strong.as_ptr() = COUNT_LIMIT;
            assert_eq!(khan_shared_retain_v1(ctx, 1, &strong, &mut output), 121);
            assert_eq!((*pin.control).counts.load(false), COUNT_LIMIT);
            *(*pin.control).counts.strong.as_ptr() = 1;
            *(*pin.control).counts.weak.as_ptr() = COUNT_LIMIT;
            assert_eq!(khan_shared_downgrade_v1(ctx, 1, &strong, &mut output), 121);
            *(*pin.control).counts.weak.as_ptr() = 1;
            drop(pin);
            let mut source = 9i64;
            assert_eq!(
                khan_shared_new_v1(ctx, 1, &storage(&mut source), &mut output),
                124
            );
            assert_eq!(source, 9);
            assert_eq!(khan_shared_release_v1(ctx, 1, &strong), 0);
            let next = new_scalar(ctx, 1, 10);
            assert_eq!(next.slot, strong.slot);
            assert_eq!(next.generation, strong.generation + 1);
            assert_eq!(khan_shared_retain_v1(ctx, 1, &strong, &mut output), 122);
            assert_eq!(khan_shared_release_v1(ctx, 1, &next), 0);
            (*ctx).registry.lock().unwrap().slots[0].generation = u64::MAX;
            assert_eq!(
                khan_shared_new_v1(ctx, 1, &storage(&mut source), &mut output),
                124
            );
            assert!((*ctx).registry.lock().unwrap().slots[0].exhausted);
            let mut issuer = u32::MAX - 1;
            assert_eq!(issue(&mut issuer), Ok(u32::MAX));
            assert_eq!(issue(&mut issuer), Err(124));
            assert_eq!(issuer, u32::MAX);
            assert_eq!(khan_shared_invocation_close_v1(ctx), 0);
            assert_eq!(khan_shared_invocation_close_v1(foreign), 0);
        }
    }
    #[test]
    fn allocation_failure_preserves_source_then_claims_allocate_nothing() {
        let _serial = SERIAL.lock().unwrap();
        // SAFETY: descriptor/context lifetime encloses each failure/claim; typed
        // outputs/scratch are live and disjoint, and failed publication leaves
        // source ownership unchanged before the succeeding transfer.
        unsafe {
            let fixture = Fixture::new();
            let ctx = fixture.open(4);
            let mut source = 81i64;
            let source_span = storage(&mut source);
            let mut strong = Handle::default();
            fail_after(Some(0));
            let status = khan_shared_new_v1(ctx, 1, &source_span, &mut strong);
            fail_after(None);
            assert_eq!(status, 120);
            assert_eq!(source, 81);
            assert_eq!(live_slots(ctx), 0);
            assert_eq!(khan_shared_new_v1(ctx, 1, &source_span, &mut strong), 0);
            let mut result = TestOutcome::default();
            let result_span = storage(&mut result);
            let mut scratch = 0u64;
            let scratch_span = storage(&mut scratch);
            let no_alloc = NoAlloc::new();
            fail_after(Some(0));
            let status = khan_shared_unwrap_v1(ctx, 1, &strong, 4, &result_span, &scratch_span);
            fail_after(None);
            drop(no_alloc);
            assert_eq!(status, 0);
            assert_eq!(result.tag, 0);
            let strong = new_scalar(ctx, 1, 82);
            let no_alloc = NoAlloc::new();
            fail_after(Some(0));
            let status = khan_shared_release_v1(ctx, 1, &strong);
            fail_after(None);
            drop(no_alloc);
            assert_eq!(status, 0);
            assert_eq!(live_slots(ctx), 0);
            assert_eq!(khan_shared_invocation_close_v1(ctx), 0);
        }
    }
    #[test]
    fn octet_pair_and_main_like_outcome_cleanup_release_real_leaves() {
        let _serial = SERIAL.lock().unwrap();
        // SAFETY: fixture retains tables and real heap tokens are moved once
        // into initialized payloads. Tagged output cleanup consumes only the
        // selected initialized arm before the final context close.
        unsafe {
            let fixture = Fixture::new();
            let ctx = fixture.open(8);
            let handles_before = super::super::buffers::khan_runtime_live_buffer_handles();
            let text = "λ\0한".as_bytes();
            let mut text_token =
                super::super::buffers::khan_octets_new_v1(1, text.as_ptr(), text.len() as i64);
            let mut text_owner = Handle::default();
            assert_eq!(
                khan_shared_new_v1(ctx, 10, &storage(&mut text_token), &mut text_owner),
                0
            );
            let raw = [0xffu8, 0, 0xfe];
            let mut bytes =
                super::super::buffers::khan_octets_new_v1(2, raw.as_ptr(), raw.len() as i64);
            let mut bytes_owner = Handle::default();
            assert_eq!(
                khan_shared_new_v1(ctx, 20, &storage(&mut bytes), &mut bytes_owner),
                0
            );
            let pair_text =
                super::super::buffers::khan_octets_new_v1(1, text.as_ptr(), text.len() as i64);
            let mut pair = Pair {
                child: bytes_owner,
                text: pair_text,
            };
            let mut pair_owner = Handle::default();
            assert_eq!(
                khan_shared_new_v1(ctx, 15, &storage(&mut pair), &mut pair_owner),
                0
            );
            let mut result = TestOutcome::default();
            let mut cursor = 0u64;
            assert_eq!(
                khan_shared_unwrap_v1(
                    ctx,
                    15,
                    &pair_owner,
                    18,
                    &storage(&mut result),
                    &storage(&mut cursor)
                ),
                0
            );
            assert_eq!(result.tag, 0);
            let no_alloc = NoAlloc::new();
            let first = ordinary_drop(ctx, 18, &mut result);
            let second = ordinary_drop(ctx, 10, &mut text_owner);
            drop(no_alloc);
            assert_eq!((first, second), (0, 0));
            assert_eq!(live_slots(ctx), 0);
            assert_eq!(
                super::super::buffers::khan_runtime_live_buffer_handles(),
                handles_before
            );
            assert_eq!(khan_shared_invocation_close_v1(ctx), 0);
        }
    }
    #[test]
    fn iterative_retirement_uses_reserved_child_frames() {
        let _serial = SERIAL.lock().unwrap();
        // SAFETY: every Pair has exact fixture layout; its child obligation and
        // octet token move once into the next node, so only the final root owns
        // the chain. Descriptor storage stays live through iterative cleanup.
        unsafe {
            let fixture = Fixture::new();
            let ctx = fixture.open(1025);
            let mut root = new_scalar(ctx, 1, 1);
            let text = b"x";
            for _ in 0..1024 {
                let token = super::super::buffers::khan_octets_new_v1(1, text.as_ptr(), 1);
                let mut pair = Pair {
                    child: root,
                    text: token,
                };
                assert_eq!(
                    khan_shared_new_v1(ctx, 15, &storage(&mut pair), &mut root),
                    0
                );
            }
            let no_alloc = NoAlloc::new();
            fail_after(Some(0));
            let status = khan_shared_release_v1(ctx, 15, &root);
            fail_after(None);
            drop(no_alloc);
            assert_eq!(status, 0);
            assert_eq!(live_slots(ctx), 0);
            assert_eq!(khan_shared_invocation_close_v1(ctx), 0);
        }
    }
    #[test]
    fn nonhead_close_preserves_a_concurrent_predecessor_call() {
        let _serial = SERIAL.lock().unwrap();
        // SAFETY: descriptors outlive both invocations. The empty older context
        // has no users when closed. The newer context stays live until its
        // scoped Atomic release completes; its shared borrow spans unlink.
        unsafe {
            let fixture = Fixture::new();
            let older = fixture.open(1);
            let newer = fixture.open(1);
            let strong = new_scalar(newer, 5, 7);
            ENTERED.store(false, Ordering::Relaxed);
            RESUME.store(false, Ordering::Relaxed);
            PAUSE.store(true, Ordering::Release);
            let context = &*newer;
            let (closed, released) = std::thread::scope(|scope| {
                let worker = scope.spawn(move || {
                    khan_shared_release_v1(ptr::from_ref(context).cast_mut(), 5, &strong)
                });
                while !ENTERED.load(Ordering::Acquire) {
                    std::thread::yield_now();
                }
                let closed = khan_shared_invocation_close_v1(older);
                RESUME.store(true, Ordering::Release);
                (closed, worker.join().unwrap())
            });
            PAUSE.store(false, Ordering::Release);
            assert_eq!((closed, released), (0, 0));
            assert_eq!(live_slots(newer), 0);
            assert_eq!(khan_shared_invocation_close_v1(newer), 0);
        }
    }
    #[test]
    fn atomic_paused_drop_keeps_implicit_weak_and_operation_pin() {
        let _serial = SERIAL.lock().unwrap();
        // SAFETY: only Atomic obligations cross threads. Fixture/context live
        // through worker join; barriers pause exclusive teardown, and this Pin
        // retains metadata until all final-count observations have completed.
        unsafe {
            let fixture = Fixture::new();
            let ctx = fixture.open(1);
            let strong = new_scalar(ctx, 5, 7);
            let mut weak = Handle::default();
            assert_eq!(khan_shared_downgrade_v1(ctx, 5, &strong, &mut weak), 0);
            let pin = authenticate(&*ctx, 6, &weak, false).unwrap().unwrap();
            ENTERED.store(false, Ordering::Relaxed);
            RESUME.store(false, Ordering::Relaxed);
            PAUSE.store(true, Ordering::Release);
            let address = ctx as usize;
            let worker = std::thread::spawn(move || {
                khan_shared_release_v1(address as *mut Invocation, 5, &strong)
            });
            while !ENTERED.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            assert_eq!(snapshot(ctx, &weak), (0, 2, RETIRING));
            let mut dead_copy = Handle::default();
            assert_eq!(khan_shared_weak_retain_v1(ctx, 6, &weak, &mut dead_copy), 0);
            let mut result = TestOutcome::default();
            assert_eq!(
                khan_shared_upgrade_v1(ctx, 6, &weak, 7, &storage(&mut result)),
                0
            );
            assert_eq!(result.tag, 1);
            assert_eq!(khan_shared_release_v1(ctx, 6, &weak), 0);
            assert_eq!(khan_shared_release_v1(ctx, 6, &dead_copy), 0);
            assert_eq!((*pin.control).counts.load(true), 1);
            RESUME.store(true, Ordering::Release);
            assert_eq!(worker.join().unwrap(), 0);
            PAUSE.store(false, Ordering::Release);
            assert_eq!((*pin.control).phase.load(Ordering::Acquire), DESTROYED);
            assert_eq!((*pin.control).counts.load(true), 0);
            {
                let reg = (*ctx).registry.lock().unwrap();
                assert!(reg.slots[0].pending);
                assert_eq!(reg.slots[0].pins, 1);
            }
            let mut source = 8i64;
            let mut output = Handle::default();
            assert_eq!(
                khan_shared_new_v1(ctx, 5, &storage(&mut source), &mut output),
                124
            );
            drop(pin);
            assert_eq!(live_slots(ctx), 0);
            let next = new_scalar(ctx, 5, 9);
            assert_eq!(next.generation, strong.generation + 1);
            assert_eq!(khan_shared_release_v1(ctx, 5, &next), 0);
            assert_eq!(khan_shared_invocation_close_v1(ctx), 0);
        }
    }
    #[test]
    fn atomic_upgrade_held_winner_forces_exact_still_shared() {
        let _serial = SERIAL.lock().unwrap();
        // SAFETY: only Atomic obligations cross threads; worker owns its upgraded
        // strong until released by the barrier. Fixture/context and typed output
        // storage outlive join, and the exact failed owner is consumed only once.
        unsafe {
            let fixture = Fixture::new();
            let ctx = fixture.open(2);
            let strong = new_scalar(ctx, 5, 21);
            let mut weak = Handle::default();
            assert_eq!(khan_shared_downgrade_v1(ctx, 5, &strong, &mut weak), 0);
            let won = Arc::new(Barrier::new(2));
            let release = Arc::new(Barrier::new(2));
            let won_child = Arc::clone(&won);
            let release_child = Arc::clone(&release);
            let address = ctx as usize;
            let worker = std::thread::spawn(move || {
                let ctx = address as *mut Invocation;
                let mut result = TestOutcome::default();
                let status = khan_shared_upgrade_v1(ctx, 6, &weak, 7, &storage(&mut result));
                assert_eq!(status, 0);
                assert_eq!(result.tag, 0);
                won_child.wait();
                release_child.wait();
                ordinary_drop(ctx, 7, &mut result)
            });
            won.wait();
            let mut result = TestOutcome::default();
            let mut state = 0u64;
            assert_eq!(
                khan_shared_unwrap_v1(
                    ctx,
                    5,
                    &strong,
                    8,
                    &storage(&mut result),
                    &storage(&mut state)
                ),
                0
            );
            assert_eq!(result.tag, 1);
            assert_eq!(*result.arm.as_ptr().cast::<Handle>(), strong);
            assert_eq!(snapshot(ctx, &strong), (2, 2, LIVE));
            release.wait();
            assert_eq!(worker.join().unwrap(), 0);
            assert_eq!(
                khan_shared_unwrap_v1(
                    ctx,
                    5,
                    &strong,
                    8,
                    &storage(&mut result),
                    &storage(&mut state)
                ),
                0
            );
            assert_eq!(result.tag, 0);
            assert_eq!(khan_shared_release_v1(ctx, 6, &weak), 0);
            assert_eq!(live_slots(ctx), 0);
            assert_eq!(khan_shared_invocation_close_v1(ctx), 0);
        }
    }
    #[test]
    fn weak_only_groups_and_local_empty_confinement() {
        let _serial = match SERIAL.lock() {
            Ok(guard) => guard,
            Err(error) => panic!("{error}"),
        };
        // SAFETY: descriptors are modified only before open, then retained
        // immutably. Cross-thread Local-empty probe is rejected by creator check
        // before any count/payload access; every actual owner stays creator-local.
        unsafe {
            let mut fixture = Fixture::new();
            fixture._groups[0].strong_row = NONE;
            fixture._groups[0].upgrade_row = NONE;
            fixture._groups[0].unwrap_row = NONE;
            for index in [1, 3, 4] {
                fixture._rows[index].kind = 0;
                fixture._rows[index].group = NONE;
            }
            let ctx = fixture.open(1);
            let mut weak = Handle::default();
            assert_eq!(khan_shared_weak_empty_v1(ctx, 2, &mut weak), 0);
            let mut copy = Handle::default();
            assert_eq!(khan_shared_weak_retain_v1(ctx, 2, &weak, &mut copy), 0);
            let address = ctx as usize;
            let status = std::thread::spawn(move || {
                let mut copy = Handle::default();
                khan_shared_weak_retain_v1(address as *mut Invocation, 2, &weak, &mut copy)
            })
            .join()
            .unwrap();
            assert_eq!(status, 122);
            assert_eq!(khan_shared_release_v1(ctx, 2, &weak), 0);
            assert_eq!(khan_shared_release_v1(ctx, 2, &copy), 0);
            assert_eq!(live_slots(ctx), 0);
            assert_eq!(khan_shared_invocation_close_v1(ctx), 0);
        }
    }
    #[test]
    fn target_admission_and_whole_outcome_preflight_leave_owners_unchanged() {
        let _serial = match SERIAL.lock() {
            Ok(guard) => guard,
            Err(error) => panic!("{error}"),
        };
        // SAFETY: malformed descriptor dimensions and output spans are backed
        // by live typed storage and rejected before writes/claims. Descriptors
        // become immutable before successful open; payload loan ends before drop.
        unsafe {
            let mut fixture = Fixture::new();
            let limits = Limits {
                max_slots: 2,
                max_owned_bytes: 1 << 20,
                max_metadata_bytes: 1 << 20,
                max_work: 1000,
            };
            let mut unopened = ptr::null_mut();
            fixture.artifact.version = 1;
            assert_eq!(
                khan_shared_invocation_open_v1(&fixture.artifact, &limits, &mut unopened),
                123
            );
            assert!(unopened.is_null());
            fixture.artifact.version = 2;
            fixture.artifact.pointer_bits ^= 32;
            assert_eq!(
                khan_shared_invocation_open_v1(&fixture.artifact, &limits, &mut unopened),
                123
            );
            assert!(unopened.is_null());
            fixture.artifact.pointer_bits = usize::BITS;
            fixture._rows[4].size = 8;
            assert_eq!(
                khan_shared_invocation_open_v1(&fixture.artifact, &limits, &mut unopened),
                125
            );
            fixture._rows[4].size = 40;
            let ctx = fixture.open(2);
            let strong = new_scalar(ctx, 5, 6);
            let mut weak = Handle::default();
            assert_eq!(khan_shared_downgrade_v1(ctx, 5, &strong, &mut weak), 0);
            let mut too_small = [0u64; 2];
            let too_small_span = storage(&mut too_small);
            assert_eq!(
                khan_shared_upgrade_v1(ctx, 6, &weak, 7, &too_small_span),
                125
            );
            assert_eq!(snapshot(ctx, &strong), (1, 2, LIVE));
            let mut result = TestOutcome::default();
            let aliased = storage(&mut result);
            assert_eq!(
                khan_shared_unwrap_v1(ctx, 5, &strong, 8, &aliased, &aliased),
                125
            );
            assert_eq!(snapshot(ctx, &strong), (1, 2, LIVE));
            let mut payload = ptr::null();
            assert_eq!(khan_shared_payload_v1(ctx, 5, &strong, &mut payload), 0);
            assert_eq!(*payload.cast::<i64>(), 6);
            assert_eq!(snapshot(ctx, &strong), (1, 2, LIVE));
            assert_eq!(khan_shared_release_v1(ctx, 5, &strong), 0);
            assert_eq!(khan_shared_release_v1(ctx, 6, &weak), 0);
            assert_eq!(khan_shared_invocation_close_v1(ctx), 0);
        }
    }
    #[test]
    fn concurrent_open_issues_distinct_tags() {
        let _serial = match SERIAL.lock() {
            Ok(guard) => guard,
            Err(error) => panic!("{error}"),
        };
        let fixture = Fixture::new();
        let address = &fixture.artifact as *const Artifact as usize;
        let barrier = Arc::new(Barrier::new(3));
        let mut workers = Vec::new();
        for _ in 0..2 {
            let barrier = Arc::clone(&barrier);
            // SAFETY: fixture is retained until both workers join; each worker
            // independently opens/closes its own context using disjoint typed
            // stack limits/output, and list/issuer synchronization is runtime-owned.
            workers.push(std::thread::spawn(move || unsafe {
                let limits = Limits {
                    max_slots: 1,
                    max_owned_bytes: 1 << 20,
                    max_metadata_bytes: 1 << 20,
                    max_work: 1000,
                };
                let mut ctx = ptr::null_mut();
                barrier.wait();
                assert_eq!(
                    khan_shared_invocation_open_v1(address as *const Artifact, &limits, &mut ctx),
                    0
                );
                let issuer = (*ctx).issuer;
                assert_eq!(khan_shared_invocation_close_v1(ctx), 0);
                issuer
            }));
        }
        barrier.wait();
        let first = workers.remove(0).join().unwrap();
        let second = workers.remove(0).join().unwrap();
        assert_ne!(first, second);
        assert_ne!(first, 0);
        assert_ne!(second, 0);
    }
    #[test]
    fn atomic_unwrap_winner_bars_later_upgrade() {
        let _serial = match SERIAL.lock() {
            Ok(guard) => guard,
            Err(error) => panic!("{error}"),
        };
        // SAFETY: fixture/context outlive joined Atomic probe; extraction consumes
        // the sole strong first, while the retained weak pins its dead header.
        // Both threads use distinct initialized outcome buffers.
        unsafe {
            let fixture = Fixture::new();
            let ctx = fixture.open(1);
            let strong = new_scalar(ctx, 5, 42);
            let mut weak = Handle::default();
            assert_eq!(khan_shared_downgrade_v1(ctx, 5, &strong, &mut weak), 0);
            let mut result = TestOutcome::default();
            let mut state = 0u64;
            assert_eq!(
                khan_shared_unwrap_v1(
                    ctx,
                    5,
                    &strong,
                    8,
                    &storage(&mut result),
                    &storage(&mut state)
                ),
                0
            );
            assert_eq!(result.tag, 0);
            let address = ctx as usize;
            let (status, tag) = std::thread::spawn(move || {
                let mut result = TestOutcome::default();
                let status = khan_shared_upgrade_v1(
                    address as *mut Invocation,
                    6,
                    &weak,
                    7,
                    &storage(&mut result),
                );
                (status, result.tag)
            })
            .join()
            .unwrap();
            assert_eq!((status, tag), (0, 1));
            assert_eq!(snapshot(ctx, &weak), (0, 1, EXTRACTED));
            assert_eq!(khan_shared_release_v1(ctx, 6, &weak), 0);
            assert_eq!(live_slots(ctx), 0);
            assert_eq!(khan_shared_invocation_close_v1(ctx), 0);
        }
    }
    #[test]
    fn terminal_routes_and_stop_gate_use_isolated_processes() {
        let executable = std::env::current_exe().unwrap();
        let path = module_path!()
            .split_once("::")
            .map_or(module_path!(), |(_, tail)| tail);
        let test = format!("{path}::terminal_child");
        for (case, diagnostic) in [
            ("trap", "R012: explicit trap"),
            ("octets", "TX102: invalid UTF-8 at byte 7"),
            ("cleanup", "R126: shared cleanup invariant failure"),
            ("gate", ""),
        ] {
            let output = std::process::Command::new(&executable)
                .args(["--exact", &test, "--ignored", "--nocapture"])
                .env("KHAN_SHARED_TERMINAL_CASE", case)
                .output()
                .unwrap();
            if case == "gate" {
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            } else {
                assert_eq!(output.status.code(), Some(1));
                assert!(String::from_utf8_lossy(&output.stderr).contains(diagnostic));
            }
        }
    }
    #[test]
    #[ignore = "isolated helper for terminal_routes_and_stop_gate_use_isolated_processes"]
    fn terminal_child() {
        let case = std::env::var("KHAN_SHARED_TERMINAL_CASE").unwrap();
        // SAFETY: this isolated child retains all descriptors until process exit.
        // Fault inventory remains pinned/live; after terminal poison only guarded
        // rejection calls and locked metadata observations occur, never teardown.
        unsafe {
            // This child exits before its descriptor owner leaves scope.
            let fixture = Fixture::new();
            let ctx = fixture.open(4);
            let text = b"terminal leaf";
            let mut token =
                super::super::buffers::khan_octets_new_v1(1, text.as_ptr(), text.len() as i64);
            let mut live = Handle::default();
            assert_eq!(
                khan_shared_new_v1(ctx, 10, &storage(&mut token), &mut live),
                0
            );
            match case.as_str() {
                "trap" => super::super::khan_fail(12),
                "octets" => super::super::fail_octets(202, Some(7)),
                "cleanup" => {
                    // Inject a consumed leaf behind the trusted payload, then
                    // exercise the real post-claim failure and quarantine path.
                    assert_eq!(super::super::buffers::shared_octet(token, 1, true), Ok(()));
                    let status = khan_shared_release_v1(ctx, 10, &live);
                    assert_eq!(status, 126);
                    super::super::khan_fail(status);
                }
                "gate" => {}
                _ => panic!("unknown terminal case"),
            }
            let second = fixture.open(1);
            let second_owner = new_scalar(second, 5, 19);
            let dead = new_scalar(ctx, 1, 2);
            let mut weak = Handle::default();
            assert_eq!(khan_shared_downgrade_v1(ctx, 1, &dead, &mut weak), 0);
            assert_eq!(khan_shared_release_v1(ctx, 1, &dead), 0);
            let pending = new_scalar(ctx, 1, 3);
            let mut pending_weak = Handle::default();
            assert_eq!(
                khan_shared_downgrade_v1(ctx, 1, &pending, &mut pending_weak),
                0
            );
            let pending_pin = authenticate(&*ctx, 2, &pending_weak, false)
                .unwrap()
                .unwrap();
            assert_eq!(khan_shared_release_v1(ctx, 1, &pending), 0);
            assert_eq!(khan_shared_release_v1(ctx, 2, &pending_weak), 0);
            let unpublished = reserve(&*ctx, 0, row(&*ctx, 0).unwrap()).unwrap();
            let handles = super::super::buffers::khan_runtime_live_buffer_handles();
            let permit = match STOP.read() {
                Ok(permit) => permit,
                Err(error) => panic!("{error}"),
            };
            let barrier = Arc::new(Barrier::new(2));
            let started = Arc::clone(&barrier);
            let terminal = std::thread::spawn(move || {
                started.wait();
                let no_alloc = NoAlloc::new();
                terminal_prepare();
                drop(no_alloc);
            });
            barrier.wait();
            assert!(!POISON.load(Ordering::Acquire));
            drop(permit);
            terminal.join().unwrap();
            assert!(POISON.load(Ordering::Acquire));
            assert!((*ctx).failed.load(Ordering::Acquire));
            assert!((*second).failed.load(Ordering::Acquire));
            {
                let registry = (*second).registry.lock().unwrap();
                assert_eq!(registry.slots.len(), 1);
                let slot = &registry.slots[0];
                assert!(!slot.control.is_null());
                assert!(!slot.published);
                assert!(!slot.pending);
                assert_eq!((*slot.control).phase.load(Ordering::Acquire), QUARANTINED);
            }
            assert_eq!(khan_shared_release_v1(second, 5, &second_owner), 125);
            let reg = match (*ctx).registry.lock() {
                Ok(reg) => reg,
                Err(error) => panic!("{error}"),
            };
            assert_eq!(
                reg.slots
                    .iter()
                    .filter(|slot| !slot.control.is_null())
                    .count(),
                4
            );
            for slot in &reg.slots {
                assert!(!slot.published);
                assert!(!slot.pending);
                assert_eq!((*slot.control).phase.load(Ordering::Acquire), QUARANTINED);
            }
            drop(reg);
            drop(pending_pin);
            drop(unpublished);
            assert_eq!(live_slots(ctx), 4);
            assert_eq!(
                super::super::buffers::khan_runtime_live_buffer_handles(),
                handles
            );
            assert_eq!(khan_shared_release_v1(ctx, 10, &live), 125);
            assert_eq!(khan_shared_invocation_close_v1(ctx), 125);
            std::process::exit(0);
        }
    }
    #[test]
    fn invocation_allocation_failures_never_publish_context() {
        let _serial = match SERIAL.lock() {
            Ok(guard) => guard,
            Err(error) => panic!("{error}"),
        };
        // SAFETY: fixture arrays remain live and immutable; failures use typed
        // stack limits/output and publish no context or payload ownership.
        unsafe {
            let fixture = Fixture::new();
            let limits = Limits {
                max_slots: 2,
                max_owned_bytes: 1 << 20,
                max_metadata_bytes: 1 << 20,
                max_work: 1000,
            };
            for boundary in 0..2 {
                let mut context = ptr::null_mut();
                fail_after(Some(boundary));
                let status =
                    khan_shared_invocation_open_v1(&fixture.artifact, &limits, &mut context);
                fail_after(None);
                assert_eq!(status, 120);
                assert!(context.is_null());
            }
        }
    }
    #[test]
    fn zero_sized_overaligned_payload_keeps_real_control_and_exact_free_layout() {
        let _serial = match SERIAL.lock() {
            Ok(guard) => guard,
            Err(error) => panic!("{error}"),
        };
        #[repr(C, align(64))]
        struct Empty;
        #[repr(C, align(64))]
        struct AlignedOutcome([u8; 128]);
        /// # Safety
        /// Runtime authenticates this zero-sized row. No pointer is accessed.
        unsafe extern "C" fn move_empty(_: u32, _: *mut u8, _: *mut u8, _: *mut u8) -> i32 {
            0
        }
        /// # Safety
        /// Runtime provides exclusive initialized 128-byte/alignment64 outcome
        /// storage and, only for tag1, a live disjoint Handle source.
        unsafe extern "C" fn empty_outcome(
            _: u32,
            tag: u32,
            handle: *const Handle,
            _: *mut u8,
            out: *mut u8,
            _: *mut u8,
        ) -> i32 {
            if tag > 1 {
                return 126;
            }
            if tag == 1 {
                if handle.is_null() {
                    return 126;
                }
                // SAFETY: the admitted arm starts at offset64 and fits 24 bytes;
                // source Handle is initialized and disjoint by callback contract.
                unsafe { ptr::copy_nonoverlapping(handle.cast::<u8>(), out.add(64), 24) };
            }
            // SAFETY: outcome allocation is writable/aligned; publish tag last.
            unsafe { ptr::write(out.cast::<u32>(), tag) };
            0
        }
        /// # Safety
        /// Payload is this fixture's initialized aligned outcome; frame is its
        /// exclusive u64 cursor and action is writable distinct Action storage.
        unsafe extern "C" fn empty_drop(
            row: u32,
            payload: *mut u8,
            frame: *mut u8,
            action: *mut Action,
        ) -> i32 {
            // SAFETY: the callback's exact outcome allocation has an initialized tag.
            let tag = unsafe { *payload.cast::<u32>() };
            if tag > 1 {
                return 126;
            }
            // SAFETY: runtime supplies a distinct exclusive initialized Action.
            let action = unsafe { &mut *action };
            *action = Action::default();
            // SAFETY: fixture reserves an exclusive initialized aligned u64 cursor.
            let cursor = unsafe { &mut *frame.cast::<u64>() };
            if tag == 1 && *cursor == 0 {
                action.opcode = 1;
                action.expected_row = if row == 4 { 1 } else { 5 };
                // SAFETY: tag1 initializes the aligned Handle at offset64; the
                // runtime retains this exact 128-byte payload through the step.
                action.handle = unsafe { *payload.add(64).cast::<Handle>() };
                *cursor = 1;
            }
            0
        }
        // SAFETY: altered descriptors are finalized before open; real Empty and
        // AlignedOutcome allocations supply alignment64, and all obligations
        // are consumed before fixture/context close.
        unsafe {
            let mut fixture = Fixture::new();
            fixture._rows[0].size = 0;
            fixture._rows[0].align = 64;
            fixture._rows[0].move_value = Some(move_empty);
            for index in [4, 8] {
                fixture._rows[index].size = 128;
                fixture._rows[index].align = 64;
                fixture._rows[index].write_outcome = Some(empty_outcome);
                fixture._rows[index].drop_step = Some(empty_drop);
            }
            // Publish a fresh shared provenance after final descriptor mutation.
            fixture.artifact.rows = fixture._rows.as_ptr();
            let limits = Limits {
                max_slots: 1,
                max_owned_bytes: 0,
                max_metadata_bytes: 1 << 20,
                max_work: 1000,
            };
            let mut ctx = ptr::null_mut();
            assert_eq!(
                khan_shared_invocation_open_v1(&fixture.artifact, &limits, &mut ctx),
                0
            );
            let mut empty = Empty;
            let mut handle = Handle::default();
            assert_eq!(
                khan_shared_new_v1(ctx, 1, &storage(&mut empty), &mut handle),
                0
            );
            assert_ne!(handle.slot, 0);
            let mut pointer = ptr::null();
            assert_eq!(khan_shared_payload_v1(ctx, 1, &handle, &mut pointer), 0);
            assert_eq!(pointer as usize % 64, 0);
            let mut result = AlignedOutcome([0; 128]);
            let mut cursor = 0u64;
            let no_alloc = NoAlloc::new();
            let status = khan_shared_unwrap_v1(
                ctx,
                1,
                &handle,
                4,
                &storage(&mut result),
                &storage(&mut cursor),
            );
            drop(no_alloc);
            assert_eq!(status, 0);
            assert_eq!(*result.0.as_ptr().cast::<u32>(), 0);
            assert_eq!(live_slots(ctx), 0);
            assert_eq!(khan_shared_invocation_close_v1(ctx), 0);
        }
    }
    #[test]
    fn shared_open_admits_real_owned_and_projected_octet_reads() {
        let _serial = match SERIAL.lock() {
            Ok(guard) => guard,
            Err(error) => panic!("{error}"),
        };
        // SAFETY: the same original strong remains live through every projected
        // token read; child/parent views end in reverse order before release.
        // Fixture descriptors, real heap tokens and typed outputs remain live.
        unsafe {
            use super::super::buffers;
            let fixture = Fixture::new();
            let ctx = fixture.open(2);
            let text = "Aλ\0B".as_bytes();
            let mut token = buffers::khan_octets_new_v1(1, text.as_ptr(), text.len() as i64);
            let mut owner = Handle::default();
            assert_eq!(
                khan_shared_new_v1(ctx, 10, &storage(&mut token), &mut owner),
                0
            );
            let mut payload = ptr::null();
            assert_eq!(khan_shared_payload_v1(ctx, 10, &owner, &mut payload), 0);
            let original = *payload.cast::<i64>();
            assert_eq!(original, token);
            assert_eq!(
                buffers::khan_octets_view_len_v1(original, 1),
                text.len() as i64
            );
            let view = buffers::khan_octets_view_begin_v1(original, 1, 1, 3);
            assert_eq!(buffers::khan_octets_view_len_v1(view, 1), 2);
            assert_eq!(buffers::khan_octets_view_scalars_v1(view), 1);
            assert_eq!(buffers::khan_octets_view_scalar_v1(view, 0), 'λ' as i64);
            let child = buffers::khan_octets_view_begin_v1(view, 1, 0, 2);
            assert_eq!(buffers::khan_octets_view_byte_v1(child, 1, 0), 0xce);
            assert_eq!(snapshot(ctx, &owner), (1, 1, LIVE));
            buffers::khan_octets_view_end_v1(child);
            buffers::khan_octets_view_end_v1(view);
            assert_eq!(khan_shared_release_v1(ctx, 10, &owner), 0);
            assert_eq!(live_slots(ctx), 0);
            assert_eq!(khan_shared_invocation_close_v1(ctx), 0);
        }
    }
    /// # Safety
    /// Runtime retains this fixture's initialized token or active outcome, its
    /// exclusive u64 cursor, and a distinct writable Action.
    unsafe extern "C" fn buffer_drop_step(
        row: u32,
        payload: *mut u8,
        frame: *mut u8,
        out: *mut Action,
    ) -> i32 {
        let token = if row == 0 {
            payload
        } else if matches!(row, 4 | 8) {
            // SAFETY: these rows bind the live initialized TestOutcome allocation.
            let outcome = unsafe { &*payload.cast::<TestOutcome>() };
            if outcome.tag == 0 {
                outcome.arm.as_ptr().cast_mut()
            } else {
                // SAFETY: the original callback handles StillShared's active handle.
                return unsafe { drop_step(row, payload, frame, out) };
            }
        } else {
            // SAFETY: all remaining rows use their original exact fixture layout.
            return unsafe { drop_step(row, payload, frame, out) };
        };
        // SAFETY: fixture reserves an exclusive initialized aligned u64 cursor.
        let cursor = unsafe { &mut *frame.cast::<u64>() };
        let mut action = Action::default();
        if *cursor == 0 {
            action.opcode = 3;
            // SAFETY: the selected active Buffer leaf is an initialized i64 token.
            action.octet = unsafe { token.cast::<i64>().read() };
            *cursor = 1;
        }
        // SAFETY: runtime supplies distinct writable Action storage.
        unsafe { out.write(action) };
        0
    }

    #[test]
    fn real_buffer_tokens_survive_local_and_atomic_projection_and_extraction() {
        let _serial = SERIAL.lock().unwrap();
        // SAFETY: descriptors are finalized before open and retained through
        // close. Original strong pins every token read; each owner drops once.
        unsafe {
            use super::super::buffers;
            for (strong_row, weak_row, unwrap_row, upgrade_row) in [(1, 2, 4, 3), (5, 6, 8, 7)] {
                let mut fixture = Fixture::new();
                for row in [0, 4, 8] {
                    fixture._rows[row].drop_step = Some(buffer_drop_step);
                }
                fixture.artifact.rows = fixture._rows.as_ptr();
                let ctx = fixture.open(2);
                let mut token = buffers::khan_buffer_new(3);
                buffers::khan_buffer_set(token, 2, 117);
                let original = token;
                let mut strong = Handle::default();
                assert_eq!(
                    khan_shared_new_v1(ctx, strong_row, &storage(&mut token), &mut strong),
                    0
                );
                let mut payload = ptr::null();
                assert_eq!(
                    khan_shared_payload_v1(ctx, strong_row, &strong, &mut payload),
                    0
                );
                assert_eq!(payload.cast::<i64>().read(), original);
                assert_eq!(buffers::khan_buffer_len(original), 3);
                assert_eq!(buffers::khan_buffer_get(original, 2), 117);
                let mut weak = Handle::default();
                assert_eq!(
                    khan_shared_downgrade_v1(ctx, strong_row, &strong, &mut weak),
                    0
                );
                let mut outcome = TestOutcome::default();
                let mut state = 0u64;
                {
                    let _no_alloc = NoAlloc::new();
                    assert_eq!(
                        khan_shared_unwrap_v1(
                            ctx,
                            strong_row,
                            &strong,
                            unwrap_row,
                            &storage(&mut outcome),
                            &storage(&mut state)
                        ),
                        0
                    );
                }
                assert_eq!(outcome.tag, 0);
                let extracted = outcome.arm.as_ptr().cast::<i64>().read();
                assert_eq!(extracted, original);
                assert_eq!(buffers::khan_buffer_get(extracted, 2), 117);
                assert_eq!(
                    khan_shared_upgrade_v1(
                        ctx,
                        weak_row,
                        &weak,
                        upgrade_row,
                        &storage(&mut outcome)
                    ),
                    0
                );
                assert_eq!(outcome.tag, 1);
                assert_eq!(khan_shared_release_v1(ctx, weak_row, &weak), 0);
                buffers::khan_buffer_drop(extracted, 0);
                let mut token = buffers::khan_buffer_new(0);
                assert_eq!(
                    khan_shared_new_v1(ctx, strong_row, &storage(&mut token), &mut strong),
                    0
                );
                assert_eq!(khan_shared_release_v1(ctx, strong_row, &strong), 0);
                assert_eq!(live_slots(ctx), 0);
                assert_eq!(khan_shared_invocation_close_v1(ctx), 0);
            }
        }
    }

    #[test]
    fn buffer_cleanup_action_rejects_nonzero_octet_kind_before_heap_dispatch() {
        // SAFETY: these callbacks use exclusive live frame/action objects only.
        unsafe extern "C" fn malformed(_: u32, _: *mut u8, _: *mut u8, out: *mut Action) -> i32 {
            // SAFETY: runtime supplies distinct writable initialized Action storage.
            unsafe {
                out.write(Action {
                    opcode: 3,
                    octet_kind: 1,
                    ..Action::default()
                })
            };
            0
        }
        let _serial = SERIAL.lock().unwrap();
        let mut fixture = Fixture::new();
        fixture._rows[0].drop_step = Some(malformed);
        let mut token = 0i64;
        let mut cursor = 0u64;
        // SAFETY: row/frame/action point into real aligned live fixture/stack storage.
        assert!(
            unsafe {
                step(
                    &fixture._rows[0],
                    0,
                    (&mut token as *mut i64).cast(),
                    (&mut cursor as *mut u64).cast(),
                )
            }
            .is_err()
        );
    }
}
