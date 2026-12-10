// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
// Included beside shared_kernel.rs for exclusively owned checked invocations.
/// Refresh the heap borrow for one exclusive checked operation.
///
/// # Safety
/// `ctx` is this owner's live checked invocation. No call, pin or loan runs
/// concurrently. `data` remains valid through the operation and its pin drops.
pub(super) unsafe fn checked_set_heap(ctx: *mut Invocation, data: *mut std::ffi::c_void) {
    // SAFETY: the exclusive owner supplies the live invocation and heap borrow.
    unsafe { (*(*ctx).heap.get()).data = data };
}
/// Owner policy for failures while closing counted inventory.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CheckedClosePolicy {
    /// Preserve the exclusive CPU owner's existing drain/free behavior.
    DrainOwnedInventory,
    /// Keep invocation, heap hooks, artifact and code alive on uncertainty.
    RetainInvocationOnError,
}
/// Drain an exclusively owned checked invocation, including live and retired
/// weak controls. Uses the ordinary payload cursor without allocating a queue.
///
/// # Safety
/// All generated frames, loans, callbacks and pins have ended. The owner retains
/// artifact tables/code and heap hooks until this function returns. With
/// `RetainInvocationOnError`, any failed close requires retaining the complete
/// invocation, heap and artifact/code owner until independent quiescence.
pub(super) unsafe fn checked_close(ctx: *mut Invocation, policy: CheckedClosePolicy) -> i32 {
    // SAFETY: caller supplies its exclusively owned live invocation.
    let context = unsafe { &*ctx };
    if !context.heap().checked {
        return 125;
    }
    let retain = policy == CheckedClosePolicy::RetainInvocationOnError;
    if retain && context.failed.load(Ordering::Acquire) {
        return 126;
    }
    let mut status = 0;
    let count = context
        .registry
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .slots
        .len();
    for index in 0..count {
        let (control, published) = {
            let reg = context.registry.lock().unwrap_or_else(|p| p.into_inner());
            let slot = &reg.slots[index];
            if retain && slot.pins != 0 {
                return 125;
            }
            (slot.control, slot.published)
        };
        if control.is_null() {
            continue;
        }
        // SAFETY: close owns all controls; none are reclaimed before final sweep.
        let c = unsafe { &*control };
        let phase = c.phase.load(Ordering::Acquire);
        if retain && matches!(phase, QUARANTINED | EXTRACTING) {
            return 126;
        }
        if published && matches!(phase, LIVE | RETIRING) {
            if phase == LIVE {
                let frame = group(context, c.group)
                    .and_then(|g| row(context, g.payload_row))
                    .map(|r| r.frame_size);
                match frame {
                    Ok(bytes) => {
                        // SAFETY: this exact row frame is reserved in the control.
                        unsafe { ptr::write_bytes(Control::frame(control), 0, bytes as usize) };
                    }
                    Err(code) => {
                        if retain {
                            return code;
                        }
                        status = code;
                        continue;
                    }
                }
            }
            let pin = Pin {
                ctx: context,
                control,
                index,
            };
            // SAFETY: exclusive close resumes the ordinary reserved cursor;
            // all child controls remain retained by the registry.
            if let Err(code) = unsafe { drain(context, &pin, true) } {
                if retain {
                    // Inventory borrow owns no acquired pin. Keep every control
                    // and continuation intact for whole-owner quarantine.
                    std::mem::forget(pin);
                    return code;
                }
                status = code;
            }
            // This is an exclusive inventory borrow, not an acquired count pin.
            std::mem::forget(pin);
        }
    }
    let heap = context.heap();
    let mut reg = context.registry.lock().unwrap_or_else(|p| p.into_inner());
    for slot in &mut reg.slots {
        if slot.control.is_null() {
            continue;
        }
        let control = slot.control;
        // SAFETY: every payload continuation has ended. Exclusive close owns
        // each original allocation, including retired weak/unpublished controls.
        let layout = unsafe { (*control).layout };
        slot.control = ptr::null_mut();
        unsafe { dealloc(control.cast(), layout) };
        // SAFETY: heap accounting remains live through this final sweep.
        unsafe { (heap.release)(heap.data, layout.size(), true) };
    }
    reg.owned_bytes = 0;
    drop(reg);
    let mut contexts = CONTEXTS.lock().unwrap_or_else(|p| p.into_inner());
    let mut link: *mut *mut Invocation = &mut contexts.0;
    loop {
        // SAFETY: the context-list lock retains every visited link.
        let address = unsafe { *link };
        if address.is_null() || address == ctx {
            break;
        }
        unsafe { link = (*address).next.get() };
    }
    // SAFETY: ctx remains linked and exclusively owned until this unlink.
    if unsafe { *link } == ctx {
        unsafe { *link = *context.next.get() };
    } else {
        status = 125;
    }
    // SAFETY: no callbacks, pins, controls or loans remain after unlinking.
    unsafe {
        ptr::drop_in_place(ctx);
        dealloc(ctx.cast(), Layout::new::<Invocation>());
    }
    status
}
