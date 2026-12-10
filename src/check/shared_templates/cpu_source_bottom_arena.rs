use super::*;

pub(super) enum CpuSourceWorldCursor {
    Actual(Box<o::ResourceCursor>),
    // Only a genuine completed actual-terminal receipt supplies this Rc.
    Original(std::rc::Rc<o::ResourceCursor>),
    // Immutable entered/checkpoint prefix, not an actual stopped-exit claim.
    Prefix(std::rc::Rc<o::ResourceCursor>),
}

impl CpuSourceWorldCursor {
    pub(super) fn actual(&self, span: Span) -> Result<&o::ResourceCursor, Diagnostic> {
        match self {
            Self::Actual(cursor) => Ok(cursor),
            Self::Original(_) | Self::Prefix(_) => Err(error(
                "descriptor source operation requires its real ownership session",
                span,
            )),
        }
    }

    pub(super) fn actual_mut(&mut self, span: Span) -> Result<&mut o::ResourceCursor, Diagnostic> {
        match self {
            Self::Actual(cursor) => Ok(cursor),
            Self::Original(_) | Self::Prefix(_) => Err(error(
                "descriptor source operation cannot mutate an actual prefix cursor",
                span,
            )),
        }
    }

    pub(super) fn fork(&self, budget: &mut o::CursorBudget) -> Result<Self, o::CursorError> {
        match self {
            Self::Actual(cursor) => Ok(Self::Actual(Box::new(cursor.fork(budget)?))),
            Self::Original(cursor) => {
                budget.charge_metadata(1, 0, 0)?;
                Ok(Self::Original(std::rc::Rc::clone(cursor)))
            }
            Self::Prefix(cursor) => {
                budget.charge_metadata(1, 0, 0)?;
                Ok(Self::Prefix(std::rc::Rc::clone(cursor)))
            }
        }
    }
}

impl<'source> Lower<'source> {
    pub(super) fn cpu_bottom_fork_key(
        &mut self,
        world: &World,
        span: Span,
    ) -> Result<Option<o::CpuSymbolicBottomWorldKey>, Diagnostic> {
        let Some(key) = world.cpu_bottom.as_ref() else {
            return Ok(None);
        };
        let arena = self
            .cpu_bottom_arena
            .as_mut()
            .ok_or_else(|| error("descriptor world lacks its original source arena", span))?;
        arena
            .fork(key, SourceBottomControl::copy_cost, &mut self.budget)
            .map(Some)
            .map_err(|cause| cursor_error(cause, span))
    }

    pub(super) fn cpu_bottom_logical_references(
        &mut self,
        world: &World,
        span: Span,
    ) -> Result<
        Vec<(
            o::CpuSymbolicBottomLogicalRoot,
            o::CpuSymbolicBottomLogicalReference,
        )>,
        Diagnostic,
    > {
        let Some(key) = world.cpu_bottom.as_ref() else {
            return Ok(Vec::new());
        };
        let arena = self.cpu_bottom_arena.as_ref().ok_or_else(|| {
            error(
                "source logical reference census lacks its descriptor arena",
                span,
            )
        })?;
        arena
            .session(key)
            .map_err(|cause| cursor_error(cause, span))?
            .logical()
            .logical_references(&mut self.budget)
            .map_err(|cause| cursor_error(cause, span))
    }

    pub(super) fn cpu_bottom_type_bindings(
        &mut self,
        world: &World,
        span: Span,
    ) -> Result<Vec<std::rc::Rc<crate::infer::CpuSymbolicBottomTypeBinding>>, Diagnostic> {
        let Some(key) = world.cpu_bottom.as_ref() else {
            return Ok(Vec::new());
        };
        let arena = self
            .cpu_bottom_arena
            .as_ref()
            .ok_or_else(|| error("source type census lacks its descriptor arena", span))?;
        arena
            .session(key)
            .map_err(|cause| cursor_error(cause, span))?
            .type_bindings(&mut self.budget)
            .map_err(|cause| cursor_error(cause, span))
    }

    pub(super) fn cpu_bottom_sort_roots(
        &mut self,
        world: &World,
        span: Span,
    ) -> Result<Vec<Ty>, Diagnostic> {
        let Some(key) = world.cpu_bottom.as_ref() else {
            return Ok(Vec::new());
        };
        let arena = self
            .cpu_bottom_arena
            .as_ref()
            .ok_or_else(|| error("source sort census lacks its descriptor arena", span))?;
        arena
            .session(key)
            .map_err(|cause| cursor_error(cause, span))?
            .sort_roots(&mut self.budget)
            .map_err(|cause| cursor_error(cause, span))
    }
}
