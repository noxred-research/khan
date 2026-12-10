//! Domain-accounted native numeric cells with affine root authority.
//!
//! Numeric operations retain the root's read gate while delegating to the
//! canonical native atomic implementation. Atomic interior mutation needs Read
//! authority; a Write loan excludes overlapping owners and ancestor operations.
//! These host primitives do not admit source CPU execution or a carrier ABI.

use crate::cpu_atomic::{Atomic, AtomicInteger, AtomicValue, ThreadAtomic};
use crate::cpu_atomic_contract::{AtomicError, Order};
use crate::cpu_domain::{CpuDomain, CpuError, Resources};
use std::fmt;
use std::mem::size_of;
use std::sync::Arc;

use super::{Charged, CoreLease, CpuPermission, CpuRootId, RootAccess, RootCore};

/// A domain admission/access error or an unchanged canonical numeric error.
#[derive(Debug)]
pub enum CpuCellError {
    Domain(CpuError),
    Atomic(AtomicError),
}

impl From<CpuError> for CpuCellError {
    fn from(error: CpuError) -> Self {
        Self::Domain(error)
    }
}

impl From<AtomicError> for CpuCellError {
    fn from(error: AtomicError) -> Self {
        Self::Atomic(error)
    }
}

impl fmt::Display for CpuCellError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Domain(error) => error.fmt(formatter),
            Self::Atomic(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for CpuCellError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Domain(error) => Some(error),
            Self::Atomic(error) => Some(error),
        }
    }
}

/// Affine process-scope atomic owner, with stable charged native backing.
#[must_use]
pub struct CpuAtomicCell<T: AtomicValue> {
    // Every backing pin retains its physical charge. Release backing before
    // root metadata, without running either destructor under a root gate.
    backing: Charged<Atomic<T>>,
    root: RootCore,
}

pub(crate) struct CpuAtomicPin<T: AtomicValue> {
    backing: Charged<Atomic<T>>,
    root: RootCore,
}

impl<T: AtomicValue> Clone for CpuAtomicPin<T> {
    fn clone(&self) -> Self {
        Self {
            backing: self.backing.clone(),
            root: self.root.clone(),
        }
    }
}

impl<T: AtomicValue> fmt::Debug for CpuAtomicPin<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("CpuAtomicPin")
            .field(&self.root.id())
            .finish()
    }
}

impl<T: AtomicValue> CpuAtomicPin<T> {
    pub(crate) fn native_core(&self) -> &RootCore {
        &self.root
    }

    pub(crate) fn lease(
        &self,
        permission: CpuPermission,
    ) -> Result<CpuAtomicCellLease<T>, CpuError> {
        let loan = self.root.lease(permission, 0..1)?;
        Ok(CpuAtomicCellLease {
            backing: self.backing.clone(),
            loan,
        })
    }
}

/// Affine whole-cell authority retaining the original process allocation.
#[must_use]
pub struct CpuAtomicCellLease<T: AtomicValue> {
    backing: Charged<Atomic<T>>,
    loan: CoreLease,
}

/// Affine thread-confined cell; its native scalar stays inline.
///
/// The canonical ThreadAtomic marker makes this owner neither Send nor Sync.
/// No transferable lease or conversion to a process cell is provided.
#[must_use]
pub struct CpuThreadAtomicCell<T: AtomicValue> {
    cell: ThreadAtomic<T>,
    root: RootCore,
}

macro_rules! common_methods {
    ($cell:ident) => {
        /// Read the scalar using the canonical load-order rules.
        pub fn load(&self, order: Order) -> Result<T, CpuCellError> {
            let _access = self.access()?;
            Ok(self.$cell.load(order)?)
        }

        /// Replace the scalar using atomic interior authority, including Read leases.
        pub fn store(&self, value: T, order: Order) -> Result<(), CpuCellError> {
            let _access = self.access()?;
            Ok(self.$cell.store(value, order)?)
        }

        /// Atomically replace the scalar and return its old value.
        pub fn exchange(&self, value: T, order: Order) -> Result<T, CpuCellError> {
            let _access = self.access()?;
            Ok(self.$cell.exchange(value, order)?)
        }

        /// Return `(observed_value, succeeded)` for a strong compare/exchange.
        pub fn compare_exchange(
            &self,
            current: T,
            new: T,
            success: Order,
            failure: Order,
        ) -> Result<(T, bool), CpuCellError> {
            let _access = self.access()?;
            Ok(self
                .$cell
                .compare_exchange(current, new, success, failure)?)
        }

        /// Return `(observed_value, succeeded)`; spurious failure is permitted.
        pub fn compare_exchange_weak(
            &self,
            current: T,
            new: T,
            success: Order,
            failure: Order,
        ) -> Result<(T, bool), CpuCellError> {
            let _access = self.access()?;
            Ok(self
                .$cell
                .compare_exchange_weak(current, new, success, failure)?)
        }

        /// Apply integer bitwise AND or boolean conjunction; return the old scalar.
        pub fn fetch_and(&self, value: T, order: Order) -> Result<T, CpuCellError> {
            let _access = self.access()?;
            Ok(self.$cell.fetch_and(value, order)?)
        }

        /// Apply integer bitwise OR or boolean disjunction; return the old scalar.
        pub fn fetch_or(&self, value: T, order: Order) -> Result<T, CpuCellError> {
            let _access = self.access()?;
            Ok(self.$cell.fetch_or(value, order)?)
        }

        /// Apply integer bitwise XOR or boolean exclusive OR; return the old scalar.
        pub fn fetch_xor(&self, value: T, order: Order) -> Result<T, CpuCellError> {
            let _access = self.access()?;
            Ok(self.$cell.fetch_xor(value, order)?)
        }
    };
}

macro_rules! integer_methods {
    ($cell:ident; $($method:ident($operand:ident)),* $(,)?) => {
        $(
            /// Delegate the canonical integer operation and return its old value.
            pub fn $method(&self, $operand: T, order: Order) -> Result<T, CpuCellError> {
                let _access = self.access()?;
                Ok(self.$cell.$method($operand, order)?)
            }
        )*

        /// Negate modulo the scalar width and return its old value.
        pub fn fetch_neg(&self, order: Order) -> Result<T, CpuCellError> {
            let _access = self.access()?;
            Ok(self.$cell.fetch_neg(order)?)
        }
    };
}

impl<T: AtomicValue> CpuAtomicCell<T> {
    pub(crate) fn native_core(&self) -> &RootCore {
        &self.root
    }

    pub(crate) fn native_pin(&self) -> CpuAtomicPin<T> {
        CpuAtomicPin {
            backing: self.backing.clone(),
            root: self.root.clone(),
        }
    }

    /// Admit one scalar without copying or exposing its native backing.
    pub fn new(domain: &Arc<CpuDomain>, value: T) -> Result<Self, CpuError> {
        let root = RootCore::new(domain, 1)?;
        let backing = Charged::new_with_inline_payload(
            domain,
            Atomic::new(value),
            Resources::default(),
            size_of::<Atomic<T>>(),
        )
        .map_err(|rejected| rejected.error)?;
        Ok(Self { backing, root })
    }

    /// Return the stable allocation-generation identity.
    pub fn root_id(&self) -> CpuRootId {
        self.root.id()
    }

    /// Create whole-cell authority; Write loans exclude overlapping operations.
    pub fn lease(&self, permission: CpuPermission) -> Result<CpuAtomicCellLease<T>, CpuError> {
        let loan = self.root.lease(permission, 0..1)?;
        Ok(CpuAtomicCellLease {
            backing: self.backing.clone(),
            loan,
        })
    }

    fn access(&self) -> Result<RootAccess<'_>, CpuError> {
        // Root validation debits bounded domain work before the numeric access.
        self.root.owner_access(CpuPermission::Read, 0..1)
    }

    common_methods!(backing);
}

impl<T: AtomicValue> CpuAtomicCellLease<T> {
    /// Return the original allocation-generation identity.
    pub fn root_id(&self) -> CpuRootId {
        self.loan.root_id()
    }

    /// Return this lease's maximum authority, not an ordinary mutable reference.
    pub fn permission(&self) -> CpuPermission {
        self.loan.permission()
    }

    /// Narrow or preserve whole-cell authority while retaining exact ancestry.
    pub fn reborrow(&self, permission: CpuPermission) -> Result<Self, CpuError> {
        let loan = self.loan.reborrow(permission, 0..1)?;
        Ok(Self {
            backing: self.backing.clone(),
            loan,
        })
    }

    fn access(&self) -> Result<RootAccess<'_>, CpuError> {
        self.loan.access(CpuPermission::Read, 0..1)
    }

    common_methods!(backing);
}

impl<T: AtomicValue> CpuThreadAtomicCell<T> {
    pub(crate) fn native_core(&self) -> &RootCore {
        &self.root
    }

    /// Admit an inline thread-confined native scalar.
    pub fn new(domain: &Arc<CpuDomain>, value: T) -> Result<Self, CpuError> {
        let root = RootCore::new_with_payload(domain, 1, size_of::<ThreadAtomic<T>>())?;
        Ok(Self {
            cell: ThreadAtomic::new(value),
            root,
        })
    }

    /// Return this cell's stable allocation-generation identity.
    pub fn root_id(&self) -> CpuRootId {
        self.root.id()
    }

    fn access(&self) -> Result<RootAccess<'_>, CpuError> {
        self.root.owner_access(CpuPermission::Read, 0..1)
    }

    common_methods!(cell);
}

impl<T: AtomicInteger> CpuAtomicCell<T> {
    integer_methods!(backing;
        fetch_add(value), fetch_sub(value), fetch_mul(value),
        fetch_div(value), fetch_rem(value), fetch_shl(count), fetch_shr(count),
    );
}

impl<T: AtomicInteger> CpuAtomicCellLease<T> {
    integer_methods!(backing;
        fetch_add(value), fetch_sub(value), fetch_mul(value),
        fetch_div(value), fetch_rem(value), fetch_shl(count), fetch_shr(count),
    );
}

impl<T: AtomicInteger> CpuThreadAtomicCell<T> {
    integer_methods!(cell;
        fetch_add(value), fetch_sub(value), fetch_mul(value),
        fetch_div(value), fetch_rem(value), fetch_shl(count), fetch_shr(count),
    );
}

macro_rules! boolean_methods {
    ($($owner:ident.$cell:ident),* $(,)?) => {
        $(
            impl $owner<bool> {
                /// Invert the boolean atomically and return its old value.
                pub fn fetch_not(&self, order: Order) -> Result<bool, CpuCellError> {
                    let _access = self.access()?;
                    Ok(self.$cell.fetch_not(order)?)
                }
            }
        )*
    };
}

boolean_methods!(
    CpuAtomicCell.backing,
    CpuAtomicCellLease.backing,
    CpuThreadAtomicCell.cell
);

#[cfg(test)]
#[path = "cpu_storage_cells_tests.rs"]
mod tests;
