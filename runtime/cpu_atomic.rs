//! Safe, allocation-free typed native CPU atomics for Rust callers.
//!
//! `Atomic<T>` is process-local coherent storage and is `Send + Sync`.
//! `ThreadAtomic<T>` is nominally thread-confined and is neither `Send` nor
//! `Sync`, including through shared owners. Only `i32`, `i64` and `bool` are
//! admitted. There is no conversion between live nominal cell families.
//!
//! This module requires native 8-, 32-, 64- and pointer-width Rust atomics.
//! Standard atomic storage supplies its actual target alignment. No mutex or
//! libatomic fallback is supplied here. These baseline host checks do not
//! qualify a source backend, a target ABI or the CPU-MM1 event model. Thread
//! scope uses the stronger ordinary Rust atomic synchronization domain.
//! This API does not provide source provenance, allocation quotas, task fuel,
//! source-span traps or a source/context hook. The source CPU profile stays closed.

use crate::cpu_atomic_contract::{AtomicError, Order, Scope};
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering};

mod sealed {
    use super::{AtomicBool, AtomicI32, AtomicI64, Ordering};

    pub trait Value: Copy {
        type Storage: Send + Sync;
        fn new(value: Self) -> Self::Storage;
        fn load(cell: &Self::Storage, order: Ordering) -> Self;
        fn store(cell: &Self::Storage, value: Self, order: Ordering);
        fn exchange(cell: &Self::Storage, value: Self, order: Ordering) -> Self;
        fn compare_exchange(
            cell: &Self::Storage,
            current: Self,
            new: Self,
            success: Ordering,
            failure: Ordering,
            weak: bool,
        ) -> Result<Self, Self>;
        fn and(cell: &Self::Storage, value: Self, order: Ordering) -> Self;
        fn or(cell: &Self::Storage, value: Self, order: Ordering) -> Self;
        fn xor(cell: &Self::Storage, value: Self, order: Ordering) -> Self;
    }

    pub trait Integer: Value + Eq {
        fn add(cell: &Self::Storage, value: Self, order: Ordering) -> Self;
        fn sub(cell: &Self::Storage, value: Self, order: Ordering) -> Self;
        fn mul(self, rhs: Self) -> Self;
        fn neg(self) -> Self;
        fn div(self, rhs: Self) -> Option<Self>;
        fn rem(self, rhs: Self) -> Option<Self>;
        fn is_zero(self) -> bool;
        fn shift_count(self) -> Option<u32>;
        fn shl(self, count: u32) -> Self;
        fn shr(self, count: u32) -> Self;
    }

    macro_rules! value {
        ($scalar:ty, $storage:ty) => {
            impl Value for $scalar {
                type Storage = $storage;
                fn new(value: Self) -> Self::Storage {
                    <$storage>::new(value)
                }
                fn load(cell: &Self::Storage, order: Ordering) -> Self {
                    cell.load(order)
                }
                fn store(cell: &Self::Storage, value: Self, order: Ordering) {
                    cell.store(value, order);
                }
                fn exchange(cell: &Self::Storage, value: Self, order: Ordering) -> Self {
                    cell.swap(value, order)
                }
                fn compare_exchange(
                    cell: &Self::Storage,
                    current: Self,
                    new: Self,
                    success: Ordering,
                    failure: Ordering,
                    weak: bool,
                ) -> Result<Self, Self> {
                    if weak {
                        cell.compare_exchange_weak(current, new, success, failure)
                    } else {
                        cell.compare_exchange(current, new, success, failure)
                    }
                }
                fn and(cell: &Self::Storage, value: Self, order: Ordering) -> Self {
                    cell.fetch_and(value, order)
                }
                fn or(cell: &Self::Storage, value: Self, order: Ordering) -> Self {
                    cell.fetch_or(value, order)
                }
                fn xor(cell: &Self::Storage, value: Self, order: Ordering) -> Self {
                    cell.fetch_xor(value, order)
                }
            }
        };
    }
    value!(i32, AtomicI32);
    value!(i64, AtomicI64);
    value!(bool, AtomicBool);

    macro_rules! integer {
        ($scalar:ty) => {
            impl Integer for $scalar {
                fn add(cell: &Self::Storage, value: Self, order: Ordering) -> Self {
                    cell.fetch_add(value, order)
                }
                fn sub(cell: &Self::Storage, value: Self, order: Ordering) -> Self {
                    cell.fetch_sub(value, order)
                }
                fn mul(self, rhs: Self) -> Self {
                    self.wrapping_mul(rhs)
                }
                fn neg(self) -> Self {
                    self.wrapping_neg()
                }
                fn div(self, rhs: Self) -> Option<Self> {
                    self.checked_div(rhs)
                }
                fn rem(self, rhs: Self) -> Option<Self> {
                    self.checked_rem(rhs)
                }
                fn is_zero(self) -> bool {
                    self == 0
                }
                fn shift_count(self) -> Option<u32> {
                    if self >= 0 && self < <$scalar>::BITS as $scalar {
                        Some(self as u32)
                    } else {
                        None
                    }
                }
                fn shl(self, count: u32) -> Self {
                    self.wrapping_shl(count)
                }
                fn shr(self, count: u32) -> Self {
                    self.wrapping_shr(count)
                }
            }
        };
    }
    integer!(i32);
    integer!(i64);
}

/// A sealed scalar supported by both nominal atomic families: `i32`, `i64`, `bool`.
///
/// External implementations are intentionally impossible.
pub trait AtomicValue: sealed::Value {}
impl AtomicValue for i32 {}
impl AtomicValue for i64 {}
impl AtomicValue for bool {}

/// A sealed signed atomic integer: exactly `i32` or `i64`, never `bool`.
pub trait AtomicInteger: AtomicValue + sealed::Integer {}
impl AtomicInteger for i32 {}
impl AtomicInteger for i64 {}

/// An initialized, non-`Copy`, native process-scope atomic scalar owner.
///
/// This owner is automatically `Send + Sync`; it contains no hidden reference
/// count or allocation. `T` selects its native atomic storage at compile time.
#[repr(transparent)]
#[must_use]
pub struct Atomic<T: AtomicValue> {
    cell: T::Storage,
}

/// An initialized native atomic owner confined to one execution thread.
///
/// The zero-sized raw-pointer marker prevents both `Send` and `Sync`. It does
/// not allocate, and there is no public accessor to the process-scope carrier.
#[repr(transparent)]
#[must_use]
pub struct ThreadAtomic<T: AtomicValue> {
    inner: Atomic<T>,
    local: PhantomData<*mut ()>,
}

fn native(order: Order) -> Ordering {
    match order {
        Order::Relaxed => Ordering::Relaxed,
        Order::Acquire => Ordering::Acquire,
        Order::Release => Ordering::Release,
        Order::AcqRel => Ordering::AcqRel,
        Order::SeqCst => Ordering::SeqCst,
    }
}

// CPU-A3's F(M), also the strongest permitted failure order for each M.
fn observation_order(order: Order) -> Ordering {
    match order {
        Order::Relaxed | Order::Release => Ordering::Relaxed,
        Order::Acquire | Order::AcqRel => Ordering::Acquire,
        Order::SeqCst => Ordering::SeqCst,
    }
}

macro_rules! common_methods {
    () => {
        /// Reads the scalar without consuming its owner.
        ///
        /// # Errors
        /// Returns `InvalidLoadOrder` before access for release or acq_rel.
        pub fn load(&self, order: Order) -> Result<T, AtomicError> {
            if !order.permits_load() {
                return Err(AtomicError::InvalidLoadOrder);
            }
            Ok(T::load(self.cell(), native(order)))
        }

        /// Replaces the scalar, including when `value` equals its current value.
        ///
        /// # Errors
        /// Returns `InvalidStoreOrder` before access for acquire or acq_rel.
        pub fn store(&self, value: T, order: Order) -> Result<(), AtomicError> {
            if !order.permits_store() {
                return Err(AtomicError::InvalidStoreOrder);
            }
            T::store(self.cell(), value, native(order));
            Ok(())
        }

        /// Atomically replaces the scalar and returns its old value.
        /// All five orders are valid; this operation does not return an error.
        pub fn exchange(&self, value: T, order: Order) -> Result<T, AtomicError> {
            Ok(T::exchange(self.cell(), value, native(order)))
        }

        /// Strong compare/exchange returning `(observed_value, succeeded)`.
        /// A mismatch returns the actual observation and does not modify the cell.
        ///
        /// # Errors
        /// Returns `InvalidCompareExchangeOrder` before access for a CPU-A2-illegal pair.
        pub fn compare_exchange(
            &self,
            current: T,
            new: T,
            success: Order,
            failure: Order,
        ) -> Result<(T, bool), AtomicError> {
            self.compare(current, new, success, failure, false)
        }

        /// Weak compare/exchange returning `(observed_value, succeeded)`.
        /// Spurious failure is permitted, including when the observation equals `current`.
        ///
        /// # Errors
        /// Returns `InvalidCompareExchangeOrder` before access for a CPU-A2-illegal pair.
        pub fn compare_exchange_weak(
            &self,
            current: T,
            new: T,
            success: Order,
            failure: Order,
        ) -> Result<(T, bool), AtomicError> {
            self.compare(current, new, success, failure, true)
        }

        fn compare(
            &self,
            current: T,
            new: T,
            success: Order,
            failure: Order,
            weak: bool,
        ) -> Result<(T, bool), AtomicError> {
            if !success.permits_failure(failure) {
                return Err(AtomicError::InvalidCompareExchangeOrder);
            }
            Ok(
                match T::compare_exchange(
                    self.cell(),
                    current,
                    new,
                    native(success),
                    native(failure),
                    weak,
                ) {
                    Ok(observed) => (observed, true),
                    Err(observed) => (observed, false),
                },
            )
        }

        /// Bitwise integer AND or boolean conjunction, returning the old scalar.
        /// All five orders are valid; this operation does not return an error.
        pub fn fetch_and(&self, value: T, order: Order) -> Result<T, AtomicError> {
            Ok(T::and(self.cell(), value, native(order)))
        }

        /// Bitwise integer OR or boolean disjunction, returning the old scalar.
        /// All five orders are valid; this operation does not return an error.
        pub fn fetch_or(&self, value: T, order: Order) -> Result<T, AtomicError> {
            Ok(T::or(self.cell(), value, native(order)))
        }

        /// Bitwise integer XOR or boolean exclusive OR, returning the old scalar.
        /// All five orders are valid; this operation does not return an error.
        pub fn fetch_xor(&self, value: T, order: Order) -> Result<T, AtomicError> {
            Ok(T::xor(self.cell(), value, native(order)))
        }
    };
}

impl<T: AtomicValue> Atomic<T> {
    /// The immutable nominal scope of this family.
    pub const SCOPE: Scope = Scope::Process;

    /// Initializes one complete scalar in native storage, without allocating.
    pub fn new(value: T) -> Self {
        Self {
            cell: T::new(value),
        }
    }

    fn cell(&self) -> &T::Storage {
        &self.cell
    }
    common_methods!();
}

impl<T: AtomicValue> ThreadAtomic<T> {
    /// The immutable nominal scope of this family.
    pub const SCOPE: Scope = Scope::Thread;

    /// Initializes a new cell confined to the current execution thread.
    pub fn new(value: T) -> Self {
        Self {
            inner: Atomic::new(value),
            local: PhantomData,
        }
    }

    fn cell(&self) -> &T::Storage {
        &self.inner.cell
    }
    common_methods!();
}

macro_rules! integer_methods {
    () => {
        /// Adds modulo the scalar width, returning the old value.
        /// All five orders are valid; this operation does not return an error.
        pub fn fetch_add(&self, value: T, order: Order) -> Result<T, AtomicError> {
            Ok(T::add(self.cell(), value, native(order)))
        }

        /// Subtracts modulo the scalar width, returning the old value.
        /// All five orders are valid; this operation does not return an error.
        pub fn fetch_sub(&self, value: T, order: Order) -> Result<T, AtomicError> {
            Ok(T::sub(self.cell(), value, native(order)))
        }

        /// Multiplies modulo the scalar width in a CAS loop, returning the old value.
        /// All five orders are valid; this operation does not return an error.
        pub fn fetch_mul(&self, value: T, order: Order) -> Result<T, AtomicError> {
            self.update(order, |old| Ok(old.mul(value)))
        }

        /// Negates modulo the scalar width in a CAS loop, returning the old value.
        /// All five orders are valid; this operation does not return an error.
        pub fn fetch_neg(&self, order: Order) -> Result<T, AtomicError> {
            self.update(order, |old| Ok(old.neg()))
        }

        /// Divides toward zero in a CAS loop, returning the old value.
        ///
        /// # Errors
        /// Zero returns `DivisionByZero` before access. An actual initial-load or
        /// latest failed-CAS observation of MIN / -1 returns `DivisionOverflow`.
        /// The overflow path performs no write, including no same-value RMW.
        pub fn fetch_div(&self, value: T, order: Order) -> Result<T, AtomicError> {
            if value.is_zero() {
                return Err(AtomicError::DivisionByZero);
            }
            self.update(order, |old| {
                old.div(value).ok_or(AtomicError::DivisionOverflow)
            })
        }

        /// Takes remainder with the dividend's sign, returning the old value.
        ///
        /// # Errors
        /// Zero returns `DivisionByZero` before access. An actual initial-load or
        /// latest failed-CAS observation of MIN % -1 returns `DivisionOverflow`.
        /// The overflow path performs no write, including no same-value RMW.
        pub fn fetch_rem(&self, value: T, order: Order) -> Result<T, AtomicError> {
            if value.is_zero() {
                return Err(AtomicError::DivisionByZero);
            }
            self.update(order, |old| {
                old.rem(value).ok_or(AtomicError::DivisionOverflow)
            })
        }

        /// Shifts left, discarding high bits, and returns the old value.
        ///
        /// # Errors
        /// Returns `ShiftOutOfRange` before access for a negative or width-or-larger count.
        pub fn fetch_shl(&self, count: T, order: Order) -> Result<T, AtomicError> {
            let count = count.shift_count().ok_or(AtomicError::ShiftOutOfRange)?;
            self.update(order, |old| Ok(old.shl(count)))
        }

        /// Shifts right with sign extension and returns the old value.
        ///
        /// # Errors
        /// Returns `ShiftOutOfRange` before access for a negative or width-or-larger count.
        pub fn fetch_shr(&self, count: T, order: Order) -> Result<T, AtomicError> {
            let count = count.shift_count().ok_or(AtomicError::ShiftOutOfRange)?;
            self.update(order, |old| Ok(old.shr(count)))
        }

        fn update(
            &self,
            order: Order,
            compute: impl Fn(T) -> Result<T, AtomicError>,
        ) -> Result<T, AtomicError> {
            let failure = observation_order(order);
            let success = native(order);
            let mut old = T::load(self.cell(), failure);
            loop {
                // Recompute only from the latest actual observation. A trap
                // returns here, before CAS, and can never publish a candidate.
                let candidate = compute(old)?;
                match T::compare_exchange(self.cell(), old, candidate, success, failure, true) {
                    Ok(observed) => return Ok(observed),
                    Err(observed) => old = observed,
                }
            }
        }
    };
}

impl<T: AtomicInteger> Atomic<T> {
    integer_methods!();
}
impl<T: AtomicInteger> ThreadAtomic<T> {
    integer_methods!();
}

impl Atomic<bool> {
    /// Inverts the boolean and returns its old value. All five orders are valid.
    pub fn fetch_not(&self, order: Order) -> Result<bool, AtomicError> {
        self.fetch_xor(true, order)
    }
}

impl ThreadAtomic<bool> {
    /// Inverts the boolean and returns its old value. All five orders are valid.
    pub fn fetch_not(&self, order: Order) -> Result<bool, AtomicError> {
        self.fetch_xor(true, order)
    }
}

// Enforce the frozen minimum layout without assuming scalar and native atomic
// alignment are identical on every target. Transparent wrappers retain the
// native storage's actual (possibly stronger) alignment.
const _: () = {
    use std::mem::{align_of, size_of};
    assert!(size_of::<AtomicBool>() == 1 && align_of::<AtomicBool>() >= 1);
    assert!(size_of::<AtomicI32>() == 4 && align_of::<AtomicI32>() >= 4);
    assert!(size_of::<AtomicI64>() == 8 && align_of::<AtomicI64>() >= 8);
    assert!(size_of::<Atomic<bool>>() == size_of::<AtomicBool>());
    assert!(size_of::<Atomic<i32>>() == size_of::<AtomicI32>());
    assert!(size_of::<Atomic<i64>>() == size_of::<AtomicI64>());
    assert!(size_of::<ThreadAtomic<bool>>() == size_of::<AtomicBool>());
    assert!(size_of::<ThreadAtomic<i32>>() == size_of::<AtomicI32>());
    assert!(size_of::<ThreadAtomic<i64>>() == size_of::<AtomicI64>());
    assert!(align_of::<Atomic<bool>>() == align_of::<AtomicBool>());
    assert!(align_of::<Atomic<i32>>() == align_of::<AtomicI32>());
    assert!(align_of::<Atomic<i64>>() == align_of::<AtomicI64>());
    assert!(align_of::<ThreadAtomic<bool>>() == align_of::<AtomicBool>());
    assert!(align_of::<ThreadAtomic<i32>>() == align_of::<AtomicI32>());
    assert!(align_of::<ThreadAtomic<i64>>() == align_of::<AtomicI64>());
};

#[cfg(test)]
#[path = "cpu_atomic_tests.rs"]
mod tests;
