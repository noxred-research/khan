// Canonical regions::source_control_type_history child.
// Live genuine issuers stay outside pure row keys. No type is reverse-derived
// from target Ty equality; source types are actual per-occurrence imports.
use super::super::source_control_bindings;
use super::source_control_sort_ports as cpu_source_control_sort_ports;
use super::*;
fn source_type_history_fault(message: &str) -> o::CursorError {
    o::CursorError {
        code: "O107",
        message: message.into(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CpuPortableControlLane {
    Relation,
    ControlStep(usize),
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::check::shared_templates) struct CpuSourceControlTypeHistory {
    pub(in crate::check::shared_templates) stamped: CpuStampedControlTypes,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CpuSourceControlSelectedPhase {
    Operand,
    Result,
    PostState,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::check::shared_templates) enum CpuStampedControlTypeKind {
    Control,
    Data,
}
#[derive(Clone, Debug)]
pub(in crate::check::shared_templates) enum CpuStampedControlTypeIssuer {
    Step(std::rc::Rc<source_control_bindings::CpuSourceControlSuccessfulStep>),
    Input(std::rc::Rc<cpu_source_control_sort_ports::CpuSourceControlInputSortSeed>),
}
#[derive(Clone, Debug)]
pub(in crate::check::shared_templates) struct CpuStampedControlTypeObservation {
    pub(in crate::check::shared_templates) issuer: CpuStampedControlTypeIssuer,
    pub(in crate::check::shared_templates) phase: CpuSourceControlSelectedPhase,
    pub(in crate::check::shared_templates) selected_ordinal: usize,
    pub(in crate::check::shared_templates) payload_path:
        Vec<source_control_bindings::CpuSourceControlPayloadStep>,
    pub(in crate::check::shared_templates) identity: ControlIdentity,
    pub(in crate::check::shared_templates) current: control::ControlCurrentSeal,
    pub(in crate::check::shared_templates) kind: CpuStampedControlTypeKind,
    pub(in crate::check::shared_templates) original: std::rc::Rc<o::CpuSymbolicBottomTypeBinding>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::check::shared_templates) struct CpuStampedControlTypePort {
    pub(in crate::check::shared_templates) lane: CpuPortableControlLane,
    pub(in crate::check::shared_templates) path: Vec<control::ControlMapSite>,
    pub(in crate::check::shared_templates) observation: usize,
    pub(in crate::check::shared_templates) original: std::rc::Rc<o::CpuSymbolicBottomTypeBinding>,
}
#[derive(Clone, Debug, Default)]
pub(in crate::check::shared_templates) struct CpuStampedControlTypes {
    pub(in crate::check::shared_templates) observations: Vec<CpuStampedControlTypeObservation>,
    pub(in crate::check::shared_templates) ports: Vec<CpuStampedControlTypePort>,
    steps: Vec<std::rc::Rc<source_control_bindings::CpuSourceControlSuccessfulStep>>,
}
impl PartialEq for CpuStampedControlTypes {
    fn eq(&self, other: &Self) -> bool {
        self.observations.len() == other.observations.len()
            && self.ports == other.ports
            && self.steps.len() == other.steps.len()
            && self
                .steps
                .iter()
                .zip(&other.steps)
                .all(|(left, right)| std::rc::Rc::ptr_eq(left, right))
            && self
                .observations
                .iter()
                .zip(&other.observations)
                .all(|(left, right)| {
                    let issuer = match (&left.issuer, &right.issuer) {
                        (
                            CpuStampedControlTypeIssuer::Step(a),
                            CpuStampedControlTypeIssuer::Step(b),
                        ) => std::rc::Rc::ptr_eq(a, b),
                        (
                            CpuStampedControlTypeIssuer::Input(a),
                            CpuStampedControlTypeIssuer::Input(b),
                        ) => std::rc::Rc::ptr_eq(a, b),
                        _ => false,
                    };
                    issuer
                        && left.phase == right.phase
                        && left.selected_ordinal == right.selected_ordinal
                        && left.payload_path == right.payload_path
                        && left.identity == right.identity
                        && left.current.same_current(&right.current)
                        && left.kind == right.kind
                        && left.original == right.original
                })
    }
}
impl Eq for CpuStampedControlTypes {}
impl CpuStampedControlTypes {
    pub(in crate::check::shared_templates) fn original_for_binding(
        &self,
        identity: ControlIdentity,
        current: &control::ControlCurrentSeal,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<&std::rc::Rc<o::CpuSymbolicBottomTypeBinding>, Diagnostic> {
        for observation in self.observations.iter().rev() {
            budget
                .charge_metadata(1, 0, 0)
                .map_err(|cause| cursor_error(cause, span))?;
            if observation.kind == CpuStampedControlTypeKind::Control
                && observation.identity == identity
                && observation
                    .current
                    .binding()
                    .same_binding(current.binding())
            {
                return Ok(&observation.original);
            }
        }
        Err(error(
            "control binding lacks its previously authenticated original type occurrence",
            span,
        ))
    }
    pub(in crate::check::shared_templates) fn record_input_seed(
        &mut self,
        seed: &std::rc::Rc<cpu_source_control_sort_ports::CpuSourceControlInputSortSeed>,
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let control::ControlTransition::BindInput {
            input_ordinal,
            sort,
            ..
        } = seed.receipt().operation()
        else {
            return Err(error(
                "initial control sort seed lacks its actual BindInput transaction",
                span,
            ));
        };
        if *input_ordinal != seed.input_ordinal()
            || !matches!(seed.receipt().result(), control::ControlTransitionResult::Identity(identity) if *identity == seed.identity())
            || !matches!(seed.refinement().operation(), control::ControlTransition::Refine { input, .. } if *input == seed.identity())
            || !seed
                .refinement()
                .action()
                .follows(Some(seed.receipt().action()))
        {
            return Err(error(
                "initial control sort seed changed its actual bound/refined input acquisition",
                span,
            ));
        }
        let original = seed.original_type();
        solver.frozen_bottom_type_binding(
            std::sync::Arc::clone(original.rows()),
            *original.original(),
            original.projection(),
            *sort,
            budget,
            span,
        )?;
        for observation in &self.observations {
            budget
                .charge_metadata(1, 0, 0)
                .map_err(|cause| cursor_error(cause, span))?;
            if observation.identity == seed.identity()
                && observation.current.same_current(seed.current())
            {
                if matches!(&observation.issuer, CpuStampedControlTypeIssuer::Input(prior) if std::rc::Rc::ptr_eq(prior, seed))
                {
                    return Ok(());
                }
                return Err(error(
                    "initial control sort seed repeats a different actual input issuer",
                    span,
                ));
            }
        }
        budget
            .charge_metadata(
                1,
                1,
                std::mem::size_of::<CpuStampedControlTypeObservation>(),
            )
            .map_err(|cause| cursor_error(cause, span))?;
        self.observations
            .try_reserve(1)
            .map_err(|_| error("input sort observation reservation failed", span))?;
        self.observations.push(CpuStampedControlTypeObservation {
            issuer: CpuStampedControlTypeIssuer::Input(std::rc::Rc::clone(seed)),
            // This is the result of the actual input-binding transaction, not a
            // fabricated SuccessfulStep. Step-only bind_port cannot select it.
            phase: CpuSourceControlSelectedPhase::Result,
            selected_ordinal: seed.input_ordinal(),
            payload_path: Vec::new(),
            identity: seed.identity(),
            current: seed.current().clone(),
            kind: CpuStampedControlTypeKind::Control,
            original: std::rc::Rc::clone(original),
        });
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    pub(in crate::check::shared_templates) fn retain(
        &mut self,
        step: &std::rc::Rc<source_control_bindings::CpuSourceControlSuccessfulStep>,
        phase: CpuSourceControlSelectedPhase,
        selected_ordinal: usize,
        path: &[source_control_bindings::CpuSourceControlPayloadStep],
        identity: ControlIdentity,
        current: &control::ControlCurrentSeal,
        original: &std::rc::Rc<o::CpuSymbolicBottomTypeBinding>,
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<usize, Diagnostic> {
        solver.validate_frozen_bottom_binding(original, span)?;
        let work = path
            .len()
            .checked_add(original.projection().len())
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| error("stamped original control type metadata overflow", span))?;
        budget
            .charge_metadata(
                work,
                work,
                path.len()
                    .checked_mul(std::mem::size_of::<
                        source_control_bindings::CpuSourceControlPayloadStep,
                    >())
                    .and_then(|n| {
                        n.checked_add(std::mem::size_of::<CpuStampedControlTypeObservation>())
                    })
                    .ok_or_else(|| error("stamped original control type bytes overflow", span))?,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        let mut payload_path = Vec::new();
        payload_path
            .try_reserve_exact(path.len())
            .map_err(|_| error("stamped control payload path reservation failed", span))?;
        payload_path.extend_from_slice(path);
        self.observations
            .try_reserve(1)
            .map_err(|_| error("stamped control type observation reservation failed", span))?;
        let ordinal = self.observations.len();
        self.observations.push(CpuStampedControlTypeObservation {
            issuer: CpuStampedControlTypeIssuer::Step(std::rc::Rc::clone(step)),
            phase,
            selected_ordinal,
            payload_path,
            identity,
            current: current.clone(),
            original: std::rc::Rc::clone(original),
            kind: CpuStampedControlTypeKind::Control,
        });
        Ok(ordinal)
    }
    pub(in crate::check::shared_templates) fn record_successful_step(
        &mut self,
        step: &std::rc::Rc<source_control_bindings::CpuSourceControlSuccessfulStep>,
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self
            .steps
            .last()
            .is_some_and(|last| std::rc::Rc::ptr_eq(last, step))
        {
            return Err(error(
                "original control successful step was recorded twice",
                span,
            ));
        }
        if self.steps.last().is_some_and(|last| {
            last.operation().action().ordinal() >= step.operation().action().ordinal()
        }) {
            return Err(error(
                "original control type history is not actual successful action chronology",
                span,
            ));
        }
        budget
            .charge_metadata(
                1,
                1,
                std::mem::size_of::<
                    std::rc::Rc<source_control_bindings::CpuSourceControlSuccessfulStep>,
                >(),
            )
            .map_err(|cause| cursor_error(cause, span))?;
        self.steps
            .try_reserve(1)
            .map_err(|_| error("original control step history reservation failed", span))?;
        self.steps.push(std::rc::Rc::clone(step));
        for (phase, values) in [
            (CpuSourceControlSelectedPhase::Operand, step.operands()),
            (CpuSourceControlSelectedPhase::Result, step.results()),
        ] {
            for (ordinal, value) in values.iter().enumerate() {
                self.record_selected_observations(
                    step,
                    phase,
                    ordinal,
                    &[],
                    value,
                    solver,
                    budget,
                    span,
                    0,
                )?;
            }
        }
        for (ordinal, post) in step.post_states().iter().enumerate() {
            budget
                .charge_metadata(self.observations.len(), 0, 0)
                .map_err(|cause| cursor_error(cause, span))?;
            let original = self.observations.iter().rev().find(|observation| {
                observation.kind == CpuStampedControlTypeKind::Control
                    && observation.identity == post.identity()
                    && observation
                        .current
                        .binding()
                        .same_binding(post.current().binding())
            });
            if let Some(original) =
                original.map(|observation| std::rc::Rc::clone(&observation.original))
            {
                self.retain(
                    step,
                    CpuSourceControlSelectedPhase::PostState,
                    ordinal,
                    &[],
                    post.identity(),
                    post.current(),
                    &original,
                    solver,
                    budget,
                    span,
                )?;
            }
        }
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn record_selected_observations(
        &mut self,
        step: &std::rc::Rc<source_control_bindings::CpuSourceControlSuccessfulStep>,
        phase: CpuSourceControlSelectedPhase,
        ordinal: usize,
        prefix: &[source_control_bindings::CpuSourceControlPayloadStep],
        value: &source_control_bindings::CpuSourceControlSelectedValue,
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
        depth: usize,
    ) -> Result<(), Diagnostic> {
        use source_control_bindings::{
            CpuSourceControlPayload as P, CpuSourceControlPayloadStep as Path,
        };
        if depth >= 128 {
            return Err(error(
                "selected whole control observation depth exhausted",
                span,
            ));
        }
        for role in value.roles() {
            // Every role owns its ORIGINAL checked type occurrence at capture:
            // an Outcome's type never becomes its pending Job's type.
            let original = role.original_type();
            if let Some(entry) = role.entry() {
                solver.frozen_bottom_type_binding(
                    std::sync::Arc::clone(original.rows()),
                    *original.original(),
                    original.projection(),
                    entry.sort,
                    budget,
                    span,
                )?;
            }
            if value.value().identity == Some(role.identity()) {
                solver.require_same_frozen_bottom_type(value.original_type(), original, span)?;
            }
            self.retain(
                step,
                phase,
                ordinal,
                prefix,
                role.identity(),
                role.current(),
                original,
                solver,
                budget,
                span,
            )?;
            for payload in role.payloads() {
                let len = prefix
                    .len()
                    .checked_add(payload.path().len())
                    .ok_or_else(|| error("selected payload original path overflow", span))?;
                if len > 256 {
                    return Err(error(
                        "selected payload original path depth exhausted",
                        span,
                    ));
                }
                let mut path = [Path::Capture(0); 256];
                path[..prefix.len()].copy_from_slice(prefix);
                path[prefix.len()..len].copy_from_slice(payload.path());
                let path = &path[..len];
                match payload.value() {
                    P::Control {
                        value,
                        current,
                        original_type,
                        ..
                    } => {
                        let identity = value.identity.ok_or_else(|| {
                            error("actual nested control lost its acquisition identity", span)
                        })?;
                        self.retain(
                            step,
                            phase,
                            ordinal,
                            path,
                            identity,
                            current,
                            original_type,
                            solver,
                            budget,
                            span,
                        )?;
                    }
                    P::SavedControl {
                        identity,
                        current,
                        original_type,
                        ..
                    } => {
                        self.retain(
                            step,
                            phase,
                            ordinal,
                            path,
                            *identity,
                            current,
                            original_type,
                            solver,
                            budget,
                            span,
                        )?;
                    }
                    P::Data(recipe) => {
                        let original = recipe.metadata().original_type.as_ref().ok_or_else(||
                            error("actual selected packet data lost its original typed occurrence", span))?;
                        let index = self.retain(
                            step,
                            phase,
                            ordinal,
                            path,
                            role.identity(),
                            role.current(),
                            original,
                            solver,
                            budget,
                            span,
                        )?;
                        self.observations[index].kind = CpuStampedControlTypeKind::Data;
                    }
                    P::MixedRecord(record) => {
                        let original = record.metadata().original_type().ok_or_else(|| {
                            error(
                                "actual mixed record lost its whole original typed occurrence",
                                span,
                            )
                        })?;
                        let index = self.retain(
                            step,
                            phase,
                            ordinal,
                            path,
                            role.identity(),
                            role.current(),
                            original,
                            solver,
                            budget,
                            span,
                        )?;
                        self.observations[index].kind = CpuStampedControlTypeKind::Data;
                        record
                            .visit_observations(budget, |fields, observed, budget| {
                                if let Some(CpuSymbolicNativeSourceCallValueKind::Control(
                                    selected,
                                )) = observed
                                {
                                    let count =
                                        path.len().checked_add(fields.len()).ok_or_else(|| {
                                            source_type_history_fault(
                                                "mixed record original path overflow",
                                            )
                                        })?;
                                    if count > 256 {
                                        return Err(source_type_history_fault(
                                            "mixed record original path depth exhausted",
                                        ));
                                    }
                                    let mut selected_path = [Path::Capture(0); 256];
                                    selected_path[..path.len()].copy_from_slice(path);
                                    for (target, field) in
                                        selected_path[path.len()..count].iter_mut().zip(fields)
                                    {
                                        *target = Path::RecordField(*field);
                                    }
                                    self.record_selected_observations(
                                        step,
                                        phase,
                                        ordinal,
                                        &selected_path[..count],
                                        selected,
                                        solver,
                                        budget,
                                        span,
                                        depth + 1,
                                    )
                                    .map_err(|cause| {
                                        o::CursorError {
                                            code: cause.code,
                                            message: cause.message,
                                        }
                                    })?;
                                }
                                Ok(())
                            })
                            .map_err(|cause| cursor_error(cause, span))?;
                    }
                }
            }
        }
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    pub(in crate::check::shared_templates) fn bind_observation_port(
        &mut self,
        observation: usize,
        lane: CpuPortableControlLane,
        path: &[control::ControlMapSite],
        projection: &[crate::infer::CpuFrozenTypeProjection],
        actual: Ty,
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let original = &self.observations[observation].original;
        let depth = original
            .projection()
            .len()
            .checked_add(projection.len())
            .ok_or_else(|| error("stamped control type projection depth overflow", span))?;
        if depth > 256 {
            return Err(error(
                "stamped control type projection depth exhausted",
                span,
            ));
        }
        budget
            .charge_metadata(
                depth.saturating_add(path.len()).saturating_add(1),
                depth.saturating_add(path.len()).saturating_add(1),
                depth
                    .checked_mul(std::mem::size_of::<crate::infer::CpuFrozenTypeProjection>())
                    .and_then(|n| {
                        n.checked_add(
                            path.len()
                                .checked_mul(std::mem::size_of::<control::ControlMapSite>())?,
                        )
                    })
                    .and_then(|n| n.checked_add(std::mem::size_of::<CpuStampedControlTypePort>()))
                    .ok_or_else(|| error("stamped control type port bytes overflow", span))?,
            )
            .map_err(|cause| cursor_error(cause, span))?;
        let mut full_projection = Vec::new();
        full_projection
            .try_reserve_exact(depth)
            .map_err(|_| error("stamped control type projection reservation failed", span))?;
        full_projection.extend_from_slice(original.projection());
        full_projection.extend_from_slice(projection);
        // This is the actual canonical original-header projection checker. It
        // does not manufacture a Value, scalar domain, storage owner or sort.
        let binding = solver.frozen_bottom_type_binding(
            std::sync::Arc::clone(original.rows()),
            *original.original(),
            &full_projection,
            actual,
            budget,
            span,
        )?;
        for prior in &self.ports {
            budget
                .charge_metadata(
                    prior
                        .path
                        .len()
                        .saturating_add(path.len())
                        .saturating_add(1),
                    0,
                    0,
                )
                .map_err(|cause| cursor_error(cause, span))?;
            if prior.lane == lane && prior.path == path {
                if prior.observation == observation && *prior.original == binding {
                    return Ok(());
                }
                return Err(error(
                    "control type port changed its exact original successful-step occurrence",
                    span,
                ));
            }
        }
        let mut stored_path = Vec::new();
        stored_path
            .try_reserve_exact(path.len())
            .map_err(|_| error("stamped control type mapper path reservation failed", span))?;
        stored_path.extend_from_slice(path);
        self.ports
            .try_reserve(1)
            .map_err(|_| error("stamped control type port reservation failed", span))?;
        self.ports.push(CpuStampedControlTypePort {
            lane,
            path: stored_path,
            observation,
            original: std::rc::Rc::new(binding),
        });
        Ok(())
    }
    // Boundary producer calls this WHILE it has the genuine current seal.
    // This selects a previously recorded CONTROL occurrence, never a data
    // payload merely carried by the same owner and never a target sort lookup.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::check::shared_templates) fn bind_current_control_port(
        &mut self,
        lane: CpuPortableControlLane,
        path: &[control::ControlMapSite],
        identity: ControlIdentity,
        current: &control::ControlCurrentSeal,
        projection: &[crate::infer::CpuFrozenTypeProjection],
        actual: Ty,
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let mut selected = None;
        for (index, observation) in self.observations.iter().enumerate().rev() {
            budget
                .charge_metadata(1, 0, 0)
                .map_err(|cause| cursor_error(cause, span))?;
            if observation.kind == CpuStampedControlTypeKind::Control
                && observation.identity == identity
                && observation.current.same_current(current)
            {
                selected = Some(index);
                break;
            }
        }
        let observation = selected.ok_or_else(|| {
            error(
                "current control port lacks its actual previously observed original acquisition",
                span,
            )
        })?;
        self.bind_observation_port(
            observation,
            lane,
            path,
            projection,
            actual,
            solver,
            budget,
            span,
        )
    }
}
