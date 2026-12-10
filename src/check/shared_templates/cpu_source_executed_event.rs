//! Insert as the PRIVATE child shared_templates::cpu_executed_source_event.
//! Re-export only the type through shared_templates and check:
//!     pub(crate) use cpu_executed_source_event::CpuSymbolicExecutedSourceEvent;
//!
//! The sole issuer is `from_success`, visible only to sibling modules. It
//! consumes the non-Clone SuccessfulHelperCompletion that the actual whole
//! helper wrapper creates after its existing helper body returned Ok. There is
//! no constructor from an action list, closure, boolean, signature, key, or
//! final state. Ordinary control steps are separate registered source-control
//! receipts. Queue uses its actual FIFO rebind proof. Call needs the still
//! unavailable genuine child-source closure and has no issuer here.
use super::cpu_whole_helper_hooks::{
    CpuWholeHelperEvidence, CpuWholeHelperInvocation, CpuWholeHelperOperation,
    SuccessfulHelperCompletion,
};
use super::*;
use std::rc::Rc;

fn invalid(message: &'static str) -> o::CursorError {
    o::CursorError {
        code: "O107",
        message: message.into(),
    }
}
fn exhausted(message: &'static str) -> o::CursorError {
    o::CursorError {
        code: "O300",
        message: message.into(),
    }
}
fn add(a: usize, b: usize) -> Result<usize, o::CursorError> {
    a.checked_add(b)
        .ok_or_else(|| exhausted("executed source event cost overflow"))
}

#[derive(Debug)]
struct ExecutedFact {
    frame: o::CpuSymbolicSourceFrame,
    site: o::CpuSymbolicSourceSite,
    kind: o::CpuSymbolicSemanticEventKind,
    event: o::SourceEvent,
    before: Vec<o::CpuSymbolicReplayValuePort>,
    after: Vec<o::CpuSymbolicReplayValuePort>,
    trace: o::CpuSymbolicRootTraceRange,
    invocation: CpuWholeHelperInvocation,
    node_permit: Option<Rc<CpuSymbolicSourceNodePermit>>,
    inactive: Option<Rc<o::CpuSymbolicInactiveRetirement>>,
    ordinary_cleanup: Option<Rc<o::CpuSymbolicOrdinaryBlockCleanup>>,
}

/// Immutable proof that ONE actual original data helper returned successfully.
/// It retains selected immutable recipes and a sealed trace range only; no
/// Cursor, State, full graph, frozen boundary, or summary Rc.
#[derive(Clone, Debug)]
pub(crate) struct CpuSymbolicExecutedSourceEvent(Rc<ExecutedFact>);

fn charge_ports(
    ports: &[o::CpuSymbolicReplayValuePort],
    budget: &mut o::CursorBudget,
) -> Result<(usize, usize), o::CursorError> {
    let mut cost = (
        ports.len(),
        ports
            .len()
            .checked_mul(std::mem::size_of::<o::CpuSymbolicReplayValuePort>())
            .ok_or_else(|| exhausted("executed source event port bytes overflow"))?,
    );
    for port in ports {
        let (n, b) = port.recipe.copy_cost()?;
        cost = (add(cost.0, n)?, add(cost.1, b)?);
    }
    budget.charge_metadata(cost.0, 0, 0)?;
    Ok(cost)
}

/// Compare immutable snapshots belonging to one actual invocation, never
/// formal callee bindings against a distinct actual caller namespace.
fn same_actual_ports(
    retained: &[o::CpuSymbolicReplayValuePort],
    supplied: &[o::CpuSymbolicReplayValuePort],
    budget: &mut o::CursorBudget,
) -> Result<bool, o::CursorError> {
    budget.charge_metadata(add(retained.len(), supplied.len())?, 0, 0)?;
    if retained.len() != supplied.len() {
        return Ok(false);
    }
    for (retained, supplied) in retained.iter().zip(supplied) {
        if retained.formal != supplied.formal
            || !retained.recipe.same_binding(&supplied.recipe, budget)?
            || !retained.recipe.same_current(&supplied.recipe, budget)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Ordered occurrences preserve aliases (for example one Copy producer used
/// twice). Only the registries are unique, and every entry is mentioned.
fn validate_ordered_ports(
    invocation: &CpuWholeHelperInvocation,
    before: &[o::CpuSymbolicReplayValuePort],
    after: &[o::CpuSymbolicReplayValuePort],
    historical_operand: bool,
    budget: &mut o::CursorBudget,
) -> Result<(), o::CursorError> {
    fn registry(
        ports: &[o::CpuSymbolicReplayValuePort],
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        for (index, port) in ports.iter().enumerate() {
            budget.charge_metadata(add(index, 1)?, 0, 0)?;
            if ports[..index].iter().any(|old| old.formal == port.formal) {
                return Err(invalid(
                    "whole helper repeats a unique original role registry entry",
                ));
            }
            match &port.recipe.metadata().data {
                Data::Copy | Data::Leaf(_) | Data::Record(_) => {}
                Data::Control(_) => {
                    return Err(invalid("source control used the data recipe adapter"));
                }
            }
        }
        Ok(())
    }
    fn occurrences(
        order: &[o::CpuSymbolicReplayPort],
        registry: &[o::CpuSymbolicReplayValuePort],
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        for role in order {
            budget.charge_metadata(add(registry.len(), 1)?, 0, 0)?;
            if !registry.iter().any(|port| &port.formal == role) {
                return Err(invalid(
                    "whole helper occurrence lacks its complete captured Value",
                ));
            }
        }
        for port in registry {
            budget.charge_metadata(add(order.len(), 1)?, 0, 0)?;
            if !order.contains(&port.formal) {
                return Err(invalid(
                    "whole helper registry contains an unmentioned operand or result",
                ));
            }
        }
        Ok(())
    }
    registry(before, budget)?;
    registry(after, budget)?;
    if historical_operand {
        // The inactive target is an ORIGINAL historical role. It deliberately
        // has no current immutable Value recipe in the before registry.
        if !before.is_empty()
            || !after.is_empty()
            || !invocation.results().is_empty()
            || !matches!(
                invocation.operands(),
                [o::CpuSymbolicReplayPort::Logical(_)]
            )
        {
            return Err(invalid(
                "inactive retirement changed its sole historical logical role",
            ));
        }
        return Ok(());
    }
    occurrences(invocation.operands(), before, budget)?;
    occurrences(invocation.results(), after, budget)
}

fn input_mode(kind: LoanKind) -> InputKind {
    match kind {
        LoanKind::Shared => InputKind::Shared,
        LoanKind::Exclusive => InputKind::Exclusive,
    }
}

#[derive(Clone, Copy)]
enum DataActionClass {
    Move,
    Borrow,
    Access,
    Retire,
    Take,
    Install,
    Construct,
    Leaf,
    Scalar,
    Boundary,
    Export,
    Queue,
    Inactive,
}
fn allows(operation: &CpuWholeHelperOperation, class: DataActionClass) -> bool {
    use CpuWholeHelperOperation as H;
    use DataActionClass as A;
    match operation {
        H::Move => matches!(class, A::Move | A::Borrow | A::Access),
        H::Borrow { .. } => matches!(class, A::Borrow | A::Access),
        H::Read(_) => matches!(class, A::Access),
        H::Retire { .. } | H::EndBorrow => matches!(class, A::Retire | A::Access),
        H::RegisterSlots { .. } => false,
        H::TakeStorage => matches!(class, A::Take | A::Access | A::Move | A::Leaf),
        H::InitializeStorage { .. } => matches!(
            class,
            A::Install | A::Access | A::Move | A::Retire | A::Leaf
        ),
        H::ProjectPayload { .. } => matches!(class, A::Access | A::Borrow | A::Leaf | A::Scalar),
        H::FieldAction {
            action: FieldAction::Take,
            ..
        } => matches!(class, A::Take | A::Access | A::Move | A::Retire | A::Leaf),
        H::FieldAction {
            action: FieldAction::Init | FieldAction::Replace,
            ..
        } => matches!(
            class,
            A::Install | A::Access | A::Move | A::Retire | A::Leaf
        ),
        H::PackFields { .. } => matches!(
            class,
            A::Construct | A::Move | A::Install | A::Access | A::Retire | A::Leaf | A::Scalar
        ),
        H::Allocate { .. } => matches!(class, A::Construct | A::Leaf | A::Scalar),
        H::AllocateConstructor { .. } => {
            matches!(
                class,
                A::Construct | A::Access | A::Move | A::Leaf | A::Scalar
            )
        }
        H::VariantNew { .. } => matches!(
            class,
            A::Construct | A::Move | A::Access | A::Leaf | A::Scalar
        ),
        H::AssignScalars { .. } => matches!(class, A::Scalar),
        H::SharedNew { .. } | H::SharedRetain { .. } => matches!(
            class,
            A::Construct | A::Access | A::Move | A::Retire | A::Leaf | A::Scalar
        ),
        H::EnterRegion { .. } | H::ExitRegion { .. } => matches!(class, A::Boundary),
        H::Export { .. } => matches!(class, A::Export),
        H::RetireInactive => matches!(class, A::Inactive),
        H::OrdinaryBlockCleanup => false,
    }
}
fn physical_class(kind: &o::CpuRootOperationKind) -> Option<DataActionClass> {
    use DataActionClass as A;
    use o::CpuRootOperationKind as K;
    match kind {
        K::SlotInit { .. } | K::CopySlotScalar { .. } => Some(A::Install),
        K::Queue | K::QueueUnpack => Some(A::Queue),
        K::Ownership(operation) => operation_class(operation),
    }
}
fn operation_class(operation: &Op) -> Option<DataActionClass> {
    use DataActionClass as A;
    match operation {
        Op::Allocate { .. }
        | Op::AllocateTyped { .. }
        | Op::Pack { .. }
        | Op::PackProducts { .. }
        | Op::VariantPack { .. }
        | Op::VariantPackAlternatives { .. }
        | Op::SharedNew { .. }
        | Op::SharedRetain { .. }
        | Op::SharedDowngrade { .. }
        | Op::WeakEmpty { .. }
        | Op::WeakRetain { .. }
        | Op::SharedUpgrade { .. }
        | Op::SharedUnwrap { .. } => Some(A::Construct),
        Op::Move { .. }
        | Op::SourceOctetConvert { .. }
        | Op::BindEdges { .. }
        | Op::VariantConsume { .. }
        | Op::VariantPath { .. }
        | Op::ViewMove { .. } => Some(A::Move),
        Op::Borrow { .. }
        | Op::ViewBorrow { .. }
        | Op::SharedPayloadBorrow { .. }
        | Op::Project { .. }
        | Op::ProjectOctets { .. } => Some(A::Borrow),
        Op::Access { .. }
        | Op::AccessLoan { .. }
        | Op::AccessPath { .. }
        | Op::CheckLive { .. }
        | Op::CheckActiveVariant { .. }
        | Op::VariantRefine { .. }
        | Op::VariantEnd { .. } => Some(A::Access),
        Op::Drop { .. }
        | Op::DropIfLive { .. }
        | Op::EndLoan { .. }
        | Op::EndView { .. }
        | Op::HideView { .. }
        | Op::SharedDrop { .. }
        | Op::EndProjection { .. } => Some(A::Retire),
        Op::PathTake { .. } => Some(A::Take),
        Op::PathInit { .. } | Op::PathReplace { .. } => Some(A::Install),
        Op::BeginRegion { .. } | Op::EndRegion { .. } => Some(A::Boundary),
        // Export uses the typed whole-Value escrow receipt, never TransferOut.
        // Calls, native markers, jobs and unrecognized operations have their
        // own proof lanes and cannot inherit data-helper success.
        _ => None,
    }
}

/// Exhaustive whole-operation descriptor to semantic-kind/site relation.
fn validate_descriptor(
    invocation: &CpuWholeHelperInvocation,
    kind: &o::CpuSymbolicSemanticEventKind,
    site: &o::CpuSymbolicSourceSite,
    event: o::SourceEvent,
    budget: &mut o::CursorBudget,
) -> Result<(), o::CursorError> {
    use CpuWholeHelperOperation as H;
    use o::CpuSymbolicSemanticEventKind as K;
    budget.charge_metadata(1, 0, 0)?;
    let operands = invocation.operands().len();
    let results = invocation.results().len();
    let node = site.node();
    let construct = |primitives: &[o::CpuRootPrimitive],
                     budget: &mut o::CursorBudget|
     -> Result<bool, o::CursorError> {
        let K::Construct { source } = kind else {
            return Ok(false);
        };
        let Some(node) = node else {
            return Ok(false);
        };
        Ok(primitives.contains(&source.primitive())
            && source.transition() == event
            && source.matches_original_node(node, budget)?)
    };
    let valid = match invocation.operation() {
        H::Move => matches!(kind, K::Move) && node.is_some() && operands == 1 && results == 1,
        H::Borrow { kind: loan, region } => {
            matches!(kind, K::Borrow { mode, region: actual }
                if *mode == input_mode(*loan) && actual == region)
                && node.is_some()
                && operands == 1
                && results == 1
        }
        H::Read(access) => {
            matches!(kind, K::Access(actual) if actual == access)
                && node.is_some()
                && operands == 1
                && results == 1
                && invocation.results() == invocation.operands()
        }
        H::Retire { conditional } => {
            matches!(kind, K::Retire { partial } if partial == conditional)
                && operands == 1
                && results == 0
                && matches!(
                    site,
                    o::CpuSymbolicSourceSite::Node(_) | o::CpuSymbolicSourceSite::Exit(_)
                )
        }
        H::EndBorrow => {
            matches!(kind, K::EndBorrow)
                && operands == 1
                && results == 0
                && matches!(site, o::CpuSymbolicSourceSite::Exit(_))
        }
        H::RegisterSlots { empty } => {
            matches!(kind, K::RegisterSlot { initialized, .. } if *initialized == !*empty)
                && node.is_some()
                && operands == 1
                && results == 1
                && invocation.results() == invocation.operands()
        }
        H::TakeStorage => {
            matches!(kind, K::Take { path } if path.is_empty())
                && node.is_some()
                && operands == 1
                && results == 1
        }
        H::InitializeStorage { replace } => {
            matches!(kind, K::Install { path, replace: actual }
                if path.is_empty() && actual == replace)
                && node.is_some()
                && operands == 2
                && results == 1
                && invocation.results().first() == invocation.operands().first()
        }
        H::ProjectPayload { .. } => {
            matches!(
                kind,
                K::Borrow {
                    mode: InputKind::Shared,
                    ..
                }
            ) && node.is_some()
                && operands == 1
                && results == 2
                && invocation.results().first() == invocation.operands().first()
        }
        H::FieldAction { field, action, .. } => {
            let path = [LoanPathStep::RecordField(*field)];
            node.is_some()
                && match action {
                    FieldAction::Take => {
                        matches!(kind, K::Take { path: actual } if actual.as_slice() == path)
                            && operands == 1
                            && (1..=2).contains(&results)
                            && invocation.results().last() != invocation.operands().first()
                    }
                    FieldAction::Init | FieldAction::Replace => {
                        matches!(kind, K::Install { path: actual, replace }
                        if actual.as_slice() == path && *replace == (*action == FieldAction::Replace))
                            && operands == 2
                            && results <= 1
                    }
                }
        }
        H::PackFields { .. } => {
            construct(&[o::CpuRootPrimitive::Aggregate], budget)? && results == 1
        }
        H::VariantNew { .. } => {
            construct(&[o::CpuRootPrimitive::Aggregate], budget)? && operands <= 1 && results == 1
        }
        H::AssignScalars { after_depths } => {
            construct(&[o::CpuRootPrimitive::Scalar], budget)? && results == after_depths.len()
        }
        H::Allocate { .. } => {
            construct(&[o::CpuRootPrimitive::Allocate], budget)? && operands == 0 && results == 1
        }
        H::AllocateConstructor { primitive } => construct(&[*primitive], budget)? && results == 1,
        H::SharedNew { .. } => {
            construct(&[o::CpuRootPrimitive::SharedNew], budget)? && operands == 1 && results == 1
        }
        H::SharedRetain {
            family, operation, ..
        } => {
            let primitive = match (operation, family) {
                (SharedOperation::Downgrade, _) => o::CpuRootPrimitive::SharedDowngrade,
                (
                    SharedOperation::Retain,
                    SharedHandleFamily::LocalWeak | SharedHandleFamily::AtomicWeak,
                ) => o::CpuRootPrimitive::WeakRetain,
                (
                    SharedOperation::Retain,
                    SharedHandleFamily::LocalStrong | SharedHandleFamily::AtomicStrong,
                ) => o::CpuRootPrimitive::SharedRetain,
                (
                    SharedOperation::New
                    | SharedOperation::Empty
                    | SharedOperation::Drop
                    | SharedOperation::Payload,
                    _,
                ) => {
                    return Err(invalid(
                        "shared retain descriptor names a non-retaining original operation",
                    ));
                }
            };
            construct(&[primitive], budget)? && operands == 1 && results == 1
        }
        H::EnterRegion { region } => {
            matches!(kind, K::EnterRegion { region: actual } if actual == region)
                && matches!(site, o::CpuSymbolicSourceSite::Entry(_))
                && operands == 0
                && results == 0
        }
        H::ExitRegion { region } => {
            matches!(kind, K::ExitRegion { region: actual } if actual == region)
                && matches!(site, o::CpuSymbolicSourceSite::Exit(_))
                && operands == 0
                && results == 0
        }
        H::Export { coordinate, .. } => {
            matches!(kind, K::Export { coordinate: actual } if actual == coordinate)
                && matches!(site, o::CpuSymbolicSourceSite::Exit(_))
                && operands == 1
                && results == 0
        }
        H::RetireInactive => {
            matches!(kind, K::Retire { partial: true })
                && matches!(
                    site,
                    o::CpuSymbolicSourceSite::Node(_) | o::CpuSymbolicSourceSite::Exit(_)
                )
        }
        H::OrdinaryBlockCleanup => {
            matches!(kind, K::OrdinaryBlockCleanup)
                && matches!(site, o::CpuSymbolicSourceSite::Exit(_))
        }
    };
    if !valid {
        return Err(invalid(
            "whole helper descriptor differs from its original semantic event or site",
        ));
    }
    Ok(())
}

fn validate_cleanup_ports(
    receipt: &o::CpuSymbolicOrdinaryBlockCleanup,
    invocation: &CpuWholeHelperInvocation,
    before: &[o::CpuSymbolicReplayValuePort],
    after: &[o::CpuSymbolicReplayValuePort],
    budget: &mut o::CursorBudget,
) -> Result<(), o::CursorError> {
    fn ordered<'a>(
        recipes: impl Iterator<Item = &'a super::source_value_recipes::CpuSymbolicSourceValueRecipe>,
        order: &[o::CpuSymbolicReplayPort],
        ports: &[o::CpuSymbolicReplayValuePort],
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        let mut count = 0usize;
        for recipe in recipes {
            budget.charge_metadata(add(ports.len(), 1)?, 0, 0)?;
            let formal = order
                .get(count)
                .ok_or_else(|| invalid("ordinary cleanup receipt has an undeclared whole Value"))?;
            let port = ports
                .iter()
                .find(|port| &port.formal == formal)
                .ok_or_else(|| invalid("ordinary cleanup lost its ordered actual whole Value"))?;
            if !recipe.same_binding(&port.recipe, budget)?
                || !recipe.same_current(&port.recipe, budget)?
            {
                return Err(invalid(
                    "ordinary cleanup receipt names a different actual whole Value",
                ));
            }
            count = add(count, 1)?;
        }
        if count != order.len() {
            return Err(invalid(
                "ordinary cleanup receipt omitted an ordered actual whole Value",
            ));
        }
        Ok(())
    }
    ordered(
        receipt
            .leaving()
            .iter()
            .chain(receipt.retained())
            .chain(receipt.protected_locals()),
        invocation.operands(),
        before,
        budget,
    )?;
    ordered(
        receipt.retained().iter().chain(receipt.protected_locals()),
        invocation.results(),
        after,
        budget,
    )
}

impl CpuSymbolicExecutedSourceEvent {
    /// The only issuer. `completion` exists only after the actual existing
    /// helper body returned Ok under its pending original source context.
    pub(super) fn from_success(
        completion: SuccessfulHelperCompletion,
        budget: &mut o::CursorBudget,
    ) -> Result<Self, o::CursorError> {
        Self::from_success_owned(completion, budget).map_err(|failure| failure.0)
    }

    /// A failed finish returns the exact non-Clone successful completion.
    /// Validation and all metadata charges precede consuming any of its parts.
    pub(super) fn from_success_owned(
        completion: SuccessfulHelperCompletion,
        budget: &mut o::CursorBudget,
    ) -> Result<Self, Box<(o::CursorError, SuccessfulHelperCompletion)>> {
        if let Err(cause) = Self::validate_success(&completion, budget) {
            return Err(Box::new((cause, completion)));
        }
        let (
            frame,
            site,
            kind,
            event,
            before,
            after,
            trace,
            evidence,
            invocation,
            node_permit,
            _control_events,
        ) = completion.into_parts();
        let (inactive, ordinary_cleanup) = match evidence {
            CpuWholeHelperEvidence::Data => (None, None),
            CpuWholeHelperEvidence::Inactive {
                receipt,
                historical: _,
            } => (Some(receipt), None),
            CpuWholeHelperEvidence::OrdinaryBlockCleanup { receipt } => (None, Some(receipt)),
        };
        Ok(Self(Rc::new(ExecutedFact {
            frame,
            site,
            kind,
            event,
            before,
            after,
            trace,
            invocation,
            node_permit,
            inactive,
            ordinary_cleanup,
        })))
    }

    fn validate_success(
        completion: &SuccessfulHelperCompletion,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        let frame = completion.frame();
        let site = completion.site();
        let kind = completion.kind();
        let event = completion.event();
        let before = completion.before();
        let after = completion.after();
        let trace = completion.range();
        let invocation = completion.invocation();
        let control_events = completion.control_events();
        let mut inactive_historical = None;
        let mut inactive = None;
        let mut ordinary_cleanup = None;
        match completion.evidence() {
            CpuWholeHelperEvidence::Data => {
                if false {
                    return Err(invalid(
                        "typed helper completed without its actual operation receipt",
                    ));
                }
                if !control_events.is_empty() {
                    return Err(invalid(
                        "data helper completion contains registered source control transitions",
                    ));
                }
            }
            CpuWholeHelperEvidence::Inactive {
                receipt,
                historical,
            } => {
                if !matches!(
                    invocation.operation(),
                    CpuWholeHelperOperation::RetireInactive
                ) || !control_events.is_empty()
                {
                    return Err(invalid(
                        "inactive tombstone receipt attached to another whole helper",
                    ));
                }
                inactive_historical = historical.as_ref();
                inactive = Some(receipt);
            }
            CpuWholeHelperEvidence::OrdinaryBlockCleanup { receipt } => {
                if !matches!(
                    invocation.operation(),
                    CpuWholeHelperOperation::OrdinaryBlockCleanup
                ) || !control_events.is_empty()
                {
                    return Err(invalid(
                        "ordinary cleanup receipt attached to another whole helper",
                    ));
                }
                validate_cleanup_ports(receipt, invocation, before, after, budget)?;
                ordinary_cleanup = Some(receipt);
            }
        }
        validate_ordered_ports(invocation, before, after, inactive.is_some(), budget)?;
        validate_descriptor(invocation, kind, site, event, budget)?;
        let program = frame.source_program();
        if !site.matches_source(program) {
            return Err(invalid("executed helper site belongs to another program"));
        }
        for port in before.iter().chain(after) {
            if !port.recipe.matches_source(program) {
                return Err(invalid(
                    "executed helper Value recipe belongs to another program",
                ));
            }
        }
        match (site.node(), completion.node_permit()) {
            (Some(node), Some(permit)) => {
                permit.matches_original_node(node, frame, budget)?;
                if permit.program() != program {
                    return Err(invalid("node permit belongs to another program"));
                }
                if let CpuWholeHelperOperation::VariantNew {
                    union_type,
                    variant,
                } = invocation.operation()
                {
                    let original = permit.original_node()?;
                    let matches = match &original.kind {
                        NodeKind::VariantNewExpr {
                            union_type: original,
                            variant: index,
                        } => union_type == original && variant == index,
                        NodeKind::VariantNew {
                            union_type: original,
                            variant: index,
                        } => *union_type == TypeExpr::Ground(*original) && variant == index,
                        _ => false,
                    };
                    if !matches {
                        return Err(invalid(
                            "whole variant helper changed its original union or alternative",
                        ));
                    }
                }
            }
            (None, None) => {}
            (Some(_), None) | (None, Some(_)) => {
                return Err(invalid(
                    "executed helper site and original node permit disagree",
                ));
            }
        }
        if let Some(receipt) = inactive {
            let [o::CpuSymbolicReplayPort::Logical(binding)] = invocation.operands() else {
                return Err(invalid(
                    "inactive retirement lost its historical logical role",
                ));
            };
            let same_role = if let Some(historical) = inactive_historical {
                if !historical.matches_source(frame.source_program()) {
                    return Err(invalid(
                        "inactive historical recipe belongs to another actual source program",
                    ));
                }
                historical
                    .logical_root()
                    .map(|root| root.same_binding(receipt.root(), budget))
                    .transpose()?
                    .unwrap_or(false)
            } else {
                // Recording uses one namespace. The typed tombstone itself
                // authenticates this old role; no current recipe is fabricated.
                receipt.root().binding() == binding
            };
            if !same_role
                || receipt.event() != event
                || receipt.frame() != frame.producer_frame()
                || !receipt.site().same_original(site, budget)?
            {
                return Err(invalid(
                    "inactive retirement receipt names another historical role, frame or site",
                ));
            }
        }
        let before_cost = charge_ports(before, budget)?;
        let after_cost = charge_ports(after, budget)?;
        let (site_n, site_b) = site.copy_cost()?;
        let (trace_n, trace_b) = trace.copy_cost()?;
        let (frame_n, frame_b) = frame.copy_cost()?;
        let n = add(
            add(add(before_cost.0, after_cost.0)?, add(site_n, trace_n)?)?,
            add(
                frame_n,
                add(invocation.operands().len(), invocation.results().len())?,
            )?,
        )?;
        let b = add(
            add(add(before_cost.1, after_cost.1)?, add(site_b, trace_b)?)?,
            add(frame_b, std::mem::size_of::<ExecutedFact>())?,
        )?;
        let (cleanup_n, cleanup_b) = match ordinary_cleanup {
            Some(receipt) => receipt.copy_cost()?,
            None => (0, 0),
        };
        let n = add(n, cleanup_n)?;
        let b = add(b, cleanup_b)?;
        budget.charge_metadata(n, n, b)?;
        Ok(())
    }

    pub(crate) fn after(&self) -> &[o::CpuSymbolicReplayValuePort] {
        &self.0.after
    }
    /// Option matches RootReplay event-fact storage; data events always have it.
    pub(crate) fn invocation(&self) -> Option<&CpuWholeHelperInvocation> {
        Some(&self.0.invocation)
    }
    pub(crate) fn original_node_permit(&self) -> Option<&CpuSymbolicSourceNodePermit> {
        self.0.node_permit.as_deref()
    }

    /// Replay: the sealed ORIGINAL event against this actual successful
    /// invocation. Original/actual data labels are never compared directly;
    /// only original descriptor shape plus same-invocation actual bindings.
    pub(crate) fn matches(
        &self,
        original: &o::CpuSymbolicReplayEvent,
        mapped: o::SourceEvent,
        before: &[o::CpuSymbolicReplayValuePort],
        after: &[o::CpuSymbolicReplayValuePort],
        budget: &mut o::CursorBudget,
    ) -> Result<bool, o::CursorError> {
        budget.charge_metadata(1, 0, 0)?;
        let Some(formal) = original.invocation() else {
            return Ok(false);
        };
        if mapped != self.0.event
            || !formal.same_original(&self.0.invocation, budget)?
            || !original.same_original_shape(
                &self.0.site,
                &self.0.kind,
                mapped,
                before,
                after,
                budget,
            )?
            || !same_actual_ports(&self.0.before, before, budget)?
            || !same_actual_ports(&self.0.after, after, budget)?
        {
            return Ok(false);
        }
        match (
            original.original_node_permit(),
            self.0.node_permit.as_deref(),
            original.site().node(),
        ) {
            (Some(formal), Some(actual), Some(node)) => {
                // Same original typed AST occurrence; actual permit is bound
                // to this invocation's own source frame.
                actual.matches_original_node(node, &self.0.frame, budget)?;
                if formal.program() != actual.program() {
                    return Ok(false);
                }
            }
            (None, None, None) => {}
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Recording: identical original namespace, so roles, regions and the
    /// constructor event are compared exactly, not up to substitution.
    pub(crate) fn matches_recording(
        &self,
        site: &o::CpuSymbolicSourceSite,
        kind: &o::CpuSymbolicSemanticEventKind,
        event: o::SourceEvent,
        before: &[o::CpuSymbolicReplayValuePort],
        after: &[o::CpuSymbolicReplayValuePort],
        budget: &mut o::CursorBudget,
    ) -> Result<bool, o::CursorError> {
        use o::CpuSymbolicSemanticEventKind as K;
        budget.charge_metadata(1, 0, 0)?;
        if event != self.0.event
            || !site.same_original(&self.0.site, budget)?
            || !kind.same_original_shape(&self.0.kind, event, budget)?
        {
            return Ok(false);
        }
        let regions = match (kind, &self.0.kind) {
            (K::Borrow { region: a, .. }, K::Borrow { region: b, .. })
            | (K::EnterRegion { region: a }, K::EnterRegion { region: b })
            | (K::ExitRegion { region: a }, K::ExitRegion { region: b }) => a == b,
            _ => true,
        };
        Ok(regions
            && same_actual_ports(&self.0.before, before, budget)?
            && same_actual_ports(&self.0.after, after, budget)?)
    }

    /// Kernel finish supplies the ACTUAL chronological slice. The cursor first
    /// authenticates it against the sealed immutable log, then this method
    /// checks it is exactly the transition family of THIS whole helper.
    pub(crate) fn validate_actions(
        &self,
        actual: &[o::CpuSymbolicRootTraceAction],
        cursor: &o::ResourceCursor,
        budget: &mut o::CursorBudget,
    ) -> Result<(), o::CursorError> {
        use CpuWholeHelperOperation as H;
        use o::CpuSymbolicLogicalAction as L;
        use o::CpuSymbolicRootTraceAction as A;
        cursor.authenticate_symbolic_cpu_executed_trace(
            &self.0.trace,
            actual,
            &self.0.frame,
            budget,
        )?;
        let node = self.0.site.node();
        let operation = self.0.invocation.operation();
        if matches!(operation, H::OrdinaryBlockCleanup) {
            let expected = self.0.ordinary_cleanup.as_ref().ok_or_else(|| {
                invalid("ordinary cleanup helper lost its actual whole-operation receipt")
            })?;
            let [A::OrdinaryBlockCleanup { event, receipt }] = actual else {
                return Err(invalid(
                    "ordinary cleanup must execute exactly its one literal whole-operation action",
                ));
            };
            if !Rc::ptr_eq(expected, receipt) || *event != receipt.event() {
                return Err(invalid(
                    "ordinary cleanup trace changed its genuine receipt or native event",
                ));
            }
            return receipt.validate_current(cursor, budget);
        }
        // The requested ACTUAL target region is the one sealed in this event's
        // kind. Replay maps it through the original event's sealed region map.
        let requested_region = match &self.0.kind {
            o::CpuSymbolicSemanticEventKind::Borrow { region, .. } => Some(*region),
            _ => None,
        };
        let requested_mode = match &self.0.kind {
            o::CpuSymbolicSemanticEventKind::Borrow { mode, .. } => Some(*mode),
            _ => None,
        };
        let mut inactive = 0usize;
        let mut exports = 0usize;
        let mut boundaries = 0usize;
        let controls = 0usize;
        let mut assigned_scalars = 0usize;
        // Node helpers own their physical receipts. Implicit Entry/Exit sites
        // have no AST constructor and may only execute retirement transitions.
        let owned = |receipt: &o::CpuRootOperationReceipt,
                     budget: &mut o::CursorBudget|
         -> Result<bool, o::CursorError> {
            match node {
                Some(node) => node.owns_constructor(receipt.constructor(), budget),
                None => Ok(matches!(
                    receipt.kind(),
                    o::CpuRootOperationKind::Ownership(
                        Op::Drop { .. }
                            | Op::DropIfLive { .. }
                            | Op::EndView { .. }
                            | Op::EndLoan { .. }
                    )
                )),
            }
        };
        for action in actual {
            budget.charge_metadata(1, 0, 0)?;
            let class = match action {
                A::Physical(receipt) => physical_class(receipt.kind()).ok_or_else(|| {
                    invalid("physical operation has no whole-data-helper semantics")
                })?,
                A::Plain { operation, .. } => operation_class(operation)
                    .ok_or_else(|| invalid("plain operation has no whole-data-helper semantics"))?,
                A::Scalar { .. } => DataActionClass::Scalar,
                A::Logical { action, .. } => match &**action {
                    L::Leaf { .. } => DataActionClass::Leaf,
                    L::Move { .. } => DataActionClass::Move,
                    L::Borrow { .. } => DataActionClass::Borrow,
                    L::Take { .. } => DataActionClass::Take,
                    L::Install { .. } => DataActionClass::Install,
                    L::Retire { .. } => DataActionClass::Retire,
                    L::Export { .. } => DataActionClass::Export,
                },
                A::DataExport { .. } => DataActionClass::Export,
                A::Control { .. } => DataActionClass::Queue,
                A::InactiveRetire { .. } => DataActionClass::Inactive,
                A::OrdinaryBlockCleanup { .. } => {
                    return Err(invalid(
                        "ordinary cleanup action is outside this data helper",
                    ));
                }
            };
            if !allows(operation, class) {
                return Err(invalid(
                    "actual action is outside this whole data helper's semantic transition family",
                ));
            }
            match action {
                A::Physical(receipt) => {
                    if !owned(receipt, budget)? {
                        return Err(invalid(
                            "whole helper slice contains another original node's physical action",
                        ));
                    }
                    if matches!(operation, H::EndBorrow)
                        && matches!(
                            receipt.kind(),
                            o::CpuRootOperationKind::Ownership(
                                Op::Drop { .. } | Op::DropIfLive { .. } | Op::SharedDrop { .. }
                            )
                        )
                    {
                        return Err(invalid("EndBorrow destroyed an owning physical value"));
                    }
                    match receipt.kind() {
                        o::CpuRootOperationKind::Ownership(Op::Borrow { kind, region, .. }) => {
                            if requested_region.is_some_and(|requested| requested != *region)
                                || requested_mode
                                    .is_some_and(|requested| requested != input_mode(*kind))
                            {
                                return Err(invalid(
                                    "whole borrow changed its requested actual region or permission",
                                ));
                            }
                        }
                        o::CpuRootOperationKind::SlotInit { replace, .. } => {
                            let expected = match operation {
                                H::InitializeStorage { replace } => Some(*replace),
                                H::FieldAction {
                                    action: FieldAction::Init,
                                    ..
                                } => Some(false),
                                H::FieldAction {
                                    action: FieldAction::Replace,
                                    ..
                                } => Some(true),
                                _ => None,
                            };
                            if expected.is_some_and(|expected| expected != *replace) {
                                return Err(invalid(
                                    "whole slot installation changed replacement mode",
                                ));
                            }
                        }
                        o::CpuRootOperationKind::Queue | o::CpuRootOperationKind::QueueUnpack => {
                            // Exact queue/unpack identity is checked below by
                            // the actual proof, never by this helper's shape.
                            if !false {
                                return Err(invalid(
                                    "data helper slice contains an actual queue transition",
                                ));
                            }
                        }
                        o::CpuRootOperationKind::Ownership(_)
                        | o::CpuRootOperationKind::CopySlotScalar { .. } => {}
                    }
                }
                A::Plain {
                    site,
                    operation: op,
                    ..
                } => {
                    let op: &Op = op;
                    if !site.same_original(&self.0.site, budget)? {
                        return Err(invalid(
                            "whole helper slice contains another original site's plain action",
                        ));
                    }
                    if matches!(operation, H::EndBorrow)
                        && matches!(
                            op,
                            Op::Drop { .. } | Op::DropIfLive { .. } | Op::SharedDrop { .. }
                        )
                    {
                        return Err(invalid(
                            "EndBorrow destroyed an owning value instead of ending its loan",
                        ));
                    }
                    match (operation, op) {
                        (H::EnterRegion { region }, Op::BeginRegion { region: actual })
                        | (H::ExitRegion { region }, Op::EndRegion { region: actual }) => {
                            if region != actual {
                                return Err(invalid("lexical boundary changed its actual region"));
                            }
                            boundaries = add(boundaries, 1)?;
                        }
                        (H::EnterRegion { .. } | H::ExitRegion { .. }, _) => {
                            return Err(invalid(
                                "lexical boundary helper executed a non-boundary action",
                            ));
                        }
                        (_, Op::BeginRegion { .. } | Op::EndRegion { .. }) => {
                            return Err(invalid("data helper opened or closed a lexical region"));
                        }
                        (
                            _,
                            Op::Borrow { region, .. }
                            | Op::ViewBorrow { region, .. }
                            | Op::Project { region, .. }
                            | Op::ProjectOctets { region, .. }
                            | Op::SharedPayloadBorrow { region, .. },
                        ) => {
                            if requested_region.is_some_and(|requested| requested != *region) {
                                return Err(invalid(
                                    "whole borrow acquired a view in another actual region",
                                ));
                            }
                        }
                        (
                            H::Read(kind),
                            Op::Access { kind: actual, .. }
                            | Op::AccessLoan { kind: actual, .. }
                            | Op::AccessPath { kind: actual, .. },
                        ) => {
                            if kind != actual {
                                return Err(invalid(
                                    "whole read changed its actual access permission",
                                ));
                            }
                        }
                        (_, _) => {}
                    }
                }
                A::Scalar {
                    node: actual,
                    label,
                    inputs,
                    result,
                    ..
                } => {
                    if node != Some(actual) {
                        return Err(invalid(
                            "whole helper slice contains another original node's scalar",
                        ));
                    }
                    if matches!(operation, H::AssignScalars { .. }) {
                        budget.charge_metadata(self.0.after.len(), 0, 0)?;
                        let role = self
                            .0
                            .invocation
                            .results()
                            .get(assigned_scalars)
                            .ok_or_else(|| {
                                invalid("scalar assignment produced an undeclared whole result")
                            })?;
                        let port = self
                            .0
                            .after
                            .iter()
                            .find(|port| &port.formal == role)
                            .ok_or_else(|| {
                                invalid("scalar assignment lost its ordered whole result")
                            })?;
                        let definition = port.recipe.scalar_definition(&[]).ok_or_else(|| {
                            invalid("scalar assignment result is not a genuine scalar Value")
                        })?;
                        if port.recipe.scalar_binding() != Some(*label)
                            || !definition.same_definition(result, budget)?
                        {
                            return Err(invalid(
                                "scalar assignment changed its actual result definition",
                            ));
                        }
                        let mut input_index = 0usize;
                        for role in self.0.invocation.operands() {
                            budget.charge_metadata(self.0.before.len(), 0, 0)?;
                            let port = self
                                .0
                                .before
                                .iter()
                                .find(|port| &port.formal == role)
                                .ok_or_else(|| {
                                    invalid("scalar assignment lost an ordered whole input")
                                })?;
                            port.recipe.visit_scalar_value_definitions(budget, |_, label, _, budget| {
                                budget.charge_metadata(1, 0, 0)?;
                                if inputs.get(input_index) != Some(&label) {
                                    return Err(invalid("scalar assignment changed ordered actual Copy dependencies"));
                                }
                                input_index = add(input_index, 1)?;
                                Ok(())
                            })?;
                        }
                        if input_index != inputs.len() {
                            return Err(invalid(
                                "scalar assignment contains an unbound actual Copy dependency",
                            ));
                        }
                        assigned_scalars = add(assigned_scalars, 1)?;
                    }
                }
                A::Logical { action, .. } => match &**action {
                    L::Borrow {
                        input,
                        mode,
                        region,
                        result,
                    } => {
                        if requested_region.is_some_and(|requested| requested != *region)
                            || requested_mode.is_some_and(|requested| requested != *mode)
                            || *mode == InputKind::Owned
                            || input.mode() == InputKind::Shared && *mode == InputKind::Exclusive
                            || result.mode() != *mode
                            || result.binding_context().region() != *region
                            || result.actual_instance() != input.actual_instance()
                            || result.loan().is_none()
                        {
                            return Err(invalid(
                                "whole logical borrow changed actual producer, permission, loan or region",
                            ));
                        }
                        let Some(parent) = result.parent() else {
                            return Err(invalid(
                                "whole logical borrow lost its actual parent binding",
                            ));
                        };
                        if !parent.same_binding(input, budget)? {
                            return Err(invalid(
                                "whole logical borrow names another actual parent binding",
                            ));
                        }
                    }
                    L::Move { input, result } => {
                        if result.actual_instance() != input.actual_instance() {
                            return Err(invalid(
                                "whole logical move changed its actual producer instance",
                            ));
                        }
                    }
                    L::Install { replace, .. } => {
                        let expected = match operation {
                            H::InitializeStorage { replace } => Some(*replace),
                            H::FieldAction {
                                action: FieldAction::Init,
                                ..
                            } => Some(false),
                            H::FieldAction {
                                action: FieldAction::Replace,
                                ..
                            } => Some(true),
                            _ => None,
                        };
                        if expected.is_some_and(|expected| expected != *replace) {
                            return Err(invalid(
                                "whole logical installation changed replacement mode",
                            ));
                        }
                    }
                    L::Retire { input, partial } => {
                        if let H::Retire { conditional } = operation
                            && partial != conditional
                        {
                            return Err(invalid("whole retirement changed partial cleanup mode"));
                        }
                        if matches!(operation, H::EndBorrow)
                            && (*partial || input.mode() == InputKind::Owned)
                        {
                            return Err(invalid(
                                "EndBorrow retired an owning logical root or changed cleanup mode",
                            ));
                        }
                    }
                    L::Export { .. } => {
                        if !matches!(operation, H::Export { .. }) {
                            return Err(invalid(
                                "data helper exported a logical tree outside an export site",
                            ));
                        }
                    }
                    L::Leaf { .. } | L::Take { .. } => {}
                },
                A::DataExport { export, .. } => {
                    let H::Export { coordinate, .. } = operation else {
                        return Err(invalid(
                            "data helper escrowed a result outside its export site",
                        ));
                    };
                    let [port] = self.0.before.as_slice() else {
                        return Err(invalid("whole export lost its sole original result Value"));
                    };
                    if export.coordinate() != coordinate
                        || !export.matches_recipe(&port.recipe, budget)?
                    {
                        return Err(invalid(
                            "whole export escrowed a different actual Value or coordinate",
                        ));
                    }
                    exports = add(exports, 1)?;
                }
                A::Control { .. } => {
                    return Err(invalid(
                        "data helper slice contains a foreign source control transition",
                    ));
                }
                A::InactiveRetire { receipt } => {
                    if !self
                        .0
                        .inactive
                        .as_ref()
                        .is_some_and(|expected| Rc::ptr_eq(expected, receipt))
                    {
                        return Err(invalid(
                            "inactive retirement action is not this helper's typed tombstone",
                        ));
                    }
                    inactive = add(inactive, 1)?;
                }
                A::OrdinaryBlockCleanup { .. } => {
                    return Err(invalid(
                        "ordinary cleanup action requires its literal whole-operation helper",
                    ));
                }
            }
        }
        match operation {
            H::OrdinaryBlockCleanup => {
                return Err(invalid(
                    "ordinary cleanup must use its single whole-operation validation",
                ));
            }
            H::RetireInactive => {
                if inactive != 1 || actual.len() != 1 {
                    return Err(invalid(
                        "inactive retirement must be exactly its typed tombstone action",
                    ));
                }
            }
            H::Export { .. } => {
                if exports != 1 {
                    return Err(invalid("whole export must escrow its Value exactly once"));
                }
            }
            H::EnterRegion { .. } | H::ExitRegion { .. } => {
                if boundaries != 1 || actual.len() != 1 {
                    return Err(invalid(
                        "lexical boundary must execute exactly its actual region action",
                    ));
                }
            }
            H::AssignScalars { after_depths } => {
                if assigned_scalars != after_depths.len() {
                    return Err(invalid(
                        "scalar assignment omitted an actual whole output definition",
                    ));
                }
            }
            H::Move
            | H::Borrow { .. }
            | H::Read(_)
            | H::Retire { .. }
            | H::EndBorrow
            | H::RegisterSlots { .. }
            | H::TakeStorage
            | H::InitializeStorage { .. }
            | H::ProjectPayload { .. }
            | H::FieldAction { .. }
            | H::PackFields { .. }
            | H::VariantNew { .. }
            | H::Allocate { .. }
            | H::AllocateConstructor { .. }
            | H::SharedNew { .. }
            | H::SharedRetain { .. } => {
                // Compound and zero-leaf whole Values are valid: action count
                // is not compared with any formal leaf count.
                if inactive != 0 || exports != 0 || boundaries != 0 || controls != 0 {
                    return Err(invalid(
                        "data helper slice contains an action of another helper family",
                    ));
                }
            }
        }
        Ok(())
    }
}
