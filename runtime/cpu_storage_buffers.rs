//! Affine, quota-accounted native buffers with scalar-only access.

use super::{Charged, CoreLease, CpuPermission, CpuRootId, Rejected, RootCore};
use crate::cpu_domain::{CpuDomain, CpuError, Reservation, Resources};
use std::fmt;
use std::mem::size_of;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard};

// Backing storage must retire before either capacity debit is refunded.
struct Allocation {
    values: Vec<i64>,
    _capacity: Reservation,
    _excess_capacity: Option<Reservation>,
}

/// An affine native buffer. Moving it preserves its original allocation.
///
/// Scalar operations authenticate root access before taking the data lock.
/// No borrowed data or locking guard escapes an operation.
pub struct CpuBuffer {
    storage: Charged<Mutex<Allocation>>,
    core: RootCore,
    len: usize,
    capacity: usize,
}

#[derive(Clone)]
pub(crate) struct CpuBufferPin {
    storage: Charged<Mutex<Allocation>>,
    core: RootCore,
    len: usize,
}

impl fmt::Debug for CpuBufferPin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("CpuBufferPin")
            .field(&self.core.id())
            .finish()
    }
}

impl CpuBufferPin {
    pub(crate) fn native_core(&self) -> &RootCore {
        &self.core
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn lease(&self, permission: CpuPermission) -> Result<CpuBufferLease, CpuError> {
        let claim = self.core.lease(permission, 0..self.len)?;
        Ok(CpuBufferLease {
            storage: self.storage.clone(),
            claim,
        })
    }
}

/// An affine range claim that pins both storage and its physical accounting.
///
/// Scalar indices are relative to this lease. Reborrow ranges are absolute
/// element coordinates in the original root.
pub struct CpuBufferLease {
    storage: Charged<Mutex<Allocation>>,
    claim: CoreLease,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn capacity_bytes(capacity: usize) -> Result<usize, CpuError> {
    capacity
        .checked_mul(size_of::<i64>())
        .ok_or(CpuError::Overflow("payload_bytes"))
}

fn scalar_range(index: usize) -> Result<Range<usize>, CpuError> {
    let end = index
        .checked_add(1)
        .ok_or(CpuError::Overflow("buffer index"))?;
    Ok(index..end)
}

fn prepare_allocation(domain: &Arc<CpuDomain>, capacity: usize) -> Result<Allocation, CpuError> {
    let bytes = capacity_bytes(capacity)?;
    let charge = domain.reserve(Resources {
        payload_bytes: bytes,
        ..Resources::default()
    })?;
    let mut values = Vec::new();
    values
        .try_reserve_exact(capacity)
        .map_err(|_| CpuError::Quota("payload_bytes"))?;
    let actual_bytes = capacity_bytes(values.capacity())?;
    let excess = actual_bytes
        .checked_sub(bytes)
        .ok_or(CpuError::Invalid("buffer capacity"))?;
    let excess_charge = if excess == 0 {
        None
    } else {
        Some(domain.reserve(Resources {
            payload_bytes: excess,
            ..Resources::default()
        })?)
    };
    Ok(Allocation {
        values,
        _capacity: charge,
        _excess_capacity: excess_charge,
    })
}

impl CpuBuffer {
    pub(crate) fn native_core(&self) -> &RootCore {
        &self.core
    }

    pub(crate) fn native_pin(&self) -> CpuBufferPin {
        CpuBufferPin {
            storage: self.storage.clone(),
            core: self.core.clone(),
            len: self.len,
        }
    }

    /// Admit the original vector without copying or changing its capacity.
    ///
    /// Failure returns the exact input vector, including its spare capacity.
    pub fn new(domain: &Arc<CpuDomain>, input: Vec<i64>) -> Result<Self, Rejected<Vec<i64>>> {
        let bytes = match capacity_bytes(input.capacity()) {
            Ok(bytes) => bytes,
            Err(error) => return Err(Rejected { error, input }),
        };
        let core = match RootCore::new(domain, input.len()) {
            Ok(core) => core,
            Err(error) => return Err(Rejected { error, input }),
        };
        let charge = match domain.reserve(Resources {
            payload_bytes: bytes,
            ..Resources::default()
        }) {
            Ok(charge) => charge,
            Err(error) => return Err(Rejected { error, input }),
        };
        let len = input.len();
        let capacity = input.capacity();
        let allocation = Allocation {
            values: input,
            _capacity: charge,
            _excess_capacity: None,
        };
        let storage = match Charged::new(domain, Mutex::new(allocation), Resources::default()) {
            Ok(storage) => storage,
            Err(Rejected { error, input }) => {
                let allocation = input
                    .into_inner()
                    .unwrap_or_else(|error| error.into_inner());
                return Err(Rejected {
                    error,
                    input: allocation.values,
                });
            }
        };
        Ok(Self {
            storage,
            core,
            len,
            capacity,
        })
    }

    /// Return the stable, domain-authenticated root identity.
    pub fn root_id(&self) -> CpuRootId {
        self.core.id()
    }

    /// Return the current element count.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Report whether the buffer has no elements.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Return the actual backing vector capacity in elements.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Read one element after checking bounds and overlapping write claims.
    pub fn get(&self, index: usize) -> Result<i64, CpuError> {
        let _access = self
            .core
            .owner_access(CpuPermission::Read, scalar_range(index)?)?;
        let data = lock(&self.storage);
        data.values
            .get(index)
            .copied()
            .ok_or(CpuError::Invalid("buffer index"))
    }

    /// Write one element after checking bounds and all overlapping claims.
    pub fn set(&self, index: usize, value: i64) -> Result<(), CpuError> {
        let _access = self
            .core
            .owner_access(CpuPermission::Write, scalar_range(index)?)?;
        let mut data = lock(&self.storage);
        let element = data
            .values
            .get_mut(index)
            .ok_or(CpuError::Invalid("buffer index"))?;
        *element = value;
        Ok(())
    }

    /// Create a checked read or write claim over absolute element coordinates.
    pub fn lease(
        &self,
        permission: CpuPermission,
        range: Range<usize>,
    ) -> Result<CpuBufferLease, CpuError> {
        let claim = self.core.lease(permission, range)?;
        Ok(CpuBufferLease {
            storage: self.storage.clone(),
            claim,
        })
    }

    /// Resize without changing root identity, rejecting every retained claim.
    ///
    /// Growth within capacity preserves the backing allocation. Growth beyond
    /// capacity admits the old-plus-new peak before allocating a replacement.
    /// Quota, work, allocation, or access failure leaves existing values and
    /// capacity unchanged. Detached backing storage retires outside both locks.
    pub fn resize(&mut self, new_len: usize, value: i64) -> Result<(), CpuError> {
        let mut access = self.core.owner_exclusive()?;
        let mut data = lock(&self.storage);
        let work = if new_len <= self.capacity {
            new_len.saturating_sub(self.len)
        } else {
            new_len
        };
        let work = u64::try_from(work).map_err(|_| CpuError::Overflow("work"))?;
        self.core.domain().debit_work(work)?;
        if new_len <= self.capacity {
            data.values.resize(new_len, value);
            self.len = new_len;
            access.set_extent(new_len);
            return Ok(());
        }
        drop(data);
        drop(access);

        // Exclusive preflight found no claims. The mutable owner borrow prevents
        // new owner claims while replacement storage is prepared without locks.
        let mut replacement = prepare_allocation(self.core.domain(), new_len)?;
        let capacity = replacement.values.capacity();
        let mut access = self.core.owner_exclusive()?;
        let mut data = lock(&self.storage);
        replacement.values.extend_from_slice(&data.values);
        replacement.values.resize(new_len, value);
        let detached = std::mem::replace(&mut *data, replacement);
        self.len = new_len;
        self.capacity = capacity;
        access.set_extent(new_len);
        drop(data);
        drop(access);
        drop(detached);
        Ok(())
    }
}

impl CpuBufferLease {
    /// Return the original root identity.
    pub fn root_id(&self) -> CpuRootId {
        self.claim.root_id()
    }

    /// Return this lease's absolute half-open element range.
    pub fn range(&self) -> Range<usize> {
        self.claim.range()
    }

    /// Return the maximum permission delegated to this lease.
    pub fn permission(&self) -> CpuPermission {
        self.claim.permission()
    }

    /// Return this lease's element count.
    pub fn len(&self) -> usize {
        let range = self.range();
        range.end - range.start
    }

    /// Report whether this lease covers no elements.
    pub fn is_empty(&self) -> bool {
        self.range().is_empty()
    }

    fn absolute_index(&self, index: usize) -> Result<usize, CpuError> {
        let range = self.range();
        if index >= range.end - range.start {
            return Err(CpuError::Invalid("buffer index"));
        }
        range
            .start
            .checked_add(index)
            .ok_or(CpuError::Overflow("buffer index"))
    }

    /// Read one relative element after authenticating the absolute root range.
    pub fn get(&self, index: usize) -> Result<i64, CpuError> {
        let index = self.absolute_index(index)?;
        let _access = self
            .claim
            .access(CpuPermission::Read, scalar_range(index)?)?;
        let data = lock(&self.storage);
        data.values
            .get(index)
            .copied()
            .ok_or(CpuError::Invalid("buffer index"))
    }

    /// Write one relative element after validating permission and descendants.
    pub fn set(&self, index: usize, value: i64) -> Result<(), CpuError> {
        let index = self.absolute_index(index)?;
        let _access = self
            .claim
            .access(CpuPermission::Write, scalar_range(index)?)?;
        let mut data = lock(&self.storage);
        let element = data
            .values
            .get_mut(index)
            .ok_or(CpuError::Invalid("buffer index"))?;
        *element = value;
        Ok(())
    }

    /// Delegate a checked absolute subrange without copying its storage.
    pub fn reborrow(
        &self,
        permission: CpuPermission,
        range: Range<usize>,
    ) -> Result<Self, CpuError> {
        let claim = self.claim.reborrow(permission, range)?;
        Ok(Self {
            storage: self.storage.clone(),
            claim,
        })
    }
}

impl fmt::Debug for CpuBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuBuffer")
            .field("root_id", &self.root_id())
            .field("len", &self.len)
            .field("capacity", &self.capacity)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for CpuBufferLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuBufferLease")
            .field("root_id", &self.root_id())
            .field("range", &self.range())
            .field("permission", &self.permission())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "cpu_storage_buffers_tests.rs"]
mod tests;
