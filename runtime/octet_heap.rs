//! Draft typed payloads in the existing issuer; no new backend ABI is admitted.
use super::{Heap, Result, SLOT_BITS, Slot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum OctetKind {
    Text,
    Bytes,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Payload {
    Buffer(Vec<i64>),
    Text(String),
    Bytes(Vec<u8>),
    View(super::octet_views::OctetView),
}
impl Payload {
    pub(in super::super) fn family(&self) -> u32 {
        match self {
            Self::Buffer(_) => 6,
            Self::Text(_) => 7,
            Self::Bytes(_) => 8,
            Self::View(_) => 9,
        }
    }
    pub(in super::super) fn numeric(&self) -> Result<&Vec<i64>> {
        match self {
            Self::Buffer(v) => Ok(v),
            _ => Err(106),
        }
    }
    pub(in super::super) fn numeric_mut(&mut self) -> Result<&mut Vec<i64>> {
        match self {
            Self::Buffer(v) => Ok(v),
            _ => Err(106),
        }
    }
    pub(in super::super) fn byte_len(&self) -> usize {
        match self {
            Self::Buffer(v) => v.len() * 8,
            Self::Text(t) => t.len(),
            Self::Bytes(b) => b.len(),
            Self::View(_) => 0,
        }
    }
    pub(super) fn octets(&self, kind: OctetKind) -> Result<&[u8]> {
        match (self, kind) {
            (Self::Text(t), OctetKind::Text) => Ok(t.as_bytes()),
            (Self::Bytes(b), OctetKind::Bytes) => Ok(b),
            _ => Err(106),
        }
    }
    fn copy_range(&self, kind: OctetKind, start: usize, end: usize) -> Result<Self> {
        let bytes = self.octets(kind)?.get(start..end).ok_or(201)?;
        match self {
            Self::Text(text) => {
                let part = text.get(start..end).ok_or(203)?;
                let mut result = String::new();
                result.try_reserve_exact(part.len()).map_err(|_| 105)?;
                result.push_str(part);
                Ok(Self::Text(result))
            }
            Self::Bytes(_) => {
                let mut result = Vec::new();
                result.try_reserve_exact(bytes.len()).map_err(|_| 105)?;
                result.extend_from_slice(bytes);
                Ok(Self::Bytes(result))
            }
            Self::Buffer(_) | Self::View(_) => Err(106),
        }
    }
}
struct Reservation {
    index: usize,
    generation: i64,
    event: u64,
    total: usize,
    reused: bool,
}
impl Heap {
    fn validate_octet_utf8<'a>(&mut self, bytes: &'a [u8]) -> Result<&'a str> {
        match std::str::from_utf8(bytes) {
            Ok(text) => {
                self.octet_error_offset = None;
                Ok(text)
            }
            Err(error) => {
                self.octet_error_offset = Some(error.valid_up_to());
                Err(202)
            }
        }
    }
    pub(in super::super) fn octet_failure_offset(&self) -> Option<usize> {
        self.octet_error_offset
    }
    pub(super) fn charge_octets(&mut self, work: usize) -> Result<()> {
        let remaining = self
            .octet_work
            .checked_sub(u64::try_from(work).map_err(|_| 105)?);
        self.octet_work = remaining.unwrap_or(0);
        remaining.map(|_| ()).ok_or(204)
    }
    fn octet_slot(&self, handle: i64, kind: OctetKind) -> Result<usize> {
        let handle = self.returned_access(handle, false)?;
        let index = self.live(handle)?;
        self.slots[index].values.as_ref().ok_or(106)?.octets(kind)?;
        Ok(index)
    }
    fn reserve_octets(&self, kind: OctetKind, bytes: usize) -> Result<Reservation> {
        // Version-one partial descriptors have only numeric Buffer leaves.
        // A later reviewed descriptor contract must explicitly lift this gate.
        if self.partial.is_some() && !self.partial_allows_octets(kind) {
            return Err(106);
        }
        if self.handles == self.max_handles {
            return Err(105);
        }
        let total = self
            .bytes
            .checked_add(bytes)
            .filter(|n| {
                n.checked_add(self.live_returned_record_bytes())
                    .is_some_and(|n| n <= self.max_bytes)
            })
            .ok_or(105)?;
        if self.next_order == 0 {
            return Err(105);
        }
        let (index, generation, reused) = match self.free.last() {
            Some(&index) => (
                index,
                self.owner_generation(self.slots[index].generation)?,
                true,
            ),
            None if self.slots.len()
                < if self.views.is_some() {
                    super::MAX_HANDLES
                } else {
                    self.max_handles
                } =>
            {
                (self.slots.len(), 1, false)
            }
            None => return Err(105),
        };
        Ok(Reservation {
            index,
            generation,
            event: self.next_order,
            total,
            reused,
        })
    }
    fn commit_octets(&mut self, payload: Payload, r: Reservation) -> i64 {
        let slot = Slot {
            attachment: None,
            generation: r.generation,
            owner_order: r.event,
            values: Some(payload),
        };
        if r.reused {
            self.free.pop();
            self.slots[r.index] = slot;
        } else {
            self.slots.push(slot);
        }
        self.next_order = r.event.checked_add(1).unwrap_or(0);
        self.bytes = r.total;
        self.handles += 1;
        (r.generation << SLOT_BITS) | r.index as i64
    }
    pub(in super::super) fn allocate_octets(
        &mut self,
        kind: OctetKind,
        bytes: &[u8],
    ) -> Result<i64> {
        self.charge_octets(1)?;
        let reservation = self.reserve_octets(kind, bytes.len())?;
        let multiplier = if kind == OctetKind::Text { 2 } else { 1 };
        self.charge_octets(bytes.len().checked_mul(multiplier).ok_or(105)?)?;
        let payload = match kind {
            OctetKind::Text => {
                let text = self.validate_octet_utf8(bytes)?;
                let mut copy = String::new();
                copy.try_reserve_exact(text.len()).map_err(|_| 105)?;
                copy.push_str(text);
                Payload::Text(copy)
            }
            OctetKind::Bytes => {
                let mut copy = Vec::new();
                copy.try_reserve_exact(bytes.len()).map_err(|_| 105)?;
                copy.extend_from_slice(bytes);
                Payload::Bytes(copy)
            }
        };
        Ok(self.commit_octets(payload, reservation))
    }
    pub(in super::super) fn octet_len(&mut self, handle: i64, kind: OctetKind) -> Result<i64> {
        if self.returned.is_some() && self.is_octet_view(handle) {
            return self.view_len(handle, kind);
        }
        self.charge_octets(1)?;
        let index = self.octet_slot(handle, kind)?;
        Ok(self.slots[index]
            .values
            .as_ref()
            .ok_or(106)?
            .octets(kind)?
            .len() as i64)
    }
    pub(in super::super) fn octet_byte(
        &mut self,
        handle: i64,
        kind: OctetKind,
        at: i64,
    ) -> Result<i64> {
        if self.returned.is_some() && self.is_octet_view(handle) {
            return self.view_byte(handle, kind, at);
        }
        self.charge_octets(1)?;
        let index = self.octet_slot(handle, kind)?;
        let at = usize::try_from(at).map_err(|_| 201)?;
        Ok(i64::from(
            *self.slots[index]
                .values
                .as_ref()
                .ok_or(106)?
                .octets(kind)?
                .get(at)
                .ok_or(201)?,
        ))
    }
    pub(in super::super) fn octet_scalars(&mut self, handle: i64) -> Result<i64> {
        if self.returned.is_some() && self.is_octet_view(handle) {
            return self.view_scalars(handle);
        }
        self.charge_octets(1)?;
        let index = self.octet_slot(handle, OctetKind::Text)?;
        let len = self.slots[index].values.as_ref().ok_or(106)?.byte_len();
        self.charge_octets(len)?;
        match self.slots[index].values.as_ref().ok_or(106)? {
            Payload::Text(t) => Ok(t.chars().count() as i64),
            _ => Err(106),
        }
    }
    pub(in super::super) fn octet_scalar(&mut self, handle: i64, at: i64) -> Result<i64> {
        if self.returned.is_some() && self.is_octet_view(handle) {
            return self.view_scalar(handle, at);
        }
        self.charge_octets(1)?;
        let at = usize::try_from(at).map_err(|_| 201)?;
        let index = self.octet_slot(handle, OctetKind::Text)?;
        let length = self.slots[index].values.as_ref().ok_or(106)?.byte_len();
        self.charge_octets(length)?;
        match self.slots[index].values.as_ref().ok_or(106)? {
            Payload::Text(t) => t
                .chars()
                .nth(at)
                .map(|c| i64::from(u32::from(c)))
                .ok_or(201),
            _ => Err(106),
        }
    }
    pub(in super::super) fn octet_copy(
        &mut self,
        handle: i64,
        kind: OctetKind,
        start: i64,
        end: i64,
    ) -> Result<i64> {
        if self.returned.is_some() && self.is_octet_view(handle) {
            return self.view_copy(handle, kind, start, end);
        }
        self.charge_octets(1)?;
        let index = self.octet_slot(handle, kind)?;
        let start = usize::try_from(start).map_err(|_| 201)?;
        let end = usize::try_from(end).map_err(|_| 201)?;
        let data = self.slots[index].values.as_ref().ok_or(106)?;
        let length = end
            .checked_sub(start)
            .filter(|_| end <= data.byte_len())
            .ok_or(201)?;
        if let Payload::Text(t) = data {
            t.get(start..end).ok_or(203)?;
        }
        let reservation = self.reserve_octets(kind, length)?;
        self.charge_octets(length)?;
        let payload = self.slots[index]
            .values
            .as_ref()
            .ok_or(106)?
            .copy_range(kind, start, end)?;
        Ok(self.commit_octets(payload, reservation))
    }
    pub(in super::super) fn octet_move(&mut self, handle: i64, kind: OctetKind) -> Result<i64> {
        self.charge_octets(1)?;
        let index = self.octet_slot(handle, kind)?;
        self.standalone(index)?;
        let generation = self.owner_generation(self.slots[index].generation)?;
        let event = self.ownership_order()?;
        self.slots[index].generation = generation;
        self.slots[index].owner_order = event;
        Ok((generation << SLOT_BITS) | index as i64)
    }
    /// Shared source admission uses the existing heap and lexical-view issuer,
    /// without registering either an old partial or returned-value ABI.
    pub(in super::super) fn shared_enable_octet_views(&mut self) -> Result<()> {
        if self.views.is_some() {
            Ok(())
        } else {
            self.enable_octet_views(1024)
        }
    }
    /// Ownership validation without charging work or changing the token.
    pub(in super::super) fn shared_octet_validate(
        &self,
        handle: i64,
        kind: OctetKind,
    ) -> Result<()> {
        let index = self.octet_slot(handle, kind)?;
        self.standalone(index)
    }
    pub(in super::super) fn octet_drop(
        &mut self,
        handle: i64,
        kind: OctetKind,
        conditional: bool,
    ) -> Result<()> {
        // Cleanup does not consume scan work; it remains valid after exhaustion.
        let (index, generation) = Self::identity(handle)?;
        let slot = self.slots.get(index).ok_or(106)?;
        if generation != slot.generation || slot.values.is_none() {
            return if conditional && generation <= slot.generation {
                Ok(())
            } else {
                Err(106)
            };
        }
        self.octet_slot(handle, kind)?;
        self.standalone(index)?;
        let payload = self.slots[index].values.take().ok_or(106)?;
        let bytes = payload.byte_len();
        self.bytes -= bytes;
        self.handles -= 1;
        self.free.push(index);
        drop(payload);
        self.observe_release(bytes);
        Ok(())
    }
    pub(in super::super) fn octet_convert(&mut self, handle: i64, kind: OctetKind) -> Result<i64> {
        self.charge_octets(1)?;
        let target = if kind == OctetKind::Text {
            OctetKind::Bytes
        } else {
            OctetKind::Text
        };
        if self.partial.is_some() && !self.partial_allows_octets(target) {
            return Err(106);
        }
        let index = self.octet_slot(handle, kind)?;
        self.standalone(index)?;
        let data = self.slots[index].values.as_ref().ok_or(106)?;
        let length = data.byte_len();
        self.charge_octets(if kind == OctetKind::Bytes {
            length.checked_mul(2).ok_or(105)?
        } else {
            0
        })?;
        if kind == OctetKind::Bytes {
            let validation =
                std::str::from_utf8(self.slots[index].values.as_ref().ok_or(106)?.octets(kind)?)
                    .map(|_| ())
                    .map_err(|error| error.valid_up_to());
            match validation {
                Ok(()) => self.octet_error_offset = None,
                Err(offset) => {
                    self.octet_error_offset = Some(offset);
                    return Err(202);
                }
            }
        }
        let data = self.slots[index].values.take().ok_or(106)?;
        self.slots[index].values = Some(match data {
            Payload::Text(t) => Payload::Bytes(t.into_bytes()),
            Payload::Bytes(b) => Payload::Text(
                String::from_utf8(b).expect("immutable bytes validated before commit"),
            ),
            Payload::Buffer(_) | Payload::View(_) => {
                unreachable!("exact family checked before commit")
            }
        });
        Ok(handle)
    }
    pub(in super::super) fn octet_print(
        &mut self,
        handle: i64,
        writer: impl FnOnce(&[u8]) -> Result<()>,
    ) -> Result<()> {
        if self.returned.is_some() && self.is_octet_view(handle) {
            return self.view_print(handle, writer);
        }
        self.charge_octets(1)?;
        let index = self.octet_slot(handle, OctetKind::Text)?;
        let length = self.slots[index].values.as_ref().ok_or(106)?.byte_len();
        self.charge_octets(length)?;
        writer(
            self.slots[index]
                .values
                .as_ref()
                .ok_or(106)?
                .octets(OctetKind::Text)?,
        )
    }
}
