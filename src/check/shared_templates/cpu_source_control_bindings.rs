// Insert as the PRIVATE child shared_templates::source_control_bindings.
// Actual pure-kernel execution is supplied by recorded-control-transitions38A4.
// No operation is executed, replayed, or inferred by this selected collector.
use super::source_value_recipes::CpuSymbolicSourceValueRecipe;
use super::*;
use crate::check::cpu_control_relations as control;
use std::rc::Rc;

type ActualTransition =
    control::ControlTransition<Ty, UniversalWorker, Value, SourceConditionalEnvelope>;
type ActualReceipt =
    control::ControlTransitionReceipt<Ty, UniversalWorker, Value, SourceConditionalEnvelope>;
type EntryMetadata = control::ControlEntry<Ty, UniversalWorker, (), SourceConditionalEnvelope>;
type PackMetadata = control::PendingControlPack<Ty, UniversalWorker, (), SourceConditionalEnvelope>;
type ActualPacket =
    control::TaskPacketReceipt<Ty, UniversalWorker, Value, SourceConditionalEnvelope>;
type PreparedTransitionCommit = (ActualPacket, Rc<o::CpuSymbolicSourceControlEventReceipt>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CpuSourceControlPayloadStep {
    LiveEntry,
    RetainedPending,
    Capture(usize),
    Guard(usize),
    Result(usize),
    SavedControl(usize),
    SavedResultControl(usize),
    RecordField(usize),
}
#[derive(Clone, Debug)]
pub(crate) enum CpuSourceControlPayload {
    Data(CpuSymbolicSourceValueRecipe),
    Control {
        value: control::ControlValue,
        current: control::ControlCurrentSeal,
        original_type: Rc<crate::infer::CpuSymbolicBottomTypeBinding>,
    },
    SavedControl {
        identity: control::ControlIdentity,
        current: control::ControlCurrentSeal,
        original_type: Rc<crate::infer::CpuSymbolicBottomTypeBinding>,
    },
    MixedRecord(regions::CpuSymbolicNativeSourceCallValue),
}
#[derive(Clone, Debug)]
pub(crate) struct CpuSourceControlPayloadFact {
    path: Vec<CpuSourceControlPayloadStep>,
    value: CpuSourceControlPayload,
}
impl CpuSourceControlPayloadFact {
    pub(crate) fn path(&self) -> &[CpuSourceControlPayloadStep] {
        &self.path
    }
    pub(crate) fn value(&self) -> &CpuSourceControlPayload {
        &self.value
    }
}
#[derive(Clone, Debug)]
pub(crate) struct CpuSourceControlSelectedRole {
    identity: control::ControlIdentity,
    current: control::ControlCurrentSeal,
    original_type: Rc<crate::infer::CpuSymbolicBottomTypeBinding>,
    entry: Option<EntryMetadata>,
    parent: Option<(control::ControlIdentity, ParameterMode)>,
    hidden: bool,
    pending_scope: Option<control::ControlScope>,
    retained: Option<PackMetadata>,
    payloads: Vec<CpuSourceControlPayloadFact>,
    known_exit: Option<Rc<regions::CpuSourceKnownControlExit>>,
}
impl CpuSourceControlSelectedRole {
    pub(crate) fn identity(&self) -> control::ControlIdentity {
        self.identity
    }
    pub(crate) fn current(&self) -> &control::ControlCurrentSeal {
        &self.current
    }
    pub(crate) fn original_type(&self) -> &Rc<crate::infer::CpuSymbolicBottomTypeBinding> {
        &self.original_type
    }
    pub(super) fn entry(&self) -> Option<&EntryMetadata> {
        self.entry.as_ref()
    }
    pub(crate) fn parent(&self) -> Option<(control::ControlIdentity, ParameterMode)> {
        self.parent
    }
    pub(crate) fn hidden(&self) -> bool {
        self.hidden
    }
    pub(crate) fn pending_scope(&self) -> Option<control::ControlScope> {
        self.pending_scope
    }
    pub(super) fn retained(&self) -> Option<&PackMetadata> {
        self.retained.as_ref()
    }
    pub(crate) fn payloads(&self) -> &[CpuSourceControlPayloadFact] {
        &self.payloads
    }
    pub(crate) fn known_exit(&self) -> Option<&regions::CpuSourceKnownControlExit> {
        self.known_exit.as_deref()
    }
}
#[derive(Clone, Debug)]
pub(crate) struct CpuSourceControlSelectedValue {
    value: control::ControlValue,
    original_type: Rc<crate::infer::CpuSymbolicBottomTypeBinding>,
    roles: Vec<CpuSourceControlSelectedRole>,
    conditional_origins: SourceConditionalOrigins,
}
impl CpuSourceControlSelectedValue {
    pub(crate) fn value(&self) -> &control::ControlValue {
        &self.value
    }
    pub(crate) fn original_type(&self) -> &Rc<crate::infer::CpuSymbolicBottomTypeBinding> {
        &self.original_type
    }
    pub(crate) fn roles(&self) -> &[CpuSourceControlSelectedRole] {
        &self.roles
    }
    pub(crate) fn conditional_origins(&self) -> &SourceConditionalOrigins {
        &self.conditional_origins
    }
    pub(crate) fn same_binding(
        &self,
        other: &Self,
        budget: &mut o::CursorBudget,
    ) -> Result<bool, o::CursorError> {
        budget.charge_metadata(
            self.roles
                .len()
                .checked_add(other.roles.len())
                .and_then(|n| n.checked_add(1))
                .ok_or_else(|| limit("selected control binding work overflow"))?,
            0,
            0,
        )?;
        fn role(
            value: &CpuSourceControlSelectedValue,
            id: control::ControlIdentity,
        ) -> Option<&CpuSourceControlSelectedRole> {
            value.roles.iter().find(|role| role.identity == id)
        }
        fn ancestry(
            a: &CpuSourceControlSelectedValue,
            mut left: control::ControlIdentity,
            b: &CpuSourceControlSelectedValue,
            mut right: control::ControlIdentity,
            budget: &mut o::CursorBudget,
        ) -> Result<bool, o::CursorError> {
            for _ in 0..128 {
                budget.charge_metadata(
                    a.roles
                        .len()
                        .checked_add(b.roles.len())
                        .and_then(|n| n.checked_add(1))
                        .ok_or_else(|| limit("selected control parent comparison overflow"))?,
                    0,
                    0,
                )?;
                let (Some(x), Some(y)) = (role(a, left), role(b, right)) else {
                    return Ok(false);
                };
                if !x.current.binding().same_binding(y.current.binding()) {
                    return Ok(false);
                }
                match (x.parent, y.parent) {
                    (None, None) => return Ok(true),
                    (Some((p, m)), Some((q, n))) if m == n => {
                        left = p;
                        right = q;
                    }
                    (None, Some(_)) | (Some(_), None) | (Some(_), Some(_)) => return Ok(false),
                }
            }
            Err(limit("selected control parent comparison depth exceeded"))
        }
        match (self.value.identity, other.value.identity) {
            (Some(a), Some(b)) => {
                if !ancestry(self, a, other, b, budget)? {
                    return Ok(false);
                }
            }
            (None, None) => {}
            (None, Some(_)) | (Some(_), None) => return Ok(false),
        }
        match (self.value.pending, other.value.pending) {
            (Some(a), Some(b)) => ancestry(self, a, other, b, budget),
            (None, None) => Ok(true),
            (None, Some(_)) | (Some(_), None) => Ok(false),
        }
    }
    pub(crate) fn same_current(
        &self,
        other: &Self,
        budget: &mut o::CursorBudget,
    ) -> Result<bool, o::CursorError> {
        budget.charge_metadata(
            self.conditional_origins
                .source_count()
                .checked_add(other.conditional_origins.source_count())
                .ok_or_else(|| limit("selected conditional origin comparison work overflow"))?,
            0,
            0,
        )?;
        if !self.same_binding(other, budget)?
            || self.value != other.value
            || self.original_type != other.original_type
            || self.conditional_origins != other.conditional_origins
            || self.roles.len() != other.roles.len()
        {
            return Ok(false);
        }
        for (a, b) in self.roles.iter().zip(&other.roles) {
            if a.identity != b.identity
                || !a.current.same_current(&b.current)
                || a.original_type != b.original_type
                || a.entry != b.entry
                || a.parent != b.parent
                || a.hidden != b.hidden
                || a.pending_scope != b.pending_scope
                || a.retained != b.retained
                || a.payloads.len() != b.payloads.len()
            {
                return Ok(false);
            }
            match (a.known_exit(), b.known_exit()) {
                (Some(a), Some(b)) => {
                    if !a.same_metadata(b, budget)? || !a.same_retained_replay(b) {
                        return Ok(false);
                    }
                }
                (None, None) => {}
                _ => return Ok(false),
            }
            for (x, y) in a.payloads.iter().zip(&b.payloads) {
                budget.charge_metadata(
                    x.path
                        .len()
                        .checked_add(y.path.len())
                        .and_then(|n| n.checked_add(1))
                        .ok_or_else(|| limit("selected control payload comparison overflow"))?,
                    0,
                    0,
                )?;
                if x.path != y.path {
                    return Ok(false);
                }
                match (&x.value, &y.value) {
                    (CpuSourceControlPayload::Data(a), CpuSourceControlPayload::Data(b)) => {
                        if !a.same_current(b, budget)? {
                            return Ok(false);
                        }
                    }
                    (
                        CpuSourceControlPayload::Control {
                            value: a,
                            current: x,
                            original_type: p,
                        },
                        CpuSourceControlPayload::Control {
                            value: b,
                            current: y,
                            original_type: q,
                        },
                    ) => {
                        if a != b || p != q || !x.same_current(y) {
                            return Ok(false);
                        }
                    }
                    (
                        CpuSourceControlPayload::SavedControl {
                            identity: a,
                            current: x,
                            original_type: p,
                        },
                        CpuSourceControlPayload::SavedControl {
                            identity: b,
                            current: y,
                            original_type: q,
                        },
                    ) => {
                        if a != b || p != q || !x.same_current(y) {
                            return Ok(false);
                        }
                    }
                    (
                        CpuSourceControlPayload::MixedRecord(a),
                        CpuSourceControlPayload::MixedRecord(b),
                    ) => {
                        if !a.same_actual_current(b, budget)? {
                            return Ok(false);
                        }
                    }
                    _ => return Ok(false),
                }
            }
        }
        Ok(true)
    }
}
fn limit(message: &'static str) -> o::CursorError {
    o::CursorError {
        code: "O300",
        message: message.into(),
    }
}

#[allow(clippy::too_many_arguments)]
fn payload(
    lower: &mut Lower<'_>,
    world: &World,
    actual_job: usize,
    value: &Value,
    types: &Rc<regions::CpuOriginalJointTypes>,
    path: &[CpuSourceControlPayloadStep],
    output: &mut Vec<CpuSourceControlPayloadFact>,
    span: Span,
) -> Result<(), Diagnostic> {
    let original_type = value.original_type.clone();
    let value = match &value.data {
        Data::Control(value) => {
            let identity = value
                .identity
                .ok_or_else(|| error("selected control payload lacks its actual identity", span))?;
            lower.charge(1, span)?;
            CpuSourceControlPayload::Control {
                value: value.clone(),
                current: world.cpu.current_control_binding(identity, span)?.clone(),
                original_type: original_type.ok_or_else(|| {
                    error(
                        "selected control payload lacks its original source sort witness",
                        span,
                    )
                })?,
            }
        }
        Data::Copy | Data::Leaf(_) => CpuSourceControlPayload::Data(
            lower.cpu_capture_source_value_recipe_with_types(world, value, types, span)?,
        ),
        Data::Record(_) => {
            let observed = lower.cpu_capture_native_source_call_value_with_types(
                world, actual_job, value, types, span,
            )?;
            CpuSourceControlPayload::MixedRecord(observed)
        }
    };
    let mut copied = Vec::new();
    lower.reserve_nodes(&mut copied, path.len(), path.len(), span)?;
    copied.extend_from_slice(path);
    lower.reserve_nodes(output, 1, 1, span)?;
    output.push(CpuSourceControlPayloadFact {
        path: copied,
        value,
    });
    Ok(())
}

fn payload_saved_control(
    lower: &mut Lower<'_>,
    world: &World,
    identity: control::ControlIdentity,
    entry: &control::ControlEntry<Ty, UniversalWorker, Value, SourceConditionalEnvelope>,
    path: &[CpuSourceControlPayloadStep],
    output: &mut Vec<CpuSourceControlPayloadFact>,
    span: Span,
) -> Result<(), Diagnostic> {
    let current = world.cpu.current_control_binding(identity, span)?.clone();
    let original_type = world
        .cpu
        .source_type_history
        .stamped
        .original_for_binding(identity, &current, &mut lower.budget, span)?
        .clone();
    lower.solver.frozen_bottom_type_binding(
        std::sync::Arc::clone(original_type.rows()),
        *original_type.original(),
        original_type.projection(),
        entry.sort,
        &mut lower.budget,
        span,
    )?;
    let mut copied_path = Vec::new();
    lower.reserve_nodes(&mut copied_path, path.len(), path.len(), span)?;
    copied_path.extend_from_slice(path);
    lower.reserve_nodes(output, 1, 1, span)?;
    output.push(CpuSourceControlPayloadFact {
        path: copied_path,
        value: CpuSourceControlPayload::SavedControl {
            identity,
            current,
            original_type,
        },
    });
    Ok(())
}
#[allow(clippy::too_many_arguments)]
fn entry(
    lower: &mut Lower<'_>,
    world: &World,
    actual_job: usize,
    value: &control::ControlEntry<Ty, UniversalWorker, Value, SourceConditionalEnvelope>,
    types: &Rc<regions::CpuOriginalJointTypes>,
    path: &mut Vec<CpuSourceControlPayloadStep>,
    output: &mut Vec<CpuSourceControlPayloadFact>,
    depth: usize,
    span: Span,
) -> Result<EntryMetadata, Diagnostic> {
    if depth >= 128 {
        return Err(error("selected control packet depth exceeded", span));
    }
    if matches!(value.envelope, control::ControlEnvelope::Conditional(_)) {
        return Err(error(
            "conditional control observation requires its real descriptor session",
            span,
        ));
    }
    lower.charge(
        1usize.saturating_add(
            value
                .path
                .as_ref()
                .map_or(0, |path| path.control_path.len()),
        ),
        span,
    )?;
    let packet = match &value.packet {
        control::ControlPacket::Task(value) => control::ControlPacket::Task(pack(
            lower,
            world,
            actual_job,
            value,
            types,
            path,
            output,
            depth + 1,
            span,
        )?),
        control::ControlPacket::Endpoint { payload, channel } => control::ControlPacket::Endpoint {
            payload: *payload,
            channel: *channel,
        },
        control::ControlPacket::Send {
            payload,
            channel,
            message,
        } => {
            lower.charge(origin_work(message, span)?, span)?;
            control::ControlPacket::Send {
                payload: *payload,
                channel: *channel,
                message: message.clone(),
            }
        }
        control::ControlPacket::Receive { payload, channel } => control::ControlPacket::Receive {
            payload: *payload,
            channel: *channel,
        },
        control::ControlPacket::Error => control::ControlPacket::Error,
    };
    Ok(control::ControlEntry {
        sort: value.sort,
        envelope: value.envelope,
        mode: value.mode,
        packet,
        alternative: value.alternative,
        path: value.path.clone(),
    })
}
fn origin_work(
    origin: &control::CaptureOrigin<SourceConditionalEnvelope>,
    span: Span,
) -> Result<usize, Diagnostic> {
    use control::CaptureOrigin as O;
    // Only the test-gated declaration capture origin reports through `span`.
    #[cfg(not(test))]
    let _ = span;
    Ok(match origin {
        O::DataInput { path, .. } => path.len().saturating_add(1),
        O::EnvelopeData {
            control_path,
            projection,
            ..
        } => control_path
            .len()
            .saturating_add(projection.len())
            .saturating_add(1),
        #[cfg(test)]
        O::DeclarationData { .. } => {
            return Err(error(
                "conditional capture observation requires its real descriptor session",
                span,
            ));
        }
        O::LocalData { .. } | O::Control { .. } => 1,
    })
}
fn worker_work(worker: &UniversalWorker) -> usize {
    worker
        .parameters
        .len()
        .saturating_add(worker.inputs.len())
        .saturating_add(worker.outputs.len())
        .saturating_add(worker.modes.len())
        .saturating_add(
            worker
                .relations
                .iter()
                .flatten()
                .fold(1usize, |n, relation| {
                    n.saturating_add(relation.path.len()).saturating_add(1)
                }),
        )
}
#[allow(clippy::too_many_arguments)]
fn pack(
    lower: &mut Lower<'_>,
    world: &World,
    actual_job: usize,
    value: &control::PendingControlPack<Ty, UniversalWorker, Value, SourceConditionalEnvelope>,
    types: &Rc<regions::CpuOriginalJointTypes>,
    path: &mut Vec<CpuSourceControlPayloadStep>,
    output: &mut Vec<CpuSourceControlPayloadFact>,
    depth: usize,
    span: Span,
) -> Result<PackMetadata, Diagnostic> {
    if depth >= 128 {
        return Err(error("selected control packet depth exceeded", span));
    }
    use control::PendingControlPack as P;
    lower.charge(worker_work(value.worker()), span)?;
    Ok(match value {
        P::Input {
            input_ordinal,
            control_path,
            worker,
        } => {
            lower.charge(control_path.len(), span)?;
            P::Input {
                input_ordinal: *input_ordinal,
                control_path: control_path.clone(),
                worker: worker.clone(),
            }
        }
        #[cfg(test)]
        P::Conditional { .. } => {
            return Err(error(
                "conditional packet observation requires its real descriptor session",
                span,
            ));
        }
        P::Captured {
            worker,
            slots,
            controls,
        } => {
            let mut copied_slots = Vec::new();
            lower.reserve_nodes(&mut copied_slots, slots.len(), slots.len(), span)?;
            for (ordinal, slot) in slots.iter().enumerate() {
                lower.reserve_nodes(path, 1, 1, span)?;
                path.push(CpuSourceControlPayloadStep::Capture(ordinal));
                payload(
                    lower,
                    world,
                    actual_job,
                    &slot.value,
                    types,
                    path,
                    output,
                    span,
                )?;
                path.pop();
                if let Some(guard) = &slot.guard {
                    path.push(CpuSourceControlPayloadStep::Guard(ordinal));
                    payload(lower, world, actual_job, guard, types, path, output, span)?;
                    path.pop();
                }
                let mut work = origin_work(&slot.origin, span)?;
                for origin in &slot.ancestors {
                    work = work.saturating_add(origin_work(origin, span)?);
                }
                lower.charge(work, span)?;
                copied_slots.push(control::ControlSlot {
                    input_ordinal: slot.input_ordinal,
                    sort: slot.sort,
                    mode: slot.mode,
                    origin: slot.origin.clone(),
                    ancestors: slot.ancestors.clone(),
                    value: (),
                    guard: slot.guard.as_ref().map(|_| ()),
                });
            }
            let mut copied_controls = Vec::new();
            lower.reserve_nodes(&mut copied_controls, controls.len(), controls.len(), span)?;
            for (ordinal, (identity, selected)) in controls.iter().enumerate() {
                lower.reserve_nodes(path, 1, 1, span)?;
                path.push(CpuSourceControlPayloadStep::SavedControl(ordinal));
                payload_saved_control(lower, world, *identity, selected, path, output, span)?;
                let selected = entry(
                    lower,
                    world,
                    actual_job,
                    selected,
                    types,
                    path,
                    output,
                    depth + 1,
                    span,
                )?;
                path.pop();
                copied_controls.push((*identity, selected));
            }
            P::Captured {
                worker: worker.clone(),
                slots: copied_slots,
                controls: copied_controls,
            }
        }
        P::Completed {
            worker,
            results,
            controls,
        } => {
            let mut copied_results = Vec::new();
            lower.reserve_nodes(&mut copied_results, results.len(), results.len(), span)?;
            for (ordinal, result) in results.iter().enumerate() {
                lower.reserve_nodes(path, 1, 1, span)?;
                path.push(CpuSourceControlPayloadStep::Result(ordinal));
                payload(lower, world, actual_job, result, types, path, output, span)?;
                path.pop();
                copied_results.push(());
            }
            let mut copied_controls = Vec::new();
            lower.reserve_nodes(&mut copied_controls, controls.len(), controls.len(), span)?;
            for (ordinal, (result, identity, selected)) in controls.iter().enumerate() {
                lower.reserve_nodes(path, 1, 1, span)?;
                path.push(CpuSourceControlPayloadStep::SavedResultControl(ordinal));
                payload_saved_control(lower, world, *identity, selected, path, output, span)?;
                let selected = entry(
                    lower,
                    world,
                    actual_job,
                    selected,
                    types,
                    path,
                    output,
                    depth + 1,
                    span,
                )?;
                path.pop();
                copied_controls.push((*result, *identity, selected));
            }
            P::Completed {
                worker: worker.clone(),
                results: copied_results,
                controls: copied_controls,
            }
        }
        P::Retired { worker } => P::Retired {
            worker: worker.clone(),
        },
    })
}
impl Lower<'_> {
    pub(super) fn cpu_capture_selected_source_control_for_job(
        &mut self,
        world: &World,
        actual_job: usize,
        value: &Value,
        span: Span,
    ) -> Result<CpuSourceControlSelectedValue, Diagnostic> {
        let types =
            self.cpu_capture_original_joint_types_for_job(world, actual_job, &[value], &[], span)?;
        self.cpu_capture_selected_source_control_with_types(world, actual_job, value, &types, span)
    }

    pub(super) fn cpu_capture_selected_source_control_with_types(
        &mut self,
        world: &World,
        actual_job: usize,
        value: &Value,
        types: &Rc<regions::CpuOriginalJointTypes>,
        span: Span,
    ) -> Result<CpuSourceControlSelectedValue, Diagnostic> {
        world.cursor.actual(span)?;
        let original_type = value
            .original_type
            .as_ref()
            .ok_or_else(|| {
                error(
                    "selected source control lacks its original source sort witness",
                    span,
                )
            })?
            .clone();
        self.charge(1, span)?;
        let Data::Control(value) = &value.data else {
            return Err(error(
                "selected source control used an ordinary data adapter",
                span,
            ));
        };
        let root = value
            .identity
            .ok_or_else(|| error("selected source control has no actual whole binding", span))?;
        let selected_root = root;
        let conditional_origins = self.cpu_bottom_conditional_origins(world, span)?;
        let mut roots = Vec::new();
        self.reserve_nodes(&mut roots, 2, 2, span)?;
        roots.push(root);
        if let Some(pending) = value.pending
            && pending != root
        {
            roots.push(pending);
        }
        let mut roles = Vec::new();
        for root in roots {
            let retained = world
                .cpu
                .pending
                .get(&root)
                .map(|(scope, pack)| (*scope, pack));
            let selected = world
                .cpu
                .selected_binding(root, retained, &mut self.budget, span)?;
            for role in selected.roles() {
                self.charge(roles.len().saturating_add(1), span)?;
                if roles
                    .iter()
                    .any(|old: &CpuSourceControlSelectedRole| old.identity == role.identity())
                {
                    continue;
                }
                let mut payloads = Vec::new();
                let mut path = Vec::new();
                let current = world
                    .cpu
                    .current_control_binding(role.identity(), span)?
                    .clone();
                let role_type = if role.identity() == selected_root {
                    Rc::clone(&original_type)
                } else {
                    world
                        .cpu
                        .source_type_history
                        .stamped
                        .original_for_binding(role.identity(), &current, &mut self.budget, span)?
                        .clone()
                };
                self.solver
                    .validate_frozen_bottom_binding(&role_type, span)?;
                if let Some(selected) = role.entry() {
                    self.solver.frozen_bottom_type_binding(
                        std::sync::Arc::clone(role_type.rows()),
                        *role_type.original(),
                        role_type.projection(),
                        selected.sort,
                        &mut self.budget,
                        span,
                    )?;
                }
                let selected_entry = if let Some(selected) = role.entry() {
                    self.reserve_nodes(&mut path, 1, 1, span)?;
                    path.push(CpuSourceControlPayloadStep::LiveEntry);
                    let metadata = entry(
                        self,
                        world,
                        actual_job,
                        selected,
                        types,
                        &mut path,
                        &mut payloads,
                        0,
                        span,
                    )?;
                    path.pop();
                    Some(metadata)
                } else {
                    None
                };
                let retained = if let Some(scope) = role.pending_scope() {
                    let (actual_scope, selected) =
                        world.cpu.pending.get(&role.identity()).ok_or_else(|| {
                            error(
                                "selected source control omitted its actual scope-held packet",
                                span,
                            )
                        })?;
                    if *actual_scope != scope {
                        return Err(error(
                            "selected source control changed its scope-held packet",
                            span,
                        ));
                    }
                    self.reserve_nodes(&mut path, 1, 1, span)?;
                    path.push(CpuSourceControlPayloadStep::RetainedPending);
                    let metadata = pack(
                        self,
                        world,
                        actual_job,
                        selected,
                        types,
                        &mut path,
                        &mut payloads,
                        0,
                        span,
                    )?;
                    path.pop();
                    Some(metadata)
                } else {
                    None
                };
                let known_exit = world
                    .cpu
                    .snapshot_known_control_exit(role.identity(), &mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))?;
                let known_exit = if let Some(exit) = known_exit {
                    self.budget
                        .charge_metadata(1, 1, 2 * std::mem::size_of::<usize>())
                        .map_err(|cause| cursor_error(cause, span))?;
                    Some(Rc::new(exit))
                } else {
                    None
                };
                self.reserve_nodes(&mut roles, 1, 1, span)?;
                roles.push(CpuSourceControlSelectedRole {
                    identity: role.identity(),
                    current,
                    original_type: role_type,
                    entry: selected_entry,
                    parent: role.parent(),
                    hidden: role.hidden(),
                    pending_scope: role.pending_scope(),
                    retained,
                    payloads,
                    known_exit,
                });
            }
        }
        Ok(CpuSourceControlSelectedValue {
            value: value.clone(),
            original_type,
            roles,
            conditional_origins,
        })
    }
}

/// Publicly nameable shell; raw Value and UniversalWorker types stay private
/// to the original source evaluator. Every exposed seal comes from the actual
/// opaque generic-kernel receipt, not from a reconstructed command.
type ActualCaptureImport =
    control::ControlCaptureImportReceipt<Ty, UniversalWorker, Value, SourceConditionalEnvelope>;
type ActualInputResults =
    control::ControlInputResultsReceipt<Ty, UniversalWorker, Value, SourceConditionalEnvelope>;
type ActualDeclaredControl = Rc<
    control::ControlDeclaredControlReceipt<Ty, UniversalWorker, Value, SourceConditionalEnvelope>,
>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CpuSourceControlExecutedKind {
    BindInput,
    Access {
        exclusive: bool,
    },
    Refine {
        alternative: Option<usize>,
    },
    Move,
    Borrow {
        mode: ParameterMode,
    },
    Discard,
    ScopeEnter,
    ScopeExit,
    RetireJob,
    EnvelopeEqual,
    Spawn,
    Join,
    Unpack {
        alternative: usize,
    },
    ChannelNew,
    Channel {
        operation: crate::ast::CpuChannelOperation,
        alternative: Option<usize>,
    },
    PrepareTaskPacket {
        retire: bool,
    },
    InstallTaskPacket,
    RetainJoinedTaskPacket,
    CaptureImport,
    InputResults,
    DeclaredControl,
}
#[derive(Clone, Debug)]
enum CpuSourceControlReceiptOrigin {
    Transition(ActualReceipt),
    CaptureImport(ActualCaptureImport),
    InputResults(ActualInputResults),
    DeclaredControl(ActualDeclaredControl),
}
#[derive(Clone, Debug)]
pub(crate) struct CpuSourceControlExecutedOperation {
    receipt: CpuSourceControlReceiptOrigin,
    // A real explicit-Job capsule: original type roots + original import scope,
    // shared actual namespace keys and conditional origins. Not a State/graph,
    // frozen control boundary, summary, signature or final-state certificate.
    types: Rc<regions::CpuOriginalJointTypes>,
    whole_ports: Option<Rc<CpuSourceControlWholePorts>>,
}
impl CpuSourceControlExecutedOperation {
    fn from_transition(
        receipt: ActualReceipt,
        types: Rc<regions::CpuOriginalJointTypes>,
        span: Span,
    ) -> Result<Self, Diagnostic> {
        if matches!(
            receipt.operation(),
            control::ControlTransition::ImportResults { .. }
                | control::ControlTransition::MaterializeDeclaredControl { .. }
        ) {
            return Err(error(
                "source-control dependency requires its complete original receipt",
                span,
            ));
        }
        Ok(Self {
            receipt: CpuSourceControlReceiptOrigin::Transition(receipt),
            types,
            whole_ports: None,
        })
    }
    fn from_capture_import(
        receipt: ActualCaptureImport,
        types: Rc<regions::CpuOriginalJointTypes>,
    ) -> Self {
        Self {
            receipt: CpuSourceControlReceiptOrigin::CaptureImport(receipt),
            types,
            whole_ports: None,
        }
    }
    fn from_input_results(
        receipt: ActualInputResults,
        types: Rc<regions::CpuOriginalJointTypes>,
    ) -> Self {
        Self {
            receipt: CpuSourceControlReceiptOrigin::InputResults(receipt),
            types,
            whole_ports: None,
        }
    }
    fn from_declared_control(
        receipt: ActualDeclaredControl,
        types: Rc<regions::CpuOriginalJointTypes>,
    ) -> Self {
        Self {
            receipt: CpuSourceControlReceiptOrigin::DeclaredControl(receipt),
            types,
            whole_ports: None,
        }
    }
    pub(super) fn whole_ports(&self) -> Option<&CpuSourceControlWholePorts> {
        self.whole_ports.as_deref()
    }
    pub(super) fn semantic_types(&self) -> &regions::CpuOriginalJointTypes {
        &self.types
    }
    pub(super) fn transition(&self) -> Option<&ActualReceipt> {
        match &self.receipt {
            CpuSourceControlReceiptOrigin::Transition(receipt) => Some(receipt),
            CpuSourceControlReceiptOrigin::CaptureImport(_)
            | CpuSourceControlReceiptOrigin::InputResults(_)
            | CpuSourceControlReceiptOrigin::DeclaredControl(_) => None,
        }
    }
    pub(crate) fn action(&self) -> &control::ControlActionSeal {
        match &self.receipt {
            CpuSourceControlReceiptOrigin::Transition(receipt) => receipt.action(),
            CpuSourceControlReceiptOrigin::CaptureImport(receipt) => receipt.action(),
            CpuSourceControlReceiptOrigin::InputResults(receipt) => receipt.transition().action(),
            CpuSourceControlReceiptOrigin::DeclaredControl(receipt) => {
                receipt.transition().action()
            }
        }
    }
    pub(crate) fn before_action(&self) -> Option<&control::ControlActionSeal> {
        match &self.receipt {
            CpuSourceControlReceiptOrigin::Transition(receipt) => receipt.before_action(),
            CpuSourceControlReceiptOrigin::CaptureImport(receipt) => receipt.before_action(),
            CpuSourceControlReceiptOrigin::InputResults(receipt) => {
                receipt.transition().before_action()
            }
            CpuSourceControlReceiptOrigin::DeclaredControl(receipt) => {
                receipt.transition().before_action()
            }
        }
    }
    pub(super) fn first_equation(&self) -> usize {
        match &self.receipt {
            CpuSourceControlReceiptOrigin::Transition(receipt) => receipt.first_equation(),
            CpuSourceControlReceiptOrigin::CaptureImport(receipt) => receipt.first_equation(),
            CpuSourceControlReceiptOrigin::InputResults(receipt) => {
                receipt.transition().first_equation()
            }
            CpuSourceControlReceiptOrigin::DeclaredControl(receipt) => {
                receipt.transition().first_equation()
            }
        }
    }
    pub(super) fn equations(
        &self,
    ) -> &[control::ControlEquation<Ty, UniversalWorker, Value, SourceConditionalEnvelope>] {
        match &self.receipt {
            CpuSourceControlReceiptOrigin::Transition(receipt) => receipt.equations(),
            CpuSourceControlReceiptOrigin::CaptureImport(receipt) => {
                std::slice::from_ref(receipt.equation())
            }
            CpuSourceControlReceiptOrigin::InputResults(receipt) => {
                receipt.transition().equations()
            }
            CpuSourceControlReceiptOrigin::DeclaredControl(receipt) => {
                receipt.transition().equations()
            }
        }
    }
    pub(crate) fn same_execution(&self, other: &Self) -> bool {
        match (&self.receipt, &other.receipt) {
            (
                CpuSourceControlReceiptOrigin::Transition(a),
                CpuSourceControlReceiptOrigin::Transition(b),
            ) => a.same_execution(b),
            (
                CpuSourceControlReceiptOrigin::CaptureImport(a),
                CpuSourceControlReceiptOrigin::CaptureImport(b),
            ) => a.same_execution(b),
            (
                CpuSourceControlReceiptOrigin::InputResults(a),
                CpuSourceControlReceiptOrigin::InputResults(b),
            ) => a.same_execution(b),
            (
                CpuSourceControlReceiptOrigin::DeclaredControl(a),
                CpuSourceControlReceiptOrigin::DeclaredControl(b),
            ) => Rc::ptr_eq(a, b),
            (CpuSourceControlReceiptOrigin::Transition(_), _)
            | (CpuSourceControlReceiptOrigin::CaptureImport(_), _)
            | (CpuSourceControlReceiptOrigin::InputResults(_), _)
            | (CpuSourceControlReceiptOrigin::DeclaredControl(_), _) => false,
        }
    }
    pub(super) fn authenticates(
        &self,
        state: &regions::ControlRelationState,
        span: Span,
    ) -> Result<(), Diagnostic> {
        match &self.receipt {
            CpuSourceControlReceiptOrigin::Transition(receipt) => {
                state.core.authenticates_recorded(receipt, span)
            }
            CpuSourceControlReceiptOrigin::CaptureImport(receipt) => {
                state.core.authenticates_capture_import(receipt, span)
            }
            CpuSourceControlReceiptOrigin::InputResults(receipt) => {
                state.core.authenticates_input_results(receipt, span)
            }
            CpuSourceControlReceiptOrigin::DeclaredControl(receipt) => {
                state.core.authenticates_declared_control(receipt, span)
            }
        }
    }
    fn after_namespace(&self, namespace: control::ControlNamespace) -> bool {
        match &self.receipt {
            CpuSourceControlReceiptOrigin::Transition(receipt) => namespace.after(receipt),
            CpuSourceControlReceiptOrigin::CaptureImport(receipt) => {
                namespace.after_capture_import(receipt)
            }
            CpuSourceControlReceiptOrigin::InputResults(receipt) => {
                namespace.after(receipt.transition())
            }
            CpuSourceControlReceiptOrigin::DeclaredControl(receipt) => {
                namespace.after(receipt.transition())
            }
        }
    }
    pub(crate) fn advance_namespace(
        &self,
        before: control::ControlNamespace,
    ) -> Result<control::ControlNamespace, o::CursorError> {
        match &self.receipt {
            CpuSourceControlReceiptOrigin::Transition(receipt) => before.advance(receipt),
            CpuSourceControlReceiptOrigin::CaptureImport(receipt) => {
                before.advance_capture_import(receipt)
            }
            CpuSourceControlReceiptOrigin::InputResults(receipt) => {
                before.advance(receipt.transition())
            }
            CpuSourceControlReceiptOrigin::DeclaredControl(receipt) => {
                before.advance(receipt.transition())
            }
        }
    }
    pub(crate) fn operation_kind(&self) -> CpuSourceControlExecutedKind {
        use CpuSourceControlExecutedKind as K;
        use control::ControlTransition as T;
        let receipt = match &self.receipt {
            CpuSourceControlReceiptOrigin::Transition(receipt) => receipt,
            CpuSourceControlReceiptOrigin::CaptureImport(_) => return K::CaptureImport,
            CpuSourceControlReceiptOrigin::InputResults(_) => return K::InputResults,
            CpuSourceControlReceiptOrigin::DeclaredControl(_) => return K::DeclaredControl,
        };
        match receipt.operation() {
            T::BindInput { .. } => K::BindInput,
            T::Access { exclusive, .. } => K::Access {
                exclusive: *exclusive,
            },
            T::Refine { alternative, .. } => K::Refine {
                alternative: *alternative,
            },
            T::Move { .. } => K::Move,
            T::Borrow { mode, .. } => K::Borrow { mode: *mode },
            T::Discard { .. } => K::Discard,
            T::ScopeEnter => K::ScopeEnter,
            T::ScopeExit { .. } => K::ScopeExit,
            T::RetireJob { .. } => K::RetireJob,
            T::EnvelopeEqual { .. } => K::EnvelopeEqual,
            T::Spawn { .. } => K::Spawn,
            T::Join { .. } => K::Join,
            T::Unpack { alternative, .. } => K::Unpack {
                alternative: *alternative,
            },
            T::ChannelNew { .. } => K::ChannelNew,
            T::Channel {
                operation,
                alternative,
                ..
            } => K::Channel {
                operation: *operation,
                alternative: *alternative,
            },
            T::PrepareTaskPacket { retire, .. } => K::PrepareTaskPacket { retire: *retire },
            T::InstallTaskPacket { .. } => K::InstallTaskPacket,
            T::RetainJoinedTaskPacket { .. } => K::RetainJoinedTaskPacket,
            // from_transition rejects this; only the complete InputResults
            // variant can carry the authentic selected-input dependencies.
            T::ImportResults { .. } => K::InputResults,
            T::MaterializeDeclaredControl { .. } => K::DeclaredControl,
        }
    }
    /// Shape is deliberately NOT original-to-actual namespace pairing authority.
    pub(crate) fn same_original_operation_shape(
        &self,
        other: &Self,
        budget: &mut o::CursorBudget,
    ) -> Result<bool, o::CursorError> {
        budget.charge_metadata(1, 0, 0)?;
        Ok(self.operation_kind() == other.operation_kind())
    }
}

#[derive(Debug)]
enum SelectedControlOperands {
    Owned(Vec<CpuSourceControlSelectedValue>),
    Shared(Rc<Vec<CpuSourceControlSelectedValue>>),
}
impl SelectedControlOperands {
    fn as_slice(&self) -> &[CpuSourceControlSelectedValue] {
        match self {
            Self::Owned(values) => values,
            Self::Shared(values) => values,
        }
    }
}
enum CapturedControlOperation {
    Owned(ActualTransition),
}
impl CapturedControlOperation {
    fn get(&self) -> &ActualTransition {
        match self {
            Self::Owned(operation) => operation,
        }
    }
}
pub(super) struct CpuSourceControlTransitionBefore {
    frame: o::CpuSymbolicSourceFrame,
    actual_job: usize,
    site: o::CpuSymbolicSourceSite,
    kind: Option<o::CpuSymbolicSemanticEventKind>,
    event: o::SourceEvent,
    namespace: control::ControlNamespace,
    action: Option<control::ControlActionSeal>,
    expected: CapturedControlOperation,
    operands: SelectedControlOperands,
    mark: o::CpuSymbolicSourceControlEventMark,
}
#[derive(Debug)]
pub(crate) struct CpuSourceControlPostState {
    identity: control::ControlIdentity,
    current: control::ControlCurrentSeal,
    pending_scope: Option<control::ControlScope>,
}
impl CpuSourceControlPostState {
    pub(crate) fn identity(&self) -> control::ControlIdentity {
        self.identity
    }
    pub(crate) fn current(&self) -> &control::ControlCurrentSeal {
        &self.current
    }
    pub(crate) fn pending_scope(&self) -> Option<control::ControlScope> {
        self.pending_scope
    }
}
/// No public constructor. Only an actual successful recorded pure operation,
/// under the pending original source helper, can create this kernel input.
#[derive(Debug)]
pub(crate) struct CpuSourceControlSuccessfulStep {
    frame: o::CpuSymbolicSourceFrame,
    site: o::CpuSymbolicSourceSite,
    kind: o::CpuSymbolicSemanticEventKind,
    event: o::SourceEvent,
    namespace_before: control::ControlNamespace,
    namespace_after: control::ControlNamespace,
    action_before: Option<control::ControlActionSeal>,
    operation: CpuSourceControlExecutedOperation,
    operands: SelectedControlOperands,
    results: SelectedControlOperands,
    post_states: Vec<CpuSourceControlPostState>,
    registered_dependency: CpuOriginalControlDependencyRef,
}
impl CpuSourceControlSuccessfulStep {
    pub(crate) fn frame(&self) -> &o::CpuSymbolicSourceFrame {
        &self.frame
    }
    pub(crate) fn site(&self) -> &o::CpuSymbolicSourceSite {
        &self.site
    }
    pub(crate) fn kind(&self) -> &o::CpuSymbolicSemanticEventKind {
        &self.kind
    }
    pub(crate) fn event(&self) -> o::SourceEvent {
        self.event
    }
    pub(crate) fn namespace_before(&self) -> control::ControlNamespace {
        self.namespace_before
    }
    pub(crate) fn namespace_after(&self) -> control::ControlNamespace {
        self.namespace_after
    }
    pub(crate) fn action_before(&self) -> Option<&control::ControlActionSeal> {
        self.action_before.as_ref()
    }
    pub(crate) fn operation(&self) -> &CpuSourceControlExecutedOperation {
        &self.operation
    }
    pub(crate) fn operands(&self) -> &[CpuSourceControlSelectedValue] {
        self.operands.as_slice()
    }
    pub(crate) fn results(&self) -> &[CpuSourceControlSelectedValue] {
        self.results.as_slice()
    }
    pub(crate) fn post_states(&self) -> &[CpuSourceControlPostState] {
        &self.post_states
    }
    pub(crate) fn registered_dependency(&self) -> &CpuOriginalControlDependencyRef {
        &self.registered_dependency
    }
}
fn operation_work(operation: &ActualTransition, span: Span) -> Result<usize, Diagnostic> {
    use control::ControlTransition as T;
    Ok(match operation {
        T::Spawn { worker, slots, .. } => {
            let mut work = worker_work(worker);
            for slot in slots {
                work = work
                    .saturating_add(slot.value.count())
                    .saturating_add(slot.guard.as_ref().map_or(0, Value::count))
                    .saturating_add(origin_work(&slot.origin, span)?);
                for origin in &slot.ancestors {
                    work = work.saturating_add(origin_work(origin, span)?);
                }
            }
            work
        }
        T::PrepareTaskPacket {
            results, controls, ..
        } => results
            .iter()
            .fold(controls.len().saturating_add(1), |n, value| {
                n.saturating_add(value.count())
            }),
        T::Channel { message, .. } => match message {
            Some(origin) => origin_work(origin, span)?,
            None => 1,
        },
        T::EnvelopeEqual { .. } => {
            return Err(error(
                "conditional envelope operation requires its real descriptor session",
                span,
            ));
        }
        T::ImportResults { .. } | T::MaterializeDeclaredControl { .. } => {
            return Err(error(
                "source control operation requires its complete original receipt",
                span,
            ));
        }
        T::BindInput { .. }
        | T::Access { .. }
        | T::Refine { .. }
        | T::Move { .. }
        | T::Borrow { .. }
        | T::Discard { .. }
        | T::ScopeEnter
        | T::ScopeExit { .. }
        | T::RetireJob { .. }
        | T::Join { .. }
        | T::Unpack { .. }
        | T::ChannelNew { .. }
        | T::RetainJoinedTaskPacket { .. }
        | T::InstallTaskPacket { .. } => 1,
    })
}
fn same_operation(left: &ActualTransition, right: &ActualTransition) -> bool {
    use control::ControlTransition as T;
    match (left, right) {
        (
            T::BindInput {
                input_ordinal: a,
                sort: x,
                mode: m,
            },
            T::BindInput {
                input_ordinal: b,
                sort: y,
                mode: n,
            },
        ) => a == b && x == y && m == n,
        (
            T::Access {
                input: a,
                exclusive: x,
            },
            T::Access {
                input: b,
                exclusive: y,
            },
        ) => a == b && x == y,
        (
            T::Refine {
                input: a,
                alternative: x,
            },
            T::Refine {
                input: b,
                alternative: y,
            },
        ) => a == b && x == y,
        (T::Move { input: a }, T::Move { input: b })
        | (T::Discard { input: a }, T::Discard { input: b })
        | (T::RetireJob { input: a }, T::RetireJob { input: b })
        | (T::Join { input: a }, T::Join { input: b }) => a == b,
        (T::Borrow { input: a, mode: x }, T::Borrow { input: b, mode: y }) => a == b && x == y,
        (T::ScopeEnter, T::ScopeEnter) => true,
        (T::ScopeExit { scope: a }, T::ScopeExit { scope: b }) => a == b,
        (
            T::Spawn {
                scope: a,
                worker: x,
                slots: p,
            },
            T::Spawn {
                scope: b,
                worker: y,
                slots: q,
            },
        ) => a == b && x == y && p == q,
        (
            T::Unpack {
                input: a,
                alternative: x,
            },
            T::Unpack {
                input: b,
                alternative: y,
            },
        ) => a == b && x == y,
        (
            T::ChannelNew {
                scope: a,
                payload: x,
            },
            T::ChannelNew {
                scope: b,
                payload: y,
            },
        ) => a == b && x == y,
        (
            T::Channel {
                input: a,
                operation: x,
                payload: p,
                message: m,
                alternative: i,
            },
            T::Channel {
                input: b,
                operation: y,
                payload: q,
                message: n,
                alternative: j,
            },
        ) => a == b && x == y && p == q && m == n && i == j,
        (
            T::RetainJoinedTaskPacket {
                job: a,
                scope: x,
                joined_output: p,
            },
            T::RetainJoinedTaskPacket {
                job: b,
                scope: y,
                joined_output: q,
            },
        ) => a == b && x == y && p == q,
        (
            T::PrepareTaskPacket {
                owner: a,
                results: x,
                controls: p,
                retire: m,
            },
            T::PrepareTaskPacket {
                owner: b,
                results: y,
                controls: q,
                retire: n,
            },
        ) => a == b && x == y && p == q && m == n,
        (T::InstallTaskPacket { owner: a }, T::InstallTaskPacket { owner: b }) => a == b,
        (
            T::EnvelopeEqual { .. }
            | T::ImportResults { .. }
            | T::MaterializeDeclaredControl { .. },
            _,
        ) => false,
        (T::BindInput { .. }, _)
        | (T::Access { .. }, _)
        | (T::Refine { .. }, _)
        | (T::Move { .. }, _)
        | (T::Borrow { .. }, _)
        | (T::Discard { .. }, _)
        | (T::ScopeEnter, _)
        | (T::ScopeExit { .. }, _)
        | (T::RetireJob { .. }, _)
        | (T::Spawn { .. }, _)
        | (T::Join { .. }, _)
        | (T::Unpack { .. }, _)
        | (T::ChannelNew { .. }, _)
        | (T::Channel { .. }, _)
        | (T::RetainJoinedTaskPacket { .. }, _)
        | (T::PrepareTaskPacket { .. }, _)
        | (T::InstallTaskPacket { .. }, _) => false,
    }
}
fn same_head(
    left: Option<&control::ControlActionSeal>,
    right: Option<&control::ControlActionSeal>,
) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => a.same_action(b),
        (None, None) => true,
        _ => false,
    }
}
impl Lower<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn cpu_begin_source_control_transition(
        &mut self,
        world: &World,
        actual_job: usize,
        site: &o::CpuSymbolicSourceSite,
        permit: Option<&CpuSymbolicSourceNodePermit>,
        kind: &o::CpuSymbolicSemanticEventKind,
        operation: &ActualTransition,
        operands: &[&Value],
        span: Span,
    ) -> Result<CpuSourceControlTransitionBefore, Diagnostic> {
        let (entries, bytes) = self
            .source_root_frame(world, span)?
            .copy_cost()
            .map_err(|fault| cursor_error(fault, span))?;
        self.budget
            .charge_metadata(entries, entries, bytes)
            .map_err(|fault| cursor_error(fault, span))?;
        let frame = self.source_root_frame(world, span)?.clone();
        if let Some(node) = site.node() {
            permit
                .ok_or_else(|| {
                    error(
                        "recorded source control lacks its original typed node permit",
                        span,
                    )
                })?
                .matches_original_node(node, &frame, &mut self.budget)
                .map_err(|fault| cursor_error(fault, span))?;
        }
        if !site.matches_source(frame.source_program()) {
            return Err(error(
                "recorded source control belongs to another original program",
                span,
            ));
        }
        let event = self.event(span)?;
        let mark = world
            .cursor
            .actual(span)?
            .begin_symbolic_cpu_source_control_event(&frame, site, kind, event, &mut self.budget)
            .map_err(|fault| cursor_error(fault, span))?;
        self.charge(operation_work(operation, span)?, span)?;
        let expected = operation.clone();
        let types =
            self.cpu_capture_original_joint_types_for_job(world, actual_job, operands, &[], span)?;
        let mut captured = Vec::new();
        self.reserve_nodes(&mut captured, operands.len(), operands.len(), span)?;
        for value in operands {
            captured.push(self.cpu_capture_selected_source_control_with_types(
                world, actual_job, value, &types, span,
            )?);
        }
        let (nodes, bytes) = site
            .copy_cost()
            .map_err(|fault| cursor_error(fault, span))?;
        self.budget
            .charge_metadata(nodes, nodes, bytes)
            .map_err(|fault| cursor_error(fault, span))?;
        Ok(CpuSourceControlTransitionBefore {
            frame,
            actual_job,
            site: site.clone(),
            kind: Some(kind.clone()),
            event,
            namespace: world.cpu.namespace(span)?,
            action: world.cpu.control_action_head().cloned(),
            expected: CapturedControlOperation::Owned(expected),
            operands: SelectedControlOperands::Owned(captured),
            mark,
        })
    }
    pub(super) fn cpu_commit_source_control_transition(
        &mut self,
        world: &mut World,
        mut before: CpuSourceControlTransitionBefore,
        actual: ActualReceipt,
        results: &[&Value],
        span: Span,
    ) -> Result<Rc<o::CpuSymbolicSourceControlEventReceipt>, Diagnostic> {
        let kind = before.kind.take().ok_or_else(|| {
            error(
                "delayed Queue control mark requires its real Queue receipt",
                span,
            )
        })?;
        world.cpu.authenticates_recorded(&actual, span)?;
        if self.source_root_frame(world, span)? != &before.frame
            || !same_head(world.cpu.control_action_head(), Some(actual.action()))
            || !same_head(actual.before_action(), before.action.as_ref())
            || !before.namespace.before(&actual)
            || !world.cpu.namespace(span)?.after(&actual)
        {
            return Err(error(
                "source control lost its exact actual invocation or chronological operation",
                span,
            ));
        }
        self.charge(
            operation_work(before.expected.get(), span)?
                .saturating_add(operation_work(actual.operation(), span)?),
            span,
        )?;
        if !same_operation(before.expected.get(), actual.operation()) {
            return Err(error(
                "source control executed a different actual command or ordered capture list",
                span,
            ));
        }
        let types = self.cpu_capture_original_joint_types_for_job(
            world,
            before.actual_job,
            results,
            &[],
            span,
        )?;
        let operation =
            CpuSourceControlExecutedOperation::from_transition(actual, Rc::clone(&types), span)?;
        operation.authenticates(&world.cpu, span)?;
        let mut captured = Vec::new();
        self.reserve_nodes(&mut captured, results.len(), results.len(), span)?;
        for value in results {
            captured.push(self.cpu_capture_selected_source_control_with_types(
                world,
                before.actual_job,
                value,
                &types,
                span,
            )?);
        }
        let mut post_states = Vec::new();
        for selected in before.operands.as_slice().iter().chain(&captured) {
            for role in selected.roles() {
                self.charge(post_states.len().saturating_add(1), span)?;
                if post_states
                    .iter()
                    .any(|old: &CpuSourceControlPostState| old.identity == role.identity())
                {
                    continue;
                }
                self.reserve_nodes(&mut post_states, 1, 1, span)?;
                post_states.push(CpuSourceControlPostState {
                    identity: role.identity(),
                    current: world
                        .cpu
                        .current_control_binding(role.identity(), span)?
                        .clone(),
                    pending_scope: world.cpu.pending_jobs.get(&role.identity()).copied(),
                });
            }
        }
        capture_executed_post_states(world, &operation, &mut post_states, &mut self.budget, span)?;
        let registration = self.cpu_prepare_registered_control_dependency(
            world,
            before.actual_job,
            &before.frame,
            &before.site,
            before.event,
            &operation,
            before.operands.as_slice(),
            &captured,
            &post_states,
            span,
        )?;
        let (nodes, bytes) = registration.reference().copy_cost();
        self.budget
            .charge_metadata(nodes, nodes, bytes)
            .map_err(|cause| cursor_error(cause, span))?;
        let step = CpuSourceControlSuccessfulStep {
            frame: before.frame,
            site: before.site,
            kind,
            event: before.event,
            namespace_before: before.namespace,
            namespace_after: world.cpu.namespace(span)?,
            action_before: before.action,
            operation,
            operands: before.operands,
            results: SelectedControlOperands::Owned(captured),
            post_states,
            registered_dependency: registration.reference().clone(),
        };
        let receipt = world
            .cursor
            .actual_mut(span)?
            .finish_symbolic_cpu_source_control_event(before.mark, step, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        self.cpu_publish_registered_control_dependency(registration, &receipt, span)?;
        world
            .cpu
            .source_type_history
            .stamped
            .record_successful_step(
                receipt.source_shared(),
                &mut self.solver,
                &mut self.budget,
                span,
            )?;
        self.cpu_bind_source_control_step_ports(world, receipt.source_shared(), span)?;
        Ok(receipt)
    }
}

#[derive(Clone, Debug)]
struct CpuSourceScopeRegionFact {
    // Actual source scope and its exact Region registration observed at the
    // successful receipt commit (Region is the source cursor's lexical region).
    scope: control::ControlScope,
    region: Region,
    parent_region: Region,
    parent_scope: Option<control::ControlScope>,
    // The executed operation that produced this scope (ScopeEnter only).
    origin: CpuSourceControlExecutedOperation,
}
impl PartialEq for CpuSourceScopeRegionFact {
    fn eq(&self, other: &Self) -> bool {
        self.scope == other.scope
            && self.region == other.region
            && self.parent_region == other.parent_region
            && self.parent_scope == other.parent_scope
            && self.origin.same_execution(&other.origin)
    }
}
impl Eq for CpuSourceScopeRegionFact {}

/// Opaque: only `record_scope_entered` issues entries, only from an executed
/// recorded ScopeEnter whose result scope and namespace advance are checked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CpuSymbolicSourceScopeRegionBindings {
    invocation: Option<Region>,
    facts: Vec<CpuSourceScopeRegionFact>,
}

impl CpuSymbolicSourceScopeRegionBindings {
    pub(super) fn entered_invocation(
        &mut self,
        world: &World,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let region = world.cpu.invocation_region.ok_or_else(|| {
            error(
                "scope region bindings lack the actual invocation region",
                span,
            )
        })?;
        if self.invocation.is_some_and(|old| old != region) || !self.facts.is_empty() {
            return Err(error(
                "scope region bindings rebound the actual invocation",
                span,
            ));
        }
        self.invocation = Some(region);
        Ok(())
    }

    /// Called by the source wrapper immediately after cpu_commit_source_control_transition
    /// for a ScopeEnter AND after the World registered world.cpu.regions[scope].
    pub(super) fn record_scope_entered(
        &mut self,
        world: &World,
        step: &CpuSourceControlSuccessfulStep,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let raw = step.operation().transition().ok_or_else(||
            error("scope region binding requires an actual ScopeEnter transition, not a capture import", span))?;
        let control::ControlTransition::ScopeEnter = raw.operation() else {
            return Err(error(
                "scope region binding requires an executed ScopeEnter receipt",
                span,
            ));
        };
        let control::ControlTransitionResult::Scope(scope) = raw.result() else {
            return Err(error(
                "executed ScopeEnter lost its actual scope result",
                span,
            ));
        };
        world.cpu.authenticates_recorded(raw, span)?;
        let parent_scope = match raw.equations() {
            [
                control::ControlEquation::ScopeEnter {
                    scope: actual,
                    parent,
                },
            ] if actual == scope => *parent,
            _ => {
                return Err(error(
                    "executed ScopeEnter equation changed its exact scope or parent",
                    span,
                ));
            }
        };
        let (region, parent_region) = *world
            .cpu
            .regions
            .get(scope)
            .ok_or_else(|| error("executed scope has no actual Region registration", span))?;
        budget
            .charge_metadata(
                self.facts.len().saturating_add(1),
                1,
                std::mem::size_of::<CpuSourceScopeRegionFact>(),
            )
            .map_err(|cause| cursor_error(cause, span))?;
        if self
            .facts
            .iter()
            .any(|fact| fact.scope == *scope || fact.region == region)
        {
            return Err(error(
                "scope region binding repeats an actual scope or Region",
                span,
            ));
        }
        let expected_parent_region = match parent_scope {
            Some(parent) => self
                .facts
                .iter()
                .find(|fact| fact.scope == parent)
                .map(|fact| fact.region)
                .ok_or_else(|| {
                    error(
                        "executed scope parent was not itself recorded in this invocation",
                        span,
                    )
                })?,
            None => self
                .invocation
                .ok_or_else(|| error("outermost scope lacks the actual invocation region", span))?,
        };
        if parent_region != expected_parent_region {
            return Err(error(
                "actual scope Region registration differs from its ScopeEnter parent",
                span,
            ));
        }
        self.facts
            .try_reserve(1)
            .map_err(|_| error("scope region binding reservation failed", span))?;
        self.facts.push(CpuSourceScopeRegionFact {
            scope: *scope,
            region,
            parent_region,
            parent_scope,
            origin: step.operation().clone(),
        });
        Ok(())
    }

    pub(super) fn count(&self) -> usize {
        self.facts.len().saturating_mul(4).saturating_add(1)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CpuSourceControlWholeValuePort {
    Control(usize),
    Data(usize),
    Record(usize),
}
struct CapturedControlPorts {
    controls: Rc<Vec<CpuSourceControlSelectedValue>>,
    data: Vec<CpuSymbolicSourceValueRecipe>,
    records: Vec<regions::CpuSymbolicNativeSourceCallValue>,
    types: Rc<regions::CpuOriginalJointTypes>,
    order: Vec<CpuSourceControlWholeValuePort>,
}
#[derive(Debug)]
pub(crate) struct CpuSourceControlWholePorts {
    before: Rc<CapturedControlPorts>,
    after: Rc<CapturedControlPorts>,
}
impl std::fmt::Debug for CapturedControlPorts {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CapturedControlPorts")
            .field("controls", &self.controls)
            .field("data", &self.data)
            .field("records", &self.records)
            .field("order", &self.order)
            .finish()
    }
}
impl CpuSourceControlWholePorts {
    pub(crate) fn before_records(&self) -> &[regions::CpuSymbolicNativeSourceCallValue] {
        &self.before.records
    }
    pub(crate) fn after_records(&self) -> &[regions::CpuSymbolicNativeSourceCallValue] {
        &self.after.records
    }
}

enum DeferredControlExpectation {
    Transition(ActualTransition),
    CaptureImport(control::InputCaptureOwner),
}
/// No Clone. Branching must use the metered fork of this actual pre-operation
/// observation, preserving the same immutable selected before facts and prefix.
pub(super) struct CpuDeferredSourceControlBefore {
    frame: o::CpuSymbolicSourceFrame,
    site: o::CpuSymbolicSourceSite,
    event: o::SourceEvent,
    actual_job: usize,
    permit: Option<Rc<CpuSymbolicSourceNodePermit>>,
    namespace: control::ControlNamespace,
    action: Option<control::ControlActionSeal>,
    expected: Rc<DeferredControlExpectation>,
    before: Rc<CapturedControlPorts>,
    mark: o::CpuSymbolicSourceControlEventMark,
}
impl Lower<'_> {
    fn cpu_capture_control_ports_for_job(
        &mut self,
        world: &World,
        actual_job: usize,
        values: &[&Value],
        span: Span,
    ) -> Result<Rc<CapturedControlPorts>, Diagnostic> {
        let mut controls = Vec::new();
        let mut data = Vec::new();
        let mut records = Vec::new();
        let types =
            self.cpu_capture_original_joint_types_for_job(world, actual_job, values, &[], span)?;
        let mut order = Vec::new();
        self.reserve_nodes(&mut order, values.len(), values.len(), span)?;
        for value in values {
            match &value.data {
                Data::Control(_) => {
                    let index = controls.len();
                    self.reserve_nodes(&mut controls, 1, 1, span)?;
                    controls.push(self.cpu_capture_selected_source_control_with_types(
                        world, actual_job, value, &types, span,
                    )?);
                    order.push(CpuSourceControlWholeValuePort::Control(index));
                }
                Data::Copy | Data::Leaf(_) => {
                    let index = data.len();
                    self.reserve_nodes(&mut data, 1, 1, span)?;
                    data.push(
                        self.cpu_capture_source_value_recipe_with_types(
                            world, value, &types, span,
                        )?,
                    );
                    order.push(CpuSourceControlWholeValuePort::Data(index));
                }
                Data::Record(_) => {
                    let index = records.len();
                    self.reserve_nodes(&mut records, 1, 1, span)?;
                    records.push(self.cpu_capture_native_source_call_value_with_types(
                        world, actual_job, value, &types, span,
                    )?);
                    order.push(CpuSourceControlWholeValuePort::Record(index));
                }
            }
        }
        self.budget
            .charge_metadata(
                2,
                2,
                std::mem::size_of::<CapturedControlPorts>()
                    .checked_add(std::mem::size_of::<Vec<CpuSourceControlSelectedValue>>())
                    .ok_or_else(|| error("deferred control selected ports bytes overflow", span))?,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        Ok(Rc::new(CapturedControlPorts {
            controls: Rc::new(controls),
            data,
            records,
            types,
            order,
        }))
    }
    #[allow(clippy::too_many_arguments)]
    fn cpu_begin_deferred_source_control_at(
        &mut self,
        world: &World,
        actual_job: usize,
        site: &o::CpuSymbolicSourceSite,
        permit: Option<&CpuSymbolicSourceNodePermit>,
        expected: DeferredControlExpectation,
        operands: &[&Value],
        span: Span,
    ) -> Result<CpuDeferredSourceControlBefore, Diagnostic> {
        // This is context authentication ONLY. The actual operation's original
        // AST/implicit-phase authorization happens after the real receipt exists.
        if self.cpu_whole_locate_job(world, site, permit, span)? != actual_job {
            return Err(error(
                "deferred source control changed its authenticated original Job",
                span,
            ));
        }
        let permit = match permit {
            Some(permit) => {
                let (nodes, bytes) = permit
                    .copy_cost()
                    .map_err(|cause| cursor_error(cause, span))?;
                self.budget
                    .charge_metadata(
                        nodes.saturating_add(1),
                        nodes.saturating_add(1),
                        bytes
                            .checked_add(std::mem::size_of::<CpuSymbolicSourceNodePermit>())
                            .ok_or_else(|| error("deferred permit bytes overflow", span))?,
                    )
                    .map_err(|cause| cursor_error(cause, span))?;
                Some(Rc::new(permit.clone()))
            }
            None => None,
        };
        let (nodes, bytes) = self
            .source_root_frame(world, span)?
            .copy_cost()
            .map_err(|cause| cursor_error(cause, span))?;
        self.budget
            .charge_metadata(nodes, nodes, bytes)
            .map_err(|cause| cursor_error(cause, span))?;
        let frame = self.source_root_frame(world, span)?.clone();
        let before = self.cpu_capture_control_ports_for_job(world, actual_job, operands, span)?;
        let event = self.event(span)?;
        let mark = world
            .cursor
            .actual(span)?
            .begin_symbolic_cpu_deferred_source_control_event(&frame, site, event, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        let (nodes, bytes) = site
            .copy_cost()
            .map_err(|cause| cursor_error(cause, span))?;
        self.budget
            .charge_metadata(
                nodes.saturating_add(1),
                nodes.saturating_add(1),
                bytes
                    .checked_add(std::mem::size_of::<DeferredControlExpectation>())
                    .ok_or_else(|| error("deferred control expectation bytes overflow", span))?,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        Ok(CpuDeferredSourceControlBefore {
            frame,
            site: site.clone(),
            event,
            actual_job,
            namespace: world.cpu.namespace(span)?,
            action: world.cpu.control_action_head().cloned(),
            expected: Rc::new(expected),
            before,
            permit,
            mark,
        })
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn cpu_begin_deferred_source_control_transition(
        &mut self,
        world: &World,
        actual_job: usize,
        site: &o::CpuSymbolicSourceSite,
        permit: Option<&CpuSymbolicSourceNodePermit>,
        operation: &ActualTransition,
        operands: &[&Value],
        span: Span,
    ) -> Result<CpuDeferredSourceControlBefore, Diagnostic> {
        if !matches!(
            operation,
            control::ControlTransition::Join { .. }
                | control::ControlTransition::Unpack { .. }
                | control::ControlTransition::PrepareTaskPacket { .. }
                | control::ControlTransition::InstallTaskPacket { .. }
                | control::ControlTransition::RetainJoinedTaskPacket { .. }
                | control::ControlTransition::Refine { .. }
        ) {
            return Err(error(
                "deferred transition adapter requires its actual task operation",
                span,
            ));
        }
        self.charge(operation_work(operation, span)?, span)?;
        self.cpu_begin_deferred_source_control_at(
            world,
            actual_job,
            site,
            permit,
            DeferredControlExpectation::Transition(operation.clone()),
            operands,
            span,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn cpu_begin_source_capture_import(
        &mut self,
        world: &World,
        actual_job: usize,
        site: &o::CpuSymbolicSourceSite,
        permit: Option<&CpuSymbolicSourceNodePermit>,
        owner: control::InputCaptureOwner,
        operands: &[&Value],
        span: Span,
    ) -> Result<CpuDeferredSourceControlBefore, Diagnostic> {
        self.cpu_begin_deferred_source_control_at(
            world,
            actual_job,
            site,
            permit,
            DeferredControlExpectation::CaptureImport(owner),
            operands,
            span,
        )
    }
    fn cpu_finish_deferred_source_control(
        &mut self,
        world: &mut World,
        before: CpuDeferredSourceControlBefore,
        receipt: CpuSourceControlReceiptOrigin,
        results: &[&Value],
        span: Span,
    ) -> Result<Rc<o::CpuSymbolicSourceControlEventReceipt>, Diagnostic> {
        // Match the exact command/custody/selection captured BEFORE execution,
        // not a caller-chosen semantic kind or a post-state fingerprint.
        match (&*before.expected, &receipt) {
            (
                DeferredControlExpectation::Transition(expected),
                CpuSourceControlReceiptOrigin::Transition(actual),
            ) => {
                self.charge(
                    operation_work(expected, span)?
                        .saturating_add(operation_work(actual.operation(), span)?),
                    span,
                )?;
                if !same_operation(expected, actual.operation()) {
                    return Err(error(
                        "deferred control executed a different actual task command",
                        span,
                    ));
                }
            }
            (
                DeferredControlExpectation::CaptureImport(expected),
                CpuSourceControlReceiptOrigin::CaptureImport(actual),
            ) => {
                if *expected != actual.owner() {
                    return Err(error(
                        "capture import changed its actual custody owner",
                        span,
                    ));
                }
            }
            _ => {
                return Err(error(
                    "deferred control receipt is from another operation family",
                    span,
                ));
            }
        }
        match &receipt {
            CpuSourceControlReceiptOrigin::Transition(actual) => {
                world.cpu.core.authenticates_recorded(actual, span)?
            }
            CpuSourceControlReceiptOrigin::CaptureImport(actual) => {
                world.cpu.core.authenticates_capture_import(actual, span)?
            }
            CpuSourceControlReceiptOrigin::InputResults(actual) => {
                world.cpu.core.authenticates_input_results(actual, span)?
            }
            CpuSourceControlReceiptOrigin::DeclaredControl(actual) => world
                .cpu
                .core
                .authenticates_declared_control(actual, span)?,
        }
        // No native data owner is issued by a pure input-result import. Only
        // caller-provided real results, after their actual Kernel bridge, enter
        // the selected immutable result adapter here.
        let after =
            self.cpu_capture_control_ports_for_job(world, before.actual_job, results, span)?;
        let types = Rc::clone(&after.types);
        let mut operation = match receipt {
            CpuSourceControlReceiptOrigin::Transition(actual) => {
                CpuSourceControlExecutedOperation::from_transition(actual, types, span)?
            }
            CpuSourceControlReceiptOrigin::CaptureImport(actual) => {
                CpuSourceControlExecutedOperation::from_capture_import(actual, types)
            }
            CpuSourceControlReceiptOrigin::InputResults(actual) => {
                CpuSourceControlExecutedOperation::from_input_results(actual, types)
            }
            CpuSourceControlReceiptOrigin::DeclaredControl(actual) => {
                CpuSourceControlExecutedOperation::from_declared_control(actual, types)
            }
        };
        operation.authenticates(&world.cpu, span)?;
        if self.source_root_frame(world, span)? != &before.frame
            || !same_head(world.cpu.control_action_head(), Some(operation.action()))
            || !same_head(operation.before_action(), before.action.as_ref())
            || operation
                .advance_namespace(before.namespace)
                .map_err(|cause| cursor_error(cause, span))?
                != world.cpu.namespace(span)?
            || !operation.after_namespace(world.cpu.namespace(span)?)
        {
            return Err(error(
                "deferred source control is not the latest actual operation of its original invocation",
                span,
            ));
        }
        let mut post_states = Vec::new();
        for selected in before.before.controls.iter().chain(after.controls.iter()) {
            for role in selected.roles() {
                self.charge(post_states.len().saturating_add(1), span)?;
                if post_states
                    .iter()
                    .any(|old: &CpuSourceControlPostState| old.identity == role.identity())
                {
                    continue;
                }
                self.reserve_nodes(&mut post_states, 1, 1, span)?;
                post_states.push(CpuSourceControlPostState {
                    identity: role.identity(),
                    current: world
                        .cpu
                        .current_control_binding(role.identity(), span)?
                        .clone(),
                    pending_scope: world.cpu.pending_jobs.get(&role.identity()).copied(),
                });
            }
        }
        capture_executed_post_states(world, &operation, &mut post_states, &mut self.budget, span)?;
        self.budget
            .charge_metadata(1, 1, std::mem::size_of::<CpuSourceControlWholePorts>())
            .map_err(|cause| cursor_error(cause, span))?;
        let ports = Rc::new(CpuSourceControlWholePorts {
            before: Rc::clone(&before.before),
            after: Rc::clone(&after),
        });
        operation.whole_ports = Some(Rc::clone(&ports));
        let kind = o::CpuSymbolicSemanticEventKind::DeferredControl {
            operation: operation.clone(),
        };
        if self.cpu_whole_authenticated_job(
            world,
            &before.site,
            before.permit.as_deref(),
            &kind,
            span,
        )? != before.actual_job
        {
            return Err(error(
                "actual deferred control changed its authorized original Job",
                span,
            ));
        }
        let registration = self.cpu_prepare_registered_control_dependency(
            world,
            before.actual_job,
            &before.frame,
            &before.site,
            before.event,
            &operation,
            &ports.before.controls,
            &ports.after.controls,
            &post_states,
            span,
        )?;
        let (nodes, bytes) = registration.reference().copy_cost();
        self.budget
            .charge_metadata(nodes, nodes, bytes)
            .map_err(|cause| cursor_error(cause, span))?;
        let step = CpuSourceControlSuccessfulStep {
            frame: before.frame,
            site: before.site,
            kind,
            event: before.event,
            namespace_before: before.namespace,
            namespace_after: world.cpu.namespace(span)?,
            action_before: before.action,
            operation,
            operands: SelectedControlOperands::Shared(Rc::clone(&ports.before.controls)),
            results: SelectedControlOperands::Shared(Rc::clone(&ports.after.controls)),
            post_states,
            registered_dependency: registration.reference().clone(),
        };
        let event = world
            .cursor
            .actual_mut(span)?
            .finish_symbolic_cpu_source_control_event(before.mark, step, &mut self.budget)
            .map_err(|cause| cursor_error(cause, span))?;
        self.cpu_publish_registered_control_dependency(registration, &event, span)?;
        world
            .cpu
            .source_type_history
            .stamped
            .record_successful_step(
                event.source_shared(),
                &mut self.solver,
                &mut self.budget,
                span,
            )?;
        self.cpu_bind_source_control_step_ports(world, event.source_shared(), span)?;
        Ok(event)
    }
    pub(super) fn cpu_commit_deferred_source_control_transition(
        &mut self,
        world: &mut World,
        before: CpuDeferredSourceControlBefore,
        actual: ActualReceipt,
        results: &[&Value],
        span: Span,
    ) -> Result<Rc<o::CpuSymbolicSourceControlEventReceipt>, Diagnostic> {
        self.cpu_finish_deferred_source_control(
            world,
            before,
            CpuSourceControlReceiptOrigin::Transition(actual),
            results,
            span,
        )
    }
    pub(super) fn cpu_commit_prepared_source_control_transition(
        &mut self,
        world: &mut World,
        before: CpuDeferredSourceControlBefore,
        packet: ActualPacket,
        results: &[&Value],
        span: Span,
    ) -> Result<PreparedTransitionCommit, Diagnostic> {
        let actual = packet.prepared().clone();
        let event = self
            .cpu_commit_deferred_source_control_transition(world, before, actual, results, span)?;
        Ok((packet, event))
    }
    pub(super) fn cpu_commit_source_capture_import(
        &mut self,
        world: &mut World,
        before: CpuDeferredSourceControlBefore,
        actual: ActualCaptureImport,
        results: &[&Value],
        span: Span,
    ) -> Result<Rc<o::CpuSymbolicSourceControlEventReceipt>, Diagnostic> {
        self.cpu_finish_deferred_source_control(
            world,
            before,
            CpuSourceControlReceiptOrigin::CaptureImport(actual),
            results,
            span,
        )
    }
}

// Every identity comes from the actual opaque receipt. This read-only walk does
// not execute a command and cannot issue either a receipt or a successful Step.
fn receipt_control_ids(
    receipt: &CpuSourceControlExecutedOperation,
    budget: &mut o::CursorBudget,
    span: Span,
    mut visit: impl FnMut(control::ControlIdentity, &mut o::CursorBudget) -> Result<(), Diagnostic>,
) -> Result<(), Diagnostic> {
    fn charge(budget: &mut o::CursorBudget, span: Span) -> Result<(), Diagnostic> {
        budget
            .charge_metadata(1, 0, 0)
            .map_err(|cause| cursor_error(cause, span))
    }
    fn origin(
        origin: &control::CaptureOrigin<SourceConditionalEnvelope>,
        budget: &mut o::CursorBudget,
        span: Span,
        visit: &mut impl FnMut(control::ControlIdentity, &mut o::CursorBudget) -> Result<(), Diagnostic>,
    ) -> Result<(), Diagnostic> {
        charge(budget, span)?;
        if let control::CaptureOrigin::Control { identity } = origin {
            visit(*identity, budget)?;
        }
        Ok(())
    }
    fn value(
        value_: &Value,
        depth: usize,
        budget: &mut o::CursorBudget,
        span: Span,
        visit: &mut impl FnMut(control::ControlIdentity, &mut o::CursorBudget) -> Result<(), Diagnostic>,
    ) -> Result<(), Diagnostic> {
        if depth >= 128 {
            return Err(error(
                "actual control receipt Value nesting exhausted",
                span,
            ));
        }
        charge(budget, span)?;
        match &value_.data {
            Data::Copy | Data::Leaf(_) => {}
            Data::Control(control) => {
                if let Some(identity) = control.identity {
                    visit(identity, budget)?;
                }
                if let Some(identity) = control.pending {
                    visit(identity, budget)?;
                }
            }
            Data::Record(fields) => {
                for field in fields {
                    value(field, depth + 1, budget, span, visit)?;
                }
            }
        }
        Ok(())
    }
    fn pack(
        pack: &PackValue,
        depth: usize,
        budget: &mut o::CursorBudget,
        span: Span,
        visit: &mut impl FnMut(control::ControlIdentity, &mut o::CursorBudget) -> Result<(), Diagnostic>,
    ) -> Result<(), Diagnostic> {
        if depth >= 128 {
            return Err(error(
                "actual control receipt packet nesting exhausted",
                span,
            ));
        }
        charge(budget, span)?;
        match pack {
            control::PendingControlPack::Input { .. }
            | control::PendingControlPack::Retired { .. } => {}
            #[cfg(test)]
            control::PendingControlPack::Conditional { .. } => {}
            control::PendingControlPack::Captured {
                slots, controls, ..
            } => {
                for slot in slots {
                    origin(&slot.origin, budget, span, visit)?;
                    for ancestor in &slot.ancestors {
                        origin(ancestor, budget, span, visit)?;
                    }
                    value(&slot.value, depth + 1, budget, span, visit)?;
                    if let Some(guard) = &slot.guard {
                        value(guard, depth + 1, budget, span, visit)?;
                    }
                }
                for (identity, saved) in controls {
                    visit(*identity, budget)?;
                    packet(&saved.packet, depth + 1, budget, span, visit)?;
                }
            }
            control::PendingControlPack::Completed {
                results, controls, ..
            } => {
                for result in results {
                    value(result, depth + 1, budget, span, visit)?;
                }
                for (_, identity, saved) in controls {
                    visit(*identity, budget)?;
                    packet(&saved.packet, depth + 1, budget, span, visit)?;
                }
            }
        }
        Ok(())
    }
    fn packet(
        packet_: &control::ControlPacket<Ty, UniversalWorker, Value, SourceConditionalEnvelope>,
        depth: usize,
        budget: &mut o::CursorBudget,
        span: Span,
        visit: &mut impl FnMut(control::ControlIdentity, &mut o::CursorBudget) -> Result<(), Diagnostic>,
    ) -> Result<(), Diagnostic> {
        charge(budget, span)?;
        match packet_ {
            control::ControlPacket::Task(value) => pack(value, depth, budget, span, visit)?,
            control::ControlPacket::Send { message, .. } => origin(message, budget, span, visit)?,
            control::ControlPacket::Endpoint { .. }
            | control::ControlPacket::Receive { .. }
            | control::ControlPacket::Error => {}
        }
        Ok(())
    }
    fn result(
        result_: &control::JointControlResult<Ty, SourceConditionalEnvelope>,
        budget: &mut o::CursorBudget,
        span: Span,
        visit: &mut impl FnMut(control::ControlIdentity, &mut o::CursorBudget) -> Result<(), Diagnostic>,
    ) -> Result<(), Diagnostic> {
        charge(budget, span)?;
        match result_ {
            control::JointControlResult::Control { identity, .. } => visit(*identity, budget)?,
            control::JointControlResult::Recovered { origin: actual, .. } => {
                origin(actual, budget, span, visit)?
            }
            control::JointControlResult::Data { .. }
            | control::JointControlResult::Borrowed { .. } => {}
            #[cfg(test)]
            control::JointControlResult::DeclaredControl { .. } => {}
        }
        Ok(())
    }
    type PackValue =
        control::PendingControlPack<Ty, UniversalWorker, Value, SourceConditionalEnvelope>;
    fn owner(owner_: control::InputCaptureOwner) -> control::ControlIdentity {
        match owner_ {
            control::InputCaptureOwner::Live(identity) => identity,
            control::InputCaptureOwner::Pending { job, .. } => job,
        }
    }
    for equation in receipt.equations() {
        charge(budget, span)?;
        match equation {
            control::ControlEquation::ScopeEnter { .. }
            | control::ControlEquation::ScopeExit { .. }
            | control::ControlEquation::EnvelopeEqual { .. } => {}
            control::ControlEquation::RetireJob { input, .. }
            | control::ControlEquation::Input {
                identity: input, ..
            } => visit(*input, budget)?,
            control::ControlEquation::Move { input, output }
            | control::ControlEquation::Borrow { input, output, .. } => {
                visit(*input, budget)?;
                visit(*output, budget)?;
            }
            control::ControlEquation::Spawn {
                output,
                pack: actual,
                ..
            } => {
                visit(*output, budget)?;
                pack(actual, 0, budget, span, &mut visit)?;
            }
            control::ControlEquation::Join {
                input,
                output,
                pack: actual,
                ..
            } => {
                visit(*input, budget)?;
                visit(*output, budget)?;
                pack(actual, 0, budget, span, &mut visit)?;
            }
            control::ControlEquation::ImportCaptures {
                owner: actual,
                results,
                ..
            } => {
                visit(owner(*actual), budget)?;
                for actual in results {
                    result(actual, budget, span, &mut visit)?;
                }
            }
            control::ControlEquation::TaskPacket {
                owner: actual,
                before,
                after,
            } => {
                visit(owner(*actual), budget)?;
                pack(before, 0, budget, span, &mut visit)?;
                pack(after, 0, budget, span, &mut visit)?;
            }
            control::ControlEquation::Unpack { input, results, .. } => {
                visit(*input, budget)?;
                for actual in results {
                    result(actual, budget, span, &mut visit)?;
                }
            }
            control::ControlEquation::Drop {
                input,
                packet: actual,
                ..
            } => {
                visit(*input, budget)?;
                packet(actual, 0, budget, span, &mut visit)?;
            }
            control::ControlEquation::Channel { input, outputs, .. } => {
                if let Some(identity) = input {
                    visit(*identity, budget)?;
                }
                for (identity, actual) in outputs {
                    visit(*identity, budget)?;
                    packet(&actual.packet, 0, budget, span, &mut visit)?;
                }
            }
            #[cfg(test)]
            control::ControlEquation::ImportResults {
                input,
                original_input,
                ..
            } => {
                visit(*input, budget)?;
                visit(*original_input, budget)?;
            }
            #[cfg(test)]
            control::ControlEquation::MaterializeDeclaredControl { output, entry, .. } => {
                visit(*output, budget)?;
                packet(&entry.packet, 0, budget, span, &mut visit)?;
            }
        }
    }
    if let Some(actual) = receipt.transition() {
        match actual.result() {
            control::ControlTransitionResult::Identity(identity) => visit(*identity, budget)?,
            control::ControlTransitionResult::Identities(identities) => {
                for identity in identities {
                    visit(*identity, budget)?;
                }
            }
            control::ControlTransitionResult::Unpacked(results) => {
                for actual in results {
                    result(actual, budget, span, &mut visit)?;
                }
            }
            control::ControlTransitionResult::Unit | control::ControlTransitionResult::Scope(_) => {
            }
        }
    }
    Ok(())
}
fn capture_executed_post_states(
    world: &World,
    actual: &CpuSourceControlExecutedOperation,
    post_states: &mut Vec<CpuSourceControlPostState>,
    budget: &mut o::CursorBudget,
    span: Span,
) -> Result<(), Diagnostic> {
    receipt_control_ids(actual, budget, span, |identity, budget| {
        budget
            .charge_metadata(post_states.len().saturating_add(1), 0, 0)
            .map_err(|cause| cursor_error(cause, span))?;
        if post_states.iter().any(|old| old.identity == identity) {
            return Ok(());
        }
        let current = world.cpu.current_control_binding(identity, span)?.clone();
        budget
            .charge_metadata(1, 1, std::mem::size_of::<CpuSourceControlPostState>())
            .map_err(|cause| cursor_error(cause, span))?;
        post_states.try_reserve(1).map_err(|_| {
            error(
                "actual control post-state observation reservation failed",
                span,
            )
        })?;
        post_states.push(CpuSourceControlPostState {
            identity,
            current,
            pending_scope: world.cpu.pending_jobs.get(&identity).copied(),
        });
        Ok(())
    })
}

impl CpuSourceControlExecutedOperation {
    pub(crate) fn cpu_alpha_in(
        &self,
        types: &regions::CpuOriginalJointTypes,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        self.types.require_same_original_job(types, io)?;
        match &self.receipt {
            CpuSourceControlReceiptOrigin::Transition(receipt) => {
                types.cpu_alpha_executed_control(receipt, io)
            }
            CpuSourceControlReceiptOrigin::CaptureImport(receipt) => {
                types.cpu_alpha_executed_capture_import(receipt, io)
            }
            CpuSourceControlReceiptOrigin::InputResults(receipt) => {
                types.cpu_alpha_executed_input_results(receipt, io)
            }
            CpuSourceControlReceiptOrigin::DeclaredControl(receipt) => {
                types.cpu_alpha_executed_declared_control(receipt, io)
            }
        }?;
        match &self.whole_ports {
            Some(ports) => ports.cpu_alpha_in(types, io),
            None => io.record("NoCapturedWholePortSequence", |_| Ok(())),
        }
    }
}

impl CpuSourceControlWholePorts {
    fn cpu_alpha_in(
        &self,
        types: &regions::CpuOriginalJointTypes,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        fn ports(
            ports: &CapturedControlPorts,
            types: &regions::CpuOriginalJointTypes,
            io: &mut o::CpuWholeCallAlphaIo<'_>,
        ) -> Result<(), o::CursorError> {
            io.record("ordered-whole-ports", |io| {
                for port in &ports.order {
                    io.cpu_borrowed_exact(
                        port,
                        1,
                        std::mem::size_of::<CpuSourceControlWholeValuePort>(),
                    )?;
                    match port {
                        CpuSourceControlWholeValuePort::Control(index) => {
                            ports
                                .controls
                                .get(*index)
                                .ok_or_else(|| o::CursorError {
                                    code: "O107",
                                    message: "selected control port lost its captured Value".into(),
                                })?
                                .cpu_alpha_selected(types, io)?;
                        }
                        CpuSourceControlWholeValuePort::Data(index) => {
                            ports
                                .data
                                .get(*index)
                                .ok_or_else(|| o::CursorError {
                                    code: "O107",
                                    message: "selected data port lost its whole immutable recipe"
                                        .into(),
                                })?
                                .cpu_alpha(io)?;
                        }
                        CpuSourceControlWholeValuePort::Record(index) => {
                            ports
                                .records
                                .get(*index)
                                .ok_or_else(|| o::CursorError {
                                    code: "O107",
                                    message:
                                        "selected record port lost its whole immutable transport"
                                            .into(),
                                })?
                                .cpu_alpha_semantics(types, io)?;
                        }
                    }
                }
                Ok(())
            })
        }
        io.record("actual-whole-control-helper-ports", |io| {
            io.record("before", |io| ports(&self.before, types, io))?;
            io.record("after", |io| ports(&self.after, types, io))
        })
    }
}
impl CpuSourceControlSelectedValue {
    pub(in crate::check::shared_templates) fn cpu_alpha_selected(
        &self,
        types: &regions::CpuOriginalJointTypes,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("ActualSelectedControlValue", |io| {
            types.cpu_alpha_control_value(self.value(), io)?;
            types.cpu_alpha_binding(self.original_type(), io)?;
            io.record("CompleteSelectedRoles", |io| {
                for role in self.roles() {
                    io.record("SelectedControlRole", |io| {
                        types.cpu_alpha_control_identity(role.identity(), io)?;
                        types.cpu_alpha_binding(role.original_type(), io)?;
                        match role.entry() {
                            Some(entry) => io.record("Entry", |io| {
                                types.cpu_alpha_selected_control_entry(
                                    entry,
                                    self.conditional_origins(),
                                    io,
                                )
                            })?,
                            None => io.record("NoEntry", |_| Ok(()))?,
                        }
                        match role.parent() {
                            Some((parent, mode)) => io.record("Parent", |io| {
                                types.cpu_alpha_control_identity(parent, io)?;
                                io.cpu_borrowed_exact(
                                    &mode,
                                    1,
                                    std::mem::size_of::<ParameterMode>(),
                                )
                            })?,
                            None => io.record("NoParent", |_| Ok(()))?,
                        }
                        io.borrowed_field("hidden", &role.hidden())?;
                        match role.pending_scope() {
                            Some(scope) => io.record("PendingScope", |io| {
                                types.cpu_alpha_control_scope(scope, io)
                            })?,
                            None => io.record("NoPendingScope", |_| Ok(()))?,
                        }
                        match role.retained() {
                            Some(pack) => io.record("Retained", |io| {
                                types.cpu_alpha_selected_control_pack(
                                    pack,
                                    self.conditional_origins(),
                                    io,
                                )
                            })?,
                            None => io.record("NoRetained", |_| Ok(()))?,
                        }
                        // Resolve every reachable conditional declaration from
                        // THIS captured shell; never atomize its Rc or unrelated
                        // namespace history. Known replay remains live proof.
                        match role.known_exit() {
                            Some(exit) => io.record("KnownExit", |io| {
                                types.cpu_alpha_known_control_exit(
                                    exit,
                                    self.conditional_origins(),
                                    io,
                                )
                            })?,
                            None => io.record("NoKnownExit", |_| Ok(()))?,
                        }
                        io.record("ExactSelectedPayloads", |io| {
                            for fact in role.payloads() {
                                io.record("SelectedPayload", |io| {
                                    io.record("Path", |io| {
                                        for step in fact.path() {
                                            io.cpu_borrowed_exact(
                                                step,
                                                1,
                                                std::mem::size_of::<CpuSourceControlPayloadStep>(),
                                            )?;
                                        }
                                        Ok(())
                                    })?;
                                    match fact.value() {
                                        CpuSourceControlPayload::Data(recipe) => {
                                            recipe.cpu_alpha(io)
                                        }
                                        CpuSourceControlPayload::Control {
                                            value,
                                            current: _,
                                            original_type,
                                        } => {
                                            types.cpu_alpha_control_value(value, io)?;
                                            types.cpu_alpha_binding(original_type, io)
                                        }
                                        CpuSourceControlPayload::SavedControl {
                                            identity,
                                            current: _,
                                            original_type,
                                        } => {
                                            types.cpu_alpha_control_identity(*identity, io)?;
                                            types.cpu_alpha_binding(original_type, io)
                                        }
                                        CpuSourceControlPayload::MixedRecord(record) => {
                                            record.cpu_alpha_semantics(types, io)
                                        }
                                    }
                                })?;
                            }
                            Ok(())
                        })
                    })?;
                }
                Ok(())
            })
        })
    }
}

pub(super) struct CpuOriginalControlDependencyObservation<'a> {
    pub(super) frame: &'a o::CpuSymbolicSourceFrame,
    pub(super) site: &'a o::CpuSymbolicSourceSite,
    pub(super) operation: &'a CpuSourceControlExecutedOperation,
    pub(super) operands: &'a [CpuSourceControlSelectedValue],
    pub(super) results: &'a [CpuSourceControlSelectedValue],
    pub(super) post_states: &'a [CpuSourceControlPostState],
    pub(super) types: &'a regions::CpuOriginalJointTypes,
}
impl o::CpuWholeCallAlpha for CpuOriginalControlDependencyObservation<'_> {
    fn cpu_alpha(&mut self, io: &mut o::CpuWholeCallAlphaIo<'_>) -> Result<(), o::CursorError> {
        let types = self.types;
        io.record("ActualOriginalControlPureFacts", |io| {
            io.borrowed_field("actual-source-frame", self.frame)?;
            io.borrowed_field("actual-source-site", self.site)?;
            self.operation.cpu_alpha_in(types, io)?;
            io.record("ActualSelectedOperands", |io| {
                for selected in self.operands {
                    selected.cpu_alpha_selected(types, io)?;
                }
                Ok(())
            })?;
            io.record("ActualSelectedResults", |io| {
                for selected in self.results {
                    selected.cpu_alpha_selected(types, io)?;
                }
                Ok(())
            })?;
            io.record("ActualPostStateRoles", |io| {
                for post in self.post_states {
                    io.record("PostStateRole", |io| {
                        types.cpu_alpha_control_identity(post.identity(), io)?;
                        match post.pending_scope() {
                            Some(scope) => io.record("PendingScope", |io| {
                                types.cpu_alpha_control_scope(scope, io)
                            }),
                            None => io.record("NoPendingScope", |_| Ok(())),
                        }
                    })?;
                }
                Ok(())
            })
        })
    }
}
