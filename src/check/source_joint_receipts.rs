//! Read-only receipt semantics in the exact immutable joint namespace.
use super::*;
#[path = "source_joint_selected_metadata.rs"]
mod source_joint_selected_metadata;

fn source_receipt_error(code: &'static str, message: &str) -> o::CursorError {
    o::CursorError {
        code,
        message: message.into(),
    }
}
fn source_receipt_diagnostic(cause: Diagnostic) -> o::CursorError {
    o::CursorError {
        code: cause.code,
        message: cause.message,
    }
}

struct CpuOriginalRecordedControlMap<'a> {
    keys: &'a WorkerBoundaryFreezer,
    envelopes: &'a SourceConditionalOrigins,
    budget: &'a mut o::CursorBudget,
    span: Span,
    depth: usize,
}
use control::ControlGraphMap as _;
impl CpuOriginalRecordedControlMap<'_> {
    fn lookup<K: Ord + Copy, V: Copy>(
        budget: &mut o::CursorBudget,
        map: &BTreeMap<K, V>,
        key: K,
        span: Span,
    ) -> Result<V, Diagnostic> {
        budget
            .charge_metadata(map.len().saturating_add(1), 0, 0)
            .map_err(|cause| cursor_error(cause, span))?;
        map.get(&key).copied().ok_or_else(|| {
            error(
                "recorded control label is absent from its exact source boundary freezer",
                span,
            )
        })
    }
}
impl control::ControlGraphMap<Ty, UniversalWorker, Value, SourceConditionalEnvelope>
    for CpuOriginalRecordedControlMap<'_>
{
    type Sort = Ty;
    type Worker = UniversalWorker;
    type Data = FrozenSourceData;
    type Envelope = SourceConditionalEnvelope;
    fn debit(&mut self, work: usize) -> Result<(), Diagnostic> {
        // The existing mapper charges all path/vector copies with debit(work).
        // Overcharge a fixed-size metadata unit rather than performing an
        // uncharged allocation while mapping nested ancestor/projection vectors.
        let bytes = work
            .checked_mul(256)
            .ok_or_else(|| error("recorded control mapping metadata overflow", self.span))?;
        self.budget
            .charge_metadata(work, work, bytes)
            .map_err(|cause| cursor_error(cause, self.span))
    }
    fn push_site(&mut self, _site: control::ControlMapSite) -> Result<(), Diagnostic> {
        self.debit(1)?;
        self.depth = self
            .depth
            .checked_add(1)
            .filter(|depth| *depth <= 256)
            .ok_or_else(|| error("recorded control mapping site depth exhausted", self.span))?;
        Ok(())
    }
    fn pop_site(&mut self) -> Result<(), Diagnostic> {
        self.debit(1)?;
        self.depth = self.depth.checked_sub(1).ok_or_else(|| {
            error(
                "recorded control mapping site stack is unbalanced",
                self.span,
            )
        })?;
        Ok(())
    }
    fn sort(&mut self, value: &Ty) -> Result<Ty, Diagnostic> {
        self.debit(1)?;
        Ok(*value)
    }
    fn worker(&mut self, value: &UniversalWorker) -> Result<UniversalWorker, Diagnostic> {
        let mut work = value
            .parameters
            .len()
            .checked_add(value.inputs.len())
            .and_then(|n| n.checked_add(value.outputs.len()))
            .and_then(|n| n.checked_add(value.modes.len()))
            .and_then(|n| n.checked_add(value.relations.len()))
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| error("recorded worker clone count overflow", self.span))?;
        for relation in value.relations.iter().flatten() {
            work = work
                .checked_add(relation.path.len())
                .ok_or_else(|| error("recorded worker loan paths overflow", self.span))?;
        }
        self.debit(work)?;
        Ok(value.clone())
    }
    fn data(&mut self, value: &Value) -> Result<FrozenSourceData, Diagnostic> {
        super::super::source_joint_types::cpu_freeze_source_value_readonly(
            value,
            self.keys,
            self.budget,
            self.span,
        )
    }
    fn envelope(
        &mut self,
        value: &SourceConditionalEnvelope,
    ) -> Result<SourceConditionalEnvelope, Diagnostic> {
        self.envelopes
            .require_original_token(*value, self.budget)
            .map_err(|cause| cursor_error(cause, self.span))?;
        Ok(*value)
    }
    fn identity(&mut self, value: ControlIdentity) -> Result<ControlIdentity, Diagnostic> {
        Self::lookup(
            self.budget,
            self.keys.control.identity_keys(),
            value,
            self.span,
        )
    }
    fn scope(&mut self, value: ControlScope) -> Result<ControlScope, Diagnostic> {
        Self::lookup(
            self.budget,
            self.keys.control.scope_keys(),
            value,
            self.span,
        )
    }
    fn channel(
        &mut self,
        value: control::ControlChannelIdentity,
    ) -> Result<control::ControlChannelIdentity, Diagnostic> {
        Self::lookup(
            self.budget,
            self.keys.control.channel_keys(),
            value,
            self.span,
        )
    }
    fn local_capture(
        &mut self,
        value: &control::LocalCaptureIdentity,
    ) -> Result<control::LocalCaptureIdentity, Diagnostic> {
        let mut mapped = None;
        for (actual, frozen) in self.keys.control.local_keys() {
            self.budget
                .charge_metadata(1, 0, 0)
                .map_err(|cause| cursor_error(cause, self.span))?;
            if actual == value && mapped.replace(*frozen).is_some() {
                return Err(error(
                    "recorded local capture has ambiguous actual source freezer coordinates",
                    self.span,
                ));
            }
        }
        mapped.ok_or_else(|| {
            error(
                "recorded local capture is absent from its exact source boundary freezer",
                self.span,
            )
        })
    }
}
impl CpuOriginalJointTypes {
    pub(in crate::check::shared_templates) fn cpu_alpha_executed_control(
        &self,
        receipt: &control::ControlTransitionReceipt<
            Ty,
            UniversalWorker,
            Value,
            SourceConditionalEnvelope,
        >,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let (operation, result, equations) = io.with_cursor_budget(|budget| {
            let mut map = CpuOriginalRecordedControlMap {
                keys: self.source_keys(),
                envelopes: self.conditional_origins(),
                budget,
                span: Span::default(),
                depth: 0,
            };
            let operation = receipt
                .operation()
                .try_map(&mut map)
                .map_err(source_receipt_diagnostic)?;
            let result = receipt
                .result()
                .try_map::<UniversalWorker, Value, _>(&mut map)
                .map_err(source_receipt_diagnostic)?;
            let count = receipt.equations().len();
            map.debit(count).map_err(source_receipt_diagnostic)?;
            let mut equations = Vec::new();
            equations.try_reserve_exact(count).map_err(|_| {
                source_receipt_error(
                    "O300",
                    "recorded control equation mapping reservation failed",
                )
            })?;
            for (ordinal, equation) in receipt.equations().iter().enumerate() {
                let actual = receipt
                    .first_equation()
                    .checked_add(ordinal)
                    .ok_or_else(|| {
                        source_receipt_error("O300", "recorded control equation site overflow")
                    })?;
                map.push_site(control::ControlMapSite::Equation(actual))
                    .map_err(source_receipt_diagnostic)?;
                let mapped = equation.try_map(&mut map);
                let closed = map.pop_site();
                let mapped = mapped.map_err(source_receipt_diagnostic)?;
                closed.map_err(source_receipt_diagnostic)?;
                equations.push(mapped);
            }
            if map.depth != 0 {
                return Err(source_receipt_error(
                    "O107",
                    "recorded control mapper left an unmatched source site",
                ));
            }
            Ok((operation, result, equations))
        })?;
        let source = CpuOriginalSourceAlpha {
            keys: self.source_keys(),
            types: self,
            envelopes: self.conditional_origins(),
        };
        source.executed_transition(&operation, &result, &equations, io)
    }
}

impl CpuOriginalJointTypes {
    pub(in crate::check::shared_templates) fn cpu_alpha_executed_capture_import(
        &self,
        receipt: &SourceCaptureImportReceipt,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let equation = io.with_cursor_budget(|budget| {
            let mut map = CpuOriginalRecordedControlMap {
                keys: self.source_keys(),
                envelopes: self.conditional_origins(),
                budget,
                span: Span::default(),
                depth: 0,
            };
            map.push_site(control::ControlMapSite::Equation(receipt.first_equation()))
                .map_err(source_receipt_diagnostic)?;
            let mapped = receipt.equation().try_map(&mut map);
            let closed = map.pop_site();
            let equation = mapped.map_err(source_receipt_diagnostic)?;
            closed.map_err(source_receipt_diagnostic)?;
            if map.depth != 0 {
                return Err(source_receipt_error(
                    "O107",
                    "capture import mapper leaves an unmatched original source site",
                ));
            }
            Ok(equation)
        })?;
        let source = CpuOriginalSourceAlpha {
            keys: self.source_keys(),
            types: self,
            envelopes: self.conditional_origins(),
        };
        io.record("OriginalExecutedCaptureImportSemantics", |io| {
            source.equation(&equation, io)
        })
    }
}

// Append to source_joint_receipts.rs after the Types-only exporter cutover.
// Observes semantics only. Actual namespace/current binding and single-use import
// authentication remain mandatory live checked-log obligations outside snapshots.
impl CpuOriginalJointTypes {
    pub(in crate::check::shared_templates) fn cpu_alpha_executed_input_results(
        &self,
        receipt: &control::ControlInputResultsReceipt<
            Ty,
            UniversalWorker,
            Value,
            SourceConditionalEnvelope,
        >,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("OriginalExecutedInputResultSemantics", |io| {
            // These are the actual registered BindInput and selected Refine,
            // not a reconstructed signature, guessed alternative or future Join.
            io.record("entered-input", |io| {
                self.cpu_alpha_executed_control(receipt.entered_input(), io)
            })?;
            io.record("selected-refinement", |io| {
                self.cpu_alpha_executed_control(receipt.refined(), io)
            })?;
            let path = receipt.path();
            let units = path
                .control_path
                .len()
                .checked_add(2)
                .ok_or_else(original_joint_cost_fault)?;
            let bytes = path
                .control_path
                .len()
                .checked_mul(std::mem::size_of::<usize>())
                .and_then(|bytes| bytes.checked_add(std::mem::size_of::<EnvelopePath>()))
                .ok_or_else(original_joint_cost_fault)?;
            io.record("original-input-path", |io| {
                io.cpu_borrowed_exact(path, units, bytes)
            })?;
            // Canonical ImportResults equation emits BOTH selected/original IDs,
            // original ordinal, the WHOLE indexed worker and every ordered result
            // port sort/ResultLoan through the SAME source type/freezer visitor.
            io.record("actual-import", |io| {
                self.cpu_alpha_executed_control(receipt.transition(), io)
            })
        })
    }
}

impl CpuOriginalJointTypes {
    pub(in crate::check::shared_templates) fn cpu_alpha_control_value(
        &self,
        value: &ControlValue,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        let frozen = io.with_cursor_budget(|budget| {
            let mut map = CpuOriginalRecordedControlMap {
                keys: self.source_keys(),
                envelopes: self.conditional_origins(),
                budget,
                span: Span::default(),
                depth: 0,
            };
            let identity = value
                .identity
                .map(|identity| map.identity(identity))
                .transpose()
                .map_err(source_receipt_diagnostic)?;
            let pending = value
                .pending
                .map(|identity| map.identity(identity))
                .transpose()
                .map_err(source_receipt_diagnostic)?;
            Ok(ControlValue {
                identity,
                alternative: value.alternative,
                pending,
            })
        })?;
        CpuOriginalSourceAlpha {
            keys: self.source_keys(),
            types: self,
            envelopes: self.conditional_origins(),
        }
        .control_value(&frozen, io)
    }
}

impl CpuOriginalJointTypes {
    pub(in crate::check::shared_templates) fn cpu_alpha_executed_declared_control(
        &self,
        receipt: &control::ControlDeclaredControlReceipt<
            Ty,
            UniversalWorker,
            Value,
            SourceConditionalEnvelope,
        >,
        io: &mut o::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), o::CursorError> {
        io.record("OriginalExecutedDeclaredControlSemantics", |io| {
            io.record("original-unpack", |io| {
                self.cpu_alpha_executed_control(receipt.original_unpack(), io)
            })?;
            io.cpu_borrowed_exact(&receipt.unpack_equation(), 1, std::mem::size_of::<usize>())?;
            io.cpu_borrowed_exact(&receipt.result_index(), 1, std::mem::size_of::<usize>())?;
            // The canonical materialization equation includes the actual output
            // identity and COMPLETE typed entry. Causal/current seals stay live.
            io.record("actual-materialization", |io| {
                self.cpu_alpha_executed_control(receipt.transition(), io)
            })
        })
    }
}
