//! Private returned-loans-native-v2 controls. Negative tokens never denote owners.
use super::{Heap, Result};
use std::cell::Cell;
const LIMIT: usize = 1024;
pub(super) const DEPTH: usize = 256;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Footprint {
    pub root: i64,
    pub path: [u32; DEPTH],
    pub len: usize,
}
impl Footprint {
    fn overlaps(&self, other: &Self) -> bool {
        self.root == other.root
            && (self.path[..self.len].starts_with(&other.path[..other.len])
                || other.path[..other.len].starts_with(&self.path[..self.len]))
    }
    fn contains(&self, other: &Self) -> bool {
        self.root == other.root && other.path[..other.len].starts_with(&self.path[..self.len])
    }
}
#[derive(Clone, Copy)]
struct Control {
    target: i64,
    footprint: Footprint,
    exclusive: bool,
    parent: Option<i64>,
    hidden: bool,
}
struct Slot {
    generation: u64,
    control: Option<Control>,
}
pub(super) struct ReturnedViews {
    slots: Vec<Slot>,
    active: usize,
    work: Cell<u64>,
    instructions: u64,
    frames: usize,
}
impl ReturnedViews {
    pub(super) fn new() -> Result<Self> {
        let mut slots = Vec::new();
        slots.try_reserve_exact(LIMIT).map_err(|_| 105)?;
        Ok(Self {
            slots,
            active: 0,
            work: Cell::new(8 * 1024 * 1024),
            instructions: 1048576,
            frames: 0,
        })
    }
    fn charge(&self, units: usize) -> Result<()> {
        let next = self.work.get().checked_sub(units as u64);
        self.work.set(next.unwrap_or(0));
        next.map(|_| ()).ok_or(105)
    }
    fn token(index: usize, generation: u64) -> i64 {
        (i64::MIN as u64 | generation << 10 | index as u64) as i64
    }
    fn identity(token: i64) -> Result<(usize, u64)> {
        if token >= 0 {
            return Err(106);
        }
        let raw = token as u64 & !(1u64 << 63);
        let generation = raw >> 10;
        if generation == 0 {
            return Err(106);
        }
        Ok(((raw & 1023) as usize, generation))
    }
    fn live(&self, token: i64) -> Result<&Control> {
        let (index, generation) = Self::identity(token)?;
        let slot = self.slots.get(index).ok_or(106)?;
        if generation != slot.generation {
            return Err(106);
        }
        slot.control.as_ref().ok_or(106)
    }
    fn authority(&self, token: i64) -> Result<&Control> {
        let control = self.live(token)?;
        if control.hidden {
            return Err(106);
        }
        Ok(control)
    }
    fn ancestor(&self, ancestor: i64, mut token: i64) -> Result<bool> {
        for _ in 0..=DEPTH {
            if ancestor == token {
                return Ok(true);
            }
            match self.live(token)?.parent {
                Some(parent) => token = parent,
                None => return Ok(false),
            }
        }
        Err(105)
    }
    fn access(&self, footprint: &Footprint, authority: Option<i64>, write: bool) -> Result<()> {
        self.charge((self.slots.len() + 1).checked_mul(DEPTH + 1).ok_or(105)?)?;
        if let Some(token) = authority {
            let control = self.live(token)?;
            if !control.footprint.contains(footprint) || (write && !control.exclusive) {
                return Err(106);
            }
        }
        for (index, slot) in self.slots.iter().enumerate() {
            if let Some(other) = slot.control
                && other.footprint.overlaps(footprint)
                && (write || other.exclusive)
            {
                let token = Self::token(index, slot.generation);
                if !authority.is_some_and(|a| self.ancestor(token, a).unwrap_or(false)) {
                    return Err(106);
                }
            }
        }
        Ok(())
    }
}
impl Heap {
    pub(crate) fn returned_tick(&mut self) -> Result<()> {
        if self.returned.is_none() {
            self.returned = Some(ReturnedViews::new()?);
        }
        let state = self.returned.as_mut().unwrap();
        state.instructions = state.instructions.checked_sub(1).ok_or(100)?;
        Ok(())
    }
    pub(crate) fn returned_enter(&mut self) -> Result<()> {
        self.returned_tick()?;
        let state = self.returned.as_mut().unwrap();
        if state.frames == 256 {
            return Err(101);
        }
        state.frames += 1;
        Ok(())
    }
    pub(crate) fn returned_leave(&mut self) -> Result<()> {
        let state = self.returned.as_mut().ok_or(106)?;
        state.frames = state.frames.checked_sub(1).ok_or(106)?;
        Ok(())
    }
    pub(super) fn returned_access(&self, token: i64, write: bool) -> Result<i64> {
        let (target, authority) = if token < 0 {
            let control = self.returned.as_ref().ok_or(106)?.authority(token)?;
            (control.target, Some(token))
        } else {
            (token, None)
        };
        if let Some(state) = &self.returned {
            let footprint = self.returned_footprint(target)?;
            state.access(&footprint, authority, write)?;
        }
        Ok(target)
    }
    pub(super) fn returned_record_target(&self, token: i64) -> Result<i64> {
        Ok(self.returned.as_ref().ok_or(106)?.authority(token)?.target)
    }
    pub(super) fn returned_lexical_access(&self, parent: i64, target: i64) -> Result<()> {
        let state = self.returned.as_ref().ok_or(106)?;
        state.live(parent)?;
        state.access(&self.returned_footprint(target)?, Some(parent), false)
    }
    pub(super) fn returned_check_path(&self, token: i64, path: &[u32], write: bool) -> Result<i64> {
        let target = if token < 0 {
            self.returned.as_ref().ok_or(106)?.authority(token)?.target
        } else {
            token
        };
        if let Some(state) = &self.returned {
            let mut footprint = self.returned_footprint(target)?;
            let end = footprint
                .len
                .checked_add(path.len())
                .filter(|n| *n <= DEPTH)
                .ok_or(105)?;
            footprint.path[footprint.len..end].copy_from_slice(path);
            footprint.len = end;
            state.access(&footprint, (token < 0).then_some(token), write)?;
        }
        Ok(target)
    }
    pub(crate) fn returned_borrow(&mut self, source: i64, target: i64, mode: u32) -> Result<i64> {
        if mode > 1 {
            return Err(106);
        }
        let actual = if target < 0 {
            self.returned.as_ref().ok_or(106)?.authority(target)?.target
        } else {
            target
        };
        let footprint = self.returned_footprint(actual)?;
        self.returned_initialized(actual)?;
        let parent = (source < 0).then_some(source);
        if let Some(parent) = parent {
            self.returned.as_ref().ok_or(106)?.authority(parent)?;
        }
        if let Some(mut token) = parent {
            let state = self.returned.as_ref().ok_or(106)?;
            for depth in 0..=DEPTH {
                match state.live(token)?.parent {
                    Some(next) if depth < DEPTH - 1 => token = next,
                    Some(_) => return Err(105),
                    None => break,
                }
            }
        }
        if source >= 0 && !self.returned_footprint(source)?.contains(&footprint) {
            return Err(106);
        }
        let lexical_views = self.live_octet_views();
        if self.returned.is_none() {
            self.returned = Some(ReturnedViews::new()?);
        }
        let state = self.returned.as_mut().unwrap();
        state.charge((state.slots.len() + 1).checked_mul(DEPTH + 1).ok_or(105)?)?;
        state.access(&footprint, parent, mode == 1)?;
        if state.active.checked_add(lexical_views).ok_or(105)? >= LIMIT {
            return Err(105);
        }
        let (index, generation) = match state.slots.iter().position(|s| s.control.is_none()) {
            Some(index) => (
                index,
                state.slots[index]
                    .generation
                    .checked_add(1)
                    .filter(|g| *g < (1u64 << 53))
                    .ok_or(105)?,
            ),
            None if state.slots.len() < LIMIT => (state.slots.len(), 1),
            None => return Err(105),
        };
        let slot = Slot {
            generation,
            control: Some(Control {
                target: actual,
                footprint,
                exclusive: mode == 1,
                parent,
                hidden: false,
            }),
        };
        if index == state.slots.len() {
            state.slots.push(slot);
        } else {
            state.slots[index] = slot;
        }
        state.active += 1;
        Ok(ReturnedViews::token(index, generation))
    }
    pub(crate) fn returned_move(&mut self, token: i64, mode: u32) -> Result<i64> {
        if mode > 1 {
            return Err(106);
        }
        if self.returned_has_octet_children(token) {
            return Err(106);
        }
        let state = self.returned.as_mut().ok_or(106)?;
        state.charge(state.slots.len() + 1)?;
        let mut control = *state.authority(token)?;
        if (mode == 1 && !control.exclusive)
            || state
                .slots
                .iter()
                .any(|s| s.control.is_some_and(|c| c.parent == Some(token)))
        {
            return Err(106);
        }
        let (index, _) = ReturnedViews::identity(token)?;
        let generation = state.slots[index]
            .generation
            .checked_add(1)
            .filter(|g| *g < (1u64 << 53))
            .ok_or(105)?;
        control.exclusive = mode == 1;
        state.slots[index] = Slot {
            generation,
            control: Some(control),
        };
        Ok(ReturnedViews::token(index, generation))
    }
    pub(crate) fn returned_end(&mut self, token: i64, conditional: bool) -> Result<()> {
        let lexical_child = self.returned_has_octet_children(token);
        let state = self.returned.as_mut().ok_or(106)?;
        state.charge(state.slots.len() + 1)?;
        let (index, generation) = ReturnedViews::identity(token)?;
        let slot = state.slots.get(index).ok_or(106)?;
        if generation != slot.generation || slot.control.is_none() {
            return if conditional && generation <= slot.generation {
                Ok(())
            } else {
                Err(106)
            };
        }
        if slot.control.as_ref().unwrap().hidden {
            return if conditional { Ok(()) } else { Err(106) };
        }
        if lexical_child {
            return Err(106);
        }
        if state
            .slots
            .iter()
            .any(|s| s.control.is_some_and(|c| c.parent == Some(token)))
        {
            return Err(106);
        }
        let parent = slot.control.as_ref().unwrap().parent;
        state.slots[index].control = None;
        state.active -= 1;
        self.returned_reap_parent(parent)?;
        Ok(())
    }
    pub(crate) fn returned_adopt(&mut self, token: i64) -> Result<()> {
        let lexical_child = self.returned_has_octet_children(token);
        let state = self.returned.as_mut().ok_or(106)?;
        state.charge(state.slots.len() + 1)?;
        state.authority(token)?;
        if !lexical_child
            && !state
                .slots
                .iter()
                .any(|s| s.control.is_some_and(|c| c.parent == Some(token)))
        {
            return Err(106);
        }
        let (index, _) = ReturnedViews::identity(token)?;
        state.slots[index].control.as_mut().unwrap().hidden = true;
        Ok(())
    }
    pub(super) fn returned_reap_parent(&mut self, mut parent: Option<i64>) -> Result<()> {
        for _ in 0..=DEPTH {
            let Some(token) = parent else {
                return Ok(());
            };
            if self.returned_has_octet_children(token) {
                return Ok(());
            }
            let state = self.returned.as_mut().ok_or(106)?;
            let control = state.live(token)?;
            if !control.hidden
                || state
                    .slots
                    .iter()
                    .any(|s| s.control.is_some_and(|c| c.parent == Some(token)))
            {
                return Ok(());
            }
            parent = control.parent;
            let (index, _) = ReturnedViews::identity(token)?;
            state.slots[index].control = None;
            state.active -= 1;
        }
        Err(105)
    }
    /// Authenticate all relationships before removing any transient or publishing results.
    /// Wire: input count, result count; inputs; each result: token,input ordinal,mode,step count,
    /// followed by two i64 cells per step: tag 0 and the record field ordinal.
    pub(crate) fn returned_handoff(&mut self, wire: &[i64]) -> Result<()> {
        if wire.len() > 262144 {
            return Err(106);
        }
        let input_count = usize::try_from(*wire.first().ok_or(106)?).map_err(|_| 106)?;
        let result_count = usize::try_from(*wire.get(1).ok_or(106)?).map_err(|_| 106)?;
        if input_count > 4096 || result_count > LIMIT {
            return Err(105);
        }
        let inputs = wire.get(2..2 + input_count).ok_or(106)?;
        for token in inputs.iter().copied().filter(|t| *t != 0) {
            let control = self.returned.as_ref().ok_or(106)?.authority(token)?;
            self.returned_initialized(control.target)?;
        }
        let state = self.returned.as_mut().ok_or(106)?;
        state.charge(
            wire.len()
                .checked_add(state.slots.len().checked_mul(DEPTH + 1).ok_or(105)?)
                .ok_or(105)?,
        )?;
        let mut retained = [false; LIMIT];
        let mut remove = [false; LIMIT];
        let mut parents = [None; LIMIT];
        for token in inputs.iter().copied().filter(|t| *t != 0) {
            state.live(token)?;
            let (index, _) = ReturnedViews::identity(token)?;
            if remove[index] {
                return Err(106);
            }
            remove[index] = true;
        }
        let mut at = 2 + input_count;
        for _ in 0..result_count {
            let row_end = at.checked_add(4).ok_or(106)?;
            let row = wire.get(at..row_end).ok_or(106)?;
            let ordinal = usize::try_from(row[1]).map_err(|_| 106)?;
            let mode = u32::try_from(row[2]).map_err(|_| 106)?;
            let count = usize::try_from(row[3]).map_err(|_| 106)?;
            if mode > 1 || count > DEPTH {
                return Err(106);
            }
            at = row_end;
            let cells = count.checked_mul(2).ok_or(106)?;
            let path_end = at.checked_add(cells).ok_or(106)?;
            let path = wire.get(at..path_end).ok_or(106)?;
            at = path_end;
            let input = *inputs.get(ordinal).ok_or(106)?;
            let origin = *state.authority(input)?;
            let result = *state.authority(row[0])?;
            let mut expected = origin.footprint;
            let end = expected
                .len
                .checked_add(count)
                .filter(|n| *n <= DEPTH)
                .ok_or(105)?;
            for (dest, step) in expected.path[expected.len..end]
                .iter_mut()
                .zip(path.as_chunks::<2>().0)
            {
                if step[0] != 0 {
                    return Err(106);
                }
                *dest = u32::try_from(step[1]).map_err(|_| 106)?;
            }
            expected.len = end;
            if result.footprint != expected
                || result.exclusive != (mode == 1)
                || !state.ancestor(input, row[0])?
            {
                return Err(106);
            }
            let (index, _) = ReturnedViews::identity(row[0])?;
            if retained[index] {
                return Err(106);
            }
            retained[index] = true;
            parents[index] = origin.parent;
            let mut ancestor = result.parent;
            for _ in 0..=DEPTH {
                let Some(token) = ancestor else {
                    break;
                };
                let (parent_index, _) = ReturnedViews::identity(token)?;
                remove[parent_index] = true;
                if token == input {
                    break;
                }
                ancestor = state.live(token)?.parent;
            }
        }
        if at != wire.len() {
            return Err(106);
        }
        for (index, slot) in state.slots.iter().enumerate() {
            if let Some(control) = slot.control {
                if retained[index] {
                    for (other_index, other) in state.slots.iter().enumerate() {
                        if other_index != index
                            && retained[other_index]
                            && other.control.is_some_and(|c| {
                                c.footprint.overlaps(&control.footprint)
                                    && (c.exclusive || control.exclusive)
                            })
                        {
                            return Err(106);
                        }
                    }
                } else if let Some(parent) = control.parent {
                    let (parent_index, _) = ReturnedViews::identity(parent)?;
                    if remove[parent_index] && !remove[index] {
                        return Err(106);
                    }
                }
            }
        }
        for slot in &self.slots {
            if let Some(super::Payload::View(view)) = &slot.values
                && let Some(parent) = view.retained_parent
            {
                let (index, _) = ReturnedViews::identity(parent)?;
                if remove[index] {
                    return Err(106);
                }
            }
        }
        // Infallible commit; descendants lose transient ancestors before ancestors retire.
        for (index, slot) in state.slots.iter_mut().enumerate() {
            if retained[index] {
                slot.control.as_mut().unwrap().parent = parents[index];
            }
        }
        for (index, slot) in state.slots.iter_mut().enumerate() {
            if remove[index] && !retained[index] && slot.control.take().is_some() {
                state.active -= 1;
            }
        }
        Ok(())
    }
    pub(super) fn returned_drain(&mut self) {
        if let Some(state) = &mut self.returned {
            while state.active != 0 {
                let leaf = state
                    .slots
                    .iter()
                    .enumerate()
                    .find_map(|(index, slot)| {
                        slot.control?;
                        let token = ReturnedViews::token(index, slot.generation);
                        (!state
                            .slots
                            .iter()
                            .any(|s| s.control.is_some_and(|c| c.parent == Some(token))))
                        .then_some(index)
                    })
                    .expect("authenticated returned-loan forest");
                state.slots[leaf].control = None;
                state.active -= 1;
            }
            state.frames = 0;
        }
    }
    pub(crate) fn live_returned_views(&self) -> usize {
        self.returned.as_ref().map_or(0, |s| s.active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn instruction_exhaustion_never_wraps_or_reopens_the_budget() {
        let mut heap = Heap::new().unwrap();
        heap.returned_tick().unwrap();
        heap.returned.as_mut().unwrap().instructions = 1;
        assert_eq!(heap.returned_tick(), Ok(()));
        assert_eq!(heap.returned_tick(), Err(100));
        assert_eq!(heap.returned_enter(), Err(100));
        assert_eq!(heap.returned_tick(), Err(100));
        assert_eq!(heap.returned.as_ref().unwrap().frames, 0);
    }
    #[test]
    fn frame_limit_failure_preserves_depth_and_balanced_unwind() {
        let mut heap = Heap::new().unwrap();
        assert_eq!(heap.returned_leave(), Err(106));
        for _ in 0..256 {
            heap.returned_enter().unwrap();
        }
        assert_eq!(heap.returned_enter(), Err(101));
        for _ in 0..256 {
            heap.returned_leave().unwrap();
        }
        assert_eq!(heap.returned_leave(), Err(106));
        assert_eq!(heap.returned_enter(), Ok(()));
        assert_eq!(heap.returned_leave(), Ok(()));
    }
    #[test]
    fn controls_are_affine_and_not_owner_tokens() {
        let mut heap = Heap::new().unwrap();
        let owner = heap.allocate(2).unwrap();
        heap.set(owner, 0, 17).unwrap();
        let view = heap.returned_borrow(owner, owner, 0).unwrap();
        assert!(view < 0 && owner > 0);
        assert_eq!(heap.get(view, 0).unwrap(), 17);
        assert_eq!(heap.set(view, 0, 3), Err(106));
        assert_eq!(heap.move_owner(owner), Err(106));
        assert_eq!(heap.drop_owner(view, false), Err(106));
        let moved = heap.returned_move(view, 0).unwrap();
        assert_ne!(view, moved);
        assert_eq!(heap.get(view, 0), Err(106));
        heap.returned_end(view, true).unwrap();
        assert_eq!(heap.get(moved, 0).unwrap(), 17);
        heap.returned_end(moved, false).unwrap();
        assert_eq!(heap.live_returned_views(), 0);
        heap.drop_owner(owner, false).unwrap();
        assert_eq!(heap.live_handles(), 0);
    }
    #[test]
    fn children_suspend_parent_and_cleanup_restores_permission() {
        let mut heap = Heap::new().unwrap();
        let owner = heap.allocate(1).unwrap();
        let parent = heap.returned_borrow(owner, owner, 1).unwrap();
        let child = heap.returned_borrow(parent, parent, 0).unwrap();
        assert_eq!(heap.returned_end(parent, false), Err(106));
        assert_eq!(heap.returned_move(parent, 0), Err(106));
        assert_eq!(heap.set(parent, 0, 7), Err(106));
        heap.returned_end(child, false).unwrap();
        heap.set(parent, 0, 7).unwrap();
        let shared = heap.returned_move(parent, 0).unwrap();
        assert_eq!(heap.set(shared, 0, 8), Err(106));
        heap.returned_end(shared, false).unwrap();
        assert_eq!(heap.get(owner, 0).unwrap(), 7);
    }
    #[test]
    fn batch_handoff_authenticates_before_atomic_replacement() {
        let mut heap = Heap::new().unwrap();
        let owner = heap.allocate(1).unwrap();
        let caller = heap.returned_borrow(owner, owner, 1).unwrap();
        let transient = heap.returned_borrow(caller, caller, 0).unwrap();
        let a = heap.returned_borrow(transient, transient, 0).unwrap();
        let b = heap.returned_borrow(transient, transient, 0).unwrap();
        let invalid = [1, 2, transient, a, 0, 0, 0, b, 0, 1, 0];
        assert_eq!(heap.returned_handoff(&invalid), Err(106));
        assert_eq!(heap.live_returned_views(), 4);
        let valid = [1, 2, transient, a, 0, 0, 0, b, 0, 0, 0];
        heap.returned_handoff(&valid).unwrap();
        assert_eq!(heap.live_returned_views(), 3);
        assert_eq!(heap.get(transient, 0), Err(106));
        heap.returned_end(a, false).unwrap();
        assert_eq!(heap.set(caller, 0, 9), Err(106));
        heap.returned_end(b, false).unwrap();
        heap.set(caller, 0, 9).unwrap();
        heap.returned_end(caller, false).unwrap();
        assert_eq!(heap.get(owner, 0).unwrap(), 9);
    }
    #[test]
    fn handoff_charges_wire_cells_and_rejects_oversized_transactions_atomically() {
        let mut heap = Heap::new().unwrap();
        let owner = heap.allocate(1).unwrap();
        heap.set(owner, 0, 7).unwrap();
        let input = heap.returned_borrow(owner, owner, 0).unwrap();
        let result = heap.returned_borrow(input, input, 0).unwrap();
        let wire = [1, 1, input, result, 0, 0, 0];
        let state = heap.returned.as_ref().unwrap();
        let before = state.work.get();
        let slot_work = state.slots.len() * (DEPTH + 1);
        let oversized = vec![0; 262145];
        assert_eq!(heap.returned_handoff(&oversized), Err(106));
        assert_eq!(heap.live_returned_views(), 2);
        assert_eq!(heap.returned.as_ref().unwrap().work.get(), before);
        heap.returned_handoff(&wire).unwrap();
        assert_eq!(
            before - heap.returned.as_ref().unwrap().work.get(),
            (wire.len() + slot_work) as u64
        );
        assert_eq!(heap.get(input, 0), Err(106));
        assert_eq!(heap.get(result, 0).unwrap(), 7);
        heap.returned_end(result, false).unwrap();
        assert_eq!(heap.get(owner, 0).unwrap(), 7);
        heap.drop_owner(owner, false).unwrap();
    }
    #[test]
    fn terminal_drain_ends_children_before_releasing_payloads() {
        let mut heap = Heap::new().unwrap();
        let owner = heap.allocate(2).unwrap();
        let parent = heap.returned_borrow(owner, owner, 1).unwrap();
        let _child = heap.returned_borrow(parent, parent, 0).unwrap();
        let mut releases = Vec::new();
        heap.drain_with(|bytes| releases.push(bytes));
        assert_eq!(releases, vec![16]);
        assert_eq!(heap.live_returned_views(), 0);
        assert_eq!(heap.live_handles(), 0);
        assert_eq!(heap.live_bytes(), 0);
    }
    #[test]
    fn immutable_octet_controls_reject_permission_escalation() {
        let mut heap = Heap::new().unwrap();
        let owner = heap
            .allocate_octets(super::super::OctetKind::Text, b"abc")
            .unwrap();
        let exclusive = heap.returned_borrow(owner, owner, 1).unwrap();
        assert_eq!(
            heap.octet_len(owner, super::super::OctetKind::Text),
            Err(106)
        );
        assert_eq!(
            heap.octet_len(exclusive, super::super::OctetKind::Text)
                .unwrap(),
            3
        );
        let view = heap.returned_move(exclusive, 0).unwrap();
        assert_eq!(
            heap.octet_len(view, super::super::OctetKind::Text).unwrap(),
            3
        );
        assert_eq!(heap.returned_move(view, 1), Err(106));
        assert_eq!(
            heap.octet_move(owner, super::super::OctetKind::Text),
            Err(106)
        );
        heap.returned_end(view, false).unwrap();
        heap.octet_drop(owner, super::super::OctetKind::Text, false)
            .unwrap();
    }
}

#[cfg(test)]
mod hidden_tests {
    use super::*;
    #[test]
    fn adoption_releases_only_after_last_child_and_never_restores_binding() {
        let mut heap = Heap::new().unwrap();
        let owner = heap.allocate(1).unwrap();
        let parent = heap.returned_borrow(owner, owner, 0).unwrap();
        let first = heap.returned_borrow(parent, parent, 0).unwrap();
        let second = heap.returned_borrow(parent, parent, 0).unwrap();
        heap.returned_adopt(parent).unwrap();
        assert_eq!(heap.length(parent), Err(106));
        heap.returned_end(parent, true).unwrap();
        heap.returned_end(first, false).unwrap();
        assert_eq!(heap.live_returned_views(), 2);
        assert_eq!(heap.length(second).unwrap(), 1);
        assert_eq!(heap.move_owner(owner), Err(106));
        heap.returned_end(second, false).unwrap();
        assert_eq!(heap.live_returned_views(), 0);
        assert_eq!(heap.length(parent), Err(106));
        heap.drop_owner(owner, false).unwrap();
    }
    #[test]
    fn lexical_range_child_retains_returned_whole_text_permission() {
        let mut heap = Heap::new().unwrap();
        let owner = heap
            .allocate_octets(super::super::OctetKind::Text, b"abcd")
            .unwrap();
        let whole = heap.returned_borrow(owner, owner, 0).unwrap();
        let range = heap
            .octet_view_begin(whole, super::super::OctetKind::Text, 1, 3)
            .unwrap();
        assert_eq!(
            heap.octet_len(range, super::super::OctetKind::Text)
                .unwrap(),
            2
        );
        assert_eq!(heap.returned_end(whole, false), Err(106));
        assert_eq!(heap.returned_move(whole, 0), Err(106));
        heap.octet_view_end(range).unwrap();
        heap.returned_end(whole, false).unwrap();
        heap.octet_drop(owner, super::super::OctetKind::Text, false)
            .unwrap();
        assert_eq!(heap.live_handles(), 0);
    }
}
