//! Native typed values and loans. These carriers do not admit source CPU execution.
//!
//! Native and confined inventories have distinct sealed representations. Recursive
//! storage reserves its destruction continuation before accepting guest owners.

use crate::ast::Type;
use crate::cpu_atomic_contract::Order;
use crate::cpu_domain::{CpuDomain, CpuError, Reservation, Resources};
use crate::cpu_families::{
    self as family, CpuAtomicLocalStrong, CpuAtomicLocalWeak, CpuAtomicStrong, CpuAtomicWeak,
    CpuLocalStrong, CpuLocalWeak,
};
use crate::cpu_layout::{CpuFamily, CpuKind, CpuStrength, CpuType};
use crate::cpu_storage::{
    Charged, ChargedRetired, CoreLease, CpuAtomicCell, CpuAtomicCellLease, CpuAtomicPin, CpuBuffer,
    CpuBufferLease, CpuBufferPin, CpuBytes, CpuBytesLease, CpuBytesPin, CpuCellError,
    CpuPermission, CpuRootId, CpuText, CpuTextLease, CpuTextPin, CpuThreadAtomicCell, LoanKind,
    Rejected, RootAccess, RootCore,
};
use crate::shared_payload::ScalarValue;
use std::fmt;
use std::marker::PhantomData;
use std::mem::{self, size_of};
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};

const MAX_STEPS: usize = 65_536;
const MAX_PATH: usize = 4096;

type ClaimPin = Charged<CoreLease>;
fn pin_claim(domain: &Arc<CpuDomain>, claim: CoreLease) -> Result<ClaimPin, CpuError> {
    Charged::new(domain, claim, Resources::default()).map_err(|r| r.error)
}

/// A typed projection step. Shared payload projections are always read-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuPathElement {
    Field {
        variant: Option<usize>,
        ordinal: usize,
    },
    SharedPayload,
}

/// An affine, genuinely transferable native value.
#[must_use]
pub struct CpuValue {
    inner: Value<Native>,
}
/// An affine confined inventory. Native subtrees retain their native allocation.
#[must_use]
pub struct CpuLocalValue {
    inner: Value<Local>,
}

struct Native;
struct Local(PhantomData<Rc<()>>);
enum Never {}

enum NativeEdge {
    Strong(CpuAtomicStrong),
    Weak(CpuAtomicWeak),
}
enum LocalEdge {
    Strong(CpuLocalStrong),
    Weak(CpuLocalWeak),
    AtomicStrong(CpuAtomicLocalStrong),
    AtomicWeak(CpuAtomicLocalWeak),
}
enum LocalRetired {
    Local(family::CpuLocalRetired),
    Atomic(family::CpuAtomicLocalRetired),
}
enum LocalExtra {
    Native(Data<Native>),
    I32(Charged<CpuThreadAtomicCell<i32>>),
    I64(Charged<CpuThreadAtomicCell<i64>>),
    Bool(Charged<CpuThreadAtomicCell<bool>>),
}
enum LocalSnapshot {
    Native(Snapshot<Native>),
    I32(Charged<CpuThreadAtomicCell<i32>>),
    I64(Charged<CpuThreadAtomicCell<i64>>),
    Bool(Charged<CpuThreadAtomicCell<bool>>),
}

// This trait is private: no arbitrary host payload or destructor enters a value.
trait Engine: Sized {
    type Owner;
    fn value(owner: &Self::Owner) -> &Value<Self>;
    fn value_mut(owner: &mut Self::Owner) -> &mut Value<Self>;
    fn work(snapshot: Snapshot<Self>) -> Work;
    type Edge;
    type Extra;
    type ExtraSnapshot;
    type Retired;
    const NATIVE: bool;
    fn edge_info(edge: &Self::Edge) -> (CpuFamily, CpuStrength, &CpuType, &RootCore);
    fn payload(edge: &Self::Edge) -> Result<&Value<Self>, CpuError>;
    fn retire(edge: Self::Edge) -> Option<Self::Retired>;
    fn retired_payload(retired: &mut Self::Retired) -> &mut Value<Self>;
    fn extra_snapshot(extra: &Self::Extra, ty: &CpuType) -> Self::ExtraSnapshot;
    fn extra_root(extra: &Self::Extra) -> Option<&RootCore>;
}
impl Engine for Native {
    type Owner = CpuValue;
    fn value(owner: &CpuValue) -> &Value<Self> {
        &owner.inner
    }
    fn value_mut(owner: &mut CpuValue) -> &mut Value<Self> {
        &mut owner.inner
    }
    fn work(snapshot: Snapshot<Self>) -> Work {
        Work::Native(snapshot)
    }
    type Edge = NativeEdge;
    type Extra = Never;
    type ExtraSnapshot = Never;
    type Retired = family::CpuAtomicRetired;
    const NATIVE: bool = true;
    fn edge_info(edge: &NativeEdge) -> (CpuFamily, CpuStrength, &CpuType, &RootCore) {
        match edge {
            NativeEdge::Strong(v) => (
                CpuFamily::Atomic,
                CpuStrength::Strong,
                v.ty(),
                v.native_core(),
            ),
            NativeEdge::Weak(v) => (
                CpuFamily::Atomic,
                CpuStrength::Weak,
                v.ty(),
                v.native_core(),
            ),
        }
    }
    fn payload(edge: &NativeEdge) -> Result<&Value<Self>, CpuError> {
        match edge {
            NativeEdge::Strong(v) => Ok(&v.payload_raw().inner),
            NativeEdge::Weak(_) => Err(CpuError::Invalid("weak has no payload")),
        }
    }
    fn retire(edge: NativeEdge) -> Option<Self::Retired> {
        match edge {
            NativeEdge::Strong(v) => v.retire(),
            NativeEdge::Weak(v) => {
                drop(v);
                None
            }
        }
    }
    fn retired_payload(retired: &mut Self::Retired) -> &mut Value<Self> {
        &mut retired.payload_mut().inner
    }
    fn extra_snapshot(extra: &Never, _ty: &CpuType) -> Never {
        match *extra {}
    }
    fn extra_root(extra: &Never) -> Option<&RootCore> {
        match *extra {}
    }
}
impl Engine for Local {
    type Owner = CpuLocalValue;
    fn value(owner: &CpuLocalValue) -> &Value<Self> {
        &owner.inner
    }
    fn value_mut(owner: &mut CpuLocalValue) -> &mut Value<Self> {
        &mut owner.inner
    }
    fn work(snapshot: Snapshot<Self>) -> Work {
        Work::Local(snapshot)
    }
    type Edge = LocalEdge;
    type Extra = LocalExtra;
    type ExtraSnapshot = LocalSnapshot;
    type Retired = LocalRetired;
    const NATIVE: bool = false;
    fn edge_info(edge: &LocalEdge) -> (CpuFamily, CpuStrength, &CpuType, &RootCore) {
        match edge {
            LocalEdge::Strong(v) => (
                CpuFamily::Local,
                CpuStrength::Strong,
                v.ty(),
                v.native_core(),
            ),
            LocalEdge::Weak(v) => (CpuFamily::Local, CpuStrength::Weak, v.ty(), v.native_core()),
            LocalEdge::AtomicStrong(v) => (
                CpuFamily::Atomic,
                CpuStrength::Strong,
                v.ty(),
                v.native_core(),
            ),
            LocalEdge::AtomicWeak(v) => (
                CpuFamily::Atomic,
                CpuStrength::Weak,
                v.ty(),
                v.native_core(),
            ),
        }
    }
    fn payload(edge: &LocalEdge) -> Result<&Value<Self>, CpuError> {
        match edge {
            LocalEdge::Strong(v) => Ok(&v.payload_raw().inner),
            LocalEdge::AtomicStrong(v) => Ok(&v.payload_raw().inner),
            LocalEdge::Weak(_) | LocalEdge::AtomicWeak(_) => {
                Err(CpuError::Invalid("weak has no payload"))
            }
        }
    }
    fn retire(edge: LocalEdge) -> Option<Self::Retired> {
        match edge {
            LocalEdge::Strong(v) => v.retire().map(LocalRetired::Local),
            LocalEdge::AtomicStrong(v) => v.retire().map(LocalRetired::Atomic),
            LocalEdge::Weak(v) => {
                drop(v);
                None
            }
            LocalEdge::AtomicWeak(v) => {
                drop(v);
                None
            }
        }
    }
    fn retired_payload(retired: &mut Self::Retired) -> &mut Value<Self> {
        match retired {
            LocalRetired::Local(v) => &mut v.payload_mut().inner,
            LocalRetired::Atomic(v) => &mut v.payload_mut().inner,
        }
    }
    fn extra_snapshot(extra: &LocalExtra, ty: &CpuType) -> LocalSnapshot {
        match extra {
            LocalExtra::Native(v) => LocalSnapshot::Native(v.snapshot(ty)),
            LocalExtra::I32(v) => LocalSnapshot::I32(v.clone()),
            LocalExtra::I64(v) => LocalSnapshot::I64(v.clone()),
            LocalExtra::Bool(v) => LocalSnapshot::Bool(v.clone()),
        }
    }
    fn extra_root(extra: &LocalExtra) -> Option<&RootCore> {
        match extra {
            LocalExtra::Native(v) => v.core(),
            LocalExtra::I32(v) => Some(v.native_core()),
            LocalExtra::I64(v) => Some(v.native_core()),
            LocalExtra::Bool(v) => Some(v.native_core()),
        }
    }
}

struct Value<M: Engine> {
    ty: CpuType,
    data: Option<Data<M>>,
}
enum Data<M: Engine> {
    Scalar(ScalarValue),
    Text(CpuText),
    Bytes(CpuBytes),
    Buffer(CpuBuffer),
    I32(CpuAtomicCell<i32>),
    I64(CpuAtomicCell<i64>),
    Bool(CpuAtomicCell<bool>),
    Fields(AggregatePin<M>),
    Edge(EdgePin<M>),
    Extra(M::Extra),
}
struct Aggregate<M: Engine> {
    tag: Option<usize>,
    slots: Vec<Option<M::Owner>>,
    continuation: Option<Box<Frame<M>>>,
}
struct AggregatePin<M: Engine> {
    backing: Option<Charged<Mutex<Aggregate<M>>>>,
    core: RootCore,
    extent: usize,
}
struct EdgeStorage<M: Engine> {
    edge: Option<M::Edge>,
    continuation: Option<Box<Frame<M>>>,
}
struct EdgePin<M: Engine> {
    backing: Option<Charged<EdgeStorage<M>>>,
}
enum RetiredBacking<M: Engine> {
    Aggregate(ChargedRetired<Mutex<Aggregate<M>>>),
    Edge(ChargedRetired<EdgeStorage<M>>),
}
struct Frame<M: Engine> {
    fields: Vec<Option<M::Owner>>,
    edge: Option<M::Edge>,
    parent: Option<Box<Frame<M>>>,
    family: Option<M::Retired>,
    edge_family: Option<M::Retired>,
    backing: Option<RetiredBacking<M>>,
    slots_charge: Option<VectorCharge>,
    _allocation: Option<Reservation>,
}
fn lock<T>(v: &Mutex<T>) -> MutexGuard<'_, T> {
    v.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
fn metadata(domain: &Arc<CpuDomain>, bytes: usize) -> Result<Reservation, CpuError> {
    domain.reserve(Resources {
        metadata_bytes: bytes,
        ..Resources::default()
    })
}
fn bytes<T>(capacity: usize) -> Result<usize, CpuError> {
    capacity
        .checked_mul(size_of::<T>())
        .ok_or(CpuError::Overflow("CPU value metadata"))
}
struct VectorCharge {
    _base: Reservation,
    _excess: Option<Reservation>,
}
fn vector<T>(domain: &Arc<CpuDomain>, capacity: usize) -> Result<(Vec<T>, VectorCharge), CpuError> {
    if capacity > MAX_STEPS {
        return Err(CpuError::Quota("CPU value traversal"));
    }
    let charge = metadata(domain, bytes::<T>(capacity)?)?;
    let mut values = Vec::new();
    values
        .try_reserve_exact(capacity)
        .map_err(|_| CpuError::Quota("CPU value allocation"))?;
    let excess = bytes::<T>(values.capacity())?
        .checked_sub(bytes::<T>(capacity)?)
        .ok_or(CpuError::Overflow("CPU vector capacity"))?;
    let extra = if excess == 0 {
        None
    } else {
        Some(metadata(domain, excess)?)
    };
    Ok((
        values,
        VectorCharge {
            _base: charge,
            _excess: extra,
        },
    ))
}
struct ReservedVec<T> {
    values: Vec<T>,
    charge: VectorCharge,
}
fn reserved_vector<T>(
    domain: &Arc<CpuDomain>,
    capacity: usize,
) -> Result<ReservedVec<T>, CpuError> {
    let (values, charge) = vector(domain, capacity)?;
    Ok(ReservedVec { values, charge })
}
impl<M: Engine> Frame<M> {
    fn new(domain: &Arc<CpuDomain>) -> Result<Box<Self>, CpuError> {
        let charge = metadata(domain, size_of::<Self>())?;
        Ok(Box::new(Self {
            fields: Vec::new(),
            edge: None,
            parent: None,
            family: None,
            edge_family: None,
            backing: None,
            slots_charge: None,
            _allocation: Some(charge),
        }))
    }
}
impl<M: Engine> Clone for AggregatePin<M> {
    fn clone(&self) -> Self {
        Self {
            backing: self.backing.clone(),
            core: self.core.clone(),
            extent: self.extent,
        }
    }
}
impl<M: Engine> AggregatePin<M> {
    fn storage(&self) -> &Mutex<Aggregate<M>> {
        self.backing.as_ref().expect("live aggregate pin")
    }
    fn retire(mut self) -> Option<Box<Frame<M>>> {
        let mut retired = self.backing.take()?.into_retired()?;
        let aggregate = retired
            .get_mut()
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut frame = aggregate
            .continuation
            .take()
            .expect("aggregate continuation");
        frame.fields = mem::take(&mut aggregate.slots);
        frame.backing = Some(RetiredBacking::Aggregate(retired));
        Some(frame)
    }
}
impl<M: Engine> Drop for AggregatePin<M> {
    fn drop(&mut self) {
        if let Some(backing) = self.backing.take() {
            let pin = Self {
                backing: Some(backing),
                core: self.core.clone(),
                extent: self.extent,
            };
            if let Some(frame) = pin.retire() {
                drain(frame);
            }
        }
    }
}
impl<M: Engine> Clone for EdgePin<M> {
    fn clone(&self) -> Self {
        Self {
            backing: self.backing.clone(),
        }
    }
}
impl<M: Engine> EdgePin<M> {
    fn edge(&self) -> &M::Edge {
        self.backing
            .as_ref()
            .expect("live edge pin")
            .edge
            .as_ref()
            .expect("live edge")
    }
    fn take(&mut self) -> Result<M::Edge, CpuError> {
        let core = M::edge_info(self.edge()).3.clone();
        let gate = core.owner_exclusive()?;
        let backing = self.backing.take().expect("live edge pin");
        let mut retired = match backing.try_into_retired() {
            Ok(retired) => retired,
            Err(backing) => {
                self.backing = Some(backing);
                return Err(CpuError::Invalid("CPU edge backing is pinned"));
            }
        };
        let edge = retired.get_mut().edge.take().expect("live edge");
        drop(gate);
        // The empty destruction continuation and wrapper debit retire unlocked.
        drop(retired);
        Ok(edge)
    }
    fn retire(mut self) -> Option<Box<Frame<M>>> {
        let mut retired = self.backing.take()?.into_retired()?;
        let storage = retired.get_mut();
        let mut frame = storage.continuation.take().expect("edge continuation");
        frame.edge = storage.edge.take();
        frame.backing = Some(RetiredBacking::Edge(retired));
        Some(frame)
    }
}
impl<M: Engine> Drop for EdgePin<M> {
    fn drop(&mut self) {
        if let Some(backing) = self.backing.take()
            && let Some(frame) = (Self {
                backing: Some(backing),
            })
            .retire()
        {
            drain(frame);
        }
    }
}
fn frame_from_data<M: Engine>(data: Data<M>) -> Option<Box<Frame<M>>> {
    match data {
        Data::Fields(pin) => pin.retire(),
        Data::Edge(pin) => pin.retire(),
        leaf => {
            drop(leaf);
            None
        }
    }
}
fn drain<M: Engine>(mut current: Box<Frame<M>>) {
    loop {
        let mut child = None;
        while let Some(slot) = current.fields.pop() {
            if let Some(mut value) = slot
                && let Some(data) = M::value_mut(&mut value).data.take()
            {
                child = frame_from_data(data);
                if child.is_some() {
                    break;
                }
            }
        }
        if child.is_none()
            && let Some(edge) = current.edge.take()
            && let Some(mut retired) = M::retire(edge)
        {
            let data = M::retired_payload(&mut retired).data.take();
            child = data.and_then(frame_from_data);
            current.edge_family = Some(retired);
        }
        if let Some(mut next) = child {
            next.parent = Some(current);
            current = next;
        } else {
            let parent = current.parent.take();
            drop(mem::take(&mut current.fields));
            drop(current.slots_charge.take());
            // Empty backing and terminal family headers retire after all children.
            // Touch the variants explicitly so both paired guards remain owned.
            if let Some(backing) = current.backing.take() {
                match backing {
                    RetiredBacking::Aggregate(v) => drop(v),
                    RetiredBacking::Edge(v) => drop(v),
                }
            }
            drop(current.family.take());
            drop(current.edge_family.take());
            let allocation = current._allocation.take();
            drop(current);
            drop(allocation);
            match parent {
                Some(next) => current = next,
                None => break,
            }
        }
    }
}
impl<M: Engine> Drop for Value<M> {
    fn drop(&mut self) {
        if let Some(frame) = self.data.take().and_then(frame_from_data) {
            drain(frame);
        }
    }
}

struct Snapshot<M: Engine> {
    ty: CpuType,
    data: SnapshotData<M>,
}
enum SnapshotData<M: Engine> {
    Scalar(ScalarValue),
    Text(CpuTextPin),
    Bytes(CpuBytesPin),
    Buffer(CpuBufferPin),
    I32(CpuAtomicPin<i32>),
    I64(CpuAtomicPin<i64>),
    Bool(CpuAtomicPin<bool>),
    Fields(AggregatePin<M>),
    Edge(EdgePin<M>),
    Extra(M::ExtraSnapshot),
}
impl<M: Engine> Data<M> {
    fn core(&self) -> Option<&RootCore> {
        match self {
            Data::Scalar(_) => None,
            Data::Text(v) => Some(v.native_core()),
            Data::Bytes(v) => Some(v.native_core()),
            Data::Buffer(v) => Some(v.native_core()),
            Data::I32(v) => Some(v.native_core()),
            Data::I64(v) => Some(v.native_core()),
            Data::Bool(v) => Some(v.native_core()),
            Data::Fields(v) => Some(&v.core),
            Data::Edge(v) => Some(M::edge_info(v.edge()).3),
            Data::Extra(v) => M::extra_root(v),
        }
    }

    fn snapshot(&self, ty: &CpuType) -> Snapshot<M> {
        let data = match self {
            Data::Scalar(v) => SnapshotData::Scalar(*v),
            Data::Text(v) => SnapshotData::Text(v.native_pin()),
            Data::Bytes(v) => SnapshotData::Bytes(v.native_pin()),
            Data::Buffer(v) => SnapshotData::Buffer(v.native_pin()),
            Data::I32(v) => SnapshotData::I32(v.native_pin()),
            Data::I64(v) => SnapshotData::I64(v.native_pin()),
            Data::Bool(v) => SnapshotData::Bool(v.native_pin()),
            Data::Fields(v) => SnapshotData::Fields(v.clone()),
            Data::Edge(v) => SnapshotData::Edge(v.clone()),
            Data::Extra(v) => SnapshotData::Extra(M::extra_snapshot(v, ty)),
        };
        Snapshot {
            ty: ty.clone(),
            data,
        }
    }
}

impl<M: Engine> Value<M> {
    fn core(&self) -> Option<&RootCore> {
        self.data.as_ref().expect("live value").core()
    }

    fn snapshot(&self) -> Snapshot<M> {
        self.data.as_ref().expect("live value").snapshot(&self.ty)
    }
}
impl<M: Engine> Snapshot<M> {
    fn core(&self) -> Option<&RootCore> {
        match &self.data {
            SnapshotData::Scalar(_) => None,
            SnapshotData::Text(v) => Some(v.native_core()),
            SnapshotData::Bytes(v) => Some(v.native_core()),
            SnapshotData::Buffer(v) => Some(v.native_core()),
            SnapshotData::I32(v) => Some(v.native_core()),
            SnapshotData::I64(v) => Some(v.native_core()),
            SnapshotData::Bool(v) => Some(v.native_core()),
            SnapshotData::Fields(v) => Some(&v.core),
            SnapshotData::Edge(v) => Some(M::edge_info(v.edge()).3),
            SnapshotData::Extra(_) => None,
        }
    }
}
fn supported<M: Engine>(ty: &CpuType) -> Result<(), CpuError> {
    if M::NATIVE && !ty.capabilities().transfer {
        return Err(CpuError::Invalid("native value requires Transfer"));
    }
    Ok(())
}
fn same_domain(ty: &CpuType, core: &RootCore) -> Result<(), CpuError> {
    if Arc::ptr_eq(ty.domain(), core.domain()) {
        Ok(())
    } else {
        Err(CpuError::Foreign)
    }
}
fn leaf_preflight(ty: &CpuType, kind: CpuKind, core: &RootCore) -> Result<(), CpuError> {
    supported::<Native>(ty)?;
    if ty.kind() != kind {
        return Err(CpuError::Invalid("CPU value leaf type"));
    }
    same_domain(ty, core)?;
    let _access = core.owner_exclusive()?;
    Ok(())
}
fn scalar_type(bits: ScalarValue) -> Option<Type> {
    match bits {
        ScalarValue::Unit => None,
        ScalarValue::I32(_) => Some(Type::I32),
        ScalarValue::I64(_) => Some(Type::I64),
        ScalarValue::Bool(_) => Some(Type::Bool),
        ScalarValue::F32(_) => Some(Type::F32),
        ScalarValue::F64(_) => Some(Type::F64),
    }
}

// Snapshot traversal keeps only stable pins. It never holds a data lock while
// admitting work, roots, claims, or temporary allocations.
enum Work {
    Native(Snapshot<Native>),
    Local(Snapshot<Local>),
}
struct WorkList {
    items: Vec<Work>,
    charge: VectorCharge,
}
impl WorkList {
    fn ensure(&mut self, domain: &Arc<CpuDomain>, additional: usize) -> Result<(), CpuError> {
        let needed = self
            .items
            .len()
            .checked_add(additional)
            .ok_or(CpuError::Overflow("CPU value frontier"))?;
        if needed <= self.items.capacity() {
            return Ok(());
        }
        let capacity = needed
            .max(self.items.capacity().saturating_mul(2))
            .min(MAX_STEPS);
        if capacity < needed {
            return Err(CpuError::Quota("CPU value frontier"));
        }
        let (mut replacement, charge) = vector(domain, capacity)?;
        replacement.append(&mut self.items);
        self.items = replacement;
        self.charge = charge;
        Ok(())
    }
}
fn check(initial: Work, domain: &Arc<CpuDomain>, movable: bool) -> Result<(), CpuError> {
    let (items, charge) = vector::<Work>(domain, 1)?;
    let mut pending = WorkList { items, charge };
    pending.items.push(initial);
    let mut steps = 0usize;
    while let Some(item) = pending.items.pop() {
        steps = steps
            .checked_add(1)
            .ok_or(CpuError::Overflow("CPU value traversal"))?;
        if steps > MAX_STEPS {
            return Err(CpuError::Quota("CPU value traversal"));
        }
        domain.debit_work(1)?;
        match item {
            Work::Native(v) => check_snapshot(v, movable, &mut pending)?,
            Work::Local(Snapshot {
                data: SnapshotData::Extra(LocalSnapshot::Native(v)),
                ..
            }) => {
                pending.ensure(domain, 1)?;
                pending.items.push(Work::Native(v));
            }
            Work::Local(Snapshot {
                data: SnapshotData::Extra(LocalSnapshot::I32(v)),
                ..
            }) => check_root(v.native_core(), movable)?,
            Work::Local(Snapshot {
                data: SnapshotData::Extra(LocalSnapshot::I64(v)),
                ..
            }) => check_root(v.native_core(), movable)?,
            Work::Local(Snapshot {
                data: SnapshotData::Extra(LocalSnapshot::Bool(v)),
                ..
            }) => check_root(v.native_core(), movable)?,
            Work::Local(v) => check_snapshot(v, movable, &mut pending)?,
        }
    }
    Ok(())
}
fn check_root(core: &RootCore, movable: bool) -> Result<(), CpuError> {
    let _gate = if movable {
        core.owner_exclusive()?
    } else {
        core.owner_access(CpuPermission::Read, 0..1)?
    };
    Ok(())
}
fn check_snapshot<M: Engine>(
    snapshot: Snapshot<M>,
    movable: bool,
    pending: &mut WorkList,
) -> Result<(), CpuError> {
    if let SnapshotData::Fields(pin) = &snapshot.data {
        let active = lock(pin.storage()).slots.len();
        pending.ensure(snapshot.ty.domain(), active)?;
    }
    let gate = match snapshot.core() {
        Some(core) if movable => Some(core.owner_exclusive()?),
        Some(core) => Some(core.owner_access(CpuPermission::Read, extent(&snapshot))?),
        None => None,
    };
    if let SnapshotData::Fields(pin) = &snapshot.data {
        let data = lock(pin.storage());
        let count = snapshot
            .ty
            .field_count(data.tag)
            .ok_or(CpuError::Invalid("CPU aggregate active case"))?;
        if data.slots.len() != count || data.slots.iter().any(Option::is_none) {
            return Err(CpuError::Invalid("incomplete CPU value"));
        }
        if data.slots.len() > pending.items.capacity() - pending.items.len() {
            return Err(CpuError::Invalid("CPU aggregate changed during preflight"));
        }
        for (ordinal, slot) in data.slots.iter().enumerate() {
            let value = M::value(slot.as_ref().expect("checked initialized slot"));
            if snapshot.ty.field(data.tag, ordinal).as_ref() != Some(&value.ty) {
                return Err(CpuError::Invalid("CPU aggregate field type"));
            }
            pending.items.push(M::work(value.snapshot()));
        }
    }
    drop(gate);
    Ok(())
}
fn extent<M: Engine>(snapshot: &Snapshot<M>) -> std::ops::Range<usize> {
    0..match &snapshot.data {
        SnapshotData::Text(v) => v.len(),
        SnapshotData::Bytes(v) => v.len(),
        SnapshotData::Buffer(v) => v.len(),
        SnapshotData::Fields(pin) => pin.extent,
        _ => 1,
    }
}
fn max_fields(ty: &CpuType) -> usize {
    if let Some(count) = ty.field_count(None) {
        return count.max(1);
    }
    (0..ty.variant_count().unwrap_or(0))
        .filter_map(|tag| ty.field_count(Some(tag)))
        .max()
        .unwrap_or(0)
        .max(1)
}

fn validate_fields<M: Engine>(
    ty: &CpuType,
    tag: Option<usize>,
    fields: &[M::Owner],
) -> Result<(), CpuError> {
    supported::<M>(ty)?;
    let count = ty
        .field_count(tag)
        .ok_or(CpuError::Invalid("CPU aggregate type or tag"))?;
    if count != fields.len() {
        return Err(CpuError::Invalid("CPU aggregate field count"));
    }
    ty.domain()
        .debit_work(u64::try_from(count).map_err(|_| CpuError::Overflow("CPU field work"))?)?;
    for (ordinal, field) in fields.iter().enumerate() {
        let field = M::value(field);
        if ty.field(tag, ordinal).as_ref() != Some(&field.ty) {
            return Err(CpuError::Invalid("CPU aggregate field type"));
        }
        check(M::work(field.snapshot()), ty.domain(), true)?;
    }
    Ok(())
}
fn build_fields<M: Engine>(
    ty: CpuType,
    tag: Option<usize>,
    mut input: Vec<M::Owner>,
) -> Result<Value<M>, Rejected<Vec<M::Owner>>> {
    let prepared = (|| {
        validate_fields::<M>(&ty, tag, &input)?;
        if !M::NATIVE && ty.capabilities().transfer {
            return Err(CpuError::Invalid(
                "construct transferable aggregate natively",
            ));
        }
        ty.domain().debit_work(
            u64::try_from(ty.variant_count().unwrap_or(0))
                .map_err(|_| CpuError::Overflow("CPU variant work"))?
                .saturating_add(1),
        )?;
        let extent = max_fields(&ty);
        let root = RootCore::new(ty.domain(), extent)?;
        let mut continuation = Frame::<M>::new(ty.domain())?;
        let (slots, charge) = vector::<Option<M::Owner>>(ty.domain(), input.len())?;
        continuation.slots_charge = Some(charge);
        let backing = Charged::new(
            ty.domain(),
            Mutex::new(Aggregate::<M> {
                tag,
                slots,
                continuation: Some(continuation),
            }),
            Resources::default(),
        )
        .map_err(|r| r.error)?;
        Ok::<_, CpuError>((root, backing, extent))
    })();
    let (core, backing, extent) = match prepared {
        Ok(v) => v,
        Err(error) => return Err(Rejected { error, input }),
    };
    {
        let mut data = lock(&backing);
        for field in input.drain(..) {
            data.slots.push(Some(field));
        }
    }
    Ok(Value {
        ty,
        data: Some(Data::Fields(AggregatePin {
            backing: Some(backing),
            core,
            extent,
        })),
    })
}
fn build_edge<M: Engine>(ty: CpuType, input: M::Edge) -> Result<Value<M>, Rejected<M::Edge>> {
    let prepared = (|| {
        supported::<M>(&ty)?;
        let (family, strength, payload, core) = M::edge_info(&input);
        if ty.kind() != (CpuKind::Shared { family, strength })
            || ty.shared_payload().as_ref() != Some(payload)
        {
            return Err(CpuError::Invalid("CPU shared edge type"));
        }
        same_domain(&ty, core)?;
        {
            let _access = core.owner_exclusive()?;
        }
        Frame::<M>::new(ty.domain())
    })();
    let continuation = match prepared {
        Ok(v) => v,
        Err(error) => return Err(Rejected { error, input }),
    };
    match Charged::new(
        ty.domain(),
        EdgeStorage::<M> {
            edge: Some(input),
            continuation: Some(continuation),
        },
        Resources::default(),
    ) {
        Ok(backing) => Ok(Value {
            ty,
            data: Some(Data::Edge(EdgePin {
                backing: Some(backing),
            })),
        }),
        Err(rejected) => Err(Rejected {
            error: rejected.error,
            input: rejected.input.edge.expect("unpublished edge"),
        }),
    }
}

impl CpuValue {
    /// Admit immutable scalar bits with their exact authenticated type.
    pub fn scalar(ty: CpuType, input: ScalarValue) -> Result<Self, Rejected<ScalarValue>> {
        let result = supported::<Native>(&ty).and_then(|()| {
            if scalar_type(input).is_some_and(|kind| ty.kind() == CpuKind::Scalar(kind)) {
                ty.domain().debit_work(1)
            } else {
                Err(CpuError::Invalid("CPU scalar type"))
            }
        });
        match result {
            Ok(()) => Ok(Self {
                inner: Value {
                    ty,
                    data: Some(Data::Scalar(input)),
                },
            }),
            Err(error) => Err(Rejected { error, input }),
        }
    }
    /// Construct a complete record, preserving every original child owner.
    pub fn record(ty: CpuType, input: Vec<Self>) -> Result<Self, Rejected<Vec<Self>>> {
        build_fields::<Native>(ty, None, input).map(|inner| Self { inner })
    }
    /// Construct an active variant or intrinsic outcome using exact table fields.
    pub fn variant(ty: CpuType, tag: usize, input: Vec<Self>) -> Result<Self, Rejected<Vec<Self>>> {
        build_fields::<Native>(ty, Some(tag), input).map(|inner| Self { inner })
    }
    pub fn value_type(&self) -> &CpuType {
        &self.inner.ty
    }
    pub fn root_id(&self) -> Option<CpuRootId> {
        self.inner.core().map(RootCore::id)
    }
    pub fn read(&self) -> CpuValueRead<'_> {
        CpuValueRead {
            value: self,
            ancestor: None,
        }
    }
    /// Check actual active initialization and current native read authority.
    /// This validates host storage, not source execution or transfer admission.
    pub fn check_complete(&self) -> Result<(), CpuError> {
        check(
            Work::Native(self.inner.snapshot()),
            self.value_type().domain(),
            false,
        )
    }
    pub(crate) fn check_movable(&self) -> Result<(), CpuError> {
        check(
            Work::Native(self.inner.snapshot()),
            self.value_type().domain(),
            true,
        )
    }
    /// Loan an exact field-only path, or read through explicit shared payload steps.
    pub fn lease(
        &self,
        permission: CpuPermission,
        path: &[CpuPathElement],
    ) -> Result<CpuValueLease<'_>, CpuError> {
        project(
            Work::Native(self.inner.snapshot()),
            permission,
            path,
            None,
            None,
        )
    }
    pub fn active_tag(&self) -> Result<Option<usize>, CpuError> {
        active_tag(&self.inner)
    }
    pub fn is_initialized(&self, variant: Option<usize>, ordinal: usize) -> Result<bool, CpuError> {
        initialized(&self.inner, variant, ordinal)
    }
    pub fn take_field(&self, variant: Option<usize>, ordinal: usize) -> Result<Self, CpuError> {
        take_field(fields(&self.inner)?, &self.inner.ty, None, variant, ordinal)
    }
    pub fn replace_field(
        &self,
        variant: Option<usize>,
        ordinal: usize,
        input: Self,
    ) -> Result<Option<Self>, Rejected<Self>> {
        match fields(&self.inner) {
            Ok(pin) => replace_field(pin, &self.inner.ty, None, &[], variant, ordinal, input),
            Err(error) => Err(Rejected { error, input }),
        }
    }
    /// Extract every active field, leaving an actually partial owner.
    pub fn take_fields(&self) -> Result<Vec<Self>, CpuError> {
        take_fields(fields(&self.inner)?, &self.inner.ty, None, &[])
    }
    /// Stage a complete active case before committing its tag and initialized slots.
    pub fn replace_variant(&self, tag: usize, input: Vec<Self>) -> Result<(), Rejected<Vec<Self>>> {
        match fields(&self.inner) {
            Ok(pin) => replace_variant(pin, &self.inner.ty, None, &[], tag, input),
            Err(error) => Err(Rejected { error, input }),
        }
    }
    pub(crate) fn drain_atomic_retired(mut retired: family::CpuAtomicRetired) {
        if let Some(data) = retired.payload_mut().inner.data.take()
            && let Some(mut frame) = frame_from_data(data)
        {
            frame.family = Some(retired);
            drain(frame);
        }
    }
}

macro_rules! native_extractor {
    ($method:ident, $owner:ty) => {
        impl CpuLocalValue {
            /// Recover the original native obligation without a retain or copy.
            pub fn $method(self) -> Result<$owner, Rejected<Self>> {
                match self.into_native() {
                    Ok(native) => native.$method().map_err(|rejected| Rejected {
                        error: rejected.error,
                        input: Self::from_native(rejected.input),
                    }),
                    Err(rejected) => Err(rejected),
                }
            }
        }
    };
}

macro_rules! native_leaf {
    ($method:ident, $into:ident, $owner:ty, $kind:expr, $data:ident) => {
        impl CpuValue {
            pub fn $method(ty: CpuType, input: $owner) -> Result<Self, Rejected<$owner>> {
                if let Err(error) = leaf_preflight(&ty, $kind, input.native_core()) {
                    return Err(Rejected { error, input });
                }
                Ok(Self {
                    inner: Value {
                        ty,
                        data: Some(Data::$data(input)),
                    },
                })
            }
            /// Recover the exact original owning leaf; live loans reject the move.
            pub fn $into(mut self) -> Result<$owner, Rejected<Self>> {
                let core = match self.inner.data.as_ref() {
                    Some(Data::$data(input)) => input.native_core().clone(),
                    _ => {
                        return Err(Rejected {
                            error: CpuError::Invalid("CPU leaf extraction type"),
                            input: self,
                        });
                    }
                };
                let gate = match core.owner_exclusive() {
                    Ok(gate) => gate,
                    Err(error) => return Err(Rejected { error, input: self }),
                };
                let data = self.inner.data.take().expect("live native leaf");
                drop(gate);
                let Data::$data(input) = data else {
                    unreachable!("leaf type checked")
                };
                Ok(input)
            }
        }
        impl CpuLocalValue {
            pub fn $method(ty: CpuType, input: $owner) -> Result<Self, Rejected<$owner>> {
                CpuValue::$method(ty, input).map(Self::from_native)
            }
        }
        native_extractor!($into, $owner);
    };
}
native_leaf!(text, into_text, CpuText, CpuKind::Text, Text);
native_leaf!(bytes, into_bytes, CpuBytes, CpuKind::Bytes, Bytes);
native_leaf!(buffer, into_buffer, CpuBuffer, CpuKind::BufferI64, Buffer);
native_leaf!(
    process_i32,
    into_process_i32,
    CpuAtomicCell<i32>,
    CpuKind::ProcessAtomic(Type::I32),
    I32
);
native_leaf!(
    process_i64,
    into_process_i64,
    CpuAtomicCell<i64>,
    CpuKind::ProcessAtomic(Type::I64),
    I64
);
native_leaf!(
    process_bool,
    into_process_bool,
    CpuAtomicCell<bool>,
    CpuKind::ProcessAtomic(Type::Bool),
    Bool
);

macro_rules! edge_constructor {
    ($value:ident, $mode:ty, $method:ident, $into:ident, $owner:ty, $edge:ident, $case:ident) => {
        impl $value {
            pub fn $method(ty: CpuType, input: $owner) -> Result<Self, Rejected<$owner>> {
                match build_edge::<$mode>(ty, $edge::$case(input)) {
                    Ok(inner) => Ok(Self { inner }),
                    Err(Rejected {
                        error,
                        input: $edge::$case(input),
                    }) => Err(Rejected { error, input }),
                    Err(_) => unreachable!("edge constructor preserves its sort"),
                }
            }
            /// Recover this exact logical obligation, rejecting loans or backing pins.
            pub fn $into(mut self) -> Result<$owner, Rejected<Self>> {
                let edge = match self.inner.data.as_mut() {
                    Some(Data::Edge(pin)) if matches!(pin.edge(), $edge::$case(_)) => pin.take(),
                    _ => Err(CpuError::Invalid("CPU family extraction type")),
                };
                match edge {
                    Ok($edge::$case(input)) => Ok(input),
                    Ok(_) => unreachable!("edge type checked"),
                    Err(error) => Err(Rejected { error, input: self }),
                }
            }
        }
    };
}
edge_constructor!(
    CpuValue,
    Native,
    atomic_strong,
    into_atomic_strong,
    CpuAtomicStrong,
    NativeEdge,
    Strong
);
edge_constructor!(
    CpuValue,
    Native,
    atomic_weak,
    into_atomic_weak,
    CpuAtomicWeak,
    NativeEdge,
    Weak
);
edge_constructor!(
    CpuLocalValue,
    Local,
    local_strong,
    into_local_strong,
    CpuLocalStrong,
    LocalEdge,
    Strong
);
edge_constructor!(
    CpuLocalValue,
    Local,
    local_weak,
    into_local_weak,
    CpuLocalWeak,
    LocalEdge,
    Weak
);
edge_constructor!(
    CpuLocalValue,
    Local,
    atomic_local_strong,
    into_atomic_local_strong,
    CpuAtomicLocalStrong,
    LocalEdge,
    AtomicStrong
);
edge_constructor!(
    CpuLocalValue,
    Local,
    atomic_local_weak,
    into_atomic_local_weak,
    CpuAtomicLocalWeak,
    LocalEdge,
    AtomicWeak
);
native_extractor!(into_atomic_strong, CpuAtomicStrong);
native_extractor!(into_atomic_weak, CpuAtomicWeak);

impl CpuLocalValue {
    /// Wrap native storage without allocating, retaining, or rebuilding its graph.
    pub fn from_native(mut input: CpuValue) -> Self {
        Self {
            inner: Value {
                ty: input.value_type().clone(),
                data: Some(Data::Extra(LocalExtra::Native(
                    input.inner.data.take().expect("live native value"),
                ))),
            },
        }
    }
    /// Recover the same native representation without allocating or changing
    /// ownership state. Capture/send admission separately checks movability.
    pub fn into_native(mut self) -> Result<CpuValue, Rejected<Self>> {
        if !matches!(self.inner.data, Some(Data::Extra(LocalExtra::Native(_)))) {
            return Err(Rejected {
                error: CpuError::Invalid("confined value is not native storage"),
                input: self,
            });
        }
        match self.inner.data.take().expect("live local value") {
            Data::Extra(LocalExtra::Native(data)) => Ok(CpuValue {
                inner: Value {
                    ty: self.inner.ty.clone(),
                    data: Some(data),
                },
            }),
            _ => unreachable!("native wrapper checked"),
        }
    }
    pub fn scalar(ty: CpuType, input: ScalarValue) -> Result<Self, Rejected<ScalarValue>> {
        CpuValue::scalar(ty, input).map(Self::from_native)
    }
    pub fn record(ty: CpuType, input: Vec<Self>) -> Result<Self, Rejected<Vec<Self>>> {
        build_fields::<Local>(ty, None, input).map(|inner| Self { inner })
    }
    pub fn variant(ty: CpuType, tag: usize, input: Vec<Self>) -> Result<Self, Rejected<Vec<Self>>> {
        build_fields::<Local>(ty, Some(tag), input).map(|inner| Self { inner })
    }
    pub fn atomic_strong(
        ty: CpuType,
        input: CpuAtomicStrong,
    ) -> Result<Self, Rejected<CpuAtomicStrong>> {
        CpuValue::atomic_strong(ty, input).map(Self::from_native)
    }
    pub fn atomic_weak(ty: CpuType, input: CpuAtomicWeak) -> Result<Self, Rejected<CpuAtomicWeak>> {
        CpuValue::atomic_weak(ty, input).map(Self::from_native)
    }
    pub fn value_type(&self) -> &CpuType {
        &self.inner.ty
    }
    pub fn root_id(&self) -> Option<CpuRootId> {
        self.inner.core().map(RootCore::id)
    }
    pub fn read(&self) -> CpuLocalValueRead<'_> {
        CpuLocalValueRead {
            value: self,
            ancestor: None,
        }
    }
    /// Check actual active initialization without promoting confined storage.
    pub fn check_complete(&self) -> Result<(), CpuError> {
        check(
            Work::Local(self.inner.snapshot()),
            self.value_type().domain(),
            false,
        )
    }
    pub(crate) fn check_movable(&self) -> Result<(), CpuError> {
        check(
            Work::Local(self.inner.snapshot()),
            self.value_type().domain(),
            true,
        )
    }
    pub fn lease(
        &self,
        permission: CpuPermission,
        path: &[CpuPathElement],
    ) -> Result<CpuValueLease<'_>, CpuError> {
        project(
            Work::Local(self.inner.snapshot()),
            permission,
            path,
            None,
            None,
        )
    }
    pub fn active_tag(&self) -> Result<Option<usize>, CpuError> {
        match self.inner.data.as_ref().expect("live value") {
            Data::Extra(LocalExtra::Native(v)) => active_tag_data(v),
            _ => active_tag(&self.inner),
        }
    }
    pub fn is_initialized(&self, variant: Option<usize>, ordinal: usize) -> Result<bool, CpuError> {
        match self.inner.data.as_ref().expect("live value") {
            Data::Extra(LocalExtra::Native(v)) => {
                initialized_data(&self.inner.ty, v, variant, ordinal)
            }
            _ => initialized(&self.inner, variant, ordinal),
        }
    }
    pub fn take_field(&self, variant: Option<usize>, ordinal: usize) -> Result<Self, CpuError> {
        match self.inner.data.as_ref().expect("live value") {
            Data::Extra(LocalExtra::Native(v)) => {
                take_field(fields_data(v)?, &self.inner.ty, None, variant, ordinal)
                    .map(Self::from_native)
            }
            _ => take_field(fields(&self.inner)?, &self.inner.ty, None, variant, ordinal),
        }
    }
    pub fn replace_field(
        &self,
        variant: Option<usize>,
        ordinal: usize,
        input: Self,
    ) -> Result<Option<Self>, Rejected<Self>> {
        // A native aggregate never acquires confined children. Recover a native
        // wrapper only after all checks which could reject its exact input.
        if let Some(Data::Extra(LocalExtra::Native(v))) = self.inner.data.as_ref() {
            let pin = match fields_data(v) {
                Ok(pin) => pin,
                Err(error) => return Err(Rejected { error, input }),
            };
            if !matches!(input.inner.data, Some(Data::Extra(LocalExtra::Native(_)))) {
                return Err(Rejected {
                    error: CpuError::Invalid("native aggregate requires native child"),
                    input,
                });
            }
            let native = input.into_native()?;
            return replace_field(pin, &self.inner.ty, None, &[], variant, ordinal, native)
                .map(|v| v.map(Self::from_native))
                .map_err(|r| Rejected {
                    error: r.error,
                    input: Self::from_native(r.input),
                });
        }
        match fields(&self.inner) {
            Ok(pin) => replace_field(pin, &self.inner.ty, None, &[], variant, ordinal, input),
            Err(error) => Err(Rejected { error, input }),
        }
    }
    pub fn take_fields(&self) -> Result<Vec<Self>, CpuError> {
        if let Some(Data::Extra(LocalExtra::Native(v))) = self.inner.data.as_ref() {
            let pin = fields_data(v)?;
            let active = lock(pin.storage()).slots.len();
            let (mut output, _charge) = vector(self.value_type().domain(), active)?;
            let _gate = pin.core.owner_exclusive()?;
            let mut data = lock(pin.storage());
            if data.slots.iter().any(Option::is_none) {
                return Err(CpuError::Invalid("incomplete CPU value"));
            }
            if data.slots.len() > output.capacity() {
                return Err(CpuError::Invalid("CPU aggregate changed during preflight"));
            }
            for slot in &mut data.slots {
                output.push(Self::from_native(
                    slot.take().expect("checked complete field"),
                ));
            }
            return Ok(output);
        }
        take_fields(fields(&self.inner)?, &self.inner.ty, None, &[])
    }
    pub fn replace_variant(
        &self,
        tag: usize,
        mut input: Vec<Self>,
    ) -> Result<(), Rejected<Vec<Self>>> {
        if let Some(Data::Extra(LocalExtra::Native(v))) = self.inner.data.as_ref() {
            let pin = match fields_data(v) {
                Ok(pin) => pin,
                Err(error) => return Err(Rejected { error, input }),
            };
            let prepared = (|| {
                for field in &input {
                    if !matches!(field.inner.data, Some(Data::Extra(LocalExtra::Native(_)))) {
                        return Err(CpuError::Invalid("native aggregate requires native child"));
                    }
                }
                validate_fields::<Local>(&self.inner.ty, Some(tag), &input)?;
                vector::<CpuValue>(self.value_type().domain(), input.len())
            })();
            let (mut native, _charge) = match prepared {
                Ok(v) => v,
                Err(error) => return Err(Rejected { error, input }),
            };
            for mut field in input.drain(..) {
                match field.inner.data.take().expect("live native wrapper") {
                    Data::Extra(LocalExtra::Native(data)) => native.push(CpuValue {
                        inner: Value {
                            ty: field.inner.ty.clone(),
                            data: Some(data),
                        },
                    }),
                    _ => unreachable!("native wrappers preflighted"),
                }
            }
            return match replace_variant(pin, &self.inner.ty, None, &[], tag, native) {
                Ok(()) => Ok(()),
                Err(rejected) => {
                    for field in rejected.input {
                        input.push(Self::from_native(field));
                    }
                    Err(Rejected {
                        error: rejected.error,
                        input,
                    })
                }
            };
        }
        match fields(&self.inner) {
            Ok(pin) => replace_variant(pin, &self.inner.ty, None, &[], tag, input),
            Err(error) => Err(Rejected { error, input }),
        }
    }
    pub(crate) fn drain_local_retired(retired: family::CpuLocalRetired) {
        drain_local_family(LocalRetired::Local(retired));
    }
    pub(crate) fn drain_atomic_local_retired(retired: family::CpuAtomicLocalRetired) {
        drain_local_family(LocalRetired::Atomic(retired));
    }
}
fn drain_local_family(mut retired: LocalRetired) {
    if let Some(data) = Local::retired_payload(&mut retired).data.take()
        && let Some(mut frame) = frame_from_data(data)
    {
        frame.family = Some(retired);
        drain(frame);
    }
}
macro_rules! thread_constructor {
    ($method:ident, $into:ident, $scalar:ty, $kind:ident, $case:ident) => {
        impl CpuLocalValue {
            pub fn $method(
                ty: CpuType,
                input: CpuThreadAtomicCell<$scalar>,
            ) -> Result<Self, Rejected<CpuThreadAtomicCell<$scalar>>> {
                let result = (|| {
                    if ty.kind() != CpuKind::ThreadAtomic(Type::$kind) {
                        return Err(CpuError::Invalid("CPU thread cell type"));
                    }
                    same_domain(&ty, input.native_core())?;
                    {
                        let _gate = input.native_core().owner_exclusive()?;
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    return Err(Rejected { error, input });
                }
                let owner = Charged::new_with_precharged_inline_payload(
                    ty.domain(),
                    input,
                    Resources::default(),
                    size_of::<crate::cpu_atomic::ThreadAtomic<$scalar>>(),
                )?;
                Ok(Self {
                    inner: Value {
                        ty,
                        data: Some(Data::Extra(LocalExtra::$case(owner))),
                    },
                })
            }
            /// Recover the original confined cell without replacing its root.
            pub fn $into(mut self) -> Result<CpuThreadAtomicCell<$scalar>, Rejected<Self>> {
                let core = match self.inner.data.as_ref() {
                    Some(Data::Extra(LocalExtra::$case(owner))) => owner.native_core().clone(),
                    _ => {
                        return Err(Rejected {
                            error: CpuError::Invalid("CPU thread cell extraction type"),
                            input: self,
                        });
                    }
                };
                let gate = match core.owner_exclusive() {
                    Ok(gate) => gate,
                    Err(error) => return Err(Rejected { error, input: self }),
                };
                let Some(Data::Extra(LocalExtra::$case(owner))) = self.inner.data.take() else {
                    unreachable!("thread cell type checked")
                };
                let retired = match owner.try_into_retired() {
                    Ok(retired) => retired,
                    Err(owner) => {
                        self.inner.data = Some(Data::Extra(LocalExtra::$case(owner)));
                        return Err(Rejected {
                            error: CpuError::Invalid("CPU thread cell backing is pinned"),
                            input: self,
                        });
                    }
                };
                drop(gate);
                Ok(retired.into_inner())
            }
        }
    };
}
thread_constructor!(thread_i32, into_thread_i32, i32, I32, I32);
thread_constructor!(thread_i64, into_thread_i64, i64, I64, I64);
thread_constructor!(thread_bool, into_thread_bool, bool, Bool, Bool);

fn fields<M: Engine>(value: &Value<M>) -> Result<&AggregatePin<M>, CpuError> {
    fields_data(value.data.as_ref().expect("live value"))
}
fn fields_data<M: Engine>(data: &Data<M>) -> Result<&AggregatePin<M>, CpuError> {
    match data {
        Data::Fields(pin) => Ok(pin),
        _ => Err(CpuError::Invalid("CPU value is not an aggregate")),
    }
}
fn field_range(
    ty: &CpuType,
    variant: Option<usize>,
    ordinal: usize,
) -> Result<std::ops::Range<usize>, CpuError> {
    if ty.field(variant, ordinal).is_none() {
        return Err(CpuError::Invalid("CPU aggregate field path"));
    }
    Ok(ordinal
        ..ordinal
            .checked_add(1)
            .ok_or(CpuError::Overflow("CPU field ordinal"))?)
}
fn active_tag<M: Engine>(value: &Value<M>) -> Result<Option<usize>, CpuError> {
    active_tag_data(value.data.as_ref().expect("live value"))
}
fn active_tag_data<M: Engine>(data: &Data<M>) -> Result<Option<usize>, CpuError> {
    let pin = fields_data(data)?;
    let _gate = pin.core.owner_access(CpuPermission::Read, 0..pin.extent)?;
    Ok(lock(pin.storage()).tag)
}
fn initialized<M: Engine>(
    value: &Value<M>,
    variant: Option<usize>,
    ordinal: usize,
) -> Result<bool, CpuError> {
    initialized_data(
        &value.ty,
        value.data.as_ref().expect("live value"),
        variant,
        ordinal,
    )
}
fn initialized_data<M: Engine>(
    ty: &CpuType,
    data: &Data<M>,
    variant: Option<usize>,
    ordinal: usize,
) -> Result<bool, CpuError> {
    let pin = fields_data(data)?;
    let range = field_range(ty, variant, ordinal)?;
    let _gate = pin.core.owner_access(CpuPermission::Read, range)?;
    let data = lock(pin.storage());
    if data.tag != variant {
        return Err(CpuError::Invalid("inactive CPU variant"));
    }
    data.slots
        .get(ordinal)
        .map(Option::is_some)
        .ok_or(CpuError::Invalid("CPU field ordinal"))
}
fn take_field<M: Engine>(
    pin: &AggregatePin<M>,
    ty: &CpuType,
    authority: Option<&CoreLease>,
    variant: Option<usize>,
    ordinal: usize,
) -> Result<M::Owner, CpuError> {
    let range = field_range(ty, variant, ordinal)?;
    let _gate = match authority {
        Some(claim) => claim.access(CpuPermission::Write, range)?,
        None => pin.core.owner_access(CpuPermission::Write, range)?,
    };
    let mut data = lock(pin.storage());
    if data.tag != variant {
        return Err(CpuError::Invalid("inactive CPU variant"));
    }
    data.slots
        .get_mut(ordinal)
        .and_then(Option::take)
        .ok_or(CpuError::Invalid("missing CPU field"))
}
fn replace_field<M: Engine>(
    pin: &AggregatePin<M>,
    ty: &CpuType,
    authority: Option<&CoreLease>,
    ancestors: &[ClaimPin],
    variant: Option<usize>,
    ordinal: usize,
    input: M::Owner,
) -> Result<Option<M::Owner>, Rejected<M::Owner>> {
    let prepared = (|| {
        let range = field_range(ty, variant, ordinal)?;
        let value = M::value(&input);
        if ty.field(variant, ordinal).as_ref() != Some(&value.ty) {
            return Err(CpuError::Invalid("CPU replacement field type"));
        }
        check(M::work(value.snapshot()), ty.domain(), true)?;
        Ok(range)
    })();
    let range = match prepared {
        Ok(v) => v,
        Err(error) => return Err(Rejected { error, input }),
    };
    let ancestry = match ancestor_access(ancestors, CpuPermission::Read, ty.domain()) {
        Ok(v) => v,
        Err(error) => return Err(Rejected { error, input }),
    };
    let gate = match authority {
        Some(claim) => claim.access(CpuPermission::Write, range),
        None => pin.core.owner_access(CpuPermission::Write, range),
    };
    let gate = match gate {
        Ok(v) => v,
        Err(error) => return Err(Rejected { error, input }),
    };
    let mut data = lock(pin.storage());
    if data.tag != variant {
        drop(data);
        drop(gate);
        return Err(Rejected {
            error: CpuError::Invalid("inactive CPU variant"),
            input,
        });
    }
    let old = data.slots[ordinal].replace(input);
    drop(data);
    drop(gate);
    drop(ancestry);
    Ok(old)
}
fn take_fields<M: Engine>(
    pin: &AggregatePin<M>,
    ty: &CpuType,
    authority: Option<&CoreLease>,
    ancestors: &[ClaimPin],
) -> Result<Vec<M::Owner>, CpuError> {
    let active = lock(pin.storage()).slots.len();
    let mut output = reserved_vector(ty.domain(), active)?;
    let _ancestry = ancestor_access(ancestors, CpuPermission::Read, ty.domain())?;
    let _gate = match authority {
        Some(claim) => claim.access(CpuPermission::Write, 0..pin.extent)?,
        None => pin.core.owner_exclusive()?,
    };
    let mut data = lock(pin.storage());
    if data.slots.iter().any(Option::is_none) {
        return Err(CpuError::Invalid("incomplete CPU value"));
    }
    if data.slots.len() > output.values.capacity() {
        return Err(CpuError::Invalid("CPU aggregate changed during preflight"));
    }
    for slot in &mut data.slots {
        output
            .values
            .push(slot.take().expect("checked complete field"));
    }
    Ok(output.values)
}
fn replace_variant<M: Engine>(
    pin: &AggregatePin<M>,
    ty: &CpuType,
    authority: Option<&CoreLease>,
    ancestors: &[ClaimPin],
    tag: usize,
    mut input: Vec<M::Owner>,
) -> Result<(), Rejected<Vec<M::Owner>>> {
    let prepared = (|| {
        validate_fields::<M>(ty, Some(tag), &input)?;
        reserved_vector::<Option<M::Owner>>(ty.domain(), input.len())
    })();
    let mut staged = match prepared {
        Ok(v) => v,
        Err(error) => return Err(Rejected { error, input }),
    };
    let ancestry = match ancestor_access(ancestors, CpuPermission::Read, ty.domain()) {
        Ok(v) => v,
        Err(error) => return Err(Rejected { error, input }),
    };
    let gate = match authority {
        Some(claim) => claim.access(CpuPermission::Write, 0..pin.extent),
        None => pin.core.owner_exclusive(),
    };
    let gate = match gate {
        Ok(v) => v,
        Err(error) => return Err(Rejected { error, input }),
    };
    // No rejection remains after input owners enter staged initialized slots.
    for value in input.drain(..) {
        staged.values.push(Some(value));
    }
    let mut data = lock(pin.storage());
    let mut old_slots = mem::replace(&mut data.slots, staged.values);
    let old_charge = data
        .continuation
        .as_mut()
        .expect("aggregate continuation")
        .slots_charge
        .replace(staged.charge)
        .expect("aggregate slot accounting");
    data.tag = Some(tag);
    drop(data);
    drop(gate);
    drop(ancestry);
    while let Some(slot) = old_slots.pop() {
        drop(slot);
    }
    drop(old_slots);
    drop(old_charge);
    Ok(())
}

impl fmt::Debug for CpuValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuValue")
            .field("type", self.value_type())
            .field("root", &self.root_id())
            .finish()
    }
}
impl fmt::Debug for CpuLocalValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuLocalValue")
            .field("type", self.value_type())
            .field("root", &self.root_id())
            .finish()
    }
}

/// Read-only native facade, borrowing the exact logical owner.
#[derive(Clone, Copy)]
pub struct CpuValueRead<'a> {
    value: &'a CpuValue,
    ancestor: Option<&'a RootCore>,
}
/// Read-only confined facade. It may mint native tickets for eligible subtrees.
#[derive(Clone, Copy)]
pub struct CpuLocalValueRead<'a> {
    value: &'a CpuLocalValue,
    ancestor: Option<&'a RootCore>,
}

impl<'a> CpuValueRead<'a> {
    pub(crate) fn with_ancestor(mut self, ancestor: &'a RootCore) -> Self {
        self.ancestor = Some(ancestor);
        self
    }
    pub fn value_type(self) -> &'a CpuType {
        self.value.value_type()
    }
    pub fn root_id(self) -> Option<CpuRootId> {
        self.value.root_id()
    }
    pub fn lease(self, path: &[CpuPathElement]) -> Result<CpuValueLease<'a>, CpuError> {
        project(
            Work::Native(self.value.inner.snapshot()),
            CpuPermission::Read,
            path,
            self.ancestor,
            None,
        )
    }
    pub fn scalar(self) -> Result<ScalarValue, CpuError> {
        self.lease(&[])?.scalar()
    }
    pub fn active_tag(self) -> Result<Option<usize>, CpuError> {
        let _gate = self
            .ancestor
            .map(|root| root.owner_access(CpuPermission::Read, 0..1))
            .transpose()?;
        self.value.active_tag()
    }
    pub fn is_initialized(self, variant: Option<usize>, ordinal: usize) -> Result<bool, CpuError> {
        let _gate = self
            .ancestor
            .map(|root| root.owner_access(CpuPermission::Read, 0..1))
            .transpose()?;
        self.value.is_initialized(variant, ordinal)
    }
}
impl<'a> CpuLocalValueRead<'a> {
    pub(crate) fn with_ancestor(mut self, ancestor: &'a RootCore) -> Self {
        self.ancestor = Some(ancestor);
        self
    }
    pub fn value_type(self) -> &'a CpuType {
        self.value.value_type()
    }
    pub fn root_id(self) -> Option<CpuRootId> {
        self.value.root_id()
    }
    pub fn lease(self, path: &[CpuPathElement]) -> Result<CpuValueLease<'a>, CpuError> {
        project(
            Work::Local(self.value.inner.snapshot()),
            CpuPermission::Read,
            path,
            self.ancestor,
            None,
        )
    }
    pub fn scalar(self) -> Result<ScalarValue, CpuError> {
        self.lease(&[])?.scalar()
    }
    pub fn active_tag(self) -> Result<Option<usize>, CpuError> {
        let _gate = self
            .ancestor
            .map(|root| root.owner_access(CpuPermission::Read, 0..1))
            .transpose()?;
        self.value.active_tag()
    }
    pub fn is_initialized(self, variant: Option<usize>, ordinal: usize) -> Result<bool, CpuError> {
        let _gate = self
            .ancestor
            .map(|root| root.owner_access(CpuPermission::Read, 0..1))
            .transpose()?;
        self.value.is_initialized(variant, ordinal)
    }
    /// Read an actual confined numeric cell without lending confined metadata.
    pub fn thread_load(
        self,
        path: &[CpuPathElement],
        order: Order,
    ) -> Result<ScalarValue, CpuCellError> {
        thread_access(self, path, None, order)
    }
    /// Thread-atomic mutation is explicit interior authority, not ordinary Write.
    pub fn thread_store(
        self,
        path: &[CpuPathElement],
        value: ScalarValue,
        order: Order,
    ) -> Result<(), CpuCellError> {
        thread_access(self, path, Some(value), order).map(|_| ())
    }
}

enum Target {
    Scalar(ScalarValue),
    Text(CpuTextLease),
    Bytes(CpuBytesLease),
    Buffer(CpuBufferLease),
    I32(CpuAtomicCellLease<i32>),
    I64(CpuAtomicCellLease<i64>),
    Bool(CpuAtomicCellLease<bool>),
    Fields {
        pin: AggregatePin<Native>,
        claim: CoreLease,
    },
    Edge {
        pin: EdgePin<Native>,
        claim: CoreLease,
    },
}
/// An affine native ticket. Its lifetime names the original logical owner, not
/// the parent ticket or any confined metadata. Derived claims preserve ancestry.
#[must_use]
pub struct CpuValueLease<'a> {
    ticket: CpuNativeLeaseTicket,
    _owner: PhantomData<&'a ()>,
}

/// Native-only backing and ledger authority. Construction stays inside the
/// storage engine; source execution must additionally retain its logical origin.
/// This is never exposed as a detached public host lease.
pub(crate) struct CpuNativeLeaseTicket {
    ty: CpuType,
    permission: CpuPermission,
    target: Target,
    ancestors: Vec<ClaimPin>,
    _claims: VectorCharge,
}

fn normalize(work: Work) -> Work {
    match work {
        Work::Local(Snapshot {
            data: SnapshotData::Extra(LocalSnapshot::Native(value)),
            ..
        }) => Work::Native(value),
        other => other,
    }
}
fn work_type(work: &Work) -> &CpuType {
    match work {
        Work::Native(v) => &v.ty,
        Work::Local(v) => &v.ty,
    }
}
fn claim_for(
    core: &RootCore,
    parent: Option<&CoreLease>,
    permission: CpuPermission,
    range: std::ops::Range<usize>,
) -> Result<CoreLease, CpuError> {
    match parent {
        Some(parent) => parent.reborrow(permission, range),
        None => core.lease(permission, range),
    }
}
fn projection_claim_for(
    core: &RootCore,
    parent: Option<&CoreLease>,
    permission: CpuPermission,
    range: std::ops::Range<usize>,
    kind: LoanKind,
) -> Result<CoreLease, CpuError> {
    match parent {
        Some(parent) => parent.project(permission, range, kind),
        None => core.project(permission, range, kind),
    }
}
fn step<M: Engine>(
    snapshot: Snapshot<M>,
    permission: CpuPermission,
    element: CpuPathElement,
    parent: Option<&CoreLease>,
    claims: &mut Vec<ClaimPin>,
) -> Result<Work, CpuError> {
    match (snapshot.data, element) {
        (SnapshotData::Fields(pin), CpuPathElement::Field { variant, ordinal }) => {
            let range = field_range(&snapshot.ty, variant, ordinal)?;
            let field = snapshot
                .ty
                .field(variant, ordinal)
                .ok_or(CpuError::Invalid("CPU field type"))?;
            // Inline scalar bits have no independent root. Their containing
            // slot is the terminal Data claim, not merely an ancestor pin.
            let kind = if matches!(field.kind(), CpuKind::Scalar(_)) {
                LoanKind::Data
            } else {
                LoanKind::Stability
            };
            let claim = projection_claim_for(&pin.core, parent, permission, range, kind)?;
            let next = {
                let data = lock(pin.storage());
                if data.tag != variant {
                    return Err(CpuError::Invalid("inactive CPU variant"));
                }
                let value = data
                    .slots
                    .get(ordinal)
                    .and_then(Option::as_ref)
                    .ok_or(CpuError::Invalid("missing CPU field"))?;
                M::value(value).snapshot()
            };
            claims.push(pin_claim(snapshot.ty.domain(), claim)?);
            Ok(M::work(next))
        }
        (SnapshotData::Edge(pin), CpuPathElement::SharedPayload) => {
            if permission != CpuPermission::Read {
                return Err(CpuError::Invalid("Write path crosses shared payload"));
            }
            let claim = projection_claim_for(
                M::edge_info(pin.edge()).3,
                parent,
                CpuPermission::Read,
                0..1,
                LoanKind::Stability,
            )?;
            let next = M::payload(pin.edge())?.snapshot();
            claims.push(pin_claim(snapshot.ty.domain(), claim)?);
            Ok(M::work(next))
        }
        _ => Err(CpuError::Invalid("CPU projection path")),
    }
}
fn project<'a>(
    current: Work,
    permission: CpuPermission,
    path: &[CpuPathElement],
    ancestor: Option<&RootCore>,
    parent: Option<&CoreLease>,
) -> Result<CpuValueLease<'a>, CpuError> {
    Ok(CpuValueLease {
        ticket: project_ticket(current, permission, path, ancestor, parent)?,
        _owner: PhantomData,
    })
}

fn project_ticket(
    mut current: Work,
    permission: CpuPermission,
    path: &[CpuPathElement],
    ancestor: Option<&RootCore>,
    parent: Option<&CoreLease>,
) -> Result<CpuNativeLeaseTicket, CpuError> {
    if path.len() > MAX_PATH {
        return Err(CpuError::Quota("CPU projection depth"));
    }
    if permission == CpuPermission::Write && path.contains(&CpuPathElement::SharedPayload) {
        return Err(CpuError::Invalid("Write path crosses shared payload"));
    }
    let domain = work_type(&current).domain().clone();
    domain.debit_work(
        u64::try_from(path.len())
            .map_err(|_| CpuError::Overflow("CPU projection work"))?
            .saturating_add(1),
    )?;
    let capacity = path
        .len()
        .checked_add(usize::from(ancestor.is_some()))
        .ok_or(CpuError::Overflow("CPU projection claims"))?;
    let mut ancestors = reserved_vector(&domain, capacity)?;
    if let Some(root) = ancestor {
        ancestors
            .values
            .push(pin_claim(&domain, root.lease(CpuPermission::Read, 0..1)?)?);
    }
    for (index, &element) in path.iter().enumerate() {
        current = normalize(current);
        let authority = if index == 0 { parent } else { None };
        current = match current {
            Work::Native(v) => step(v, permission, element, authority, &mut ancestors.values)?,
            Work::Local(v) => step(v, permission, element, authority, &mut ancestors.values)?,
        };
    }
    let snapshot = match normalize(current) {
        Work::Native(v) => v,
        Work::Local(_) => return Err(CpuError::Invalid("confined target has no native ticket")),
    };
    let parent = if path.is_empty() { parent } else { None };
    let ty = snapshot.ty;
    if permission == CpuPermission::Read && !ty.capabilities().share {
        return Err(CpuError::Invalid("native Read ticket requires Share"));
    }
    let target = match snapshot.data {
        SnapshotData::Scalar(v) => Target::Scalar(v),
        SnapshotData::Text(v) => {
            if parent.is_some() {
                return Err(CpuError::Invalid("text projection requires typed reborrow"));
            }
            Target::Text(v.lease(permission)?)
        }
        SnapshotData::Bytes(v) => {
            if parent.is_some() {
                return Err(CpuError::Invalid(
                    "bytes projection requires typed reborrow",
                ));
            }
            Target::Bytes(v.lease(permission)?)
        }
        SnapshotData::Buffer(v) => {
            if parent.is_some() {
                return Err(CpuError::Invalid(
                    "buffer projection requires typed reborrow",
                ));
            }
            Target::Buffer(v.lease(permission)?)
        }
        SnapshotData::I32(v) => Target::I32(v.lease(permission)?),
        SnapshotData::I64(v) => Target::I64(v.lease(permission)?),
        SnapshotData::Bool(v) => Target::Bool(v.lease(permission)?),
        SnapshotData::Fields(pin) => {
            let claim = claim_for(&pin.core, parent, permission, 0..pin.extent)?;
            Target::Fields { pin, claim }
        }
        SnapshotData::Edge(pin) => {
            let claim = claim_for(Native::edge_info(pin.edge()).3, parent, permission, 0..1)?;
            Target::Edge { pin, claim }
        }
        SnapshotData::Extra(v) => match v {},
    };
    Ok(CpuNativeLeaseTicket {
        ty,
        permission,
        target,
        ancestors: ancestors.values,
        _claims: ancestors.charge,
    })
}
struct AncestorAccess<'a> {
    _gates: Vec<RootAccess<'a>>,
    _charge: VectorCharge,
}
fn ancestor_access<'a>(
    claims: &'a [ClaimPin],
    permission: CpuPermission,
    domain: &Arc<CpuDomain>,
) -> Result<AncestorAccess<'a>, CpuError> {
    let (gates, charge) = vector(domain, claims.len())?;
    let mut access = AncestorAccess {
        _gates: gates,
        _charge: charge,
    };
    for claim in claims {
        access
            ._gates
            .push(claim.projection_access(permission, claim.range())?);
    }
    Ok(access)
}
fn inherit_claim(
    claim: &ClaimPin,
    permission: CpuPermission,
    domain: &Arc<CpuDomain>,
) -> Result<ClaimPin, CpuError> {
    if permission == CpuPermission::Read && claim.permission() == CpuPermission::Write {
        let narrowed = claim.project(permission, claim.range(), claim.kind())?;
        pin_claim(domain, narrowed)
    } else {
        Ok(claim.clone())
    }
}
impl<'a> CpuValueLease<'a> {
    pub fn value_type(&self) -> &CpuType {
        self.ticket.value_type()
    }

    pub fn permission(&self) -> CpuPermission {
        self.ticket.permission()
    }

    pub fn root_id(&self) -> Option<CpuRootId> {
        self.ticket.root_id()
    }

    pub fn scalar(&self) -> Result<ScalarValue, CpuError> {
        self.ticket.scalar()
    }

    pub fn text(&self) -> Result<&str, CpuError> {
        self.ticket.text()
    }

    pub fn bytes(&self) -> Result<&[u8], CpuError> {
        self.ticket.bytes()
    }

    pub fn buffer_get(&self, index: usize) -> Result<i64, CpuError> {
        self.ticket.buffer_get(index)
    }

    pub fn buffer_set(&self, index: usize, value: i64) -> Result<(), CpuError> {
        self.ticket.buffer_set(index, value)
    }

    pub fn atomic_load(&self, order: Order) -> Result<ScalarValue, CpuCellError> {
        self.ticket.atomic_load(order)
    }

    pub fn atomic_store(&self, value: ScalarValue, order: Order) -> Result<(), CpuCellError> {
        self.ticket.atomic_store(value, order)
    }

    /// Narrow or preserve authority without extending the original owner's life.
    pub fn reborrow(&self, permission: CpuPermission) -> Result<Self, CpuError> {
        Ok(Self {
            ticket: self.ticket.reborrow(permission)?,
            _owner: PhantomData,
        })
    }

    /// Derived tickets retain the original owner, not a borrow of this ticket.
    pub fn project(
        &self,
        permission: CpuPermission,
        path: &[CpuPathElement],
    ) -> Result<Self, CpuError> {
        Ok(Self {
            ticket: self.ticket.project(permission, path)?,
            _owner: PhantomData,
        })
    }

    pub fn active_tag(&self) -> Result<Option<usize>, CpuError> {
        self.ticket.active_tag()
    }

    pub fn is_initialized(&self, variant: Option<usize>, ordinal: usize) -> Result<bool, CpuError> {
        self.ticket.is_initialized(variant, ordinal)
    }

    pub fn take_field(&self, variant: Option<usize>, ordinal: usize) -> Result<CpuValue, CpuError> {
        self.ticket.take_field(variant, ordinal)
    }

    pub fn replace_field(
        &self,
        variant: Option<usize>,
        ordinal: usize,
        input: CpuValue,
    ) -> Result<Option<CpuValue>, Rejected<CpuValue>> {
        self.ticket.replace_field(variant, ordinal, input)
    }

    pub fn take_fields(&self) -> Result<Vec<CpuValue>, CpuError> {
        self.ticket.take_fields()
    }

    pub fn replace_variant(
        &self,
        tag: usize,
        input: Vec<CpuValue>,
    ) -> Result<(), Rejected<Vec<CpuValue>>> {
        self.ticket.replace_variant(tag, input)
    }

    pub fn atomic_fetch_neg(&self, order: Order) -> Result<ScalarValue, CpuCellError> {
        self.ticket.atomic_fetch_neg(order)
    }

    pub fn atomic_fetch_not(&self, order: Order) -> Result<bool, CpuCellError> {
        self.ticket.atomic_fetch_not(order)
    }
}

impl CpuNativeLeaseTicket {
    pub fn value_type(&self) -> &CpuType {
        &self.ty
    }
    pub fn permission(&self) -> CpuPermission {
        self.permission
    }
    pub fn root_id(&self) -> Option<CpuRootId> {
        match &self.target {
            Target::Scalar(_) => None,
            Target::Text(v) => Some(v.root_id()),
            Target::Bytes(v) => Some(v.root_id()),
            Target::Buffer(v) => Some(v.root_id()),
            Target::I32(v) => Some(v.root_id()),
            Target::I64(v) => Some(v.root_id()),
            Target::Bool(v) => Some(v.root_id()),
            Target::Fields { claim, .. } | Target::Edge { claim, .. } => Some(claim.root_id()),
        }
    }
    fn access(&self, permission: CpuPermission) -> Result<AncestorAccess<'_>, CpuError> {
        if permission == CpuPermission::Write && self.permission != CpuPermission::Write {
            return Err(CpuError::Invalid("native ticket is read-only"));
        }
        ancestor_access(&self.ancestors, CpuPermission::Read, self.ty.domain())
    }
    pub fn scalar(&self) -> Result<ScalarValue, CpuError> {
        let _gates = self.access(CpuPermission::Read)?;
        match self.target {
            Target::Scalar(v) => Ok(v),
            _ => Err(CpuError::Invalid("CPU value is not scalar")),
        }
    }
    pub fn text(&self) -> Result<&str, CpuError> {
        let _gates = self.access(CpuPermission::Read)?;
        match &self.target {
            Target::Text(v) => v.as_str(),
            _ => Err(CpuError::Invalid("CPU value is not text")),
        }
    }
    pub fn bytes(&self) -> Result<&[u8], CpuError> {
        let _gates = self.access(CpuPermission::Read)?;
        match &self.target {
            Target::Bytes(v) => v.as_slice(),
            _ => Err(CpuError::Invalid("CPU value is not bytes")),
        }
    }
    pub fn buffer_get(&self, index: usize) -> Result<i64, CpuError> {
        let _gates = self.access(CpuPermission::Read)?;
        match &self.target {
            Target::Buffer(v) => v.get(index),
            _ => Err(CpuError::Invalid("CPU value is not buffer")),
        }
    }
    pub fn buffer_set(&self, index: usize, value: i64) -> Result<(), CpuError> {
        let _gates = self.access(CpuPermission::Write)?;
        match &self.target {
            Target::Buffer(v) => v.set(index, value),
            _ => Err(CpuError::Invalid("CPU value is not buffer")),
        }
    }
    pub fn atomic_load(&self, order: Order) -> Result<ScalarValue, CpuCellError> {
        let _gates = self.access(CpuPermission::Read)?;
        match &self.target {
            Target::I32(v) => v.load(order).map(ScalarValue::I32),
            Target::I64(v) => v.load(order).map(ScalarValue::I64),
            Target::Bool(v) => v.load(order).map(ScalarValue::Bool),
            _ => Err(CpuError::Invalid("CPU value is not process atomic").into()),
        }
    }
    pub fn atomic_store(&self, value: ScalarValue, order: Order) -> Result<(), CpuCellError> {
        let _gates = self.access(CpuPermission::Read)?;
        match (&self.target, value) {
            (Target::I32(v), ScalarValue::I32(n)) => v.store(n, order),
            (Target::I64(v), ScalarValue::I64(n)) => v.store(n, order),
            (Target::Bool(v), ScalarValue::Bool(n)) => v.store(n, order),
            _ => Err(CpuError::Invalid("CPU atomic operand type").into()),
        }
    }
    /// Narrow native claims; the host wrapper separately retains the owner lifetime.
    pub fn reborrow(&self, permission: CpuPermission) -> Result<Self, CpuError> {
        if permission == CpuPermission::Write && self.permission != CpuPermission::Write {
            return Err(CpuError::Invalid("native ticket permission widening"));
        }
        let mut ancestors = reserved_vector(self.ty.domain(), self.ancestors.len())?;
        for claim in &self.ancestors {
            ancestors
                .values
                .push(inherit_claim(claim, permission, self.ty.domain())?);
        }
        let target = match &self.target {
            Target::Scalar(v) => Target::Scalar(*v),
            Target::Text(v) if permission == CpuPermission::Read => {
                Target::Text(v.sublease(0..v.len())?)
            }
            Target::Bytes(v) if permission == CpuPermission::Read => {
                Target::Bytes(v.sublease(0..v.len())?)
            }
            Target::Text(_) | Target::Bytes(_) => {
                return Err(CpuError::Invalid("immutable octet Write ticket"));
            }
            Target::Buffer(v) => Target::Buffer(v.reborrow(permission, v.range())?),
            Target::I32(v) => Target::I32(v.reborrow(permission)?),
            Target::I64(v) => Target::I64(v.reborrow(permission)?),
            Target::Bool(v) => Target::Bool(v.reborrow(permission)?),
            Target::Fields { pin, claim } => Target::Fields {
                pin: pin.clone(),
                claim: claim.reborrow(permission, claim.range())?,
            },
            Target::Edge { pin, claim } => Target::Edge {
                pin: pin.clone(),
                claim: claim.reborrow(permission, claim.range())?,
            },
        };
        Ok(Self {
            ty: self.ty.clone(),
            permission,
            target,
            ancestors: ancestors.values,
            _claims: ancestors.charge,
        })
    }
    /// Project from an aggregate ticket without tying the child to this ticket.
    pub fn project(
        &self,
        permission: CpuPermission,
        path: &[CpuPathElement],
    ) -> Result<Self, CpuError> {
        if path.is_empty() {
            return self.reborrow(permission);
        }
        if permission == CpuPermission::Write && self.permission != CpuPermission::Write {
            return Err(CpuError::Invalid("native ticket permission widening"));
        }
        let (snapshot, parent) = match &self.target {
            Target::Fields { pin, claim } => (
                Snapshot {
                    ty: self.ty.clone(),
                    data: SnapshotData::Fields(pin.clone()),
                },
                claim,
            ),
            Target::Edge { pin, claim } => (
                Snapshot {
                    ty: self.ty.clone(),
                    data: SnapshotData::Edge(pin.clone()),
                },
                claim,
            ),
            _ => {
                return Err(CpuError::Invalid(
                    "CPU projection requires aggregate or shared edge",
                ));
            }
        };
        // Reserve the full final chain before deriving any claims. The temporary
        // child's own reservation stays live until its vector has been moved.
        let needed = self
            .ancestors
            .len()
            .checked_add(path.len())
            .ok_or(CpuError::Overflow("CPU projection claims"))?;
        let mut ancestors = reserved_vector(self.ty.domain(), needed)?;
        for claim in &self.ancestors {
            ancestors
                .values
                .push(inherit_claim(claim, permission, self.ty.domain())?);
        }
        let mut child =
            project_ticket(Work::Native(snapshot), permission, path, None, Some(parent))?;
        ancestors.values.append(&mut child.ancestors);
        child.ancestors = ancestors.values;
        child._claims = ancestors.charge;
        Ok(child)
    }
    pub fn active_tag(&self) -> Result<Option<usize>, CpuError> {
        let _gates = self.access(CpuPermission::Read)?;
        match &self.target {
            Target::Fields { pin, claim } => {
                let _gate = claim.access(CpuPermission::Read, claim.range())?;
                Ok(lock(pin.storage()).tag)
            }
            _ => Err(CpuError::Invalid("CPU value is not aggregate")),
        }
    }
    pub fn is_initialized(&self, variant: Option<usize>, ordinal: usize) -> Result<bool, CpuError> {
        let _gates = self.access(CpuPermission::Read)?;
        let range = field_range(&self.ty, variant, ordinal)?;
        match &self.target {
            Target::Fields { pin, claim } => {
                let _gate = claim.access(CpuPermission::Read, range)?;
                let data = lock(pin.storage());
                if data.tag != variant {
                    return Err(CpuError::Invalid("inactive CPU variant"));
                }
                Ok(data.slots[ordinal].is_some())
            }
            _ => Err(CpuError::Invalid("CPU value is not aggregate")),
        }
    }
    pub fn take_field(&self, variant: Option<usize>, ordinal: usize) -> Result<CpuValue, CpuError> {
        let _gates = self.access(CpuPermission::Write)?;
        match &self.target {
            Target::Fields { pin, claim } => {
                take_field(pin, &self.ty, Some(claim), variant, ordinal)
            }
            _ => Err(CpuError::Invalid("CPU value is not aggregate")),
        }
    }
    pub fn replace_field(
        &self,
        variant: Option<usize>,
        ordinal: usize,
        input: CpuValue,
    ) -> Result<Option<CpuValue>, Rejected<CpuValue>> {
        match &self.target {
            Target::Fields { pin, claim } => replace_field(
                pin,
                &self.ty,
                Some(claim),
                &self.ancestors,
                variant,
                ordinal,
                input,
            ),
            _ => Err(Rejected {
                error: CpuError::Invalid("CPU value is not aggregate"),
                input,
            }),
        }
    }
    pub fn take_fields(&self) -> Result<Vec<CpuValue>, CpuError> {
        match &self.target {
            Target::Fields { pin, claim } => {
                take_fields(pin, &self.ty, Some(claim), &self.ancestors)
            }
            _ => Err(CpuError::Invalid("CPU value is not aggregate")),
        }
    }
    pub fn replace_variant(
        &self,
        tag: usize,
        input: Vec<CpuValue>,
    ) -> Result<(), Rejected<Vec<CpuValue>>> {
        match &self.target {
            Target::Fields { pin, claim } => {
                replace_variant(pin, &self.ty, Some(claim), &self.ancestors, tag, input)
            }
            _ => Err(Rejected {
                error: CpuError::Invalid("CPU value is not aggregate"),
                input,
            }),
        }
    }
}

fn thread_access(
    read: CpuLocalValueRead<'_>,
    path: &[CpuPathElement],
    value: Option<ScalarValue>,
    order: Order,
) -> Result<ScalarValue, CpuCellError> {
    if path.len() > MAX_PATH {
        return Err(CpuError::Quota("CPU projection depth").into());
    }
    let domain = read.value.value_type().domain();
    let mut claims = reserved_vector(domain, path.len().saturating_add(1))?;
    if let Some(root) = read.ancestor {
        claims
            .values
            .push(pin_claim(domain, root.lease(CpuPermission::Read, 0..1)?)?);
    }
    let mut current = Work::Local(read.value.inner.snapshot());
    for &element in path {
        current = normalize(current);
        current = match current {
            Work::Local(v) => step(v, CpuPermission::Read, element, None, &mut claims.values)?,
            Work::Native(v) => step(v, CpuPermission::Read, element, None, &mut claims.values)?,
        };
    }
    let _gates = ancestor_access(&claims.values, CpuPermission::Read, domain)?;
    match (current, value) {
        (
            Work::Local(Snapshot {
                data: SnapshotData::Extra(LocalSnapshot::I32(cell)),
                ..
            }),
            value,
        ) => match value {
            None => cell.load(order).map(ScalarValue::I32),
            Some(ScalarValue::I32(v)) => cell.store(v, order).map(|()| ScalarValue::I32(v)),
            _ => Err(CpuError::Invalid("CPU thread operand type").into()),
        },
        (
            Work::Local(Snapshot {
                data: SnapshotData::Extra(LocalSnapshot::I64(cell)),
                ..
            }),
            value,
        ) => match value {
            None => cell.load(order).map(ScalarValue::I64),
            Some(ScalarValue::I64(v)) => cell.store(v, order).map(|()| ScalarValue::I64(v)),
            _ => Err(CpuError::Invalid("CPU thread operand type").into()),
        },
        (
            Work::Local(Snapshot {
                data: SnapshotData::Extra(LocalSnapshot::Bool(cell)),
                ..
            }),
            value,
        ) => match value {
            None => cell.load(order).map(ScalarValue::Bool),
            Some(ScalarValue::Bool(v)) => cell.store(v, order).map(|()| ScalarValue::Bool(v)),
            _ => Err(CpuError::Invalid("CPU thread operand type").into()),
        },
        _ => Err(CpuError::Invalid("CPU value is not thread atomic").into()),
    }
}

macro_rules! atomic_operand {
    ($name:ident, $method:ident; $($case:ident),+ $(,)?) => {
        impl CpuNativeLeaseTicket {
            pub fn $name(&self, value: ScalarValue, order: Order) -> Result<ScalarValue, CpuCellError> {
                let _gates = self.access(CpuPermission::Read)?;
                match (&self.target, value) {
                    $((Target::$case(cell), ScalarValue::$case(value)) => cell.$method(value, order).map(ScalarValue::$case),)+
                    _ => Err(CpuError::Invalid("CPU atomic operand type").into()),
                }
            }
        }
        impl CpuValueLease<'_> {
            pub fn $name(&self, value: ScalarValue, order: Order) -> Result<ScalarValue, CpuCellError> {
                self.ticket.$name(value, order)
            }
        }
    };
}
atomic_operand!(atomic_exchange, exchange; I32, I64, Bool);
atomic_operand!(atomic_fetch_and, fetch_and; I32, I64, Bool);
atomic_operand!(atomic_fetch_or, fetch_or; I32, I64, Bool);
atomic_operand!(atomic_fetch_xor, fetch_xor; I32, I64, Bool);
atomic_operand!(atomic_fetch_add, fetch_add; I32, I64);
atomic_operand!(atomic_fetch_sub, fetch_sub; I32, I64);
atomic_operand!(atomic_fetch_mul, fetch_mul; I32, I64);
atomic_operand!(atomic_fetch_div, fetch_div; I32, I64);
atomic_operand!(atomic_fetch_rem, fetch_rem; I32, I64);
atomic_operand!(atomic_fetch_shl, fetch_shl; I32, I64);
atomic_operand!(atomic_fetch_shr, fetch_shr; I32, I64);
macro_rules! atomic_compare {
    ($name:ident, $method:ident) => {
        impl CpuNativeLeaseTicket {
            pub fn $name(
                &self,
                current: ScalarValue,
                new: ScalarValue,
                success: Order,
                failure: Order,
            ) -> Result<(ScalarValue, bool), CpuCellError> {
                let _gates = self.access(CpuPermission::Read)?;
                match (&self.target, current, new) {
                    (Target::I32(cell), ScalarValue::I32(current), ScalarValue::I32(new)) => cell
                        .$method(current, new, success, failure)
                        .map(|(value, changed)| (ScalarValue::I32(value), changed)),
                    (Target::I64(cell), ScalarValue::I64(current), ScalarValue::I64(new)) => cell
                        .$method(current, new, success, failure)
                        .map(|(value, changed)| (ScalarValue::I64(value), changed)),
                    (Target::Bool(cell), ScalarValue::Bool(current), ScalarValue::Bool(new)) => {
                        cell.$method(current, new, success, failure)
                            .map(|(value, changed)| (ScalarValue::Bool(value), changed))
                    }
                    _ => Err(CpuError::Invalid("CPU atomic operand type").into()),
                }
            }
        }
        impl CpuValueLease<'_> {
            pub fn $name(
                &self,
                current: ScalarValue,
                new: ScalarValue,
                success: Order,
                failure: Order,
            ) -> Result<(ScalarValue, bool), CpuCellError> {
                self.ticket.$name(current, new, success, failure)
            }
        }
    };
}
atomic_compare!(atomic_compare_exchange, compare_exchange);
atomic_compare!(atomic_compare_exchange_weak, compare_exchange_weak);
impl CpuNativeLeaseTicket {
    pub fn atomic_fetch_neg(&self, order: Order) -> Result<ScalarValue, CpuCellError> {
        let _gates = self.access(CpuPermission::Read)?;
        match &self.target {
            Target::I32(cell) => cell.fetch_neg(order).map(ScalarValue::I32),
            Target::I64(cell) => cell.fetch_neg(order).map(ScalarValue::I64),
            _ => Err(CpuError::Invalid("CPU atomic integer required").into()),
        }
    }
    pub fn atomic_fetch_not(&self, order: Order) -> Result<bool, CpuCellError> {
        let _gates = self.access(CpuPermission::Read)?;
        match &self.target {
            Target::Bool(cell) => cell.fetch_not(order),
            _ => Err(CpuError::Invalid("CPU atomic bool required").into()),
        }
    }
}
impl fmt::Debug for CpuValueLease<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuValueLease")
            .field("type", &self.ticket.ty)
            .field("root", &self.root_id())
            .field("permission", &self.ticket.permission)
            .finish()
    }
}
#[cfg(test)]
#[path = "cpu_values_tests.rs"]
mod tests;
