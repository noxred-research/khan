//! Affine, domain-accounted CPU counted families.
//!
//! These wrappers use the existing counted engines, not a second count algorithm.
//! Every guest obligation owns a distinct charged root. Physical accounting stays
//! paired with every engine pin, including dead weak and terminal retirement pins.
//! Native atomic families contain only genuinely `Send + Sync` CPU values; local
//! families remain confined even when their weak obligation is empty or dead.
//! This native component grants no source CPU execution authority.

use crate::cpu_domain::{CpuDomain, CpuError, Reservation, Resources};
use crate::cpu_layout::CpuType;
use crate::cpu_storage::{CpuPermission, CpuRootId, Rejected, RootCore};
use crate::cpu_values::{CpuLocalValue, CpuLocalValueRead, CpuValue, CpuValueRead};
use crate::shared_runtime as host;
use std::alloc::Layout;
use std::fmt;
use std::sync::Arc;

#[derive(Clone, Copy)]
enum Mode {
    Local,
    AtomicLocal,
    Atomic,
}

fn admit_type(ty: &CpuType, mode: Mode) -> Result<(), CpuError> {
    ty.domain().debit_work(1)?;
    let capabilities = ty.capabilities();
    let native = capabilities.transfer && capabilities.share;
    match mode {
        Mode::Atomic if !native => Err(CpuError::Invalid("native atomic payload capabilities")),
        Mode::AtomicLocal if native => Err(CpuError::Invalid(
            "qualified payload requires native atomic family",
        )),
        _ => Ok(()),
    }
}

fn physical_bytes(block_bytes: usize) -> Result<usize, CpuError> {
    // Arc uses a pair of pointer-width atomic counts followed by the aligned
    // value. Include final allocation padding, not just Reservation's fields.
    let accounting = Layout::new::<[usize; 2]>()
        .extend(Layout::new::<Reservation>())
        .map_err(|_| CpuError::Overflow("CPU family accounting layout"))?
        .0
        .pad_to_align()
        .size();
    block_bytes
        .checked_add(accounting)
        .ok_or(CpuError::Overflow("CPU counted allocation"))
}

fn reserve_physical(
    domain: &Arc<CpuDomain>,
    block_bytes: usize,
) -> Result<Arc<Reservation>, CpuError> {
    let reservation = domain.reserve(Resources {
        metadata_bytes: physical_bytes(block_bytes)?,
        ..Resources::default()
    })?;
    Ok(Arc::new(reservation))
}

// CpuLimits validates roots <= 4096 and metadata_bytes <= 8 MiB. Each canonical
// explicit strong/weak count requires its own charged RootCore before increment;
// the implicit weak adds at most one. Thus every count is <= 4097, far below
// COUNT_LIMIT >= 2^31-1 on supported 32/64-bit targets. Root metadata admission is
// stricter still. Operation and retirement accounting pins never increment a
// guest count. Keep the host's independent COUNT_LIMIT checks unchanged.
//
// The macro fixes all three concrete payloads and hooks below. It does not expose
// a generic payload, user destructor, engine, mutable payload or accounting pin.
macro_rules! family {
    ($strong:ident, $weak:ident, $retired:ident, $value:ident, $read:ident,
     $engine:ident, $weak_engine:ident, $retired_engine:ident, $mode:ident, $drain:ident) => {
        /// One affine guest strong obligation with its own domain root.
        #[must_use]
        pub struct $strong {
            // Counted storage always retires before its paired physical charge.
            owner: Option<host::$engine<$value>>,
            accounting: Option<Arc<Reservation>>,
            ty: CpuType,
            core: RootCore,
        }

        /// One affine guest weak obligation, including typed empty weak values.
        #[must_use]
        pub struct $weak {
            owner: host::$weak_engine<$value>,
            // None means a true allocation-free empty engine, never a fake block.
            accounting: Option<Arc<Reservation>>,
            ty: CpuType,
            core: RootCore,
        }

        /// Exclusive terminal-zero payload and implicit weak retirement pin.
        pub(crate) struct $retired {
            retired: host::$retired_engine<$value>,
            _accounting: Arc<Reservation>,
        }

        impl $retired {
            pub(crate) fn payload_mut(&mut self) -> &mut $value {
                self.retired.payload_mut()
            }
        }

        impl fmt::Debug for $strong {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($strong))
                    .field("ty", &self.ty)
                    .field("root_id", &self.core.id())
                    .finish_non_exhaustive()
            }
        }

        impl fmt::Debug for $weak {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($weak))
                    .field("ty", &self.ty)
                    .field("root_id", &self.core.id())
                    .finish_non_exhaustive()
            }
        }

        impl $strong {
            /// Admit a complete movable payload without copying or retaining it.
            /// Failure returns the original value and its original allocations.
            pub fn new(value: $value) -> Result<Self, Rejected<$value>> {
                let prepare = || {
                    let ty = value.value_type();
                    admit_type(ty, Mode::$mode)?;
                    value.check_movable()?;
                    let core = RootCore::new(ty.domain(), 1)?;
                    let accounting =
                        reserve_physical(ty.domain(), host::$engine::<$value>::allocation_size())?;
                    Ok((ty.clone(), core, accounting))
                };
                let (ty, core, accounting) = match prepare() {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        return Err(Rejected {
                            error,
                            input: value,
                        });
                    }
                };
                match host::$engine::try_new(value) {
                    Ok(owner) => Ok(Self {
                        owner: Some(owner),
                        accounting: Some(accounting),
                        ty,
                        core,
                    }),
                    Err(value) => Err(Rejected {
                        error: CpuError::Quota("CPU counted allocation"),
                        input: value,
                    }),
                }
            }

            /// Exact semantic payload type, not the shared-wrapper type.
            pub fn ty(&self) -> &CpuType {
                &self.ty
            }

            /// Identity of this logical obligation, distinct from every retain.
            pub fn root_id(&self) -> CpuRootId {
                self.core.id()
            }

            /// Read-only facade borrowing this exact logical strong owner.
            pub fn payload(&self) -> Result<$read<'_>, CpuError> {
                drop(self.core.owner_access(CpuPermission::Read, 0..1)?);
                Ok(self.payload_raw().read().with_ancestor(self.native_core()))
            }

            /// Reserve a new obligation before incrementing the canonical count.
            pub fn retain(&self) -> Result<Self, CpuError> {
                let core = RootCore::new(self.ty.domain(), 1)?;
                let accounting = self.accounting.as_ref().map(Arc::clone);
                let access = self.core.owner_access(CpuPermission::Read, 0..1)?;
                let owner = self.owner.as_ref().expect("live CPU strong").retain();
                drop(access);
                Ok(Self {
                    owner: Some(owner),
                    accounting,
                    ty: self.ty.clone(),
                    core,
                })
            }

            /// Reserve a new weak root before incrementing the canonical count.
            pub fn downgrade(&self) -> Result<$weak, CpuError> {
                let core = RootCore::new(self.ty.domain(), 1)?;
                let accounting = self.accounting.as_ref().map(Arc::clone);
                let access = self.core.owner_access(CpuPermission::Read, 0..1)?;
                let owner = self.owner.as_ref().expect("live CPU strong").downgrade();
                drop(access);
                Ok($weak {
                    owner,
                    accounting,
                    ty: self.ty.clone(),
                    core,
                })
            }

            /// Extract the unique complete movable payload. Failure returns this
            /// exact obligation; it never creates a temporary guest retain.
            pub fn try_unwrap(mut self) -> Result<$value, Rejected<Self>> {
                match self.try_unwrap_inner() {
                    Ok(value) => Ok(value),
                    Err(error) => Err(Rejected { error, input: self }),
                }
            }

            fn try_unwrap_inner(&mut self) -> Result<$value, CpuError> {
                // All fallible payload traversal finishes before taking this
                // root gate. The gate then covers the actual uniqueness claim.
                self.payload_raw().check_movable()?;
                let _access = self.core.owner_exclusive()?;
                let owner = self.owner.take().expect("live CPU strong");
                match owner.try_unwrap() {
                    Ok(value) => Ok(value),
                    Err(owner) => {
                        self.owner = Some(owner);
                        Err(CpuError::Invalid("CPU shared payload is not unique"))
                    }
                }
            }

            pub(crate) fn native_core(&self) -> &RootCore {
                &self.core
            }

            pub(crate) fn payload_raw(&self) -> &$value {
                self.owner.as_ref().expect("live CPU strong").payload()
            }

            fn retire_inner(&mut self) -> Option<$retired> {
                let owner = self.owner.take()?;
                // This local pin outlives the host transition even on nonfinal
                // retirement. Final retirement moves it beside the host guard.
                let accounting = self.accounting.take().expect("paired CPU accounting");
                owner.retire().map(|retired| $retired {
                    retired,
                    _accounting: accounting,
                })
            }

            pub(crate) fn retire(mut self) -> Option<$retired> {
                self.retire_inner()
            }
        }

        impl Drop for $strong {
            fn drop(&mut self) {
                if let Some(retired) = self.retire_inner() {
                    $value::$drain(retired);
                }
            }
        }

        impl $weak {
            /// Admit a typed empty weak without allocating a counted block.
            /// Cached all-arm capabilities apply even without a live payload.
            pub fn empty(payload_type: CpuType) -> Result<Self, CpuError> {
                admit_type(&payload_type, Mode::$mode)?;
                let core = RootCore::new(payload_type.domain(), 1)?;
                Ok(Self {
                    owner: host::$weak_engine::empty(),
                    accounting: None,
                    ty: payload_type,
                    core,
                })
            }

            /// Exact semantic payload type, unchanged after payload destruction.
            pub fn ty(&self) -> &CpuType {
                &self.ty
            }

            /// Identity of this logical weak obligation, including empty weak.
            pub fn root_id(&self) -> CpuRootId {
                self.core.id()
            }

            /// Reserve a distinct root before retaining a weak obligation.
            pub fn retain(&self) -> Result<Self, CpuError> {
                let core = RootCore::new(self.ty.domain(), 1)?;
                let accounting = self.accounting.as_ref().map(Arc::clone);
                let access = self.core.owner_access(CpuPermission::Read, 0..1)?;
                let owner = self.owner.retain();
                drop(access);
                Ok(Self {
                    owner,
                    accounting,
                    ty: self.ty.clone(),
                    core,
                })
            }

            /// Admit the tentative strong root before asking the canonical
            /// engine to upgrade. Empty/dead outcomes retire the tentative root.
            pub fn upgrade(&self) -> Result<Option<$strong>, CpuError> {
                let core = RootCore::new(self.ty.domain(), 1)?;
                let accounting = self.accounting.as_ref().map(Arc::clone);
                let access = self.core.owner_access(CpuPermission::Read, 0..1)?;
                let owner = self.owner.upgrade();
                drop(access);
                Ok(owner.map(|owner| $strong {
                    owner: Some(owner),
                    accounting,
                    ty: self.ty.clone(),
                    core,
                }))
            }

            pub(crate) fn native_core(&self) -> &RootCore {
                &self.core
            }
        }
    };
}

family!(
    CpuLocalStrong,
    CpuLocalWeak,
    CpuLocalRetired,
    CpuLocalValue,
    CpuLocalValueRead,
    LocalShared,
    LocalWeak,
    LocalRetired,
    Local,
    drain_local_retired
);
family!(
    CpuAtomicLocalStrong,
    CpuAtomicLocalWeak,
    CpuAtomicLocalRetired,
    CpuLocalValue,
    CpuLocalValueRead,
    AtomicShared,
    AtomicWeak,
    AtomicRetired,
    AtomicLocal,
    drain_atomic_local_retired
);
family!(
    CpuAtomicStrong,
    CpuAtomicWeak,
    CpuAtomicRetired,
    CpuValue,
    CpuValueRead,
    AtomicShared,
    AtomicWeak,
    AtomicRetired,
    Atomic,
    drain_atomic_retired
);

#[cfg(test)]
#[path = "cpu_families_tests.rs"]
mod tests;
