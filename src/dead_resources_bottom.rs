//! Declaration walk of CPU bottom descriptors.
//!
//! A bottom descriptor stages the omitted source after an original no-normal
//! terminal as a nonexecuting declaration graph. This walk checks every
//! instruction and terminator of that graph, kind by kind, against an
//! availability dataflow whose rules mirror the transitions of the ownership
//! kernel for the same kind (`Op::Move`, `Op::Drop`, `Op::ViewBorrow`,
//! `Op::EndView`, shared-handle, variant and CPU control/scope transitions).
//! Values that already exist at the actual checkpoint take their availability
//! from the genuine kernel state of that checkpoint; values the declaration
//! itself creates start live. Nothing here executes or allocates.
use super::{Diagnostic, Span, error};
use crate::ast::{InterfaceSort, ParameterMode};
use crate::kir::{self, CpuInstruction as C, InstructionKind as K, Value, ValueId};
use crate::ownership as o;
use std::collections::{BTreeMap, BTreeSet};

/// Availability of one declared value on every path reaching a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Standing {
    /// Unique owner (data owner or owning control).
    Owned,
    /// Borrowed input or capture without ownership.
    Shared,
    Exclusive,
    /// Projection/control borrow with a live loan on its parent.
    ViewShared,
    ViewExclusive,
    Gone,
    Mixed,
}

impl Standing {
    fn join(self, other: Self) -> Self {
        if self == other { self } else { Self::Mixed }
    }

    fn view(self) -> bool {
        matches!(self, Self::ViewShared | Self::ViewExclusive)
    }

    pub(super) fn from_actual(actual: o::CpuActualStanding) -> (Self, bool) {
        match actual {
            o::CpuActualStanding::Owned => (Self::Owned, false),
            o::CpuActualStanding::Held => (Self::Owned, true),
            o::CpuActualStanding::Shared => (Self::Shared, false),
            o::CpuActualStanding::Exclusive => (Self::Exclusive, false),
            o::CpuActualStanding::Absent => (Self::Gone, false),
            o::CpuActualStanding::Mixed => (Self::Mixed, false),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Flow {
    defined: BTreeSet<ValueId>,
    standing: BTreeMap<ValueId, Standing>,
    /// Live view -> its direct parent.
    loans: BTreeMap<ValueId, ValueId>,
    /// Roots with an outstanding loan the declaration cannot end.
    held: BTreeSet<ValueId>,
    scopes: Vec<u32>,
}

impl Flow {
    pub(super) fn new(scopes: Vec<u32>) -> Self {
        Self {
            defined: BTreeSet::new(),
            standing: BTreeMap::new(),
            loans: BTreeMap::new(),
            held: BTreeSet::new(),
            scopes,
        }
    }

    pub(super) fn declare(&mut self, value: ValueId, standing: Option<(Standing, bool)>) {
        self.defined.insert(value);
        if let Some((standing, held)) = standing {
            self.standing.insert(value, standing);
            if held {
                self.held.insert(value);
            }
        }
    }

    fn cost(&self) -> (usize, usize) {
        let entries = self
            .defined
            .len()
            .saturating_add(self.standing.len())
            .saturating_add(self.loans.len())
            .saturating_add(self.held.len())
            .saturating_add(self.scopes.len());
        (entries.saturating_add(1), entries.saturating_mul(24))
    }

    /// Keep only what holds on both incoming paths; report whether `self` changed.
    fn meet(&mut self, other: &Self) -> Result<bool, ()> {
        if self.scopes != other.scopes {
            return Err(());
        }
        let mut merged = self.clone();
        merged.defined.retain(|id| other.defined.contains(id));
        let defined = &merged.defined;
        merged.standing = self
            .standing
            .iter()
            .filter(|(id, _)| defined.contains(id))
            .map(|(id, standing)| {
                let rhs = other.standing.get(id).copied().unwrap_or(Standing::Mixed);
                (*id, standing.join(rhs))
            })
            .collect();
        for (view, parent) in &other.loans {
            merged.loans.entry(*view).or_insert(*parent);
        }
        merged.held.extend(other.held.iter().copied());
        let changed = merged != *self;
        *self = merged;
        Ok(changed)
    }
}

/// Source of the exact original worker input modes of a spawn.
pub(super) type WorkerModes<'a> =
    &'a dyn Fn(&crate::ast::WorkerReference) -> Result<Vec<ParameterMode>, Diagnostic>;

pub(super) struct DeclWalk<'a> {
    pub(super) graph: &'a kir::Function,
    pub(super) context: &'a crate::type_context::TypeContext,
    pub(super) workers: WorkerModes<'a>,
    pub(super) first: usize,
    pub(super) sorts: BTreeMap<ValueId, InterfaceSort>,
    pub(super) budget: &'a mut o::CursorBudget,
}

impl DeclWalk<'_> {
    pub(super) fn charge(
        &mut self,
        work: usize,
        entries: usize,
        bytes: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.budget
            .charge_metadata(work, entries, bytes)
            .map_err(|cause| error(cause.code, cause.message, span))
    }

    pub(super) fn resource(&self, value: Value) -> bool {
        matches!(value.ty, InterfaceSort::Control(_)) || kir::is_owner(self.context, value.ty)
    }

    fn known(&self, flow: &Flow, value: Value, span: Span) -> Result<(), Diagnostic> {
        match self.sorts.get(&value.id) {
            Some(sort) if *sort != value.ty => Err(error(
                "K001",
                "CPU bottom operand changes its declared sort",
                span,
            )),
            Some(_) if flow.defined.contains(&value.id) => Ok(()),
            _ => Err(error(
                "K001",
                "CPU bottom operand has no declared producer on every path",
                span,
            )),
        }
    }

    fn scalar(&self, flow: &Flow, value: Value, span: Span) -> Result<(), Diagnostic> {
        self.known(flow, value, span)?;
        if self.resource(value) {
            return Err(error(
                "O107",
                "CPU bottom declaration cannot supply an owning or control value in a scalar position",
                span,
            ));
        }
        Ok(())
    }

    /// A scalar, or a resource used according to `use_resource`.
    fn operand(
        &mut self,
        flow: &mut Flow,
        value: Value,
        span: Span,
        use_resource: impl FnOnce(&mut Self, &mut Flow, Value, Span) -> Result<(), Diagnostic>,
    ) -> Result<(), Diagnostic> {
        if self.resource(value) {
            use_resource(self, flow, value, span)
        } else {
            self.scalar(flow, value, span)
        }
    }

    fn scalar_output(&self, flow: &mut Flow, value: Value, span: Span) -> Result<(), Diagnostic> {
        if self.resource(value) || self.sorts.get(&value.id) != Some(&value.ty) {
            return Err(error(
                "K001",
                "CPU bottom scalar output is not a declared scalar",
                span,
            ));
        }
        flow.defined.insert(value.id);
        Ok(())
    }

    fn owner_output(&self, flow: &mut Flow, value: Value, span: Span) -> Result<(), Diagnostic> {
        if !self.resource(value) || self.sorts.get(&value.id) != Some(&value.ty) {
            return Err(error(
                "K001",
                "CPU bottom owner output is not a declared owner",
                span,
            ));
        }
        flow.defined.insert(value.id);
        flow.standing.insert(value.id, Standing::Owned);
        Ok(())
    }

    /// Any declared output: an owner when it is a resource, else a scalar.
    fn any_output(&self, flow: &mut Flow, value: Value, span: Span) -> Result<(), Diagnostic> {
        if self.resource(value) {
            self.owner_output(flow, value, span)
        } else {
            self.scalar_output(flow, value, span)
        }
    }

    fn standing(&self, flow: &Flow, value: Value, span: Span) -> Result<Standing, Diagnostic> {
        self.known(flow, value, span)?;
        match (self.resource(value), flow.standing.get(&value.id)) {
            (true, Some(standing)) => Ok(*standing),
            _ => Err(error(
                "K001",
                "CPU bottom resource operation names a value without an availability label",
                span,
            )),
        }
    }

    /// Whether a live view (transitively) borrows from `root`, and with what.
    fn pins(&mut self, flow: &Flow, root: ValueId, span: Span) -> Result<(bool, bool), Diagnostic> {
        self.charge(flow.loans.len().saturating_add(1), 0, 0, span)?;
        let (mut shared, mut exclusive) = (false, false);
        for view in flow.loans.keys() {
            let mut at = *view;
            let mut hops = 0usize;
            while let Some(parent) = flow.loans.get(&at) {
                hops += 1;
                if hops > flow.loans.len() {
                    return Err(error("O101", "cyclic declaration loan ancestry", span));
                }
                if *parent == root {
                    match flow.standing.get(view) {
                        Some(Standing::ViewShared) => shared = true,
                        Some(Standing::ViewExclusive) => exclusive = true,
                        _ => {}
                    }
                    break;
                }
                at = *parent;
            }
        }
        Ok((shared, exclusive))
    }

    fn gone(span: Span) -> Diagnostic {
        error(
            "O100",
            "CPU bottom declaration uses a value that is already moved, dropped or ended",
            span,
        )
    }

    /// `Op::Move`/`Op::Drop`: only a unique, unloaned owner transfers.
    fn consume(&mut self, flow: &mut Flow, value: Value, span: Span) -> Result<(), Diagnostic> {
        match self.standing(flow, value, span)? {
            Standing::Owned => {
                let (shared, exclusive) = self.pins(flow, value.id, span)?;
                if shared || exclusive || flow.held.contains(&value.id) {
                    return Err(error(
                        "O101",
                        "CPU bottom declaration transfers an owner with outstanding loans or leases",
                        span,
                    ));
                }
                flow.standing.insert(value.id, Standing::Gone);
                Ok(())
            }
            Standing::Shared | Standing::Exclusive => Err(error(
                "O107",
                "CPU bottom declaration moves or drops a borrowed input",
                span,
            )),
            Standing::ViewShared | Standing::ViewExclusive => Err(error(
                "O107",
                "CPU bottom declaration consumes a projection as an owner",
                span,
            )),
            Standing::Gone | Standing::Mixed => Err(Self::gone(span)),
        }
    }

    /// `Op::Access`: reads need no exclusive loan, writes need no loan at all.
    fn access(
        &mut self,
        flow: &Flow,
        value: Value,
        write: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let standing = self.standing(flow, value, span)?;
        let conflict = || {
            error(
                "O101",
                "CPU bottom declaration access conflicts with a live loan or borrowed permission",
                span,
            )
        };
        match standing {
            Standing::Owned => {
                let (shared, exclusive) = self.pins(flow, value.id, span)?;
                if exclusive || write && (shared || flow.held.contains(&value.id)) {
                    return Err(conflict());
                }
                Ok(())
            }
            Standing::Shared | Standing::ViewShared if write => Err(conflict()),
            Standing::Shared | Standing::ViewShared => Ok(()),
            Standing::Exclusive | Standing::ViewExclusive => Ok(()),
            Standing::Gone | Standing::Mixed => Err(Self::gone(span)),
        }
    }

    /// `Op::ViewBorrow`/`ControlBorrow`/capture: a new live view of `parent`.
    fn borrow(
        &mut self,
        flow: &mut Flow,
        parent: Value,
        exclusive: bool,
        output: Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.sorts.get(&output.id) != Some(&output.ty) || !self.resource(output) {
            return Err(error(
                "K001",
                "CPU bottom view output is not a declared resource",
                span,
            ));
        }
        self.access(flow, parent, exclusive, span)?;
        flow.defined.insert(output.id);
        flow.standing.insert(
            output.id,
            if exclusive {
                Standing::ViewExclusive
            } else {
                Standing::ViewShared
            },
        );
        flow.loans.insert(output.id, parent.id);
        Ok(())
    }

    /// `Op::EndView`: a live projection with no live child ends; a missing one
    /// ends only conditionally.
    fn end_view(
        &mut self,
        flow: &mut Flow,
        value: Value,
        conditional: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        match self.standing(flow, value, span)? {
            Standing::ViewShared | Standing::ViewExclusive => {
                self.charge(flow.loans.len().saturating_add(1), 0, 0, span)?;
                if flow.loans.values().any(|parent| *parent == value.id) {
                    return Err(error(
                        "O101",
                        "CPU bottom declaration ends a projection that still has live child loans",
                        span,
                    ));
                }
                let mut parent = flow.loans.remove(&value.id);
                flow.standing.insert(value.id, Standing::Gone);
                // A hidden ancestor ends with its last live child.
                while let Some(hidden) = parent {
                    self.charge(flow.loans.len().saturating_add(1), 0, 0, span)?;
                    if flow.standing.get(&hidden) == Some(&Standing::Gone)
                        && flow.loans.contains_key(&hidden)
                        && !flow.loans.values().any(|child| *child == hidden)
                    {
                        parent = flow.loans.remove(&hidden);
                    } else {
                        break;
                    }
                }
                Ok(())
            }
            Standing::Gone | Standing::Mixed if conditional => {
                flow.standing.insert(value.id, Standing::Gone);
                Ok(())
            }
            Standing::Gone | Standing::Mixed => Err(Self::gone(span)),
            Standing::Owned | Standing::Shared | Standing::Exclusive => Err(error(
                "O107",
                "CPU bottom declaration ends a value that is not a projection",
                span,
            )),
        }
    }

    /// `Op::DropIfLive` and retirement: an owner that is still live goes, one
    /// already gone is left alone, and a held owner never silently disappears.
    fn end_owner(
        &mut self,
        flow: &mut Flow,
        value: Value,
        conditional: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        match self.standing(flow, value, span)? {
            Standing::Owned if conditional => {
                let (shared, exclusive) = self.pins(flow, value.id, span)?;
                if shared || exclusive {
                    return Err(error(
                        "O101",
                        "CPU bottom cleanup ends an owner before its live projections",
                        span,
                    ));
                }
                flow.standing.insert(value.id, Standing::Gone);
                Ok(())
            }
            Standing::Owned => self.consume(flow, value, span),
            Standing::Gone | Standing::Mixed if conditional => {
                flow.standing.insert(value.id, Standing::Gone);
                Ok(())
            }
            Standing::Gone | Standing::Mixed => Err(Self::gone(span)),
            Standing::Shared | Standing::Exclusive => Err(error(
                "O107",
                "CPU bottom declaration moves or drops a borrowed input",
                span,
            )),
            Standing::ViewShared | Standing::ViewExclusive => Err(error(
                "O107",
                "CPU bottom declaration consumes a projection as an owner",
                span,
            )),
        }
    }

    /// Control values end as owners or as borrows, whichever they are.
    fn end_any(
        &mut self,
        flow: &mut Flow,
        value: Value,
        conditional: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.standing(flow, value, span)?.view() {
            self.end_view(flow, value, conditional, span)
        } else {
            self.end_owner(flow, value, conditional, span)
        }
    }

    /// `Op::ViewMove`/`ControlMove`: ownership or the borrow itself transfers.
    fn move_to(
        &mut self,
        flow: &mut Flow,
        input: Value,
        output: Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.sorts.get(&output.id) != Some(&output.ty)
            || self.resource(input) != self.resource(output)
        {
            return Err(error(
                "K001",
                "CPU bottom move output is not a declared resource",
                span,
            ));
        }
        let standing = self.standing(flow, input, span)?;
        match standing {
            Standing::Owned => self.consume(flow, input, span)?,
            Standing::Shared | Standing::Exclusive => {
                flow.standing.insert(input.id, Standing::Gone);
            }
            Standing::ViewShared | Standing::ViewExclusive => {
                self.charge(flow.loans.len().saturating_add(1), 0, 0, span)?;
                if let Some(parent) = flow.loans.remove(&input.id) {
                    flow.loans.insert(output.id, parent);
                }
                for parent in flow.loans.values_mut() {
                    if *parent == input.id {
                        *parent = output.id;
                    }
                }
                flow.standing.insert(input.id, Standing::Gone);
            }
            Standing::Gone | Standing::Mixed => return Err(Self::gone(span)),
        }
        flow.defined.insert(output.id);
        flow.standing.insert(output.id, standing);
        Ok(())
    }

    /// `Op::HideView`: the loan stays live (counted) with no name left to end it.
    fn adopt(&mut self, flow: &mut Flow, value: Value, span: Span) -> Result<(), Diagnostic> {
        if !self.standing(flow, value, span)?.view() {
            return Err(error(
                "O107",
                "CPU bottom declaration adopts a value that is not a live view",
                span,
            ));
        }
        self.charge(flow.loans.len().saturating_add(1), 0, 0, span)?;
        if flow.loans.values().any(|parent| *parent == value.id) {
            // A hidden view keeps its loan on its parent until its last live child ends.
            flow.standing.insert(value.id, Standing::Gone);
            return Ok(());
        }
        let mut root = value.id;
        let mut hops = 0usize;
        while let Some(parent) = flow.loans.get(&root) {
            hops += 1;
            if hops > flow.loans.len() {
                return Err(error("O101", "cyclic declaration loan ancestry", span));
            }
            root = *parent;
        }
        flow.loans.remove(&value.id);
        flow.standing.insert(value.id, Standing::Gone);
        flow.held.insert(root);
        Ok(())
    }

    fn active(&self, flow: &Flow, region: u32, span: Span) -> Result<(), Diagnostic> {
        if flow.scopes.contains(&region) {
            Ok(())
        } else {
            Err(error(
                "O107",
                "CPU bottom declaration uses an inactive lexical scope",
                span,
            ))
        }
    }

    fn transferable_payload(
        &self,
        payload: crate::ast::Type,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let caps = self
            .context
            .capabilities_of(payload)
            .map_err(|cause| error("K006", cause.to_string(), span))?;
        if caps.transfer {
            Ok(())
        } else {
            Err(error(
                "O107",
                "CPU bottom channel payload is not transferable",
                span,
            ))
        }
    }

    fn cpu_step(&mut self, operation: &C, flow: &mut Flow, span: Span) -> Result<(), Diagnostic> {
        match operation {
            C::FuelOnly | C::Trap | C::WaitCancelled => Ok(()),
            C::Cancel { region } => {
                if let Some(region) = region {
                    self.active(flow, *region, span)?;
                }
                Ok(())
            }
            C::Cancelled { output } => self.scalar_output(flow, *output, span),
            C::ScopeEnter {
                region,
                parent,
                limit,
                prefix,
            } => {
                self.scalar(flow, *limit, span)?;
                if *region == 0
                    || flow.scopes.contains(region)
                    || parent.is_some_and(|parent| flow.scopes.last() != Some(&parent))
                {
                    return Err(error(
                        "O107",
                        "CPU bottom scope is not fresh or changes its lexical parent",
                        span,
                    ));
                }
                for value in prefix {
                    self.operand(flow, *value, span, |walk, flow, value, span| {
                        walk.access(flow, value, false, span)
                    })?;
                }
                flow.scopes.push(*region);
                Ok(())
            }
            C::ScopeExit {
                region,
                prefix,
                escaping,
            } => {
                if flow.scopes.last() != Some(region) {
                    return Err(error(
                        "O107",
                        "CPU bottom scope exit is not the innermost active scope",
                        span,
                    ));
                }
                for value in prefix {
                    self.operand(flow, *value, span, |walk, flow, value, span| {
                        walk.access(flow, value, false, span)
                    })?;
                }
                for value in escaping {
                    self.operand(flow, *value, span, |walk, flow, value, span| {
                        walk.consume(flow, value, span)
                    })?;
                }
                flow.scopes.pop();
                Ok(())
            }
            C::ScopeDrain { region } => self.active(flow, *region, span),
            C::RegionRetire { inventory, .. } => {
                for entry in inventory {
                    self.operand(flow, entry.value, span, |walk, flow, value, span| {
                        walk.end_any(flow, value, true, span)
                    })?;
                }
                Ok(())
            }
            C::CaptureAcquire {
                region,
                mode,
                input,
                output,
                ..
            } => {
                self.active(flow, *region, span)?;
                if !matches!(mode, ParameterMode::In | ParameterMode::InOut)
                    || input.ty != output.ty
                    || !self.resource(*input)
                    || matches!(input.ty, InterfaceSort::Control(_))
                {
                    return Err(error(
                        "O107",
                        "CPU bottom capture proxy changes its sort, mode or owning input",
                        span,
                    ));
                }
                self.borrow(flow, *input, *mode == ParameterMode::InOut, *output, span)
            }
            C::CaptureRelease { input, conditional } => {
                self.end_view(flow, *input, *conditional, span)
            }
            C::CaptureHandoff {
                outcome,
                captures,
                provisional_results,
                results,
            } => {
                self.known(flow, *outcome, span)?;
                if provisional_results.len() != results.len() {
                    return Err(error(
                        "O107",
                        "CPU bottom handoff changes its complete result pack",
                        span,
                    ));
                }
                for capture in captures {
                    self.access(flow, *capture, false, span)?;
                }
                for (from, to) in provisional_results.iter().zip(results) {
                    if from.ty != to.ty {
                        return Err(error(
                            "O107",
                            "CPU bottom handoff changes a result sort",
                            span,
                        ));
                    }
                    if self.resource(*from) {
                        self.move_to(flow, *from, *to, span)?;
                    } else {
                        self.scalar(flow, *from, span)?;
                        self.scalar_output(flow, *to, span)?;
                    }
                }
                Ok(())
            }
            C::Spawn {
                region,
                worker,
                arguments,
                output,
            } => {
                self.active(flow, *region, span)?;
                let modes = (self.workers)(worker)?;
                if modes.len() != arguments.len() {
                    return Err(error(
                        "O107",
                        "CPU bottom spawn changes its exact capture arity",
                        span,
                    ));
                }
                for (argument, mode) in arguments.iter().zip(&modes) {
                    let mode = *mode;
                    self.operand(
                        flow,
                        *argument,
                        span,
                        |walk, flow, value, span| match mode {
                            ParameterMode::Take | ParameterMode::Copy => {
                                walk.consume(flow, value, span)
                            }
                            ParameterMode::In => walk.access(flow, value, false, span),
                            ParameterMode::InOut => walk.access(flow, value, true, span),
                        },
                    )?;
                }
                self.owner_output(flow, *output, span)
            }
            C::OutcomeUnpack { input, outputs, .. } => {
                self.consume(flow, *input, span)?;
                for output in outputs {
                    self.any_output(flow, *output, span)?;
                }
                Ok(())
            }
            C::Join { input, output } => {
                self.consume(flow, *input, span)?;
                self.owner_output(flow, *output, span)
            }
            C::OutcomeBoundary {
                outcome,
                inout_roots,
            } => {
                self.access(flow, *outcome, false, span)?;
                for root in inout_roots {
                    self.operand(flow, *root, span, |walk, flow, value, span| {
                        walk.access(flow, value, true, span)
                    })?;
                }
                Ok(())
            }
            C::ControlMove { input, output } => self.move_to(flow, *input, *output, span),
            C::ControlBorrow {
                input,
                output,
                mode,
            } => self.borrow(flow, *input, *mode != ParameterMode::In, *output, span),
            C::ControlEnd { input, conditional } => self.end_any(flow, *input, *conditional, span),
            C::ControlAdopt { input } => self.adopt(flow, *input, span),
            C::ChannelNew {
                region,
                payload,
                capacity,
                sender,
                receiver,
            } => {
                self.active(flow, *region, span)?;
                self.transferable_payload(*payload, span)?;
                self.scalar(flow, *capacity, span)?;
                self.owner_output(flow, *sender, span)?;
                self.owner_output(flow, *receiver, span)
            }
            C::Channel {
                operation,
                payload,
                endpoint,
                message,
                outputs,
            } => {
                use crate::ast::CpuChannelOperation as Op;
                let send = matches!(operation, Op::Send | Op::TrySend);
                let close = matches!(operation, Op::SenderClose | Op::ReceiverClose);
                if send != message.is_some() || outputs.len() != usize::from(!close) {
                    return Err(error(
                        "O107",
                        "CPU bottom queue operation changes its message/output schema",
                        span,
                    ));
                }
                self.transferable_payload(*payload, span)?;
                let exclusive =
                    matches!(operation, Op::Receive | Op::TryReceive | Op::ReceiverClose);
                if close {
                    self.consume(flow, *endpoint, span)?;
                } else {
                    self.access(flow, *endpoint, exclusive, span)?;
                }
                if let Some(message) = message {
                    if message.ty != InterfaceSort::Data(*payload) {
                        return Err(error(
                            "O107",
                            "CPU bottom queue send changes its payload sort",
                            span,
                        ));
                    }
                    self.operand(flow, *message, span, |walk, flow, value, span| {
                        walk.consume(flow, value, span)
                    })?;
                }
                for output in outputs {
                    self.owner_output(flow, *output, span)?;
                }
                Ok(())
            }
            C::ErrorPropagate { input } => self.consume(flow, *input, span),
            C::Atomic {
                operation,
                arguments,
                outputs,
                ..
            } => {
                if *operation == crate::ast::CpuAtomicOperation::New {
                    for argument in arguments {
                        self.scalar(flow, *argument, span)?;
                    }
                    let (cell, rest) = outputs.split_first().ok_or_else(|| {
                        error("O107", "CPU bottom atomic creation omits its owner", span)
                    })?;
                    self.owner_output(flow, *cell, span)?;
                    for output in rest {
                        self.scalar_output(flow, *output, span)?;
                    }
                    return Ok(());
                }
                let (cell, rest) = arguments.split_first().ok_or_else(|| {
                    error("O107", "CPU bottom atomic omits its borrowed cell", span)
                })?;
                if !self.resource(*cell) {
                    return Err(error(
                        "O107",
                        "CPU bottom atomic cell is not an owning cell",
                        span,
                    ));
                }
                self.access(flow, *cell, false, span)?;
                for argument in rest {
                    self.scalar(flow, *argument, span)?;
                }
                for output in outputs {
                    self.scalar_output(flow, *output, span)?;
                }
                Ok(())
            }
        }
    }

    pub(super) fn step(&mut self, kind: &K, span: Span, flow: &mut Flow) -> Result<(), Diagnostic> {
        self.charge(1, 0, 0, span)?;
        match kind {
            K::Cpu(operation) => self.cpu_step(operation, flow, span),
            K::Constant { output, .. } => self.scalar_output(flow, *output, span),
            K::Binary {
                output,
                left,
                right,
                ..
            } => {
                self.scalar(flow, *left, span)?;
                self.scalar(flow, *right, span)?;
                self.scalar_output(flow, *output, span)
            }
            K::Unary { output, input, .. } | K::Cast { output, input } => {
                self.scalar(flow, *input, span)?;
                self.scalar_output(flow, *output, span)
            }
            K::Call {
                arguments, outputs, ..
            }
            | K::ForeignCall {
                arguments, outputs, ..
            } => {
                for argument in arguments {
                    self.scalar(flow, *argument, span)?;
                }
                for output in outputs {
                    self.scalar_output(flow, *output, span)?;
                }
                Ok(())
            }
            K::Print { value, .. } => self.scalar(flow, *value, span),
            K::BufferNew { output, length } => {
                self.scalar(flow, *length, span)?;
                self.owner_output(flow, *output, span)
            }
            K::BufferMove { output, input } | K::OwnerMove { output, input } => {
                self.consume(flow, *input, span)?;
                self.owner_output(flow, *output, span)
            }
            K::BufferLen { output, buffer } => {
                self.access(flow, *buffer, false, span)?;
                self.scalar_output(flow, *output, span)
            }
            K::BufferGet {
                output,
                buffer,
                index,
            } => {
                self.access(flow, *buffer, false, span)?;
                self.scalar(flow, *index, span)?;
                self.scalar_output(flow, *output, span)
            }
            K::BufferSet {
                buffer,
                index,
                value,
            } => {
                self.access(flow, *buffer, true, span)?;
                self.scalar(flow, *index, span)?;
                self.scalar(flow, *value, span)
            }
            K::BufferDrop {
                buffer: owner,
                conditional,
            }
            | K::OwnerDrop { owner, conditional } => {
                self.end_owner(flow, *owner, *conditional, span)
            }
            K::SharedNew { output, input } => {
                self.operand(flow, *input, span, |walk, flow, value, span| {
                    walk.consume(flow, value, span)
                })?;
                self.owner_output(flow, *output, span)
            }
            K::SharedRetain { output, input }
            | K::SharedDowngrade { output, input }
            | K::WeakRetain { output, input }
            | K::SharedUpgrade { output, input } => {
                self.access(flow, *input, false, span)?;
                self.owner_output(flow, *output, span)
            }
            K::SharedUnwrap { output, input } => {
                self.consume(flow, *input, span)?;
                self.owner_output(flow, *output, span)
            }
            K::WeakEmpty { output } => self.owner_output(flow, *output, span),
            K::SharedDrop { input } => self.consume(flow, *input, span),
            K::SharedPayloadBorrow { output, input }
            | K::VariantPayloadBorrow { output, input, .. } => {
                if self.resource(*output) {
                    self.borrow(flow, *input, false, *output, span)
                } else {
                    self.access(flow, *input, false, span)?;
                    self.scalar_output(flow, *output, span)
                }
            }
            K::ViewBorrow {
                output,
                input,
                mode,
                ..
            } => self.borrow(flow, *input, *mode != ParameterMode::In, *output, span),
            K::ViewMove {
                output,
                input,
                mode,
            } => {
                let was = self.standing(flow, *input, span)?;
                if !was.view() {
                    return Err(error(
                        "O107",
                        "CPU bottom declaration moves a value that is not a live view",
                        span,
                    ));
                }
                if *mode != ParameterMode::In && was == Standing::ViewShared {
                    return Err(error(
                        "O101",
                        "CPU bottom declaration widens a shared view to exclusive",
                        span,
                    ));
                }
                self.move_to(flow, *input, *output, span)?;
                if *mode == ParameterMode::In {
                    flow.standing.insert(output.id, Standing::ViewShared);
                }
                Ok(())
            }
            K::ViewEnd { input, conditional } => self.end_view(flow, *input, *conditional, span),
            K::ViewAdopt { input } => self.adopt(flow, *input, span),
            K::VariantConstruct {
                output, payload, ..
            } => {
                self.operand(flow, *payload, span, |walk, flow, value, span| {
                    walk.consume(flow, value, span)
                })?;
                self.any_output(flow, *output, span)
            }
            K::VariantTest { output, input, .. } => {
                self.operand(flow, *input, span, |walk, flow, value, span| {
                    walk.access(flow, value, false, span)
                })?;
                self.scalar_output(flow, *output, span)
            }
            K::VariantPayload { output, input, .. } => {
                self.operand(flow, *input, span, |walk, flow, value, span| {
                    walk.consume(flow, value, span)
                })?;
                self.any_output(flow, *output, span)
            }
            K::OctetLiteral { output, .. } => self.any_output(flow, *output, span),
            K::OctetOperation {
                operation,
                input,
                indices,
                output,
            } => {
                if operation.consumes() {
                    self.consume(flow, *input, span)?;
                } else {
                    self.access(flow, *input, false, span)?;
                }
                for index in indices {
                    self.scalar(flow, *index, span)?;
                }
                if let Some(output) = output {
                    self.any_output(flow, *output, span)?;
                }
                Ok(())
            }
            K::OctetProjectBegin {
                output,
                input,
                start,
                end,
                ..
            } => {
                self.scalar(flow, *start, span)?;
                self.scalar(flow, *end, span)?;
                self.borrow(flow, *input, false, *output, span)
            }
            K::OctetProjectEnd { projection, .. } | K::FieldProjectEnd { projection, .. } => {
                self.end_view(flow, *projection, false, span)
            }
            K::FieldProjectBegin {
                output,
                record,
                mode,
                ..
            } => self.borrow(flow, *record, *mode != ParameterMode::In, *output, span),
            K::OwnerFieldTake {
                parent_in,
                parent_out,
                output,
                ..
            } => {
                self.move_to(flow, *parent_in, *parent_out, span)?;
                self.any_output(flow, *output, span)
            }
            K::OwnerFieldInit {
                parent_in,
                parent_out,
                incoming,
                ..
            }
            | K::OwnerFieldReplace {
                parent_in,
                parent_out,
                incoming,
                ..
            } => {
                self.operand(flow, *incoming, span, |walk, flow, value, span| {
                    walk.consume(flow, value, span)
                })?;
                self.move_to(flow, *parent_in, *parent_out, span)
            }
            K::OwnerRecordConstruct { output, fields } => {
                for field in fields {
                    self.operand(flow, *field, span, |walk, flow, value, span| {
                        walk.consume(flow, value, span)
                    })?;
                }
                self.owner_output(flow, *output, span)
            }
            K::OwnerRecordField { output, record, .. } => {
                self.access(flow, *record, false, span)?;
                self.scalar_output(flow, *output, span)
            }
            K::RecordConstruct { output, fields } => {
                for field in fields {
                    self.scalar(flow, *field, span)?;
                }
                self.scalar_output(flow, *output, span)
            }
            K::RecordField { output, record, .. } => {
                self.scalar(flow, *record, span)?;
                self.scalar_output(flow, *output, span)
            }
        }
    }

    /// One edge: explicit arguments move into the target's leading parameters,
    /// the invoked operation's own outputs bind its trailing parameters.
    fn edge(
        &mut self,
        flow: &Flow,
        edge: &kir::Edge,
        outputs: &[Value],
        span: Span,
    ) -> Result<(usize, Flow), Diagnostic> {
        let graph = self.graph;
        let target = graph
            .blocks
            .get(edge.target.0)
            .filter(|block| block.id == edge.target && edge.target.0 >= self.first)
            .ok_or_else(|| {
                error(
                    "K001",
                    "CPU bottom declaration edge leaves its hypothetical region",
                    span,
                )
            })?;
        let explicit = edge.arguments.len();
        if target.parameters.len() != explicit.saturating_add(outputs.len())
            || target.parameters[explicit..] != *outputs
        {
            return Err(error(
                "K001",
                "CPU bottom declaration edge does not bind its target parameters",
                span,
            ));
        }
        self.charge(explicit.saturating_add(1), 0, 0, span)?;
        let mut next = flow.clone();
        for (parameter, argument) in target.parameters.iter().zip(&edge.arguments) {
            if parameter.ty != argument.ty || self.sorts.get(&parameter.id) != Some(&parameter.ty) {
                return Err(error(
                    "K001",
                    "CPU bottom declaration edge changes a parameter sort",
                    span,
                ));
            }
            if self.resource(*argument) {
                self.move_to(&mut next, *argument, *parameter, span)?;
            } else {
                self.scalar(flow, *argument, span)?;
                next.defined.insert(parameter.id);
            }
        }
        Ok((edge.target.0, next))
    }

    fn transfer(&mut self, index: usize, mut flow: Flow) -> Result<Vec<(usize, Flow)>, Diagnostic> {
        use kir::Terminator as T;
        let graph = self.graph;
        let block = &graph.blocks[index];
        let mut outgoing = Vec::new();
        for instruction in &block.instructions {
            self.step(&instruction.kind, instruction.span, &mut flow)?;
        }
        let span = match &block.terminator {
            T::CpuInvoke { operation, .. } => operation.span,
            _ => block
                .instructions
                .last()
                .map_or(Span::default(), |instruction| instruction.span),
        };
        match &block.terminator {
            T::CpuInvoke {
                operation,
                normal,
                failed,
                cancelled,
                domain,
            } => {
                let before = flow.clone();
                self.step(&operation.kind, operation.span, &mut flow)?;
                let outputs = operation.kind.outputs();
                if let Some(normal) = normal {
                    outgoing.push(self.edge(&flow, normal, &outputs, span)?);
                }
                // A failed attempt publishes no success outputs; its operands
                // keep the availability they had before the attempt.
                for edge in std::iter::once(failed)
                    .chain(cancelled.iter())
                    .chain([domain])
                {
                    outgoing.push(self.edge(&before, edge, &[], span)?);
                }
            }
            T::CpuFailure { .. } | T::Trap { .. } => {}
            T::TagSwitch { input, cases } => {
                // A control outcome is switched on after its ControlMove; every arm's
                // OutcomeUnpack consumes it, so the switch itself needs it live and owned.
                if matches!(input.ty, InterfaceSort::Control(_)) {
                    if self.standing(&flow, *input, span)? != Standing::Owned {
                        return Err(error(
                            "O107",
                            "CPU bottom declaration switches on a control that is not an owned outcome",
                            span,
                        ));
                    }
                } else if self.resource(*input) {
                    // A data tag is only read: an owner, a borrowed input or a live projection
                    // all supply it.
                    self.access(&flow, *input, false, span)?;
                } else {
                    self.scalar(&flow, *input, span)?;
                }
                for (_, edge) in cases {
                    outgoing.push(self.edge(&flow, edge, &[], span)?);
                }
            }
            T::Jump(edge) => outgoing.push(self.edge(&flow, edge, &[], span)?),
            T::Branch {
                condition,
                then_edge,
                else_edge,
            } => {
                self.scalar(&flow, *condition, span)?;
                outgoing.push(self.edge(&flow, then_edge, &[], span)?);
                outgoing.push(self.edge(&flow, else_edge, &[], span)?);
            }
            T::Return(_) => {
                return Err(error(
                    "O107",
                    "CPU bottom declaration graph cannot return a value",
                    span,
                ));
            }
        }
        Ok(outgoing)
    }

    /// Declare every value the hypothetical region defines exactly once.
    pub(super) fn declare_region(&mut self, span: Span) -> Result<(), Diagnostic> {
        let graph = self.graph;
        let blocks = graph.blocks.len().saturating_sub(self.first);
        self.charge(
            blocks.saturating_add(1),
            blocks,
            blocks.saturating_mul(96),
            span,
        )?;
        let mut invoked = BTreeSet::new();
        for (index, block) in graph.blocks.iter().enumerate().skip(self.first) {
            if block.id.0 != index {
                return Err(error(
                    "K001",
                    "CPU bottom declaration block lost its identity",
                    span,
                ));
            }
            let produced: Vec<Value> = block
                .semantic_instructions()
                .flat_map(|instruction| instruction.kind.outputs())
                .collect();
            for value in produced {
                if self.sorts.insert(value.id, value.ty).is_some() {
                    return Err(error(
                        "K001",
                        "CPU bottom declaration redefines a value",
                        span,
                    ));
                }
            }
            if let kir::Terminator::CpuInvoke { operation, .. } = &block.terminator {
                invoked.extend(operation.kind.outputs().into_iter().map(|value| value.id));
            }
        }
        // A normal-edge suffix parameter is the invoked operation's own output;
        // `edge` proves each such binding. Any other parameter is a new value.
        let mut parameters = BTreeSet::new();
        for block in graph.blocks.iter().skip(self.first) {
            for value in &block.parameters {
                let alias =
                    invoked.contains(&value.id) && self.sorts.get(&value.id) == Some(&value.ty);
                if (!alias && self.sorts.insert(value.id, value.ty).is_some())
                    || !parameters.insert(value.id)
                {
                    return Err(error(
                        "K001",
                        "CPU bottom declaration redefines a value",
                        span,
                    ));
                }
            }
        }
        Ok(())
    }

    pub(super) fn run(&mut self, entry: usize, initial: Flow) -> Result<(), Diagnostic> {
        let graph = self.graph;
        let span = graph
            .blocks
            .get(entry)
            .and_then(|block| block.instructions.first())
            .map_or(Span::default(), |instruction| instruction.span);
        let mut inputs = BTreeMap::new();
        let mut pending = vec![entry];
        inputs.insert(entry, initial);
        while let Some(index) = pending.pop() {
            let flow = inputs
                .get(&index)
                .cloned()
                .ok_or_else(|| error("K001", "CPU bottom walk lost a pending block", span))?;
            let (entries, bytes) = flow.cost();
            let work = graph.blocks[index].instructions.len().saturating_add(2);
            self.charge(work.saturating_add(entries), entries, bytes, span)?;
            for (target, next) in self.transfer(index, flow)? {
                let (entries, bytes) = next.cost();
                self.charge(entries, entries, bytes, span)?;
                match inputs.get_mut(&target) {
                    None => {
                        inputs.insert(target, next);
                        pending.push(target);
                    }
                    Some(known) => {
                        let changed = known.meet(&next).map_err(|()| {
                            error(
                                "O200",
                                "CPU bottom declaration paths disagree on their lexical scope stack",
                                span,
                            )
                        })?;
                        if changed {
                            pending.push(target);
                        }
                    }
                }
            }
        }
        for index in self.first..graph.blocks.len() {
            if !inputs.contains_key(&index) {
                return Err(error(
                    "K001",
                    "CPU bottom declaration block is unreachable from its entry",
                    span,
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{
        ControlRef, CpuAtomicOperation, CpuChannelOperation, CpuMatchKind, Literal, Type,
        WorkerReference,
    };

    type Pre = (Value, Option<Standing>);

    fn buf(id: usize) -> Value {
        Value {
            id: ValueId(id),
            ty: Type::BufferI64.into(),
        }
    }

    fn int(id: usize) -> Value {
        Value {
            id: ValueId(id),
            ty: Type::I64.into(),
        }
    }

    fn ctl(id: usize) -> Value {
        Value {
            id: ValueId(id),
            ty: InterfaceSort::Control(ControlRef(0)),
        }
    }

    fn own(value: Value) -> Pre {
        (value, Some(Standing::Owned))
    }

    fn with(value: Value, standing: Standing) -> Pre {
        (value, Some(standing))
    }

    fn sc(value: Value) -> Pre {
        (value, None)
    }

    fn worker(callee: &str) -> WorkerReference {
        WorkerReference {
            callee: callee.into(),
            type_arguments: Vec::new(),
            span: Span::default(),
        }
    }

    fn modes(worker: &WorkerReference) -> Result<Vec<ParameterMode>, Diagnostic> {
        match worker.callee.as_str() {
            "take_in" => Ok(vec![ParameterMode::Take, ParameterMode::In]),
            _ => Err(error(
                "K001",
                "missing exact original CPU worker instance",
                Span::default(),
            )),
        }
    }

    fn terminal_block(
        id: usize,
        parameters: Vec<Value>,
        body: Vec<K>,
        terminator: kir::Terminator,
    ) -> kir::BasicBlock {
        kir::BasicBlock {
            id: kir::BlockId(id),
            parameters,
            instructions: body
                .into_iter()
                .map(|kind| kir::Instruction {
                    kind,
                    span: Span::default(),
                })
                .collect(),
            terminator,
        }
    }

    fn graph(blocks: Vec<kir::BasicBlock>) -> kir::Function {
        kir::Function {
            name: "declaration".into(),
            inputs: Vec::new(),
            input_modes: Vec::new(),
            outputs: Vec::new(),
            result_loans: Vec::new(),
            entry: kir::BlockId(0),
            blocks,
            source_names: BTreeMap::new(),
        }
    }

    fn trap() -> kir::Terminator {
        kir::Terminator::Trap {
            span: Span::default(),
        }
    }

    fn edge(target: usize, arguments: Vec<Value>) -> kir::Edge {
        kir::Edge {
            target: kir::BlockId(target),
            arguments,
        }
    }

    fn failure(id: usize) -> kir::BasicBlock {
        terminal_block(
            id,
            Vec::new(),
            Vec::new(),
            kir::Terminator::CpuFailure {
                boundary: kir::BlockId(0),
                kind: kir::CpuFailureKind::Domain,
                inout_roots: Vec::new(),
            },
        )
    }

    fn walk_graph(
        graph: &kir::Function,
        pre: &[Pre],
        scopes: &[u32],
        budget: &mut o::CursorBudget,
    ) -> Result<(), Diagnostic> {
        let context = crate::type_context::TypeContext::legacy();
        let workers = modes;
        let mut walk = DeclWalk {
            graph,
            context: &context,
            workers: &workers,
            first: 0,
            sorts: BTreeMap::new(),
            budget,
        };
        let mut initial = Flow::new(scopes.to_vec());
        for (value, standing) in pre {
            walk.sorts.insert(value.id, value.ty);
            initial.declare(value.id, standing.map(|standing| (standing, false)));
        }
        walk.declare_region(Span::default())?;
        walk.run(0, initial)
    }

    fn run(pre: &[Pre], scopes: &[u32], body: Vec<K>) -> Result<(), Diagnostic> {
        let mut budget = o::CursorBudget::new(100_000, 400_000, 16 * 1024 * 1024);
        walk_graph(
            &graph(vec![terminal_block(0, Vec::new(), body, trap())]),
            pre,
            scopes,
            &mut budget,
        )
    }

    fn ok(pre: &[Pre], scopes: &[u32], body: Vec<K>) {
        run(pre, scopes, body).unwrap_or_else(|error| panic!("{error:?}"));
    }

    /// `code` is the kernel code the diagnostic carries (`E0300: O1xx: ...` for
    /// ownership codes, the code itself otherwise).
    fn bad(pre: &[Pre], scopes: &[u32], body: Vec<K>, code: &str, needle: &str) {
        let refused = run(pre, scopes, body).expect_err("the declaration must be refused");
        let wrapped = code.starts_with('O') && code != "O300";
        let (outer, prefix) = if wrapped {
            ("E0300", format!("{code}: "))
        } else {
            (code, String::new())
        };
        assert_eq!(refused.code, outer, "{refused:?}");
        assert!(refused.message.starts_with(&prefix), "{refused:?}");
        assert!(refused.message.contains(needle), "{refused:?}");
    }

    fn drop(value: Value, conditional: bool) -> K {
        K::BufferDrop {
            buffer: value,
            conditional,
        }
    }

    #[test]
    fn scalar_kinds_never_accept_resources() {
        let (a, b, c) = (int(1), int(2), int(3));
        ok(
            &[sc(a)],
            &[],
            vec![
                K::Constant {
                    output: b,
                    value: Literal::I64(2),
                },
                K::Binary {
                    output: c,
                    op: kir::BinaryOp::Add,
                    left: a,
                    right: b,
                },
                K::Unary {
                    output: int(4),
                    op: kir::UnaryOp::Neg,
                    input: c,
                },
                K::Cast {
                    output: int(5),
                    input: c,
                },
                K::Print {
                    value: c,
                    newline: true,
                },
            ],
        );
        bad(
            &[own(buf(10)), sc(a)],
            &[],
            vec![K::Binary {
                output: c,
                op: kir::BinaryOp::Add,
                left: buf(10),
                right: a,
            }],
            "O107",
            "scalar position",
        );
        bad(
            &[],
            &[],
            vec![K::Print {
                value: int(9),
                newline: false,
            }],
            "K001",
            "no declared producer",
        );
    }

    #[test]
    fn buffer_kinds_follow_the_move_access_drop_transitions() {
        let (n, owner, moved) = (int(1), buf(2), buf(3));
        ok(
            &[sc(n)],
            &[],
            vec![
                K::BufferNew {
                    output: owner,
                    length: n,
                },
                K::BufferSet {
                    buffer: owner,
                    index: n,
                    value: n,
                },
                K::BufferLen {
                    output: int(4),
                    buffer: owner,
                },
                K::BufferGet {
                    output: int(5),
                    buffer: owner,
                    index: n,
                },
                K::BufferMove {
                    output: moved,
                    input: owner,
                },
                drop(moved, false),
                drop(moved, true),
            ],
        );
        bad(
            &[sc(n), with(owner, Standing::Shared)],
            &[],
            vec![K::BufferSet {
                buffer: owner,
                index: n,
                value: n,
            }],
            "O101",
            "borrowed permission",
        );
        bad(
            &[with(owner, Standing::Shared)],
            &[],
            vec![K::BufferMove {
                output: moved,
                input: owner,
            }],
            "O107",
            "borrowed input",
        );
        bad(
            &[own(owner)],
            &[],
            vec![
                drop(owner, false),
                K::BufferLen {
                    output: int(4),
                    buffer: owner,
                },
            ],
            "O100",
            "already moved",
        );
        bad(
            &[own(owner)],
            &[],
            vec![drop(owner, false), drop(owner, false)],
            "O100",
            "already moved",
        );
    }

    #[test]
    fn owner_record_kinds_consume_fields_and_renew_the_parent() {
        let (parent, renewed, field, out) = (buf(1), buf(2), buf(3), buf(4));
        ok(
            &[own(parent), own(field), sc(int(9))],
            &[],
            vec![K::OwnerRecordConstruct {
                output: out,
                fields: vec![field, int(9)],
            }],
        );
        ok(
            &[own(parent), own(field)],
            &[],
            vec![
                K::OwnerFieldInit {
                    parent_in: parent,
                    parent_out: renewed,
                    incoming: field,
                    path: vec![0],
                },
                K::OwnerRecordField {
                    output: int(5),
                    record: renewed,
                    field: 0,
                },
                K::OwnerFieldTake {
                    parent_in: renewed,
                    parent_out: buf(6),
                    output: buf(7),
                    path: vec![0],
                },
                K::OwnerMove {
                    output: buf(8),
                    input: buf(7),
                },
                K::OwnerDrop {
                    owner: buf(8),
                    conditional: false,
                },
            ],
        );
        ok(
            &[own(parent), own(field)],
            &[],
            vec![K::OwnerFieldReplace {
                parent_in: parent,
                parent_out: renewed,
                incoming: field,
                path: vec![0],
            }],
        );
        bad(
            &[own(parent), own(field)],
            &[],
            vec![
                K::OwnerRecordConstruct {
                    output: out,
                    fields: vec![field],
                },
                K::OwnerFieldInit {
                    parent_in: parent,
                    parent_out: renewed,
                    incoming: field,
                    path: vec![0],
                },
            ],
            "O100",
            "already moved",
        );
        bad(
            &[own(parent)],
            &[],
            vec![
                K::OwnerFieldTake {
                    parent_in: parent,
                    parent_out: renewed,
                    output: field,
                    path: vec![0],
                },
                K::OwnerRecordField {
                    output: int(5),
                    record: parent,
                    field: 0,
                },
            ],
            "O100",
            "already moved",
        );
        let scalar = int(1);
        bad(
            &[sc(scalar), sc(int(2))],
            &[],
            vec![K::RecordField {
                output: int(3),
                record: buf(9),
                field: 0,
            }],
            "K001",
            "no declared producer",
        );
        ok(
            &[sc(scalar), sc(int(2))],
            &[],
            vec![
                K::RecordConstruct {
                    output: int(3),
                    fields: vec![scalar, int(2)],
                },
                K::RecordField {
                    output: int(4),
                    record: int(3),
                    field: 0,
                },
            ],
        );
    }

    #[test]
    fn shared_kinds_pin_strong_handles_and_consume_on_unwrap_or_drop() {
        let (strong, weak, again, up) = (buf(1), buf(2), buf(3), buf(4));
        ok(
            &[own(buf(9))],
            &[],
            vec![
                K::SharedNew {
                    output: strong,
                    input: buf(9),
                },
                K::SharedRetain {
                    output: again,
                    input: strong,
                },
                K::SharedDowngrade {
                    output: weak,
                    input: strong,
                },
                K::SharedUpgrade {
                    output: up,
                    input: weak,
                },
                K::WeakRetain {
                    output: buf(5),
                    input: weak,
                },
                K::WeakEmpty { output: buf(6) },
                K::SharedDrop { input: again },
                K::SharedUnwrap {
                    output: buf(7),
                    input: strong,
                },
            ],
        );
        ok(
            &[own(strong)],
            &[],
            vec![
                K::SharedPayloadBorrow {
                    output: buf(8),
                    input: strong,
                },
                K::ViewEnd {
                    input: buf(8),
                    conditional: false,
                },
                K::SharedDrop { input: strong },
            ],
        );
        bad(
            &[own(strong)],
            &[],
            vec![
                K::SharedPayloadBorrow {
                    output: buf(8),
                    input: strong,
                },
                K::SharedUnwrap {
                    output: buf(7),
                    input: strong,
                },
            ],
            "O101",
            "outstanding loans",
        );
        bad(
            &[own(strong)],
            &[],
            vec![
                K::SharedDrop { input: strong },
                K::SharedRetain {
                    output: again,
                    input: strong,
                },
            ],
            "O100",
            "already moved",
        );
        bad(
            &[own(strong)],
            &[],
            vec![
                K::SharedDrop { input: strong },
                K::SharedDrop { input: strong },
            ],
            "O100",
            "already moved",
        );
        bad(
            &[with(buf(9), Standing::Gone)],
            &[],
            vec![K::SharedNew {
                output: strong,
                input: buf(9),
            }],
            "O100",
            "already moved",
        );
    }

    #[test]
    fn view_kinds_keep_their_root_loaned_until_ended() {
        let (root, view, child, moved) = (buf(1), buf(2), buf(3), buf(4));
        let borrow = |output, input, mode| K::ViewBorrow {
            output,
            input,
            path: vec![0],
            mode,
        };
        ok(
            &[own(root)],
            &[],
            vec![
                borrow(view, root, ParameterMode::In),
                borrow(child, view, ParameterMode::In),
                K::ViewMove {
                    output: moved,
                    input: child,
                    mode: ParameterMode::In,
                },
                K::ViewEnd {
                    input: moved,
                    conditional: false,
                },
                K::ViewEnd {
                    input: view,
                    conditional: false,
                },
                drop(root, false),
            ],
        );
        bad(
            &[own(root)],
            &[],
            vec![borrow(view, root, ParameterMode::In), drop(root, false)],
            "O101",
            "outstanding loans",
        );
        bad(
            &[own(root), sc(int(9))],
            &[],
            vec![
                borrow(view, root, ParameterMode::In),
                K::BufferSet {
                    buffer: root,
                    index: int(9),
                    value: int(9),
                },
            ],
            "O101",
            "live loan",
        );
        bad(
            &[own(root)],
            &[],
            vec![
                borrow(view, root, ParameterMode::InOut),
                borrow(child, root, ParameterMode::In),
            ],
            "O101",
            "live loan",
        );
        bad(
            &[own(root)],
            &[],
            vec![
                borrow(view, root, ParameterMode::In),
                K::ViewEnd {
                    input: view,
                    conditional: false,
                },
                K::ViewEnd {
                    input: view,
                    conditional: false,
                },
            ],
            "O100",
            "already moved",
        );
        bad(
            &[own(root)],
            &[],
            vec![K::ViewEnd {
                input: root,
                conditional: false,
            }],
            "O107",
            "not a projection",
        );
        bad(
            &[own(root)],
            &[],
            vec![
                borrow(view, root, ParameterMode::In),
                K::ViewMove {
                    output: moved,
                    input: view,
                    mode: ParameterMode::InOut,
                },
            ],
            "O101",
            "widens",
        );
        bad(
            &[own(root)],
            &[],
            vec![
                borrow(view, root, ParameterMode::In),
                borrow(child, view, ParameterMode::In),
                K::ViewEnd {
                    input: view,
                    conditional: false,
                },
            ],
            "O101",
            "child loans",
        );
        ok(
            &[own(root)],
            &[],
            vec![
                borrow(view, root, ParameterMode::In),
                K::ViewAdopt { input: view },
            ],
        );
        bad(
            &[own(root)],
            &[],
            vec![
                borrow(view, root, ParameterMode::In),
                K::ViewAdopt { input: view },
                drop(root, false),
            ],
            "O101",
            "outstanding loans",
        );
        bad(
            &[own(root)],
            &[],
            vec![K::ViewAdopt { input: root }],
            "O107",
            "not a live view",
        );
    }

    #[test]
    fn variant_kinds_move_payloads_and_borrow_without_consuming() {
        let (payload, union_, out, test) = (buf(1), buf(2), buf(3), int(4));
        ok(
            &[own(payload)],
            &[],
            vec![
                K::VariantConstruct {
                    output: union_,
                    payload,
                    variant: 0,
                },
                K::VariantTest {
                    output: Value {
                        id: ValueId(4),
                        ty: Type::Bool.into(),
                    },
                    input: union_,
                    variant: 0,
                },
                K::VariantPayloadBorrow {
                    output: buf(5),
                    input: union_,
                    variant: 0,
                },
                K::ViewEnd {
                    input: buf(5),
                    conditional: false,
                },
                K::VariantPayload {
                    output: out,
                    input: union_,
                    variant: 0,
                },
            ],
        );
        let _ = test;
        bad(
            &[own(payload)],
            &[],
            vec![
                K::VariantConstruct {
                    output: union_,
                    payload,
                    variant: 0,
                },
                K::VariantConstruct {
                    output: buf(6),
                    payload,
                    variant: 0,
                },
            ],
            "O100",
            "already moved",
        );
        bad(
            &[own(union_)],
            &[],
            vec![
                K::VariantPayload {
                    output: out,
                    input: union_,
                    variant: 0,
                },
                K::VariantPayload {
                    output: buf(6),
                    input: union_,
                    variant: 0,
                },
            ],
            "O100",
            "already moved",
        );
        bad(
            &[own(union_)],
            &[],
            vec![
                K::VariantPayloadBorrow {
                    output: buf(5),
                    input: union_,
                    variant: 0,
                },
                K::VariantPayload {
                    output: out,
                    input: union_,
                    variant: 0,
                },
            ],
            "O101",
            "outstanding loans",
        );
        bad(
            &[with(union_, Standing::Gone)],
            &[],
            vec![K::VariantTest {
                output: Value {
                    id: ValueId(4),
                    ty: Type::Bool.into(),
                },
                input: union_,
                variant: 0,
            }],
            "O100",
            "already moved",
        );
    }

    #[test]
    fn octet_and_field_projection_kinds_loan_their_source() {
        let (source, view) = (buf(1), buf(2));
        ok(
            &[own(source), sc(int(3)), sc(int(4))],
            &[],
            vec![
                K::OctetLiteral {
                    output: buf(5),
                    data: crate::octets::Data::Text("x".into()),
                },
                K::OctetOperation {
                    operation: crate::octets::Operation::TextLen,
                    input: buf(5),
                    indices: vec![int(3)],
                    output: Some(int(6)),
                },
                K::OctetOperation {
                    operation: crate::octets::Operation::Decode,
                    input: buf(5),
                    indices: Vec::new(),
                    output: Some(buf(7)),
                },
                K::OctetProjectBegin {
                    output: view,
                    input: source,
                    start: int(3),
                    end: int(4),
                    region: 1,
                },
                K::OctetProjectEnd {
                    projection: view,
                    region: 1,
                },
                K::FieldProjectBegin {
                    output: buf(8),
                    record: source,
                    field: 0,
                    mode: ParameterMode::InOut,
                    region: 2,
                },
                K::FieldProjectEnd {
                    projection: buf(8),
                    region: 2,
                },
            ],
        );
        bad(
            &[own(buf(5))],
            &[],
            vec![
                K::OctetOperation {
                    operation: crate::octets::Operation::Decode,
                    input: buf(5),
                    indices: Vec::new(),
                    output: Some(buf(7)),
                },
                K::OctetOperation {
                    operation: crate::octets::Operation::TextLen,
                    input: buf(5),
                    indices: Vec::new(),
                    output: Some(int(6)),
                },
            ],
            "O100",
            "already moved",
        );
        bad(
            &[own(source), sc(int(3)), sc(int(4))],
            &[],
            vec![
                K::OctetProjectBegin {
                    output: view,
                    input: source,
                    start: int(3),
                    end: int(4),
                    region: 1,
                },
                K::BufferMove {
                    output: buf(9),
                    input: source,
                },
            ],
            "O101",
            "outstanding loans",
        );
        bad(
            &[own(source)],
            &[],
            vec![
                K::FieldProjectBegin {
                    output: buf(8),
                    record: source,
                    field: 0,
                    mode: ParameterMode::In,
                    region: 2,
                },
                K::FieldProjectEnd {
                    projection: buf(8),
                    region: 2,
                },
                K::FieldProjectEnd {
                    projection: buf(8),
                    region: 2,
                },
            ],
            "O100",
            "already moved",
        );
    }

    #[test]
    fn scope_kinds_keep_one_lexical_stack() {
        let enter = |region, parent| {
            K::Cpu(C::ScopeEnter {
                region,
                parent,
                limit: int(1),
                prefix: Vec::new(),
            })
        };
        let exit = |region| {
            K::Cpu(C::ScopeExit {
                region,
                prefix: Vec::new(),
                escaping: Vec::new(),
            })
        };
        ok(
            &[sc(int(1))],
            &[],
            vec![
                enter(1, None),
                enter(2, Some(1)),
                K::Cpu(C::ScopeDrain { region: 2 }),
                exit(2),
                exit(1),
            ],
        );
        bad(&[sc(int(1))], &[], vec![exit(1)], "O107", "innermost");
        bad(
            &[sc(int(1))],
            &[],
            vec![enter(0, None)],
            "O107",
            "not fresh",
        );
        bad(
            &[sc(int(1))],
            &[],
            vec![enter(1, None), enter(1, Some(1))],
            "O107",
            "not fresh",
        );
        bad(
            &[sc(int(1))],
            &[],
            vec![enter(1, None), enter(2, Some(7))],
            "O107",
            "lexical parent",
        );
        bad(
            &[],
            &[],
            vec![K::Cpu(C::ScopeDrain { region: 3 })],
            "O107",
            "inactive lexical scope",
        );
        bad(
            &[sc(int(1)), own(buf(2))],
            &[],
            vec![
                enter(1, None),
                drop(buf(2), false),
                K::Cpu(C::ScopeExit {
                    region: 1,
                    prefix: Vec::new(),
                    escaping: vec![buf(2)],
                }),
            ],
            "O100",
            "already moved",
        );
        ok(
            &[sc(int(1)), own(buf(2))],
            &[],
            vec![
                enter(1, None),
                K::Cpu(C::ScopeExit {
                    region: 1,
                    prefix: Vec::new(),
                    escaping: vec![buf(2)],
                }),
            ],
        );
    }

    #[test]
    fn scope_stack_disagreement_between_paths_is_refused() {
        let flag = Value {
            id: ValueId(1),
            ty: Type::Bool.into(),
        };
        let g = graph(vec![
            terminal_block(
                0,
                Vec::new(),
                Vec::new(),
                kir::Terminator::Branch {
                    condition: flag,
                    then_edge: edge(1, Vec::new()),
                    else_edge: edge(2, Vec::new()),
                },
            ),
            terminal_block(
                1,
                Vec::new(),
                vec![K::Cpu(C::ScopeEnter {
                    region: 1,
                    parent: None,
                    limit: int(2),
                    prefix: Vec::new(),
                })],
                kir::Terminator::Jump(edge(3, Vec::new())),
            ),
            terminal_block(
                2,
                Vec::new(),
                Vec::new(),
                kir::Terminator::Jump(edge(3, Vec::new())),
            ),
            terminal_block(3, Vec::new(), Vec::new(), trap()),
        ]);
        let mut budget = o::CursorBudget::new(100_000, 400_000, 16 * 1024 * 1024);
        let refused = walk_graph(&g, &[sc(flag), sc(int(2))], &[], &mut budget)
            .expect_err("paths with different scope stacks cannot join");
        assert_eq!(refused.code, "E0300");
        assert!(refused.message.starts_with("O200: "), "{refused:?}");
    }

    #[test]
    fn one_arm_consumption_makes_the_joined_owner_unavailable() {
        let flag = Value {
            id: ValueId(1),
            ty: Type::Bool.into(),
        };
        let arm = |id, body| {
            terminal_block(
                id,
                Vec::new(),
                body,
                kir::Terminator::Jump(edge(3, Vec::new())),
            )
        };
        let build = |after: Vec<K>| {
            graph(vec![
                terminal_block(
                    0,
                    Vec::new(),
                    Vec::new(),
                    kir::Terminator::Branch {
                        condition: flag,
                        then_edge: edge(1, Vec::new()),
                        else_edge: edge(2, Vec::new()),
                    },
                ),
                arm(1, vec![drop(buf(2), false)]),
                arm(2, Vec::new()),
                terminal_block(3, Vec::new(), after, trap()),
            ])
        };
        let pre = [sc(flag), own(buf(2))];
        let mut budget = o::CursorBudget::new(100_000, 400_000, 16 * 1024 * 1024);
        walk_graph(&build(Vec::new()), &pre, &[], &mut budget).expect("no later use");
        walk_graph(&build(vec![drop(buf(2), true)]), &pre, &[], &mut budget)
            .expect("a conditional end tolerates an owner that one arm already dropped");
        let refused = walk_graph(&build(vec![drop(buf(2), false)]), &pre, &[], &mut budget)
            .expect_err("only one arm still owns it");
        assert_eq!(refused.code, "E0300");
        assert!(refused.message.starts_with("O100: "), "{refused:?}");
    }

    #[test]
    fn region_retire_ends_owners_and_views_conditionally() {
        let retire = |values: Vec<(Value, kir::CpuRetirementKind)>| {
            K::Cpu(C::RegionRetire {
                boundary: kir::CpuLexicalBoundary::Function,
                inventory: values
                    .into_iter()
                    .map(|(value, kind)| kir::CpuRetirement {
                        value,
                        kind,
                        role: kir::CpuRetirementRole::Binding { node: 0 },
                    })
                    .collect(),
            })
        };
        ok(
            &[own(buf(1)), with(buf(2), Standing::Gone)],
            &[],
            vec![retire(vec![
                (buf(2), kir::CpuRetirementKind::Owner),
                (buf(1), kir::CpuRetirementKind::Owner),
            ])],
        );
        bad(
            &[own(buf(1))],
            &[],
            vec![
                K::ViewBorrow {
                    output: buf(2),
                    input: buf(1),
                    path: Vec::new(),
                    mode: ParameterMode::In,
                },
                retire(vec![(buf(1), kir::CpuRetirementKind::Owner)]),
            ],
            "O101",
            "before its live projections",
        );
        bad(
            &[with(buf(1), Standing::Shared)],
            &[],
            vec![retire(vec![(buf(1), kir::CpuRetirementKind::Owner)])],
            "O107",
            "borrowed input",
        );
    }

    #[test]
    fn capture_kinds_borrow_non_control_owners_inside_an_active_scope() {
        let acquire = |region, mode, input, output| {
            K::Cpu(C::CaptureAcquire {
                region,
                input_ordinal: 0,
                mode,
                input,
                output,
            })
        };
        ok(
            &[own(buf(1))],
            &[1],
            vec![
                acquire(1, ParameterMode::In, buf(1), buf(2)),
                K::Cpu(C::CaptureRelease {
                    input: buf(2),
                    conditional: false,
                }),
                drop(buf(1), false),
            ],
        );
        bad(
            &[own(buf(1))],
            &[],
            vec![acquire(1, ParameterMode::In, buf(1), buf(2))],
            "O107",
            "inactive lexical scope",
        );
        bad(
            &[own(buf(1))],
            &[1],
            vec![acquire(1, ParameterMode::Take, buf(1), buf(2))],
            "O107",
            "capture proxy",
        );
        bad(
            &[own(ctl(1))],
            &[1],
            vec![acquire(1, ParameterMode::In, ctl(1), ctl(2))],
            "O107",
            "capture proxy",
        );
        bad(
            &[own(buf(1))],
            &[1],
            vec![
                acquire(1, ParameterMode::In, buf(1), buf(2)),
                drop(buf(1), false),
            ],
            "O101",
            "outstanding loans",
        );
        bad(
            &[own(buf(1))],
            &[1],
            vec![
                acquire(1, ParameterMode::In, buf(1), buf(2)),
                K::Cpu(C::CaptureRelease {
                    input: buf(2),
                    conditional: false,
                }),
                K::Cpu(C::CaptureRelease {
                    input: buf(2),
                    conditional: false,
                }),
            ],
            "O100",
            "already moved",
        );
    }

    #[test]
    fn spawn_join_and_outcome_kinds_move_controls_linearly() {
        let spawn = |arguments, output| {
            K::Cpu(C::Spawn {
                region: 1,
                worker: worker("take_in"),
                arguments,
                output,
            })
        };
        ok(
            &[own(buf(1)), own(buf(2))],
            &[1],
            vec![
                spawn(vec![buf(1), buf(2)], ctl(3)),
                K::Cpu(C::Join {
                    input: ctl(3),
                    output: ctl(4),
                }),
                K::Cpu(C::OutcomeBoundary {
                    outcome: ctl(4),
                    inout_roots: Vec::new(),
                }),
                K::Cpu(C::OutcomeUnpack {
                    kind: CpuMatchKind::TaskOutcome,
                    alternative: 0,
                    input: ctl(4),
                    outputs: vec![buf(5), int(6)],
                }),
                K::Cpu(C::CaptureHandoff {
                    outcome: ctl(4),
                    captures: vec![buf(2)],
                    provisional_results: vec![buf(5)],
                    results: vec![buf(7)],
                }),
            ],
        );
        bad(
            &[with(buf(1), Standing::Shared), own(buf(2))],
            &[1],
            vec![spawn(vec![buf(1), buf(2)], ctl(3))],
            "O107",
            "borrowed input",
        );
        bad(
            &[own(buf(1)), own(buf(2))],
            &[],
            vec![spawn(vec![buf(1), buf(2)], ctl(3))],
            "O107",
            "inactive lexical scope",
        );
        bad(
            &[own(buf(1))],
            &[1],
            vec![spawn(vec![buf(1)], ctl(3))],
            "O107",
            "capture arity",
        );
        bad(
            &[own(buf(1)), own(buf(2))],
            &[1],
            vec![K::Cpu(C::Spawn {
                region: 1,
                worker: worker("absent"),
                arguments: vec![buf(1), buf(2)],
                output: ctl(3),
            })],
            "K001",
            "missing exact original CPU worker",
        );
        bad(
            &[own(ctl(3))],
            &[],
            vec![
                K::Cpu(C::Join {
                    input: ctl(3),
                    output: ctl(4),
                }),
                K::Cpu(C::Join {
                    input: ctl(3),
                    output: ctl(5),
                }),
            ],
            "O100",
            "already moved",
        );
        bad(
            &[own(ctl(4))],
            &[],
            vec![
                K::Cpu(C::OutcomeUnpack {
                    kind: CpuMatchKind::TaskOutcome,
                    alternative: 0,
                    input: ctl(4),
                    outputs: Vec::new(),
                }),
                K::Cpu(C::OutcomeBoundary {
                    outcome: ctl(4),
                    inout_roots: Vec::new(),
                }),
            ],
            "O100",
            "already moved",
        );
        bad(
            &[own(ctl(4)), own(buf(5))],
            &[],
            vec![K::Cpu(C::CaptureHandoff {
                outcome: ctl(4),
                captures: Vec::new(),
                provisional_results: vec![buf(5)],
                results: Vec::new(),
            })],
            "O107",
            "complete result pack",
        );
    }

    #[test]
    fn control_borrow_move_end_and_adopt_follow_view_semantics() {
        let borrow = |mode| {
            K::Cpu(C::ControlBorrow {
                input: ctl(1),
                output: ctl(2),
                mode,
            })
        };
        ok(
            &[own(ctl(1))],
            &[],
            vec![
                borrow(ParameterMode::In),
                K::Cpu(C::ControlMove {
                    input: ctl(2),
                    output: ctl(3),
                }),
                K::Cpu(C::ControlEnd {
                    input: ctl(3),
                    conditional: false,
                }),
                K::Cpu(C::ControlMove {
                    input: ctl(1),
                    output: ctl(4),
                }),
                K::Cpu(C::ControlEnd {
                    input: ctl(4),
                    conditional: false,
                }),
            ],
        );
        ok(
            &[own(ctl(1))],
            &[],
            vec![
                borrow(ParameterMode::InOut),
                K::Cpu(C::ControlAdopt { input: ctl(2) }),
            ],
        );
        bad(
            &[own(ctl(1))],
            &[],
            vec![
                borrow(ParameterMode::In),
                K::Cpu(C::ControlMove {
                    input: ctl(1),
                    output: ctl(4),
                }),
            ],
            "O101",
            "outstanding loans",
        );
        bad(
            &[own(ctl(1))],
            &[],
            vec![
                K::Cpu(C::ControlMove {
                    input: ctl(1),
                    output: ctl(4),
                }),
                borrow(ParameterMode::In),
            ],
            "O100",
            "already moved",
        );
        bad(
            &[own(ctl(1))],
            &[],
            vec![
                borrow(ParameterMode::InOut),
                K::Cpu(C::ControlAdopt { input: ctl(2) }),
                K::Cpu(C::ControlEnd {
                    input: ctl(1),
                    conditional: false,
                }),
            ],
            "O101",
            "outstanding loans",
        );
        bad(
            &[own(ctl(1))],
            &[],
            vec![K::Cpu(C::ControlAdopt { input: ctl(1) })],
            "O107",
            "not a live view",
        );
    }

    #[test]
    fn channel_kinds_use_endpoints_and_move_messages() {
        let new = |region| {
            K::Cpu(C::ChannelNew {
                region,
                payload: Type::BufferI64,
                capacity: int(1),
                sender: ctl(2),
                receiver: ctl(3),
            })
        };
        let op = |operation, endpoint, message, outputs| {
            K::Cpu(C::Channel {
                operation,
                payload: Type::BufferI64,
                endpoint,
                message,
                outputs,
            })
        };
        ok(
            &[sc(int(1)), own(buf(9))],
            &[1],
            vec![
                new(1),
                op(
                    CpuChannelOperation::Send,
                    ctl(2),
                    Some(buf(9)),
                    vec![ctl(4)],
                ),
                op(CpuChannelOperation::TryReceive, ctl(3), None, vec![ctl(5)]),
                op(CpuChannelOperation::SenderFork, ctl(2), None, vec![ctl(6)]),
                op(CpuChannelOperation::SenderClose, ctl(2), None, Vec::new()),
                op(CpuChannelOperation::ReceiverClose, ctl(3), None, Vec::new()),
            ],
        );
        bad(
            &[sc(int(1))],
            &[],
            vec![new(1)],
            "O107",
            "inactive lexical scope",
        );
        bad(
            &[own(ctl(2))],
            &[],
            vec![op(CpuChannelOperation::Send, ctl(2), None, vec![ctl(4)])],
            "O107",
            "message/output schema",
        );
        bad(
            &[own(ctl(2)), own(buf(9))],
            &[],
            vec![
                op(CpuChannelOperation::SenderClose, ctl(2), None, Vec::new()),
                op(
                    CpuChannelOperation::Send,
                    ctl(2),
                    Some(buf(9)),
                    vec![ctl(4)],
                ),
            ],
            "O100",
            "already moved",
        );
        bad(
            &[with(ctl(3), Standing::Shared)],
            &[],
            vec![op(CpuChannelOperation::Receive, ctl(3), None, vec![ctl(5)])],
            "O101",
            "borrowed permission",
        );
        bad(
            &[own(ctl(2)), own(buf(9))],
            &[],
            vec![
                op(
                    CpuChannelOperation::Send,
                    ctl(2),
                    Some(buf(9)),
                    vec![ctl(4)],
                ),
                op(
                    CpuChannelOperation::Send,
                    ctl(2),
                    Some(buf(9)),
                    vec![ctl(5)],
                ),
            ],
            "O100",
            "already moved",
        );
    }

    #[test]
    fn cancel_atomic_and_error_kinds_have_exact_rules() {
        ok(
            &[],
            &[1],
            vec![
                K::Cpu(C::FuelOnly),
                K::Cpu(C::Cancel { region: Some(1) }),
                K::Cpu(C::Cancel { region: None }),
                K::Cpu(C::WaitCancelled),
                K::Cpu(C::Cancelled { output: int(1) }),
                K::Cpu(C::Trap),
            ],
        );
        bad(
            &[],
            &[],
            vec![K::Cpu(C::Cancel { region: Some(1) })],
            "O107",
            "inactive lexical scope",
        );
        bad(
            &[],
            &[],
            vec![K::Cpu(C::Cancelled { output: buf(1) })],
            "K001",
            "not a declared scalar",
        );
        let atomic = |operation, arguments, outputs| {
            K::Cpu(C::Atomic {
                operation,
                scalar: Type::I64,
                scope: crate::cpu_atomic_contract::Scope::Process,
                order: None,
                failure_order: None,
                arguments,
                outputs,
            })
        };
        ok(
            &[sc(int(1))],
            &[],
            vec![
                atomic(CpuAtomicOperation::New, vec![int(1)], vec![buf(2)]),
                atomic(CpuAtomicOperation::Load, vec![buf(2)], vec![int(3)]),
                drop(buf(2), false),
            ],
        );
        bad(
            &[with(buf(2), Standing::Gone)],
            &[],
            vec![atomic(CpuAtomicOperation::Load, vec![buf(2)], vec![int(3)])],
            "O100",
            "already moved",
        );
        bad(
            &[own(buf(1))],
            &[],
            vec![atomic(CpuAtomicOperation::New, vec![buf(1)], vec![buf(2)])],
            "O107",
            "scalar position",
        );
        ok(
            &[own(ctl(1))],
            &[],
            vec![K::Cpu(C::ErrorPropagate { input: ctl(1) })],
        );
        bad(
            &[own(ctl(1))],
            &[],
            vec![
                K::Cpu(C::ErrorPropagate { input: ctl(1) }),
                K::Cpu(C::ErrorPropagate { input: ctl(1) }),
            ],
            "O100",
            "already moved",
        );
    }

    #[test]
    fn edges_move_owners_into_join_parameters_and_failures_keep_operands() {
        let owner = buf(1);
        let parameter = buf(2);
        let g = graph(vec![
            terminal_block(
                0,
                Vec::new(),
                Vec::new(),
                kir::Terminator::Jump(edge(1, vec![owner])),
            ),
            terminal_block(1, vec![parameter], vec![drop(parameter, false)], trap()),
        ]);
        let mut budget = o::CursorBudget::new(100_000, 400_000, 16 * 1024 * 1024);
        walk_graph(&g, &[own(owner)], &[], &mut budget)
            .expect("the owner moves into the parameter");
        let reused = graph(vec![
            terminal_block(
                0,
                Vec::new(),
                Vec::new(),
                kir::Terminator::Jump(edge(1, vec![owner])),
            ),
            terminal_block(1, vec![parameter], vec![drop(owner, false)], trap()),
        ]);
        let refused = walk_graph(&reused, &[own(owner)], &[], &mut budget)
            .expect_err("the old name is gone after the edge move");
        assert!(refused.message.starts_with("O100: "), "{refused:?}");
        let invoke = graph(vec![
            terminal_block(
                0,
                Vec::new(),
                Vec::new(),
                kir::Terminator::CpuInvoke {
                    operation: kir::Instruction {
                        kind: K::BufferMove {
                            output: parameter,
                            input: owner,
                        },
                        span: Span::default(),
                    },
                    normal: Some(edge(1, Vec::new())),
                    failed: edge(2, Vec::new()),
                    cancelled: None,
                    domain: edge(2, Vec::new()),
                },
            ),
            terminal_block(1, vec![parameter], vec![drop(parameter, false)], trap()),
            failure(2),
        ]);
        walk_graph(&invoke, &[own(owner)], &[], &mut budget)
            .expect("a failed invocation publishes no output and the moved owner stays reachable");
    }

    #[test]
    fn the_walk_spends_the_cursor_budget() {
        let g = graph(vec![terminal_block(
            0,
            Vec::new(),
            vec![drop(buf(1), false)],
            trap(),
        )]);
        let mut budget = o::CursorBudget::new(3, 400_000, 16 * 1024 * 1024);
        let exhausted = walk_graph(&g, &[own(buf(1))], &[], &mut budget)
            .expect_err("walking spends the action allowance");
        assert_eq!(exhausted.code, "O300");
    }

    #[test]
    fn actual_held_owners_refuse_consumption_but_allow_reads() {
        let g = |body| graph(vec![terminal_block(0, Vec::new(), body, trap())]);
        let mut budget = o::CursorBudget::new(100_000, 400_000, 16 * 1024 * 1024);
        let held = |g: &kir::Function, budget: &mut o::CursorBudget| {
            let context = crate::type_context::TypeContext::legacy();
            let workers = modes;
            let mut walk = DeclWalk {
                graph: g,
                context: &context,
                workers: &workers,
                first: 0,
                sorts: BTreeMap::new(),
                budget,
            };
            let mut initial = Flow::new(Vec::new());
            walk.sorts.insert(ValueId(1), buf(1).ty);
            initial.declare(
                ValueId(1),
                Some(Standing::from_actual(o::CpuActualStanding::Held)),
            );
            walk.declare_region(Span::default())?;
            walk.run(0, initial)
        };
        held(
            &g(vec![K::BufferLen {
                output: int(2),
                buffer: buf(1),
            }]),
            &mut budget,
        )
        .expect("a held owner can be read");
        let refused = held(&g(vec![drop(buf(1), false)]), &mut budget)
            .expect_err("a held owner cannot be consumed");
        assert!(refused.message.starts_with("O101: "), "{refused:?}");
    }
}
