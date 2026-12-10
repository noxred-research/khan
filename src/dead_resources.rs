//! Compiler-private ownership validation for source omitted from executable CFGs.
//! Prefix facts come exclusively from the successfully verified executable CFG;
//! this pass emits neither executable SSA values nor execution authority.
use crate::{
    ast::{Block, Node, NodeKind, ParameterMode, Type},
    check::Signature,
    kir::{self, SourceFunction, SourceLowering},
    ownership::{self as o, AccessKind, LoanKind, Op, Place, ResourceCursor, SourceEvent},
    source::{Diagnostic, Limits, Span},
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operand {
    Scalar,
    Resource(Place),
}
struct LivePermit {
    count: Rc<Cell<usize>>,
}
impl LivePermit {
    fn acquire(count: &Rc<Cell<usize>>, maximum: usize, span: Span) -> Result<Self, Diagnostic> {
        let next = count
            .get()
            .checked_add(1)
            .filter(|next| *next <= maximum)
            .ok_or_else(|| {
                error(
                    "O300",
                    "omitted-source live alternative/snapshot budget exceeded",
                    span,
                )
            })?;
        count.set(next);
        Ok(Self {
            count: Rc::clone(count),
        })
    }
}
impl Drop for LivePermit {
    fn drop(&mut self) {
        self.count.set(self.count.get() - 1);
    }
}
struct State {
    _permit: LivePermit,
    cursor: Box<ResourceCursor>,
    stack: Vec<Operand>,
    locals: BTreeMap<String, Operand>,
    // A structural terminal seen since the current loop's entry. This is not
    // the source type checker's Dead flag: omitted code can have a hypothetical
    // continuing iteration even though no executable path reaches it.
    terminal: bool,
    trap_epoch: u64,
    join_epochs: Vec<SourceJoinFrame>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct SourceJoinFrame {
    node: usize,
    epoch: u64,
    group: u64,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum SourceJoinCategory {
    Owner,
    Descriptor,
    View(LoanKind),
}
struct SourceJoinSlot {
    sources: Vec<Place>,
    destination: Place,
    category: SourceJoinCategory,
    loan: Option<o::LoanId>,
    move_owner: bool,
}
#[derive(Default)]
struct Alternatives {
    states: Vec<State>,
    // This is only a candidate index. Digest collisions always require exact
    // provenance and kernel equality before an alternative can be discarded.
    index: BTreeMap<[u8; 32], Vec<usize>>,
}
impl Alternatives {
    fn one(state: State) -> Self {
        Self {
            states: vec![state],
            index: BTreeMap::new(),
        }
    }
    fn len(&self) -> usize {
        self.states.len()
    }
    fn is_empty(&self) -> bool {
        self.states.is_empty()
    }
}
impl IntoIterator for Alternatives {
    type Item = State;
    type IntoIter = std::vec::IntoIter<State>;
    fn into_iter(self) -> Self::IntoIter {
        self.states.into_iter()
    }
}
impl<'a> IntoIterator for &'a mut Alternatives {
    type Item = &'a mut State;
    type IntoIter = std::slice::IterMut<'a, State>;
    fn into_iter(self) -> Self::IntoIter {
        // Any state mutation invalidates its previous candidate index.
        self.index.clear();
        self.states.iter_mut()
    }
}
#[derive(Clone, Copy)]
enum Disposition {
    Carry,
    Discard,
}
#[derive(Clone, Copy)]
struct ExitDemand {
    continuing: Disposition,
    terminal: Disposition,
    returns: bool,
}
impl ExitDemand {
    const CARRY: Self = Self {
        continuing: Disposition::Carry,
        terminal: Disposition::Carry,
        returns: false,
    };
    const DISCARD: Self = Self {
        continuing: Disposition::Discard,
        terminal: Disposition::Discard,
        returns: false,
    };
    const BACKEDGE: Self = Self {
        continuing: Disposition::Carry,
        terminal: Disposition::Discard,
        returns: false,
    };
    fn discarded(self, terminal: bool) -> bool {
        matches!(
            if terminal {
                self.terminal
            } else {
                self.continuing
            },
            Disposition::Discard
        )
    }
}
struct VariantCaseFrame {
    inputs: std::vec::IntoIter<State>,
    original: Option<State>,
    case: usize,
    output: Alternatives,
    live: bool,
    input_live: bool,
}
struct Paths {
    live: bool,
    dead: Alternatives,
}
struct Budget {
    work: usize,
    copied: usize,
    bytes: usize,
    max_work: usize,
    max_copied: usize,
    max_bytes: usize,
    max_alternatives: usize,
    max_stack: usize,
    max_locals: usize,
    max_depth: usize,
}
fn error(code: &'static str, message: impl Into<String>, span: Span) -> Diagnostic {
    if code.starts_with('O') && code != "O300" {
        Diagnostic::new("E0300", format!("{code}: {}", message.into()), span)
    } else {
        Diagnostic::new(code, message, span)
    }
}
impl Budget {
    fn new(limits: &Limits) -> Self {
        Self {
            work: 0,
            copied: 0,
            bytes: 0,
            max_work: limits.max_steps.min(1_000_000),
            max_copied: limits.max_steps.saturating_mul(16).min(16_000_000),
            max_bytes: limits
                .max_source_bytes
                .saturating_mul(16)
                .min(64 * 1024 * 1024),
            max_alternatives: limits.max_steps.min(256),
            max_stack: limits.max_stack_items.min(65_536),
            max_locals: limits.max_locals.min(65_536),
            max_depth: limits.max_depth.min(256),
        }
    }
    fn charge(
        &mut self,
        work: usize,
        copied: usize,
        bytes: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let totals = self
            .work
            .checked_add(work)
            .zip(self.copied.checked_add(copied))
            .zip(self.bytes.checked_add(bytes));
        let Some(((work, copied), bytes)) = totals else {
            return Err(error(
                "O300",
                "omitted-source resource accounting overflow",
                span,
            ));
        };
        for (dimension, used, maximum) in [
            ("work", work, self.max_work),
            ("copied provenance entries", copied, self.max_copied),
            ("cumulative name/input bytes", bytes, self.max_bytes),
        ] {
            if used > maximum {
                return Err(error(
                    "O300",
                    format!(
                        "omitted-source resource {dimension} budget exceeded ({used} > {maximum})"
                    ),
                    span,
                ));
            }
        }
        self.work = work;
        self.copied = copied;
        self.bytes = bytes;
        Ok(())
    }
    fn name_lookup(&mut self, items: usize, name: &str, span: Span) -> Result<(), Diagnostic> {
        // Logical balanced-tree lookup units; these are compiler work/name
        // accounting, not a wall-clock or physical memory claim.
        let units = if items == 0 {
            1
        } else {
            items.ilog2() as usize + 1
        };
        self.charge(units, 0, name.len().saturating_mul(units), span)
    }
    fn state_copy(&mut self, state: &State, span: Span) -> Result<(), Diagnostic> {
        let bytes = state
            .locals
            .keys()
            .try_fold(0usize, |n, key| n.checked_add(key.len()))
            .ok_or_else(|| error("O300", "omitted-source binding name size overflow", span))?;
        self.charge(
            state.join_epochs.len(),
            state.join_epochs.len(),
            state
                .join_epochs
                .len()
                .saturating_mul(std::mem::size_of::<SourceJoinFrame>()),
            span,
        )?;
        self.charge(
            1,
            state.locals.len().saturating_add(state.stack.len()),
            bytes,
            span,
        )
    }
    fn state_compare(&mut self, left: &State, right: &State, span: Span) -> Result<(), Diagnostic> {
        let entries = left
            .locals
            .len()
            .saturating_add(right.locals.len())
            .saturating_add(left.stack.len())
            .saturating_add(right.stack.len());
        self.charge(
            left.join_epochs
                .len()
                .saturating_add(right.join_epochs.len()),
            0,
            0,
            span,
        )?;
        self.charge(entries.saturating_add(1), 0, 0, span)?;
        let bytes = left
            .locals
            .keys()
            .chain(right.locals.keys())
            .try_fold(0usize, |n, key| n.checked_add(key.len()))
            .ok_or_else(|| error("O300", "omitted-source comparison name size overflow", span))?;
        self.charge(0, 0, bytes, span)
    }
    fn push(
        &mut self,
        stack: &mut Vec<Operand>,
        value: Operand,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if stack.len() >= self.max_stack {
            return Err(error(
                "O300",
                "omitted-source operand stack budget exceeded",
                span,
            ));
        }
        self.charge(1, 1, std::mem::size_of::<Operand>(), span)?;
        stack.push(value);
        Ok(())
    }
}
struct Validator<'a> {
    mapping: &'a SourceFunction<'a>,
    places: &'a BTreeMap<kir::ValueId, Place>,
    signatures: &'a BTreeMap<String, Signature>,
    function_indices: &'a BTreeMap<String, usize>,
    budget: &'a mut Budget,
    cursor_budget: &'a mut o::CursorBudget,
    resource_limits: &'a o::VerificationLimits,
    type_context: &'a crate::type_context::TypeContext,
    shared: Option<&'a crate::shared_source_types::SharedAffineAuthority<'a>>,
    region_table: Option<&'a Rc<crate::source_regions::Table>>,
    returned_loans: bool,
    retained: BTreeMap<Place, LoanKind>,
    input_places: Vec<Option<Place>>,
    visited: BTreeSet<usize>,
    next_place: u32,
    next_loan: u32,
    next_event: u32,
    loop_depth: usize,
    active_ifs: Vec<(usize, u64)>,
    live_states: Rc<Cell<usize>>,
    continues: Vec<bool>,
}
impl State {
    fn named(&self, place: Place) -> bool {
        self.locals
            .values()
            .any(|operand| *operand == Operand::Resource(place))
    }
    fn pop(&mut self) -> Operand {
        // The checker retains a scalar-only missing-operand floor. An omitted
        // operand never carries a place or ownership capability.
        self.stack.pop().unwrap_or(Operand::Scalar)
    }
}
impl<'a> Validator<'a> {
    fn shared_outcome(
        &mut self,
        node: &Node,
        id: usize,
        state: &mut State,
    ) -> Result<(), Diagnostic> {
        let NodeKind::SharedMatch {
            operation,
            family,
            payload,
            ..
        } = &node.kind
        else {
            unreachable!()
        };
        let authority = self.shared.ok_or_else(|| {
            error(
                "K006",
                "shared match lacks original-source authority",
                node.span,
            )
        })?;
        let (_, outcome, _) = crate::check::shared_match_descriptor(
            self.type_context,
            *operation,
            *family,
            *payload,
            node.span,
        )?;
        let Operand::Resource(from) = state.pop() else {
            return Err(error(
                "O100",
                "shared match lacks live input obligation",
                node.span,
            ));
        };
        let to = self.place(node.span)?;
        let outcome = authority.outcome_shape(outcome)?.clone();
        self.apply(
            state,
            if *operation == crate::ast::SharedMatchOperation::Upgrade {
                Op::SharedUpgrade { from, to, outcome }
            } else {
                Op::SharedUnwrap { from, to, outcome }
            },
            id,
            node.span,
        )?;
        self.budget
            .push(&mut state.stack, Operand::Resource(to), node.span)
    }

    fn shared_operation(
        &mut self,
        node: &Node,
        id: usize,
        state: &mut State,
    ) -> Result<(), Diagnostic> {
        use crate::ast::SharedOperation::*;
        let NodeKind::SharedOperation {
            operation,
            family,
            payload,
        } = &node.kind
        else {
            unreachable!()
        };
        let authority = self.shared.ok_or_else(|| {
            error(
                "K006",
                "shared operation lacks original-source authority",
                node.span,
            )
        })?;
        let (input_ty, output_ty) = crate::check::shared_operation_types(
            self.type_context,
            *operation,
            *family,
            *payload,
            node.span,
        )?;
        let input = input_ty.map(|_| state.pop());
        let from = input.and_then(|operand| match operand {
            Operand::Resource(place) => Some(place),
            _ => None,
        });
        let output = if output_ty.is_some_and(|ty| kir::is_owner(self.type_context, ty)) {
            Some(self.place(node.span)?)
        } else {
            None
        };
        let required = || {
            from.ok_or_else(|| {
                error(
                    "O100",
                    "shared operation lacks live owner provenance",
                    node.span,
                )
            })
        };
        let op = match operation {
            New => Op::SharedNew {
                from,
                to: output.expect("strong output"),
                region: if from.is_some() {
                    o::Region::SOURCE_INHERIT
                } else {
                    o::Region(0)
                },
                shape: authority.shape(output_ty.unwrap())?.clone(),
                payload: authority.ownership_contract(input_ty.unwrap())?.clone(),
            },
            Empty => Op::WeakEmpty {
                place: output.unwrap(),
                region: o::Region(0),
                shape: authority.shape(output_ty.unwrap())?.clone(),
            },
            Retain
                if matches!(
                    family,
                    crate::type_context::SharedHandleFamily::LocalWeak
                        | crate::type_context::SharedHandleFamily::AtomicWeak
                ) =>
            {
                Op::WeakRetain {
                    from: required()?,
                    to: output.unwrap(),
                    shape: authority.shape(output_ty.unwrap())?.clone(),
                }
            }
            Retain => Op::SharedRetain {
                from: required()?,
                to: output.unwrap(),
                shape: authority.shape(output_ty.unwrap())?.clone(),
            },
            Downgrade => Op::SharedDowngrade {
                from: required()?,
                to: output.unwrap(),
                shape: authority.shape(output_ty.unwrap())?.clone(),
            },
            Drop => Op::SharedDrop { place: required()? },
            Payload if output.is_none() => Op::Access {
                place: required()?,
                kind: AccessKind::Read,
            },
            Payload => {
                let from = required()?;
                if !state.named(from) && !self.retained.contains_key(&from) {
                    return Err(error(
                        "RL010",
                        "shared payload view needs a named strong input",
                        node.span,
                    ));
                }
                let to = output.unwrap();
                let region = state
                    .cursor
                    .source_child_loan_region(from, self.cursor_budget)
                    .map_err(|e| error(e.code, e.message, node.span))?;
                let loan = self.loan(node.span)?;
                self.retained.insert(to, LoanKind::Shared);
                Op::SharedPayloadBorrow {
                    from,
                    to,
                    loan,
                    region,
                    projection: authority
                        .payload_projection(input_ty.unwrap())
                        .ok_or_else(|| {
                            error("RL004", "unsupported shared payload view", node.span)
                        })?
                        .clone(),
                }
            }
        };
        self.apply(state, op, id, node.span)?;
        if output_ty.is_some() {
            self.budget.push(
                &mut state.stack,
                output.map_or(Operand::Scalar, Operand::Resource),
                node.span,
            )?;
        }
        Ok(())
    }

    fn fork(&mut self, state: &State, span: Span) -> Result<State, Diagnostic> {
        let permit = LivePermit::acquire(&self.live_states, self.budget.max_alternatives, span)?;
        self.budget.state_copy(state, span)?;
        self.budget
            .charge(1, 1, std::mem::size_of::<ResourceCursor>(), span)?;
        let cursor = state
            .cursor
            .fork(self.cursor_budget)
            .map_err(|e| error(e.code, e.message, span))?;
        let mut join_epochs = Vec::new();
        join_epochs
            .try_reserve_exact(state.join_epochs.len())
            .map_err(|_| error("O300", "source branch frame copy failed", span))?;
        join_epochs.extend_from_slice(&state.join_epochs);
        Ok(State {
            _permit: permit,
            cursor: Box::new(cursor),
            stack: state.stack.clone(),
            locals: state.locals.clone(),
            terminal: state.terminal,
            trap_epoch: state.trap_epoch,
            join_epochs,
        })
    }
    fn place(&mut self, span: Span) -> Result<Place, Diagnostic> {
        self.budget
            .charge(1, 1, std::mem::size_of::<Place>(), span)?;
        let id = self.next_place;
        self.next_place = id
            .checked_add(1)
            .ok_or_else(|| error("O300", "omitted-source place namespace exhausted", span))?;
        Ok(Place(id))
    }
    fn loan(&mut self, span: Span) -> Result<o::LoanId, Diagnostic> {
        self.budget
            .charge(1, 1, std::mem::size_of::<o::LoanId>(), span)?;
        let id = self.next_loan;
        if id >= o::HIDDEN_LOAN_BASE {
            return Err(error(
                "O300",
                "omitted-source ordinary loan namespace exhausted",
                span,
            ));
        }
        self.next_loan = id
            .checked_add(1)
            .ok_or_else(|| error("O300", "omitted-source loan namespace exhausted", span))?;
        Ok(o::LoanId(id))
    }
    fn copy_loan_path(
        &mut self,
        path: &[crate::ast::LoanPathStep],
        span: Span,
    ) -> Result<Vec<usize>, Diagnostic> {
        self.budget.charge(
            path.len().saturating_add(1),
            path.len(),
            path.len().saturating_mul(std::mem::size_of::<usize>()),
            span,
        )?;
        let mut copy = Vec::new();
        copy.try_reserve_exact(path.len())
            .map_err(|_| error("O300", "omitted loan path reservation failed", span))?;
        for step in path {
            let crate::ast::LoanPathStep::RecordField(field) = step else {
                return Err(error(
                    "RL005",
                    "shared payload returned paths are unsupported",
                    span,
                ));
            };
            copy.push(*field);
        }
        Ok(copy)
    }
    fn source_event(&mut self, node: usize, span: Span) -> Result<SourceEvent, Diagnostic> {
        self.budget.charge(1, 0, 0, span)?;
        let event = self.next_event;
        self.next_event = event
            .checked_add(1)
            .ok_or_else(|| error("O300", "omitted-source action namespace exhausted", span))?;
        Ok(SourceEvent {
            node: node as u64,
            event,
        })
    }
    fn apply(
        &mut self,
        state: &mut State,
        op: Op,
        node: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.shared.is_some() {
            self.budget.charge(1, 0, 0, span)?;
            let expected = self.region_table.ok_or_else(|| {
                error(
                    "O107",
                    "omitted source operation lacks a sealed relation table",
                    span,
                )
            })?;
            if expected.phase != crate::source_regions::Phase::Sealed
                || !state
                    .cursor
                    .source_region_table()
                    .is_some_and(|actual| Rc::ptr_eq(actual, expected))
            {
                return Err(error(
                    "O107",
                    "omitted source cursor belongs to a different or unsealed relation table",
                    span,
                ));
            }
        }
        let event = self.source_event(node, span)?;
        state
            .cursor
            .apply_source(&op, event, self.resource_limits, self.cursor_budget)
            .map_err(|e| error(e.code, e.message, span))
    }

    fn mark_nonreturn(&mut self, state: &mut State, span: Span) -> Result<(), Diagnostic> {
        if state.cursor.source_may_return() {
            return Err(error(
                "O107",
                "source bottom requires a checked nonreturn cursor",
                span,
            ));
        }
        self.budget.charge(1, 0, 0, span)?;
        // These are logical source bindings, not kernel allocations. A callee
        // with no normal exit creates none of its declared output owners.
        state.stack.clear();
        state.locals.clear();
        state.terminal = true;
        if self.returned_loans {
            state.trap_epoch = state
                .trap_epoch
                .checked_add(1)
                .ok_or_else(|| error("O300", "omitted nonreturn epoch exhausted", span))?;
        }
        Ok(())
    }

    fn check_nonreturn_type(&mut self, ty: Type, span: Span) -> Result<(), Diagnostic> {
        self.budget.charge(1, 0, 0, span)?;
        self.shared
            .ok_or_else(|| error("O107", "source bottom lacks original type authority", span))?
            .validate_type(ty)
    }

    /// A sealed bottom cursor authorizes typed-AST coverage, never hypothetical
    /// owner values. Exact source membership and concrete contracts still get
    /// checked, including nested omitted bodies and unelaborated generic forms.
    fn check_nonreturn_block(
        &mut self,
        nodes: &'a [Node],
        cursor: &ResourceCursor,
        depth: usize,
    ) -> Result<(), Diagnostic> {
        let span = nodes.first().map_or(Span::default(), |node| node.span);
        let table = self
            .region_table
            .ok_or_else(|| error("O107", "source bottom lacks a sealed relation arena", span))?;
        if cursor.source_may_return()
            || table.phase != crate::source_regions::Phase::Sealed
            || !cursor
                .source_region_table()
                .is_some_and(|actual| Rc::ptr_eq(actual, table))
        {
            return Err(error(
                "O107",
                "source bottom cursor has foreign or returning authority",
                span,
            ));
        }
        if depth >= self.budget.max_depth {
            return Err(error(
                "O300",
                "omitted-source nesting budget exceeded",
                span,
            ));
        }
        for node in nodes {
            self.budget.charge(1, 1, 0, node.span)?;
            self.visited.insert(self.mapping.node_id(node)?);
            match &node.kind {
                NodeKind::Cpu(_) => {
                    return Err(error(
                        "K006",
                        "CPU source requires a separate resource proof; omitted CPU operations cannot use data resource validation",
                        node.span,
                    ));
                }
                NodeKind::If {
                    then_body,
                    else_body,
                } => {
                    self.check_nonreturn_block(then_body, cursor, depth + 1)?;
                    self.check_nonreturn_block(else_body, cursor, depth + 1)?;
                }
                NodeKind::While { condition, body } => {
                    self.check_nonreturn_block(condition, cursor, depth + 1)?;
                    self.check_nonreturn_block(body, cursor, depth + 1)?;
                }
                NodeKind::FieldWith {
                    record_type,
                    field,
                    body,
                    ..
                } => {
                    self.check_nonreturn_type(*record_type, node.span)?;
                    if kir::record_field_type(self.type_context, *record_type, *field).is_none() {
                        return Err(error(
                            "RL005",
                            "source bottom references an unknown record field",
                            node.span,
                        ));
                    }
                    self.check_nonreturn_block(body, cursor, depth + 1)?;
                }
                NodeKind::OctetWith { body, .. } => {
                    self.check_nonreturn_block(body, cursor, depth + 1)?;
                }
                NodeKind::VariantMatch { union_type, arms } => {
                    self.check_nonreturn_type(*union_type, node.span)?;
                    for (tag, body) in arms {
                        self.type_context
                            .affine_variant_payload_type(*union_type, *tag)
                            .map_err(|e| error("K006", e.to_string(), node.span))?;
                        self.check_nonreturn_block(body, cursor, depth + 1)?;
                    }
                }
                NodeKind::SharedMatch {
                    operation,
                    family,
                    payload,
                    success_body,
                    failure_body,
                } => {
                    let (input, outcome, success) = crate::check::shared_match_descriptor(
                        self.type_context,
                        *operation,
                        *family,
                        *payload,
                        node.span,
                    )?;
                    for ty in [input, outcome, success] {
                        self.check_nonreturn_type(ty, node.span)?;
                    }
                    self.check_nonreturn_block(success_body, cursor, depth + 1)?;
                    self.check_nonreturn_block(failure_body, cursor, depth + 1)?;
                }
                NodeKind::SharedOperation {
                    operation,
                    family,
                    payload,
                } => {
                    let (input, output) = crate::check::shared_operation_types(
                        self.type_context,
                        *operation,
                        *family,
                        *payload,
                        node.span,
                    )?;
                    for ty in input.into_iter().chain(output) {
                        self.check_nonreturn_type(ty, node.span)?;
                    }
                }
                NodeKind::FieldBorrow {
                    record_type, field, ..
                }
                | NodeKind::FieldAction {
                    record_type, field, ..
                }
                | NodeKind::RecordGet { record_type, field } => {
                    self.check_nonreturn_type(*record_type, node.span)?;
                    if kir::record_field_type(self.type_context, *record_type, *field).is_none() {
                        return Err(error(
                            "RL005",
                            "source bottom references an unknown record field",
                            node.span,
                        ));
                    }
                }
                NodeKind::RecordNew(ty) => self.check_nonreturn_type(*ty, node.span)?,
                NodeKind::VariantNew {
                    union_type,
                    variant,
                }
                | NodeKind::VariantTest {
                    union_type,
                    variant,
                }
                | NodeKind::VariantPayload {
                    union_type,
                    variant,
                } => {
                    self.check_nonreturn_type(*union_type, node.span)?;
                    self.type_context
                        .affine_variant_payload_type(*union_type, *variant)
                        .map_err(|e| error("K006", e.to_string(), node.span))?;
                }
                NodeKind::GenericCall { .. }
                | NodeKind::FieldActionExpr { .. }
                | NodeKind::RecordNewExpr(_)
                | NodeKind::VariantNewExpr { .. }
                | NodeKind::VariantMatchExpr { .. }
                | NodeKind::RecordGetExpr { .. }
                | NodeKind::FieldBorrowExpr { .. }
                | NodeKind::FieldWithExpr { .. } => {
                    return Err(error(
                        "G901",
                        "unelaborated generic source reached bottom validation",
                        node.span,
                    ));
                }
                NodeKind::ForeignCall(name) => {
                    self.budget
                        .name_lookup(self.signatures.len(), name, node.span)?;
                    if !self.signatures.contains_key(name)
                        || !self.function_indices.contains_key(name)
                    {
                        return Err(error(
                            "K001",
                            "source bottom call lacks checked concrete source authority",
                            node.span,
                        ));
                    }
                }
                // Remaining leaves already belong to the immutable checked
                // source. They have no executable operands on this bottom path.
                _ => {}
            }
        }
        Ok(())
    }
    fn move_place(
        &mut self,
        state: &mut State,
        from: Place,
        node: usize,
        span: Span,
    ) -> Result<Place, Diagnostic> {
        let to = self.place(span)?;
        let operation = if let Some(kind) = self.retained.get(&from).copied() {
            self.retained.insert(to, kind);
            Op::ViewMove { from, to, kind }
        } else {
            Op::Move { from, to }
        };
        self.apply(state, operation, node, span)?;
        Ok(to)
    }
    fn drop_place(
        &mut self,
        state: &mut State,
        place: Place,
        conditional: bool,
        node: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.retained.contains_key(&place) {
            self.apply(state, Op::EndView { place, conditional }, node, span)?;
        } else {
            self.apply(
                state,
                if conditional {
                    Op::DropIfLive { place }
                } else {
                    Op::Drop { place }
                },
                node,
                span,
            )?;
        }
        Ok(())
    }
    fn check_dead_results(
        &mut self,
        state: &State,
        node: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !state.cursor.source_may_return() {
            return Ok(());
        }
        let function = self.mapping.function;
        if !self.returned_loans || state.stack.len() != function.outputs.len() {
            return Ok(());
        }
        let mut candidate = self.fork(state, span)?;
        let mut results = Vec::new();
        let mut source_results = Vec::new();
        let mut source_result_ordinals = Vec::new();
        let mut owned_results = Vec::new();
        for (index, (ty, relation)) in function
            .outputs
            .iter()
            .zip(&function.result_loans)
            .enumerate()
        {
            let ty = crate::check::data_sort(*ty, span)?;
            if !kir::is_owner(self.type_context, ty) {
                continue;
            }
            let Operand::Resource(actual) = state.stack[index] else {
                continue;
            };
            if let Some(relation) = relation {
                let kind = if relation.mode == ParameterMode::In {
                    LoanKind::Shared
                } else {
                    LoanKind::Exclusive
                };
                let output = self.place(span)?;
                if self.retained.contains_key(&actual) {
                    self.apply(
                        &mut candidate,
                        Op::ViewMove {
                            from: actual,
                            to: output,
                            kind,
                        },
                        node,
                        span,
                    )?;
                } else {
                    let loan = self.loan(span)?;
                    self.apply(
                        &mut candidate,
                        Op::ViewBorrow {
                            from: actual,
                            to: output,
                            path: Vec::new(),
                            loan,
                            kind,
                            region: o::Region(0),
                        },
                        node,
                        span,
                    )?;
                }
                let input = self
                    .input_places
                    .get(relation.input)
                    .copied()
                    .flatten()
                    .ok_or_else(|| {
                        error(
                            "RL003",
                            "omitted borrowed result has no verified input place",
                            span,
                        )
                    })?;
                if let Some(authority) = self.shared {
                    self.budget.charge(2, 2, 136, span)?;
                    source_results
                        .try_reserve(1)
                        .and_then(|_| source_result_ordinals.try_reserve(1))
                        .map_err(|_| {
                            error("O300", "omitted borrowed ordinal reservation failed", span)
                        })?;
                    source_result_ordinals.push(index);
                    source_results.push((
                        output,
                        relation.input,
                        input,
                        authority
                            .result_projection(self.function_indices[&function.name], index)?,
                        kind,
                    ));
                } else {
                    results
                        .try_reserve(1)
                        .map_err(|_| error("O300", "omitted result reservation failed", span))?;
                    results.push((
                        output,
                        input,
                        self.copy_loan_path(&relation.path, span)?,
                        kind,
                    ));
                }
            } else if candidate.cursor.is_borrowed(actual) {
                return Err(error(
                    "RL001",
                    "omitted borrowed result requires an explicit input relationship",
                    span,
                ));
            } else {
                let output = self.place(span)?;
                self.apply(
                    &mut candidate,
                    Op::Move {
                        from: actual,
                        to: output,
                    },
                    node,
                    span,
                )?;
                if let Some(authority) = self.shared {
                    owned_results.push((index, output, authority.ownership_contract(ty)?.clone()));
                } else {
                    self.apply(
                        &mut candidate,
                        Op::TransferOut { place: output },
                        node,
                        span,
                    )?;
                }
            }
        }
        if self.shared.is_some() {
            if !source_results.is_empty() {
                self.budget.charge(1, 1, 128, span)?;
                self.apply(
                    &mut candidate,
                    Op::ReturnSourceBorrowedResults {
                        contract: o::SourceBorrowedResultExit::new(source_results)
                            .with_result_ordinals(source_result_ordinals),
                    },
                    node,
                    span,
                )?;
            }
            self.apply(
                &mut candidate,
                Op::ReturnSourceOwnedResults {
                    contract: o::SourceOwnedResultExit::new(owned_results),
                },
                node,
                span,
            )?;
        }
        if !results.is_empty() {
            self.apply(
                &mut candidate,
                Op::ReturnBorrowedResults {
                    contract: o::BorrowedResultExit::new(results),
                },
                node,
                span,
            )?;
        }
        Ok(())
    }
    fn named(&mut self, state: &State, place: Place, span: Span) -> Result<bool, Diagnostic> {
        self.budget
            .charge(state.locals.len().saturating_add(1), 0, 0, span)?;
        Ok(state.named(place))
    }
    fn drop_temporary(
        &mut self,
        state: &mut State,
        place: Place,
        node: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !self.named(state, place, span)?
            && (!state.cursor.is_borrowed(place) || self.retained.contains_key(&place))
        {
            self.drop_place(state, place, false, node, span)?;
        }
        Ok(())
    }
    fn abandon_stack(
        &mut self,
        state: &mut State,
        node: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        while let Some(value) = state.stack.pop() {
            if let Operand::Resource(place) = value
                && !self.named(state, place, span)?
                && (!state.cursor.is_borrowed(place) || self.retained.contains_key(&place))
            {
                self.drop_place(state, place, true, node, span)?;
            }
        }
        Ok(())
    }
    fn reset_stack(
        &mut self,
        state: &mut State,
        node: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.abandon_stack(state, node, span)?;
        state.terminal = true;
        if self.returned_loans {
            state.trap_epoch = state
                .trap_epoch
                .checked_add(1)
                .ok_or_else(|| error("O300", "omitted trap epoch exhausted", span))?;
        }
        Ok(())
    }
    fn seed(&mut self, node: usize, span: Span) -> Result<State, Diagnostic> {
        self.seed_control(node, span, false)
    }
    fn seed_control(
        &mut self,
        node: usize,
        span: Span,
        variant: bool,
    ) -> Result<State, Diagnostic> {
        let checkpoint = (if variant {
            &self.mapping.variant_entries
        } else {
            &self.mapping.traps
        })
        .get(&node)
        .ok_or_else(|| {
            error(
                "K001",
                "omitted-source region lacks a real trap checkpoint",
                span,
            )
        })?;
        let permit = LivePermit::acquire(&self.live_states, self.budget.max_alternatives, span)?;
        self.budget
            .charge(checkpoint.cleanup_owned.len().saturating_add(1), 0, 0, span)?;
        for value in &checkpoint.cleanup_owned {
            kir::data_sort(value.ty, span)?;
            if !kir::is_owner(self.type_context, value.ty) || !self.places.contains_key(&value.id) {
                return Err(error(
                    "K001",
                    "trap cleanup inventory has no verified resource provenance",
                    span,
                ));
            }
        }
        let local_bytes = checkpoint
            .locals
            .keys()
            .try_fold(0usize, |n, key| n.checked_add(key.len()))
            .ok_or_else(|| error("O300", "checkpoint binding name size overflow", span))?;
        self.budget.charge(
            1,
            checkpoint
                .locals
                .len()
                .saturating_add(checkpoint.stack.len()),
            local_bytes,
            span,
        )?;
        let cursor = checkpoint
            .cursor
            .fork(self.cursor_budget)
            .map_err(|e| error(e.code, e.message, span))?;
        let may_return = cursor.source_may_return();
        for (place, kind, _) in cursor.retained_views() {
            self.retained.insert(place, kind);
        }
        if let Some(maximum) = cursor.max_public_loan_id() {
            self.next_loan = self.next_loan.max(
                maximum
                    .0
                    .checked_add(1)
                    .ok_or_else(|| error("O300", "checkpoint loan namespace exhausted", span))?,
            );
        }
        self.budget
            .charge(1, 1, std::mem::size_of::<ResourceCursor>(), span)?;
        let operand = |value: &kir::Value| -> Result<Operand, Diagnostic> {
            let ty = kir::data_sort(value.ty, span)?;
            if kir::is_owner(self.type_context, ty) {
                self.places
                    .get(&value.id)
                    .copied()
                    .map(Operand::Resource)
                    .ok_or_else(|| {
                        error(
                            "K001",
                            "source checkpoint resource has no verified SSA alias place",
                            span,
                        )
                    })
            } else {
                Ok(Operand::Scalar)
            }
        };
        let locals = if may_return {
            checkpoint
                .locals
                .iter()
                .map(|(name, value)| Ok((name.clone(), operand(value)?)))
                .collect::<Result<_, Diagnostic>>()?
        } else {
            BTreeMap::new()
        };
        let stack = if may_return {
            checkpoint
                .stack
                .iter()
                .map(operand)
                .collect::<Result<_, Diagnostic>>()?
        } else {
            Vec::new()
        };
        self.budget.charge(
            self.active_ifs.len(),
            self.active_ifs.len(),
            self.active_ifs
                .len()
                .saturating_mul(std::mem::size_of::<SourceJoinFrame>()),
            span,
        )?;
        let mut join_epochs = Vec::new();
        join_epochs
            .try_reserve_exact(self.active_ifs.len())
            .map_err(|_| {
                error(
                    "O300",
                    "source checkpoint branch frame reservation failed",
                    span,
                )
            })?;
        join_epochs.extend(self.active_ifs.iter().map(|(node, group)| SourceJoinFrame {
            node: *node,
            epoch: 0,
            group: *group,
        }));
        let mut state = State {
            _permit: permit,
            cursor: Box::new(cursor),
            locals,
            stack,
            terminal: !variant || !may_return,
            trap_epoch: 0,
            join_epochs,
        };
        if !may_return {
            self.mark_nonreturn(&mut state, span)?;
        } else if !variant {
            self.reset_stack(&mut state, node, span)?;
        }
        Ok(state)
    }
    fn fingerprint(&mut self, state: &State, span: Span) -> Result<[u8; 32], Diagnostic> {
        let entries = state
            .stack
            .len()
            .saturating_add(state.locals.len())
            .saturating_add(state.join_epochs.len());
        self.budget.charge(entries.saturating_add(1), 0, 0, span)?;
        let bytes = state
            .locals
            .keys()
            .try_fold(0usize, |n, key| n.checked_add(key.len()))
            .ok_or_else(|| {
                error(
                    "O300",
                    "omitted-source fingerprint name size overflow",
                    span,
                )
            })?;
        self.budget.charge(0, 0, bytes, span)?;
        let cursor = state
            .cursor
            .fingerprint(self.cursor_budget)
            .map_err(|e| error(e.code, e.message, span))?;
        let mut hash = Sha256::new();
        hash.update(b"khan-omitted-resource-alternative-v2");
        hash.update(cursor);
        hash.update([u8::from(state.terminal)]);
        hash.update(state.trap_epoch.to_le_bytes());
        hash.update((state.join_epochs.len() as u64).to_le_bytes());
        for frame in &state.join_epochs {
            hash.update((frame.node as u64).to_le_bytes());
            hash.update(frame.epoch.to_le_bytes());
            hash.update(frame.group.to_le_bytes());
        }
        hash.update((state.stack.len() as u64).to_le_bytes());
        let hash_operand = |hash: &mut Sha256, operand: Operand| match operand {
            Operand::Scalar => hash.update([0]),
            Operand::Resource(place) => {
                hash.update([1]);
                hash.update(place.0.to_le_bytes());
            }
        };
        for operand in &state.stack {
            hash_operand(&mut hash, *operand);
        }
        hash.update((state.locals.len() as u64).to_le_bytes());
        for (name, operand) in &state.locals {
            hash.update((name.len() as u64).to_le_bytes());
            hash.update(name.as_bytes());
            hash_operand(&mut hash, *operand);
        }
        Ok(hash.finalize().into())
    }
    fn merge<I: IntoIterator<Item = State>>(
        &mut self,
        target: &mut Alternatives,
        incoming: I,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if target.index.is_empty() && !target.states.is_empty() {
            // Mutable traversal clears the index. Rebuild it once, only when
            // that set becomes a merge target again; keys never attest equality.
            for index in 0..target.states.len() {
                let fingerprint = self.fingerprint(&target.states[index], span)?;
                self.budget.charge(1, 1, 64, span)?;
                target.index.entry(fingerprint).or_default().push(index);
            }
        }
        for state in incoming {
            let fingerprint = self.fingerprint(&state, span)?;
            let mut duplicate = false;
            if let Some(candidates) = target.index.get(&fingerprint) {
                for index in candidates {
                    let old = &target.states[*index];
                    self.budget.state_compare(old, &state, span)?;
                    if old.terminal == state.terminal
                        && old.trap_epoch == state.trap_epoch
                        && old.join_epochs == state.join_epochs
                        && old.stack == state.stack
                        && old.locals == state.locals
                        && old
                            .cursor
                            .compare_cursor(&state.cursor, self.cursor_budget)
                            .map_err(|e| error(e.code, e.message, span))?
                    {
                        duplicate = true;
                        break;
                    }
                }
            }
            if duplicate {
                continue;
            }
            if target.len() >= self.budget.max_alternatives {
                return Err(error(
                    "O300",
                    "omitted-source alternative budget exceeded",
                    span,
                ));
            }
            self.budget
                .charge(1, 2, std::mem::size_of::<State>().saturating_add(64), span)?;
            let index = target.states.len();
            target.index.entry(fingerprint).or_default().push(index);
            target.states.push(state);
        }
        Ok(())
    }
    // Stage nonrecursive coverage and cleanup separately: their diagnostics,
    // iterators and kernel temporaries must not remain in every control frame.
    #[inline(never)]
    fn prepare_block_node(
        &mut self,
        remaining: &'a [Node],
        paths: &mut Paths,
        depth: usize,
    ) -> Result<Option<usize>, Diagnostic> {
        let node = &remaining[0];
        self.budget.charge(1, 0, 0, node.span)?;
        let id = self.mapping.node_id(node)?;
        self.budget.charge(paths.dead.len(), 0, 0, node.span)?;
        let has_returning = paths
            .dead
            .states
            .iter()
            .any(|state| state.cursor.source_may_return());
        if !paths.live && !has_returning && !paths.dead.is_empty() {
            self.check_nonreturn_block(remaining, &paths.dead.states[0].cursor, depth)?;
            return Ok(None);
        }
        if paths.live || has_returning {
            paths.dead.index.clear();
            paths
                .dead
                .states
                .retain(|state| state.cursor.source_may_return());
        }
        if paths.live && !self.mapping.lowered_nodes.contains(&id) {
            return Err(error(
                "K001",
                "source traversal reached an unmapped executable node",
                node.span,
            ));
        }
        if !paths.dead.is_empty() {
            self.budget.charge(paths.dead.len(), 1, 0, node.span)?;
            self.visited.insert(id);
        }
        Ok(Some(id))
    }
    #[inline(never)]
    fn finish_block(
        &mut self,
        nodes: &Block,
        mut paths: Paths,
        scoped_names: &[&str],
        demand: ExitDemand,
    ) -> Result<Paths, Diagnostic> {
        let end = nodes.last().map_or(Span::default(), |n| n.span);
        let event_node = nodes
            .last()
            .map(|n| self.mapping.node_id(n))
            .transpose()?
            .unwrap_or(self.mapping.nodes.len());
        for state in &mut paths.dead {
            if !state.cursor.source_may_return() {
                continue;
            }
            if demand.returns {
                self.check_dead_results(state, event_node, end)?;
            }
            self.close_scope(state, scoped_names, event_node, end, demand)?;
        }
        Ok(paths)
    }
    // Recursive frames retain only source references and small path containers.
    #[inline(never)]
    fn block(
        &mut self,
        nodes: &'a Block,
        mut paths: Paths,
        depth: usize,
        demand: ExitDemand,
    ) -> Result<Paths, Diagnostic> {
        let span = nodes.first().map_or(Span::default(), |n| n.span);
        if depth >= self.budget.max_depth {
            return Err(error(
                "O300",
                "omitted-source nesting budget exceeded",
                span,
            ));
        }
        let mut scoped_names: Vec<&str> = Vec::new();
        for (position, node) in nodes.iter().enumerate() {
            let Some(id) = self.prepare_block_node(&nodes[position..], &mut paths, depth)? else {
                return Ok(paths);
            };
            let output = if position + 1 == nodes.len() {
                demand
            } else {
                ExitDemand::CARRY
            };
            paths = match &node.kind {
                NodeKind::VariantMatch { .. } | NodeKind::SharedMatch { .. } => {
                    self.variant_match_node(node, id, paths, depth, output)
                }
                NodeKind::If { .. } => self.conditional(node, paths, depth, output),
                NodeKind::FieldWith { .. } | NodeKind::OctetWith { .. } => {
                    self.projection_node(node, id, paths, depth, output)
                }
                NodeKind::While { .. } => {
                    self.loop_depth += 1;
                    let result = self.loop_node(node, paths, depth, output);
                    self.loop_depth -= 1;
                    result
                }
                _ => {
                    self.noncontrol(node, id, &mut paths)?;
                    Ok(paths)
                }
            }?;
            if let NodeKind::Let(name) = &node.kind {
                self.budget.charge(1, 1, 0, node.span)?;
                scoped_names.push(name);
            }
        }
        self.finish_block(nodes, paths, &scoped_names, demand)
    }
    #[inline(never)]
    fn prepare_variant_case(
        &mut self,
        state: &mut State,
        node: &Node,
        id: usize,
        union_type: Type,
        tag: usize,
    ) -> Result<bool, Diagnostic> {
        let Operand::Resource(parent) = state.pop() else {
            return Err(error(
                "O100",
                "variant source input has no owner provenance",
                node.span,
            ));
        };
        if let Some(authority) = self.shared {
            if !state
                .cursor
                .select_source_variant(parent, tag, self.resource_limits, self.cursor_budget)
                .map_err(|e| error(e.code, e.message, node.span))?
            {
                return Ok(false);
            }
            let empty = matches!(
                node.kind,
                NodeKind::SharedMatch {
                    operation: crate::ast::SharedMatchOperation::Upgrade,
                    ..
                }
            ) && tag == 1;
            if empty {
                self.apply(state, Op::Drop { place: parent }, id, node.span)?;
                return Ok(true);
            }
            if self.retained.contains_key(&parent) {
                let payload = self
                    .type_context
                    .affine_variant_payload_type(union_type, tag)
                    .map_err(|e| error("K006", e.to_string(), node.span))?;
                let operand = if kir::is_owner(self.type_context, payload) {
                    let to = self.place(node.span)?;
                    let region = state
                        .cursor
                        .source_child_loan_region(parent, self.cursor_budget)
                        .map_err(|e| error(e.code, e.message, node.span))?;
                    let loan = self.loan(node.span)?;
                    self.apply(
                        state,
                        Op::ViewBorrow {
                            from: parent,
                            to,
                            path: vec![0],
                            loan,
                            kind: LoanKind::Shared,
                            region,
                        },
                        id,
                        node.span,
                    )?;
                    self.retained.insert(to, LoanKind::Shared);
                    if !state.named(parent) {
                        self.apply(state, Op::HideView { place: parent }, id, node.span)?;
                    }
                    Operand::Resource(to)
                } else {
                    self.apply(
                        state,
                        Op::Access {
                            place: parent,
                            kind: AccessKind::Read,
                        },
                        id,
                        node.span,
                    )?;
                    if !state.named(parent) {
                        self.apply(
                            state,
                            Op::EndView {
                                place: parent,
                                conditional: false,
                            },
                            id,
                            node.span,
                        )?;
                    }
                    Operand::Scalar
                };
                self.budget.push(&mut state.stack, operand, node.span)?;
                return Ok(true);
            }
            let payload = self
                .type_context
                .affine_variant_payload_type(union_type, tag)
                .map_err(|e| error("K006", e.to_string(), node.span))?;
            authority.validate_type(payload)?;
            let to = if kir::is_owner(self.type_context, payload) {
                Some(self.place(node.span)?)
            } else {
                None
            };
            self.apply(
                state,
                Op::VariantConsume {
                    parent,
                    output: to,
                    variant: tag,
                },
                id,
                node.span,
            )?;
            self.budget.push(
                &mut state.stack,
                to.map_or(Operand::Scalar, Operand::Resource),
                node.span,
            )?;
            return Ok(true);
        }
        self.apply(state, Op::Drop { place: parent }, id, node.span)?;
        let payload = self
            .type_context
            .affine_variant_payload_type(union_type, tag)
            .map_err(|e| error("K006", e.to_string(), node.span))?;
        let value = if kir::is_owner(self.type_context, payload) {
            let place = self.place(node.span)?;
            let op = if matches!(
                self.type_context.definition_of(payload),
                Ok(crate::type_context::TypeDefinition::TaggedUnion { .. })
            ) {
                Op::CallBoundaryVariants {
                    callee: "source-active-payload-contract".into(),
                    takes: Vec::new(),
                    ordinary_results: Vec::new(),
                    results: vec![(
                        place,
                        self.type_context
                            .union_ownership_shape(payload, Default::default())
                            .map_err(|e| error("K006", e.to_string(), node.span))?,
                    )],
                }
            } else {
                Op::AllocateTyped {
                    place,
                    region: o::Region(0),
                    shape: self
                        .type_context
                        .ownership_shape(payload, Default::default())
                        .map_err(|e| error("K006", e.to_string(), node.span))?,
                }
            };
            self.apply(state, op, id, node.span)?;
            Operand::Resource(place)
        } else {
            Operand::Scalar
        };
        self.budget.push(&mut state.stack, value, node.span)?;
        Ok(true)
    }
    #[inline(never)]
    fn merge_variant_cases(
        &mut self,
        output: &mut Alternatives,
        incoming: Alternatives,
        span: Span,
    ) -> Result<(), Diagnostic> {
        for state in incoming {
            let mut absorbed = false;
            for old in &mut output.states {
                self.budget.state_compare(old, &state, span)?;
                if old.terminal == state.terminal
                    && old.stack == state.stack
                    && old.locals == state.locals
                    && old
                        .cursor
                        .absorb_retired_case(&state.cursor, self.cursor_budget)
                        .map_err(|e| error(e.code, e.message, span))?
                {
                    absorbed = true;
                    break;
                }
            }
            if !absorbed {
                if output.states.is_empty() {
                    // A first world has no collision candidate to index. Avoid
                    // hashing its growing retired history at every nesting.
                    self.budget
                        .charge(1, 1, std::mem::size_of::<State>(), span)?;
                    output.states.push(state);
                } else {
                    self.merge(output, [state], span)?;
                }
            }
            // Changed retired history invalidates every candidate key.
            output.index.clear();
        }
        Ok(())
    }
    #[inline(never)]
    fn begin_variant_cases(
        &mut self,
        node: &Node,
        id: usize,
        paths: Paths,
    ) -> Result<Box<VariantCaseFrame>, Diagnostic> {
        let arms = kir::SourceMatchArms::new(node).expect("source match dispatch");
        let mut continuing = false;
        for index in 0..arms.len() {
            let (_, body) = arms.arm(index);
            continuing |= self.block_continues(body, node.span)?;
        }
        let input_live = paths.live;
        let mut inputs = paths.dead.states;
        if matches!(node.kind, NodeKind::SharedMatch { .. }) {
            for state in &mut inputs {
                self.shared_outcome(node, id, state)?;
            }
        }
        if input_live {
            inputs.push(self.seed_control(id, node.span, true)?);
        }
        self.budget
            .charge(1, 1, std::mem::size_of::<VariantCaseFrame>(), node.span)?;
        Ok(Box::new(VariantCaseFrame {
            inputs: inputs.into_iter(),
            original: None,
            case: 0,
            output: Alternatives::default(),
            live: input_live && continuing,
            input_live,
        }))
    }
    #[inline(never)]
    fn next_variant_case(
        &mut self,
        frame: &mut VariantCaseFrame,
        node: &'a Node,
        id: usize,
    ) -> Result<Option<(&'a crate::ast::Block, State)>, Diagnostic> {
        let arms = kir::SourceMatchArms::new(node).expect("source match dispatch");
        let union_type = match &node.kind {
            NodeKind::VariantMatch { union_type, .. } => *union_type,
            NodeKind::SharedMatch {
                operation,
                family,
                payload,
                ..
            } => {
                crate::check::shared_match_descriptor(
                    self.type_context,
                    *operation,
                    *family,
                    *payload,
                    node.span,
                )?
                .1
            }
            _ => unreachable!(),
        };
        loop {
            if frame.original.is_none() {
                let Some(input) = frame.inputs.next() else {
                    return Ok(None);
                };
                frame.original = Some(input);
                frame.case = arms.len();
            }
            frame.case -= 1;
            let (tag, body) = arms.arm(frame.case);
            let mut state = if frame.case == 0 {
                frame
                    .original
                    .take()
                    .expect("final case owns original source world")
            } else {
                self.fork(
                    frame.original.as_ref().expect("source case world"),
                    node.span,
                )?
            };
            // A concrete world need not contain every nominal alternative.
            // Check each feasible world/arm pair without inventing a payload.
            if self.prepare_variant_case(&mut state, node, id, union_type, *tag)? {
                return Ok(Some((body, state)));
            }
        }
    }
    #[inline(never)]
    fn accept_variant_case(
        &mut self,
        frame: &mut VariantCaseFrame,
        checked: Alternatives,
        node: &Node,
        id: usize,
    ) -> Result<(), Diagnostic> {
        if frame.input_live {
            for mut state in checked {
                self.abandon_stack(&mut state, id, node.span)?;
            }
        } else {
            self.merge_variant_cases(&mut frame.output, checked, node.span)?;
        }
        Ok(())
    }
    #[inline(never)]
    fn variant_match_node(
        &mut self,
        node: &'a Node,
        id: usize,
        mut paths: Paths,
        depth: usize,
        demand: ExitDemand,
    ) -> Result<Paths, Diagnostic> {
        if paths.live
            && self
                .mapping
                .variant_entries
                .get(&id)
                .is_some_and(|checkpoint| !checkpoint.cursor.source_may_return())
        {
            paths.live = false;
            if paths.dead.is_empty() {
                let state = self.seed_control(id, node.span, true)?;
                self.check_nonreturn_block(std::slice::from_ref(node), &state.cursor, depth)?;
                return Ok(Paths {
                    live: false,
                    dead: Alternatives::one(state),
                });
            }
        }
        // Keep only the bounded frame pointer across recursion. Payload setup,
        // case iteration and exact convergence run in separate short frames.
        let mut frame = self.begin_variant_cases(node, id, paths)?;
        while let Some((body, state)) = self.next_variant_case(&mut frame, node, id)? {
            let checked = self.block(
                body,
                Paths {
                    live: false,
                    dead: Alternatives::one(state),
                },
                depth + 1,
                demand,
            )?;
            self.accept_variant_case(&mut frame, checked.dead, node, id)?;
        }
        Ok(Paths {
            live: frame.live,
            dead: std::mem::take(&mut frame.output),
        })
    }
    #[inline(never)]
    fn projection_node(
        &mut self,
        node: &'a Node,
        id: usize,
        paths: Paths,
        depth: usize,
        demand: ExitDemand,
    ) -> Result<Paths, Diagnostic> {
        let (field, mode, body) = match &node.kind {
            NodeKind::FieldWith {
                field, mode, body, ..
            } => (Some(*field), *mode, body),
            NodeKind::OctetWith { body, .. } => (None, ParameterMode::In, body),
            _ => unreachable!("projection source dispatch"),
        };
        let mut output = Alternatives::default();
        let mut live = false;
        if paths.live {
            let after = self.block(
                body,
                Paths {
                    live: true,
                    dead: Alternatives::default(),
                },
                depth + 1,
                ExitDemand {
                    returns: demand.returns,
                    ..ExitDemand::CARRY
                },
            )?;
            live = after.live;
            if !after.dead.is_empty() {
                let (view, region, record) =
                    self.mapping.projections.get(&id).copied().ok_or_else(|| {
                        error(
                            "K001",
                            "projection trap lacks executable source provenance",
                            node.span,
                        )
                    })?;
                let place = *self.places.get(&view.id).ok_or_else(|| {
                    error("K001", "projection view lacks executable place", node.span)
                })?;
                let receiver = *self.places.get(&record.id).ok_or_else(|| {
                    error("K001", "projection root lacks executable place", node.span)
                })?;
                for mut state in after.dead {
                    self.close_projection(
                        &mut state,
                        place,
                        o::Region(region),
                        receiver,
                        id,
                        node.span,
                    )?;
                    self.merge(&mut output, [state], node.span)?;
                }
            }
        }
        for mut state in paths.dead {
            if field.is_none() {
                state.pop();
                state.pop();
            }
            let Operand::Resource(receiver) = state.pop() else {
                return Err(error(
                    "O100",
                    "projection receiver lacks ownership provenance",
                    node.span,
                ));
            };
            let place = self.place(node.span)?;
            let loan = self.loan(node.span)?;
            let highest = state
                .cursor
                .projection_views()
                .iter()
                .map(|(_, region)| region.0)
                .max()
                .unwrap_or(0);
            let region = o::Region(highest.checked_add(1).ok_or_else(|| {
                error("O300", "projection region namespace exhausted", node.span)
            })?);
            self.apply(&mut state, Op::BeginRegion { region }, id, node.span)?;
            let operation = if let Some(field) = field {
                Op::Project {
                    from: receiver,
                    to: place,
                    field,
                    loan,
                    kind: if mode == ParameterMode::In {
                        LoanKind::Shared
                    } else {
                        LoanKind::Exclusive
                    },
                    region,
                }
            } else {
                Op::ProjectOctets {
                    from: receiver,
                    to: place,
                    loan,
                    region,
                }
            };
            self.apply(&mut state, operation, id, node.span)?;
            self.budget
                .push(&mut state.stack, Operand::Resource(place), node.span)?;
            let after = self.block(
                body,
                Paths {
                    live: false,
                    dead: Alternatives::one(state),
                },
                depth + 1,
                ExitDemand {
                    returns: demand.returns,
                    ..ExitDemand::CARRY
                },
            )?;
            for mut state in after.dead {
                self.close_projection(&mut state, place, region, receiver, id, node.span)?;
                self.merge(&mut output, [state], node.span)?;
            }
        }
        Ok(Paths { live, dead: output })
    }
    fn close_projection(
        &mut self,
        state: &mut State,
        place: Place,
        region: o::Region,
        receiver: Place,
        id: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !state.cursor.source_may_return() {
            return Ok(());
        }
        if state.stack.contains(&Operand::Resource(place))
            || state
                .locals
                .values()
                .any(|operand| *operand == Operand::Resource(place))
        {
            return Err(error(
                "O101",
                "a projected field cannot escape its lexical region",
                span,
            ));
        }
        self.apply(state, Op::EndProjection { place }, id, span)?;
        self.apply(state, Op::EndRegion { region }, id, span)?;
        self.drop_temporary(state, receiver, id, span)
    }
    #[inline(never)]
    fn noncontrol(
        &mut self,
        node: &'a Node,
        id: usize,
        paths: &mut Paths,
    ) -> Result<(), Diagnostic> {
        if matches!(node.kind, NodeKind::Trap) {
            for state in &mut paths.dead {
                self.reset_stack(state, id, node.span)?;
            }
            if paths.live {
                let seeded = self.seed(id, node.span)?;
                self.merge(&mut paths.dead, [seeded], node.span)?;
                paths.live = false;
            }
        } else {
            for state in &mut paths.dead {
                self.step(node, id, state)?;
            }
        }
        Ok(())
    }
    fn close_scope(
        &mut self,
        state: &mut State,
        names: &[&str],
        node: usize,
        span: Span,
        demand: ExitDemand,
    ) -> Result<(), Diagnostic> {
        if !state.cursor.source_may_return() {
            return Ok(());
        }
        if demand.discarded(state.terminal) {
            // An unused terminal suffix is not a source Return or owned scope
            // result. Repeated named references remain references until cleanup.
            self.abandon_stack(state, node, span)?;
        }
        // Resolve declared places once. Repeated string lookups for every
        // carried operand would multiply stack size by lexical name count.
        let mut declared = BTreeSet::new();
        for name in names {
            self.budget.name_lookup(state.locals.len(), name, span)?;
            if let Some(Operand::Resource(place)) = state.locals.get(*name) {
                self.budget
                    .charge(1, 1, std::mem::size_of::<Place>(), span)?;
                declared.insert(*place);
            }
        }
        // Source bindings carried out on the operand stack are moved first,
        // exactly as ordinary lowering moves declared_owned before scope drops.
        for index in 0..state.stack.len() {
            let Operand::Resource(place) = state.stack[index] else {
                continue;
            };
            self.budget.charge(
                declared.len().checked_ilog2().unwrap_or(0) as usize + 1,
                0,
                0,
                span,
            )?;
            if declared.contains(&place) {
                let moved = self.move_place(state, place, node, span)?;
                state.stack[index] = Operand::Resource(moved);
            }
        }
        for name in names.iter().rev() {
            self.budget.name_lookup(state.locals.len(), name, span)?;
            if let Some(Operand::Resource(place)) = state.locals.remove(*name) {
                self.drop_place(state, place, true, node, span)?;
            }
        }
        Ok(())
    }
    fn reconcile_dead_join(
        &mut self,
        mut states: Vec<State>,
        node: usize,
        span: Span,
    ) -> Result<State, Diagnostic> {
        if states.len() == 1 {
            return Ok(states.pop().expect("one predecessor"));
        }
        let first = states
            .first()
            .ok_or_else(|| error("O200", "missing source join predecessor", span))?;
        self.budget.charge(
            first.stack.len().saturating_add(1),
            first.stack.len(),
            first
                .stack
                .len()
                .saturating_mul(std::mem::size_of::<(usize, Place)>()),
            span,
        )?;
        let mut offsets = Vec::new();
        offsets
            .try_reserve_exact(first.stack.len())
            .map_err(|_| error("O300", "source join slot reservation failed", span))?;
        for (offset, operand) in first.stack.iter().rev().enumerate() {
            if matches!(operand, Operand::Resource(_)) {
                offsets.push(offset);
            }
        }
        let occurrences = states
            .len()
            .checked_mul(offsets.len())
            .ok_or_else(|| error("O300", "source join occurrence overflow", span))?;
        self.budget.charge(
            occurrences
                .saturating_mul(16 + offsets.len().checked_ilog2().unwrap_or(0) as usize * 8),
            occurrences.saturating_mul(4),
            occurrences.saturating_mul(128),
            span,
        )?;
        let mut slots: Vec<SourceJoinSlot> = Vec::new();
        slots
            .try_reserve_exact(offsets.len())
            .map_err(|_| error("O300", "source join control reservation failed", span))?;
        let mut groups = BTreeMap::<Vec<Place>, usize>::new();
        for offset in offsets {
            let mut sources = Vec::new();
            sources
                .try_reserve_exact(states.len())
                .map_err(|_| error("O300", "source join predecessor reservation failed", span))?;
            let mut category = None;
            for state in &mut states {
                let index = state.stack.len().checked_sub(offset + 1).ok_or_else(|| {
                    error(
                        "O200",
                        "source join changes resource result positions",
                        span,
                    )
                })?;
                let Operand::Resource(place) = state.stack[index] else {
                    return Err(error(
                        "O200",
                        "source join changes resource result categories",
                        span,
                    ));
                };
                self.apply(state, Op::CheckLive { place }, node, span)?;
                let actual = if let Some(kind) = state.cursor.retained_view_kind(place) {
                    SourceJoinCategory::View(kind)
                } else if self.retained.contains_key(&place) {
                    return Err(error(
                        "O100",
                        "source join uses a moved or ended view",
                        span,
                    ));
                } else if state.cursor.is_borrowed(place) {
                    SourceJoinCategory::Descriptor
                } else {
                    SourceJoinCategory::Owner
                };
                if category.is_some_and(|expected| expected != actual) {
                    return Err(error(
                        "O200",
                        "source join changes view permissions or value categories",
                        span,
                    ));
                }
                category = Some(actual);
                sources.push(place);
            }
            if let Some(slot) = groups.get(&sources) {
                if slots[*slot].category != category.expect("predecessor category") {
                    return Err(error("O200", "source join aliases unlike controls", span));
                }
                continue;
            }
            let category = category.expect("nonempty predecessors");
            let same_place = sources.iter().all(|source| *source == sources[0]);
            if category == SourceJoinCategory::Descriptor && !same_place {
                return Err(error(
                    "O200",
                    "source join chooses different borrowed inputs or lexical projections",
                    span,
                ));
            }
            let move_owner = category == SourceJoinCategory::Owner && !same_place;
            let destination = if move_owner
                || matches!(category, SourceJoinCategory::View(_)) && self.loop_depth == 0
            {
                self.place(span)?
            } else {
                sources[0]
            };
            let loan = if matches!(category, SourceJoinCategory::View(_)) {
                Some(self.loan(span)?)
            } else {
                None
            };
            groups.insert(sources.clone(), slots.len());
            slots.push(SourceJoinSlot {
                sources,
                destination,
                category,
                loan,
                move_owner,
            });
        }
        let event = self.source_event(node, span)?;
        for (predecessor, state) in states.iter_mut().enumerate() {
            let mut stack_aliases = BTreeMap::new();
            let mut view_aliases = BTreeMap::new();
            let mut bindings = Vec::new();
            bindings
                .try_reserve_exact(slots.len())
                .map_err(|_| error("O300", "source join binding reservation failed", span))?;
            for slot in &slots {
                let from = slot.sources[predecessor];
                if let Some(other) = stack_aliases.insert(from, slot.destination)
                    && other != slot.destination
                {
                    return Err(error(
                        "O200",
                        "source join duplicates an affine predecessor",
                        span,
                    ));
                }
                if slot.move_owner {
                    self.apply(
                        state,
                        Op::Move {
                            from,
                            to: slot.destination,
                        },
                        node,
                        span,
                    )?;
                }
                if let SourceJoinCategory::View(kind) = slot.category {
                    self.budget
                        .charge(state.locals.len().saturating_add(1), 0, 0, span)?;
                    if state
                        .locals
                        .values()
                        .any(|value| *value == Operand::Resource(slot.destination))
                        && from != slot.destination
                        && state.cursor.retained_view_kind(slot.destination).is_none()
                    {
                        return Err(error(
                            "O100",
                            "source join would revive a moved view binding",
                            span,
                        ));
                    }
                    bindings.push((
                        from,
                        slot.destination,
                        slot.loan.expect("retained destination"),
                    ));
                    view_aliases.insert(from, slot.destination);
                    self.retained.insert(slot.destination, kind);
                }
            }
            if !bindings.is_empty() {
                state
                    .cursor
                    .normalize_source_views(
                        &bindings,
                        event,
                        self.loop_depth == 0,
                        self.resource_limits,
                        self.cursor_budget,
                    )
                    .map_err(|e| error(e.code, e.message, span))?;
            }
            for operand in &mut state.stack {
                if let Operand::Resource(place) = operand
                    && let Some(destination) = stack_aliases.get(place)
                {
                    *place = *destination;
                }
            }
            // CFG aliases preserve named view references. Actual consuming
            // owner moves above deliberately leave their old bindings stale.
            for operand in state.locals.values_mut() {
                if let Operand::Resource(place) = operand
                    && let Some(destination) = view_aliases.get(place)
                {
                    *place = *destination;
                }
            }
        }
        let owner_pairs: Vec<_> = slots
            .iter()
            .filter(|slot| slot.category == SourceJoinCategory::Owner)
            .map(|slot| (slot.destination, slot.destination))
            .collect();
        let (first, others) = states.split_first_mut().expect("join predecessors");
        for other in others {
            self.budget.state_compare(first, other, span)?;
            if first.locals != other.locals
                || first.terminal != other.terminal
                || first.trap_epoch != other.trap_epoch
                || first.join_epochs != other.join_epochs
                || !self.resource_stack_equal(&first.stack, &other.stack, span)?
                || !first
                    .cursor
                    .same_loan_facts(&other.cursor, self.cursor_budget)
                    .map_err(|e| error(e.code, e.message, span))?
                || !first
                    .cursor
                    .join_from_exact(&other.cursor, &owner_pairs, self.cursor_budget)
                    .map_err(|e| error(e.code, e.message, span))?
            {
                return Err(error(
                    "O200",
                    "omitted source join changes actual loan provenance or outstanding ownership facts",
                    span,
                ));
            }
        }
        Ok(states.into_iter().next().expect("joined predecessor"))
    }
    #[inline(never)]
    fn fork_branches(
        &mut self,
        paths: Paths,
        node: usize,
        span: Span,
    ) -> Result<(Paths, Paths), Diagnostic> {
        let mut yes = Alternatives::default();
        let mut no = Alternatives::default();
        for mut state in paths.dead {
            state.pop();
            if self.returned_loans {
                self.budget
                    .charge(1, 1, std::mem::size_of::<SourceJoinFrame>(), span)?;
                state
                    .join_epochs
                    .try_reserve(1)
                    .map_err(|_| error("O300", "source branch frame reservation failed", span))?;
                let group = u64::from(self.source_event(node, span)?.event);
                state.join_epochs.push(SourceJoinFrame {
                    node,
                    epoch: state.trap_epoch,
                    group,
                });
            }
            let other = self.fork(&state, span)?;
            self.merge(&mut yes, [state], span)?;
            self.merge(&mut no, [other], span)?;
        }
        Ok((
            Paths {
                live: paths.live,
                dead: yes,
            },
            Paths {
                live: paths.live,
                dead: no,
            },
        ))
    }
    #[inline(never)]
    fn join_branches(
        &mut self,
        yes: Paths,
        no: Paths,
        node: usize,
        span: Span,
    ) -> Result<Paths, Diagnostic> {
        let live = yes.live || no.live;
        let mut dead = Alternatives::default();
        if !live && self.returned_loans {
            let mut groups = BTreeMap::<u64, (Vec<State>, Vec<State>)>::new();
            for mut state in yes.dead.into_iter().chain(no.dead) {
                let frame = state
                    .join_epochs
                    .pop()
                    .filter(|frame| frame.node == node)
                    .ok_or_else(|| {
                        error(
                            "O200",
                            "omitted join lacks its authentic branch frame",
                            span,
                        )
                    })?;
                self.budget
                    .charge(1, 1, std::mem::size_of::<State>(), span)?;
                let entry = groups.entry(frame.group).or_default();
                if state.trap_epoch == frame.epoch {
                    entry.0.try_reserve(1).map_err(|_| {
                        error("O300", "source continuing join reservation failed", span)
                    })?;
                    entry.0.push(state);
                } else {
                    entry.1.try_reserve(1).map_err(|_| {
                        error("O300", "source terminal join reservation failed", span)
                    })?;
                    entry.1.push(state);
                }
            }
            for (continuing, terminal) in groups.into_values() {
                if continuing.is_empty() {
                    // A trap contributes no successful result. Keep its exact
                    // checkpoint alternatives for any wholly omitted suffix.
                    self.merge(&mut dead, terminal, span)?;
                } else {
                    let joined = self.reconcile_dead_join(continuing, node, span)?;
                    self.merge(&mut dead, [joined], span)?;
                }
            }
        } else if !live {
            self.merge(&mut dead, yes.dead, span)?;
            self.merge(&mut dead, no.dead, span)?;
        }
        Ok(Paths { live, dead })
    }
    fn block_continues(&mut self, nodes: &Block, span: Span) -> Result<bool, Diagnostic> {
        self.budget
            .charge(nodes.len().saturating_add(1), 0, 0, span)?;
        for node in nodes {
            if !self.continues[self.mapping.node_id(node)?] {
                return Ok(false);
            }
        }
        Ok(true)
    }
    #[inline(never)]
    fn prepare_conditional(
        &mut self,
        node: &Node,
        live: bool,
        demand: ExitDemand,
    ) -> Result<(usize, ExitDemand, ExitDemand), Diagnostic> {
        let NodeKind::If {
            then_body,
            else_body,
        } = &node.kind
        else {
            unreachable!()
        };
        let yes_continues = self.block_continues(then_body, node.span)?;
        let no_continues = self.block_continues(else_body, node.span)?;
        let live_join = (live || self.returned_loans) && (yes_continues || no_continues);
        let yes_demand = if live_join && !yes_continues {
            ExitDemand {
                returns: demand.returns,
                ..ExitDemand::DISCARD
            }
        } else {
            demand
        };
        let no_demand = if live_join && !no_continues {
            ExitDemand {
                returns: demand.returns,
                ..ExitDemand::DISCARD
            }
        } else {
            demand
        };
        let node_id = self.mapping.node_id(node)?;
        if self.returned_loans {
            self.budget
                .charge(1, 1, std::mem::size_of::<(usize, u64)>(), node.span)?;
            self.active_ifs
                .try_reserve(1)
                .map_err(|_| error("O300", "source conditional reservation failed", node.span))?;
            let group = u64::from(self.source_event(node_id, node.span)?.event);
            self.active_ifs.push((node_id, group));
        }
        Ok((node_id, yes_demand, no_demand))
    }
    #[inline(never)]
    fn conditional(
        &mut self,
        node: &'a Node,
        paths: Paths,
        depth: usize,
        demand: ExitDemand,
    ) -> Result<Paths, Diagnostic> {
        let NodeKind::If {
            then_body,
            else_body,
        } = &node.kind
        else {
            unreachable!()
        };
        let (node_id, yes_demand, no_demand) =
            self.prepare_conditional(node, paths.live, demand)?;
        // Any error aborts this private Validator before certificate admission.
        // Do not add a closure frame at every recursive source conditional:
        // the existing depth contract must fit an ordinary compiler thread.
        let (yes, no) = self.fork_branches(paths, node_id, node.span)?;
        let yes = self.block(then_body, yes, depth + 1, yes_demand)?;
        let no = self.block(else_body, no, depth + 1, no_demand)?;
        let result = self.join_branches(yes, no, node_id, node.span);
        if self.returned_loans {
            self.active_ifs.pop();
        }
        result
    }
    #[inline(never)]
    fn loop_node(
        &mut self,
        node: &'a Node,
        paths: Paths,
        depth: usize,
        demand: ExitDemand,
    ) -> Result<Paths, Diagnostic> {
        let NodeKind::While { condition, body } = &node.kind else {
            unreachable!()
        };
        let mut output = Alternatives::default();
        let condition_demand = ExitDemand {
            continuing: Disposition::Carry,
            terminal: demand.terminal,
            returns: false,
        };
        if paths.live {
            let tested = self.block(
                condition,
                Paths {
                    live: true,
                    dead: Alternatives::default(),
                },
                depth + 1,
                condition_demand,
            )?;
            if tested.live {
                self.block(
                    body,
                    Paths {
                        live: true,
                        dead: Alternatives::default(),
                    },
                    depth + 1,
                    ExitDemand::BACKEDGE,
                )?;
            } else {
                for mut state in tested.dead {
                    state.pop();
                    self.terminal_loop_body(body, &state, node, depth)?;
                    self.merge(&mut output, vec![state], node.span)?;
                }
            }
            if tested.live {
                return Ok(Paths {
                    live: true,
                    dead: output,
                });
            }
        }
        for state in paths.dead {
            self.dead_iteration(
                (condition, body),
                &state,
                node,
                depth,
                condition_demand,
                &mut output,
            )?;
        }
        Ok(Paths {
            live: false,
            dead: output,
        })
    }
    fn terminal_loop_body(
        &mut self,
        body: &'a Block,
        state: &State,
        node: &Node,
        depth: usize,
    ) -> Result<(), Diagnostic> {
        let mut body_state = self.fork(state, node.span)?;
        // The scalar type checker checks the omitted body against a fresh
        // floor after a terminal condition, not the condition's known suffix.
        let id = self.mapping.node_id(node)?;
        self.reset_stack(&mut body_state, id, node.span)?;
        self.block(
            body,
            Paths {
                live: false,
                dead: Alternatives::one(body_state),
            },
            depth + 1,
            ExitDemand::DISCARD,
        )?;
        Ok(())
    }
    fn resource_stack_equal(
        &mut self,
        left: &[Operand],
        right: &[Operand],
        span: Span,
    ) -> Result<bool, Diagnostic> {
        self.budget.charge(
            left.len().saturating_add(right.len()).saturating_add(1),
            0,
            0,
            span,
        )?;
        // Scalar-only dead floors can account for a different number of known
        // scalar operands. Resource positions are relative to the top, where
        // consuming operations select them; neither places nor offsets widen.
        fn resources(stack: &[Operand]) -> impl Iterator<Item = (usize, Place)> + '_ {
            stack
                .iter()
                .rev()
                .enumerate()
                .filter_map(|(offset, operand)| {
                    if let Operand::Resource(place) = operand {
                        Some((offset, *place))
                    } else {
                        None
                    }
                })
        }
        Ok(resources(left).eq(resources(right)))
    }
    fn align_dead_backedge(
        &mut self,
        result: &mut State,
        before: &State,
        node: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if result.stack.len() != before.stack.len() {
            return Err(error(
                "O200",
                "omitted backedge changes resource stack positions",
                span,
            ));
        }
        self.budget.charge(
            result
                .stack
                .len()
                .saturating_add(before.locals.len())
                .saturating_add(1),
            result.stack.len(),
            result.stack.len().saturating_mul(64),
            span,
        )?;
        let mut aliases = BTreeMap::new();
        for index in 0..result.stack.len() {
            match (result.stack[index], before.stack[index]) {
                (Operand::Resource(from), Operand::Resource(to)) => {
                    self.apply(result, Op::CheckLive { place: from }, node, span)?;
                    if let Some(previous) = aliases.insert(from, to)
                        && previous != to
                    {
                        return Err(error(
                            "O200",
                            "omitted backedge duplicates one resource control",
                            span,
                        ));
                    }
                }
                (Operand::Scalar, Operand::Scalar) => {}
                _ => {
                    return Err(error(
                        "O200",
                        "omitted backedge changes resource categories",
                        span,
                    ));
                }
            }
        }
        // A phi alias cannot revive an old named control consumed in the body.
        for (name, operand) in &before.locals {
            if let Operand::Resource(place) = operand
                && before.cursor.retained_view_kind(*place).is_some()
            {
                let Some(Operand::Resource(actual)) = result.locals.get(name) else {
                    return Err(error(
                        "O200",
                        "omitted backedge loses a named retained control",
                        span,
                    ));
                };
                if result.cursor.retained_view_kind(*actual).is_none() {
                    return Err(error(
                        "O100",
                        "omitted backedge uses a moved or ended named view",
                        span,
                    ));
                }
            }
        }
        let mut bindings = Vec::new();
        bindings
            .try_reserve_exact(aliases.len())
            .map_err(|_| error("O300", "source backedge alias reservation failed", span))?;
        bindings.extend(aliases.iter().map(|(from, to)| (*from, *to)));
        if !bindings.is_empty() {
            self.apply(result, Op::BindEdges { bindings }, node, span)?;
        }
        for operand in result.stack.iter_mut().chain(result.locals.values_mut()) {
            if let Operand::Resource(place) = operand
                && let Some(to) = aliases.get(place)
            {
                *place = *to;
            }
        }
        Ok(())
    }
    #[inline(never)]
    fn check_dead_backedges(
        &mut self,
        after: Alternatives,
        before: &State,
        node: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        for mut result in after {
            if self.returned_loans && !result.terminal {
                self.align_dead_backedge(&mut result, before, node, span)?;
            }
            self.budget.state_compare(&result, before, span)?;
            let restored = result.terminal
                || (before
                    .cursor
                    .compare_returning_state(&result.cursor, self.cursor_budget)
                    .map_err(|e| error(e.code, e.message, span))?
                    && self.resource_stack_equal(&result.stack, &before.stack, span)?
                    && result.locals == before.locals);
            if !restored {
                return Err(error(
                    "O200",
                    "omitted loop continuing backedge changes carried ownership or resource operands",
                    span,
                ));
            }
        }
        Ok(())
    }
    #[inline(never)]
    fn dead_iteration(
        &mut self,
        parts: (&'a Block, &'a Block),
        before: &State,
        node: &Node,
        depth: usize,
        condition_demand: ExitDemand,
        output: &mut Alternatives,
    ) -> Result<(), Diagnostic> {
        let (condition, body) = parts;
        let outer_terminal = before.terminal;
        let mut input = self.fork(before, node.span)?;
        input.terminal = false;
        let tested = self.block(
            condition,
            Paths {
                live: false,
                dead: Alternatives::one(input),
            },
            depth + 1,
            condition_demand,
        )?;
        for mut state in tested.dead {
            state.pop();
            if state.terminal {
                self.terminal_loop_body(body, &state, node, depth)?;
                state.terminal = true;
                self.merge(output, vec![state], node.span)?;
                continue;
            }
            // The body restores the complete returning iteration. The false
            // edge keeps this actual post-condition cursor and operand order.
            // Requiring an intermediate identity match would reject a valid
            // condition permutation restored by its body.
            let iteration = self.fork(&state, node.span)?;
            let after = self.block(
                body,
                Paths {
                    live: false,
                    dead: Alternatives::one(iteration),
                },
                depth + 1,
                ExitDemand::BACKEDGE,
            )?;
            self.check_dead_backedges(after.dead, before, self.mapping.node_id(node)?, node.span)?;
            state.terminal = outer_terminal;
            self.merge(output, vec![state], node.span)?;
        }
        Ok(())
    }
    #[inline(never)]
    fn step(&mut self, node: &'a Node, id: usize, state: &mut State) -> Result<(), Diagnostic> {
        if matches!(node.kind, NodeKind::SharedOperation { .. }) {
            return self.shared_operation(node, id, state);
        }
        match &node.kind {
            NodeKind::Cpu(_) => Err(error(
                "K006",
                "CPU source requires a separate resource proof; omitted CPU operations cannot use data resource validation",
                node.span,
            )),
            NodeKind::FieldBorrow {
                record_type,
                field,
                mode,
            } => {
                let Operand::Resource(from) = state.pop() else {
                    return Err(error(
                        "O100",
                        "field.borrow requires authenticated resource provenance",
                        node.span,
                    ));
                };
                if !self.named(state, from, node.span)? && !self.retained.contains_key(&from) {
                    return Err(error(
                        "RL010",
                        "field.borrow requires a named owner or a live view",
                        node.span,
                    ));
                }
                let target = kir::record_field_type(self.type_context, *record_type, *field)
                    .ok_or_else(|| error("RL005", "unknown retained record field", node.span))?;
                if !kir::is_owner(self.type_context, target) {
                    return Err(error(
                        "RL004",
                        "Copy fields do not create retained views",
                        node.span,
                    ));
                }
                let to = self.place(node.span)?;
                let loan = self.loan(node.span)?;
                let kind = if *mode == ParameterMode::In {
                    LoanKind::Shared
                } else {
                    LoanKind::Exclusive
                };
                let region = state
                    .cursor
                    .projection_views()
                    .into_iter()
                    .find(|(view, _)| *view == from)
                    .map_or(o::Region(0), |(_, region)| region);
                self.apply(
                    state,
                    Op::ViewBorrow {
                        from,
                        to,
                        path: vec![*field],
                        loan,
                        kind,
                        region,
                    },
                    id,
                    node.span,
                )?;
                self.retained.insert(to, kind);
                if !self.named(state, from, node.span)? && self.retained.contains_key(&from) {
                    self.apply(state, Op::HideView { place: from }, id, node.span)?;
                }
                self.budget
                    .push(&mut state.stack, Operand::Resource(to), node.span)
            }
            NodeKind::VariantMatch { .. }
            | NodeKind::SharedMatch { .. }
            | NodeKind::SharedOperation { .. } => Err(error(
                "K001",
                "variant control reached source leaf validator",
                node.span,
            )),
            NodeKind::VariantNew {
                union_type,
                variant,
            } => {
                let payload = self
                    .type_context
                    .affine_variant_payload_type(*union_type, *variant)
                    .map_err(|e| error("K006", e.to_string(), node.span))?;
                let input = state.pop();
                let owning = kir::is_owner(self.type_context, *union_type);
                let field = match (kir::is_owner(self.type_context, payload), input) {
                    (true, Operand::Resource(place)) => Some(place),
                    (false, Operand::Scalar) => None,
                    _ => {
                        return Err(error(
                            "O107",
                            "variant payload ownership differs from type",
                            node.span,
                        ));
                    }
                };
                let output = if owning {
                    let place = self.place(node.span)?;
                    self.apply(
                        state,
                        Op::VariantPackAlternatives {
                            place,
                            region: if self.shared.is_some() && field.is_some() {
                                o::Region::SOURCE_INHERIT
                            } else {
                                o::Region(0)
                            },
                            shape: if let Some(authority) = self.shared {
                                authority.union_shape(*union_type)?.clone()
                            } else {
                                self.type_context
                                    .union_ownership_shape(*union_type, Default::default())
                                    .map_err(|e| error("K006", e.to_string(), node.span))?
                            },
                            variant: *variant,
                            fields: field.map_or_else(Vec::new, |place| vec![(0, place)]),
                        },
                        id,
                        node.span,
                    )?;
                    Operand::Resource(place)
                } else {
                    Operand::Scalar
                };
                self.budget.push(&mut state.stack, output, node.span)
            }
            NodeKind::VariantTest {
                union_type,
                variant,
            }
            | NodeKind::VariantPayload {
                union_type,
                variant,
            } => {
                if kir::is_owner(self.type_context, *union_type)
                    || self
                        .type_context
                        .affine_variant_payload_type(*union_type, *variant)
                        .is_err()
                {
                    return Err(error(
                        "K006",
                        "owned variant requires direct consuming source control",
                        node.span,
                    ));
                }
                if state.pop() != Operand::Scalar {
                    return Err(error("O107", "Copy variant carries an owner", node.span));
                }
                self.budget
                    .push(&mut state.stack, Operand::Scalar, node.span)
            }
            NodeKind::OctetLiteral { ty, .. } => {
                let place = self.place(node.span)?;
                self.apply(
                    state,
                    Op::AllocateTyped {
                        place,
                        region: o::Region(0),
                        shape: self
                            .type_context
                            .ownership_shape(*ty, Default::default())
                            .map_err(|e| error("TX001", e.to_string(), node.span))?,
                    },
                    id,
                    node.span,
                )?;
                self.budget
                    .push(&mut state.stack, Operand::Resource(place), node.span)
            }
            NodeKind::OctetOperation(op) => {
                for _ in 0..op.indices() {
                    state.pop();
                }
                let Operand::Resource(input) = state.pop() else {
                    return Err(error(
                        "O100",
                        "octet operation lacks ownership provenance",
                        node.span,
                    ));
                };
                if op.consumes()
                    && let Some(authority) = self.shared
                {
                    let input_ty =
                        crate::check::source_octet_type(self.type_context, op.text_input(), true)?;
                    let output_ty = crate::check::source_octet_type(
                        self.type_context,
                        op.output_text().expect("consuming octet output"),
                        true,
                    )?;
                    let output = self.place(node.span)?;
                    let contract = o::SourceOctetConversion::new(
                        input,
                        output,
                        self.type_context,
                        authority.shape(input_ty)?.clone(),
                        authority.shape(output_ty)?.clone(),
                    )
                    .map_err(|message| error("O107", message, node.span))?;
                    self.apply(state, Op::SourceOctetConvert { contract }, id, node.span)?;
                    return self.budget.push(
                        &mut state.stack,
                        Operand::Resource(output),
                        node.span,
                    );
                }
                if op.consumes() {
                    self.apply(state, Op::Drop { place: input }, id, node.span)?;
                } else {
                    self.apply(
                        state,
                        Op::Access {
                            place: input,
                            kind: o::AccessKind::Read,
                        },
                        id,
                        node.span,
                    )?;
                    self.drop_temporary(state, input, id, node.span)?;
                }
                if let Some(text) = op.output_text() {
                    let place = self.place(node.span)?;
                    let ty = crate::check::source_octet_type(
                        self.type_context,
                        text,
                        self.shared.is_some(),
                    )?;
                    self.apply(
                        state,
                        Op::AllocateTyped {
                            place,
                            region: o::Region(0),
                            shape: self
                                .type_context
                                .ownership_shape(ty, Default::default())
                                .map_err(|e| error("TX001", e.to_string(), node.span))?,
                        },
                        id,
                        node.span,
                    )?;
                    self.budget
                        .push(&mut state.stack, Operand::Resource(place), node.span)
                } else if *op != crate::octets::Operation::TextPrint {
                    self.budget
                        .push(&mut state.stack, Operand::Scalar, node.span)
                } else {
                    Ok(())
                }
            }
            NodeKind::FieldAction {
                record_type,
                field,
                action,
            } => {
                let Operand::Resource(parent) = state.pop() else {
                    return Err(error(
                        "O100",
                        "partial parent lacks ownership provenance",
                        node.span,
                    ));
                };
                if !self.returned_loans && state.cursor.is_borrowed(parent) {
                    return Err(error(
                        "O107",
                        "partial mutation of a borrowed input requires the returned-loans profile",
                        node.span,
                    ));
                }
                let target = kir::record_field_type(self.type_context, *record_type, *field)
                    .ok_or_else(|| error("K006", "unknown partial field", node.span))?;
                let retained = state
                    .locals
                    .values()
                    .any(|value| *value == Operand::Resource(parent));
                if !retained && *action != crate::ast::FieldAction::Take {
                    return Err(error(
                        "O107",
                        "installation requires a named owner",
                        node.span,
                    ));
                }
                match action {
                    crate::ast::FieldAction::Take => {
                        let output = if kir::is_owner(self.type_context, target) {
                            Some(self.place(node.span)?)
                        } else {
                            None
                        };
                        self.apply(
                            state,
                            Op::PathTake {
                                parent_in: parent,
                                parent_out: parent,
                                field_out: output,
                                path: vec![*field],
                            },
                            id,
                            node.span,
                        )?;
                        if !retained {
                            self.drop_place(state, parent, false, id, node.span)?;
                        }
                        self.budget.push(
                            &mut state.stack,
                            output.map_or(Operand::Scalar, Operand::Resource),
                            node.span,
                        )?;
                    }
                    crate::ast::FieldAction::Init | crate::ast::FieldAction::Replace => {
                        let incoming = match (kir::is_owner(self.type_context, target), state.pop())
                        {
                            (true, Operand::Resource(place)) => Some(place),
                            (false, Operand::Scalar) => None,
                            _ => {
                                return Err(error(
                                    "O100",
                                    "partial incoming lacks matching ownership provenance",
                                    node.span,
                                ));
                            }
                        };
                        let operation = if *action == crate::ast::FieldAction::Init {
                            Op::PathInit {
                                parent_in: parent,
                                parent_out: parent,
                                incoming,
                                path: vec![*field],
                            }
                        } else {
                            Op::PathReplace {
                                parent_in: parent,
                                parent_out: parent,
                                incoming,
                                path: vec![*field],
                            }
                        };
                        self.apply(state, operation, id, node.span)?;
                    }
                }
                Ok(())
            }
            NodeKind::RecordNew(ty) => {
                let fields = match self.type_context.definition_of(*ty) {
                    Ok(crate::type_context::TypeDefinition::Record { fields, .. }) => fields,
                    _ => {
                        return Err(error(
                            "K006",
                            "omitted-source construction requires a record",
                            node.span,
                        ));
                    }
                };
                self.budget.charge(
                    fields.len().saturating_add(1),
                    fields.len(),
                    fields.len().saturating_mul(24),
                    node.span,
                )?;
                let mut operands = Vec::with_capacity(fields.len());
                for _ in 0..fields.len() {
                    operands.push(state.pop());
                }
                operands.reverse();
                let mut owners = Vec::new();
                for (index, (field, operand)) in fields.iter().zip(operands).enumerate() {
                    let field_ty = self
                        .type_context
                        .ground_type(field.ty)
                        .map_err(|e| error("K006", e.to_string(), node.span))?;
                    match (kir::is_owner(self.type_context, field_ty), operand) {
                        (true, Operand::Resource(place)) => owners.push((index, place)),
                        (false, Operand::Scalar) => {}
                        _ => {
                            return Err(error(
                                "O100",
                                "record field lacks matching ownership provenance",
                                node.span,
                            ));
                        }
                    }
                }
                let operand = if kir::is_owner(self.type_context, *ty) {
                    let place = self.place(node.span)?;
                    let operation = if let Some(authority) = self.shared {
                        let contract = authority.ownership_contract(*ty)?;
                        if contract.alternative_count() > 1 {
                            Op::PackProducts {
                                place,
                                region: o::Region::SOURCE_INHERIT,
                                shape: contract.clone(),
                                fields: owners,
                            }
                        } else {
                            Op::Pack {
                                place,
                                region: o::Region::SOURCE_INHERIT,
                                shape: authority.shape(*ty)?.clone(),
                                fields: owners,
                            }
                        }
                    } else {
                        Op::Pack {
                            place,
                            region: o::Region(0),
                            shape: self
                                .type_context
                                .ownership_shape(*ty, Default::default())
                                .map_err(|e| error("K006", e.to_string(), node.span))?,
                            fields: owners,
                        }
                    };
                    self.apply(state, operation, id, node.span)?;
                    Operand::Resource(place)
                } else {
                    Operand::Scalar
                };
                self.budget.push(&mut state.stack, operand, node.span)
            }
            NodeKind::RecordGet { record_type, field } => {
                let ty = match self.type_context.definition_of(*record_type) {
                    Ok(crate::type_context::TypeDefinition::Record { fields, .. }) => fields
                        .get(*field)
                        .and_then(|f| self.type_context.ground_type(f.ty).ok()),
                    _ => None,
                }
                .ok_or_else(|| error("K006", "unknown record field", node.span))?;
                if kir::is_owner(self.type_context, ty) {
                    return Err(error(
                        "K006",
                        "field.get cannot extract an owning field",
                        node.span,
                    ));
                }
                match (kir::is_owner(self.type_context, *record_type), state.pop()) {
                    (true, Operand::Resource(place)) => {
                        self.apply(
                            state,
                            Op::AccessPath {
                                place,
                                path: vec![*field],
                                kind: AccessKind::Read,
                            },
                            id,
                            node.span,
                        )?;
                        self.drop_temporary(state, place, id, node.span)?;
                    }
                    (false, Operand::Scalar) => {}
                    _ => {
                        return Err(error(
                            "O100",
                            "field receiver lacks matching ownership provenance",
                            node.span,
                        ));
                    }
                }
                self.budget
                    .push(&mut state.stack, Operand::Scalar, node.span)
            }
            NodeKind::Push(_) => self
                .budget
                .push(&mut state.stack, Operand::Scalar, node.span),
            NodeKind::Let(name) => {
                if state.locals.len() >= self.budget.max_locals {
                    return Err(error(
                        "O300",
                        "omitted-source binding budget exceeded",
                        node.span,
                    ));
                }
                self.budget.charge(1, 1, name.len(), node.span)?;
                let value = match state.pop() {
                    Operand::Resource(place) => {
                        Operand::Resource(self.move_place(state, place, id, node.span)?)
                    }
                    scalar => scalar,
                };
                self.budget
                    .name_lookup(state.locals.len(), name, node.span)?;
                if state.locals.insert(name.clone(), value).is_some() {
                    return Err(error(
                        "K001",
                        "source checker admitted a duplicate logical binding",
                        node.span,
                    ));
                }
                Ok(())
            }
            NodeKind::Word(name) => {
                self.budget
                    .name_lookup(state.locals.len(), name, node.span)?;
                if let Some(value) = state.locals.get(name).copied() {
                    // Fetching a name creates a deferred reference, not a Copy
                    // or Move. Its place must still be available; later call
                    // modes decide which capability the reference consumes.
                    if let Operand::Resource(place) = value {
                        self.apply(state, Op::CheckLive { place }, id, node.span)?;
                    }
                    return self.budget.push(&mut state.stack, value, node.span);
                }
                if let Some(primitive) = crate::primitive::Primitive::parse(name) {
                    self.primitive(primitive, state, id, node.span)
                } else {
                    self.call(name, state, id, node.span)
                }
            }
            NodeKind::ForeignCall(name) => self.call(name, state, id, node.span),
            NodeKind::GenericCall { .. }
            | NodeKind::FieldActionExpr { .. }
            | NodeKind::RecordNewExpr(_)
            | NodeKind::VariantNewExpr { .. }
            | NodeKind::VariantMatchExpr { .. }
            | NodeKind::RecordGetExpr { .. }
            | NodeKind::FieldBorrowExpr { .. }
            | NodeKind::FieldWithExpr { .. } => Err(error(
                "G901",
                "unelaborated generic source reached ownership validation",
                node.span,
            )),
            NodeKind::Trap
            | NodeKind::If { .. }
            | NodeKind::While { .. }
            | NodeKind::FieldWith { .. }
            | NodeKind::OctetWith { .. } => {
                unreachable!("control dispatch")
            }
        }
    }
    #[inline(never)]
    fn primitive(
        &mut self,
        primitive: crate::primitive::Primitive,
        state: &mut State,
        id: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        use crate::primitive::{Output, Primitive};
        let transfer = primitive.transfer();
        self.budget.charge(
            1,
            transfer.inputs as usize,
            (transfer.inputs as usize).saturating_mul(std::mem::size_of::<Operand>()),
            span,
        )?;
        // The shared primitive contract is the sole scalar arity/shuffle
        // description. Resource-specific operations supply capability facts.
        let mut inputs = Vec::with_capacity(transfer.inputs as usize);
        for _ in 0..transfer.inputs {
            inputs.push(state.pop());
        }
        inputs.reverse();
        let resource = |index: usize| match inputs[index] {
            Operand::Resource(place) => Ok(place),
            Operand::Scalar => Err(error(
                "O100",
                "missing or scalar operand cannot supply an affine resource",
                span,
            )),
        };
        let mut owner = None;
        match primitive {
            Primitive::BufferNew => {
                let place = self.place(span)?;
                self.apply(
                    state,
                    if self.returned_loans {
                        Op::AllocateTyped {
                            place,
                            region: o::Region(0),
                            shape: self
                                .type_context
                                .ownership_shape(Type::BufferI64, Default::default())
                                .map_err(|e| error("RL004", e.to_string(), span))?,
                        }
                    } else {
                        Op::Allocate {
                            place,
                            region: o::Region(0),
                            capabilities: crate::resources::caps(
                                self.type_context,
                                Type::BufferI64,
                                span,
                            )?,
                        }
                    },
                    id,
                    span,
                )?;
                owner = Some(place);
            }
            Primitive::BufferLen | Primitive::BufferGet | Primitive::BufferSet => {
                let place = resource(0)?;
                let kind = if primitive == Primitive::BufferSet {
                    AccessKind::Write
                } else {
                    AccessKind::Read
                };
                self.apply(state, Op::Access { place, kind }, id, span)?;
                self.drop_temporary(state, place, id, span)?;
            }
            Primitive::Drop | Primitive::BufferDrop => {
                if let Some(Operand::Resource(place)) = inputs.first() {
                    if primitive == Primitive::BufferDrop && self.retained.contains_key(place) {
                        return Err(error(
                            "RL008",
                            "buffer.drop cannot consume a retained view",
                            span,
                        ));
                    }
                    self.drop_place(state, *place, false, id, span)?;
                } else if primitive == Primitive::BufferDrop {
                    return Err(error(
                        "O100",
                        "missing operand cannot supply a buffer to drop",
                        span,
                    ));
                }
            }
            Primitive::Dup | Primitive::Over => {
                if matches!(inputs.first(), Some(Operand::Resource(_))) {
                    return Err(error(
                        "E0205",
                        "affine resources do not satisfy the Copy constraint",
                        span,
                    ));
                }
            }
            Primitive::Swap | Primitive::Rot => {}
            _ => {
                if inputs
                    .iter()
                    .any(|operand| matches!(operand, Operand::Resource(_)))
                {
                    return Err(error(
                        "K001",
                        "scalar primitive received a source resource after type checking",
                        span,
                    ));
                }
            }
        }
        for output in transfer.outputs {
            let value = match output {
                Output::Input(index) => inputs[*index as usize],
                Output::Scalar => Operand::Scalar,
                Output::BufferOwner => Operand::Resource(owner.ok_or_else(|| {
                    error(
                        "K001",
                        "primitive lacks a reviewed resource constructor",
                        span,
                    )
                })?),
            };
            self.budget.push(&mut state.stack, value, span)?;
        }
        Ok(())
    }
    #[inline(never)]
    fn call(
        &mut self,
        name: &str,
        state: &mut State,
        id: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let signatures = self.signatures;
        self.budget.name_lookup(signatures.len(), name, span)?;
        let signature = signatures.get(name).ok_or_else(|| {
            error(
                "K001",
                "source call has no checked concrete signature",
                span,
            )
        })?;
        if signature.inputs.len() != signature.modes.len() {
            return Err(error(
                "K001",
                "source call mode inventory differs from signature",
                span,
            ));
        }
        let overflow = || error("O300", "source call descriptor accounting overflow", span);
        let slots = signature
            .inputs
            .len()
            .checked_add(signature.outputs.len())
            .ok_or_else(overflow)?;
        let work = slots.checked_add(1).ok_or_else(overflow)?;
        let copied = slots
            .checked_mul(4)
            .and_then(|slots| slots.checked_add(1))
            .ok_or_else(overflow)?;
        let bytes = slots
            .checked_mul(32)
            .and_then(|bytes| bytes.checked_add(name.len()))
            .and_then(|bytes| bytes.checked_add(128))
            .ok_or_else(overflow)?;
        self.budget.charge(work, copied, bytes, span)?;
        for sort in signature.inputs.iter().chain(&signature.outputs) {
            crate::check::data_sort(*sort, span)?;
        }
        let mut arguments = Vec::new();
        arguments
            .try_reserve_exact(signature.inputs.len())
            .map_err(|_| error("O300", "source call argument reservation failed", span))?;
        for ty in signature.inputs.iter().rev() {
            let operand = state.pop();
            if kir::is_owner(self.type_context, *ty) && !matches!(operand, Operand::Resource(_)) {
                return Err(error(
                    "O100",
                    "callee resource parameter requires known ownership provenance",
                    span,
                ));
            }
            if !kir::is_owner(self.type_context, *ty) && matches!(operand, Operand::Resource(_)) {
                return Err(error(
                    "K001",
                    "scalar callee parameter received a resource after type checking",
                    span,
                ));
            }
            arguments.push(operand);
        }
        arguments.reverse();
        let mut temporaries = BTreeSet::new();
        // All explicit take moves precede loan acquisition, just as ordinary
        // lower_word emits BufferMove before its modular Call instruction.
        for (argument, mode) in arguments.iter_mut().zip(&signature.modes) {
            if let Operand::Resource(place) = *argument {
                if *mode == ParameterMode::Take {
                    *argument = Operand::Resource(self.move_place(state, place, id, span)?);
                } else if !self.named(state, place, span)?
                    && (!state.cursor.is_borrowed(place) || self.retained.contains_key(&place))
                {
                    self.budget
                        .charge(1, 1, std::mem::size_of::<Place>(), span)?;
                    temporaries.insert(place);
                }
            }
        }
        if let Some(authority) = self.shared {
            let mut owner_arguments = Vec::new();
            let mut owners = Vec::new();
            let mut views = Vec::new();
            let mut source_result_ordinals = Vec::new();
            self.budget
                .charge(signature.result_loans.len(), 0, 0, span)?;
            let borrowed_count = signature.result_loans.iter().flatten().count();
            let ordinal_bytes = borrowed_count
                .checked_mul(std::mem::size_of::<usize>())
                .ok_or_else(|| error("O300", "omitted call ordinal map overflow", span))?;
            self.budget
                .charge(borrowed_count, borrowed_count, ordinal_bytes, span)?;
            source_result_ordinals
                .try_reserve_exact(borrowed_count)
                .map_err(|_| error("O300", "omitted call ordinal map reservation failed", span))?;
            let mut outputs = Vec::new();
            self.budget.charge(slots, 0, 0, span)?;
            let argument_count = arguments
                .iter()
                .filter(|argument| matches!(argument, Operand::Resource(_)))
                .count();
            let owner_count = signature
                .outputs
                .iter()
                .zip(&signature.result_loans)
                .filter(|(ty, relation)| {
                    relation.is_none() && kir::is_owner(self.type_context, **ty)
                })
                .count();
            let buffer_entries = argument_count
                .checked_add(owner_count)
                .and_then(|entries| entries.checked_add(borrowed_count))
                .and_then(|entries| entries.checked_add(signature.outputs.len()))
                .ok_or_else(overflow)?;
            let buffer_bytes = buffer_entries.checked_mul(128).ok_or_else(overflow)?;
            self.budget.charge(0, buffer_entries, buffer_bytes, span)?;
            owner_arguments
                .try_reserve_exact(argument_count)
                .and_then(|_| owners.try_reserve_exact(owner_count))
                .and_then(|_| views.try_reserve_exact(borrowed_count))
                .and_then(|_| outputs.try_reserve_exact(signature.outputs.len()))
                .map_err(|_| {
                    error(
                        "O300",
                        "source call result/control reservation failed",
                        span,
                    )
                })?;
            let mut retained_sources = BTreeSet::new();
            for (ordinal, ((argument, ty), mode)) in arguments
                .iter()
                .zip(&signature.inputs)
                .zip(&signature.modes)
                .enumerate()
            {
                let Operand::Resource(place) = *argument else {
                    continue;
                };
                let kind = match mode {
                    ParameterMode::Take => o::InputKind::Owned,
                    ParameterMode::In => o::InputKind::Shared,
                    ParameterMode::InOut => o::InputKind::Exclusive,
                    ParameterMode::Copy => {
                        return Err(error("O107", "owning source call uses Copy mode", span));
                    }
                };
                let loan = self.loan(span)?;
                let region = state
                    .cursor
                    .projection_views()
                    .into_iter()
                    .find(|(view, _)| *view == place)
                    .map_or(o::Region(0), |(_, region)| region);
                owner_arguments.push((
                    ordinal,
                    place,
                    kind,
                    authority
                        .ownership_contract(crate::check::data_sort(*ty, span)?)?
                        .clone(),
                    loan,
                    region,
                ));
            }
            for (result_index, (ty, relation)) in signature
                .outputs
                .iter()
                .zip(&signature.result_loans)
                .enumerate()
            {
                if !kir::is_owner(self.type_context, *ty) {
                    outputs.push(Operand::Scalar);
                    continue;
                }
                let output = self.place(span)?;
                outputs.push(Operand::Resource(output));
                if let Some(relation) = relation {
                    let Operand::Resource(input) = arguments[relation.input] else {
                        return Err(error(
                            "RL004",
                            "returned source view lacks owning argument",
                            span,
                        ));
                    };
                    if !self.named(state, input, span)? && !self.retained.contains_key(&input) {
                        return Err(error(
                            "RL010",
                            "returned source view requires named owner or retained input",
                            span,
                        ));
                    }
                    let loan = self.loan(span)?;
                    let projection =
                        authority.result_projection(self.function_indices[name], result_index)?;
                    let region = state
                        .cursor
                        .projection_views()
                        .into_iter()
                        .find(|(view, _)| *view == input)
                        .map_or(o::Region(0), |(_, region)| region);
                    let kind = if relation.mode == crate::ast::ParameterMode::In {
                        LoanKind::Shared
                    } else {
                        LoanKind::Exclusive
                    };
                    views.push((relation.input, output, projection, loan, kind, region));
                    source_result_ordinals.push(result_index);
                    self.retained.insert(output, kind);
                    if temporaries.contains(&input) && self.retained.contains_key(&input) {
                        retained_sources.insert(input);
                    }
                } else {
                    owners.push((
                        result_index,
                        output,
                        authority
                            .ownership_contract(crate::check::data_sort(*ty, span)?)?
                            .clone(),
                    ));
                }
            }
            self.apply(
                state,
                Op::SourceAffineCall {
                    contract: o::SourceAffineCall::new_source(owner_arguments, owners, views)
                        .with_source_result_ordinals(source_result_ordinals)
                        .bind_cursor(
                            self.function_indices[name],
                            self.region_table.ok_or_else(|| {
                                error(
                                    "O107",
                                    "omitted source call lacks a sealed relation arena",
                                    span,
                                )
                            })?,
                        ),
                },
                id,
                span,
            )?;
            if !state.cursor.source_may_return() {
                for output in outputs {
                    if let Operand::Resource(place) = output {
                        self.retained.remove(&place);
                    }
                }
                self.mark_nonreturn(state, span)?;
                return Ok(());
            }
            for place in &retained_sources {
                self.apply(state, Op::HideView { place: *place }, id, span)?;
            }
            for place in temporaries {
                if !retained_sources.contains(&place) {
                    self.drop_place(state, place, false, id, span)?;
                }
            }
            for output in outputs {
                self.budget.push(&mut state.stack, output, span)?;
            }
            return Ok(());
        }
        if signature.result_loans.iter().any(Option::is_some) {
            let controls = arguments.len().saturating_add(signature.outputs.len());
            self.budget.charge(
                controls.saturating_add(1),
                controls.saturating_mul(4),
                controls.saturating_mul(128),
                span,
            )?;
            let mut borrowed = Vec::new();
            let mut takes = Vec::new();
            borrowed
                .try_reserve_exact(arguments.len())
                .and_then(|_| takes.try_reserve_exact(arguments.len()))
                .map_err(|_| error("O300", "omitted call argument reservation failed", span))?;
            for (ordinal, (argument, mode)) in arguments.iter().zip(&signature.modes).enumerate() {
                let Operand::Resource(place) = *argument else {
                    continue;
                };
                match mode {
                    ParameterMode::Take => takes.push(place),
                    ParameterMode::In | ParameterMode::InOut => {
                        let loan = self.loan(span)?;
                        let region = state
                            .cursor
                            .projection_views()
                            .into_iter()
                            .find(|(view, _)| *view == place)
                            .map_or(o::Region(0), |(_, region)| region);
                        borrowed.push((
                            ordinal,
                            place,
                            loan,
                            if *mode == ParameterMode::In {
                                LoanKind::Shared
                            } else {
                                LoanKind::Exclusive
                            },
                            region,
                        ));
                    }
                    ParameterMode::Copy => {
                        return Err(error(
                            "RL004",
                            "resource argument cannot use Copy mode",
                            span,
                        ));
                    }
                }
            }
            let mut outputs = Vec::new();
            let mut views = Vec::new();
            let mut owners = Vec::new();
            outputs
                .try_reserve_exact(signature.outputs.len())
                .and_then(|_| {
                    views.try_reserve_exact(
                        signature
                            .result_loans
                            .iter()
                            .filter(|r| r.is_some())
                            .count(),
                    )
                })
                .and_then(|_| owners.try_reserve_exact(signature.outputs.len()))
                .map_err(|_| error("O300", "omitted call result reservation failed", span))?;
            let mut retained_sources = BTreeSet::new();
            for (ty, relation) in signature.outputs.iter().zip(&signature.result_loans) {
                if let Some(relation) = relation {
                    let Operand::Resource(source) = arguments[relation.input] else {
                        return Err(error(
                            "RL003",
                            "result relation lacks an authenticated resource input",
                            span,
                        ));
                    };
                    if !self.named(state, source, span)? && !self.retained.contains_key(&source) {
                        return Err(error(
                            "RL010",
                            "returned call requires a named owner or a live view",
                            span,
                        ));
                    }
                    let output = self.place(span)?;
                    let loan = self.loan(span)?;
                    let kind = if relation.mode == ParameterMode::In {
                        LoanKind::Shared
                    } else {
                        LoanKind::Exclusive
                    };
                    let region = state
                        .cursor
                        .projection_views()
                        .into_iter()
                        .find(|(view, _)| *view == source)
                        .map_or(o::Region(0), |(_, region)| region);
                    views.push((
                        relation.input,
                        output,
                        self.copy_loan_path(&relation.path, span)?,
                        loan,
                        kind,
                        region,
                    ));
                    self.retained.insert(output, kind);
                    if !self.named(state, source, span)? && self.retained.contains_key(&source) {
                        retained_sources.insert(source);
                    }
                    outputs.push(Operand::Resource(output));
                } else if kir::is_owner(self.type_context, *ty) {
                    let output = self.place(span)?;
                    owners.push((
                        output,
                        self.type_context
                            .ownership_shape(
                                crate::check::data_sort(*ty, span)?,
                                Default::default(),
                            )
                            .map_err(|e| error("RL004", e.to_string(), span))?,
                    ));
                    outputs.push(Operand::Resource(output));
                } else {
                    outputs.push(Operand::Scalar);
                }
            }
            self.apply(
                state,
                Op::CallReturnedLoans {
                    contract: o::ReturnedLoanCall::new(borrowed, views, takes, owners),
                },
                id,
                span,
            )?;
            for place in &retained_sources {
                self.apply(state, Op::HideView { place: *place }, id, span)?;
            }
            for place in temporaries {
                if !retained_sources.contains(&place) {
                    self.drop_place(state, place, false, id, span)?;
                }
            }
            for output in outputs {
                self.budget.push(&mut state.stack, output, span)?;
            }
            return Ok(());
        }
        let mut takes = Vec::new();
        let mut loans = Vec::new();
        for (argument, mode) in arguments.iter().zip(&signature.modes) {
            let Operand::Resource(place) = argument else {
                continue;
            };
            match mode {
                ParameterMode::Take => takes.push(*place),
                ParameterMode::In | ParameterMode::InOut => {
                    let loan = self.loan(span)?;
                    self.apply(
                        state,
                        Op::Borrow {
                            loan,
                            place: *place,
                            kind: if *mode == ParameterMode::In {
                                LoanKind::Shared
                            } else {
                                LoanKind::Exclusive
                            },
                            region: state
                                .cursor
                                .projection_views()
                                .into_iter()
                                .find(|(view, _)| view == place)
                                .map_or(o::Region(0), |(_, region)| region),
                        },
                        id,
                        span,
                    )?;
                    loans.push(loan);
                }
                ParameterMode::Copy => {
                    return Err(error("K001", "checked buffer call has a Copy mode", span));
                }
            }
        }
        let mut outputs = Vec::with_capacity(signature.outputs.len());
        let mut results = Vec::new();
        let mut typed_results = Vec::new();
        let mut variant_results = Vec::new();
        for ty in &signature.outputs {
            if kir::is_owner(self.type_context, *ty) {
                let place = self.place(span)?;
                outputs.push(Operand::Resource(place));
                results.push(place);
                if matches!(
                    self.type_context
                        .definition_of(crate::check::data_sort(*ty, span)?),
                    Ok(crate::type_context::TypeDefinition::TaggedUnion { .. })
                ) {
                    variant_results.push((
                        place,
                        self.type_context
                            .union_ownership_shape(
                                crate::check::data_sort(*ty, span)?,
                                Default::default(),
                            )
                            .map_err(|e| error("K006", e.to_string(), span))?,
                    ));
                } else {
                    typed_results.push((
                        place,
                        self.type_context
                            .ownership_shape(
                                crate::check::data_sort(*ty, span)?,
                                Default::default(),
                            )
                            .map_err(|e| error("K006", e.to_string(), span))?,
                    ));
                }
            } else {
                outputs.push(Operand::Scalar);
            }
        }
        self.apply(
            state,
            if !variant_results.is_empty() {
                Op::CallBoundaryVariants {
                    callee: name.to_owned(),
                    takes,
                    ordinary_results: typed_results,
                    results: variant_results,
                }
            } else if self.returned_loans
                || signature.inputs.iter().chain(&signature.outputs).any(|ty| {
                    matches!(ty.data(), Some(Type::Defined(_)))
                        && kir::is_owner(self.type_context, *ty)
                })
            {
                Op::CallBoundaryTyped {
                    callee: name.to_owned(),
                    takes,
                    results: typed_results,
                }
            } else {
                Op::CallBoundary {
                    callee: name.to_owned(),
                    takes,
                    results,
                }
            },
            id,
            span,
        )?;
        for loan in loans {
            self.apply(state, Op::EndLoan { loan }, id, span)?;
        }
        for place in temporaries {
            self.drop_place(state, place, false, id, span)?;
        }
        for output in outputs {
            self.budget.push(&mut state.stack, output, span)?;
        }
        Ok(())
    }
}

fn continuation_inventory(
    mapping: &SourceFunction<'_>,
    budget: &mut Budget,
) -> Result<Vec<bool>, Diagnostic> {
    budget.charge(
        mapping.nodes.len().saturating_add(1),
        mapping.nodes.len(),
        mapping.nodes.len(),
        mapping.function.span,
    )?;
    let mut continues = vec![true; mapping.nodes.len()];
    for (id, node) in mapping.nodes.iter().enumerate().rev() {
        let mut block_continues = |body: &Block| -> Result<bool, Diagnostic> {
            budget.charge(body.len().saturating_add(1), 0, 0, node.span)?;
            for child in body {
                if !continues[mapping.node_id(child)?] {
                    return Ok(false);
                }
            }
            Ok(true)
        };
        continues[id] = match &node.kind {
            NodeKind::Cpu(_) => {
                return Err(error(
                    "K006",
                    "CPU source requires a separate resource proof; omitted CPU operations cannot use data resource validation",
                    node.span,
                ));
            }
            NodeKind::SharedMatch {
                success_body,
                failure_body,
                ..
            } => {
                let yes = block_continues(success_body)?;
                let no = block_continues(failure_body)?;
                yes || no
            }
            NodeKind::VariantMatch { arms, .. } => {
                let mut live = false;
                for (_, body) in arms {
                    live |= block_continues(body)?;
                }
                live
            }
            NodeKind::Trap => false,
            NodeKind::If {
                then_body,
                else_body,
            } => {
                let yes = block_continues(then_body)?;
                let no = block_continues(else_body)?;
                yes || no
            }
            NodeKind::While { condition, .. } => block_continues(condition)?,
            NodeKind::FieldWith { body, .. } | NodeKind::OctetWith { body, .. } => {
                block_continues(body)?
            }
            _ => true, // Callee may trap/nonterminate, but its normal contract continues.
        };
    }
    Ok(continues)
}

fn namespace_startup(
    resource: &crate::resources::VerifiedFunction,
    budget: &mut Budget,
    span: Span,
) -> Result<(u32, u32), Diagnostic> {
    let blocks = &resource.certificate().program().blocks;
    budget.charge(blocks.len().saturating_add(1), 0, 0, span)?;
    let operations = blocks
        .iter()
        .try_fold(0usize, |n, block| n.checked_add(block.operations.len()))
        .ok_or_else(|| {
            error(
                "O300",
                "omitted-source namespace operation inventory overflow",
                span,
            )
        })?;
    let entries = resource
        .places()
        .len()
        .checked_add(operations)
        .and_then(|n| n.checked_add(1))
        .ok_or_else(|| error("O300", "omitted-source namespace inventory overflow", span))?;
    budget
        .charge(entries, 0, 0, span)
        .map_err(|mut diagnostic| {
            diagnostic
                .message
                .push_str("\nphase: verified namespace startup");
            diagnostic
        })?;
    let next_place = resource
        .places()
        .values()
        .map(|place| place.0)
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| error("O300", "source resource place namespace exhausted", span))?;
    let mut maximum_loan = 0u32;
    for operation in blocks.iter().flat_map(|block| &block.operations) {
        match operation {
            Op::Borrow { loan, .. }
            | Op::AccessLoan { loan, .. }
            | Op::EndLoan { loan }
            | Op::Project { loan, .. }
            | Op::ProjectOctets { loan, .. }
            | Op::SharedPayloadBorrow { loan, .. }
            | Op::ViewBorrow { loan, .. } => maximum_loan = maximum_loan.max(loan.0),
            Op::SourceAffineCall { contract } => {
                for (_, _, _, _, loan, _) in contract.arguments() {
                    budget.charge(1, 0, 0, span)?;
                    maximum_loan = maximum_loan.max(loan.0);
                }
                for (_, _, _, loan, _, _) in contract.source_results() {
                    budget.charge(1, 0, 0, span)?;
                    maximum_loan = maximum_loan.max(loan.0);
                }
            }
            Op::CallReturnedLoans { contract } => {
                for (_, _, loan, _, _) in contract.arguments() {
                    budget.charge(1, 0, 0, span)?;
                    maximum_loan = maximum_loan.max(loan.0);
                }
                for (_, _, _, loan, _, _) in contract.results() {
                    budget.charge(1, 0, 0, span)?;
                    maximum_loan = maximum_loan.max(loan.0);
                }
            }
            Op::BindReturnedEdges { contract } => {
                for (_, _, loan) in contract.bindings() {
                    budget.charge(1, 0, 0, span)?;
                    maximum_loan = maximum_loan.max(loan.0);
                }
            }
            _ => {}
        }
    }
    let next_loan = maximum_loan
        .checked_add(1)
        .ok_or_else(|| error("O300", "source resource loan namespace exhausted", span))?;
    if next_loan >= o::HIDDEN_LOAN_BASE {
        return Err(error(
            "O300",
            "source ordinary loan namespace exhausted",
            span,
        ));
    }
    Ok((next_place, next_loan))
}

fn bind_signatures(
    lowering: &SourceLowering<'_>,
    ir: &kir::VerifiedProgram,
    signatures: &BTreeMap<String, Signature>,
    cpu: Option<&crate::check::CpuSourceAuthority<'_>>,
    budget: &mut Budget,
) -> Result<(), Diagnostic> {
    budget.charge(
        ir.program()
            .functions
            .len()
            .saturating_add(lowering.program.functions.len())
            .saturating_add(1),
        0,
        0,
        Span::default(),
    )?;
    if signatures.len() != lowering.program.functions.len() {
        return Err(error(
            "K001",
            "source signature inventory differs from paired invocation",
            Span::default(),
        ));
    }
    let mut functions = BTreeMap::new();
    for function in &ir.program().functions {
        budget.name_lookup(functions.len(), &function.name, Span::default())?;
        budget.charge(1, 1, 32, Span::default())?;
        functions.insert(function.name.as_str(), function);
    }
    for function in &lowering.program.functions {
        budget.name_lookup(signatures.len(), &function.name, function.span)?;
        let signature = signatures
            .get(&function.name)
            .ok_or_else(|| error("K001", "paired source signature is missing", function.span))?;
        let items = signature
            .inputs
            .len()
            .checked_add(signature.outputs.len())
            .and_then(|n| n.checked_add(signature.modes.len()))
            .and_then(|n| n.checked_add(function.inputs.len()))
            .and_then(|n| n.checked_add(function.outputs.len()))
            .and_then(|n| n.checked_add(function.params.len()))
            .ok_or_else(|| {
                error(
                    "O300",
                    "paired signature item inventory overflow",
                    function.span,
                )
            })?;
        budget.charge(items.saturating_add(1), 0, 0, function.span)?;
        for sort in signature
            .inputs
            .iter()
            .chain(&signature.outputs)
            .chain(&function.inputs)
            .chain(&function.outputs)
        {
            if let Some(cpu) = cpu {
                cpu.workers().normalize_sort(*sort, function.span)?;
            } else {
                crate::check::data_sort(*sort, function.span)?;
            }
        }
        for relations in [&signature.result_loans, &function.result_loans] {
            budget.charge(relations.len(), 0, 0, function.span)?;
            for relation in relations.iter().flatten() {
                budget.charge(relation.path.len(), 0, 0, function.span)?;
                if relation.path.len() > 256 {
                    return Err(error("O300", "returned path depth exceeded", function.span));
                }
                if cpu.is_none()
                    && !ir.program().profile.is_shared()
                    && relation
                        .path
                        .iter()
                        .any(|step| !matches!(step, crate::ast::LoanPathStep::RecordField(_)))
                {
                    return Err(error(
                        "RL005",
                        "shared payload returned paths are unsupported",
                        function.span,
                    ));
                }
            }
        }
        let valid = if function.kind == crate::ast::FunctionKind::ExternC {
            signature.inputs == function.inputs
                && signature.outputs == function.outputs
                && signature.result_loans == function.result_loans
                && signature.result_loans.iter().all(Option::is_none)
                && signature.modes.len() == function.params.len()
                && signature
                    .modes
                    .iter()
                    .zip(&function.params)
                    .all(|(mode, parameter)| {
                        *mode == parameter.mode && *mode == ParameterMode::Copy
                    })
                && signature
                    .inputs
                    .iter()
                    .chain(&signature.outputs)
                    .all(|sort| {
                        sort.is_scalar()
                            || sort.data().is_some_and(|ty| {
                                matches!(ty, crate::ast::Type::Defined(_))
                                    && ir.type_context().definition_of(ty).is_ok_and(|d| {
                                        matches!(
                                            d,
                                            crate::type_context::TypeDefinition::Record { .. }
                                        )
                                    })
                                    && ir
                                        .type_context()
                                        .capabilities_of(ty)
                                        .is_ok_and(|caps| caps.copy)
                            })
                    })
        } else {
            budget.name_lookup(functions.len(), &function.name, function.span)?;
            let typed = functions.get(function.name.as_str()).ok_or_else(|| {
                error(
                    "K001",
                    "paired source function has no typed IR interface",
                    function.span,
                )
            })?;
            let typed_items = typed
                .inputs
                .len()
                .checked_add(typed.outputs.len())
                .and_then(|n| n.checked_add(typed.input_modes.len()))
                .ok_or_else(|| {
                    error(
                        "O300",
                        "typed interface item inventory overflow",
                        function.span,
                    )
                })?;
            budget.charge(typed_items.saturating_add(1), 0, 0, function.span)?;
            for sort in typed.inputs.iter().chain(&typed.outputs) {
                if let Some(cpu) = cpu {
                    cpu.workers().normalize_sort(*sort, function.span)?;
                } else {
                    kir::data_sort(*sort, function.span)?;
                }
            }
            signature.inputs == typed.inputs
                && signature.outputs == typed.outputs
                && signature.modes == typed.input_modes
                && signature.result_loans == typed.result_loans
                && function.result_loans == typed.result_loans
                && function.input_modes == typed.input_modes
        };
        if !valid {
            return Err(error(
                "K001",
                "concrete signature differs from paired source/IR invocation",
                function.span,
            ));
        }
    }
    Ok(())
}

/// Authenticate the whole source inventory before examining any omitted path.
/// A successful result is a static source check, never an execution permit.
fn bind_cpu_source(
    lowering: &SourceLowering<'_>,
    ir: &kir::VerifiedProgram,
    signatures: &BTreeMap<String, Signature>,
    authority: &crate::check::CpuSourceAuthority<'_>,
    budget: &mut Budget,
) -> Result<(), Diagnostic> {
    use crate::ast::{ControlRef, ControlType, InterfaceSort};
    let span = Span::default();
    if !ir.program().profile.is_cpu()
        || !authority.source().profile.is_cpu()
        || !std::ptr::eq(lowering.program, authority.program())
        || !authority.source_types().is_cpu_source()
        || !ir
            .type_context()
            .matches_raw_table(&authority.program().types)
    {
        return Err(error(
            "K006",
            "CPU omitted source has foreign source authority",
            span,
        ));
    }
    lowering.validate_ir_binding(ir)?;
    lowering.validate_source_coverage()?;
    authority.workers().validate_tables(
        &authority.program().types,
        &authority.program().controls,
        span,
    )?;
    budget.charge(
        authority.program().controls.len().saturating_add(1),
        0,
        0,
        span,
    )?;
    // Unused descriptors matter too: a control reference cannot hide an invalid
    // worker dependency, payload capability or ungrounded generic substitution.
    for (index, control) in authority.program().controls.iter().enumerate() {
        authority
            .workers()
            .normalize_sort(InterfaceSort::Control(ControlRef(index)), span)?;
        match control {
            ControlType::Task(worker)
            | ControlType::TaskSpawn(worker)
            | ControlType::TaskOutcome(worker) => {
                budget.charge(
                    worker.type_arguments.len().saturating_add(1),
                    0,
                    0,
                    worker.span,
                )?;
                crate::check::cpu_source_semantics::checked_worker_with_instances(
                    authority.program(),
                    ir.type_context(),
                    authority.workers(),
                    worker,
                    worker.span,
                )?;
            }
            ControlType::Sender(payload)
            | ControlType::Receiver(payload)
            | ControlType::ChannelSend(payload)
            | ControlType::ChannelReceive(payload) => {
                let capabilities = ir
                    .type_context()
                    .capabilities_of(*payload)
                    .map_err(|cause| crate::check::type_context_error(cause, span))?;
                if !capabilities.transfer {
                    return Err(error(
                        "K006",
                        "CPU channel payload does not prove Transfer",
                        span,
                    ));
                }
            }
            ControlType::TaskError => {}
        }
    }
    bind_signatures(lowering, ir, signatures, Some(authority), budget)
}

fn validate_cpu_node_types(
    lowering: &SourceLowering<'_>,
    authority: &crate::check::CpuSourceAuthority<'_>,
    data: &crate::shared_source_types::SharedAffineAuthority<'_>,
    budget: &mut Budget,
) -> Result<(), Diagnostic> {
    use crate::check::{CpuNodeRowFact, CpuNodeSortFact};
    // Interned rows are shared between nodes. Validate each row once, while
    // still requiring an authenticated node lookup for every original node.
    let mut rows = BTreeMap::<usize, bool>::new();
    let mut path = Vec::new();
    for (&function, mapping) in &lowering.functions {
        for node in &mapping.nodes {
            budget.charge(1, 0, 0, node.span)?;
            let facts = authority.node_types(function, node)?;
            for mut row in [facts.before, facts.after] {
                path.clear();
                loop {
                    budget.charge(1, 0, 0, node.span)?;
                    match rows.get(&row) {
                        Some(true) => break,
                        Some(false) => {
                            return Err(error(
                                "K001",
                                "CPU source row facts contain a cycle",
                                node.span,
                            ));
                        }
                        None => {}
                    }
                    budget.charge(1, 2, 80, node.span)?;
                    if path.len() > budget.max_stack {
                        return Err(error(
                            "O300",
                            "CPU source row depth budget exceeded",
                            node.span,
                        ));
                    }
                    path.try_reserve(1).map_err(|_| {
                        error("O300", "CPU source row path reservation failed", node.span)
                    })?;
                    rows.insert(row, false);
                    path.push(row);
                    match authority.row_fact(row)? {
                        CpuNodeRowFact::Empty | CpuNodeRowFact::Open { .. } => break,
                        CpuNodeRowFact::Push { prefix, sort } => {
                            match sort.as_ref() {
                                CpuNodeSortFact::Exact(sort) => match sort {
                                    crate::ast::InterfaceSort::Data(ty) => {
                                        data.validate_type(*ty)?
                                    }
                                    crate::ast::InterfaceSort::Control(_) => {
                                        authority.workers().normalize_sort(*sort, node.span)?;
                                    }
                                },
                                CpuNodeSortFact::DataAlternatives { types, .. } => {
                                    budget.charge(
                                        types.len().saturating_add(1),
                                        0,
                                        0,
                                        node.span,
                                    )?;
                                    if types.is_empty() {
                                        return Err(error(
                                            "K001",
                                            "CPU source data alternatives are empty",
                                            node.span,
                                        ));
                                    }
                                    for ty in types {
                                        data.validate_type(*ty)?;
                                    }
                                }
                            }
                            row = *prefix;
                        }
                    }
                }
                for row in path.drain(..) {
                    rows.insert(row, true);
                }
            }
        }
    }
    Ok(())
}

fn validate_cpu_coverage(
    lowering: &SourceLowering<'_>,
    evidence: &crate::resources::CpuOmittedSourceEvidence,
    budget: &mut Budget,
) -> Result<(), Diagnostic> {
    let checked = evidence.checked_nodes();
    budget.charge(checked.len().saturating_add(1), 0, 0, Span::default())?;
    for (&function, nodes) in checked {
        let mapping = lowering.functions.get(&function).ok_or_else(|| {
            error(
                "K001",
                "CPU omitted coverage names a foreign source function",
                Span::default(),
            )
        })?;
        budget.charge(nodes.len().saturating_add(1), 0, 0, mapping.function.span)?;
        for &node in nodes {
            if node >= mapping.nodes.len() {
                return Err(error(
                    "K001",
                    "CPU omitted coverage names a foreign source node",
                    mapping.function.span,
                ));
            }
        }
    }
    for (&function, mapping) in &lowering.functions {
        budget.charge(
            mapping.nodes.len().saturating_add(1),
            0,
            0,
            mapping.function.span,
        )?;
        for (id, node) in mapping.nodes.iter().enumerate() {
            if mapping.node_id(node)? != id
                || !checked
                    .get(&function)
                    .is_some_and(|nodes| nodes.contains(&id))
            {
                return Err(error(
                    "K001",
                    "omitted CPU source node lacks typed ownership validation coverage",
                    node.span,
                ));
            }
        }
    }
    Ok(())
}

#[path = "dead_resources_bottom.rs"]
mod bottom_walk;

/// Every source node a descriptor's own declarations name must be one of the
/// nodes it claims to cover.
fn cpu_bottom_require_covered(
    referenced: impl IntoIterator<Item = usize>,
    covered: &BTreeSet<usize>,
    span: Span,
) -> Result<(), Diagnostic> {
    for node in referenced {
        if !covered.contains(&node) {
            return Err(error(
                "K001",
                "CPU bottom declaration names a source node outside its checked coverage",
                span,
            ));
        }
    }
    Ok(())
}

/// Genuine non-executable descriptor verification: authenticates the actual
/// nonreturn checkpoint, walks every covered source node and every hypothetical
/// graph instruction of the staged bottom, and only then asks the ownership
/// kernel to issue its certificate for the issuer read back from the checkpoint.
/// A staging row, declaration label or Builder visit alone never certifies.
fn cpu_bottom_descriptor_verifier<'a>(
    mapping: &SourceFunction<'_>,
    ir: &kir::VerifiedProgram,
    staging: &crate::resources::CpuBottomStaging<'a>,
    authority: &crate::check::CpuSourceAuthority<'_>,
    data: &crate::shared_source_types::SharedAffineAuthority<'_>,
    limits: &o::VerificationLimits,
    budget: &mut o::CursorBudget,
) -> Result<o::CpuBottomDescriptorCertificate<'a>, Diagnostic> {
    let descriptor = staging.descriptor;
    let source_function = descriptor.source_function();
    let span = mapping
        .nodes
        .get(descriptor.source_node())
        .map_or(mapping.function.span, |node| node.span);
    let cursor_error = |cause: o::CursorError| error(cause.code, cause.message, span);
    let covered = descriptor.covered_nodes();
    // The sealed boundary decides which declared owners can exist at all.
    let mut absent_calls = BTreeSet::new();
    match descriptor.checkpoint().kind() {
        kir::CpuCheckpointKind::Terminal | kir::CpuCheckpointKind::CallContinuation => {
            if descriptor.checkpoint().kind() == kir::CpuCheckpointKind::CallContinuation {
                let receipts = staging
                    .actual
                    .cpu_no_normal_call_receipts(budget)
                    .map_err(cursor_error)?
                    .ok_or_else(|| {
                        error(
                            "O107",
                            "CPU bottom call checkpoint lacks its sealed no-normal receipt",
                            span,
                        )
                    })?;
                for receipt in receipts {
                    let (_, block, instruction) = receipt.site();
                    absent_calls.insert((block, instruction));
                }
            }
        }
        kir::CpuCheckpointKind::Variant => {}
        kir::CpuCheckpointKind::NodeEntry => {
            return Err(error(
                "O107",
                "CPU bottom descriptor has no verification rule for a node-entry checkpoint",
                span,
            ));
        }
    }
    // All-node walk: each covered source node is an authenticated original
    // node with typed facts, and no node is an unelaborated generic form.
    budget
        .charge_metadata(covered.len().saturating_add(1), 0, 0)
        .map_err(cursor_error)?;
    for &node in covered {
        let source = mapping.nodes.get(node).copied().ok_or_else(|| {
            error(
                "K001",
                "CPU bottom declaration has a foreign source node",
                span,
            )
        })?;
        if mapping.node_id(source)? != node {
            return Err(error(
                "K001",
                "CPU bottom declaration node differs from its authenticated source graph",
                source.span,
            ));
        }
        authority.node_types(source_function, source)?;
        if matches!(
            source.kind,
            NodeKind::GenericCall { .. }
                | NodeKind::FieldActionExpr { .. }
                | NodeKind::RecordNewExpr(_)
                | NodeKind::VariantNewExpr { .. }
                | NodeKind::VariantMatchExpr { .. }
                | NodeKind::RecordGetExpr { .. }
                | NodeKind::FieldBorrowExpr { .. }
                | NodeKind::FieldWithExpr { .. }
        ) {
            return Err(error(
                "G901",
                "unelaborated generic source reached CPU bottom verification",
                source.span,
            ));
        }
    }
    cpu_bottom_require_covered(
        descriptor
            .row_plan()
            .continuations()
            .iter()
            .map(|continuation| continuation.source_node)
            .chain(
                descriptor
                    .free_terms()
                    .iter()
                    .filter_map(|term| match term.definition {
                        kir::CpuBottomDefinition::Algebra { source_node, .. } => Some(source_node),
                        _ => None,
                    }),
            ),
        covered,
        span,
    )?;
    // All-kind walk over the staged declaration graph.
    let graph = descriptor.graph();
    let original = ir
        .program()
        .functions
        .get(descriptor.function())
        .ok_or_else(|| {
            error(
                "K001",
                "CPU bottom proof lacks its original typed function",
                span,
            )
        })?;
    let first = staging.binding.historical_block_count();
    if first < original.blocks.len()
        || first > descriptor.entry().0
        || graph.blocks.len() > limits.max_blocks
        || graph.blocks.get(descriptor.entry().0).is_none()
    {
        return Err(error(
            "O300",
            "CPU bottom declaration region is malformed or exceeds the block limit",
            span,
        ));
    }
    let context = ir.type_context();
    let worker_modes = |worker: &crate::ast::WorkerReference| {
        authority
            .workers()
            .record(worker, span)
            .map(|record| record.input_modes().to_vec())
    };
    let mut walk = bottom_walk::DeclWalk {
        graph,
        context,
        workers: &worker_modes,
        first,
        sorts: BTreeMap::new(),
        budget,
    };
    let mut initial = bottom_walk::Flow::new(
        staging
            .actual
            .cpu_actual_scopes(walk.budget)
            .map_err(cursor_error)?,
    );
    walk.charge(descriptor.free_terms().len().saturating_add(1), 0, 0, span)?;
    for term in descriptor.free_terms() {
        let Some(value) = term.value else { continue };
        let scalar_row = matches!(
            term.definition,
            kir::CpuBottomDefinition::Open { .. } | kir::CpuBottomDefinition::Algebra { .. }
        );
        if scalar_row && walk.resource(value) {
            return Err(error(
                "K001",
                "CPU bottom missing operand supplies an owning or control value",
                span,
            ));
        }
        if walk.sorts.insert(value.id, value.ty).is_some() {
            return Err(error("K001", "CPU bottom declares one value twice", span));
        }
        if !walk.resource(value) {
            initial.declare(value.id, None);
            continue;
        }
        // Declared logical outputs of a no-normal call start live; every other
        // original resource takes its availability from the actual checkpoint.
        let standing = match term.definition {
            kir::CpuBottomDefinition::Operation {
                block, instruction, ..
            } if absent_calls.contains(&(block.0, instruction)) => {
                (bottom_walk::Standing::Owned, false)
            }
            _ => {
                let control = matches!(value.ty, crate::ast::InterfaceSort::Control(_));
                // The value table of the actual source state names controls and data capture
                // proxies. A proxy is a view of its owner, not the owner: the place it aliases
                // would report the owner's own availability.
                let by_value = staging
                    .actual
                    .cpu_actual_control_standing(value, walk.budget)
                    .map_err(cursor_error)?;
                match by_value {
                    o::CpuActualStanding::Shared if !control => {
                        (bottom_walk::Standing::ViewShared, false)
                    }
                    o::CpuActualStanding::Exclusive if !control => {
                        (bottom_walk::Standing::ViewExclusive, false)
                    }
                    _ if control => bottom_walk::Standing::from_actual(by_value),
                    _ => {
                        let place = staging.places.get(&value.id).copied().ok_or_else(|| {
                            error(
                                "K001",
                                "CPU bottom actual owner has no ownership place",
                                span,
                            )
                        })?;
                        let actual = staging
                            .actual
                            .cpu_actual_owner_standing(place, walk.budget)
                            .map_err(cursor_error)?;
                        bottom_walk::Standing::from_actual(actual)
                    }
                }
            }
        };
        initial.declare(value.id, Some(standing));
    }
    walk.declare_region(span)?;
    for sort in walk.sorts.values() {
        if let Some(ty) = sort.data() {
            data.validate_type(ty)?;
        }
    }
    walk.run(descriptor.entry().0, initial)?;
    o::CpuBottomDescriptorCertificate::issue(
        staging.actual,
        staging.issuer,
        staging.arena,
        source_function,
        covered.clone(),
        walk.budget,
    )
    .map_err(|cause| error(cause.code, cause.message, span))
}

/// Admit source coverage only from the isolated ownership descriptor kernel.
/// A declaration label, source row or Builder visit is not an owning value or
/// evidence that the corresponding source operation passed resource checks.
#[allow(clippy::too_many_arguments)]
pub(crate) fn validate_cpu_bottom_descriptors(
    lowering: &SourceLowering<'_>,
    ir: &kir::VerifiedProgram,
    signatures: &BTreeMap<String, Signature>,
    authority: &crate::check::CpuSourceAuthority<'_>,
    data: &crate::shared_source_types::SharedAffineAuthority<'_>,
    staging: &crate::resources::CpuBottomStaging<'_>,
    resource_limits: &o::VerificationLimits,
    budget: &mut o::CursorBudget,
) -> Result<o::CpuOwnedBottomDescriptorCertificate, Diagnostic> {
    let descriptor = staging.descriptor;
    let mapping = lowering
        .functions
        .get(&descriptor.source_function())
        .ok_or_else(|| {
            error(
                "K001",
                "CPU bottom proof names a foreign original source function",
                Span::default(),
            )
        })?;
    let span = mapping
        .nodes
        .get(descriptor.source_node())
        .map_or(mapping.function.span, |node| node.span);
    if !ir.program().profile.is_cpu()
        || !std::ptr::eq(lowering.program, authority.program())
        || !staging.binding.matches_descriptor(descriptor)
        || staging.function != descriptor.function()
        || !std::ptr::eq(staging.actual, descriptor.actual())
        || !std::ptr::eq(staging.context, descriptor.context())
    {
        return Err(error(
            "K006",
            "CPU bottom proof has foreign source or checkpoint authority",
            span,
        ));
    }
    let typed = ir
        .program()
        .functions
        .get(descriptor.function())
        .ok_or_else(|| {
            error(
                "K001",
                "CPU bottom proof lacks its original typed function",
                span,
            )
        })?;
    let signature = signatures.get(&mapping.function.name).ok_or_else(|| {
        error(
            "K001",
            "CPU bottom proof lacks its concrete source signature",
            span,
        )
    })?;
    let relation_paths = typed
        .result_loans
        .iter()
        .flatten()
        .try_fold(0usize, |total, relation| {
            total.checked_add(relation.path.len())
        })
        .ok_or_else(|| error("O300", "CPU bottom result-loan inventory overflow", span))?;
    let items = typed
        .inputs
        .len()
        .checked_add(typed.outputs.len())
        .and_then(|items| items.checked_add(typed.input_modes.len()))
        .and_then(|items| items.checked_add(typed.result_loans.len()))
        .and_then(|items| items.checked_add(relation_paths))
        .ok_or_else(|| error("O300", "CPU bottom interface inventory overflow", span))?;
    budget
        .charge_metadata(items.saturating_add(1), 0, 0)
        .map_err(|cause| error(cause.code, cause.message, span))?;
    if typed.name != mapping.function.name
        || signature.inputs != typed.inputs
        || signature.outputs != typed.outputs
        || signature.modes != typed.input_modes
        || signature.result_loans != typed.result_loans
    {
        return Err(error(
            "K001",
            "CPU bottom proof changed its exact original interface",
            span,
        ));
    }
    let certificate = cpu_bottom_descriptor_verifier(
        mapping,
        ir,
        staging,
        authority,
        data,
        resource_limits,
        budget,
    )?;
    if certificate.source_function() != descriptor.source_function()
        || !certificate.matches_bottom(staging.actual)
    {
        return Err(error(
            "K006",
            "CPU bottom certificate belongs to another source checkpoint",
            span,
        ));
    }
    let checked = certificate.covered_nodes();
    let bytes = checked
        .len()
        .checked_mul(std::mem::size_of::<usize>() + 64)
        .ok_or_else(|| error("O300", "CPU bottom coverage inventory overflow", span))?;
    budget
        .charge_metadata(checked.len().saturating_add(1), checked.len(), bytes)
        .map_err(|cause| error(cause.code, cause.message, span))?;
    if checked != descriptor.covered_nodes() {
        return Err(error(
            "K001",
            "CPU bottom certificate does not cover exactly its authenticated source graph",
            span,
        ));
    }
    certificate
        .retain_verified(staging, budget)
        .map_err(|cause| error(cause.code, cause.message, span))
}

/// Check omitted CPU source without producing executable or runtime authority.
/// Hypothetical source graphs use the ordinary typed lowering and ownership
/// kernel, seeded from the original verified checkpoint alternatives. Their
/// exits cannot replace authenticated executable worker-completion contracts.
pub(crate) fn validate_cpu(
    lowering: &SourceLowering<'_>,
    ir: &kir::VerifiedProgram,
    signatures: &BTreeMap<String, Signature>,
    limits: &Limits,
    authority: &crate::check::CpuSourceAuthority<'_>,
) -> Result<crate::resources::CpuOmittedSourceEvidence, Diagnostic> {
    let mut budget = Budget::new(limits);
    bind_cpu_source(lowering, ir, signatures, authority, &mut budget)?;
    let types = authority.source_types();
    let data = crate::shared_source_types::SharedAffineAuthority::new_cpu_data(
        types,
        types.roots(),
        &kir::VerificationLimits::default(),
        authority,
    )?;
    validate_cpu_node_types(lowering, authority, &data, &mut budget)?;
    let checked = crate::resources::verify_cpu_omitted_source(
        lowering, ir, signatures, limits, authority, &data,
    )?;
    validate_cpu_coverage(lowering, &checked, &mut budget)?;
    Ok(checked)
}

#[cfg(test)]
pub(crate) fn validate(
    lowering: &SourceLowering<'_>,
    ir: &kir::VerifiedProgram,
    signatures: &BTreeMap<String, Signature>,
    limits: &Limits,
) -> Result<(), Diagnostic> {
    validate_with_shared(lowering, ir, signatures, limits, None)
}
pub(crate) fn validate_with_shared(
    lowering: &SourceLowering<'_>,
    ir: &kir::VerifiedProgram,
    signatures: &BTreeMap<String, Signature>,
    limits: &Limits,
    shared: Option<&crate::shared_source_types::SharedAffineAuthority<'_>>,
) -> Result<(), Diagnostic> {
    if ir.program().profile.is_cpu() {
        return Err(error(
            "K006",
            "CPU omitted source requires private CPU source authority",
            Span::default(),
        ));
    }
    if shared.is_none() && ir.type_context().has_shared_descriptors() {
        return Err(error(
            "K006",
            "shared descriptors are unsupported in source resource validation, including unused entries",
            Span::default(),
        ));
    }
    lowering.validate_ir_binding(ir)?;
    let mut budget = Budget::new(limits);
    budget.charge(
        ir.resource_ir().functions().len().saturating_add(1),
        0,
        0,
        Span::default(),
    )?;
    let mut namespaces = BTreeMap::new();
    for (name, resource) in ir.resource_ir().functions() {
        let namespace = namespace_startup(resource, &mut budget, Span::default())?;
        budget.name_lookup(namespaces.len(), name, Span::default())?;
        budget.charge(1, 1, 32, Span::default())?;
        namespaces.insert(name.as_str(), namespace);
    }
    budget.charge(
        lowering
            .program
            .functions
            .len()
            .saturating_add(lowering.functions.len())
            .saturating_add(1),
        0,
        0,
        Span::default(),
    )?;
    let function_indices = ir
        .program()
        .functions
        .iter()
        .enumerate()
        .map(|(index, function)| (function.name.clone(), index))
        .collect::<BTreeMap<_, _>>();
    for mapping in lowering.functions.values() {
        let work = mapping
            .nodes
            .len()
            .checked_mul(6)
            .and_then(|n| n.checked_add(mapping.lowered_nodes.len()))
            .and_then(|n| {
                mapping
                    .traps
                    .len()
                    .checked_mul(4)
                    .and_then(|traps| n.checked_add(traps))
            })
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| {
                error(
                    "O300",
                    "omitted-source coverage inventory overflow",
                    mapping.function.span,
                )
            })?;
        budget.charge(work, 0, 0, mapping.function.span)?;
    }
    lowering.validate_source_coverage()?;
    bind_signatures(lowering, ir, signatures, None, &mut budget)?;
    let mut cursor_budget = o::CursorBudget::new(
        limits.max_steps,
        limits.max_steps.saturating_mul(16),
        limits.max_source_bytes.saturating_mul(16),
    );
    let resource_limits = o::VerificationLimits {
        max_live_resources: limits
            .max_stack_items
            .saturating_add(limits.max_locals)
            .min(65_536),
        max_active_loans: limits.max_stack_items.min(65_536),
        ..o::VerificationLimits::default()
    };
    for mapping in lowering.functions.values() {
        budget.name_lookup(
            ir.resource_ir().functions().len(),
            &mapping.function.name,
            mapping.function.span,
        )?;
        let resource = ir
            .resource_ir()
            .functions()
            .get(&mapping.function.name)
            .ok_or_else(|| {
                error(
                    "K001",
                    "source function has no executable resource certificate",
                    mapping.function.span,
                )
            })?;
        budget.name_lookup(
            namespaces.len(),
            &mapping.function.name,
            mapping.function.span,
        )?;
        let (next_place, next_loan) = namespaces
            .get(mapping.function.name.as_str())
            .copied()
            .ok_or_else(|| {
                error(
                    "K001",
                    "source function lacks paired namespace inventory",
                    mapping.function.span,
                )
            })?;
        let continues = continuation_inventory(mapping, &mut budget)?;
        let mut validator = Validator {
            mapping,
            places: resource.places(),
            signatures,
            function_indices: &function_indices,
            budget: &mut budget,
            cursor_budget: &mut cursor_budget,
            resource_limits: &resource_limits,
            type_context: ir.type_context(),
            shared,
            region_table: resource.certificate().source_region_table(),
            returned_loans: ir.program().profile.is_returned_loans(),
            retained: BTreeMap::new(),
            input_places: {
                let typed = ir
                    .program()
                    .functions
                    .iter()
                    .find(|f| f.name == mapping.function.name)
                    .expect("paired source signature was checked");
                typed.blocks[typed.entry.0]
                    .parameters
                    .iter()
                    .map(|value| resource.places().get(&value.id).copied())
                    .collect()
            },
            visited: BTreeSet::new(),
            next_place,
            next_loan,
            next_event: 0,
            loop_depth: 0,
            active_ifs: Vec::new(),
            live_states: Rc::new(Cell::new(0)),
            continues,
        };
        validator.block(
            &mapping.function.body,
            Paths {
                live: true,
                dead: Alternatives::default(),
            },
            0,
            ExitDemand {
                returns: true,
                ..ExitDemand::DISCARD
            },
        )?;
        validator.budget.charge(
            mapping.nodes.len().saturating_add(1),
            0,
            0,
            mapping.function.span,
        )?;
        for (id, node) in mapping.nodes.iter().enumerate() {
            if !mapping.lowered_nodes.contains(&id) && !validator.visited.contains(&id) {
                return Err(error(
                    "K001",
                    "omitted source node lacks required ownership validation coverage",
                    node.span,
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::LanguageProfile;

    #[test]
    fn omitted_allocations_use_the_same_checked_context_capability_projection() {
        use crate::type_context::{RawTypeTable, TypeContext, TypeDefinition};
        let context = TypeContext::legacy();
        let buffer = context.primitive(Type::BufferI64).unwrap();
        let checked = context.capabilities(&buffer).unwrap();
        let projected = crate::resources::caps(&context, Type::BufferI64, Span::default()).unwrap();
        assert_eq!(projected.transfer, checked.transfer);
        assert_eq!(projected.share, checked.share);
        let missing_buffer = TypeContext::validate(
            &RawTypeTable {
                types: vec![TypeDefinition::Primitive(Type::I64)],
            },
            &Default::default(),
        )
        .unwrap();
        assert!(crate::resources::caps(&missing_buffer, Type::BufferI64, Span::default()).is_err());
        crate::compile_with_profile(
            "fn main() effects [trap]{trap 1 buffer.new let b b buffer.drop}",
            &Limits::default(),
            LanguageProfile::RowEffectsExperiment0,
        )
        .unwrap();
        let invalid = crate::compile_with_profile(
            "fn main() effects [trap]{trap 1 buffer.new dup buffer.drop buffer.drop}",
            &Limits::default(),
            LanguageProfile::RowEffectsExperiment0,
        )
        .unwrap_err();
        assert_eq!(invalid.code, "E0205");
    }

    #[test]
    fn namespace_scan_is_precharged_before_reading_prechecked_resource_entries() {
        let source = format!(
            "fn main() effects [allocation trap] {{{}trap}}",
            "1 buffer.new buffer.drop ".repeat(40)
        );
        let limits = Limits::default();
        let checked =
            crate::compile_with_profile(&source, &limits, LanguageProfile::RowEffectsExperiment0)
                .unwrap();
        let signatures = checked.signatures().clone();
        let program = checked.into_program();
        let (ir, witness) = kir::lower_typed_for_source_validation(
            &program,
            &signatures,
            &limits,
            LanguageProfile::RowEffectsExperiment0,
            None,
        )
        .unwrap();
        let low = Limits {
            max_steps: 5,
            ..limits.clone()
        };
        let diagnostic = validate(&witness, &ir, &signatures, &low).unwrap_err();
        assert_eq!(diagnostic.code, "O300");
        assert!(
            diagnostic.message.contains("verified namespace startup"),
            "{diagnostic}"
        );
        validate(&witness, &ir, &signatures, &limits).unwrap();
    }

    #[test]
    fn source_validation_rejects_an_altered_independent_callee_mode_map() {
        let source = "fn read(in b Buffer<i64>) effects [] {} fn main() effects [allocation trap] {1 buffer.new let b trap b read}";
        let limits = Limits::default();
        let checked =
            crate::compile_with_profile(source, &limits, LanguageProfile::RowEffectsExperiment0)
                .unwrap();
        let mut signatures = checked.signatures().clone();
        let program = checked.into_program();
        let (ir, witness) = kir::lower_typed_for_source_validation(
            &program,
            &signatures,
            &limits,
            LanguageProfile::RowEffectsExperiment0,
            None,
        )
        .unwrap();
        signatures.get_mut("read").unwrap().modes[0] = ParameterMode::InOut;
        let diagnostic = validate(&witness, &ir, &signatures, &limits).unwrap_err();
        assert_eq!(diagnostic.code, "K001");
        assert!(diagnostic.message.contains("signature differs"));
    }

    #[test]
    fn discarded_terminal_references_never_invent_owned_scope_results() {
        for source in [
            "fn main() effects [trap] {trap 1 buffer.new let b b b}",
            "fn f(take b Buffer<i64>) effects [trap] {trap b b}",
            "fn f(in b Buffer<i64>) effects [trap] {trap b b}",
            "fn f(flag bool) -> i64 effects [trap] {flag if {trap 1 buffer.new let b b b} else {7}}",
            "fn main() effects [trap] {true if {trap 1 buffer.new let b b b} else {trap 2 buffer.new let b b b}}",
            "fn main() effects [trap] {trap true if {1 buffer.new let b b b} else {2 buffer.new let c c c}}",
            "fn main() effects [trap] {trap while {true} {trap 1 buffer.new let b b b}}",
            "fn main() effects [trap] {while {trap} {1 buffer.new let b b b}}",
        ] {
            crate::compile_with_profile(
                source,
                &Limits::default(),
                LanguageProfile::RowEffectsExperiment0,
            )
            .unwrap_or_else(|diagnostic| panic!("{source}: {diagnostic}"));
        }
        // Following source consumption still requires concrete, unique scope
        // results, including in a tail that can never execute.
        for source in [
            "fn main() effects [trap] {trap true if {1 buffer.new let b b b} else {2 buffer.new 3 buffer.new} buffer.drop buffer.drop}",
            "fn f(flag bool) -> (Buffer<i64>, Buffer<i64>) effects [allocation trap] {flag if {1 buffer.new let b b b} else {2 buffer.new 3 buffer.new}}",
        ] {
            let diagnostic = crate::compile_with_profile(
                source,
                &Limits::default(),
                LanguageProfile::RowEffectsExperiment0,
            )
            .unwrap_err();
            assert_eq!(diagnostic.code, "E0300", "{diagnostic}");
            assert!(diagnostic.message.contains("O100"), "{diagnostic}");
        }
    }

    #[test]
    fn source_phase_budget_rejects_a_prechecked_source_before_certificate_admission() {
        let source = format!(
            "fn main() effects [trap] {{trap {}}}",
            "1 buffer.new buffer.drop ".repeat(40)
        );
        let limits = Limits::default();
        let checked =
            crate::compile_with_profile(&source, &limits, LanguageProfile::RowEffectsExperiment0)
                .unwrap();
        let signatures = checked.signatures().clone();
        let program = checked.into_program();
        let (ir, witness) = kir::lower_typed_for_source_validation(
            &program,
            &signatures,
            &limits,
            LanguageProfile::RowEffectsExperiment0,
            None,
        )
        .unwrap();
        let low = Limits {
            max_steps: 5,
            ..limits.clone()
        };
        let error = validate(&witness, &ir, &signatures, &low).unwrap_err();
        assert_eq!(error.code, "O300");
        assert!(
            error.message.contains("omitted-source") || error.message.contains("source resource"),
            "{error}"
        );
        // A failed candidate does not poison the immutable source/IR witness;
        // a fresh, separately bounded validation still checks every operation.
        validate(&witness, &ir, &signatures, &limits).unwrap();
    }

    #[test]
    fn omitted_resource_depths_keep_the_existing_normal_thread_contract() {
        for depth in [90, 127, 255] {
            let mut source = "fn main() effects [trap] {trap ".to_string();
            source.push_str(&"true if {".repeat(depth));
            source.push_str("1 buffer.new buffer.drop");
            source.push_str(&"} else {} ".repeat(depth));
            source.push('}');
            let limits = Limits {
                max_depth: depth + 1,
                ..Limits::default()
            };
            crate::compile_with_profile(&source, &limits, LanguageProfile::RowEffectsExperiment0)
                .unwrap_or_else(|error| panic!("depth {depth}: {error}"));
        }
    }

    #[test]
    fn deeply_nested_omitted_loops_exhaust_snapshots_before_unbounded_compiler_storage() {
        let mut source = "fn main() effects [trap] {trap ".to_string();
        source.push_str(&"while {false} {".repeat(255));
        source.push_str("1 buffer.new buffer.drop");
        source.push_str(&"} ".repeat(255));
        source.push('}');
        let limits = Limits {
            max_depth: 256,
            ..Limits::default()
        };
        let error =
            crate::compile_with_profile(&source, &limits, LanguageProfile::RowEffectsExperiment0)
                .unwrap_err();
        assert_eq!(error.code, "O300", "{error}");
        assert!(
            error.message.contains("live alternative/snapshot"),
            "{error}"
        );
    }

    #[test]
    fn scalar_floor_padding_never_becomes_a_second_source_row_checker() {
        for source in [
            "fn main() effects [trap] {trap 1 while {false} {true if {drop} else {}}}",
            "fn main() effects [trap] {trap 1 1 buffer.new while {false} {true if {swap drop} else {} }}",
        ] {
            crate::compile_with_profile(
                source,
                &Limits::default(),
                LanguageProfile::RowEffectsExperiment0,
            )
            .unwrap_or_else(|error| panic!("{source}: {error}"));
        }
    }

    #[test]
    fn scalar_padding_does_not_erase_carried_resource_offsets_or_identities() {
        let scalar = crate::compile_with_profile(
            "fn main() effects [trap] {trap 1 buffer.new while {false} {1 swap}}",
            &Limits::default(),
            LanguageProfile::RowEffectsExperiment0,
        )
        .unwrap_err();
        assert_eq!(scalar.code, "E0208");
        let owners = crate::compile_with_profile(
            "fn main() effects [trap] {trap 1 buffer.new 2 buffer.new while {false} {swap}}",
            &Limits::default(),
            LanguageProfile::RowEffectsExperiment0,
        )
        .unwrap_err();
        assert_eq!(owners.code, "E0300");
        assert!(owners.message.contains("O200"));
    }

    #[test]
    fn scoped_dead_owned_results_move_to_real_logical_provenance_before_cleanup() {
        for source in [
            "fn main() effects [trap] {trap true if {1 buffer.new let a a} else {2 buffer.new let b b} buffer.drop}",
            "fn main() effects [trap] {trap 1 buffer.new let b true if {b let c c} else {b} buffer.drop}",
            "fn main() effects [trap] {while {trap 1 buffer.new true} {} buffer.drop}",
        ] {
            crate::compile_with_profile(
                source,
                &Limits::default(),
                LanguageProfile::RowEffectsExperiment0,
            )
            .unwrap_or_else(|error| panic!("{source}: {error}"));
        }
    }

    #[test]
    fn bottom_coverage_requires_every_declared_node() {
        let covered = BTreeSet::from([1usize, 2]);
        cpu_bottom_require_covered([1, 2], &covered, Span::default())
            .expect("declarations naming only covered nodes are exact");
        let uncovered = cpu_bottom_require_covered([1, 3], &covered, Span::default())
            .expect_err("a declaration naming an uncovered node is refused");
        assert_eq!(uncovered.code, "K001");
        assert!(uncovered.message.contains("outside its checked coverage"));
    }

    struct BottomEnv<'a> {
        lowering: &'a SourceLowering<'a>,
        ir: &'a kir::VerifiedProgram,
        signatures: &'a BTreeMap<String, Signature>,
        authority: &'a crate::check::CpuSourceAuthority<'a>,
        data: &'a crate::shared_source_types::SharedAffineAuthority<'a>,
        limits: o::VerificationLimits,
    }

    fn with_bottoms<R>(
        source: &str,
        run: impl FnOnce(&BottomEnv<'_>, &[Box<kir::CpuBottomDescriptor<'_>>]) -> R,
    ) -> R {
        let checked = crate::compile_with_profile(
            source,
            &Limits::default(),
            LanguageProfile::CpuConcurrencyExperiment0,
        )
        .unwrap_or_else(|error| panic!("{source}: {error:?}"));
        let original = kir::lower(&checked).unwrap();
        let authority = original.cpu_source_authority().unwrap();
        let signatures: BTreeMap<String, Signature> = authority
            .program()
            .functions
            .iter()
            .map(|function| {
                (
                    function.name.clone(),
                    Signature {
                        inputs: function.inputs.clone(),
                        outputs: function.outputs.clone(),
                        modes: function.input_modes.clone(),
                        result_loans: function.result_loans.clone(),
                    },
                )
            })
            .collect();
        let limits = Limits::default();
        let (rebuilt, lowering) = kir::lower_typed_for_cpu_source_validation(
            authority.program(),
            &signatures,
            &limits,
            &authority,
        )
        .unwrap();
        let bottoms: Vec<_> = lowering
            .cpu_omitted_regions(&rebuilt, &signatures, &limits, &authority)
            .unwrap()
            .into_iter()
            .filter_map(|artifact| match artifact {
                kir::CpuOmittedArtifact::Bottom(descriptor) => Some(descriptor),
                kir::CpuOmittedArtifact::Live(_) => None,
            })
            .collect();
        let types = authority.source_types();
        let data = crate::shared_source_types::SharedAffineAuthority::new_cpu_data(
            types,
            types.roots(),
            &kir::VerificationLimits::default(),
            &authority,
        )
        .unwrap();
        let env = BottomEnv {
            lowering: &lowering,
            ir: &rebuilt,
            signatures: &signatures,
            authority: &authority,
            data: &data,
            limits: o::VerificationLimits::default(),
        };
        run(&env, &bottoms)
    }

    fn big_budget() -> o::CursorBudget {
        o::CursorBudget::new(1_000_000, 4_000_000, 64 * 1024 * 1024)
    }

    fn staged_certificate(
        env: &BottomEnv<'_>,
        descriptor: &kir::CpuBottomDescriptor<'_>,
        function: usize,
        actual: &ResourceCursor,
        binding: &kir::CpuBottomSourceBinding,
        issuer: &o::CpuSourceIdentity,
    ) -> Result<o::CpuOwnedBottomDescriptorCertificate, Diagnostic> {
        let arena = descriptor.actual().source_region_table().unwrap();
        let places: BTreeMap<kir::ValueId, Place> = env
            .ir
            .resource_ir()
            .functions()
            .get(&env.ir.program().functions[descriptor.function()].name)
            .map(|function| function.places().clone())
            .unwrap_or_default();
        let staging = crate::resources::CpuBottomStaging::assemble(
            function,
            descriptor,
            binding,
            descriptor.context(),
            actual,
            issuer,
            arena,
            &places,
        );
        validate_cpu_bottom_descriptors(
            env.lowering,
            env.ir,
            env.signatures,
            env.authority,
            env.data,
            &staging,
            &env.limits,
            &mut big_budget(),
        )
    }

    fn issuer_of(descriptor: &kir::CpuBottomDescriptor<'_>) -> o::CpuSourceIdentity {
        descriptor
            .actual()
            .cpu_resources()
            .unwrap()
            .source_identity()
            .unwrap()
            .clone()
    }

    const TERMINAL_SCALARS: &str = "fn main() -> i64 effects [trap] { trap + }";

    #[test]
    fn genuine_bottom_staging_issues_a_certificate_for_exactly_its_nodes() {
        with_bottoms(TERMINAL_SCALARS, |env, bottoms| {
            assert!(!bottoms.is_empty());
            for descriptor in bottoms {
                let mut budget = big_budget();
                let binding = descriptor
                    .validate(env.lowering, env.ir, env.authority, &mut budget)
                    .unwrap();
                let issuer = issuer_of(descriptor);
                let certificate = staged_certificate(
                    env,
                    descriptor,
                    descriptor.function(),
                    descriptor.actual(),
                    &binding,
                    &issuer,
                )
                .expect("the sealed descriptor, binding, checkpoint and issuer agree");
                assert_eq!(certificate.covered_nodes(), descriptor.covered_nodes());
                certificate.validate_retained(&mut budget).unwrap();
            }
        });
    }

    #[test]
    fn forged_staging_row_is_refused_with_foreign_authority() {
        with_bottoms(TERMINAL_SCALARS, |env, bottoms| {
            let descriptor = &bottoms[0];
            let binding = descriptor
                .validate(env.lowering, env.ir, env.authority, &mut big_budget())
                .unwrap();
            let issuer = issuer_of(descriptor);
            let refused = staged_certificate(
                env,
                descriptor,
                descriptor.function().wrapping_add(1),
                descriptor.actual(),
                &binding,
                &issuer,
            )
            .map(|_| ())
            .expect_err("a staging row naming another function is forged");
            assert_eq!(refused.code, "K006");
            assert_eq!(
                refused.message,
                "CPU bottom proof has foreign source or checkpoint authority"
            );
        });
    }

    #[test]
    fn mismatched_checkpoint_is_refused_with_foreign_authority() {
        let source = "fn main() -> i64 effects [trap] { true if { trap + } else { trap + } }";
        with_bottoms(source, |env, bottoms| {
            assert!(
                bottoms.len() >= 2,
                "each terminal arm declares its own bottom"
            );
            let (descriptor, other) = (&bottoms[0], &bottoms[1]);
            let binding = descriptor
                .validate(env.lowering, env.ir, env.authority, &mut big_budget())
                .unwrap();
            let issuer = issuer_of(descriptor);
            let refused = staged_certificate(
                env,
                descriptor,
                descriptor.function(),
                other.actual(),
                &binding,
                &issuer,
            )
            .map(|_| ())
            .expect_err("another descriptor's checkpoint is not this staging's checkpoint");
            assert_eq!(refused.code, "K006");
            assert_eq!(
                refused.message,
                "CPU bottom proof has foreign source or checkpoint authority"
            );
        });
    }

    #[test]
    fn foreign_issuer_is_refused_by_the_actual_checkpoint() {
        let foreign = with_bottoms(TERMINAL_SCALARS, |_, bottoms| issuer_of(&bottoms[0]));
        with_bottoms(TERMINAL_SCALARS, |env, bottoms| {
            let descriptor = &bottoms[0];
            let binding = descriptor
                .validate(env.lowering, env.ir, env.authority, &mut big_budget())
                .unwrap();
            let refused = staged_certificate(
                env,
                descriptor,
                descriptor.function(),
                descriptor.actual(),
                &binding,
                &foreign,
            )
            .map(|_| ())
            .expect_err("an issuer from another source invocation cannot certify");
            assert_eq!(refused.code, "E0300");
            assert_eq!(
                refused.message,
                "O107: CPU bottom checkpoint does not carry the authenticated source issuer and sealed relation arena"
            );
        });
    }

    fn cpu_error(source: &str) -> Diagnostic {
        crate::compile_with_profile(
            source,
            &Limits::default(),
            LanguageProfile::CpuConcurrencyExperiment0,
        )
        .expect_err("the omitted source must be refused")
    }

    #[test]
    fn actual_owner_availability_is_read_from_the_checkpoint_kernel_state() {
        crate::compile_with_profile(
            "fn main() effects [allocation trap] { 1 buffer.new let b trap b buffer.drop }",
            &Limits::default(),
            LanguageProfile::CpuConcurrencyExperiment0,
        )
        .expect("an owner live at the trap may be consumed once by omitted source");
        let moved = cpu_error(
            "fn main() effects [allocation trap] { 1 buffer.new let b b buffer.drop trap b buffer.drop }",
        );
        assert_eq!(moved.code, "E0300");
        assert!(moved.message.contains("O100"), "{}", moved.message);
        let twice = cpu_error(
            "fn main() effects [allocation trap] { 1 buffer.new let b trap b buffer.drop b buffer.drop }",
        );
        assert_eq!(twice.code, "E0300");
        assert!(twice.message.contains("O100"), "{}", twice.message);
        crate::compile_with_profile(
            "fn peek(in b Buffer<i64>) effects [trap] { trap b buffer.len drop } \
             fn main() effects [] {}",
            &Limits::default(),
            LanguageProfile::CpuConcurrencyExperiment0,
        )
        .expect("a borrowed input may be read by omitted source");
        let borrowed = cpu_error(
            "fn peek(in b Buffer<i64>) effects [trap] { trap b buffer.drop } \
             fn main() effects [] {}",
        );
        assert_eq!(borrowed.code, "E0300");
        assert!(borrowed.message.contains("O107"), "{}", borrowed.message);
    }
}
