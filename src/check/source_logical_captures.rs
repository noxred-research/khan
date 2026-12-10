//! Joint capture identities for actual logical roots, including zero-leaf values.
use super::*;

impl ControlRelationState {
    pub(super) fn register_logical_capture(
        &mut self,
        binding: &o::CpuProducerInstance,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<u64, Diagnostic> {
        budget
            .charge_metadata(self.logical_captures.len().saturating_add(1), 0, 0)
            .map_err(|cause| cursor_error(cause, span))?;
        if let Some(index) = self
            .logical_captures
            .iter()
            .position(|actual| actual == binding)
        {
            return u64::try_from(index)
                .map_err(|_| error("logical capture registry index overflow", span));
        }
        if self.logical_captures.len() >= 4096 {
            return Err(error("logical capture registry bound exhausted", span));
        }
        budget
            .charge_metadata(1, 1, std::mem::size_of::<o::CpuProducerInstance>())
            .map_err(|cause| cursor_error(cause, span))?;
        self.logical_captures
            .try_reserve(1)
            .map_err(|_| error("logical capture registry reservation failed", span))?;
        let index = u64::try_from(self.logical_captures.len())
            .map_err(|_| error("logical capture registry index overflow", span))?;
        self.logical_captures.push(binding.clone());
        Ok(index)
    }

    fn exact_logical_capture_scope(
        &self,
        region: Region,
        span: Span,
    ) -> Result<Option<ControlScope>, Diagnostic> {
        if self.invocation_region == Some(region) {
            return Ok(None);
        }
        let mut result: Option<Option<ControlScope>> = None;
        for scope in &self.core.scopes {
            let (actual, enclosing) = self.regions.get(scope).ok_or_else(|| {
                error(
                    "active logical capture scope lacks its real region registration",
                    span,
                )
            })?;
            let candidate = if *actual == region {
                Some(Some(*scope))
            } else if *enclosing == region {
                let mut births = self
                    .core
                    .equations
                    .iter()
                    .filter_map(|equation| match equation {
                        control::ControlEquation::ScopeEnter {
                            scope: actual,
                            parent,
                        } if actual == scope => Some(*parent),
                        _ => None,
                    });
                let parent = births.next().ok_or_else(|| {
                    error(
                        "scope region registration lacks its actual ScopeEnter producer",
                        span,
                    )
                })?;
                if births.next().is_some()
                    || parent.is_some_and(|parent| !self.core.scopes.contains(&parent))
                {
                    return Err(error(
                        "scope region registration changed its unique active enclosing scope",
                        span,
                    ));
                }
                Some(parent)
            } else {
                None
            };
            if let Some(candidate) = candidate {
                if result.is_some_and(|previous| previous != candidate) {
                    return Err(error(
                        "logical capture region has conflicting actual scope registrations",
                        span,
                    ));
                }
                result = Some(candidate);
            }
        }
        result.ok_or_else(|| {
            error(
                "logical capture region has no exact invocation or scope registration",
                span,
            )
        })
    }
}

impl Lower<'_> {
    pub(super) fn logical_capture_birth(
        &mut self,
        world: &World,
        root: &o::CpuSymbolicValueRoot,
        span: Span,
    ) -> Result<Option<ControlScope>, Diagnostic> {
        self.charge(
            world
                .cpu_retirements
                .len()
                .saturating_add(world.cpu.core.scopes.len())
                .saturating_mul(world.cpu.core.event_count().saturating_add(1)),
            span,
        )?;
        let mut roles = world
            .cpu_retirements
            .iter()
            .filter_map(|retirement| match retirement {
                WorkerRetirement::Aggregate {
                    root: actual,
                    region,
                } if actual.binding() == root.binding() => Some(*region),
                _ => None,
            });
        if let Some(region) = roles.next() {
            if roles.next().is_some() || region != root.binding_context().region() {
                return Err(error(
                    "logical capture binding changed its unique requested retirement region",
                    span,
                ));
            }
            return world.cpu.exact_logical_capture_scope(region, span);
        }
        match root.input() {
            o::CpuSymbolicProducerInput::Entry {
                coordinate:
                    o::CpuSymbolicEntryCoordinate::Input { .. }
                    | o::CpuSymbolicEntryCoordinate::Inherited(_),
                ..
            } => Ok(None),
            _ => Err(error(
                "logical capture has neither original enclosing entry nor actual aggregate retirement",
                span,
            )),
        }
    }
}

impl WorkerBoundaryFreezer {
    pub(super) fn seed_logical_captures(
        &mut self,
        world: &World,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<(), Diagnostic> {
        for (index, instance) in world.cpu.logical_captures.iter().enumerate() {
            budget
                .charge_metadata(
                    self.logical_bindings
                        .len()
                        .saturating_mul(2)
                        .saturating_add(self.control.logical_keys().len())
                        .saturating_add(1),
                    0,
                    0,
                )
                .map_err(|cause| cursor_error(cause, span))?;
            if !self
                .logical_bindings
                .iter()
                .any(|actual| actual == instance)
            {
                budget
                    .charge_metadata(1, 1, std::mem::size_of::<o::CpuProducerInstance>())
                    .map_err(|cause| cursor_error(cause, span))?;
            }
            let frozen = source_logical_binding(&mut self.logical_bindings, instance)?;
            let actual = u64::try_from(index)
                .map_err(|_| error("logical capture registry index overflow", span))?;
            if !self.control.logical_keys().contains_key(&actual) {
                budget
                    .charge_metadata(1, 1, 64)
                    .map_err(|cause| cursor_error(cause, span))?;
            }
            self.control.bind_logical(actual, frozen, span)?;
        }
        Ok(())
    }
}
