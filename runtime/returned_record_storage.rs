//! Authoritative record payloads for returned-loans-records-v1. Payload snapshots
//! never grant ownership or loan authority; the existing issuer authenticates both.
use super::{
    BAD, Descriptor, Heap, LIMIT, MAX_CALL_WORK, MAX_DEPTH, MAX_ROOTS, Result, SLOT_BITS,
    WorkBudget, charge_work, root_identity, root_token, vec_with,
};
const MAX_STORAGE: usize = 16 * 1024 * 1024;
struct Shape {
    bytes: usize,
    alignment: usize,
    fields: Vec<usize>,
}
struct Cell {
    bytes: Vec<u8>,
    row: u32,
    initialized: bool,
}
struct Pending {
    index: usize,
    authority: i64,
    row: u32,
    path: [u32; MAX_DEPTH],
    len: usize,
}
struct Write {
    index: usize,
    offset: usize,
    bytes: usize,
}
pub(super) struct RecordStorage {
    shapes: Vec<Shape>,
    cells: Vec<Cell>,
    allocated: usize,
    pending: Option<Pending>,
}
fn align(value: usize, alignment: usize) -> Result<usize> {
    value
        .checked_add(alignment - 1)
        .map(|v| v & !(alignment - 1))
        .ok_or(LIMIT)
}
impl RecordStorage {
    pub(super) fn new(d: &Descriptor) -> Result<Self> {
        let geometry = d
            .types
            .len()
            .checked_mul(std::mem::size_of::<Shape>())
            .and_then(|n| n.checked_add(MAX_ROOTS * std::mem::size_of::<Cell>()))
            .and_then(|n| n.checked_add(d.edges.len() * std::mem::size_of::<usize>()))
            .and_then(|n| n.checked_add(d.types.len() + std::mem::size_of::<Pending>()))
            .ok_or(LIMIT)?;
        if geometry > super::MAX_METADATA {
            return Err(LIMIT);
        }
        let mut shapes = vec_with(d.types.len())?;
        for _ in &d.types {
            shapes.push(Shape {
                bytes: 0,
                alignment: 1,
                fields: Vec::new(),
            });
        }
        let mut done = vec_with(d.types.len())?;
        done.resize(d.types.len(), false);
        fn layout(
            row: usize,
            d: &Descriptor,
            shapes: &mut [Shape],
            done: &mut [bool],
            depth: usize,
        ) -> Result<()> {
            if depth > MAX_DEPTH {
                return Err(LIMIT);
            }
            if done[row] {
                return Ok(());
            }
            charge_work(1)?;
            let t = &d.types[row];
            if t.kind != 1 {
                let (bytes, alignment) = if t.kind >= 2 || matches!(t.primitive, 1 | 5 | 6) {
                    (8, 8)
                } else if matches!(t.primitive, 2 | 4) {
                    (4, 4)
                } else if t.primitive == 3 {
                    (1, 1)
                } else {
                    return Err(BAD);
                };
                shapes[row].bytes = bytes;
                shapes[row].alignment = alignment;
            } else {
                let mut offsets = vec_with(t.count)?;
                let mut bytes = 0usize;
                let mut alignment = 1usize;
                for child in &d.edges[t.first..t.first + t.count] {
                    layout(*child as usize, d, shapes, done, depth + 1)?;
                    let shape = &shapes[*child as usize];
                    alignment = alignment.max(shape.alignment);
                    bytes = align(bytes, shape.alignment)?;
                    offsets.push(bytes + if t.owned { 16 } else { 0 });
                    bytes = bytes
                        .checked_add(shape.bytes)
                        .filter(|n| *n <= MAX_STORAGE)
                        .ok_or(LIMIT)?;
                }
                bytes = align(bytes, alignment)?;
                if t.owned {
                    bytes = align(bytes.checked_add(16).ok_or(LIMIT)?, alignment.max(8))?;
                    alignment = alignment.max(8);
                }
                shapes[row] = Shape {
                    bytes,
                    alignment,
                    fields: offsets,
                };
            }
            done[row] = true;
            Ok(())
        }
        for row in 0..d.types.len() {
            layout(row, d, &mut shapes, &mut done, 0)?;
        }
        Ok(Self {
            shapes,
            cells: vec_with(MAX_ROOTS)?,
            allocated: 0,
            pending: None,
        })
    }
    fn reserve(&mut self, index: usize, row: u32) -> Result<()> {
        if index >= MAX_ROOTS {
            return Err(LIMIT);
        }
        while self.cells.len() <= index {
            self.cells.push(Cell {
                bytes: Vec::new(),
                row,
                initialized: false,
            });
        }
        let size = self.shapes.get(row as usize).ok_or(BAD)?.bytes;
        let cell = &mut self.cells[index];
        let additional = size.saturating_sub(cell.bytes.capacity());
        if self
            .allocated
            .checked_add(additional)
            .filter(|n| *n <= MAX_STORAGE)
            .is_none()
        {
            return Err(LIMIT);
        }
        let previous = cell.bytes.capacity();
        if size > previous {
            cell.bytes
                .try_reserve_exact(size.saturating_sub(cell.bytes.len()))
                .map_err(|_| LIMIT)?;
        }
        self.allocated = self
            .allocated
            .checked_add(cell.bytes.capacity() - previous)
            .ok_or(LIMIT)?;
        if self.allocated > MAX_STORAGE {
            return Err(LIMIT);
        }
        cell.bytes.resize(size, 0);
        cell.row = row;
        cell.initialized = false;
        Ok(())
    }
    pub(super) fn publication(&mut self, index: usize, authority: i64, row: u32, path: &[u32]) {
        let mut selected = [0; MAX_DEPTH];
        selected[..path.len()].copy_from_slice(path);
        self.pending = Some(Pending {
            index,
            authority,
            row,
            path: selected,
            len: path.len(),
        });
    }
    pub(super) fn retire(&mut self, index: usize) {
        if self.pending.as_ref().is_some_and(|p| p.index == index) {
            self.pending = None;
        }
        if let Some(cell) = self.cells.get_mut(index) {
            cell.bytes.clear();
            cell.initialized = false;
        }
    }
    pub(super) fn drain(&mut self) {
        for cell in &mut self.cells {
            cell.bytes.clear();
            cell.initialized = false;
        }
        self.pending = None;
    }
    pub(super) fn live_bytes(&self) -> usize {
        self.cells
            .iter()
            .filter(|c| c.initialized)
            .map(|c| c.bytes.len())
            .sum()
    }
    pub(super) fn reserved(&self, index: usize, row: u32) -> bool {
        self.cells.get(index).is_some_and(|cell| {
            cell.row == row && cell.bytes.len() == self.shapes[row as usize].bytes
        })
    }
}
fn q(bytes: &[u8], at: usize) -> Result<i64> {
    Ok(i64::from_le_bytes(
        bytes
            .get(at..at + 8)
            .ok_or(BAD)?
            .try_into()
            .map_err(|_| BAD)?,
    ))
}
fn w(bytes: &mut [u8], at: usize, value: i64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}
fn member(heap: &Heap, root: usize, field: u32, row: u32) -> Result<(usize, i64)> {
    let p = heap.partial.as_ref().ok_or(BAD)?;
    let family = p.descriptor.kind(row)?;
    if family == 2 {
        charge_work(p.owners.roots.len())?;
        let mut found = None;
        for (index, child) in p.owners.roots.iter().enumerate() {
            if child.live
                && child
                    .parent
                    .is_some_and(|a| a.index() == root && a.field == field)
            {
                if found.is_some() || child.descriptor != row {
                    return Err(BAD);
                }
                found = Some((index, root_token(index, child.generation)));
            }
        }
        found.ok_or(BAD)
    } else if family == 1 {
        charge_work(heap.slots.len())?;
        let mut found = None;
        for (index, slot) in heap.slots.iter().enumerate() {
            if slot.values.is_some()
                && slot
                    .attachment
                    .is_some_and(|a| a.index() == root && a.field == field)
            {
                if found.is_some()
                    || p.descriptor.leaf_family(row)? != slot.values.as_ref().map(|v| v.family())
                {
                    return Err(BAD);
                }
                found = Some((index, (slot.generation << SLOT_BITS) | index as i64));
            }
        }
        found.ok_or(BAD)
    } else {
        Err(BAD)
    }
}
fn present(heap: &Heap, root: usize, field: u32) -> Result<bool> {
    let p = heap.partial.as_ref().ok_or(BAD)?;
    let root = &p.owners.roots[root];
    for fact in &root.facts {
        if !fact.present && [field].starts_with(&fact.path) {
            return Ok(false);
        }
    }
    Ok(true)
}
fn refresh(heap: &Heap, index: usize, bytes: &mut [u8], depth: usize) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(LIMIT);
    }
    let p = heap.partial.as_ref().ok_or(BAD)?;
    let records = p.records.as_ref().ok_or(BAD)?;
    let root = p.owners.roots.get(index).ok_or(BAD)?;
    let cell = records.cells.get(index).ok_or(BAD)?;
    let row = root.descriptor;
    if !root.live
        || !cell.initialized
        || cell.row != row
        || bytes.len() != records.shapes[row as usize].bytes
    {
        return Err(BAD);
    }
    charge_work(bytes.len())?;
    bytes.copy_from_slice(&cell.bytes);
    w(bytes, 0, root_token(index, root.generation));
    w(bytes, 8, root.revision as i64);
    let t = p.descriptor.ty(row)?;
    for field in 0..t.count {
        let child = p.descriptor.child(row, field as u32)?;
        let kind = p.descriptor.kind(child)?;
        if kind == 0 {
            continue;
        }
        let at = records.shapes[row as usize].fields[field];
        let length = records.shapes[child as usize].bytes;
        if !present(heap, index, field as u32)? {
            bytes[at..at + length].fill(0);
            continue;
        }
        let (slot, token) = member(heap, index, field as u32, child)?;
        if kind == 2 {
            refresh(heap, slot, &mut bytes[at..at + length], depth + 1)?;
        } else {
            w(bytes, at, token);
        }
    }
    Ok(())
}
fn validate(
    heap: &Heap,
    index: usize,
    row: u32,
    bytes: &[u8],
    offset: usize,
    plan: &mut Vec<Write>,
    depth: usize,
) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(LIMIT);
    }
    let p = heap.partial.as_ref().ok_or(BAD)?;
    let records = p.records.as_ref().ok_or(BAD)?;
    let root = p.owners.roots.get(index).ok_or(BAD)?;
    if !root.live
        || root.descriptor != row
        || bytes.len() != records.shapes[row as usize].bytes
        || q(bytes, 0)? != root_token(index, root.generation)
        || q(bytes, 8)? as u64 != root.revision
    {
        return Err(BAD);
    }
    if !records.reserved(index, row) || plan.len() == MAX_ROOTS {
        return Err(BAD);
    }
    plan.push(Write {
        index,
        offset,
        bytes: bytes.len(),
    });
    charge_work(bytes.len())?;
    let t = p.descriptor.ty(row)?;
    for field in 0..t.count {
        let child = p.descriptor.child(row, field as u32)?;
        let kind = p.descriptor.kind(child)?;
        if kind == 0 {
            continue;
        }
        let at = records.shapes[row as usize].fields[field];
        let length = records.shapes[child as usize].bytes;
        if !present(heap, index, field as u32)? {
            if bytes[at..at + length].iter().any(|byte| *byte != 0) {
                return Err(BAD);
            }
            continue;
        }
        let (slot, token) = member(heap, index, field as u32, child)?;
        if kind == 2 {
            validate(
                heap,
                slot,
                child,
                &bytes[at..at + length],
                offset + at,
                plan,
                depth + 1,
            )?;
        } else if q(bytes, at)? != token {
            return Err(BAD);
        }
    }
    Ok(())
}
fn compare_copy(
    heap: &Heap,
    root: usize,
    row: u32,
    bytes: &[u8],
    old: &[u8],
    scope: Option<&[u32]>,
    depth: usize,
) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(LIMIT);
    }
    if scope.is_some_and(|path| path.is_empty()) {
        return Ok(());
    }
    let p = heap.partial.as_ref().ok_or(BAD)?;
    let records = p.records.as_ref().ok_or(BAD)?;
    let t = p.descriptor.ty(row)?;
    if t.kind != 1 {
        if p.descriptor.kind(row)? != 0 {
            return Ok(());
        }
        let equal = if t.primitive == 3 {
            bytes[0] & 1 == old[0] & 1
        } else {
            bytes == old
        };
        return if equal { Ok(()) } else { Err(BAD) };
    }
    for field in 0..t.count {
        let child = p.descriptor.child(row, field as u32)?;
        let at = records.shapes[row as usize].fields[field];
        let length = records.shapes[child as usize].bytes;
        let selected = scope
            .filter(|path| path.first() == Some(&(field as u32)))
            .map(|path| &path[1..]);
        if selected.is_some_and(|path| path.is_empty()) {
            continue;
        }
        let next = &bytes[at..at + length];
        if p.descriptor.kind(child)? == 2 {
            if !present(heap, root, field as u32)? {
                continue;
            }
            let (index, _) = member(heap, root, field as u32, child)?;
            let cell = records.cells.get(index).ok_or(BAD)?;
            if !cell.initialized {
                return Err(BAD);
            }
            compare_copy(heap, index, child, next, &cell.bytes, selected, depth + 1)?;
        } else if p.descriptor.kind(child)? == 0 {
            compare_copy(
                heap,
                root,
                child,
                next,
                &old[at..at + length],
                selected,
                depth + 1,
            )?;
        }
    }
    Ok(())
}
impl Heap {
    pub(crate) fn partial_register_returned(&mut self, wire: &[u8]) -> Result<i64> {
        if let Some(p) = &self.partial {
            return if p.records.is_some() && p.descriptor.wire == wire {
                Ok(1)
            } else {
                Err(BAD)
            };
        }
        self.partial_register(wire)?;
        let budget = WorkBudget::new(self.ownership_work.min(MAX_CALL_WORK as u64) as usize)?;
        let result = {
            let p = self.partial.as_ref().ok_or(BAD)?;
            if p.descriptor.version != 2 {
                Err(BAD)
            } else {
                RecordStorage::new(&p.descriptor)
            }
        };
        self.ownership_work -= budget.consumed() as u64;
        drop(budget);
        match result {
            Ok(records) => {
                self.partial.as_mut().unwrap().records = Some(records);
                Ok(1)
            }
            Err(error) => {
                self.partial = None;
                Err(error)
            }
        }
    }
    pub(crate) fn returned_record_reserve(&mut self, row: u32) -> Result<()> {
        let budget = WorkBudget::new(self.ownership_work.min(MAX_CALL_WORK as u64) as usize)?;
        let result = self.returned_record_reserve_inner(row);
        self.ownership_work -= budget.consumed() as u64;
        drop(budget);
        result
    }
    fn returned_record_reserve_inner(&mut self, row: u32) -> Result<()> {
        let live = self.live_returned_record_bytes();
        let p = self.partial.as_ref().ok_or(BAD)?;
        let size = p
            .records
            .as_ref()
            .ok_or(BAD)?
            .shapes
            .get(row as usize)
            .ok_or(BAD)?
            .bytes;
        charge_work(size)?;
        if self
            .bytes
            .checked_add(live)
            .and_then(|n| n.checked_add(size))
            .filter(|n| *n <= self.max_bytes)
            .is_none()
        {
            return Err(LIMIT);
        }
        let p = self.partial.as_mut().ok_or(BAD)?;
        if p.descriptor.kind(row)? != 2 {
            return Err(BAD);
        }
        let index = p
            .owners
            .free
            .last()
            .copied()
            .unwrap_or(p.owners.roots.len());
        p.records.as_mut().ok_or(BAD)?.reserve(index, row)
    }
    pub(crate) fn returned_record_sync(
        &mut self,
        bytes: &mut [u8],
        row: u32,
        mode: u8,
    ) -> Result<()> {
        let budget = WorkBudget::new(self.ownership_work.min(MAX_CALL_WORK as u64) as usize)?;
        let result = self.returned_record_sync_inner(bytes, row, mode);
        self.ownership_work -= budget.consumed() as u64;
        drop(budget);
        result
    }
    fn returned_record_sync_inner(&mut self, bytes: &mut [u8], row: u32, mode: u8) -> Result<()> {
        if mode > 2 {
            return Err(BAD);
        }
        let token = q(bytes, 0)?;
        let target = if token < 0 {
            self.returned_record_target(token)?
        } else {
            token
        };
        let p = self.partial.as_ref().ok_or(BAD)?;
        let records = p.records.as_ref().ok_or(BAD)?;
        if p.descriptor.kind(row)? != 2
            || bytes.len() != records.shapes.get(row as usize).ok_or(BAD)?.bytes
        {
            return Err(BAD);
        }
        let (index, generation) = root_identity(target)?;
        let root = p.owners.roots.get(index).ok_or(BAD)?;
        if !root.live || root.generation != generation {
            return if mode == 1 && token > 0 && self.retired_root_type(index, generation, row)? {
                Ok(())
            } else {
                Err(BAD)
            };
        }
        if root.descriptor != row {
            return Err(BAD);
        }
        if mode == 2 {
            let pending = records.pending.as_ref().ok_or(BAD)?;
            if pending.index != index || pending.authority != token || pending.row != row {
                return Err(BAD);
            }
            w(bytes, 0, target);
            let mut plan = vec_with(p.owners.roots.len())?;
            validate(self, index, row, bytes, 0, &mut plan, 0)?;
            if pending.len != 0 {
                let cell = records.cells.get(index).ok_or(BAD)?;
                if !cell.initialized {
                    return Err(BAD);
                }
                compare_copy(
                    self,
                    index,
                    row,
                    bytes,
                    &cell.bytes,
                    Some(&pending.path[..pending.len]),
                    0,
                )?;
            }
            // Every cell, source extent and permission was checked above. Commit
            // allocates nothing, performs no charged traversal and cannot partially fail.
            let records = self.partial.as_mut().unwrap().records.as_mut().unwrap();
            for write in plan {
                let cell = &mut records.cells[write.index];
                cell.bytes
                    .copy_from_slice(&bytes[write.offset..write.offset + write.bytes]);
                cell.initialized = true;
            }
            records.pending = None;
        } else {
            refresh(self, index, bytes, 0)?;
        }
        w(bytes, 0, token);
        Ok(())
    }
    pub(crate) fn live_returned_record_bytes(&self) -> usize {
        self.partial
            .as_ref()
            .and_then(|p| p.records.as_ref())
            .map_or(0, RecordStorage::live_bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn descriptor() -> Vec<u8> {
        let mut bytes = vec![0; 224];
        for (at, value) in [
            (0, 0x3254504bu32),
            (8, 224),
            (12, 3),
            (16, 2),
            (20, 64),
            (24, 208),
        ] {
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes[4..6].copy_from_slice(&2u16.to_le_bytes());
        for row in 0..3 {
            let at = 64 + row * 48;
            bytes[at] = row as u8 + 1;
            let kind = u32::from(row == 2);
            bytes[at + 32..at + 36].copy_from_slice(&kind.to_le_bytes());
            let primitive = if row == 0 {
                6u32
            } else if row == 1 {
                1
            } else {
                0
            };
            bytes[at + 36..at + 40].copy_from_slice(&primitive.to_le_bytes());
            if row == 2 {
                bytes[at + 44..at + 48].copy_from_slice(&2u32.to_le_bytes());
            }
        }
        for field in 0..2 {
            bytes[208 + field * 8..212 + field * 8].copy_from_slice(&2u32.to_le_bytes());
            bytes[212 + field * 8..216 + field * 8].copy_from_slice(&(field as u32).to_le_bytes());
        }
        bytes
    }
    fn transaction(
        heap: &mut Heap,
        opcode: u16,
        token: i64,
        revision: i64,
        path: &[u32],
        operands: &[(u32, u32, i64)],
        capacity: usize,
    ) -> Result<Vec<u8>> {
        let operand_at = align(128 + path.len() * 4, 8)?;
        let result_at = operand_at + operands.len() * 24;
        let mut bytes = vec![0; result_at + capacity * 32];
        fn u(bytes: &mut [u8], at: usize, value: u32) {
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        let length = bytes.len();
        u(&mut bytes, 0, 0x3258504b);
        bytes[4..6].copy_from_slice(&2u16.to_le_bytes());
        bytes[6..8].copy_from_slice(&opcode.to_le_bytes());
        u(&mut bytes, 8, length as u32);
        w(&mut bytes, 16, 1);
        u(&mut bytes, 24, 2);
        u(&mut bytes, 28, capacity as u32);
        w(&mut bytes, 32, token);
        w(&mut bytes, 40, revision);
        u(&mut bytes, 48, 128);
        u(&mut bytes, 52, path.len() as u32);
        u(&mut bytes, 56, operand_at as u32);
        u(&mut bytes, 60, operands.len() as u32);
        u(&mut bytes, 64, result_at as u32);
        for (index, field) in path.iter().enumerate() {
            u(&mut bytes, 128 + index * 4, *field);
        }
        for (index, (kind, row, token)) in operands.iter().enumerate() {
            let at = operand_at + index * 24;
            u(&mut bytes, at, *kind);
            u(&mut bytes, at + 4, *row);
            w(&mut bytes, at + 8, *token);
        }
        heap.partial_transaction(&mut bytes)?;
        Ok(bytes)
    }
    #[test]
    fn tagged_handoff_rejects_bad_steps_before_retiring_controls_or_changing_storage() {
        let mut heap = Heap::new().unwrap();
        let mut table = descriptor();
        table[220..224].copy_from_slice(&0u32.to_le_bytes());
        heap.partial_register_returned(&table).unwrap();
        let left = heap.allocate(1).unwrap();
        let right = heap.allocate(1).unwrap();
        heap.set(left, 0, 7).unwrap();
        heap.set(right, 0, 9).unwrap();
        heap.returned_record_reserve(2).unwrap();
        let create =
            transaction(&mut heap, 1, 0, 0, &[], &[(1, 0, left), (1, 0, right)], 2).unwrap();
        let root = q(&create, 72).unwrap();
        let revision = q(&create, 80).unwrap();
        let actual_left = q(&create, 192).unwrap();
        let actual_right = q(&create, 224).unwrap();
        let mut record = [0; 32];
        w(&mut record, 0, root);
        w(&mut record, 8, revision);
        w(&mut record, 16, actual_left);
        w(&mut record, 24, actual_right);
        heap.returned_record_sync(&mut record, 2, 2).unwrap();
        let caller = heap.returned_borrow(root, root, 1).unwrap();
        let input = heap.returned_borrow(caller, caller, 0).unwrap();
        let first = heap.returned_borrow(input, actual_left, 0).unwrap();
        let second = heap.returned_borrow(input, actual_right, 0).unwrap();
        let valid = [1, 2, input, first, 0, 0, 1, 0, 0, second, 0, 0, 1, 0, 1];
        let bytes = heap.live_returned_record_bytes();
        for (index, value) in [
            (13, 1),
            (13, 2),
            (13, -1),
            (13, i64::MAX),
            (14, -1),
            (14, i64::from(u32::MAX) + 1),
            (14, 0),
        ] {
            let mut invalid = valid;
            invalid[index] = value;
            assert_eq!(heap.returned_handoff(&invalid), Err(BAD));
            assert_eq!(heap.live_returned_views(), 4);
            assert_eq!(heap.live_returned_record_bytes(), bytes);
            assert_eq!(heap.get(first, 0).unwrap(), 7);
            assert_eq!(heap.get(second, 0).unwrap(), 9);
            assert_eq!(heap.returned_end(input, false), Err(BAD));
        }
        for length in [13, 14] {
            assert_eq!(heap.returned_handoff(&valid[..length]), Err(BAD));
            assert_eq!(heap.live_returned_views(), 4);
            assert_eq!(heap.get(second, 0).unwrap(), 9);
        }
        heap.returned_handoff(&valid).unwrap();
        assert_eq!(heap.live_returned_views(), 3);
        assert_eq!(heap.returned_record_target(input), Err(BAD));
        assert_eq!(heap.get(first, 0).unwrap(), 7);
        assert_eq!(heap.get(second, 0).unwrap(), 9);
        heap.returned_end(first, false).unwrap();
        heap.returned_end(second, false).unwrap();
        let writable = heap.returned_borrow(caller, actual_right, 1).unwrap();
        heap.set(writable, 0, 11).unwrap();
        heap.returned_end(writable, false).unwrap();
        heap.returned_end(caller, false).unwrap();
        assert_eq!(heap.get(actual_right, 0).unwrap(), 11);
        transaction(&mut heap, 6, root, revision, &[], &[], 0).unwrap();
        assert_eq!(heap.live_returned_record_bytes(), 0);
        assert_eq!(heap.live_handles(), 0);
    }
    #[test]
    fn real_inout_mutation_refreshes_stale_caller_without_reinstalling_old_copy_fields() {
        let mut heap = Heap::new().unwrap();
        heap.partial_register_returned(&descriptor()).unwrap();
        let buffer = heap.allocate(1).unwrap();
        heap.returned_record_reserve(2).unwrap();
        let create = transaction(&mut heap, 1, 0, 0, &[], &[(1, 0, buffer), (0, 1, 0)], 1).unwrap();
        let root = q(&create, 72).unwrap();
        let revision = q(&create, 80).unwrap();
        let actual_buffer = q(&create, 128 + 48 + 16).unwrap();
        let mut caller = vec![0; 32];
        w(&mut caller, 0, root);
        w(&mut caller, 8, revision);
        w(&mut caller, 16, actual_buffer);
        w(&mut caller, 24, 7);
        heap.returned_record_sync(&mut caller, 2, 2).unwrap();
        let mut stale = caller.clone();
        let independent_copy = q(&caller, 24).unwrap();
        let control = heap.returned_borrow(root, root, 1).unwrap();
        let take = transaction(&mut heap, 2, control, revision, &[1], &[], 0).unwrap();
        let mut changed = caller.clone();
        w(&mut changed, 0, control);
        w(&mut changed, 8, q(&take, 80).unwrap());
        w(&mut changed, 24, 0);
        heap.returned_record_sync(&mut changed, 2, 2).unwrap();
        let init = transaction(
            &mut heap,
            3,
            control,
            q(&take, 80).unwrap(),
            &[1],
            &[(0, 1, 0)],
            0,
        )
        .unwrap();
        w(&mut changed, 8, q(&init, 80).unwrap());
        w(&mut changed, 24, 9);
        heap.returned_record_sync(&mut changed, 2, 2).unwrap();
        heap.returned_end(control, false).unwrap();
        heap.returned_record_sync(&mut caller, 2, 0).unwrap();
        heap.returned_record_sync(&mut stale, 2, 0).unwrap();
        assert_eq!(independent_copy, 7);
        assert_eq!(q(&caller, 24).unwrap(), 9);
        assert_eq!(q(&stale, 24).unwrap(), 9);
        assert_eq!(heap.returned_record_sync(&mut stale, 2, 2), Err(BAD));
        transaction(&mut heap, 6, root, q(&caller, 8).unwrap(), &[], &[], 0).unwrap();
        assert_eq!(heap.live_returned_record_bytes(), 0);
        assert_eq!(heap.live_handles(), 0);
    }
}
