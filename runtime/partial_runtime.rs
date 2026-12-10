// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Private partial-record ownership protocol. Typed payload and mode authority
//! remain with verified KIR; this module validates host ownership capabilities.
use super::{Heap, MAX_HANDLES, Result, SLOT_BITS, SLOT_MASK};
#[cfg(test)]
use crate::test_allocator as allocation_probe;
#[path = "returned_record_storage.rs"]
mod returned_record_storage;
use returned_record_storage::RecordStorage;

pub(super) const ROOT_TAG: i64 = 1 << 62;
pub(super) const MAX_GENERATION: i64 = (1 << 50) - 1;
const MAX_ROOTS: usize = 4096;
const MAX_TYPES: usize = 4096;
const MAX_EDGES: usize = 65536;
const MAX_DEPTH: usize = 256;
const MAX_METADATA: usize = 1 << 20;
const MAX_SCRATCH: usize = 1 << 20;
const MAX_ROWS: usize = 8192;
pub(super) const DEFAULT_WORK: u64 = 8 * 1024 * 1024;
pub(super) const MAX_CALL_WORK: usize = 1024 * 1024;
const BAD: i32 = 106;
const LIMIT: i32 = 105;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Attachment {
    root: std::num::NonZeroU16,
    field: u32,
}
impl Attachment {
    fn new(root: usize, field: u32) -> Self {
        Self {
            root: std::num::NonZeroU16::new((root + 1) as u16).unwrap(),
            field,
        }
    }
    fn index(self) -> usize {
        self.root.get() as usize - 1
    }
}
#[derive(Debug, PartialEq, Eq)]
struct Type {
    kind: u32,
    primitive: u32,
    first: usize,
    count: usize,
    owned: bool,
}
#[derive(Debug, PartialEq, Eq)]
struct Descriptor {
    version: u16,
    family_rows: [Option<u32>; 3],
    wire: Vec<u8>,
    types: Vec<Type>,
    edges: Vec<u32>,
}
#[derive(Debug, PartialEq, Eq)]
struct Fact {
    path: Vec<u32>,
    present: bool,
    readable: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Issuance {
    first: i64,
    last: i64,
    descriptor: u32,
}
#[derive(Debug, PartialEq, Eq)]
struct Root {
    issued: Vec<Issuance>,
    generation: i64,
    revision: u64,
    event: u64,
    descriptor: u32,
    live: bool,
    parent: Option<Attachment>,
    facts: Vec<Fact>,
}
#[derive(Debug, PartialEq, Eq)]
struct Owners<R = Vec<Root>> {
    roots: R,
    bytes: usize,
    free: Vec<usize>,
    live: usize,
}
pub(super) struct PartialState {
    descriptor: Descriptor,
    owners: Owners,
    records: Option<RecordStorage>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Leaf {
    family: u32,
    generation: i64,
    event: u64,
    live: bool,
    parent: Option<Attachment>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Operand {
    kind: u32,
    descriptor: u32,
    token: i64,
    revision: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Row {
    kind: u32,
    descriptor: u32,
    old: i64,
    new: i64,
    revision: u64,
}
#[derive(Debug, PartialEq, Eq)]
struct Output {
    root: i64,
    revision: u64,
    extracted: i64,
    extracted_revision: u64,
    rows: Vec<Row>,
}
struct Request {
    version: u16,
    opcode: u16,
    context: u64,
    descriptor: u32,
    capacity: usize,
    token: i64,
    revision: u64,
    path: Vec<u32>,
    operands: Vec<Operand>,
    result_offset: usize,
}
#[derive(Clone, Copy)]
enum Member {
    Root(usize),
    Leaf(usize),
}
struct Stage<'a> {
    owners: Owners<RootStore<'a>>,
    leaves: Vec<Leaf>,
    rows: Vec<Row>,
    destroyed: Vec<Member>,
    next_event: u64,
}
struct RootStore<'a> {
    original: &'a [Root],
    changes: Vec<(usize, Root)>,
    mapping: [u16; MAX_ROOTS],
    len: usize,
}
trait RootAccess: std::ops::Index<usize, Output = Root> {
    fn len(&self) -> usize;
    fn get(&self, index: usize) -> Option<&Root>;
    fn iter(&self) -> impl Iterator<Item = &Root>;
}
impl RootAccess for Vec<Root> {
    fn len(&self) -> usize {
        self.as_slice().len()
    }
    fn get(&self, index: usize) -> Option<&Root> {
        self.as_slice().get(index)
    }
    fn iter(&self) -> impl Iterator<Item = &Root> {
        self.as_slice().iter()
    }
}
impl std::ops::Index<usize> for RootStore<'_> {
    type Output = Root;
    fn index(&self, index: usize) -> &Root {
        let changed = self.mapping[index];
        if changed != 0 {
            &self.changes[changed as usize - 1].1
        } else {
            &self.original[index]
        }
    }
}
impl RootAccess for RootStore<'_> {
    fn len(&self) -> usize {
        self.len
    }
    fn get(&self, index: usize) -> Option<&Root> {
        if index < self.len {
            Some(&self[index])
        } else {
            None
        }
    }
    fn iter(&self) -> impl Iterator<Item = &Root> {
        (0..self.len).map(|index| &self[index])
    }
}
fn root_extra(root: &Root) -> Result<usize> {
    let mut bytes = root
        .issued
        .capacity()
        .checked_mul(std::mem::size_of::<Issuance>())
        .ok_or(LIMIT)?;
    bytes = bytes
        .checked_add(root.facts.capacity() * std::mem::size_of::<Fact>())
        .ok_or(LIMIT)?;
    for fact in &root.facts {
        bytes = bytes.checked_add(fact.path.capacity() * 4).ok_or(LIMIT)?;
    }
    Ok(bytes)
}
fn duplicate_root(root: &Root) -> Result<Root> {
    charge_work(root.issued.len() + root.facts.len() + 1)?;
    let mut facts = vec_with(root.facts.len())?;
    for fact in &root.facts {
        charge_work(fact.path.len())?;
        facts.push(Fact {
            path: copy_vec(&fact.path)?,
            present: fact.present,
            readable: fact.readable,
        });
    }
    Ok(Root {
        issued: copy_vec(&root.issued)?,
        generation: root.generation,
        revision: root.revision,
        event: root.event,
        descriptor: root.descriptor,
        live: root.live,
        parent: root.parent,
        facts,
    })
}
impl RootStore<'_> {
    fn make_mut(&mut self, index: usize) -> Result<&mut Root> {
        if self.mapping[index] == 0 {
            let root = duplicate_root(&self.original[index])?;
            push(&mut self.changes, (index, root))?;
            self.mapping[index] = self.changes.len() as u16;
        }
        Ok(&mut self.changes[self.mapping[index] as usize - 1].1)
    }
    fn replace(&mut self, index: usize, root: Root) -> Result<()> {
        if self.mapping[index] == 0 {
            push(&mut self.changes, (index, root))?;
            self.mapping[index] = self.changes.len() as u16;
        } else {
            self.changes[self.mapping[index] as usize - 1].1 = root;
        }
        self.len = self.len.max(index + 1);
        Ok(())
    }
    fn final_bytes(&self, original_bytes: usize) -> Result<usize> {
        let mut bytes = original_bytes;
        for (index, root) in &self.changes {
            if let Some(old) = self.original.get(*index) {
                bytes = bytes.checked_sub(root_extra(old)?).ok_or(LIMIT)?;
            }
            bytes = bytes.checked_add(root_extra(root)?).ok_or(LIMIT)?;
        }
        Ok(bytes)
    }
}
struct Commit {
    changes: Vec<(usize, Root)>,
    free: Vec<usize>,
    live: usize,
    metadata: usize,
    leaves: Vec<Leaf>,
    destroyed: Vec<Member>,
    next_event: u64,
}

struct Target {
    root: usize,
    path: Vec<u32>,
    descriptor: u32,
    ancestors: Vec<usize>,
}

// A cumulative reservation ledger conservatively bounds peak host transaction
// scratch. It charges the full new allocation before every reserve (including
// reallocations); deallocation never buys more scratch during a transaction.
// Payload and immutable descriptor storage have their separate logical quotas.
thread_local! {
    static SCRATCH_LEFT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}
struct ScratchBudget {
    previous: Option<usize>,
}
impl ScratchBudget {
    fn new() -> Result<Self> {
        let previous = SCRATCH_LEFT.with(|left| {
            let p = left.get();
            if p.is_none() {
                left.set(Some(MAX_SCRATCH));
            }
            p
        });
        if previous.is_some() {
            return Err(BAD);
        }
        Ok(Self { previous })
    }
}
impl Drop for ScratchBudget {
    fn drop(&mut self) {
        SCRATCH_LEFT.with(|left| left.set(self.previous));
    }
}
fn charge_scratch<T>(capacity: usize) -> Result<()> {
    let bytes = capacity
        .checked_mul(std::mem::size_of::<T>())
        .ok_or(LIMIT)?;
    SCRATCH_LEFT.with(|left| {
        if let Some(remaining) = left.get() {
            let next = remaining.checked_sub(bytes).ok_or(LIMIT)?;
            left.set(Some(next));
        }
        Ok(())
    })
}

thread_local! {static CALL_WORK_LEFT:std::cell::Cell<Option<usize>>=const {std::cell::Cell::new(None)};}
struct WorkBudget {
    initial: usize,
}
impl WorkBudget {
    fn new(initial: usize) -> Result<Self> {
        if CALL_WORK_LEFT.with(|left| left.get().is_some()) {
            return Err(BAD);
        }
        CALL_WORK_LEFT.with(|left| left.set(Some(initial)));
        Ok(Self { initial })
    }
    fn consumed(&self) -> usize {
        self.initial - CALL_WORK_LEFT.with(|left| left.get().unwrap())
    }
}
impl Drop for WorkBudget {
    fn drop(&mut self) {
        CALL_WORK_LEFT.with(|left| left.set(None));
    }
}
fn charge_work(units: usize) -> Result<()> {
    CALL_WORK_LEFT.with(|left| {
        if let Some(remaining) = left.get() {
            if units > remaining {
                left.set(Some(0));
                return Err(LIMIT);
            }
            left.set(Some(remaining - units));
        }
        Ok(())
    })
}

fn vec_with<T>(capacity: usize) -> Result<Vec<T>> {
    charge_work(1)?;
    charge_scratch::<T>(capacity)?;
    let mut v = Vec::new();
    v.try_reserve_exact(capacity).map_err(|_| LIMIT)?;
    Ok(v)
}
fn copy_vec<T: Copy>(v: &[T]) -> Result<Vec<T>> {
    charge_work(v.len())?;
    let mut out = vec_with(v.len())?;
    out.extend_from_slice(v);
    Ok(out)
}
fn push<T>(v: &mut Vec<T>, item: T) -> Result<()> {
    if v.len() == v.capacity() {
        let minimum = 1;
        let next = v
            .capacity()
            .checked_mul(2)
            .ok_or(LIMIT)?
            .max(v.len().checked_add(1).ok_or(LIMIT)?)
            .max(minimum);
        charge_scratch::<T>(next)?;
        // Exact reserve makes the charged growth policy explicit rather than
        // relying on Vec's unspecified amortized capacity choice.
        v.try_reserve_exact(next - v.len()).map_err(|_| LIMIT)?;
    }
    v.push(item);
    Ok(())
}

fn u16_at(b: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(
        b.get(at..at + 2).ok_or(BAD)?.try_into().map_err(|_| BAD)?,
    ))
}
fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        b.get(at..at + 4).ok_or(BAD)?.try_into().map_err(|_| BAD)?,
    ))
}
fn u64_at(b: &[u8], at: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(
        b.get(at..at + 8).ok_or(BAD)?.try_into().map_err(|_| BAD)?,
    ))
}
fn zero(b: &[u8], range: std::ops::Range<usize>) -> Result<()> {
    if b.get(range).ok_or(BAD)?.iter().any(|v| *v != 0) {
        Err(BAD)
    } else {
        Ok(())
    }
}
fn section(
    offset: usize,
    count: usize,
    width: usize,
    alignment: usize,
    len: usize,
    header: usize,
) -> Result<std::ops::Range<usize>> {
    if count == 0 {
        if offset == 0 {
            return Ok(header..header);
        }
        if offset < header || offset > len || !offset.is_multiple_of(alignment) {
            return Err(BAD);
        }
        return Ok(offset..offset);
    }
    let bytes = count.checked_mul(width).ok_or(LIMIT)?;
    if offset < header || !offset.is_multiple_of(alignment) || offset > len || bytes > len - offset
    {
        return Err(BAD);
    }
    Ok(offset..offset + bytes)
}
fn exact_sections(len: usize, header: usize, ranges: &[std::ops::Range<usize>]) -> Result<()> {
    let mut sum = header;
    for (i, a) in ranges.iter().enumerate() {
        sum = sum.checked_add(a.len()).ok_or(LIMIT)?;
        for b in &ranges[..i] {
            if !a.is_empty() && !b.is_empty() && a.start < b.end && b.start < a.end {
                return Err(BAD);
            }
        }
    }
    // A path count can require at most four padding bytes for the aligned operand/results.
    if sum > len || len - sum > 4 {
        return Err(BAD);
    }
    Ok(())
}
impl Descriptor {
    fn decode(b: &[u8]) -> Result<Self> {
        if b.len() < 64
            || b.len() > MAX_SCRATCH
            || !matches!(
                (u32_at(b, 0)?, u16_at(b, 4)?),
                (0x3154504b, 1) | (0x3254504b, 2)
            )
        {
            return Err(BAD);
        }
        zero(b, 6..8)?;
        zero(b, 28..32)?;
        if u32_at(b, 8)? as usize != b.len() {
            return Err(BAD);
        }
        let count = u32_at(b, 12)? as usize;
        let edges = u32_at(b, 16)? as usize;
        if count == 0 || count > MAX_TYPES || edges > MAX_EDGES {
            return Err(LIMIT);
        }
        if b.len() != 64 + count * 48 + edges * 8 {
            return Err(BAD);
        }
        let tr = section(u32_at(b, 20)? as usize, count, 48, 8, b.len(), 64)?;
        let er = section(u32_at(b, 24)? as usize, edges, 8, 8, b.len(), 64)?;
        exact_sections(b.len(), 64, &[tr.clone(), er.clone()])?;
        let version = u16_at(b, 4)?;
        let mut family_rows = [None; 3];
        let mut types = vec_with(count)?;
        let mut children = vec_with(edges)?;
        let mut previous: Option<&[u8]> = None;
        for n in 0..count {
            let at = tr.start + n * 48;
            let id = &b[at..at + 32];
            if previous.is_some_and(|p| p >= id) {
                return Err(BAD);
            }
            previous = Some(id);
            let kind = u32_at(b, at + 32)?;
            let primitive = u32_at(b, at + 36)?;
            let first = u32_at(b, at + 40)? as usize;
            let fields = u32_at(b, at + 44)? as usize;
            if first > edges || fields > edges - first || kind > if version == 2 { 3 } else { 1 } {
                return Err(BAD);
            }
            if (kind == 0 && (!(1..=6).contains(&primitive) || fields != 0 || first != 0))
                || (kind == 1 && primitive != 0)
                || (kind >= 2 && (primitive != 0 || fields != 0 || first != 0))
            {
                return Err(BAD);
            }
            let family = if kind == 2 {
                Some(1)
            } else if kind == 3 {
                Some(2)
            } else if primitive == 6 {
                Some(0)
            } else {
                None
            };
            if let Some(family) = family {
                if version == 2 && family_rows[family].is_some() {
                    return Err(BAD);
                }
                if family_rows[family].is_none() {
                    family_rows[family] = Some(n as u32);
                }
            }
            types.push(Type {
                kind,
                primitive,
                first,
                count: fields,
                owned: primitive == 6 || kind >= 2,
            });
        }
        let mut used = vec_with(edges)?;
        used.resize(edges, false);
        for (n, was_used) in used.iter_mut().enumerate() {
            let at = er.start + n * 8;
            let parent = u32_at(b, at)? as usize;
            let child = u32_at(b, at + 4)? as usize;
            let t = types.get(parent).ok_or(BAD)?;
            if child >= count
                || t.primitive != 0
                || n < t.first
                || n >= t.first + t.count
                || *was_used
            {
                return Err(BAD);
            }
            *was_used = true;
            children.push(child as u32);
        }
        // Every edge belongs to exactly the row which declares its slice.
        for (n, t) in types.iter().enumerate() {
            for edge in t.first..t.first + t.count {
                if u32_at(b, er.start + edge * 8)? as usize != n {
                    return Err(BAD);
                }
            }
        }
        let mut colors = vec_with(count)?;
        colors.resize(count, 0u8);
        let mut depths = vec_with(count)?;
        depths.resize(count, 0usize);
        fn visit(
            i: usize,
            types: &mut [Type],
            edges: &[u32],
            colors: &mut [u8],
            depths: &mut [usize],
            depth: usize,
        ) -> Result<usize> {
            charge_work(1)?;
            if depth > MAX_DEPTH || colors[i] == 1 {
                return Err(BAD);
            }
            if colors[i] == 2 {
                return Ok(depths[i]);
            }
            colors[i] = 1;
            let mut height = 1;
            let mut owned = types[i].primitive == 6 || types[i].kind >= 2;
            let first = types[i].first;
            let count = types[i].count;
            for edge in first..first + count {
                let child = edges[edge] as usize;
                let h = visit(child, types, edges, colors, depths, depth + 1)?;
                height = height.max(h + 1);
                owned |= types[child].owned;
            }
            if height > MAX_DEPTH {
                return Err(BAD);
            }
            types[i].owned = owned;
            colors[i] = 2;
            depths[i] = height;
            Ok(height)
        }
        for n in 0..count {
            visit(n, &mut types, &children, &mut colors, &mut depths, 0)?;
        }
        Ok(Self {
            version,
            family_rows,
            wire: copy_vec(b)?,
            types,
            edges: children,
        })
    }
    fn ty(&self, row: u32) -> Result<&Type> {
        self.types.get(row as usize).ok_or(BAD)
    }
    fn leaf_family(&self, row: u32) -> Result<Option<u32>> {
        let t = self.ty(row)?;
        Ok(if t.kind == 2 {
            Some(7)
        } else if t.kind == 3 {
            Some(8)
        } else if t.primitive == 6 {
            Some(6)
        } else {
            None
        })
    }
    fn child(&self, row: u32, field: u32) -> Result<u32> {
        let t = self.ty(row)?;
        if t.primitive != 0 || field as usize >= t.count {
            return Err(BAD);
        }
        Ok(self.edges[t.first + field as usize])
    }
    fn kind(&self, row: u32) -> Result<u32> {
        let t = self.ty(row)?;
        Ok(if t.primitive == 6 || t.kind >= 2 {
            1
        } else if t.primitive == 0 && t.owned {
            2
        } else {
            0
        })
    }
}
impl Request {
    fn decode(b: &[u8]) -> Result<Self> {
        // Byte decoding, reserved-padding scans and operand/path snapshots all
        // count, including a subsequently rejected opcode/type/shape.
        charge_work(b.len())?;
        if b.len() < 128
            || b.len() > MAX_SCRATCH
            || !matches!(
                (u32_at(b, 0)?, u16_at(b, 4)?),
                (0x3158504b, 1) | (0x3258504b, 2)
            )
            || u32_at(b, 8)? as usize != b.len()
        {
            return Err(BAD);
        }
        zero(b, 12..16)?;
        zero(b, 68..72)?;
        zero(b, 72..128)?;
        let opcode = u16_at(b, 6)?;
        if !(1..=8).contains(&opcode) {
            return Err(BAD);
        }
        let pc = u32_at(b, 52)? as usize;
        let oc = u32_at(b, 60)? as usize;
        let capacity = u32_at(b, 28)? as usize;
        if pc > MAX_DEPTH || oc > MAX_EDGES || capacity > MAX_ROWS {
            return Err(LIMIT);
        }
        let pr = section(u32_at(b, 48)? as usize, pc, 4, 4, b.len(), 128)?;
        let or = section(u32_at(b, 56)? as usize, oc, 24, 8, b.len(), 128)?;
        let rr = section(u32_at(b, 64)? as usize, capacity, 32, 8, b.len(), 128)?;
        exact_sections(b.len(), 128, &[pr.clone(), or.clone(), rr.clone()])?;
        // Padding is a reserved zero byte sequence, never an extra data section.
        for (n, byte) in b.iter().enumerate().skip(128) {
            if !pr.contains(&n) && !or.contains(&n) && !rr.contains(&n) && *byte != 0 {
                return Err(BAD);
            }
        }
        let mut path = vec_with(pc)?;
        for n in 0..pc {
            path.push(u32_at(b, pr.start + n * 4)?);
        }
        let mut operands = vec_with(oc)?;
        for n in 0..oc {
            let at = or.start + n * 24;
            let o = Operand {
                kind: u32_at(b, at)?,
                descriptor: u32_at(b, at + 4)?,
                token: u64_at(b, at + 8)? as i64,
                revision: u64_at(b, at + 16)?,
            };
            if o.kind > 2
                || (o.kind == 0 && (o.token != 0 || o.revision != 0))
                || (o.kind == 1 && o.revision != 0)
            {
                return Err(BAD);
            }
            operands.push(o);
        }
        Ok(Self {
            version: u16_at(b, 4)?,
            opcode,
            context: u64_at(b, 16)?,
            descriptor: u32_at(b, 24)?,
            capacity,
            token: u64_at(b, 32)? as i64,
            revision: u64_at(b, 40)?,
            path,
            operands,
            result_offset: rr.start,
        })
    }
}
impl Owners {
    fn new() -> Result<Self> {
        Ok(Self {
            roots: vec_with(MAX_ROOTS)?,
            free: vec_with(MAX_ROOTS)?,
            live: 0,
            bytes: MAX_ROOTS * (std::mem::size_of::<Root>() + std::mem::size_of::<usize>())
                + MAX_HANDLES * std::mem::size_of::<Attachment>()
                + std::mem::size_of::<super::ReleaseTrace>(),
        })
    }
}
impl<R: RootAccess> Owners<R> {
    fn live_root(&self, token: i64, descriptor: u32, revision: u64) -> Result<usize> {
        let (index, generation) = root_identity(token)?;
        let r = self.roots.get(index).ok_or(BAD)?;
        if !r.live
            || r.generation != generation
            || r.descriptor != descriptor
            || r.revision != revision
        {
            return Err(BAD);
        }
        Ok(index)
    }
    fn metadata(&self, _leaves: usize) -> Result<usize> {
        Ok(self.bytes)
    }
    fn member(&self, leaves: &[Leaf], parent: usize, field: u32, kind: u32) -> Result<Member> {
        charge_work(if kind == 2 {
            self.roots.len()
        } else {
            leaves.len()
        })?;
        let attachment = Some(Attachment::new(parent, field));
        if kind == 2 {
            let mut found = None;
            for (i, r) in self.roots.iter().enumerate() {
                if r.live && r.parent == attachment {
                    if found.is_some() {
                        return Err(BAD);
                    }
                    found = Some(Member::Root(i));
                }
            }
            found.ok_or(BAD)
        } else {
            let mut found = None;
            for (i, l) in leaves.iter().enumerate() {
                if l.live && l.parent == attachment {
                    if found.is_some() {
                        return Err(BAD);
                    }
                    found = Some(Member::Leaf(i));
                }
            }
            found.ok_or(BAD)
        }
    }
    fn chain(&self, root: usize) -> Result<()> {
        charge_work(MAX_DEPTH)?;
        let mut current = root;
        for _ in 0..=MAX_DEPTH {
            let r = self.roots.get(current).filter(|r| r.live).ok_or(BAD)?;
            match r.parent {
                None => return Ok(()),
                Some(p) => {
                    let parent = self.roots.get(p.index()).filter(|r| r.live).ok_or(BAD)?;
                    check_facts(parent, &[p.field], true)?;
                    current = p.index();
                }
            }
        }
        Err(BAD)
    }
    fn target(&self, d: &Descriptor, leaves: &[Leaf], root: usize, path: &[u32]) -> Result<Target> {
        self.chain(root)?;
        let mut current = root;
        let mut row = self.roots[root].descriptor;
        let mut relative = vec_with(path.len())?;
        let mut ancestors = vec_with(MAX_DEPTH)?;
        ancestors.push(root);
        charge_work(path.len())?;
        for (n, field) in path.iter().enumerate() {
            check_facts(&self.roots[current], &relative, false)?;
            row = d.child(row, *field)?;
            relative.push(*field);
            if n + 1 < path.len() && d.kind(row)? == 2 {
                check_facts(&self.roots[current], &relative, true)?;
                let Member::Root(child) = self.member(leaves, current, *field, 2)? else {
                    return Err(BAD);
                };
                if self.roots[child].descriptor != row {
                    return Err(BAD);
                }
                current = child;
                ancestors.push(child);
                relative.clear();
            }
        }
        Ok(Target {
            root: current,
            path: relative,
            descriptor: row,
            ancestors,
        })
    }
    fn complete_subtree(&self, d: &Descriptor, leaves: &[Leaf], top: usize) -> Result<()> {
        charge_work(self.roots.len())?;
        // Validate all actual descendants without expanding the Copy DAG or
        // cloning immutable owner metadata for a read-only access.
        for (index, root) in self.roots.iter().enumerate() {
            if !root.live {
                continue;
            }
            let mut current = index;
            let mut included = false;
            for _ in 0..=MAX_DEPTH {
                charge_work(1)?;
                if current == top {
                    included = true;
                    break;
                }
                match self.roots[current].parent {
                    Some(parent) => current = parent.index(),
                    None => break,
                }
            }
            if !included {
                continue;
            }
            if !root.facts.is_empty() {
                return Err(BAD);
            }
            let ty = d.ty(root.descriptor)?;
            charge_work(ty.count + self.roots.len() + leaves.len())?;
            let expected = d.edges[ty.first..ty.first + ty.count]
                .iter()
                .filter(|row| d.types[**row as usize].owned)
                .count();
            let mut actual = 0;
            for child in self.roots.iter() {
                if !child.live {
                    continue;
                }
                if let Some(parent) = child.parent.filter(|parent| parent.index() == index) {
                    if d.child(root.descriptor, parent.field)? != child.descriptor
                        || d.kind(child.descriptor)? != 2
                    {
                        return Err(BAD);
                    }
                    actual += 1;
                }
            }
            for leaf in leaves {
                if !leaf.live {
                    continue;
                }
                if let Some(parent) = leaf.parent.filter(|parent| parent.index() == index) {
                    if d.kind(d.child(root.descriptor, parent.field)?)? != 1 {
                        return Err(BAD);
                    }
                    actual += 1;
                }
            }
            if actual != expected {
                return Err(BAD);
            }
        }
        Ok(())
    }
    fn subtree(
        &self,
        d: &Descriptor,
        leaves: &[Leaf],
        top: Member,
        complete: bool,
        out: &mut Vec<Member>,
        depth: usize,
    ) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(BAD);
        }
        if out.len() == MAX_ROWS {
            return Err(LIMIT);
        }
        push(out, top)?;
        if let Member::Root(index) = top {
            charge_work(self.roots.len() + leaves.len())?;
            let root = self.roots.get(index).filter(|r| r.live).ok_or(BAD)?;
            if complete && !root.facts.is_empty() {
                return Err(BAD);
            }
            // Enumerate actual members (not the Copy descriptor DAG), then sort by declaration order.
            let mut children = vec_with(0)?;
            for (i, r) in self.roots.iter().enumerate() {
                if r.live && r.parent.is_some_and(|p| p.index() == index) {
                    push(&mut children, (r.parent.unwrap().field, Member::Root(i)))?;
                }
            }
            for (i, l) in leaves.iter().enumerate() {
                if l.live && l.parent.is_some_and(|p| p.index() == index) {
                    push(&mut children, (l.parent.unwrap().field, Member::Leaf(i)))?;
                }
            }
            let comparisons = children
                .len()
                .checked_mul((usize::BITS - children.len().max(1).leading_zeros()) as usize)
                .ok_or(LIMIT)?;
            charge_work(comparisons)?;
            children.sort_unstable_by_key(|v| v.0);
            let t = d.ty(root.descriptor)?;
            if complete {
                charge_work(t.count)?;
                let expected = d.edges[t.first..t.first + t.count]
                    .iter()
                    .filter(|row| d.types[**row as usize].owned)
                    .count();
                if expected != children.len() {
                    return Err(BAD);
                }
            }
            let mut previous = None;
            for (field, child) in children {
                if previous == Some(field) {
                    return Err(BAD);
                }
                previous = Some(field);
                let row = d.child(root.descriptor, field)?;
                let kind = d.kind(row)?;
                match child {
                    Member::Root(i) if kind == 2 && self.roots[i].descriptor == row => {}
                    Member::Leaf(i)
                        if kind == 1 && d.leaf_family(row)? == Some(leaves[i].family) => {}
                    _ => return Err(BAD),
                }
                if complete {
                    check_facts(root, &[field], true)?;
                } else if root
                    .facts
                    .iter()
                    .any(|f| !f.present && [field].starts_with(&f.path))
                {
                    return Err(BAD);
                }
                self.subtree(d, leaves, child, complete, out, depth + 1)?;
            }
        }
        Ok(())
    }
}
fn root_identity(token: i64) -> Result<(usize, i64)> {
    if token <= 0 || token & ROOT_TAG == 0 {
        return Err(BAD);
    }
    let value = token & !ROOT_TAG;
    let generation = value >> SLOT_BITS;
    if generation == 0 || generation > MAX_GENERATION {
        return Err(BAD);
    }
    Ok(((value & SLOT_MASK) as usize, generation))
}
fn root_token(index: usize, generation: i64) -> i64 {
    ROOT_TAG | (generation << SLOT_BITS) | index as i64
}
fn leaf_token(index: usize, generation: i64) -> i64 {
    (generation << SLOT_BITS) | index as i64
}
fn next_generation(generation: i64) -> Result<i64> {
    if generation >= MAX_GENERATION {
        Err(LIMIT)
    } else {
        Ok(generation + 1)
    }
}
fn next_revision(revision: u64) -> Result<u64> {
    revision.checked_add(1).ok_or(LIMIT)
}
fn check_facts(root: &Root, path: &[u32], subtree: bool) -> Result<()> {
    charge_work(root.facts.len().checked_mul(path.len() + 1).ok_or(LIMIT)?)?;
    for fact in &root.facts {
        charge_work(fact.path.len())?;
        if (path.starts_with(&fact.path) || (subtree && fact.path.starts_with(path)))
            && (!fact.present || !fact.readable)
        {
            return Err(BAD);
        }
    }
    Ok(())
}
fn genuinely_absent(root: &Root, path: &[u32]) -> Result<bool> {
    charge_work(root.facts.len().checked_mul(path.len() + 1).ok_or(LIMIT)?)?;
    Ok(root.facts.iter().any(|f| f.path == path && !f.present))
}
impl<'a> Stage<'a> {
    fn new(heap: &'a Heap) -> Result<Self> {
        let p = heap.partial.as_ref().ok_or(BAD)?;
        if p.owners.bytes > MAX_METADATA {
            return Err(LIMIT);
        }
        charge_work(heap.slots.len() + 1)?;
        let mut leaves = vec_with(MAX_HANDLES)?;
        for s in &heap.slots {
            leaves.push(Leaf {
                family: s.values.as_ref().map_or(0, |v| v.family()),
                generation: s.generation,
                event: s.owner_order,
                live: s.values.is_some(),
                parent: s.attachment,
            });
        }
        Ok(Self {
            owners: Owners {
                roots: RootStore {
                    original: &p.owners.roots,
                    changes: vec_with(0)?,
                    mapping: [0; MAX_ROOTS],
                    len: p.owners.roots.len(),
                },
                free: {
                    charge_work(p.owners.free.len())?;
                    let mut free = vec_with(MAX_ROOTS)?;
                    free.extend_from_slice(&p.owners.free);
                    free
                },
                live: p.owners.live,
                bytes: p.owners.bytes,
            },
            leaves,
            rows: vec_with(0)?,
            destroyed: vec_with(MAX_ROWS)?,
            next_event: heap.next_order,
        })
    }
    fn event(&mut self) -> Result<u64> {
        if self.next_event == 0 {
            return Err(LIMIT);
        }
        let event = self.next_event;
        self.next_event = event.checked_add(1).unwrap_or(0);
        Ok(event)
    }
    fn renew(&mut self, d: &Descriptor, members: &[Member], event: u64) -> Result<()> {
        for member in members {
            let row = match *member {
                Member::Root(i) => {
                    let r = self.owners.roots.make_mut(i)?;
                    let old = root_token(i, r.generation);
                    r.generation = next_generation(r.generation)?;
                    r.issued.last_mut().ok_or(BAD)?.last = r.generation;
                    r.revision = next_revision(r.revision)?;
                    r.event = event;
                    Row {
                        kind: 2,
                        descriptor: r.descriptor,
                        old,
                        new: root_token(i, r.generation),
                        revision: r.revision,
                    }
                }
                Member::Leaf(i) => {
                    let l = &mut self.leaves[i];
                    let old = leaf_token(i, l.generation);
                    let parent = l.parent;
                    let descriptor = if let Some(p) = parent {
                        d.child(self.owners.roots[p.index()].descriptor, p.field)?
                    } else {
                        *d.family_rows
                            .get((l.family.checked_sub(6).ok_or(BAD)?) as usize)
                            .ok_or(BAD)?
                            .as_ref()
                            .ok_or(BAD)?
                    };
                    l.generation = next_generation(l.generation)?;
                    l.event = event;
                    Row {
                        kind: 1,
                        descriptor,
                        old,
                        new: leaf_token(i, l.generation),
                        revision: 0,
                    }
                }
            };
            push(&mut self.rows, row)?;
        }
        Ok(())
    }
    fn destroy(&mut self, members: &[Member]) -> Result<()> {
        for member in members.iter().rev() {
            self.destroyed.push(*member);
            match *member {
                Member::Root(i) => {
                    let r = self.owners.roots.make_mut(i)?;
                    r.live = false;
                    r.parent = None;
                    r.facts.clear();
                    self.owners.live -= 1;
                    self.owners.free.push(i);
                }
                Member::Leaf(i) => {
                    self.leaves[i].live = false;
                    self.leaves[i].parent = None;
                }
            }
        }
        Ok(())
    }
    fn attachment(&mut self, member: Member, parent: Option<Attachment>) -> Result<()> {
        match member {
            Member::Root(i) => self.owners.roots.make_mut(i)?.parent = parent,
            Member::Leaf(i) => self.leaves[i].parent = parent,
        }
        Ok(())
    }
    fn operand(
        &self,
        d: &Descriptor,
        operand: Operand,
        expected: u32,
        seen_roots: &mut [bool; MAX_ROOTS],
        seen_leaves: &mut [bool; MAX_HANDLES],
    ) -> Result<Option<Member>> {
        if operand.descriptor != expected || operand.kind != d.kind(expected)? {
            return Err(BAD);
        }
        match operand.kind {
            0 => Ok(None),
            1 => {
                let (i, generation) = Heap::identity(operand.token)?;
                if operand.token & ROOT_TAG != 0 {
                    return Err(BAD);
                }
                let l = self.leaves.get(i).ok_or(BAD)?;
                if !l.live
                    || l.generation != generation
                    || l.parent.is_some()
                    || seen_leaves[i]
                    || d.leaf_family(expected)? != Some(l.family)
                {
                    return Err(BAD);
                }
                seen_leaves[i] = true;
                Ok(Some(Member::Leaf(i)))
            }
            2 => {
                let i = self
                    .owners
                    .live_root(operand.token, expected, operand.revision)?;
                if self.owners.roots[i].parent.is_some() || seen_roots[i] {
                    return Err(BAD);
                }
                seen_roots[i] = true;
                Ok(Some(Member::Root(i)))
            }
            _ => Err(BAD),
        }
    }
    fn verify_limits(&self) -> Result<usize> {
        let metadata = self.owners.roots.final_bytes(self.owners.bytes)?;
        if metadata > MAX_METADATA || self.rows.len() > MAX_ROWS {
            return Err(LIMIT);
        }
        Ok(metadata)
    }
    fn into_commit(self, metadata: usize) -> Commit {
        Commit {
            changes: self.owners.roots.changes,
            free: self.owners.free,
            live: self.owners.live,
            metadata,
            leaves: self.leaves,
            destroyed: self.destroyed,
            next_event: self.next_event,
        }
    }
}
impl Heap {
    /// Derive nominal root/path from actual attachment edges, not caller metadata.
    pub(super) fn returned_footprint(
        &self,
        token: i64,
    ) -> Result<super::returned_views::Footprint> {
        use super::returned_views::{DEPTH, Footprint};
        let mut footprint = Footprint {
            root: token,
            path: [0; DEPTH],
            len: 0,
        };
        let mut parent;
        if token & ROOT_TAG != 0 {
            let p = self.partial.as_ref().ok_or(BAD)?;
            let (index, generation) = root_identity(token)?;
            let root = p.owners.roots.get(index).ok_or(BAD)?;
            if !root.live || root.generation != generation {
                return Err(BAD);
            }
            parent = root.parent;
        } else {
            let index = self.live(token)?;
            parent = self.slots[index].attachment;
        }
        while let Some(attachment) = parent {
            if footprint.len == DEPTH {
                return Err(LIMIT);
            }
            let p = self.partial.as_ref().ok_or(BAD)?;
            let root = p.owners.roots.get(attachment.index()).ok_or(BAD)?;
            if !root.live {
                return Err(BAD);
            }
            footprint.path[footprint.len] = attachment.field;
            footprint.len += 1;
            footprint.root = root_token(attachment.index(), root.generation);
            let mut relative = [0; DEPTH];
            for (destination, source) in relative
                .iter_mut()
                .zip(footprint.path[..footprint.len].iter().rev())
            {
                *destination = *source;
            }
            check_facts(root, &relative[..footprint.len], false)?;
            parent = root.parent;
        }
        footprint.path[..footprint.len].reverse();
        Ok(footprint)
    }
    pub(super) fn returned_initialized(&self, token: i64) -> Result<()> {
        if token & ROOT_TAG == 0 {
            self.live(token)?;
            return Ok(());
        }
        let p = self.partial.as_ref().ok_or(BAD)?;
        let (top, generation) = root_identity(token)?;
        let root = p.owners.roots.get(top).ok_or(BAD)?;
        if !root.live || root.generation != generation {
            return Err(BAD);
        }
        for (index, root) in p.owners.roots.iter().enumerate() {
            if !root.live {
                continue;
            }
            let mut current = index;
            for depth in 0..=MAX_DEPTH {
                if current == top {
                    if !root.facts.is_empty() {
                        return Err(BAD);
                    }
                    break;
                }
                match p.owners.roots[current].parent {
                    Some(parent) if depth < MAX_DEPTH => current = parent.index(),
                    Some(_) => return Err(LIMIT),
                    None => break,
                }
            }
        }
        Ok(())
    }
    pub(in super::super) fn partial_allows_octets(&self, kind: super::OctetKind) -> bool {
        self.partial.as_ref().is_some_and(|p| {
            p.descriptor.version == 2
                && p.descriptor.family_rows[match kind {
                    super::OctetKind::Text => 1,
                    super::OctetKind::Bytes => 2,
                }]
                .is_some()
        })
    }
    pub(in super::super) fn partial_register(&mut self, wire: &[u8]) -> Result<i64> {
        let budget = WorkBudget::new(self.ownership_work.min(MAX_CALL_WORK as u64) as usize)?;
        let result = self.partial_register_inner(wire);
        self.ownership_work -= budget.consumed() as u64;
        drop(budget);
        result
    }
    fn partial_register_inner(&mut self, wire: &[u8]) -> Result<i64> {
        charge_work(wire.len())?;
        if let Some(p) = &self.partial {
            return if p.records.is_none() && p.descriptor.wire == wire {
                Ok(1)
            } else {
                Err(BAD)
            };
        }
        // Registration is an entry-only transition: retired legacy slot issuance
        // also forbids mixing the token domains, even when payloads are gone.
        if !self.slots.is_empty() || self.handles != 0 {
            return Err(BAD);
        }
        let descriptor = Descriptor::decode(wire)?;
        let owners = Owners::new()?;
        if owners.metadata(MAX_HANDLES)? > MAX_METADATA {
            return Err(LIMIT);
        }
        self.partial = Some(PartialState {
            descriptor,
            owners,
            records: None,
        });
        Ok(1)
    }
    pub(in super::super) fn partial_register_views(
        &mut self,
        wire: &[u8],
        max_bytes: usize,
        max_owners: usize,
        max_views: usize,
        max_work: u64,
    ) -> Result<i64> {
        if self.partial.is_some() || !self.slots.is_empty() {
            return Err(BAD);
        }
        if max_bytes > super::MAX_BYTES
            || max_owners > MAX_HANDLES
            || max_views == 0
            || max_views > 1024
            || max_work > DEFAULT_WORK
        {
            return Err(LIMIT);
        }
        if !self.slots.is_empty() {
            return Err(BAD);
        }
        // Reserve every fallible view-control allocation before authority publication.
        self.enable_octet_views(max_views)?;
        match self.partial_register(wire) {
            Ok(context)
                if self
                    .partial
                    .as_ref()
                    .is_some_and(|p| p.descriptor.version == 2) =>
            {
                self.max_bytes = max_bytes;
                self.max_handles = max_owners;
                self.octet_work = max_work;
                Ok(context)
            }
            _ => {
                self.views = None;
                self.partial = None;
                Err(BAD)
            }
        }
    }
    pub(in super::super) fn live_partial_roots(&self) -> usize {
        self.partial.as_ref().map_or(0, |p| p.owners.live)
    }
    pub(in super::super) fn partial_transaction(&mut self, wire: &mut [u8]) -> Result<()> {
        self.partial.as_ref().ok_or(BAD)?;
        let available = self.ownership_work.min(MAX_CALL_WORK as u64) as usize;
        let work_budget = WorkBudget::new(available)?;
        let result = self.partial_transaction_inner(wire);
        let consumed = work_budget.consumed();
        self.ownership_work -= consumed as u64;
        drop(work_budget);
        result
    }
    fn partial_transaction_inner(&mut self, wire: &mut [u8]) -> Result<()> {
        let _scratch_budget = ScratchBudget::new()?;
        charge_work(1)?;
        let mut request = Request::decode(wire)?;
        let view_authority = (request.token < 0).then_some(request.token);
        if view_authority.is_some() && !matches!(request.opcode, 2..=4 | 8) {
            return Err(BAD);
        }
        if request.token != 0
            && !(request.opcode == 7
                && request.token > 0
                && self.returned_footprint(request.token).is_err())
        {
            request.token =
                self.returned_check_path(request.token, &request.path, request.opcode != 8)?;
        }
        for operand in &request.operands {
            if operand.token < 0 {
                return Err(BAD);
            }
            if operand.token != 0 {
                self.returned_access(operand.token, true)?;
            }
        }
        let p = self.partial.as_mut().ok_or(BAD)?;
        if request.context != 1 {
            return Err(BAD);
        }
        let descriptor = &p.descriptor;
        if request.version != descriptor.version {
            return Err(BAD);
        }
        let root_type = descriptor.ty(request.descriptor)?;
        let root_fields = root_type.count;
        if root_type.kind != 1 || !root_type.owned {
            return Err(BAD);
        }
        // ACCESS needs fixed leaf observation storage, not a duplicate of every
        // live root and mask. An unrelated owner's metadata cannot block reads.
        if request.opcode == 8 {
            if !request.operands.is_empty() {
                return Err(BAD);
            }
            let p = self.partial.as_ref().unwrap();
            let index = p
                .owners
                .live_root(request.token, request.descriptor, request.revision)?;
            let empty = Leaf {
                family: 0,
                generation: 0,
                event: 0,
                live: false,
                parent: None,
            };
            let mut leaf_storage = [empty; MAX_HANDLES];
            for (i, slot) in self.slots.iter().enumerate() {
                leaf_storage[i] = Leaf {
                    family: slot.values.as_ref().map_or(0, |v| v.family()),
                    generation: slot.generation,
                    event: slot.owner_order,
                    live: slot.values.is_some(),
                    parent: slot.attachment,
                };
            }
            let leaves = &leaf_storage[..self.slots.len()];
            let target = p
                .owners
                .target(&p.descriptor, leaves, index, &request.path)?;
            check_facts(&p.owners.roots[target.root], &target.path, true)?;
            match p.descriptor.kind(target.descriptor)? {
                2 => {
                    let member = if target.path.is_empty() {
                        Member::Root(target.root)
                    } else {
                        p.owners
                            .member(leaves, target.root, *target.path.last().ok_or(BAD)?, 2)?
                    };
                    let Member::Root(top) = member else {
                        return Err(BAD);
                    };
                    p.owners.complete_subtree(&p.descriptor, leaves, top)?;
                }
                1 => {
                    p.owners
                        .member(leaves, target.root, *target.path.last().ok_or(BAD)?, 1)?;
                }
                _ => {}
            }
            let output = Output {
                root: request.token,
                revision: request.revision,
                extracted: 0,
                extracted_revision: 0,
                rows: Vec::new(),
            };
            write_output(wire, &request, &output);
            return Ok(());
        }
        if request.opcode == 1
            && let Some(records) = &self.partial.as_ref().unwrap().records
        {
            let owners = &self.partial.as_ref().unwrap().owners;
            let index = owners.free.last().copied().unwrap_or(owners.roots.len());
            if !records.reserved(index, request.descriptor) {
                return Err(BAD);
            }
        }
        let mut stage = Stage::new(self)?;
        let d = &self.partial.as_ref().unwrap().descriptor;
        let mut output = Output {
            root: 0,
            revision: 0,
            extracted: 0,
            extracted_revision: 0,
            rows: Vec::new(),
        };
        let mut seen_roots = [false; MAX_ROOTS];
        let mut seen_leaves = [false; MAX_HANDLES];
        if request.opcode == 1 {
            if request.token != 0
                || request.revision != 0
                || !request.path.is_empty()
                || request.operands.len() != root_fields
            {
                return Err(BAD);
            }
            if stage.owners.live == MAX_ROOTS {
                return Err(LIMIT);
            }
            let mut fields = vec_with(0)?;
            let mut incoming = vec_with(0)?;
            for (field, operand) in request.operands.iter().enumerate() {
                let row = d.child(request.descriptor, field as u32)?;
                let member = stage.operand(d, *operand, row, &mut seen_roots, &mut seen_leaves)?;
                let begin = incoming.len();
                if let Some(m) = member {
                    stage
                        .owners
                        .subtree(d, &stage.leaves, m, true, &mut incoming, 0)?;
                }
                if member.is_some() {
                    push(&mut fields, (field as u32, member, begin, incoming.len()))?;
                }
            }
            if incoming.len() > request.capacity {
                return Err(LIMIT);
            }
            let event = stage.event()?;
            let (index, generation) = if let Some(i) = stage.owners.free.pop() {
                (i, next_generation(stage.owners.roots[i].generation)?)
            } else {
                (stage.owners.roots.len(), 1)
            };
            let mut issued = if index < stage.owners.roots.len() {
                std::mem::take(&mut stage.owners.roots.make_mut(index)?.issued)
            } else {
                vec_with(0)?
            };
            if let Some(last) = issued
                .last_mut()
                .filter(|last| last.descriptor == request.descriptor)
            {
                last.last = generation;
            } else {
                push(
                    &mut issued,
                    Issuance {
                        first: generation,
                        last: generation,
                        descriptor: request.descriptor,
                    },
                )?;
            }
            let root = Root {
                issued,
                generation,
                revision: 1,
                event,
                descriptor: request.descriptor,
                live: true,
                parent: None,
                facts: Vec::new(),
            };
            stage.owners.roots.replace(index, root)?;
            stage.owners.live += 1;
            for (field, member, begin, end) in fields {
                if let Some(m) = member {
                    stage.attachment(m, Some(Attachment::new(index, field)))?;
                    stage.renew(d, &incoming[begin..end], event)?;
                }
            }
            output.root = root_token(index, generation);
            output.revision = 1;
        } else {
            if request.token == 0 || request.revision == 0 {
                return Err(BAD);
            }
            let index =
                match stage
                    .owners
                    .live_root(request.token, request.descriptor, request.revision)
                {
                    Ok(i) => i,
                    Err(error) if request.opcode == 7 => {
                        if !request.path.is_empty() || !request.operands.is_empty() {
                            return Err(BAD);
                        }
                        let (i, generation) = root_identity(request.token)?;
                        let root = stage.owners.roots.get(i).ok_or(BAD)?;
                        // Slot descriptors may change when reused. Authentic retired
                        // tokens need issuance type history, rather than current type.
                        if generation < root.generation
                            || (generation == root.generation && !root.live)
                        {
                            if !self.retired_root_type(i, generation, request.descriptor)? {
                                return Err(BAD);
                            }
                            return Ok(());
                        }
                        return Err(error);
                    }
                    Err(error) => return Err(error),
                };
            stage.owners.chain(index)?;
            output.root = request.token;
            output.revision = request.revision;
            match request.opcode {
                2..=4 => {
                    // Retained exclusive controls authorize this selected suffix;
                    // they neither detach nor transfer the attached receiver.
                    if stage.owners.roots[index].parent.is_some() && view_authority.is_none() {
                        return Err(BAD);
                    }
                    if request.path.is_empty()
                        || request.operands.len() != usize::from(request.opcode != 2)
                    {
                        return Err(BAD);
                    }
                    let target = stage
                        .owners
                        .target(d, &stage.leaves, index, &request.path)?;
                    let kind = d.kind(target.descriptor)?;
                    if request.opcode == 3 {
                        if !genuinely_absent(&stage.owners.roots[target.root], &target.path)? {
                            return Err(BAD);
                        }
                    } else {
                        check_facts(&stage.owners.roots[target.root], &target.path, true)?;
                    }
                    // Refinement of frozen ABI: changed containing ancestors
                    // return revision-only rows (equal old/new token). Siblings
                    // retain their exact token, revision, event and allocation.
                    for ancestor in &target.ancestors {
                        let root = stage.owners.roots.make_mut(*ancestor)?;
                        root.revision = next_revision(root.revision)?;
                        if *ancestor != index {
                            let token = root_token(*ancestor, root.generation);
                            push(
                                &mut stage.rows,
                                Row {
                                    kind: 2,
                                    descriptor: root.descriptor,
                                    old: token,
                                    new: token,
                                    revision: root.revision,
                                },
                            )?;
                        }
                    }
                    let new_revision = stage.owners.roots[index].revision;
                    let mut old = vec_with(0)?;
                    if request.opcode != 3 && kind != 0 {
                        let member = stage.owners.member(
                            &stage.leaves,
                            target.root,
                            *target.path.last().ok_or(BAD)?,
                            kind,
                        )?;
                        stage
                            .owners
                            .subtree(d, &stage.leaves, member, false, &mut old, 0)?;
                    }
                    if request.opcode == 2 {
                        if old.len() > request.capacity {
                            return Err(LIMIT);
                        }
                        if let Some(&top) = old.first() {
                            let event = stage.event()?;
                            stage.renew(d, &old, event)?;
                            stage.attachment(top, None)?;
                            match top {
                                Member::Root(i) => {
                                    output.extracted =
                                        root_token(i, stage.owners.roots[i].generation);
                                    output.extracted_revision = stage.owners.roots[i].revision;
                                }
                                Member::Leaf(i) => {
                                    output.extracted = leaf_token(i, stage.leaves[i].generation)
                                }
                            }
                        }
                        // Taking a Copy subtree replaces all its narrower holes.
                        let facts = &mut stage.owners.roots.make_mut(target.root)?.facts;
                        facts.retain(|f| !f.path.starts_with(&target.path));
                        push(
                            facts,
                            Fact {
                                path: copy_vec(&target.path)?,
                                present: false,
                                readable: false,
                            },
                        )?;
                    } else {
                        let mut incoming = vec_with(0)?;
                        let operand = request.operands[0];
                        let member = stage.operand(
                            d,
                            operand,
                            target.descriptor,
                            &mut seen_roots,
                            &mut seen_leaves,
                        )?;
                        if let Some(m) = member {
                            stage
                                .owners
                                .subtree(d, &stage.leaves, m, true, &mut incoming, 0)?;
                        }
                        if incoming.len() > request.capacity {
                            return Err(LIMIT);
                        }
                        if let Some(m) = member {
                            let field = *target.path.last().ok_or(BAD)?;
                            let event = stage.owners.roots[index].event;
                            stage.attachment(m, Some(Attachment::new(target.root, field)))?;
                            stage.renew(d, &incoming, event)?;
                        }
                        stage
                            .owners
                            .roots
                            .make_mut(target.root)?
                            .facts
                            .retain(|f| !f.path.starts_with(&target.path));
                        if request.opcode == 4 {
                            stage.destroy(&old)?;
                        }
                    }
                    output.revision = new_revision;
                }
                5..=7 => {
                    if !request.path.is_empty()
                        || !request.operands.is_empty()
                        || stage.owners.roots[index].parent.is_some()
                    {
                        return Err(BAD);
                    }
                    let mut members = vec_with(0)?;
                    stage.owners.subtree(
                        d,
                        &stage.leaves,
                        Member::Root(index),
                        false,
                        &mut members,
                        0,
                    )?;
                    if request.opcode == 5 {
                        if members.len() > request.capacity {
                            return Err(LIMIT);
                        }
                        let event = stage.event()?;
                        stage.renew(d, &members, event)?;
                        output.root = root_token(index, stage.owners.roots[index].generation);
                        output.revision = stage.owners.roots[index].revision;
                    } else {
                        stage.destroy(&members)?;
                        output.root = 0;
                        output.revision = 0;
                    }
                }
                _ => return Err(BAD),
            }
        }
        if self.views.is_some() {
            charge_work(self.slots.len())?;
            for (index, leaf) in stage.leaves.iter().enumerate() {
                let slot = &self.slots[index];
                if self.octet_origin_is_borrowed(index)
                    && (!leaf.live
                        || leaf.generation != slot.generation
                        || leaf.parent != slot.attachment)
                {
                    return Err(BAD);
                }
            }
        }
        let metadata = stage.verify_limits()?;
        output.rows = std::mem::take(&mut stage.rows);
        if output.rows.len() > request.capacity {
            return Err(LIMIT);
        }
        if let Some(view) = view_authority {
            output.root = view;
        }
        // Publication is infallible: all memory, generations, revisions, rows,
        // history capacity and write ranges have been checked and reserved.
        let commit = stage.into_commit(metadata);
        self.commit_partial(commit);
        if matches!(request.opcode, 1..=5)
            && let Some(records) = self.partial.as_mut().unwrap().records.as_mut()
        {
            let target = if matches!(request.opcode, 1 | 5) {
                output.root
            } else {
                request.token
            };
            let (index, _) = root_identity(target)?;
            records.publication(index, output.root, request.descriptor, &request.path);
        }
        write_output(wire, &request, &output);
        Ok(())
    }
    fn retired_root_type(&self, index: usize, generation: i64, descriptor: u32) -> Result<bool> {
        let p = self.partial.as_ref().unwrap();
        charge_work(
            p.owners
                .roots
                .get(index)
                .map_or(0, |root| root.issued.len()),
        )?;
        Ok(p.owners.roots.get(index).is_some_and(|r| {
            r.issued.iter().any(|issue| {
                issue.descriptor == descriptor
                    && generation >= issue.first
                    && generation <= issue.last
            })
        }))
    }
    fn commit_partial(&mut self, stage: Commit) {
        #[cfg(test)]
        let _allocation_guard = allocation_probe::NoAlloc::new();
        for member in &stage.destroyed {
            if let Member::Root(index) = *member
                && let Some(records) = self.partial.as_mut().unwrap().records.as_mut()
            {
                records.retire(index);
            }
            if let Member::Leaf(i) = *member {
                let values = self.slots[i].values.take().unwrap();
                let bytes = values.byte_len();
                self.bytes -= bytes;
                self.handles -= 1;
                self.free.push(i);
                drop(values);
                self.observe_release(bytes);
            }
        }
        for (i, leaf) in stage.leaves.iter().enumerate() {
            let slot = &mut self.slots[i];
            slot.generation = leaf.generation;
            slot.owner_order = leaf.event;
            slot.attachment = leaf.parent;
        }
        self.next_order = stage.next_event;
        let owners = &mut self.partial.as_mut().unwrap().owners;
        for (index, root) in stage.changes {
            if index == owners.roots.len() {
                owners.roots.push(root);
            } else {
                owners.roots[index] = root;
            }
        }
        owners.free = stage.free;
        owners.live = stage.live;
        owners.bytes = stage.metadata;
    }
    pub(super) fn partial_drain_with(&mut self, mut released: impl FnMut(usize)) {
        let mut indices = [0usize; MAX_HANDLES];
        let mut count = 0;
        for (i, s) in self.slots.iter().enumerate() {
            if s.values.is_some() {
                indices[count] = i;
                count += 1;
            }
        }
        indices[..count].sort_unstable_by(|a, b| {
            let pa = self.leaf_position(*a);
            let pb = self.leaf_position(*b);
            pb.0.cmp(&pa.0)
                .then_with(|| pb.1[..pb.2].cmp(&pa.1[..pa.2]))
        });
        for i in &indices[..count] {
            let slot = &mut self.slots[*i];
            if let Some(values) = slot.values.take() {
                let bytes = values.byte_len();
                self.bytes -= bytes;
                self.handles -= 1;
                slot.attachment = None;
                self.free.push(*i);
                drop(values);
                self.observe_release(bytes);
                released(bytes);
            }
        }
        let p = self.partial.as_mut().unwrap();
        for (i, r) in p.owners.roots.iter_mut().enumerate() {
            if r.live {
                r.live = false;
                r.parent = None;
                r.facts.clear();
                p.owners.free.push(i);
            }
        }
        p.owners.live = 0;
        if let Some(records) = &mut p.records {
            records.drain();
        }
        p.owners.bytes = MAX_ROOTS * (std::mem::size_of::<Root>() + std::mem::size_of::<usize>())
            + MAX_HANDLES * std::mem::size_of::<Attachment>()
            + std::mem::size_of::<super::ReleaseTrace>();
        for root in &p.owners.roots {
            p.owners.bytes += root_extra(root).unwrap();
        }
    }
    fn leaf_position(&self, index: usize) -> (u64, [u32; MAX_DEPTH], usize) {
        let p = self.partial.as_ref().unwrap();
        let slot = &self.slots[index];
        let mut path = [0; MAX_DEPTH];
        let mut len = 0;
        let mut parent = slot.attachment;
        let mut event = slot.owner_order;
        while let Some(a) = parent {
            if len == MAX_DEPTH {
                break;
            }
            path[len] = a.field;
            len += 1;
            let r = &p.owners.roots[a.index()];
            event = r.event;
            parent = r.parent;
        }
        path[..len].reverse();
        (event, path, len)
    }
}
fn write_output(wire: &mut [u8], request: &Request, output: &Output) {
    fn w64(b: &mut [u8], at: usize, value: u64) {
        b[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }
    fn w32(b: &mut [u8], at: usize, value: u32) {
        b[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    w64(wire, 72, output.root as u64);
    w64(wire, 80, output.revision);
    w64(wire, 88, output.extracted as u64);
    w64(wire, 96, output.extracted_revision);
    w32(wire, 104, output.rows.len() as u32);
    for (n, row) in output.rows.iter().enumerate() {
        let at = request.result_offset + n * 32;
        w32(wire, at, row.kind);
        w32(wire, at + 4, row.descriptor);
        w64(wire, at + 8, row.old as u64);
        w64(wire, at + 16, row.new as u64);
        w64(wire, at + 24, row.revision);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const I64: u32 = 0;
    const BUFFER: u32 = 1;
    const EMPTY: u32 = 2;
    const COPY: u32 = 3;
    const INNER: u32 = 4;
    const OUTER: u32 = 5;
    fn w16(b: &mut [u8], at: usize, value: u16) {
        b[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    fn w32(b: &mut [u8], at: usize, value: u32) {
        b[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn w64(b: &mut [u8], at: usize, value: u64) {
        b[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }
    fn table() -> Vec<u8> {
        let fields: &[&[u32]] = &[
            &[],
            &[],
            &[],
            &[I64, EMPTY],
            &[BUFFER, COPY],
            &[INNER, BUFFER, COPY],
        ];
        let mut b = vec![0; 64 + fields.len() * 48 + 7 * 8];
        let len = b.len() as u32;
        w32(&mut b, 0, 0x3154504b);
        w16(&mut b, 4, 1);
        w32(&mut b, 8, len);
        w32(&mut b, 12, 6);
        w32(&mut b, 16, 7);
        w32(&mut b, 20, 64);
        w32(&mut b, 24, 64 + 6 * 48);
        b[32..64].fill(9);
        let mut edge = 0;
        for (n, fs) in fields.iter().enumerate() {
            let at = 64 + n * 48;
            b[at] = n as u8 + 1;
            w32(&mut b, at + 32, u32::from(n >= 2));
            w32(
                &mut b,
                at + 36,
                if n == 0 {
                    1
                } else if n == 1 {
                    6
                } else {
                    0
                },
            );
            w32(&mut b, at + 40, if n < 2 { 0 } else { edge as u32 });
            w32(&mut b, at + 44, fs.len() as u32);
            for child in *fs {
                let e = 64 + 6 * 48 + edge * 8;
                w32(&mut b, e, n as u32);
                w32(&mut b, e + 4, *child);
                edge += 1;
            }
        }
        b
    }
    fn heap() -> Heap {
        let mut h = Heap::new().unwrap();
        assert_eq!(h.partial_register(&table()), Ok(1));
        h
    }
    fn typed_table() -> Vec<u8> {
        let mut b = vec![0; 64 + 4 * 48 + 2 * 8];
        let len = b.len() as u32;
        for (at, value) in [
            (0, 0x3254504b),
            (8, len),
            (12, 4),
            (16, 2),
            (20, 64),
            (24, 256),
        ] {
            w32(&mut b, at, value);
        }
        w16(&mut b, 4, 2);
        for n in 0..4 {
            let at = 64 + n * 48;
            b[at] = n as u8 + 1;
            w32(
                &mut b,
                at + 32,
                match n {
                    0 => 2,
                    1 => 3,
                    2 => 1,
                    _ => 0,
                },
            );
            w32(&mut b, at + 36, if n == 3 { 6 } else { 0 });
            if n == 2 {
                w32(&mut b, at + 44, 2);
            }
        }
        w32(&mut b, 256, 2);
        w32(&mut b, 260, 0);
        w32(&mut b, 264, 2);
        w32(&mut b, 268, 1);
        b
    }
    fn typed_wire(
        opcode: u16,
        row: u32,
        token: i64,
        revision: u64,
        path: &[u32],
        operands: &[Operand],
    ) -> Vec<u8> {
        let mut b = wire(opcode, row, token, revision, path, operands, 8);
        w32(&mut b, 0, 0x3258504b);
        w16(&mut b, 4, 2);
        b
    }
    #[test]
    fn typed_descriptor_keeps_old_version_closed_and_rejects_mixed_headers() {
        let good = typed_table();
        let mut h = Heap::new().unwrap();
        assert_eq!(h.partial_register(&good), Ok(1));
        for (magic, version) in [(0x3154504b, 1), (0x3154504b, 2), (0x3254504b, 1)] {
            let mut bad = good.clone();
            w32(&mut bad, 0, magic);
            w16(&mut bad, 4, version);
            assert_eq!(Heap::new().unwrap().partial_register(&bad), Err(BAD));
        }
    }
    #[test]
    fn typed_record_validates_physical_leaf_family_before_any_transaction_effect() {
        use super::super::OctetKind;
        let mut h = Heap::new().unwrap();
        h.partial_register(&typed_table()).unwrap();
        let text = h
            .allocate_octets(OctetKind::Text, "İ😀".as_bytes())
            .unwrap();
        let bytes = h.allocate_octets(OctetKind::Bytes, &[255, 0]).unwrap();
        let numeric = h.allocate(1).unwrap();
        for wrong in [bytes, numeric] {
            let inputs = [
                Operand {
                    kind: 1,
                    descriptor: 0,
                    token: wrong,
                    revision: 0,
                },
                Operand {
                    kind: 1,
                    descriptor: 1,
                    token: bytes,
                    revision: 0,
                },
            ];
            let mut b = typed_wire(1, 2, 0, 0, &[], &inputs);
            let original = b.clone();
            let event = h.next_order;
            assert_eq!(h.partial_transaction(&mut b), Err(BAD));
            assert_eq!(b, original);
            assert_eq!(h.next_order, event);
        }
        let inputs = [
            Operand {
                kind: 1,
                descriptor: 0,
                token: text,
                revision: 0,
            },
            Operand {
                kind: 1,
                descriptor: 1,
                token: bytes,
                revision: 0,
            },
        ];
        let mut b = typed_wire(1, 2, 0, 0, &[], &inputs);
        h.partial_transaction(&mut b).unwrap();
        let root = u64_at(&b, 72).unwrap() as i64;
        let revision = u64_at(&b, 80).unwrap();
        let mut take = typed_wire(2, 2, root, revision, &[0], &[]);
        h.partial_transaction(&mut take).unwrap();
        let extracted = u64_at(&take, 88).unwrap() as i64;
        assert_eq!(h.octet_len(extracted, OctetKind::Text), Ok(6));
        h.octet_drop(extracted, OctetKind::Text, false).unwrap();
        let mut released = Vec::new();
        h.drain_with(|n| released.push(n));
        // The record is constructed after the numeric owner; its retained Bytes child drains first.
        assert_eq!(released, [2, 8]);
        assert_eq!(
            (h.live_bytes(), h.live_handles(), h.live_partial_roots()),
            (0, 0, 0)
        );
    }
    #[test]
    fn typed_leaf_cannot_be_created_as_a_record_root() {
        let mut h = Heap::new().unwrap();
        h.partial_register(&typed_table()).unwrap();
        for row in [0, 1, 3] {
            let mut b = typed_wire(1, row, 0, 0, &[], &[]);
            let before = b.clone();
            assert_eq!(h.partial_transaction(&mut b), Err(BAD));
            assert_eq!(b, before);
            assert_eq!(h.live_partial_roots(), 0);
        }
    }
    #[test]
    fn typed_transactions_do_not_accept_previous_wire_authority() {
        let mut h = Heap::new().unwrap();
        h.partial_register(&typed_table()).unwrap();
        let mut old = wire(1, 2, 0, 0, &[], &[], 8);
        let before = old.clone();
        assert_eq!(h.partial_transaction(&mut old), Err(BAD));
        assert_eq!(old, before);
    }
    #[test]
    fn typed_take_convert_wrong_install_restore_replace_and_drop_keep_exact_facts() {
        use super::super::OctetKind;
        let mut h = Heap::with_limits(12, 4).unwrap();
        h.partial_register(&typed_table()).unwrap();
        h.release_trace_begin();
        let text = h
            .allocate_octets(OctetKind::Text, "İ😀".as_bytes())
            .unwrap();
        let bytes = h.allocate_octets(OctetKind::Bytes, &[255, 0]).unwrap();
        let leaf = |descriptor, token| Operand {
            kind: 1,
            descriptor,
            token,
            revision: 0,
        };
        let mut create = typed_wire(1, 2, 0, 0, &[], &[leaf(0, text), leaf(1, bytes)]);
        h.partial_transaction(&mut create).unwrap();
        let root = u64_at(&create, 72).unwrap() as i64;
        let revision = u64_at(&create, 80).unwrap();
        let mut take = typed_wire(2, 2, root, revision, &[0], &[]);
        h.partial_transaction(&mut take).unwrap();
        let extracted = u64_at(&take, 88).unwrap() as i64;
        let revision = u64_at(&take, 80).unwrap();
        let results = u32_at(&take, 64).unwrap() as usize;
        assert_eq!(u32_at(&take, results + 4), Ok(0));
        h.octet_convert(extracted, OctetKind::Text).unwrap();
        let mut wrong = typed_wire(3, 2, root, revision, &[0], &[leaf(0, extracted)]);
        let old_wire = wrong.clone();
        let state = snapshot(&h);
        assert_eq!(h.partial_transaction(&mut wrong), Err(BAD));
        assert_eq!(wrong, old_wire);
        assert_eq!(snapshot(&h), state);
        h.octet_convert(extracted, OctetKind::Bytes).unwrap();
        let mut init = typed_wire(3, 2, root, revision, &[0], &[leaf(0, extracted)]);
        h.partial_transaction(&mut init).unwrap();
        assert_eq!(h.octet_len(extracted, OctetKind::Text), Err(BAD));
        let revision = u64_at(&init, 80).unwrap();
        let incoming = h
            .allocate_octets(OctetKind::Bytes, &[128, 255, 0, 42])
            .unwrap();
        assert_eq!(h.live_bytes(), 12);
        let mut replace = typed_wire(4, 2, root, revision, &[1], &[leaf(1, incoming)]);
        h.partial_transaction(&mut replace).unwrap();
        assert_eq!(h.live_bytes(), 10);
        assert_eq!(h.release_trace_bytes_at(0), 2);
        let revision = u64_at(&replace, 80).unwrap();
        let mut drop = typed_wire(6, 2, root, revision, &[], &[]);
        h.partial_transaction(&mut drop).unwrap();
        assert_eq!(
            (h.live_bytes(), h.live_handles(), h.live_partial_roots()),
            (0, 0, 0)
        );
        assert_eq!(
            (0..h.release_trace_count())
                .map(|i| h.release_trace_bytes_at(i as i64))
                .collect::<Vec<_>>(),
            [2, 4, 6]
        );
    }
    fn copy(row: u32) -> Operand {
        Operand {
            kind: 0,
            descriptor: row,
            token: 0,
            revision: 0,
        }
    }
    fn buffer(token: i64) -> Operand {
        Operand {
            kind: 1,
            descriptor: BUFFER,
            token,
            revision: 0,
        }
    }
    fn record(row: u32, token: i64, revision: u64) -> Operand {
        Operand {
            kind: 2,
            descriptor: row,
            token,
            revision,
        }
    }
    fn wire(
        opcode: u16,
        row: u32,
        token: i64,
        revision: u64,
        path: &[u32],
        operands: &[Operand],
        capacity: usize,
    ) -> Vec<u8> {
        let po = if path.is_empty() { 0 } else { 128 };
        let mut cursor = 128 + path.len() * 4;
        cursor = (cursor + 7) & !7;
        let oo = if operands.is_empty() { 0 } else { cursor };
        cursor += operands.len() * 24;
        let ro = if capacity == 0 { 0 } else { cursor };
        cursor += capacity * 32;
        let mut b = vec![0; cursor];
        w32(&mut b, 0, 0x3158504b);
        w16(&mut b, 4, 1);
        w16(&mut b, 6, opcode);
        w32(&mut b, 8, cursor as u32);
        w64(&mut b, 16, 1);
        w32(&mut b, 24, row);
        w32(&mut b, 28, capacity as u32);
        w64(&mut b, 32, token as u64);
        w64(&mut b, 40, revision);
        w32(&mut b, 48, po as u32);
        w32(&mut b, 52, path.len() as u32);
        w32(&mut b, 56, oo as u32);
        w32(&mut b, 60, operands.len() as u32);
        w32(&mut b, 64, ro as u32);
        for (n, p) in path.iter().enumerate() {
            w32(&mut b, po + n * 4, *p);
        }
        for (n, o) in operands.iter().enumerate() {
            let at = oo + n * 24;
            w32(&mut b, at, o.kind);
            w32(&mut b, at + 4, o.descriptor);
            w64(&mut b, at + 8, o.token as u64);
            w64(&mut b, at + 16, o.revision);
        }
        if capacity != 0 {
            b[ro..].fill(0xaa);
        }
        b
    }
    fn transact(
        h: &mut Heap,
        opcode: u16,
        row: u32,
        token: i64,
        revision: u64,
        path: &[u32],
        operands: &[Operand],
    ) -> Output {
        let mut b = wire(opcode, row, token, revision, path, operands, 8);
        h.partial_transaction(&mut b).unwrap();
        let count = u32_at(&b, 104).unwrap() as usize;
        let ro = u32_at(&b, 64).unwrap() as usize;
        let rows = (0..count)
            .map(|n| {
                let at = ro + n * 32;
                Row {
                    kind: u32_at(&b, at).unwrap(),
                    descriptor: u32_at(&b, at + 4).unwrap(),
                    old: u64_at(&b, at + 8).unwrap() as i64,
                    new: u64_at(&b, at + 16).unwrap() as i64,
                    revision: u64_at(&b, at + 24).unwrap(),
                }
            })
            .collect();
        Output {
            root: u64_at(&b, 72).unwrap() as i64,
            revision: u64_at(&b, 80).unwrap(),
            extracted: u64_at(&b, 88).unwrap() as i64,
            extracted_revision: u64_at(&b, 96).unwrap(),
            rows,
        }
    }
    fn inner(h: &mut Heap, length: i64) -> Output {
        let leaf = h.allocate(length).unwrap();
        transact(h, 1, INNER, 0, 0, &[], &[buffer(leaf), copy(COPY)])
    }
    fn outer(h: &mut Heap) -> Output {
        let child = inner(h, 1);
        let leaf = h.allocate(2).unwrap();
        transact(
            h,
            1,
            OUTER,
            0,
            0,
            &[],
            &[
                record(INNER, child.root, child.revision),
                buffer(leaf),
                copy(COPY),
            ],
        )
    }
    fn snapshot(h: &Heap) -> String {
        format!(
            "{:?}|{}|{}|{}|{:?}|{:?}|{}|{}|{:?}",
            h.partial.as_ref().map(|p| (&p.descriptor, &p.owners)),
            h.bytes,
            h.handles,
            h.next_order,
            h.free,
            h.slots
                .iter()
                .map(|s| (s.generation, s.owner_order, s.attachment, &s.values))
                .collect::<Vec<_>>(),
            h.trace.count,
            h.trace.overflow,
            &h.trace.bytes[..h.trace.count]
        )
    }
    fn fails(h: &mut Heap, mut b: Vec<u8>, error: i32) {
        let before = snapshot(h);
        let scratch = b.clone();
        let work = h.ownership_work;
        assert_eq!(h.partial_transaction(&mut b), Err(error));
        assert_eq!(snapshot(h), before);
        assert_eq!(b, scratch);
        assert!(h.ownership_work < work || work == 0);
    }
    #[test]
    fn exact_rows_take_holes_init_and_stable_sibling_handles() {
        let mut h = heap();
        let initial = inner(&mut h, 1);
        let old = initial.rows[0].new;
        assert_eq!(initial.root, ROOT_TAG | 4096);
        assert_eq!(
            initial.rows,
            [Row {
                kind: 1,
                descriptor: BUFFER,
                old: 4096,
                new: 8192,
                revision: 0
            }]
        );
        let taken = transact(&mut h, 2, INNER, initial.root, 1, &[0], &[]);
        assert_eq!(taken.root, initial.root);
        assert_eq!(taken.revision, 2);
        assert_eq!(taken.extracted, 12288);
        assert_eq!(
            taken.rows,
            [Row {
                kind: 1,
                descriptor: BUFFER,
                old,
                new: 12288,
                revision: 0
            }]
        );
        fails(&mut h, wire(8, INNER, taken.root, 2, &[], &[], 0), BAD);
        transact(&mut h, 8, INNER, taken.root, 2, &[1, 0], &[]);
        let moved = transact(&mut h, 5, INNER, taken.root, 2, &[], &[]);
        assert_eq!(moved.rows.len(), 1);
        assert_eq!(moved.rows[0].kind, 2);
        assert_eq!(h.live_partial_roots(), 1);
        fails(
            &mut h,
            wire(3, INNER, moved.root, 3, &[1], &[copy(COPY)], 0),
            BAD,
        );
        let filled = transact(
            &mut h,
            3,
            INNER,
            moved.root,
            3,
            &[0],
            &[buffer(taken.extracted)],
        );
        assert_eq!(filled.revision, 4);
        assert_eq!(h.length(taken.extracted), Err(BAD));
        transact(&mut h, 8, INNER, filled.root, 4, &[], &[]);
        transact(&mut h, 6, INNER, filled.root, 4, &[], &[]);
        assert_eq!(
            (h.live_partial_roots(), h.live_handles(), h.live_bytes()),
            (0, 0, 0)
        );
    }
    #[test]
    fn nested_membership_sibling_views_and_revision_only_ancestor_rows() {
        let mut h = heap();
        let owner = outer(&mut h);
        let child = owner.rows[0];
        let nested_leaf = owner.rows[1].new;
        let sibling = owner.rows[2].new;
        assert_eq!(child.kind, 2);
        assert_eq!(owner.rows[1].kind, 1);
        assert_eq!(owner.rows[2].kind, 1);
        fails(
            &mut h,
            wire(5, INNER, child.new, child.revision, &[], &[], 8),
            BAD,
        );
        assert_eq!(h.move_owner(nested_leaf), Err(BAD));
        assert_eq!(h.drop_owner(sibling, false), Err(BAD));
        let taken_sibling = transact(&mut h, 2, OUTER, owner.root, 1, &[1], &[]);
        transact(&mut h, 8, INNER, child.new, child.revision, &[0], &[]); // unrelated ancestor revision preserves child
        let incoming = h.allocate(3).unwrap();
        let init = transact(
            &mut h,
            3,
            OUTER,
            owner.root,
            taken_sibling.revision,
            &[1],
            &[buffer(incoming)],
        );
        assert_eq!(h.length(nested_leaf), Ok(1));
        let take = transact(&mut h, 2, OUTER, owner.root, init.revision, &[0, 0], &[]);
        assert_eq!(take.rows.len(), 2);
        assert_eq!(
            take.rows[0],
            Row {
                kind: 2,
                descriptor: INNER,
                old: child.new,
                new: child.new,
                revision: child.revision + 1
            }
        );
        assert_eq!(take.rows[1].old, nested_leaf);
        assert_eq!(take.rows[1].new, take.extracted);
        fails(
            &mut h,
            wire(8, INNER, child.new, child.revision, &[1], &[], 0),
            BAD,
        );
        transact(&mut h, 8, INNER, child.new, child.revision + 1, &[1], &[]);
        fails(
            &mut h,
            wire(8, OUTER, owner.root, take.revision, &[0], &[], 0),
            BAD,
        );
    }
    #[test]
    fn copy_empty_holes_are_real_and_readability_is_distinct_from_presence() {
        let mut h = heap();
        let owner = inner(&mut h, 1);
        let taken = transact(&mut h, 2, INNER, owner.root, 1, &[1, 1], &[]);
        assert!(taken.rows.is_empty());
        assert_eq!(taken.extracted, 0);
        fails(&mut h, wire(8, INNER, owner.root, 2, &[1], &[], 0), BAD);
        transact(&mut h, 8, INNER, owner.root, 2, &[1, 0], &[]);
        let filled = transact(&mut h, 3, INNER, owner.root, 2, &[1, 1], &[copy(EMPTY)]);
        assert!(filled.rows.is_empty());
        let i = root_identity(owner.root).unwrap().0;
        h.partial.as_mut().unwrap().owners.roots[i]
            .facts
            .push(Fact {
                path: vec![0],
                present: true,
                readable: false,
            });
        fails(
            &mut h,
            wire(3, INNER, owner.root, filled.revision, &[0], &[buffer(0)], 1),
            BAD,
        );
        fails(
            &mut h,
            wire(8, INNER, owner.root, filled.revision, &[0], &[], 0),
            BAD,
        );
        transact(&mut h, 6, INNER, owner.root, filled.revision, &[], &[]);
        assert_eq!(h.live_bytes(), 0);
    }
    #[test]
    fn duplicate_wrong_context_bad_wire_second_child_and_capacity_failures_are_atomic() {
        let mut h = heap();
        let child = inner(&mut h, 1);
        let b = h.allocate(1).unwrap();
        fails(
            &mut h,
            wire(
                1,
                OUTER,
                0,
                0,
                &[],
                &[
                    record(INNER, child.root, child.revision),
                    buffer(b + (1 << SLOT_BITS)),
                    copy(COPY),
                ],
                8,
            ),
            BAD,
        );
        fails(
            &mut h,
            wire(
                1,
                OUTER,
                0,
                0,
                &[],
                &[
                    record(INNER, child.root, child.revision),
                    buffer(b),
                    copy(COPY),
                ],
                1,
            ),
            LIMIT,
        );
        let mut wrong = wire(5, INNER, child.root, 1, &[], &[], 8);
        w64(&mut wrong, 16, 42);
        fails(&mut h, wrong, BAD);
        let mut overlap = wire(3, INNER, child.root, 1, &[0], &[buffer(b)], 8);
        let off = u32_at(&overlap, 56).unwrap();
        w32(&mut overlap, 64, off);
        fails(&mut h, overlap, BAD);
        let mut reserved = wire(8, INNER, child.root, 1, &[], &[], 0);
        reserved[127] = 1;
        fails(&mut h, reserved, BAD);
        let mut bounds = wire(8, INNER, child.root, 1, &[0], &[], 0);
        w32(&mut bounds, 48, u32::MAX);
        fails(&mut h, bounds, BAD);
        fails(&mut h, wire(8, INNER, child.root, 1, &[99], &[], 0), BAD);
        fails(
            &mut h,
            wire(1, INNER, 0, 0, &[], &[buffer(b), buffer(b)], 8),
            BAD,
        );
        fails(
            &mut h,
            wire(
                4,
                INNER,
                child.root,
                1,
                &[0],
                &[record(INNER, child.root, 1)],
                8,
            ),
            BAD,
        );
    }
    #[test]
    fn replace_destroys_old_members_and_preserves_parent_event_chronology() {
        let mut h = heap();
        let owner = outer(&mut h);
        let old_child = owner.rows[0];
        let old_leaf = owner.rows[1].new;
        let sibling = owner.rows[2].new;
        let surrounding = h.allocate(3).unwrap();
        let incoming = inner(&mut h, 4);
        let replaced = transact(
            &mut h,
            4,
            OUTER,
            owner.root,
            1,
            &[0],
            &[record(INNER, incoming.root, incoming.revision)],
        );
        assert_eq!(replaced.rows.len(), 2);
        assert_eq!(h.length(old_leaf), Err(BAD));
        assert_eq!(h.length(sibling), Ok(2));
        fails(
            &mut h,
            wire(8, INNER, old_child.new, old_child.revision, &[0], &[], 0),
            BAD,
        );
        assert_eq!(h.length(surrounding), Ok(3));
        let mut bytes = Vec::new();
        h.drain_with(|n| bytes.push(n));
        assert_eq!(bytes, [24, 16, 32]); // surrounding event, outer right, outer nested left
        assert_eq!(
            (h.live_partial_roots(), h.live_handles(), h.live_bytes()),
            (0, 0, 0)
        );
        h.drain_with(|_| panic!("double release"));
    }
    #[test]
    fn take_nested_root_detaches_and_move_preserves_copy_holes() {
        let mut h = heap();
        let owner = outer(&mut h);
        let child = owner.rows[0];
        let sibling = owner.rows[2].new;
        let take_copy = transact(&mut h, 2, OUTER, owner.root, 1, &[2, 0], &[]);
        let taken = transact(&mut h, 2, OUTER, owner.root, take_copy.revision, &[0], &[]);
        assert_eq!(taken.rows.len(), 2);
        assert_ne!(taken.extracted, child.new);
        assert_eq!(h.length(sibling), Ok(2));
        transact(
            &mut h,
            8,
            INNER,
            taken.extracted,
            taken.extracted_revision,
            &[],
            &[],
        );
        let moved = transact(&mut h, 5, OUTER, owner.root, taken.revision, &[], &[]);
        assert_eq!(moved.rows.len(), 2);
        fails(
            &mut h,
            wire(8, OUTER, moved.root, moved.revision, &[2, 0], &[], 0),
            BAD,
        );
        fails(
            &mut h,
            wire(
                1,
                OUTER,
                0,
                0,
                &[],
                &[
                    record(INNER, taken.extracted, taken.extracted_revision),
                    buffer(sibling),
                    copy(COPY),
                ],
                8,
            ),
            BAD,
        );
    }
    #[test]
    fn generation_revision_event_metadata_payload_and_work_exhaustion_preflight() {
        let mut h = heap();
        let owner = inner(&mut h, 1);
        let i = root_identity(owner.root).unwrap().0;
        h.partial.as_mut().unwrap().owners.roots[i].revision = u64::MAX;
        fails(
            &mut h,
            wire(2, INNER, owner.root, u64::MAX, &[1], &[], 0),
            LIMIT,
        );
        h.partial.as_mut().unwrap().owners.roots[i].revision = 1;
        h.next_order = 0;
        fails(&mut h, wire(5, INNER, owner.root, 1, &[], &[], 8), LIMIT);
        h.next_order = 10;
        h.partial.as_mut().unwrap().owners.roots[i].generation = MAX_GENERATION;
        let token = root_token(i, MAX_GENERATION);
        fails(&mut h, wire(5, INNER, token, 1, &[], &[], 8), LIMIT);
        h.partial.as_mut().unwrap().owners.roots[i].generation = 1;
        h.slots[0].generation = MAX_GENERATION;
        fails(&mut h, wire(2, INNER, owner.root, 1, &[0], &[], 8), LIMIT);
        h.slots[0].generation = 2;
        h.ownership_work = 0;
        fails(&mut h, wire(8, INNER, owner.root, 1, &[1], &[], 0), LIMIT);
        let mut limited = Heap::with_limits(8, 2).unwrap();
        limited.partial_register(&table()).unwrap();
        let l = limited.allocate(1).unwrap();
        let before = snapshot(&limited);
        assert_eq!(limited.allocate(1), Err(LIMIT));
        assert_eq!(snapshot(&limited), before);
        assert_eq!(limited.length(l), Ok(1));
    }
    #[test]
    fn conditional_drop_authenticates_live_revision_and_retired_descriptor_history() {
        let mut h = heap();
        let owner = inner(&mut h, 1);
        let moved = transact(&mut h, 5, INNER, owner.root, 1, &[], &[]);
        fails(&mut h, wire(7, INNER, moved.root, 1, &[], &[], 0), BAD);
        transact(&mut h, 7, INNER, owner.root, 1, &[], &[]);
        assert_eq!(h.live_partial_roots(), 1);
        transact(&mut h, 6, INNER, moved.root, moved.revision, &[], &[]);
        let next = outer(&mut h);
        transact(&mut h, 7, INNER, moved.root, 999, &[], &[]);
        assert_eq!(h.live_partial_roots(), 2);
        fails(&mut h, wire(7, OUTER, moved.root, 2, &[], &[], 0), BAD);
        let future = next.root + (1 << SLOT_BITS);
        fails(
            &mut h,
            wire(7, OUTER, future, next.revision, &[], &[], 0),
            BAD,
        );
        fails(
            &mut h,
            wire(7, OUTER, ROOT_TAG | 4096 | 4000, next.revision, &[], &[], 0),
            BAD,
        );
    }
    #[test]
    fn registration_is_immutable_and_closed_against_cycles_duplicates_and_legacy_state() {
        let mut h = heap();
        assert_eq!(h.partial_register(&table()), Ok(1));
        let mut changed = table();
        changed[32] ^= 1;
        assert_eq!(h.partial_register(&changed), Err(BAD));
        for offset in [0, 4, 6, 8, 28] {
            let mut b = table();
            b[offset] ^= 1;
            assert!(Heap::new().unwrap().partial_register(&b).is_err());
        }
        let mut cycle = table();
        w32(&mut cycle, 64 + 6 * 48 + 3 * 8 + 4, INNER);
        assert_eq!(Heap::new().unwrap().partial_register(&cycle), Err(BAD));
        let mut duplicate = table();
        duplicate[64 + 48] = 1;
        assert_eq!(Heap::new().unwrap().partial_register(&duplicate), Err(BAD));
        let mut legacy = Heap::new().unwrap();
        let t = legacy.allocate(0).unwrap();
        legacy.drop_owner(t, false).unwrap();
        assert_eq!(legacy.partial_register(&table()), Err(BAD));
        assert_eq!(h.rekey_group(&[]), Err(BAD));
    }
    #[test]
    fn allocator_failure_at_each_preflight_allocation_preserves_whole_snapshot() {
        let mut failure_count = 0;
        let mut succeeded = false;
        for fail_at in 0..128 {
            let mut h = heap();
            let owner = outer(&mut h);
            let replacement = inner(&mut h, 4);
            let mut b = wire(
                4,
                OUTER,
                owner.root,
                1,
                &[0],
                &[record(INNER, replacement.root, 1)],
                8,
            );
            let before = snapshot(&h);
            let scratch = b.clone();
            allocation_probe::fail_after(Some(fail_at));
            let result = h.partial_transaction(&mut b);
            allocation_probe::fail_after(None);
            match result {
                Err(LIMIT) => {
                    failure_count += 1;
                    assert_eq!(snapshot(&h), before);
                    assert_eq!(b, scratch);
                }
                Ok(()) => {
                    assert!(failure_count >= 8);
                    assert_ne!(snapshot(&h), before);
                    succeeded = true;
                    break;
                }
                other => panic!("unexpected allocation result {other:?}"),
            }
        }
        assert!(failure_count >= 8);
        assert!(succeeded, "allocator sweep must reach committed result");
    }
    #[test]
    fn terminal_disposal_uses_no_allocator_even_after_failure() {
        let mut h = heap();
        let owner = outer(&mut h);
        let taken = transact(&mut h, 2, OUTER, owner.root, 1, &[0], &[]);
        let newer = h.allocate(3).unwrap();
        assert_eq!(h.length(newer), Ok(3));
        let mut observed = [0usize; MAX_HANDLES];
        let mut count = 0;
        allocation_probe::fail_after(Some(0));
        {
            let _guard = allocation_probe::NoAlloc::new();
            h.drain_with(|n| {
                observed[count] = n;
                count += 1;
            });
            h.drain_with(|_| panic!("double drain"));
        }
        allocation_probe::fail_after(None);
        assert_eq!(&observed[..count], &[24, 8, 16]);
        assert_eq!(
            (h.live_partial_roots(), h.live_handles(), h.live_bytes()),
            (0, 0, 0)
        );
        assert_eq!(h.length(taken.rows[1].new), Err(BAD));
    }
    #[test]
    fn zero_leaf_roots_reach_independent_full_quota_and_reuse_after_drain() {
        let mut h = Heap::with_limits(8, 1).unwrap();
        h.partial_register(&table()).unwrap();
        let mut leaf = h.allocate(1).unwrap();
        for expected in 1..=MAX_ROOTS {
            let created = transact(&mut h, 1, INNER, 0, 0, &[], &[buffer(leaf), copy(COPY)]);
            let taken = transact(&mut h, 2, INNER, created.root, 1, &[0], &[]);
            leaf = taken.extracted;
            assert_eq!(h.live_partial_roots(), expected);
            assert_eq!(h.live_handles(), 1);
        }
        fails(
            &mut h,
            wire(1, INNER, 0, 0, &[], &[buffer(leaf), copy(COPY)], 1),
            LIMIT,
        );
        h.drain_with(|_| {});
        assert_eq!(h.live_partial_roots(), 0);
        let created = inner(&mut h, 1);
        transact(&mut h, 8, INNER, created.root, 1, &[], &[]);
    }
    #[test]
    fn nested_revision_rows_count_against_capacity_before_any_publication() {
        let mut h = heap();
        let owner = outer(&mut h);
        fails(
            &mut h,
            wire(2, OUTER, owner.root, 1, &[0, 0], &[], 1),
            LIMIT,
        );
        let taken = transact(&mut h, 2, OUTER, owner.root, 1, &[0, 0], &[]);
        assert_eq!(taken.rows.len(), 2);
        assert_eq!(taken.rows[0].old, taken.rows[0].new);
    }
    #[test]
    fn incomplete_incoming_root_is_not_admitted_and_duplicate_root_operand_is_atomic() {
        let mut h = heap();
        let child = inner(&mut h, 1);
        let take = transact(&mut h, 2, INNER, child.root, 1, &[1, 0], &[]);
        let leaf = h.allocate(1).unwrap();
        fails(
            &mut h,
            wire(
                1,
                OUTER,
                0,
                0,
                &[],
                &[
                    record(INNER, child.root, take.revision),
                    buffer(leaf),
                    copy(COPY),
                ],
                8,
            ),
            BAD,
        );
        let mut t = table();
        w32(&mut t, 64 + 6 * 48 + 5 * 8 + 4, INNER);
        let mut h = Heap::new().unwrap();
        h.partial_register(&t).unwrap();
        let child = inner(&mut h, 1);
        fails(
            &mut h,
            wire(
                1,
                OUTER,
                0,
                0,
                &[],
                &[
                    record(INNER, child.root, 1),
                    record(INNER, child.root, 1),
                    copy(COPY),
                ],
                8,
            ),
            BAD,
        );
    }
    #[test]
    fn metadata_exhaustion_is_checked_before_cloning_and_wire_outputs_are_untouched() {
        let mut h = heap();
        let owner = inner(&mut h, 1);
        let i = root_identity(owner.root).unwrap().0;
        let facts = &mut h.partial.as_mut().unwrap().owners.roots[i].facts;
        for n in 0..(MAX_METADATA / 64) {
            facts.push(Fact {
                path: vec![1, 0, n as u32],
                present: false,
                readable: false,
            });
        }
        let p = h.partial.as_mut().unwrap();
        p.owners.bytes += root_extra(&p.owners.roots[i]).unwrap();
        fails(&mut h, wire(5, INNER, owner.root, 1, &[], &[], 8), LIMIT);
    }
    #[test]
    fn compiler_produced_descriptor_fixture_and_wire_are_compatible() {
        let fixture = include_bytes!("canonical-fixture.bin");
        let mut h = Heap::new().unwrap();
        assert_eq!(h.partial_register(fixture), Ok(1));
        let desc = &h.partial.as_ref().unwrap().descriptor;
        assert_eq!(desc.types.len(), 8);
        assert_eq!(desc.kind(0), Ok(2));
        assert_eq!(desc.kind(5), Ok(2));
        assert_eq!(desc.kind(3), Ok(1));
        let leaf = h.allocate(2).unwrap();
        let result = transact(
            &mut h,
            1,
            0,
            0,
            0,
            &[],
            &[
                Operand {
                    kind: 1,
                    descriptor: 3,
                    token: leaf,
                    revision: 0,
                },
                copy(6),
            ],
        );
        assert_eq!(
            result.rows,
            [Row {
                kind: 1,
                descriptor: 3,
                old: leaf,
                new: leaf + (1 << SLOT_BITS),
                revision: 0
            }]
        );
    }
    #[test]
    fn empty_sections_accept_aligned_in_range_offsets_and_reject_other_offsets() {
        let mut h = heap();
        let leaf = h.allocate(1).unwrap();
        let mut create = wire(1, INNER, 0, 0, &[], &[buffer(leaf), copy(COPY)], 1);
        w32(&mut create, 48, 128);
        h.partial_transaction(&mut create).unwrap();
        let root = u64_at(&create, 72).unwrap() as i64;
        for opcode in [8, 6] {
            let mut b = wire(opcode, INNER, root, 1, &[], &[], 0);
            w32(&mut b, 48, 128);
            w32(&mut b, 56, 128);
            w32(&mut b, 64, 128);
            h.partial_transaction(&mut b).unwrap();
        }
        let mut h = heap();
        let owner = inner(&mut h, 1);
        for offset in [1, 127, 129, 136, u32::MAX] {
            let mut b = wire(8, INNER, owner.root, 1, &[], &[], 0);
            w32(&mut b, 56, offset);
            fails(&mut h, b, BAD);
        }
        let mut t = table()[..64 + 6 * 48].to_vec();
        let len = t.len() as u32;
        w32(&mut t, 8, len);
        w32(&mut t, 16, 0);
        w32(&mut t, 24, len);
        for row in 2..6 {
            w32(&mut t, 64 + row * 48 + 40, 0);
            w32(&mut t, 64 + row * 48 + 44, 0);
        }
        assert_eq!(Heap::new().unwrap().partial_register(&t), Ok(1));
        w32(&mut t, 24, len + 8);
        assert_eq!(Heap::new().unwrap().partial_register(&t), Err(BAD));
    }
    #[test]
    fn attached_borrowed_headers_cannot_mutate_but_outer_nested_path_can() {
        let mut h = heap();
        let owner = outer(&mut h);
        let child = owner.rows[0];
        let incoming = h.allocate(3).unwrap();
        fails(
            &mut h,
            wire(2, INNER, child.new, child.revision, &[0], &[], 1),
            BAD,
        );
        fails(
            &mut h,
            wire(
                4,
                INNER,
                child.new,
                child.revision,
                &[0],
                &[buffer(incoming)],
                1,
            ),
            BAD,
        );
        let taken = transact(&mut h, 2, OUTER, owner.root, 1, &[0, 0], &[]);
        fails(
            &mut h,
            wire(
                3,
                INNER,
                child.new,
                child.revision + 1,
                &[0],
                &[buffer(incoming)],
                1,
            ),
            BAD,
        );
        let filled = transact(
            &mut h,
            3,
            OUTER,
            owner.root,
            taken.revision,
            &[0, 0],
            &[buffer(incoming)],
        );
        assert_eq!(filled.rows.len(), 2);
        assert_eq!(filled.rows[0].old, child.new);
        assert_eq!(filled.rows[0].new, child.new);
        transact(&mut h, 8, INNER, child.new, child.revision + 2, &[], &[]);
        assert_eq!(h.length(owner.rows[2].new), Ok(2));
    }
    #[test]
    fn diagnostic_trace_observes_drop_replacement_group_and_terminal_exactly_once() {
        let mut h = heap();
        let off = h.allocate(5).unwrap();
        h.drop_owner(off, false).unwrap();
        assert_eq!(h.release_trace_count(), 0);
        h.release_trace_begin();
        let ordinary = h.allocate(5).unwrap();
        h.drop_owner(ordinary, false).unwrap();
        h.drop_owner(ordinary, true).unwrap();
        let owner = outer(&mut h);
        let incoming = inner(&mut h, 4);
        let replaced = transact(
            &mut h,
            4,
            OUTER,
            owner.root,
            1,
            &[0],
            &[record(INNER, incoming.root, 1)],
        );
        transact(&mut h, 6, OUTER, owner.root, replaced.revision, &[], &[]);
        transact(&mut h, 7, OUTER, owner.root, replaced.revision, &[], &[]);
        h.allocate(3).unwrap();
        allocation_probe::fail_after(Some(0));
        {
            let _guard = allocation_probe::NoAlloc::new();
            h.drain_with(|_| {});
        }
        allocation_probe::fail_after(None);
        assert_eq!(h.release_trace_count(), 5);
        assert!(!h.release_trace_overflow());
        assert_eq!(
            (0..5)
                .map(|i| h.release_trace_bytes_at(i))
                .collect::<Vec<_>>(),
            [40, 8, 16, 32, 24]
        );
        assert_eq!(h.release_trace_bytes_at(-1), -1);
        assert_eq!(h.release_trace_bytes_at(5), -1);
        h.release_trace_begin();
        assert_eq!(h.release_trace_count(), 0);
        assert!(!h.release_trace_overflow());
    }
    #[test]
    fn diagnostic_trace_overflow_is_explicit_and_never_allocates() {
        let mut h = Heap::new().unwrap();
        h.release_trace_begin();
        allocation_probe::fail_after(Some(0));
        {
            let _guard = allocation_probe::NoAlloc::new();
            for _ in 0..=MAX_HANDLES {
                let leaf = h.allocate(0).unwrap();
                h.drop_owner(leaf, false).unwrap();
            }
        }
        allocation_probe::fail_after(None);
        assert_eq!(h.release_trace_count(), MAX_HANDLES);
        assert!(h.release_trace_overflow());
        assert_eq!(h.release_trace_bytes_at(4095), 0);
        h.release_trace_begin();
        assert_eq!(h.release_trace_count(), 0);
        assert!(!h.release_trace_overflow());
    }
    #[test]
    fn large_failed_wire_replays_consume_work_before_any_scratch_or_heap_effect() {
        let mut h = heap();
        let before = snapshot(&h);
        let mut body = wire(8, INNER, ROOT_TAG | 4096, 1, &[], &[], 0);
        body.resize(960 * 1024, 0);
        let len = body.len();
        w32(&mut body, 8, len as u32);
        w64(&mut body, 16, 2);
        let work = h.ownership_work;
        for _ in 0..12 {
            let old = body.clone();
            assert!(h.partial_transaction(&mut body).is_err());
            assert_eq!(body, old);
            assert_eq!(snapshot(&h), before);
        }
        assert_eq!(h.ownership_work, 0);
        assert!(work > 0);
        let mut fresh = Heap::new().unwrap();
        let before = fresh.ownership_work;
        let mut invalid = vec![0; 960 * 1024];
        for _ in 0..12 {
            assert!(fresh.partial_register(&invalid).is_err());
        }
        assert_eq!(fresh.ownership_work, 0);
        assert!(before > 0);
        assert!(fresh.partial.is_none());
        invalid[0] = 1;
    }
}
