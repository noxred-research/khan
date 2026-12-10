//! One canonical source Value/leaf alpha walker for live and prepared observations.
use super::*;

use crate::check::shared_templates::cpu_whole_helper_hooks::helper_phase_engine::CpuHelperPlannedReference;

#[derive(Default)]
pub(in crate::check::shared_templates) struct CpuPhaseReferenceMap {
    data: Vec<(usize, CpuHelperPlannedReference)>,
    payload_storage: Vec<((usize, usize), CpuHelperPlannedReference)>,
}
impl CpuPhaseReferenceMap {
    fn data(
        &self,
        ordinal: usize,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<bool, o::CursorError> {
        for (actual, planned) in &self.data {
            io.charge(1, 0, 0)?;
            if *actual == ordinal {
                planned.cpu_alpha_borrowed(io)?;
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn payload_storage(
        &self,
        root: usize,
        birth: usize,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<bool, o::CursorError> {
        for (actual, planned) in &self.payload_storage {
            io.charge(1, 0, 0)?;
            if *actual == (root, birth) {
                planned.cpu_alpha_declared_payload_birth(io)?;
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl CpuOriginalSourceAlpha<'_> {
    fn phase_data(
        &self,
        ordinal: usize,
        phase: Option<&CpuPhaseReferenceMap>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        if let Some(phase) = phase
            && phase.data(ordinal, io)?
        {
            return Ok(());
        }
        self.data(ordinal, io)
    }
    pub(super) fn payload(
        &self,
        value: &(usize, usize, Vec<LoanPathStep>),
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        self.payload_with_phase(value, None, io)
    }
    fn payload_with_phase(
        &self,
        value: &(usize, usize, Vec<LoanPathStep>),
        phase: Option<&CpuPhaseReferenceMap>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let (root, birth, path) = value;
        io.record("SourcePayloadBinding", |io| {
            self.phase_data(*root, phase, io)?;
            let declared = match phase {
                Some(phase) => phase.payload_storage(*root, *birth, io)?,
                None => false,
            };
            if !declared {
                self.storage(*birth, io)?;
            }
            self.fact(
                path,
                path.len()
                    .checked_add(1)
                    .ok_or_else(original_joint_cost_fault)?,
                io,
            )
        })
    }
    pub(in crate::check::shared_templates) fn value(
        &self,
        value: &FrozenSourceData,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        self.value_with_phase(value, None, io)
    }
    pub(in crate::check::shared_templates) fn value_with_phase(
        &self,
        value: &FrozenSourceData,
        phase: Option<&CpuPhaseReferenceMap>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        self.value_with_phase_native(value, phase, None, io, 0)
    }
    pub(in crate::check::shared_templates) fn value_with_native_transport(
        &self,
        value: &FrozenSourceData,
        native: &CpuSymbolicNativeSourceCallValueKind,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        self.value_with_phase_native(value, None, Some(native), io, 0)
    }
    fn value_with_phase_native(
        &self,
        value: &FrozenSourceData,
        phase: Option<&CpuPhaseReferenceMap>,
        native: Option<&CpuSymbolicNativeSourceCallValueKind>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
        depth: usize,
    ) -> Result<(), o::CursorError> {
        io.charge(1, 0, 0)?;
        if depth >= 256 {
            return Err(original_joint_cost_fault());
        }
        let FrozenSourceData {
            ty,
            original_type,
            data,
            logical,
            bottom_metadata,
            bottom_aggregate_root,
            named,
            scalar,
            root,
            selection,
        } = value;
        if let Some(CpuSymbolicNativeSourceCallValueKind::Record {
            logical: actual, ..
        }) = native
            && logical.is_some() != actual.is_some()
        {
            return Err(original_joint_fault(
                "native record changed its captured logical-root presence",
            ));
        }
        io.record("CompleteFrozenSourceData", |io| {
            self.maybe(ty, io, |s, ty, io| s.sort(ty, io))?;
            self.maybe(original_type, io, |s, binding, io| {
                s.types.cpu_alpha_binding(binding, io)
            })?;
            self.maybe(logical, io, |s, root, io| s.logical(root, io))?;
            self.maybe(bottom_metadata, io, |s, token, io| {
                s.bottom_metadata(*token, io)
            })?;
            self.maybe(bottom_aggregate_root, io, |s, root, io| {
                s.bottom_root(*root, io)
            })?;
            self.fact(named, 1, io)?;
            self.maybe(scalar, io, |s, scalar, io| s.scalar(*scalar, io))?;
            match root {
                FrozenSourceRoot::Known(value) => {
                    io.record("KnownRoot", |io| self.fact(value, 1, io))?
                }
                FrozenSourceRoot::Inherited(value) => {
                    io.record("InheritedRoot", |io| io.borrowed_field("origin", value))?
                }
                FrozenSourceRoot::Pending => io.record("PendingRoot", |_| Ok(()))?,
            }
            self.maybe(selection, io, |s, shape, io| {
                s.fact(shape, shape.count(), io)
            })?;
            self.data_kind_with_phase_native(data, phase, native, io, depth)
        })
    }
    fn data_kind_with_phase_native(
        &self,
        data: &FrozenSourceDataKind,
        phase: Option<&CpuPhaseReferenceMap>,
        native: Option<&CpuSymbolicNativeSourceCallValueKind>,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
        depth: usize,
    ) -> Result<(), o::CursorError> {
        use CpuSymbolicNativeSourceCallValueKind as N;
        io.charge(1, 0, 0)?;
        if depth >= 256 {
            return Err(original_joint_cost_fault());
        }
        match (data, native) {
            (
                FrozenSourceDataKind::Copy | FrozenSourceDataKind::Leaf { .. },
                Some(N::Data(recipe)),
            ) => {
                io.record("NativeSelectedDataBinding", |io| recipe.cpu_alpha(io))?;
            }
            (FrozenSourceDataKind::Control(_), Some(N::Control(selected))) => {
                io.record("NativeSelectedControlBinding", |io| {
                    selected.cpu_alpha_selected(self.types, io)
                })?;
            }
            (FrozenSourceDataKind::Record(_), Some(N::Record { logical, .. })) => match logical {
                Some(tree) => io.record("NativeSelectedLogicalTree", |io| {
                    io.borrowed_field("tree", tree)
                })?,
                None => io.record("NativeCopyRecordWithoutLogicalTree", |_| Ok(()))?,
            },
            (_, None) => {}
            (
                FrozenSourceDataKind::Copy | FrozenSourceDataKind::Leaf { .. },
                Some(N::Control(_) | N::Record { .. }),
            )
            | (FrozenSourceDataKind::Control(_), Some(N::Data(_) | N::Record { .. }))
            | (FrozenSourceDataKind::Record(_), Some(N::Data(_) | N::Control(_))) => {
                return Err(original_joint_fault(
                    "native transport changed its genuine captured whole Value shape",
                ));
            }
        }
        match data {
            FrozenSourceDataKind::Copy => io.record("Copy", |_| Ok(())),
            FrozenSourceDataKind::Control(value) => self.control_value(value, io),
            FrozenSourceDataKind::Record(fields) => io.record("OrderedRecord", |io| {
                match native {
                    Some(N::Record { fields: actual, .. }) => {
                        if fields.len() != actual.len() {
                            return Err(original_joint_fault(
                                "native record changed its complete original field inventory",
                            ));
                        }
                        for (field, selected) in fields.iter().zip(actual) {
                            match selected {
                                Some(selected) => io.record("PresentNativeField", |io| {
                                    self.value_with_phase_native(
                                        field,
                                        phase,
                                        Some(selected),
                                        io,
                                        depth + 1,
                                    )
                                })?,
                                // The original logical mask proves absence. Do
                                // not visit stale frozen payloads below Missing.
                                None => io.record("MissingNativeField", |_| Ok(()))?,
                            }
                        }
                    }
                    None => {
                        for field in fields {
                            self.value_with_phase_native(field, phase, None, io, depth + 1)?;
                        }
                    }
                    Some(N::Data(_) | N::Control(_)) => {
                        return Err(original_joint_fault(
                            "native record selection is not its captured record kind",
                        ));
                    }
                }
                Ok(())
            }),
            FrozenSourceDataKind::Leaf {
                place,
                loan,
                origin,
                inherited_origin,
                slot,
                copy,
                pin,
                payload_chain,
                grounded,
            } => io.record("SourcePhysicalLeaf", |io| {
                self.phase_data(*place, phase, io)?;
                self.maybe(loan, io, |s, loan, io| s.loan(*loan, io))?;
                self.maybe(origin, io, |s, (input, root, path, permission), io| {
                    io.record("OrdinaryInputOrigin", |io| {
                        s.fact(input, 1, io)?;
                        s.phase_data(*root, phase, io)?;
                        s.fact(path, path.len().saturating_add(1), io)?;
                        s.fact(permission, 1, io)
                    })
                })?;
                self.maybe(inherited_origin, io, |_, origin, io| {
                    io.borrowed_field("inherited", origin)
                })?;
                self.fact(slot, 1, io)?;
                self.fact(copy, 1, io)?;
                self.fact(grounded, 1, io)?;
                self.maybe(pin, io, |s, pin, io| s.payload_with_phase(pin, phase, io))?;
                io.record("OrderedPayloadAncestry", |io| {
                    for (path, payload) in payload_chain {
                        io.record("PayloadAncestor", |io| {
                            self.fact(path, path.len().saturating_add(1), io)?;
                            self.payload_with_phase(payload, phase, io)
                        })?;
                    }
                    Ok(())
                })
            }),
        }
    }
}
