//! Orders, nominal scopes and recoverable errors for typed CPU atomic helpers.
//!
//! These host contracts do not admit a Khan source CPU profile or establish
//! correspondence between Rust atomics and the proposed CPU event model.

use std::fmt;

/// An explicit memory order from the proposed CPU-A2 contract.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Order {
    /// Atomic access without synchronization of other memory.
    Relaxed,
    /// Acquire the value read by a load or successful read-modify-write.
    Acquire,
    /// Release preceding accesses through a store or successful modification.
    Release,
    /// Acquire the read and release the write of a successful modification.
    AcqRel,
    /// Participate in the host's sequentially consistent atomic order.
    SeqCst,
}

impl Order {
    /// Whether this order is legal for a load.
    pub const fn permits_load(self) -> bool {
        matches!(self, Self::Relaxed | Self::Acquire | Self::SeqCst)
    }

    /// Whether this order is legal for a store.
    pub const fn permits_store(self) -> bool {
        matches!(self, Self::Relaxed | Self::Release | Self::SeqCst)
    }

    /// Whether `failure` is legal with this compare/exchange success order.
    ///
    /// This deliberately uses CPU-A2's conservative strength table, not every
    /// combination accepted by a modern Rust atomic implementation.
    pub const fn permits_failure(self, failure: Self) -> bool {
        match self {
            Self::Relaxed | Self::Release => matches!(failure, Self::Relaxed),
            Self::Acquire | Self::AcqRel => matches!(failure, Self::Relaxed | Self::Acquire),
            Self::SeqCst => matches!(failure, Self::Relaxed | Self::Acquire | Self::SeqCst),
        }
    }
}

/// The nominal locality of a typed CPU atomic owner, never a runtime flag.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Scope {
    /// A cell confined to its creating execution thread, including destruction.
    Thread,
    /// Coherent ordinary memory shared within one process.
    Process,
}

/// A rejected host atomic operation; no invalid Rust ordering is invoked.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum AtomicError {
    /// A load requested release or acquire/release ordering.
    InvalidLoadOrder,
    /// A store requested acquire or acquire/release ordering.
    InvalidStoreOrder,
    /// A compare/exchange pair is outside the CPU-A2 success/failure table.
    InvalidCompareExchangeOrder,
    /// Division or remainder received a zero divisor, before any cell access.
    DivisionByZero,
    /// Division or remainder observed the minimum signed integer with divisor -1.
    DivisionOverflow,
    /// A shift count was negative or at least the scalar width, before access.
    ShiftOutOfRange,
}

impl fmt::Display for AtomicError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidLoadOrder => "invalid atomic load order",
            Self::InvalidStoreOrder => "invalid atomic store order",
            Self::InvalidCompareExchangeOrder => "invalid atomic compare/exchange order pair",
            Self::DivisionByZero => "atomic division or remainder by zero",
            Self::DivisionOverflow => "atomic division or remainder overflow",
            Self::ShiftOutOfRange => "atomic shift count out of range",
        })
    }
}

impl std::error::Error for AtomicError {}
