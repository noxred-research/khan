//! Lexical immutable extents in the existing generation/slot issuer.
use super::{Heap, MAX_HANDLES, OctetKind, Payload, Result, SLOT_BITS, Slot};
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OctetView {
    origin: i64,
    parent: Option<i64>,
    pub(super) retained_parent: Option<i64>,
    start: usize,
    end: usize,
    kind: OctetKind,
    children: usize,
}
pub(super) struct ViewState {
    limit: usize,
    active: usize,
    loans: Vec<usize>,
    frames: usize,
}
impl Heap {
    pub(super) fn is_octet_view(&self, token: i64) -> bool {
        self.view_slot(token).is_ok()
    }
    pub(in super::super) fn live_octet_views(&self) -> usize {
        self.views.as_ref().map_or(0, |s| s.active)
    }
    pub(super) fn returned_has_octet_children(&self, token: i64) -> bool {
        self.slots.iter().any(|slot| matches!(&slot.values, Some(Payload::View(v)) if v.retained_parent == Some(token)))
    }
    pub(in super::super) fn enable_octet_views(&mut self, limit: usize) -> Result<()> {
        if limit == 0 || limit > 1024 || self.views.is_some() {
            return Err(106);
        }
        let mut loans = Vec::new();
        loans.try_reserve_exact(MAX_HANDLES).map_err(|_| 105)?;
        loans.resize(MAX_HANDLES, 0);
        self.slots
            .try_reserve_exact(MAX_HANDLES - self.slots.len())
            .map_err(|_| 105)?;
        self.free
            .try_reserve_exact(MAX_HANDLES - self.free.len())
            .map_err(|_| 105)?;
        self.views = Some(ViewState {
            limit,
            active: 0,
            loans,
            frames: 0,
        });
        Ok(())
    }
    pub(super) fn octet_origin_is_borrowed(&self, index: usize) -> bool {
        self.views.as_ref().is_some_and(|v| v.loans[index] != 0)
    }
    fn view_slot(&self, token: i64) -> Result<usize> {
        self.views.as_ref().ok_or(106)?;
        let (index, generation) = Self::identity(token)?;
        let slot = self.slots.get(index).ok_or(106)?;
        if slot.generation != generation || !matches!(slot.values, Some(Payload::View(_))) {
            return Err(106);
        }
        Ok(index)
    }
    fn view_extent(&self, token: i64, kind: OctetKind) -> Result<(usize, usize, usize)> {
        self.views.as_ref().ok_or(106)?;
        let token = if self.is_octet_view(token) {
            token
        } else {
            self.returned_access(token, false)?
        };
        let (index, generation) = Self::identity(token)?;
        let slot = self.slots.get(index).ok_or(106)?;
        if slot.generation != generation {
            return Err(106);
        }
        match slot.values.as_ref().ok_or(106)? {
            Payload::View(view) => {
                if view.kind != kind {
                    return Err(106);
                }
                let root = self.live(view.origin)?;
                if let Some(parent) = view.retained_parent {
                    self.returned_lexical_access(parent, view.origin)?;
                }
                self.slots[root].values.as_ref().ok_or(106)?.octets(kind)?;
                Ok((root, view.start, view.end))
            }
            payload => {
                self.live(token)?;
                Ok((index, 0, payload.octets(kind)?.len()))
            }
        }
    }
    pub(in super::super) fn octet_view_begin(
        &mut self,
        token: i64,
        kind: OctetKind,
        start: i64,
        end: i64,
    ) -> Result<i64> {
        self.charge_octets(1)?;
        if self.views.is_none() {
            // Only an admitted returned-loan invocation composes these APIs.
            // Old octet issuers still require explicit lexical-view admission.
            if self.returned.is_none() {
                return Err(106);
            }
            self.enable_octet_views(1024)?;
        }
        let (root, base, limit) = self.view_extent(token, kind)?;
        let start = usize::try_from(start).map_err(|_| 201)?;
        let end = usize::try_from(end).map_err(|_| 201)?;
        if start > end || end > limit - base {
            return Err(201);
        }
        let start = base.checked_add(start).ok_or(201)?;
        let end = base.checked_add(end).ok_or(201)?;
        if let Some(Payload::Text(text)) = &self.slots[root].values
            && text.get(start..end).is_none()
        {
            return Err(203);
        }
        let state = self.views.as_ref().ok_or(106)?;
        if state
            .active
            .checked_add(self.live_returned_views())
            .ok_or(105)?
            >= state.limit
        {
            return Err(105);
        }
        if state.active >= state.limit {
            return Err(105);
        }
        let (index, generation, reused) = if let Some(&index) = self.free.last() {
            (
                index,
                self.owner_generation(self.slots[index].generation)?,
                true,
            )
        } else if self.slots.len() < MAX_HANDLES {
            (self.slots.len(), 1, false)
        } else {
            return Err(105);
        };
        let (parent, origin) = match self.view_slot(token) {
            Ok(i) => {
                let Some(Payload::View(v)) = &self.slots[i].values else {
                    unreachable!()
                };
                (Some(token), v.origin)
            }
            Err(_) => (None, self.returned_access(token, false)?),
        };
        let slot = Slot {
            attachment: None,
            generation,
            owner_order: 0,
            values: Some(Payload::View(OctetView {
                origin,
                parent,
                retained_parent: (token < 0).then_some(token),
                start,
                end,
                kind,
                children: 0,
            })),
        };
        if reused {
            self.free.pop();
            self.slots[index] = slot;
        } else {
            self.slots.push(slot);
        }
        let state = self.views.as_mut().unwrap();
        state.active += 1;
        state.loans[root] += 1;
        if let Some(parent) = parent {
            let (i, _) = Self::identity(parent)?;
            let Some(Payload::View(v)) = &mut self.slots[i].values else {
                unreachable!()
            };
            v.children += 1;
        }
        Ok((generation << SLOT_BITS) | index as i64)
    }
    pub(in super::super) fn octet_view_end(&mut self, token: i64) -> Result<()> {
        let index = self.view_slot(token)?;
        let Some(Payload::View(v)) = &self.slots[index].values else {
            unreachable!()
        };
        if v.children != 0 {
            return Err(106);
        }
        let root = self.live(v.origin)?;
        let parent = v.parent;
        let retained_parent = v.retained_parent;
        let parent_index = if let Some(parent) = parent {
            Some(self.view_slot(parent)?)
        } else {
            None
        };
        if let Some(i) = parent_index {
            let Some(Payload::View(v)) = &mut self.slots[i].values else {
                unreachable!()
            };
            v.children -= 1;
        }
        self.slots[index].values = None;
        self.free.push(index);
        let state = self.views.as_mut().unwrap();
        state.active -= 1;
        state.loans[root] -= 1;
        self.returned_reap_parent(retained_parent)?;
        Ok(())
    }
    pub(in super::super) fn view_len(&mut self, token: i64, kind: OctetKind) -> Result<i64> {
        self.charge_octets(1)?;
        let (_, a, b) = self.view_extent(token, kind)?;
        Ok((b - a) as i64)
    }
    pub(in super::super) fn view_scalars(&mut self, token: i64) -> Result<i64> {
        self.charge_octets(1)?;
        let (root, a, b) = self.view_extent(token, OctetKind::Text)?;
        self.charge_octets(b - a)?;
        let Some(Payload::Text(text)) = &self.slots[root].values else {
            return Err(106);
        };
        Ok(text.get(a..b).ok_or(203)?.chars().count() as i64)
    }
    pub(in super::super) fn view_byte(
        &mut self,
        token: i64,
        kind: OctetKind,
        at: i64,
    ) -> Result<i64> {
        self.charge_octets(1)?;
        let (root, a, b) = self.view_extent(token, kind)?;
        let at = usize::try_from(at).map_err(|_| 201)?;
        if at >= b - a {
            return Err(201);
        }
        Ok(self.slots[root].values.as_ref().ok_or(106)?.octets(kind)?[a + at] as i64)
    }
    pub(in super::super) fn view_scalar(&mut self, token: i64, at: i64) -> Result<i64> {
        self.charge_octets(1)?;
        let (root, a, b) = self.view_extent(token, OctetKind::Text)?;
        self.charge_octets(b - a)?;
        let at = usize::try_from(at).map_err(|_| 201)?;
        let Some(Payload::Text(text)) = &self.slots[root].values else {
            return Err(106);
        };
        text.get(a..b)
            .ok_or(203)?
            .chars()
            .nth(at)
            .map(|c| c as u32 as i64)
            .ok_or(201)
    }
    pub(in super::super) fn view_copy(
        &mut self,
        token: i64,
        kind: OctetKind,
        start: i64,
        end: i64,
    ) -> Result<i64> {
        let (root, a, b) = self.view_extent(token, kind)?;
        let start = usize::try_from(start).map_err(|_| 201)?;
        let end = usize::try_from(end).map_err(|_| 201)?;
        if start > end || end > b - a {
            return Err(201);
        }
        let origin = (self.slots[root].generation << SLOT_BITS) | root as i64;
        self.octet_copy(origin, kind, (a + start) as i64, (a + end) as i64)
    }
    pub(in super::super) fn view_print(
        &mut self,
        token: i64,
        writer: impl FnOnce(&[u8]) -> Result<()>,
    ) -> Result<()> {
        self.charge_octets(1)?;
        let (root, a, b) = self.view_extent(token, OctetKind::Text)?;
        self.charge_octets(b - a)?;
        writer(
            &self.slots[root]
                .values
                .as_ref()
                .ok_or(106)?
                .octets(OctetKind::Text)?[a..b],
        )
    }
    pub(in super::super) fn views_tick(&mut self) -> Result<()> {
        self.views.as_ref().ok_or(106)?;
        self.charge_octets(1)
    }
    pub(in super::super) fn views_enter(&mut self) -> Result<()> {
        let state = self.views.as_mut().ok_or(106)?;
        if state.frames >= 128 {
            return Err(101);
        }
        state.frames += 1;
        Ok(())
    }
    pub(in super::super) fn views_leave(&mut self) -> Result<()> {
        let state = self.views.as_mut().ok_or(106)?;
        state.frames = state.frames.checked_sub(1).ok_or(106)?;
        Ok(())
    }
    pub(super) fn drain_octet_views(&mut self) {
        while self.views.as_ref().is_some_and(|s| s.active != 0) {
            let candidate = self
                .slots
                .iter()
                .enumerate()
                .find_map(|(i, s)| match &s.values {
                    Some(Payload::View(v)) if v.children == 0 => {
                        Some((s.generation << SLOT_BITS) | i as i64)
                    }
                    _ => None,
                });
            let Some(token) = candidate else {
                unreachable!("validated lexical view tree")
            };
            self.octet_view_end(token)
                .expect("validated lexical view origin");
        }
    }
}
