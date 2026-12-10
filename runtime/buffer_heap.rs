// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Internal synchronous buffer ABI. Tokens are generation/slot IDs, not pointers.
//! Source/KIR verification establishes modes; arbitrary foreign calls are unsafe.

pub(super) const MAX_BYTES: usize = 16 * 1024 * 1024;
pub(super) const MAX_HANDLES: usize = 4096;
const SLOT_BITS: u32 = 12;
const SLOT_MASK: i64 = (1 << SLOT_BITS) - 1;

#[path = "partial_runtime.rs"]
mod partial_runtime;
use partial_runtime::{Attachment, PartialState};
#[path = "octet_heap.rs"]
mod octet_heap;
#[path = "octet_views.rs"]
mod octet_views;
#[path = "returned_views.rs"]
mod returned_views;
pub(super) use octet_heap::OctetKind;
use octet_heap::Payload;

struct ReleaseTrace {
    enabled: bool,
    overflow: bool,
    count: usize,
    bytes: [usize; MAX_HANDLES],
}
impl ReleaseTrace {
    const fn new() -> Self {
        Self {
            enabled: false,
            overflow: false,
            count: 0,
            bytes: [0; MAX_HANDLES],
        }
    }
}

struct Slot {
    attachment: Option<Attachment>,
    generation: i64,
    owner_order: u64,
    values: Option<Payload>,
}
pub(super) struct Heap {
    trace: ReleaseTrace,
    ownership_work: u64,
    octet_work: u64,
    octet_error_offset: Option<usize>,
    partial: Option<PartialState>,
    views: Option<octet_views::ViewState>,
    returned: Option<returned_views::ReturnedViews>,
    slots: Vec<Slot>,
    free: Vec<usize>,
    bytes: usize,
    handles: usize,
    external_bytes: usize,
    external_handles: usize,
    next_order: u64,
    max_bytes: usize,
    max_handles: usize,
}
pub(super) type Result<T> = std::result::Result<T, i32>;
impl Heap {
    pub(super) fn new() -> Result<Self> {
        Self::with_limits(MAX_BYTES, MAX_HANDLES)
    }
    pub(super) fn with_limits(max_bytes: usize, max_handles: usize) -> Result<Self> {
        if max_bytes > MAX_BYTES || max_handles > MAX_HANDLES {
            return Err(105);
        }
        let mut slots = Vec::new();
        let mut free = Vec::new();
        slots.try_reserve_exact(max_handles).map_err(|_| 105)?;
        free.try_reserve_exact(max_handles).map_err(|_| 105)?;
        Ok(Self {
            trace: ReleaseTrace::new(),
            ownership_work: partial_runtime::DEFAULT_WORK,
            octet_work: partial_runtime::DEFAULT_WORK,
            octet_error_offset: None,
            partial: None,
            views: None,
            returned: None,
            slots,
            free,
            bytes: 0,
            handles: 0,
            external_bytes: 0,
            external_handles: 0,
            next_order: 1,
            max_bytes,
            max_handles,
        })
    }
    pub(super) fn live_bytes(&self) -> usize {
        self.bytes + self.external_bytes
    }
    pub(super) fn live_handles(&self) -> usize {
        self.handles + self.external_handles
    }
    /// Reserve an actual counted-control allocation against the same quota as
    /// ordinary Buffer and octet payloads. No allocation occurs here.
    pub(super) fn reserve_external(&mut self, bytes: usize) -> Result<()> {
        let available = self.max_bytes.checked_sub(bytes).ok_or(120)?;
        if self.handles == self.max_handles
            || self
                .bytes
                .checked_add(self.live_returned_record_bytes())
                .is_none_or(|n| n > available)
        {
            return Err(120);
        }
        self.max_bytes = available;
        self.max_handles -= 1;
        self.external_bytes += bytes;
        self.external_handles += 1;
        Ok(())
    }
    pub(super) fn release_external(&mut self, bytes: usize, allocated: bool) {
        self.external_bytes -= bytes;
        self.external_handles -= 1;
        self.max_bytes += bytes;
        self.max_handles += 1;
        if allocated {
            self.observe_release(bytes);
        }
    }
    pub(super) fn release_trace_begin(&mut self) {
        self.trace.enabled = true;
        self.trace.count = 0;
        self.trace.overflow = false;
    }
    pub(super) fn release_trace_count(&self) -> usize {
        self.trace.count
    }
    pub(super) fn release_trace_overflow(&self) -> bool {
        self.trace.overflow
    }
    pub(super) fn release_trace_bytes_at(&self, index: i64) -> i64 {
        match usize::try_from(index) {
            Ok(i) if i < self.trace.count => self.trace.bytes[i] as i64,
            _ => -1,
        }
    }
    fn observe_release(&mut self, bytes: usize) {
        if !self.trace.enabled {
            return;
        }
        if self.trace.count == MAX_HANDLES {
            self.trace.overflow = true;
            return;
        }
        self.trace.bytes[self.trace.count] = bytes;
        self.trace.count += 1;
    }
    fn ownership_order(&mut self) -> Result<u64> {
        if self.next_order == 0 {
            return Err(105);
        }
        let order = self.next_order;
        self.next_order = order.checked_add(1).unwrap_or(0);
        Ok(order)
    }
    fn next_generation(previous: i64) -> Result<i64> {
        if previous >= i64::MAX >> SLOT_BITS {
            return Err(105);
        }
        Ok(previous + 1)
    }
    fn owner_generation(&self, previous: i64) -> Result<i64> {
        if self.partial.is_some() && previous >= partial_runtime::MAX_GENERATION {
            return Err(105);
        }
        Self::next_generation(previous)
    }
    fn standalone(&self, index: usize) -> Result<()> {
        if self.slots[index].attachment.is_some()
            || self.octet_origin_is_borrowed(index)
            || self
                .returned_access(
                    (self.slots[index].generation << SLOT_BITS) | index as i64,
                    true,
                )
                .is_err()
        {
            return Err(106);
        }
        Ok(())
    }
    fn identity(handle: i64) -> Result<(usize, i64)> {
        if handle <= 0 || handle >> SLOT_BITS == 0 {
            return Err(106);
        }
        Ok(((handle & SLOT_MASK) as usize, handle >> SLOT_BITS))
    }
    fn live(&self, handle: i64) -> Result<usize> {
        let (index, generation) = Self::identity(handle)?;
        if self.partial.is_some() && handle & partial_runtime::ROOT_TAG != 0 {
            return Err(106);
        }
        let slot = self.slots.get(index).ok_or(106)?;
        if slot.generation != generation
            || slot.values.is_none()
            || matches!(slot.values, Some(Payload::View(_)))
        {
            return Err(106);
        }
        Ok(index)
    }
    pub(super) fn allocate(&mut self, length: i64) -> Result<i64> {
        let length = usize::try_from(length).map_err(|_| 105)?;
        let bytes = length.checked_mul(std::mem::size_of::<i64>()).ok_or(105)?;
        let total = self
            .bytes
            .checked_add(bytes)
            .filter(|n| {
                n.checked_add(self.live_returned_record_bytes())
                    .is_some_and(|n| n <= self.max_bytes)
            })
            .ok_or(105)?;
        if self.handles == self.max_handles
            || (self.free.is_empty()
                && self.slots.len()
                    >= if self.views.is_some() {
                        MAX_HANDLES
                    } else {
                        self.max_handles
                    })
        {
            return Err(105);
        }
        // New partial mode preflights event, payload and slot generation together.
        // Legacy event behavior is retained byte-for-byte.
        let partial_order = if self.partial.is_some() {
            if self.next_order == 0 {
                return Err(105);
            }
            if let Some(&index) = self.free.last() {
                self.owner_generation(self.slots[index].generation)?;
            }
            Some(self.next_order)
        } else {
            None
        };
        let owner_order = match partial_order {
            Some(n) => n,
            None => self.ownership_order()?,
        };
        let mut values = Vec::new();
        values.try_reserve_exact(length).map_err(|_| 105)?;
        values.resize(length, 0);
        let (index, generation) = if let Some(&index) = self.free.last() {
            let generation = self.owner_generation(self.slots[index].generation)?;
            self.free.pop();
            self.slots[index] = Slot {
                attachment: None,
                generation,
                owner_order,
                values: Some(Payload::Buffer(values)),
            };
            (index, generation)
        } else {
            let index = self.slots.len();
            let generation = 1;
            self.slots.push(Slot {
                attachment: None,
                generation,
                owner_order,
                values: Some(Payload::Buffer(values)),
            });
            (index, generation)
        };
        if partial_order.is_some() {
            self.next_order = owner_order.checked_add(1).unwrap_or(0);
        }
        self.bytes = total;
        self.handles += 1;
        Ok((generation << SLOT_BITS) | index as i64)
    }
    /// Validate an exact ordinary Buffer owner without consuming or rekeying it.
    pub(super) fn shared_buffer_validate(&self, handle: i64) -> Result<()> {
        let index = self.live(handle)?;
        self.slots[index].values.as_ref().ok_or(106)?.numeric()?;
        self.standalone(index)
    }
    pub(super) fn move_owner(&mut self, handle: i64) -> Result<i64> {
        let index = self.live(handle)?;
        self.standalone(index)?;
        self.slots[index].values.as_ref().ok_or(106)?.numeric()?;
        let generation = self.owner_generation(self.slots[index].generation)?;
        let owner_order = self.ownership_order()?;
        self.slots[index].generation = generation;
        self.slots[index].owner_order = owner_order;
        Ok((generation << SLOT_BITS) | index as i64)
    }
    /// Private compiler contract: the verified caller supplies unborrowed owner
    /// leaves in declaration-path order. Token validity cannot encode a loan;
    /// source/KIR mode verification is required before entering this ABI.
    #[allow(
        dead_code,
        reason = "Shared native runtime operation; aggregate JIT calls remain gated."
    )]
    pub(super) fn rekey_group(&mut self, handles: &[i64]) -> Result<Vec<i64>> {
        if self.partial.is_some() {
            return Err(106);
        }
        if handles.len() > MAX_HANDLES {
            return Err(105);
        }
        if handles.is_empty() {
            return Ok(Vec::new());
        }
        // Preflight and reserve every fallible resource before mutating any slot.
        let mut seen = [false; MAX_HANDLES];
        let mut indices = [0usize; MAX_HANDLES];
        let mut result = Vec::new();
        result.try_reserve_exact(handles.len()).map_err(|_| 105)?;
        let first_order = self.next_order;
        if first_order == 0 {
            return Err(105);
        }
        let final_order = first_order
            .checked_add(handles.len() as u64 - 1)
            .ok_or(105)?;
        for (position, handle) in handles.iter().enumerate() {
            let index = self.live(*handle)?;
            self.standalone(index)?;
            self.slots[index].values.as_ref().ok_or(106)?.numeric()?;
            if seen[index] {
                return Err(106);
            }
            seen[index] = true;
            indices[position] = index;
            let generation = self.owner_generation(self.slots[index].generation)?;
            result.push((generation << SLOT_BITS) | index as i64);
        }
        // All operations below are infallible. Leaves receive one contiguous
        // ownership event; reversing order drains rightmost nested fields first.
        for (position, token) in result.iter().enumerate() {
            let slot = &mut self.slots[indices[position]];
            slot.generation = *token >> SLOT_BITS;
            slot.owner_order = first_order + position as u64;
        }
        self.next_order = final_order.checked_add(1).unwrap_or(0);
        Ok(result)
    }
    pub(super) fn length(&self, handle: i64) -> Result<i64> {
        let handle = self.returned_access(handle, false)?;
        let index = self.live(handle)?;
        Ok(self.slots[index]
            .values
            .as_ref()
            .ok_or(106)?
            .numeric()?
            .len() as i64)
    }
    pub(super) fn get(&self, handle: i64, index: i64) -> Result<i64> {
        let handle = self.returned_access(handle, false)?;
        let slot = self.live(handle)?;
        let index = usize::try_from(index).map_err(|_| 5)?;
        self.slots[slot]
            .values
            .as_ref()
            .ok_or(106)?
            .numeric()?
            .get(index)
            .copied()
            .ok_or(5)
    }
    pub(super) fn set(&mut self, handle: i64, index: i64, value: i64) -> Result<()> {
        let handle = self.returned_access(handle, true)?;
        let slot = self.live(handle)?;
        let index = usize::try_from(index).map_err(|_| 5)?;
        *self.slots[slot]
            .values
            .as_mut()
            .ok_or(106)?
            .numeric_mut()?
            .get_mut(index)
            .ok_or(5)? = value;
        Ok(())
    }
    pub(super) fn drop_owner(&mut self, handle: i64, conditional: bool) -> Result<()> {
        if handle < 0 {
            return Err(106);
        }
        if self.live(handle).is_ok() {
            self.returned_access(handle, true)?;
        }
        let (index, generation) = Self::identity(handle)?;
        if self.partial.is_some() && handle & partial_runtime::ROOT_TAG != 0 {
            return Err(106);
        }
        let slot = self.slots.get_mut(index).ok_or(106)?;
        if slot.generation != generation || slot.values.is_none() {
            // Safe compiled cleanup sees only previously issued tokens. Reject
            // a future generation; an old generation cannot free a new owner. Each slot advances
            // without gaps, so every positive older generation was issued.
            if conditional && generation <= slot.generation {
                return Ok(());
            }
            return Err(106);
        }
        if slot.attachment.is_some() {
            return Err(106);
        }
        slot.values.as_ref().ok_or(106)?.numeric()?;
        let values = slot.values.take().ok_or(106)?;
        self.bytes -= values.byte_len();
        self.handles -= 1;
        self.free.push(index);
        self.observe_release(values.byte_len());
        Ok(())
    }
    pub(super) fn drain_with(&mut self, mut released: impl FnMut(usize)) {
        self.drain_octet_views();
        self.returned_drain();
        if self.partial.is_some() {
            self.partial_drain_with(released);
            return;
        }
        // Fixed bounded storage: terminal failure never needs another allocation.
        let mut order = [0usize; MAX_HANDLES];
        let mut count = 0;
        for (index, slot) in self.slots.iter().enumerate() {
            if slot.values.is_some() {
                order[count] = index;
                count += 1;
            }
        }
        order[..count]
            .sort_unstable_by(|a, b| self.slots[*b].owner_order.cmp(&self.slots[*a].owner_order));
        for index in &order[..count] {
            if let Some(values) = self.slots[*index].values.take() {
                let bytes = values.byte_len();
                self.bytes -= bytes;
                self.handles -= 1;
                self.free.push(*index);
                drop(values);
                self.observe_release(bytes);
                released(bytes);
            }
        }
    }
}
#[cfg(test)]
mod octet_tests {
    use super::*;
    #[test]
    fn exact_payload_family_utf8_nul_and_arbitrary_bytes() {
        let mut h = Heap::with_limits(64, 4).unwrap();
        let t = h
            .allocate_octets(OctetKind::Text, "İ\0😀".as_bytes())
            .unwrap();
        let b = h.allocate_octets(OctetKind::Bytes, &[255, 0, 128]).unwrap();
        assert_ne!(t, b);
        assert_eq!(h.octet_len(t, OctetKind::Text), Ok(7));
        assert_eq!(h.octet_scalars(t), Ok(3));
        assert_eq!(h.octet_byte(t, OctetKind::Text, 0), Ok(196));
        assert_eq!(h.octet_byte(b, OctetKind::Bytes, 0), Ok(255));
        assert_eq!(h.octet_len(t, OctetKind::Bytes), Err(106));
        assert_eq!(h.octet_len(b, OctetKind::Text), Err(106));
        assert_eq!(h.length(t), Err(106));
        assert_eq!(h.get(t, 0), Err(106));
        assert_eq!(h.move_owner(t), Err(106));
        assert_eq!(h.drop_owner(t, false), Err(106));
    }
    #[test]
    fn invalid_utf8_creation_preserves_issuer_event_and_quota() {
        let mut h = Heap::with_limits(16, 3).unwrap();
        let t = h.allocate_octets(OctetKind::Text, b"ok").unwrap();
        let state = (
            h.live_bytes(),
            h.live_handles(),
            h.next_order,
            h.slots.len(),
            h.free.clone(),
        );
        for bytes in [
            &[0xc0, 0xaf][..],
            &[0xed, 0xa0, 0x80][..],
            &[0xe2, 0x82][..],
            &[0xff][..],
        ] {
            assert_eq!(h.allocate_octets(OctetKind::Text, bytes), Err(202));
            assert_eq!(
                (
                    h.live_bytes(),
                    h.live_handles(),
                    h.next_order,
                    h.slots.len(),
                    h.free.clone()
                ),
                state
            );
            assert_eq!(h.octet_len(t, OctetKind::Text), Ok(2));
        }
    }
    #[test]
    fn byte_ranges_and_utf8_boundaries_copy_independent_owners() {
        let mut h = Heap::with_limits(64, 4).unwrap();
        let t = h
            .allocate_octets(OctetKind::Text, "İ😀".as_bytes())
            .unwrap();
        assert_eq!(h.octet_copy(t, OctetKind::Text, 1, 2), Err(203));
        assert_eq!(h.octet_copy(t, OctetKind::Text, 0, 5), Err(203));
        for (a, b) in [(-1, 2), (0, 7), (3, 2)] {
            assert_eq!(h.octet_copy(t, OctetKind::Text, a, b), Err(201));
        }
        let child = h.octet_copy(t, OctetKind::Text, 2, 6).unwrap();
        let empty = h.octet_copy(t, OctetKind::Text, 6, 6).unwrap();
        assert_eq!(h.octet_len(child, OctetKind::Text), Ok(4));
        assert_eq!(h.octet_scalars(child), Ok(1));
        assert_eq!(h.octet_len(empty, OctetKind::Text), Ok(0));
        h.octet_drop(t, OctetKind::Text, false).unwrap();
        assert_eq!(h.octet_byte(child, OctetKind::Text, 0), Ok(240));
    }
    #[test]
    fn conversions_validate_before_commit_and_preserve_current_event() {
        let mut h = Heap::with_limits(16, 4).unwrap();
        let b = h.allocate_octets(OctetKind::Bytes, b"ok").unwrap();
        let order = h.next_order;
        assert_eq!(h.octet_convert(b, OctetKind::Bytes), Ok(b));
        assert_eq!(h.next_order, order);
        assert_eq!(h.octet_len(b, OctetKind::Text), Ok(2));
        assert_eq!(h.octet_len(b, OctetKind::Bytes), Err(106));
        assert_eq!(h.octet_convert(b, OctetKind::Text), Ok(b));
        let bad = h.allocate_octets(OctetKind::Bytes, &[255]).unwrap();
        let state = (h.live_bytes(), h.live_handles(), h.next_order);
        assert_eq!(h.octet_convert(bad, OctetKind::Bytes), Err(202));
        assert_eq!((h.live_bytes(), h.live_handles(), h.next_order), state);
        assert_eq!(h.octet_byte(bad, OctetKind::Bytes, 0), Ok(255));
    }
    #[test]
    fn shared_issuer_quota_reuse_moves_and_terminal_order() {
        let mut h = Heap::with_limits(16, 3).unwrap();
        let number = h.allocate(1).unwrap();
        let t = h.allocate_octets(OctetKind::Text, b"abc").unwrap();
        let b = h.allocate_octets(OctetKind::Bytes, &[255, 0]).unwrap();
        assert_eq!(h.octet_len(b, OctetKind::Bytes), Ok(2));
        assert_eq!(h.live_bytes(), 13);
        assert_eq!(h.allocate_octets(OctetKind::Bytes, b"x"), Err(105));
        let moved = h.octet_move(t, OctetKind::Text).unwrap();
        assert_ne!(t, moved);
        assert_eq!(h.octet_len(t, OctetKind::Text), Err(106));
        h.octet_drop(t, OctetKind::Text, true).unwrap();
        assert_eq!(h.octet_len(moved, OctetKind::Text), Ok(3));
        let mut order = Vec::new();
        h.drain_with(|n| order.push(n));
        assert_eq!(order, [3, 2, 8]);
        assert_eq!((h.live_bytes(), h.live_handles()), (0, 0));
        assert_eq!(h.length(number), Err(106));
        let fresh = h.allocate_octets(OctetKind::Bytes, &[0; 16]).unwrap();
        h.octet_drop(moved, OctetKind::Text, true).unwrap();
        assert_eq!(h.octet_len(fresh, OctetKind::Bytes), Ok(16));
    }
    #[test]
    fn scalar_index_has_independent_unicode_oracles_and_bounds() {
        let mut h = Heap::new().unwrap();
        let t = h
            .allocate_octets(OctetKind::Text, "İ😀e\u{301}\0".as_bytes())
            .unwrap();
        for (at, want) in [(0, 304), (1, 128512), (2, 101), (3, 769), (4, 0)] {
            assert_eq!(h.octet_scalar(t, at), Ok(want));
        }
        assert_eq!(h.octet_scalar(t, -1), Err(201));
        assert_eq!(h.octet_scalar(t, 5), Err(201));
    }
    #[test]
    fn fallible_copy_and_creation_leave_exact_heap_and_issuer_unchanged() {
        let mut h = Heap::new().unwrap();
        let t = h.allocate_octets(OctetKind::Text, b"hello").unwrap();
        let old = (
            h.bytes,
            h.handles,
            h.next_order,
            h.slots.len(),
            h.free.clone(),
            h.slots[0].generation,
        );
        crate::test_allocator::fail_after(Some(0));
        let copied = h.octet_copy(t, OctetKind::Text, 0, 5);
        let created = h.allocate_octets(OctetKind::Bytes, b"new");
        crate::test_allocator::fail_after(None);
        assert_eq!(copied, Err(105));
        assert_eq!(created, Err(105));
        assert_eq!(
            (
                h.bytes,
                h.handles,
                h.next_order,
                h.slots.len(),
                h.free.clone(),
                h.slots[0].generation
            ),
            old
        );
        assert_eq!(h.octet_len(t, OctetKind::Text), Ok(5));
    }
    #[test]
    fn failed_work_is_cumulative_and_cleanup_never_allocates_or_resets_it() {
        let mut h = Heap::new().unwrap();
        let t = h.allocate_octets(OctetKind::Text, b"hello").unwrap();
        h.octet_work = 3;
        assert_eq!(h.octet_copy(t, OctetKind::Text, 0, 5), Err(204));
        assert_eq!(h.octet_work, 0);
        assert_eq!(h.octet_len(t, OctetKind::Text), Err(204));
        assert_eq!(h.live_bytes(), 5);
        crate::test_allocator::fail_after(Some(0));
        {
            let _guard = crate::test_allocator::NoAlloc::new();
            h.octet_drop(t, OctetKind::Text, false).unwrap();
            h.drain_with(|_| {});
        }
        crate::test_allocator::fail_after(None);
        assert_eq!((h.live_bytes(), h.live_handles(), h.octet_work), (0, 0, 0));
    }
    #[test]
    fn old_batch_rekey_cannot_admit_new_payload_families() {
        let mut h = Heap::new().unwrap();
        let b = h.allocate(1).unwrap();
        let t = h.allocate_octets(OctetKind::Text, b"x").unwrap();
        let old = (h.next_order, h.slots[0].generation, h.slots[1].generation);
        assert_eq!(h.rekey_group(&[b, t]), Err(106));
        assert_eq!(
            (h.next_order, h.slots[0].generation, h.slots[1].generation),
            old
        );
    }
    #[test]
    fn repeated_shared_preparation_preserves_live_views_without_allocation() {
        let mut heap = Heap::new().unwrap();
        heap.shared_enable_octet_views().unwrap();
        let owner = heap.allocate_octets(OctetKind::Text, b"payload").unwrap();
        let view = heap.octet_view_begin(owner, OctetKind::Text, 1, 4).unwrap();
        let before = (heap.live_bytes(), heap.live_handles(), heap.octet_work);
        let no_alloc = crate::test_allocator::NoAlloc::new();
        let status = heap.shared_enable_octet_views();
        drop(no_alloc);
        assert_eq!(status, Ok(()));
        assert_eq!(
            (heap.live_bytes(), heap.live_handles(), heap.octet_work),
            before
        );
        assert_eq!(heap.view_len(view, OctetKind::Text), Ok(3));
        heap.octet_view_end(view).unwrap();
        heap.octet_drop(owner, OctetKind::Text, false).unwrap();
        assert_eq!((heap.live_bytes(), heap.live_handles()), (0, 0));
    }

    #[test]
    fn shared_octet_validation_requires_live_unborrowed_exact_family_owner() {
        let mut heap = Heap::new().unwrap();
        heap.shared_enable_octet_views().unwrap();
        let original = heap.allocate_octets(OctetKind::Text, b"payload").unwrap();
        let work = heap.octet_work;
        assert_eq!(
            heap.shared_octet_validate(original, OctetKind::Text),
            Ok(())
        );
        assert_eq!(
            heap.shared_octet_validate(original, OctetKind::Bytes),
            Err(106)
        );
        assert_eq!(heap.octet_work, work);
        let view = heap
            .octet_view_begin(original, OctetKind::Text, 0, 7)
            .unwrap();
        assert_eq!(
            heap.shared_octet_validate(original, OctetKind::Text),
            Err(106)
        );
        assert_eq!(heap.shared_octet_validate(view, OctetKind::Text), Err(106));
        heap.octet_view_end(view).unwrap();
        let moved = heap.octet_move(original, OctetKind::Text).unwrap();
        assert_eq!(
            heap.shared_octet_validate(original, OctetKind::Text),
            Err(106)
        );
        assert_eq!(heap.shared_octet_validate(moved, OctetKind::Text), Ok(()));
        heap.octet_drop(moved, OctetKind::Text, false).unwrap();
        assert_eq!(heap.shared_octet_validate(moved, OctetKind::Text), Err(106));
    }
}
#[cfg(test)]
mod octet_boundary_tests {
    use super::*;
    #[test]
    fn utf8_error_offset_is_exact_bounded_and_captured_before_cleanup() {
        let mut h = Heap::new().unwrap();
        assert_eq!(h.allocate_octets(OctetKind::Text, b"ab\xff"), Err(202));
        assert_eq!(h.octet_failure_offset(), Some(2));
        let b = h.allocate_octets(OctetKind::Bytes, b"xy\xff").unwrap();
        let moved = h.octet_move(b, OctetKind::Bytes).unwrap();
        let event = h.next_order;
        assert_eq!(h.octet_convert(moved, OctetKind::Bytes), Err(202));
        assert_eq!(h.octet_failure_offset(), Some(2));
        assert_eq!(h.next_order, event);
        h.drain_with(|_| {});
        assert_eq!(h.octet_failure_offset(), Some(2));
    }
    #[test]
    fn exact_text_output_propagates_writer_failure_and_retains_owner_for_drain() {
        let mut h = Heap::new().unwrap();
        let t = h
            .allocate_octets(OctetKind::Text, "İ\0😀".as_bytes())
            .unwrap();
        let mut output = Vec::new();
        h.octet_print(t, |bytes| {
            output.extend_from_slice(bytes);
            Ok(())
        })
        .unwrap();
        assert_eq!(output, b"\xc4\xb0\0\xf0\x9f\x98\x80");
        assert_eq!(h.octet_print(t, |_| Err(104)), Err(104));
        assert_eq!(h.octet_len(t, OctetKind::Text), Ok(7));
        h.drain_with(|_| {});
        assert_eq!((h.bytes, h.handles), (0, 0));
    }
    #[test]
    fn old_partial_descriptor_never_admits_typed_octet_leaves() {
        let mut h = Heap::new().unwrap();
        h.partial_register(include_bytes!("canonical-fixture.bin"))
            .unwrap();
        let state = (h.bytes, h.handles, h.next_order, h.slots.len());
        assert_eq!(h.allocate_octets(OctetKind::Text, b"x"), Err(106));
        assert_eq!(h.allocate_octets(OctetKind::Bytes, b"x"), Err(106));
        assert_eq!((h.bytes, h.handles, h.next_order, h.slots.len()), state);
    }
    #[test]
    fn mixed_payload_terminal_drain_is_allocation_free_and_exact() {
        let mut h = Heap::new().unwrap();
        h.allocate(1).unwrap();
        h.allocate_octets(OctetKind::Text, b"x").unwrap();
        h.allocate_octets(OctetKind::Bytes, &[255, 0]).unwrap();
        let mut order = [0; 3];
        let mut count = 0;
        crate::test_allocator::fail_after(Some(0));
        {
            let _guard = crate::test_allocator::NoAlloc::new();
            h.drain_with(|n| {
                order[count] = n;
                count += 1;
            });
            h.drain_with(|_| panic!("drained twice"));
        }
        crate::test_allocator::fail_after(None);
        assert_eq!(order, [2, 1, 8]);
        assert_eq!(count, 3);
        assert_eq!((h.bytes, h.handles), (0, 0));
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    type HeapSnapshot = (
        usize,
        usize,
        u64,
        Vec<usize>,
        Vec<(i64, u64, Option<Payload>)>,
    );
    fn snapshot(heap: &Heap) -> HeapSnapshot {
        (
            heap.bytes,
            heap.handles,
            heap.next_order,
            heap.free.clone(),
            heap.slots
                .iter()
                .map(|s| (s.generation, s.owner_order, s.values.clone()))
                .collect(),
        )
    }

    #[test]
    fn aggregate_batch_rejects_second_leaf_and_preserves_exact_heap() {
        let mut heap = Heap::new().unwrap();
        let first = heap.allocate(1).unwrap();
        let second = heap.allocate(2).unwrap();
        heap.set(first, 0, 7).unwrap();
        let before = snapshot(&heap);
        for bad in [first, 0, -1, second + (1 << SLOT_BITS)] {
            assert!(heap.rekey_group(&[first, bad]).is_err());
            assert_eq!(snapshot(&heap), before);
        }
        let fresh = heap.move_owner(second).unwrap();
        let before = snapshot(&heap);
        assert_eq!(heap.rekey_group(&[first, second]), Err(106));
        assert_eq!(snapshot(&heap), before);
        assert_eq!(heap.length(fresh), Ok(2));
    }

    #[test]
    fn aggregate_batch_generation_and_order_capacity_are_atomic() {
        let mut heap = Heap::new().unwrap();
        let first = heap.allocate(1).unwrap();
        heap.allocate(2).unwrap();
        heap.slots[1].generation = i64::MAX >> SLOT_BITS;
        let last = (heap.slots[1].generation << SLOT_BITS) | 1;
        let before = snapshot(&heap);
        assert_eq!(heap.rekey_group(&[first, last]), Err(105));
        assert_eq!(snapshot(&heap), before);
        heap.slots[1].generation = 1;
        let second = (1 << SLOT_BITS) | 1;
        heap.next_order = u64::MAX;
        let before = snapshot(&heap);
        assert_eq!(heap.rekey_group(&[first, second]), Err(105));
        assert_eq!(snapshot(&heap), before);
        assert_eq!(heap.rekey_group(&vec![first; MAX_HANDLES + 1]), Err(105));
        assert_eq!(snapshot(&heap), before);
    }

    #[test]
    fn aggregate_batch_groups_reversed_fields_and_reuses_payload_quota() {
        let mut heap = Heap::with_limits(24, 2).unwrap();
        let right = heap.allocate(2).unwrap();
        let left = heap.allocate(1).unwrap();
        let packed = heap.rekey_group(&[left, right]).unwrap();
        assert_ne!(packed[0], left);
        assert_ne!(packed[1], right);
        heap.drop_owner(left, true).unwrap();
        heap.drop_owner(right, true).unwrap();
        assert_eq!(heap.live_bytes(), 24);
        let moved = heap.rekey_group(&packed).unwrap();
        for token in packed {
            heap.drop_owner(token, true).unwrap();
        }
        let mut released = Vec::new();
        heap.drain_with(|bytes| released.push(bytes));
        assert_eq!(released, [16, 8]);
        assert_eq!(heap.live_handles(), 0);
        assert_eq!(heap.live_bytes(), 0);
        for token in moved {
            assert_eq!(heap.length(token), Err(106));
        }
        let full = heap.allocate(3).unwrap();
        assert_eq!(heap.length(full), Ok(3));
    }

    #[test]
    fn aggregate_batch_event_is_contiguous_with_surrounding_owners() {
        let mut heap = Heap::new().unwrap();
        let left = heap.allocate(1).unwrap();
        let right = heap.allocate(2).unwrap();
        let surrounding = heap.allocate(3).unwrap();
        let packed = heap.rekey_group(&[left, right]).unwrap();
        let later = heap.allocate(4).unwrap();
        heap.drop_owner(later, false).unwrap();
        let outer = heap.rekey_group(&packed).unwrap();
        let mut released = Vec::new();
        heap.drain_with(|n| released.push(n));
        assert_eq!(released, [16, 8, 24]);
        assert_eq!(heap.length(surrounding), Err(106));
        for token in outer {
            assert_eq!(heap.length(token), Err(106));
        }
    }

    #[test]
    fn aggregate_batch_empty_and_maximum_leaf_count_are_bounded() {
        let mut heap = Heap::new().unwrap();
        let before = snapshot(&heap);
        assert_eq!(heap.rekey_group(&[]), Ok(vec![]));
        assert_eq!(snapshot(&heap), before);
        let tokens = (0..MAX_HANDLES)
            .map(|_| heap.allocate(0).unwrap())
            .collect::<Vec<_>>();
        let moved = heap.rekey_group(&tokens).unwrap();
        assert_eq!(moved.len(), MAX_HANDLES);
        assert_eq!(heap.live_handles(), MAX_HANDLES);
        for (old, new) in tokens.iter().zip(moved) {
            assert_eq!(heap.length(*old), Err(106));
            assert_eq!(heap.length(new), Ok(0));
        }
    }

    #[test]
    fn maintained_handle_count_matches_live_slots_across_failed_and_conditional_drops() {
        fn consistent(heap: &Heap) {
            assert_eq!(
                heap.live_handles(),
                heap.slots
                    .iter()
                    .filter(|slot| slot.values.is_some())
                    .count()
            );
        }
        let mut heap = Heap::with_limits(8, 8).unwrap();
        let zero = heap.allocate(0).unwrap();
        let one = heap.allocate(1).unwrap();
        consistent(&heap);
        assert_eq!(heap.allocate(1), Err(105));
        consistent(&heap);
        let moved = heap.move_owner(zero).unwrap();
        assert_eq!(heap.drop_owner(zero, false), Err(106));
        consistent(&heap);
        heap.drop_owner(zero, true).unwrap();
        consistent(&heap);
        heap.drop_owner(moved, false).unwrap();
        consistent(&heap);
        let replacement = heap.allocate(0).unwrap();
        consistent(&heap);
        heap.drop_owner(one, false).unwrap();
        consistent(&heap);
        assert!(heap.length(replacement).is_ok());
        heap.drain_with(|_| {});
        consistent(&heap);
        assert_eq!(heap.live_handles(), 0);
    }

    #[test]
    fn configurable_limits_reserve_before_payload_and_reuse_stays_bounded() {
        let mut heap = Heap::with_limits(16, 2).unwrap();
        let first = heap.allocate(2).unwrap();
        assert_eq!(heap.allocate(1), Err(105));
        heap.drop_owner(first, false).unwrap();
        let second = heap.allocate(1).unwrap();
        let third = heap.allocate(1).unwrap();
        assert_eq!(heap.allocate(0), Err(105));
        assert_eq!(heap.get(first, 0), Err(106));
        assert_eq!(heap.get(second, 0), Ok(0));
        assert_eq!(heap.get(third, 0), Ok(0));
        assert_eq!(Heap::with_limits(MAX_BYTES + 1, 2).err(), Some(105));
        assert_eq!(Heap::with_limits(16, MAX_HANDLES + 1).err(), Some(105));
    }

    #[test]
    fn terminal_drain_follows_current_ownership_and_not_reused_slot_order() {
        let mut heap = Heap::new().unwrap();
        let older = heap.allocate(1).unwrap();
        let temporary = heap.allocate(9).unwrap();
        heap.drop_owner(temporary, false).unwrap();
        let newer = heap.allocate(2).unwrap();
        let rebound = heap.move_owner(older).unwrap();
        let mut released = Vec::new();
        heap.drain_with(|bytes| released.push(bytes));
        assert_eq!(released, [8, 16]);
        assert_eq!(heap.bytes, 0);
        assert_eq!(heap.live(rebound), Err(106));
        assert_eq!(heap.live(newer), Err(106));
        heap.drain_with(|_| panic!("second teardown released twice"));
        assert_eq!(heap.free.len(), 2);
    }

    #[test]
    fn ownership_order_exhaustion_preserves_existing_owner_and_cannot_wrap() {
        let mut heap = Heap::new().unwrap();
        heap.next_order = u64::MAX;
        let handle = heap.allocate(1).unwrap();
        heap.set(handle, 0, 42).unwrap();
        assert_eq!(heap.next_order, 0);
        assert_eq!(heap.move_owner(handle), Err(105));
        assert_eq!(heap.get(handle, 0), Ok(42));
        assert_eq!(heap.allocate(1), Err(105));
        assert_eq!(heap.bytes, 8);
    }

    #[test]
    fn all_slot_bits_and_reuse_preserve_live_owners() {
        let mut heap = Heap::new().unwrap();
        let handles = (0..MAX_HANDLES)
            .map(|_| heap.allocate(0).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(heap.allocate(0), Err(105));
        assert_eq!(heap.live(handles[MAX_HANDLES - 1]), Ok(MAX_HANDLES - 1));
        for handle in &handles {
            heap.drop_owner(*handle, false).unwrap();
        }
        assert_eq!(heap.bytes, 0);
        for old in handles.into_iter().rev() {
            let fresh = heap.allocate(1).unwrap();
            assert_ne!(old, fresh);
            heap.set(fresh, 0, 42).unwrap();
            heap.drop_owner(old, true).unwrap();
            assert_eq!(heap.get(fresh, 0), Ok(42));
        }
        assert_eq!(heap.bytes, MAX_HANDLES * 8);
    }

    #[test]
    fn exhaustion_is_checked_before_changing_owner_generation_or_payload() {
        let mut heap = Heap::new().unwrap();
        let handle = heap.allocate(1).unwrap();
        heap.set(handle, 0, 42).unwrap();
        heap.slots[0].generation = i64::MAX >> SLOT_BITS;
        let last = heap.slots[0].generation << SLOT_BITS;
        assert_eq!(heap.move_owner(last), Err(105));
        assert_eq!(heap.get(last, 0), Ok(42));
        heap.drop_owner(last, false).unwrap();
        assert_eq!(heap.allocate(1), Err(105));
        assert_eq!(heap.bytes, 0);
        assert_eq!(heap.free, vec![0]);
    }

    #[test]
    fn failed_payload_allocation_preserves_existing_data_and_accounting() {
        let mut heap = Heap::new().unwrap();
        let handle = heap.allocate(1).unwrap();
        heap.set(handle, 0, 42).unwrap();
        for length in [-1, i64::MAX, MAX_BYTES as i64 / 8] {
            assert_eq!(heap.allocate(length), Err(105));
            assert_eq!(heap.bytes, 8);
            assert_eq!(heap.get(handle, 0), Ok(42));
        }
        assert_eq!(heap.get(handle, -1), Err(5));
        assert_eq!(heap.set(handle, 1, 0), Err(5));
        heap.drop_owner(handle, false).unwrap();
        let full = heap.allocate(MAX_BYTES as i64 / 8).unwrap();
        assert_eq!(heap.bytes, MAX_BYTES);
        assert_eq!(heap.get(full, MAX_BYTES as i64 / 8 - 1), Ok(0));
    }
}

#[cfg(test)]
mod lexical_view_tests {
    use super::*;
    #[test]
    fn old_issuer_context_rejects_view_construction() {
        let mut h = Heap::with_limits(7, 1).unwrap();
        let t = h
            .allocate_octets(OctetKind::Text, "İ😀\0".as_bytes())
            .unwrap();
        assert_eq!(h.octet_view_begin(t, OctetKind::Text, 2, 6), Err(106));
        assert_eq!(h.partial_register_views(&[], 7, 1, 8, 262144), Err(106));
    }
    #[test]
    fn one_owner_budget_admits_nested_no_copy_views_with_relative_offsets() {
        let mut h = Heap::with_limits(7, 1).unwrap();
        h.enable_octet_views(8).unwrap();
        let t = h
            .allocate_octets(OctetKind::Text, "İ😀\0".as_bytes())
            .unwrap();
        let v = h.octet_view_begin(t, OctetKind::Text, 2, 7).unwrap();
        let child = h.octet_view_begin(v, OctetKind::Text, 0, 4).unwrap();
        assert_eq!(h.view_len(child, OctetKind::Text), Ok(4));
        assert_eq!(h.view_scalars(child), Ok(1));
        assert_eq!(h.view_byte(child, OctetKind::Text, 0), Ok(240));
        assert_eq!(h.view_scalar(child, 0), Ok(128512));
        assert_eq!(h.view_copy(child, OctetKind::Text, 0, 4), Err(105));
        h.view_print(child, |bytes| {
            assert_eq!(bytes, "😀".as_bytes());
            Ok(())
        })
        .unwrap();
        h.views_enter().unwrap();
        h.views_tick().unwrap();
        h.views_leave().unwrap();
        assert_eq!(h.live_bytes(), 7);
        assert_eq!(h.live_handles(), 1);
        assert_eq!(h.octet_view_end(v), Err(106));
        assert_eq!(h.octet_move(t, OctetKind::Text), Err(106));
        assert_eq!(h.octet_convert(t, OctetKind::Text), Err(106));
        assert_eq!(h.octet_drop(t, OctetKind::Text, false), Err(106));
        assert_eq!(h.octet_len(child, OctetKind::Text), Err(106));
        assert_eq!(h.octet_byte(child, OctetKind::Text, 0), Err(106));
        assert_eq!(h.octet_scalars(child), Err(106));
        assert_eq!(h.octet_scalar(child, 0), Err(106));
        assert_eq!(h.octet_copy(child, OctetKind::Text, 0, 4), Err(106));
        assert_eq!(
            h.octet_print(child, |_| panic!("invalid issuer reached output")),
            Err(106)
        );
        h.octet_view_end(child).unwrap();
        assert_eq!(h.view_len(child, OctetKind::Text), Err(106));
        h.octet_view_end(v).unwrap();
        h.octet_drop(t, OctetKind::Text, false).unwrap();
        assert_eq!((h.live_bytes(), h.live_handles()), (0, 0));
    }
    #[test]
    fn rejected_bounds_family_and_metadata_leave_original_owner_live() {
        let mut h = Heap::with_limits(6, 1).unwrap();
        h.enable_octet_views(1).unwrap();
        let t = h
            .allocate_octets(OctetKind::Text, "İ😀".as_bytes())
            .unwrap();
        assert_eq!(h.octet_view_begin(t, OctetKind::Bytes, 0, 6), Err(106));
        assert_eq!(h.octet_view_begin(t, OctetKind::Text, 1, 6), Err(203));
        assert_eq!(h.octet_view_begin(t, OctetKind::Text, -1, 6), Err(201));
        let v = h.octet_view_begin(t, OctetKind::Text, 2, 6).unwrap();
        assert_eq!(h.octet_view_begin(v, OctetKind::Text, 0, 4), Err(105));
        assert_eq!(h.view_len(v, OctetKind::Bytes), Err(106));
        let mut releases = Vec::new();
        h.drain_with(|bytes| releases.push(bytes));
        assert_eq!(releases, [6]);
        assert_eq!(h.view_len(v, OctetKind::Text), Err(106));
        assert_eq!((h.live_bytes(), h.live_handles()), (0, 0));
    }
}

#[cfg(test)]
mod external_reservation_tests {
    use super::*;

    #[test]
    fn counted_allocations_share_buffer_and_octet_byte_quota() {
        let mut heap = Heap::with_limits(32, 4).unwrap();
        heap.reserve_external(16).unwrap();
        let buffer = heap.allocate(1).unwrap();
        let octets = heap.allocate_octets(OctetKind::Bytes, b"12345678").unwrap();
        assert_eq!(heap.live_bytes(), 32);
        assert_eq!(heap.live_handles(), 3);
        assert_eq!(heap.allocate(1), Err(105));
        assert_eq!(heap.reserve_external(1), Err(120));
        assert_eq!(heap.live_bytes(), 32);
        heap.release_external(16, true);
        heap.drop_owner(buffer, false).unwrap();
        heap.octet_drop(octets, OctetKind::Bytes, false).unwrap();
        assert_eq!(heap.live_bytes(), 0);
        assert_eq!(heap.live_handles(), 0);
        heap.reserve_external(32).unwrap();
        heap.release_external(32, false);
        assert_eq!(heap.allocate(4).map(|_| ()), Ok(()));
    }

    #[test]
    fn counted_reservations_share_handle_quota_without_charging_failed_allocations() {
        let mut heap = Heap::with_limits(64, 2).unwrap();
        heap.release_trace_begin();
        heap.reserve_external(8).unwrap();
        let buffer = heap.allocate(0).unwrap();
        assert_eq!(heap.reserve_external(0), Err(120));
        assert_eq!(heap.allocate_octets(OctetKind::Bytes, b""), Err(105));
        heap.release_external(8, false);
        assert_eq!(heap.release_trace_count(), 0);
        assert_eq!(heap.live_handles(), 1);
        heap.drop_owner(buffer, false).unwrap();
        assert_eq!(heap.release_trace_count(), 1);
        assert_eq!(heap.allocate(0).map(|_| ()), Ok(()));
    }

    #[test]
    fn shared_buffer_preflight_preserves_allocation_token_event_and_ordinary_quota() {
        let mut heap = Heap::with_limits(24, 2).unwrap();
        heap.release_trace_begin();
        let token = heap.allocate(3).unwrap();
        heap.set(token, 1, 53).unwrap();
        let index = Heap::identity(token).unwrap().0;
        let values = heap.slots[index]
            .values
            .as_ref()
            .unwrap()
            .numeric()
            .unwrap();
        let allocation = values.as_ptr();
        let capacity = values.capacity();
        let event = heap.next_order;
        {
            let _no_alloc = crate::test_allocator::NoAlloc::new();
            assert_eq!(heap.shared_buffer_validate(token), Ok(()));
            assert_eq!(heap.shared_buffer_validate(token), Ok(()));
        }
        let values = heap.slots[index]
            .values
            .as_ref()
            .unwrap()
            .numeric()
            .unwrap();
        assert_eq!(values.as_ptr(), allocation);
        assert_eq!(values.capacity(), capacity);
        assert_eq!(heap.next_order, event);
        assert_eq!(heap.get(token, 1), Ok(53));
        assert_eq!((heap.live_bytes(), heap.live_handles()), (24, 1));
        assert_eq!(heap.allocate(1), Err(105));
        assert_eq!(heap.release_trace_count(), 0);
        heap.drop_owner(token, false).unwrap();
        assert_eq!((heap.live_bytes(), heap.live_handles()), (0, 0));
        assert_eq!(heap.release_trace_count(), 1);
        assert_eq!(heap.release_trace_bytes_at(0), 24);
    }

    #[test]
    fn shared_buffer_preflight_requires_exact_unborrowed_owner_family() {
        let mut heap = Heap::new().unwrap();
        let old = heap.allocate(1).unwrap();
        let owner = heap.move_owner(old).unwrap();
        assert_eq!(heap.shared_buffer_validate(old), Err(106));
        assert_eq!(heap.shared_buffer_validate(0), Err(106));
        assert_eq!(heap.shared_buffer_validate(-1), Err(106));
        for mode in [0, 1] {
            let view = heap.returned_borrow(owner, owner, mode).unwrap();
            assert_eq!(heap.shared_buffer_validate(owner), Err(106));
            assert_eq!(heap.shared_buffer_validate(view), Err(106));
            heap.returned_end(view, false).unwrap();
            assert_eq!(heap.shared_buffer_validate(owner), Ok(()));
        }
        for kind in [OctetKind::Text, OctetKind::Bytes] {
            let token = heap.allocate_octets(kind, b"x").unwrap();
            assert_eq!(heap.shared_buffer_validate(token), Err(106));
            heap.octet_drop(token, kind, false).unwrap();
        }
        heap.drop_owner(owner, false).unwrap();
        assert_eq!(heap.shared_buffer_validate(owner), Err(106));
        assert_eq!((heap.live_bytes(), heap.live_handles()), (0, 0));
    }
}
