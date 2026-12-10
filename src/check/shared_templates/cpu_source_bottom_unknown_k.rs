use super::*;

/// The unknown scope/lifetime environment of ONE declared Conditional K. Copy,
/// but unforgeable: fields are private, only `issue_conditional_k` constructs it,
/// and every use re-authenticates `arena` and the registry entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct SourceConditionalEnvelope {
    arena: usize,
    ordinal: usize,
}
impl SourceConditionalEnvelope {
    pub(crate) fn ordinal(self) -> usize {
        self.ordinal
    }
    pub(super) fn arena(self) -> usize {
        self.arena
    }
}

/// Sealed original authority for a declared Conditional K: the exact missing
/// BEFORE-row binder of the exact original node and the worker derived from its
/// solved header. Immutable after issuance.
pub(super) struct SourceDeclaredEnvelope {
    pub(super) token: SourceConditionalEnvelope,
    pub(super) missing: o::CpuSymbolicBottomMissingControl,
    pub(super) worker: UniversalWorker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SourceBottomPopulated {
    pub(super) term: o::CpuSymbolicBottomTerm,
    pub(super) logical: Option<o::CpuSymbolicBottomLogicalRoot>,
    pub(super) mode: ParameterMode,
}

impl SourceBottomControl {
    pub(super) fn arena_id(&self) -> usize {
        self.unknown_namespace
    }

    pub(crate) fn unknown_copy_cost(&self) -> usize {
        self.declared
            .len()
            .saturating_add(self.declared_nested.len())
            .saturating_add(self.populated.len())
    }
}

#[derive(Clone)]
pub(crate) struct SourceConditionalOrigins {
    entries: std::rc::Rc<BTreeMap<SourceConditionalEnvelope, std::rc::Rc<SourceDeclaredEnvelope>>>,
}
impl SourceBottomControl {
    pub(crate) fn freeze_conditional_origins(
        &self,
        budget: &mut o::CursorBudget,
    ) -> Result<SourceConditionalOrigins, o::CursorError> {
        let count = self.declared.len();
        let bytes = count
            .checked_mul(
                std::mem::size_of::<(
                    SourceConditionalEnvelope,
                    std::rc::Rc<SourceDeclaredEnvelope>,
                )>()
                .saturating_add(96),
            )
            .and_then(|n| n.checked_add(std::mem::size_of::<SourceConditionalOrigins>()))
            .ok_or_else(|| {
                source_bottom_error("O300", "conditional origin freeze size overflow")
            })?;
        budget.charge_metadata(count.saturating_add(1), count.saturating_add(1), bytes)?;
        let mut entries = BTreeMap::new();
        for (ordinal, declared) in &self.declared {
            if declared.token.ordinal != *ordinal || declared.token.arena != self.arena_id() {
                return Err(source_bottom_error(
                    "O107",
                    "conditional origin registry changed its original issued token",
                ));
            }
            entries.insert(declared.token, std::rc::Rc::clone(declared));
        }
        Ok(SourceConditionalOrigins {
            entries: std::rc::Rc::new(entries),
        })
    }
}
impl SourceConditionalOrigins {
    pub(crate) fn cpu_alpha_envelope(
        &self,
        envelope: SourceConditionalEnvelope,
        types: &regions::CpuOriginalJointTypes,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        // Meter the lookup; raw token ordinals are lookup keys ONLY.
        io.charge(self.entries.len().saturating_add(1), 0, 0)?;
        let declared = self
            .entries
            .get(&envelope)
            .filter(|entry| entry.token == envelope)
            .ok_or_else(|| {
                source_bottom_error(
                    "O107",
                    "source alpha conditional token has no original authenticated receipt",
                )
            })?;
        declared.missing.cpu_alpha_missing_control(types, io)
    }
    pub(crate) fn cpu_alpha_all(
        &self,
        types: &regions::CpuOriginalJointTypes,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.unordered("OriginalConditionalEnvelopeOrigins", |io| {
            for entry in self.entries.values() {
                // Each includes its SAME nonce symbol and original type binding.
                entry.missing.cpu_alpha_missing_control(types, io)?;
            }
            Ok(())
        })
    }
}

impl std::fmt::Debug for SourceConditionalOrigins {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("SourceConditionalOrigins")
            .field("issued", &self.entries.len())
            .finish()
    }
}
impl PartialEq for SourceConditionalOrigins {
    fn eq(&self, other: &Self) -> bool {
        // Tokens and receipt nonces are nominal originating symbols, not alpha
        // keys. Frozen semantic comparisons still use 6F54's same-Io emitter.
        self.entries.len() == other.entries.len()
            && self.entries.iter().all(|(token, entry)| {
                other
                    .entries
                    .get(token)
                    .is_some_and(|other| entry.missing.same_slot(&other.missing))
            })
    }
}
impl Eq for SourceConditionalOrigins {}
impl SourceConditionalOrigins {
    pub(super) fn empty(budget: &mut o::CursorBudget) -> Result<Self, o::CursorError> {
        budget.charge_metadata(
            1,
            1,
            std::mem::size_of::<
                BTreeMap<SourceConditionalEnvelope, std::rc::Rc<SourceDeclaredEnvelope>>,
            >() + 2 * std::mem::size_of::<usize>(),
        )?;
        Ok(Self {
            entries: std::rc::Rc::new(BTreeMap::new()),
        })
    }
    pub(crate) fn source_count(&self) -> usize {
        self.entries.len().saturating_add(1)
    }
}

impl Lower<'_> {
    // Capture while World and arena are restored. Reading C's persistent declared
    // metadata does NOT inspect its parked `current` graph and needs no cloned
    // semantic state. Descriptor boundary6474 builds data and source under the
    // same restored session/key; that contract applies to this getter too.
    pub(in crate::check::shared_templates) fn cpu_bottom_conditional_origins(
        &mut self,
        world: &World,
        span: Span,
    ) -> Result<SourceConditionalOrigins, Diagnostic> {
        match world.cpu_bottom.as_ref() {
            Some(key) => {
                let arena = self.cpu_bottom_arena.as_ref().ok_or_else(|| {
                    error(
                        "conditional origin capture lost its restored descriptor arena",
                        span,
                    )
                })?;
                let session = arena
                    .session(key)
                    .map_err(|cause| cursor_error(cause, span))?;
                session
                    .control()
                    .freeze_conditional_origins(&mut self.budget)
                    .map_err(|cause| cursor_error(cause, span))
            }
            None => SourceConditionalOrigins::empty(&mut self.budget)
                .map_err(|cause| cursor_error(cause, span)),
        }
    }
}
pub(in crate::check::shared_templates) enum SourceConditionalTypeRoot<'a> {
    Binding(&'a crate::infer::CpuSymbolicBottomTypeBinding),
    Worker(&'a UniversalWorker),
}
impl SourceConditionalOrigins {
    pub(in crate::check::shared_templates) fn visit_types<E>(
        &self,
        mut visitor: impl FnMut(SourceConditionalTypeRoot<'_>) -> Result<(), E>,
    ) -> Result<(), E> {
        for entry in self.entries.values() {
            visitor(SourceConditionalTypeRoot::Binding(entry.missing.binding()))?;
            visitor(SourceConditionalTypeRoot::Worker(&entry.worker))?;
        }
        Ok(())
    }
}

impl SourceConditionalOrigins {
    pub(crate) fn require_original_token(
        &self,
        token: SourceConditionalEnvelope,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        budget.charge_metadata(self.entries.len().saturating_add(1), 0, 0)?;
        if self
            .entries
            .get(&token)
            .is_some_and(|entry| entry.token == token)
        {
            Ok(())
        } else {
            Err(source_bottom_error(
                "O107",
                "recorded control token is absent from its exact boundary origin registry",
            ))
        }
    }
}
