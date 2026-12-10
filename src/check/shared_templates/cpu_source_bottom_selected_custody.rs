// ARTIFACT ONLY. cpu_source_bottom_control.rs SourceBottomClaim additions:
// current_physical: Vec<o::CpuSymbolicBottomStorageSnapshot>,
// current_logical: Vec<o::CpuSymbolicBottomLogicalSnapshot>,
// Initialize BOTH empty in snapshot_value and declared Conditional literal.
// Existing physical/logical vectors remain ALL provenance/overlap/loan guards.
// Replace snapshot_value_into's logical and leaf bodies with the two calls below
// after their genuine snapshots have been issued. Do not iterate guard vectors
// to reconstruct current roots later.
use super::*;
// Exact issuer hooks:
// snapshot_value_into: logical.snapshot_logical(...) -> retain_current_logical.
// snapshot_value_into: storage.snapshot_storage(...) -> retain_current_physical.
// snapshot_conditional_k populated known physical root: retain_current_physical;
// populated known logical root: retain_current_logical. Its guard recursion must
// continue to use retain_{physical,logical}_snapshot, not current-root methods.

// ARTIFACT ONLY. Child of cpu_source_bottom_control.rs. Producers call seal
// ONLY immediately after the authentic same-transaction packet->claims factory.

use std::rc::Rc;

pub(super) struct SourceBottomOutputMessage {
    pub(super) owner: regions::ControlIdentity,
    pub(super) claims: Vec<SourceBottomClaim>,
}
pub(crate) struct CpuSourceOutputControlCustody {
    pub(super) bindings: Rc<o::CpuSourceReturnBindings>,
    pub(super) identity: regions::ControlIdentity,
    pub(super) owning_holder: bool,
    pub(super) claims: Vec<SourceBottomClaim>,
    pub(super) latent: Vec<(o::CpuInheritedOrigin, Value)>,
    pub(super) message: Option<SourceBottomOutputMessage>,
}
impl CpuSourceOutputControlCustody {
    pub(crate) fn identity(&self) -> regions::ControlIdentity {
        self.identity
    }
    pub(super) fn claim_groups(&self) -> impl Iterator<Item = &[SourceBottomClaim]> {
        std::iter::once(self.claims.as_slice())
            .chain(self.message.iter().map(|m| m.claims.as_slice()))
    }
    pub(crate) fn borrowed_physical(
        &self,
    ) -> impl Iterator<Item = &o::CpuSymbolicBottomStorageSnapshot> {
        self.claim_groups()
            .flatten()
            .filter(|c| !self.owning_holder || c.mode != ParameterMode::Take)
            .flat_map(|c| c.current_physical.iter())
    }
    pub(crate) fn borrowed_logical(
        &self,
    ) -> impl Iterator<Item = &o::CpuSymbolicBottomLogicalSnapshot> {
        self.claim_groups()
            .flatten()
            .filter(|c| !self.owning_holder || c.mode != ParameterMode::Take)
            .flat_map(|c| c.current_logical.iter())
    }
}

impl SourceBottomControl {
    pub(super) fn exported_control_copy_cost(&self) -> Result<(usize, usize), o::CursorError> {
        Ok((
            self.exported_control_custody.len(),
            self.exported_control_custody
                .len()
                .checked_mul(128)
                .ok_or_else(|| {
                    source_bottom_error("O300", "exported control map shell bytes overflow")
                })?,
        ))
    }
}

// ARTIFACT ONLY. Child of cpu_source_bottom_control.rs. Reexport the three
// opaque receipt types through check.rs; their fields remain private.

impl SourceBottomControl {
    pub(crate) fn append_exported_control_type_bindings(
        &self,
        out: &mut Vec<std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>>,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        fn append(
            out: &mut Vec<std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>>,
            values: Vec<std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>>,
            budget: &mut o::CursorBudget,
        ) -> Result<(), o::CursorError> {
            let n = values.len();
            budget.charge_metadata(
                n.saturating_add(1),
                n,
                n.checked_mul(std::mem::size_of::<
                    std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>,
                >())
                .ok_or_else(|| {
                    source_bottom_error("O300", "exported control type result bytes overflow")
                })?,
            )?;
            out.try_reserve(n).map_err(|_| {
                source_bottom_error("O300", "exported control type reservation failed")
            })?;
            out.extend(values);
            Ok(())
        }
        for proof in self.exported_control_custody.values() {
            for claim in proof.claim_groups().flatten() {
                // The guard graph already includes every selected snapshot. Avoid a
                // second allocation/census for its cloned selected-root shell.
                budget.charge_metadata(1, 0, 0)?;
                for snapshot in &claim.physical {
                    append(out, snapshot.type_bindings(budget)?, budget)?;
                }
                for snapshot in &claim.logical {
                    append(out, snapshot.type_bindings(budget)?, budget)?;
                }
            }
        }
        Ok(())
    }
    pub(crate) fn cpu_alpha_exported_control_custody(
        &self,
        _storage: &o::CpuSymbolicBottomStorage,
        _logical: &o::CpuSymbolicBottomLogicalLedger,
        types: &regions::CpuOriginalJointTypes,
        scope: &mut o::CpuSymbolicBottomAlphaScope,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("OriginalWholeControlOutputCustody", |io| {
            for (ordinal, proof) in &self.exported_control_custody {
                io.record("ControlOutputEscrow", |io| {
                    io.cpu_borrowed_exact(ordinal, 1, std::mem::size_of_val(ordinal))?;
                    io.borrowed_field("whole-current-control", &proof.identity)?;
                    io.cpu_borrowed_exact(&proof.owning_holder, 1, 1)?;
                    // This genuine original boundary freezes the original Value
                    // trees before exact latent handoff. It uses the SAME Io and
                    // original typed source/freezer symbols, no C namespace map.
                    io.record("authentic-prehandoff-source-and-data", |io| {
                        proof.bindings.before().cpu_alpha_into(io)
                    })?;
                    io.record("exact-transferred-inherited-slots", |io| {
                        for (origin, _) in &proof.latent {
                            io.borrowed_field("slot", origin)?;
                        }
                        Ok(())
                    })?;
                    if let Some(message) = &proof.message {
                        io.borrowed_field("actual-pending-message-owner", &message.owner)?;
                    }
                    for claim in proof.claim_groups().flatten() {
                        io.record("OrderedControlCapture", |io| {
                            io.record("OrdinaryPacketData", |_| Ok(()))?;
                            io.cpu_borrowed_exact(
                                &claim.mode,
                                1,
                                std::mem::size_of_val(&claim.mode),
                            )?;
                            io.record("current-selected-physical", |io| {
                                for root in &claim.current_physical {
                                    root.cpu_alpha_snapshot(types, scope, io)?;
                                }
                                Ok(())
                            })?;
                            io.record("current-selected-logical", |io| {
                                for root in &claim.current_logical {
                                    root.cpu_alpha_snapshot(types, scope, io)?;
                                }
                                Ok(())
                            })?;
                            io.record("complete-physical-protection-history", |io| {
                                for root in &claim.physical {
                                    root.cpu_alpha_snapshot(types, scope, io)?;
                                }
                                Ok(())
                            })?;
                            io.record("complete-logical-protection-history", |io| {
                                for root in &claim.logical {
                                    root.cpu_alpha_snapshot(types, scope, io)?;
                                }
                                Ok(())
                            })
                        })?;
                    }
                    Ok(())
                })?;
            }
            Ok(())
        })
    }
}
