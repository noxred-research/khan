//! Typed scalar/resource KIR-Core: SSA, verified CFGs and derived ownership facts.
use crate::ast::{self, InterfaceSort, Literal, NodeKind, ParameterMode, Type};
use crate::check::CheckedProgram;
pub(crate) use crate::check::data_sort;
use crate::source::{Diagnostic, Span};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

#[path = "kir_bottom.rs"]
mod bottom;
pub(crate) use bottom::{
    CpuBottomDefinition, CpuBottomDescriptor, CpuBottomSort, CpuBottomSourceBinding,
    CpuOmittedArtifact,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ValueId(pub usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct BlockId(pub usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Value {
    pub id: ValueId,
    pub ty: InterfaceSort,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
    BitAnd,
    BitOr,
    BitXor,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}
impl BinaryOp {
    pub fn word(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Rem => "%",
            Self::Shl => "<<",
            Self::Shr => ">>",
            Self::BitAnd => "&",
            Self::BitOr => "|",
            Self::BitXor => "^",
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::And => "and",
            Self::Or => "or",
        }
    }
    fn parse(w: &str) -> Option<Self> {
        use crate::primitive::Primitive;
        Some(match Primitive::parse(w)? {
            Primitive::Add => Self::Add,
            Primitive::Sub => Self::Sub,
            Primitive::Mul => Self::Mul,
            Primitive::Div => Self::Div,
            Primitive::Rem => Self::Rem,
            Primitive::Shl => Self::Shl,
            Primitive::Shr => Self::Shr,
            Primitive::BitAnd => Self::BitAnd,
            Primitive::BitOr => Self::BitOr,
            Primitive::BitXor => Self::BitXor,
            Primitive::Eq => Self::Eq,
            Primitive::Ne => Self::Ne,
            Primitive::Lt => Self::Lt,
            Primitive::Le => Self::Le,
            Primitive::Gt => Self::Gt,
            Primitive::Ge => Self::Ge,
            Primitive::And => Self::And,
            Primitive::Or => Self::Or,
            _ => return None,
        })
    }
    pub fn output(self, input: Type) -> Option<Type> {
        use BinaryOp::*;
        match self {
            Eq | Ne if input.is_scalar() => Some(Type::Bool),
            Lt | Le | Gt | Ge if input.is_numeric() => Some(Type::Bool),
            And | Or if input == Type::Bool => Some(Type::Bool),
            Rem | Shl | Shr | BitAnd | BitOr | BitXor if input.is_integer() => Some(input),
            Add | Sub | Mul | Div if input.is_numeric() => Some(input),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CpuLexicalBoundary {
    Function,
    Block { first_node: usize },
    Scope { node: usize, region: u32 },
    Projection { node: usize, region: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CpuRetirementRole {
    Parameter {
        input: usize,
    },
    Binding {
        node: usize,
    },
    Temporary {
        node: usize,
        event: u32,
        ordinal: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuRetirementKind {
    Owner,
    Loan { mode: ParameterMode },
    Control { mode: Option<ParameterMode> },
    Capture,
}

/// Untrusted retirement operands require the sealed original-source registry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuRetirement {
    pub value: Value,
    pub kind: CpuRetirementKind,
    pub role: CpuRetirementRole,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CpuRetirementOwnership {
    boundary: CpuLexicalBoundary,
    role: CpuRetirementRole,
    kind: CpuRetirementKind,
}

/// CPU semantic transitions. Raw operands and regions are not source authority.
#[derive(Clone, Debug, PartialEq)]
pub enum CpuInstruction {
    /// Debit one fixed unit on the existing CPU work ledger.
    /// Exhaustion propagates domain failure; routine cancellation is not polled.
    FuelOnly,
    ScopeDrain {
        region: u32,
    },
    RegionRetire {
        boundary: CpuLexicalBoundary,
        inventory: Vec<CpuRetirement>,
    },
    ScopeEnter {
        region: u32,
        parent: Option<u32>,
        limit: Value,
        prefix: Vec<Value>,
    },
    ScopeExit {
        region: u32,
        prefix: Vec<Value>,
        escaping: Vec<Value>,
    },
    CaptureAcquire {
        region: u32,
        input_ordinal: usize,
        mode: ParameterMode,
        input: Value,
        output: Value,
    },
    CaptureRelease {
        input: Value,
        conditional: bool,
    },
    CaptureHandoff {
        outcome: Value,
        captures: Vec<Value>,
        provisional_results: Vec<Value>,
        results: Vec<Value>,
    },
    Spawn {
        region: u32,
        worker: ast::WorkerReference,
        arguments: Vec<Value>,
        output: Value,
    },
    OutcomeUnpack {
        kind: ast::CpuMatchKind,
        alternative: usize,
        input: Value,
        outputs: Vec<Value>,
    },
    Join {
        input: Value,
        output: Value,
    },
    ControlMove {
        input: Value,
        output: Value,
    },
    ControlBorrow {
        input: Value,
        output: Value,
        mode: ParameterMode,
    },
    ControlEnd {
        input: Value,
        conditional: bool,
    },
    ControlAdopt {
        input: Value,
    },
    ChannelNew {
        region: u32,
        payload: Type,
        capacity: Value,
        sender: Value,
        receiver: Value,
    },
    Channel {
        operation: ast::CpuChannelOperation,
        payload: Type,
        endpoint: Value,
        message: Option<Value>,
        outputs: Vec<Value>,
    },
    Cancel {
        region: Option<u32>,
    },
    Cancelled {
        output: Value,
    },
    WaitCancelled,
    ErrorPropagate {
        input: Value,
    },
    /// Raise the source trap with its original instruction span and failure ticket.
    Trap,
    /// An incomplete actual inout poststate takes the noncatchable domain edge.
    OutcomeBoundary {
        outcome: Value,
        inout_roots: Vec<Value>,
    },
    /// Every internal retry debits fuel before its attempt, never after commit.
    /// Retry fuel uses the same domain ledger and never polls routine cancellation.
    Atomic {
        operation: ast::CpuAtomicOperation,
        scalar: Type,
        scope: crate::cpu_atomic_contract::Scope,
        order: Option<crate::cpu_atomic_contract::Order>,
        failure_order: Option<crate::cpu_atomic_contract::Order>,
        arguments: Vec<Value>,
        outputs: Vec<Value>,
    },
}

impl CpuInstruction {
    pub(crate) fn for_each_output(&self, mut visit: impl FnMut(Value)) {
        match self {
            Self::CaptureAcquire { output, .. }
            | Self::Spawn { output, .. }
            | Self::Join { output, .. }
            | Self::ControlMove { output, .. }
            | Self::ControlBorrow { output, .. }
            | Self::Cancelled { output } => visit(*output),
            Self::OutcomeUnpack { outputs, .. }
            | Self::Channel { outputs, .. }
            | Self::Atomic { outputs, .. } => {
                for output in outputs {
                    visit(*output);
                }
            }
            Self::ChannelNew {
                sender, receiver, ..
            } => {
                visit(*sender);
                visit(*receiver);
            }
            Self::CaptureHandoff { results, .. } => {
                for result in results {
                    visit(*result);
                }
            }
            Self::ScopeEnter { .. }
            | Self::ScopeExit { .. }
            | Self::ScopeDrain { .. }
            | Self::RegionRetire { .. }
            | Self::CaptureRelease { .. }
            | Self::ControlEnd { .. }
            | Self::ControlAdopt { .. }
            | Self::Cancel { .. }
            | Self::WaitCancelled
            | Self::FuelOnly
            | Self::Trap
            | Self::ErrorPropagate { .. }
            | Self::OutcomeBoundary { .. } => {}
        }
    }

    fn for_each_operand(&self, mut visit: impl FnMut(Value)) {
        match self {
            Self::ScopeEnter { limit, prefix, .. } => {
                visit(*limit);
                prefix.iter().copied().for_each(visit);
            }
            Self::CaptureAcquire { input, .. }
            | Self::CaptureRelease { input, .. }
            | Self::Join { input, .. }
            | Self::ControlMove { input, .. }
            | Self::ControlBorrow { input, .. }
            | Self::ControlEnd { input, .. }
            | Self::ControlAdopt { input }
            | Self::OutcomeUnpack { input, .. }
            | Self::ErrorPropagate { input } => visit(*input),
            Self::CaptureHandoff {
                outcome,
                captures,
                provisional_results,
                ..
            } => {
                visit(*outcome);
                captures
                    .iter()
                    .chain(provisional_results)
                    .copied()
                    .for_each(visit);
            }
            Self::Spawn { arguments, .. } | Self::Atomic { arguments, .. } => {
                arguments.iter().copied().for_each(visit)
            }
            Self::ChannelNew { capacity, .. } => visit(*capacity),
            Self::Channel {
                endpoint, message, ..
            } => {
                visit(*endpoint);
                message.iter().copied().for_each(visit);
            }
            Self::OutcomeBoundary {
                outcome,
                inout_roots,
            } => {
                visit(*outcome);
                inout_roots.iter().copied().for_each(visit);
            }
            Self::ScopeExit {
                prefix, escaping, ..
            } => prefix.iter().chain(escaping).copied().for_each(visit),
            Self::RegionRetire { inventory, .. } => {
                inventory.iter().for_each(|entry| visit(entry.value))
            }
            Self::Cancel { .. }
            | Self::ScopeDrain { .. }
            | Self::Cancelled { .. }
            | Self::FuelOnly
            | Self::Trap
            | Self::WaitCancelled => {}
        }
    }

    fn arity(&self) -> (usize, usize) {
        match self {
            Self::ScopeEnter { prefix, .. } => (1usize.saturating_add(prefix.len()), 0),
            Self::ScopeExit {
                prefix, escaping, ..
            } => (prefix.len().saturating_add(escaping.len()), 0),
            Self::RegionRetire { inventory, .. } => (inventory.len(), 0),
            Self::CaptureRelease { .. }
            | Self::ControlEnd { .. }
            | Self::ControlAdopt { .. }
            | Self::ErrorPropagate { .. } => (1, 0),
            Self::CaptureAcquire { .. }
            | Self::Join { .. }
            | Self::ControlMove { .. }
            | Self::ControlBorrow { .. } => (1, 1),
            Self::CaptureHandoff {
                captures,
                provisional_results,
                results,
                ..
            } => (
                1usize
                    .saturating_add(captures.len())
                    .saturating_add(provisional_results.len()),
                results.len(),
            ),
            Self::Spawn { arguments, .. } => (arguments.len(), 1),
            Self::OutcomeUnpack { outputs, .. } => (1, outputs.len()),
            Self::ChannelNew { .. } => (1, 2),
            Self::Channel {
                message, outputs, ..
            } => (1 + usize::from(message.is_some()), outputs.len()),
            Self::Cancelled { .. } => (0, 1),
            Self::OutcomeBoundary { inout_roots, .. } => {
                (1usize.saturating_add(inout_roots.len()), 0)
            }
            Self::Atomic {
                arguments, outputs, ..
            } => (arguments.len(), outputs.len()),
            Self::Cancel { .. }
            | Self::WaitCancelled
            | Self::Trap
            | Self::FuelOnly
            | Self::ScopeDrain { .. } => (0, 0),
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum InstructionKind {
    Cpu(CpuInstruction),
    SharedNew {
        output: Value,
        input: Value,
    },
    SharedRetain {
        output: Value,
        input: Value,
    },
    /// Borrow immutable payload storage while pinning the originating strong handle.
    SharedPayloadBorrow {
        output: Value,
        input: Value,
    },
    SharedDowngrade {
        output: Value,
        input: Value,
    },
    SharedUpgrade {
        output: Value,
        input: Value,
    },
    SharedUnwrap {
        output: Value,
        input: Value,
    },
    WeakEmpty {
        output: Value,
    },
    WeakRetain {
        output: Value,
        input: Value,
    },
    SharedDrop {
        input: Value,
    },
    /// Create an affine access control rooted in an actual owner or live view.
    ViewBorrow {
        output: Value,
        input: Value,
        path: Vec<usize>,
        mode: ParameterMode,
    },
    /// Transfer control, optionally weakening exclusive permission to shared.
    ViewMove {
        output: Value,
        input: Value,
        mode: ParameterMode,
    },
    ViewEnd {
        input: Value,
        conditional: bool,
    },
    /// Move a temporary ancestor into hidden, counted control obligations.
    ViewAdopt {
        input: Value,
    },
    VariantConstruct {
        output: Value,
        payload: Value,
        variant: usize,
    },
    VariantTest {
        output: Value,
        input: Value,
        variant: usize,
    },
    VariantPayload {
        output: Value,
        input: Value,
        variant: usize,
    },
    VariantPayloadBorrow {
        output: Value,
        input: Value,
        variant: usize,
    },
    OctetLiteral {
        output: Value,
        data: crate::octets::Data,
    },
    OctetOperation {
        operation: crate::octets::Operation,
        input: Value,
        indices: Vec<Value>,
        output: Option<Value>,
    },
    OctetProjectBegin {
        output: Value,
        input: Value,
        start: Value,
        end: Value,
        region: u32,
    },
    OctetProjectEnd {
        projection: Value,
        region: u32,
    },
    OwnerFieldTake {
        parent_in: Value,
        parent_out: Value,
        output: Value,
        path: Vec<usize>,
    },
    OwnerFieldInit {
        parent_in: Value,
        parent_out: Value,
        incoming: Value,
        path: Vec<usize>,
    },
    OwnerFieldReplace {
        parent_in: Value,
        parent_out: Value,
        incoming: Value,
        path: Vec<usize>,
    },
    OwnerRecordConstruct {
        output: Value,
        fields: Vec<Value>,
    },
    OwnerMove {
        output: Value,
        input: Value,
    },
    OwnerDrop {
        owner: Value,
        conditional: bool,
    },
    OwnerRecordField {
        output: Value,
        record: Value,
        field: usize,
    },
    FieldProjectBegin {
        output: Value,
        record: Value,
        field: usize,
        mode: ParameterMode,
        region: u32,
    },
    FieldProjectEnd {
        projection: Value,
        region: u32,
    },
    RecordConstruct {
        output: Value,
        fields: Vec<Value>,
    },
    RecordField {
        output: Value,
        record: Value,
        field: usize,
    },
    BufferNew {
        output: Value,
        length: Value,
    },
    BufferMove {
        output: Value,
        input: Value,
    },
    BufferLen {
        output: Value,
        buffer: Value,
    },
    BufferGet {
        output: Value,
        buffer: Value,
        index: Value,
    },
    BufferSet {
        buffer: Value,
        index: Value,
        value: Value,
    },
    BufferDrop {
        buffer: Value,
        conditional: bool,
    },
    Constant {
        output: Value,
        value: Literal,
    },
    Binary {
        output: Value,
        op: BinaryOp,
        left: Value,
        right: Value,
    },
    Unary {
        output: Value,
        op: UnaryOp,
        input: Value,
    },
    Cast {
        output: Value,
        input: Value,
    },
    Call {
        callee: String,
        arguments: Vec<Value>,
        outputs: Vec<Value>,
    },
    /// Explicit unsafe foreign effect. Its scalar prototype is checked globally;
    /// the linked C implementation remains the unsafe caller's obligation.
    ForeignCall {
        callee: String,
        arguments: Vec<Value>,
        outputs: Vec<Value>,
    },
    Print {
        value: Value,
        newline: bool,
    },
}
impl InstructionKind {
    pub fn outputs(&self) -> Vec<Value> {
        let mut outputs = Vec::new();
        self.for_each_output(|value| outputs.push(value));
        outputs
    }

    pub(crate) fn for_each_output(&self, mut visit: impl FnMut(Value)) {
        match self {
            Self::Cpu(operation) => operation.for_each_output(visit),
            Self::SharedNew { output, .. }
            | Self::SharedRetain { output, .. }
            | Self::SharedPayloadBorrow { output, .. }
            | Self::SharedDowngrade { output, .. }
            | Self::SharedUpgrade { output, .. }
            | Self::SharedUnwrap { output, .. }
            | Self::WeakEmpty { output }
            | Self::WeakRetain { output, .. } => visit(*output),
            Self::SharedDrop { .. } => {}
            Self::ViewBorrow { output, .. } | Self::ViewMove { output, .. } => visit(*output),
            Self::ViewEnd { .. } | Self::ViewAdopt { .. } => {}
            Self::VariantConstruct { output, .. }
            | Self::VariantTest { output, .. }
            | Self::VariantPayloadBorrow { output, .. }
            | Self::VariantPayload { output, .. } => visit(*output),
            Self::OctetLiteral { output, .. } | Self::OctetProjectBegin { output, .. } => {
                visit(*output);
            }
            Self::OctetOperation { output, .. } => {
                if let Some(output) = output {
                    visit(*output);
                }
            }
            Self::OwnerFieldTake {
                parent_out, output, ..
            } => {
                visit(*parent_out);
                visit(*output);
            }
            Self::OwnerFieldInit { parent_out, .. }
            | Self::OwnerFieldReplace { parent_out, .. } => visit(*parent_out),
            Self::OwnerRecordConstruct { output, .. }
            | Self::OwnerMove { output, .. }
            | Self::OwnerRecordField { output, .. }
            | Self::FieldProjectBegin { output, .. }
            | Self::Constant { output, .. }
            | Self::Binary { output, .. }
            | Self::Unary { output, .. }
            | Self::Cast { output, .. }
            | Self::BufferNew { output, .. }
            | Self::BufferMove { output, .. }
            | Self::BufferLen { output, .. }
            | Self::BufferGet { output, .. }
            | Self::RecordConstruct { output, .. }
            | Self::RecordField { output, .. } => visit(*output),
            Self::Call { outputs, .. } | Self::ForeignCall { outputs, .. } => {
                for output in outputs {
                    visit(*output);
                }
            }
            Self::Print { .. }
            | Self::BufferSet { .. }
            | Self::BufferDrop { .. }
            | Self::OwnerDrop { .. }
            | Self::FieldProjectEnd { .. }
            | Self::OctetProjectEnd { .. } => {}
        }
    }
    pub fn operands(&self) -> Vec<Value> {
        let mut operands = Vec::new();
        self.for_each_operand(|value| operands.push(value));
        operands
    }

    /// Visits operands in the exact order of [`Self::operands`] without allocating.
    pub(crate) fn for_each_operand(&self, mut visit: impl FnMut(Value)) {
        match self {
            Self::Cpu(operation) => operation.for_each_operand(visit),
            Self::SharedNew { input, .. }
            | Self::SharedRetain { input, .. }
            | Self::SharedPayloadBorrow { input, .. }
            | Self::SharedDowngrade { input, .. }
            | Self::SharedUpgrade { input, .. }
            | Self::SharedUnwrap { input, .. }
            | Self::WeakRetain { input, .. }
            | Self::SharedDrop { input } => visit(*input),
            Self::WeakEmpty { .. } => {}
            Self::ViewBorrow { input, .. }
            | Self::ViewMove { input, .. }
            | Self::ViewAdopt { input }
            | Self::ViewEnd { input, .. } => visit(*input),
            Self::VariantConstruct { payload, .. } => visit(*payload),
            Self::VariantTest { input, .. }
            | Self::VariantPayload { input, .. }
            | Self::VariantPayloadBorrow { input, .. } => visit(*input),
            Self::OctetProjectBegin {
                input, start, end, ..
            } => {
                visit(*input);
                visit(*start);
                visit(*end);
            }
            Self::OctetProjectEnd { projection, .. } => visit(*projection),
            Self::OctetLiteral { .. } => {}
            Self::OctetOperation { input, indices, .. } => {
                visit(*input);
                indices.iter().copied().for_each(visit);
            }
            Self::OwnerFieldTake { parent_in, .. } => visit(*parent_in),
            Self::OwnerFieldInit {
                parent_in,
                incoming,
                ..
            }
            | Self::OwnerFieldReplace {
                parent_in,
                incoming,
                ..
            } => {
                visit(*parent_in);
                visit(*incoming);
            }
            Self::Constant { .. } => {}
            Self::RecordConstruct { fields, .. } | Self::OwnerRecordConstruct { fields, .. } => {
                fields.iter().copied().for_each(visit)
            }
            Self::RecordField { record, .. }
            | Self::OwnerRecordField { record, .. }
            | Self::FieldProjectBegin { record, .. } => visit(*record),
            Self::OwnerMove { input, .. } => visit(*input),
            Self::OwnerDrop { owner, .. } => visit(*owner),
            Self::FieldProjectEnd { projection, .. } => visit(*projection),
            Self::Binary { left, right, .. } => {
                visit(*left);
                visit(*right);
            }
            Self::Unary { input, .. } | Self::Cast { input, .. } => visit(*input),
            Self::Call { arguments, .. } | Self::ForeignCall { arguments, .. } => {
                arguments.iter().copied().for_each(visit)
            }
            Self::Print { value, .. } => visit(*value),
            Self::BufferNew { length, .. } => visit(*length),
            Self::BufferMove { input, .. } => visit(*input),
            Self::BufferLen { buffer, .. } | Self::BufferDrop { buffer, .. } => visit(*buffer),
            Self::BufferGet { buffer, index, .. } => {
                visit(*buffer);
                visit(*index);
            }
            Self::BufferSet {
                buffer,
                index,
                value,
            } => {
                visit(*buffer);
                visit(*index);
                visit(*value);
            }
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Instruction {
    pub kind: InstructionKind,
    pub span: Span,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub target: BlockId,
    pub arguments: Vec<Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuFailureKind {
    Ordinary,
    Cancelled,
    Domain,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Terminator {
    /// Results are defined only by the suffix parameters of the normal target.
    /// Exceptional targets receive no success values.
    CpuInvoke {
        operation: Instruction,
        normal: Option<Edge>,
        failed: Edge,
        /// Only authenticated body-stop checkpoints produce this no-result exit.
        /// Mandatory cleanup masks cooperative cancellation instead.
        cancelled: Option<Edge>,
        domain: Edge,
    },
    /// Preserve the original operation's pending diagnostic and actual masks.
    CpuFailure {
        boundary: BlockId,
        kind: CpuFailureKind,
        inout_roots: Vec<Value>,
    },
    TagSwitch {
        input: Value,
        cases: Vec<(usize, Edge)>,
    },
    Jump(Edge),
    Branch {
        condition: Value,
        then_edge: Edge,
        else_edge: Edge,
    },
    Return(Vec<Value>),
    Trap {
        span: Span,
    },
}
impl Terminator {
    pub fn edges(&self) -> Vec<&Edge> {
        match self {
            Self::CpuInvoke {
                normal,
                failed,
                cancelled,
                domain,
                ..
            } => normal
                .iter()
                .chain(std::iter::once(failed))
                .chain(cancelled.iter())
                .chain(std::iter::once(domain))
                .collect(),
            Self::CpuFailure { .. } => vec![],
            Self::TagSwitch { cases, .. } => cases.iter().map(|(_, edge)| edge).collect(),
            Self::Jump(e) => vec![e],
            Self::Branch {
                then_edge,
                else_edge,
                ..
            } => vec![then_edge, else_edge],
            Self::Return(_) | Self::Trap { .. } => vec![],
        }
    }
    pub fn operands(&self) -> Vec<Value> {
        let mut operands = Vec::new();
        self.for_each_operand(|value| operands.push(value));
        operands
    }

    /// Visits operands in the exact order of [`Self::operands`] without allocating.
    pub(crate) fn for_each_operand(&self, mut visit: impl FnMut(Value)) {
        match self {
            Self::CpuInvoke {
                operation,
                normal,
                failed,
                cancelled,
                domain,
            } => {
                operation.kind.for_each_operand(&mut visit);
                normal
                    .iter()
                    .chain(std::iter::once(failed))
                    .chain(cancelled.iter())
                    .chain(std::iter::once(domain))
                    .for_each(|edge| edge.arguments.iter().copied().for_each(&mut visit));
            }
            Self::CpuFailure { inout_roots, .. } => inout_roots.iter().copied().for_each(visit),
            Self::TagSwitch { input, cases } => {
                visit(*input);
                cases
                    .iter()
                    .for_each(|(_, edge)| edge.arguments.iter().copied().for_each(&mut visit));
            }
            Self::Jump(edge) => edge.arguments.iter().copied().for_each(visit),
            Self::Branch {
                condition,
                then_edge,
                else_edge,
            } => {
                visit(*condition);
                then_edge
                    .arguments
                    .iter()
                    .chain(&else_edge.arguments)
                    .copied()
                    .for_each(visit);
            }
            Self::Return(values) => values.iter().copied().for_each(visit),
            Self::Trap { .. } => {}
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct BasicBlock {
    pub id: BlockId,
    pub parameters: Vec<Value>,
    pub instructions: Vec<Instruction>,
    pub terminator: Terminator,
}

impl BasicBlock {
    pub(crate) fn semantic_instructions(&self) -> impl Iterator<Item = &Instruction> {
        let invoked = match &self.terminator {
            Terminator::CpuInvoke { operation, .. } => Some(operation),
            _ => None,
        };
        self.instructions.iter().chain(invoked)
    }

    pub(crate) fn semantic_instructions_mut(&mut self) -> impl Iterator<Item = &mut Instruction> {
        let invoked = match &mut self.terminator {
            Terminator::CpuInvoke { operation, .. } => Some(operation),
            _ => None,
        };
        self.instructions.iter_mut().chain(invoked)
    }

    pub(crate) fn instruction_at(&self, index: usize) -> Option<&Instruction> {
        if index == self.instructions.len() {
            match &self.terminator {
                Terminator::CpuInvoke { operation, .. } => Some(operation),
                _ => None,
            }
        } else {
            self.instructions.get(index)
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    pub name: String,
    pub inputs: Vec<InterfaceSort>,
    pub input_modes: Vec<ParameterMode>,
    pub outputs: Vec<InterfaceSort>,
    pub result_loans: Vec<Option<ast::ResultLoan>>,
    pub entry: BlockId,
    pub blocks: Vec<BasicBlock>,
    pub source_names: BTreeMap<ValueId, Vec<String>>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SourceInterface {
    pub signature_origin: ast::SignatureOrigin,
    pub declared_effects: Option<crate::effects::EffectSet>,
    pub export_allowed: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub types: crate::type_context::RawTypeTable,
    pub controls: Vec<ast::ControlType>,
    pub functions: Vec<Function>,
    pub profile: crate::check::LanguageProfile,
    pub source_interfaces: BTreeMap<String, SourceInterface>,
}
#[derive(Clone, Debug)]
pub struct VerificationLimits {
    pub max_functions: usize,
    pub max_blocks: usize,
    pub max_values: usize,
    pub max_steps: usize,
    pub max_metadata_bytes: usize,
}
impl Default for VerificationLimits {
    fn default() -> Self {
        Self {
            max_functions: 4096,
            max_blocks: 16384,
            max_values: 1_000_000,
            max_steps: 8_000_000,
            max_metadata_bytes: 1_048_576,
        }
    }
}
/// Immutable SSA/CFG certificate. Consume it before any transformation.
/// ```compile_fail
/// let mut p=khan::kir::lower(&khan::compile("fn main() {}").unwrap()).unwrap();
/// p.program.functions.clear();
/// ```
/// ```compile_fail
/// let checked = khan::compile("fn main() {}").unwrap();
/// let valid = khan::kir::lower(&checked).unwrap();
/// let forged = khan::kir::VerifiedProgram {
///     program: khan::kir::Program {
///         types: khan::type_context::RawTypeTable::legacy(),
///         controls: vec![],
///         functions: vec![],
///         profile: khan::check::LanguageProfile::Legacy,
///         source_interfaces: std::collections::BTreeMap::new(),
///     },
///     resources: valid.resource_ir().clone(),
///     type_context: valid.type_context().clone(),
///     source_invocation: None,
/// };
/// ```
#[derive(Clone, Debug)]
pub struct VerifiedProgram {
    program: Program,
    resources: crate::resources::VerifiedResources,
    type_context: crate::type_context::TypeContext,
    // Source authority is invocation-local, separate from semantic IR equality.
    source_invocation: Option<Arc<()>>,
    source_join_masks: JoinTransferMasks,
    cpu_source: Option<Arc<crate::check::RetainedCpuSourceAuthority>>,
    // Final original-source binding is separate from both frontend facts and execution authority.
    cpu_original_source: Option<Arc<crate::source_witness::SourceWitness>>,
    cpu_semantics: Option<Arc<CpuSemanticRegistry>>,
    // Postcheck observations only; never source closure or executable authority.
    cpu_omitted_evidence: Option<crate::resources::CpuOmittedSourceEvidence>,
}
impl PartialEq for VerifiedProgram {
    fn eq(&self, other: &Self) -> bool {
        self.program == other.program
            && self.resources == other.resources
            && self.type_context == other.type_context
    }
}
impl VerifiedProgram {
    pub(crate) fn cpu_semantic_registry(&self) -> Option<&CpuSemanticRegistry> {
        self.cpu_semantics.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn cpu_source_authority(&self) -> Option<crate::check::CpuSourceAuthority<'_>> {
        self.cpu_source
            .as_ref()
            .map(|retained| retained.authority())
    }

    pub(crate) fn bind_cpu_original_source(
        &mut self,
        program: &ast::Program,
        witness: Arc<crate::source_witness::SourceWitness>,
    ) -> Result<(), Diagnostic> {
        let retained = self.cpu_source.as_ref().ok_or_else(|| {
            error(
                "K006",
                "original CPU source binding requires retained frontend authority",
                Span::default(),
            )
        })?;
        if !self.program.profile.is_cpu() || !std::ptr::eq(retained.authority().program(), program)
        {
            return Err(error(
                "K006",
                "original CPU source binding uses a different program",
                Span::default(),
            ));
        }
        if let Some(existing) = &self.cpu_original_source {
            if !Arc::ptr_eq(existing, &witness) {
                return Err(error(
                    "K006",
                    "original CPU source witness is already bound",
                    Span::default(),
                ));
            }
        } else {
            self.cpu_original_source = Some(witness);
        }
        Ok(())
    }

    pub fn type_context(&self) -> &crate::type_context::TypeContext {
        &self.type_context
    }
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    /// Retire the thread-confined resource certificate on the exporting thread.
    /// These immutable facts retain the original type arena, not a rechecked copy.
    pub(crate) fn into_reference_parts(self) -> (Program, crate::type_context::TypeContext) {
        (self.program, self.type_context)
    }
    /// An inferred private interface never becomes a public ABI merely by lowering.
    pub fn export_eligible(&self, name: &str) -> bool {
        if !self.program.functions.iter().any(|f| f.name == name) {
            return false;
        }
        if !self.program.profile.is_experimental() {
            return true;
        }
        self.program.source_interfaces.get(name).is_some_and(|i| {
            i.export_allowed
                && i.signature_origin == ast::SignatureOrigin::Explicit
                && i.declared_effects.is_some()
        })
    }

    pub(crate) fn restrict_exports(mut self, allowed: &BTreeSet<String>) -> Self {
        // A transformed proof cannot reuse the original source/IR pairing.
        self.source_invocation = None;
        self.cpu_original_source = None;
        for (name, interface) in &mut self.program.source_interfaces {
            interface.export_allowed &= allowed.contains(name);
        }
        self
    }
    pub fn program(&self) -> &Program {
        &self.program
    }
    pub fn into_program(self) -> Program {
        self.program
    }
    pub fn resource_ir(&self) -> &crate::resources::VerifiedResources {
        &self.resources
    }
    pub fn structural_text(&self) -> String {
        let mut out = String::new();
        for f in &self.program.functions {
            out += &format!(
                "function {} {:?} modes {:?} -> {:?}\n",
                f.name, f.inputs, f.input_modes, f.outputs
            );
            for b in &f.blocks {
                out += &format!("block {:?} {:?}\n", b.id, b.parameters);
                for i in &b.instructions {
                    out += &format!("  {:?}\n", i.kind);
                }
                out += &format!("  {:?}\n", b.terminator);
            }
        }
        out
    }
}

/// Source-type-bound affine proof, deliberately not executable KIR authority.
/// Function source is untrusted; only type roots have authenticated origin.
/// No conversion to `VerifiedProgram` or executable resource authority exists.
/// ```compile_fail
/// fn executable(_: &khan::kir::VerifiedProgram) {}
/// fn cannot_execute(proof: &khan::kir::SharedAffineProgram) {
///     executable(proof);
/// }
/// ```
#[derive(Debug)]
pub struct SharedAffineProgram {
    program: Program,
    context: crate::type_context::TypeContext,
    roots: Vec<crate::type_context::TypeId>,
    source_digest: [u8; 32],
    resources: crate::resources::VerifiedResources,
}
impl SharedAffineProgram {
    pub fn program(&self) -> &Program {
        &self.program
    }
    pub fn type_context(&self) -> &crate::type_context::TypeContext {
        &self.context
    }
    pub fn roots(&self) -> &[crate::type_context::TypeId] {
        &self.roots
    }
    pub fn source_type_digest(&self) -> [u8; 32] {
        self.source_digest
    }
    /// Kernel-checked obligations for inspection, never executable KIR authority.
    pub fn ownership(&self, function: &str) -> Option<SharedAffineObligations<'_>> {
        self.resources
            .functions()
            .get(function)
            .map(|f| SharedAffineObligations {
                certificate: f.certificate(),
            })
    }
}

/// Read-only obligations, not an executable resource or ownership certificate.
#[derive(Debug)]
pub struct SharedAffineObligations<'a> {
    certificate: &'a crate::ownership::ValidatedOwnershipProgram,
}
impl<'a> SharedAffineObligations<'a> {
    pub fn typed_inputs(&self) -> &'a [crate::ownership::TypedInput] {
        self.certificate.typed_inputs()
    }
    /// Authenticated input cases for inspection, not raw verifier admission.
    pub fn source_inputs(&self) -> &'a [crate::ownership::SourceAffineInput] {
        self.certificate.source_inputs()
    }
    /// Descriptive resource IR. Cloning it does not carry source-call authority.
    pub fn program(&self) -> &'a crate::ownership::OwnershipProgram {
        self.certificate.program()
    }
    pub fn exit_summaries(&self) -> &'a [crate::ownership::ExitSummary] {
        self.certificate.exit_summaries()
    }
}

/// Verify untrusted typed KIR against exact requested source type roots.
/// This grants affine resource approval only, not function-source authentication,
/// executable shared runtime operations, target storage, or a language profile.
pub fn verify_shared_affine(
    source: &crate::shared_source_types::SourceTypes,
    roots: &[crate::type_context::TypeId],
    program: Program,
    limits: &VerificationLimits,
) -> Result<SharedAffineProgram, Diagnostic> {
    let hard = VerificationLimits::default();
    let limits = VerificationLimits {
        max_functions: limits.max_functions.min(hard.max_functions),
        max_blocks: limits.max_blocks.min(hard.max_blocks),
        max_values: limits.max_values.min(hard.max_values),
        max_steps: limits.max_steps.min(hard.max_steps),
        max_metadata_bytes: limits.max_metadata_bytes.min(hard.max_metadata_bytes),
    };
    let authority = crate::shared_source_types::SharedAffineAuthority::new(source, roots, &limits)?;
    let (verified, _) = verify_inner(program, &limits, None, Some(&authority), None, None)?;
    Ok(SharedAffineProgram {
        program: verified.program,
        context: verified.type_context,
        roots: authority.roots().to_vec(),
        source_digest: authority.source_digest(),
        resources: verified.resources,
    })
}
fn error(code: &'static str, message: impl Into<String>, span: Span) -> Diagnostic {
    Diagnostic::new(code, message, span)
}

fn canonical_sort(
    cpu: Option<&crate::check::CpuSourceAuthority<'_>>,
    sort: InterfaceSort,
    span: Span,
) -> Result<InterfaceSort, Diagnostic> {
    if let InterfaceSort::Control(ast::ControlRef(index)) = sort {
        let authority =
            cpu.ok_or_else(|| error("K006", "control sort lacks CPU source authority", span))?;
        let control = authority.program().controls.get(index).ok_or_else(|| {
            error(
                "K006",
                "control reference is outside its source table",
                span,
            )
        })?;
        authority.workers().control_sort(control, span)
    } else {
        Ok(sort)
    }
}

fn cpu_control<'a>(
    authority: &'a crate::check::CpuSourceAuthority<'_>,
    sort: InterfaceSort,
    span: Span,
) -> Result<&'a ast::ControlType, Diagnostic> {
    authority.workers().sorts_equal(sort, sort, span)?;
    let InterfaceSort::Control(ast::ControlRef(index)) = sort else {
        return Err(error("K006", "CPU operation requires a control sort", span));
    };
    authority.program().controls.get(index).ok_or_else(|| {
        error(
            "K006",
            "CPU control reference is outside its source table",
            span,
        )
    })
}

fn cpu_values_equal(
    authority: &crate::check::CpuSourceAuthority<'_>,
    left: &[InterfaceSort],
    right: &[Value],
    span: Span,
) -> Result<bool, Diagnostic> {
    if left.len() != right.len() {
        return Ok(false);
    }
    for (left, right) in left.iter().zip(right) {
        if !authority.workers().sorts_equal(*left, right.ty, span)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn cpu_match_kind(
    authority: &crate::check::CpuSourceAuthority<'_>,
    sort: InterfaceSort,
    span: Span,
) -> Result<ast::CpuMatchKind, Diagnostic> {
    match cpu_control(authority, sort, span)? {
        ast::ControlType::TaskSpawn(_) => Ok(ast::CpuMatchKind::TaskSpawn),
        ast::ControlType::TaskOutcome(_) => Ok(ast::CpuMatchKind::TaskOutcome),
        ast::ControlType::ChannelSend(_) => Ok(ast::CpuMatchKind::ChannelSend),
        ast::ControlType::ChannelReceive(_) => Ok(ast::CpuMatchKind::ChannelReceive),
        _ => Err(error(
            "K006",
            "CPU tag switch requires an intrinsic outcome",
            span,
        )),
    }
}

fn cpu_match_rows(
    authority: &crate::check::CpuSourceAuthority<'_>,
    context: &crate::type_context::TypeContext,
    kind: ast::CpuMatchKind,
    input: InterfaceSort,
    span: Span,
) -> Result<Vec<Vec<InterfaceSort>>, Diagnostic> {
    crate::check::cpu_source_semantics::cpu_match_rows_with_instances(
        authority.program(),
        context,
        authority.workers(),
        kind,
        input,
        span,
    )
}

pub(crate) fn validate_cpu_instruction(
    operation: &CpuInstruction,
    authority: &crate::check::CpuSourceAuthority<'_>,
    context: &crate::type_context::TypeContext,
    span: Span,
) -> Result<(), Diagnostic> {
    use ast::{ControlType, CpuChannelOperation};
    let same = |left, right| authority.workers().sorts_equal(left, right, span);
    let control_sort = |control: ControlType| authority.workers().control_sort(&control, span);
    let transfer_payload = |payload: Type| -> Result<(), Diagnostic> {
        if !context
            .capabilities_of(payload)
            .map_err(|e| error("K006", e.to_string(), span))?
            .transfer
        {
            return Err(error(
                "K006",
                "CPU message data does not prove Transfer",
                span,
            ));
        }
        Ok(())
    };
    let valid = match operation {
        CpuInstruction::ScopeEnter {
            region,
            parent,
            limit,
            ..
        } => *region != 0 && *parent != Some(*region) && limit.ty == InterfaceSort::Data(Type::I64),
        CpuInstruction::ScopeExit { region, .. } => *region != 0,
        CpuInstruction::ScopeDrain { region } => *region != 0,
        CpuInstruction::RegionRetire {
            boundary,
            inventory,
        } => {
            if matches!(
                boundary,
                CpuLexicalBoundary::Scope { region: 0, .. }
                    | CpuLexicalBoundary::Projection { region: 0, .. }
            ) {
                return Err(error(
                    "K006",
                    "CPU retirement has an invalid lexical boundary",
                    span,
                ));
            }
            let mut seen = BTreeSet::new();
            inventory.iter().all(|entry| {
                seen.insert(entry.value.id)
                    && match entry.kind {
                        CpuRetirementKind::Owner => is_owner(context, entry.value.ty),
                        CpuRetirementKind::Loan { mode } => {
                            is_owner(context, entry.value.ty)
                                && matches!(mode, ParameterMode::In | ParameterMode::InOut)
                        }
                        CpuRetirementKind::Control { mode } => {
                            matches!(entry.value.ty, InterfaceSort::Control(_))
                                && mode.is_none_or(|mode| {
                                    matches!(mode, ParameterMode::In | ParameterMode::InOut)
                                })
                        }
                        CpuRetirementKind::Capture => is_owner(context, entry.value.ty),
                    }
            })
        }
        CpuInstruction::CaptureAcquire {
            region,
            mode,
            input,
            output,
            ..
        } => {
            if matches!(mode, ParameterMode::In | ParameterMode::InOut) {
                let caps = context
                    .capabilities_of(data_sort(input.ty, span)?)
                    .map_err(|e| error("K006", e.to_string(), span))?;
                if caps.copy
                    || if *mode == ParameterMode::In {
                        !caps.share
                    } else {
                        !caps.transfer
                    }
                {
                    return Err(error(
                        "K006",
                        "CPU borrowed capture lacks its exact data capability",
                        span,
                    ));
                }
            }
            *region != 0
                && matches!(mode, ParameterMode::In | ParameterMode::InOut)
                && same(input.ty, output.ty)?
        }
        CpuInstruction::CaptureRelease { input, .. } => is_owner(context, input.ty),
        CpuInstruction::CaptureHandoff {
            outcome,
            captures,
            provisional_results,
            results,
        } => {
            let ControlType::TaskOutcome(worker) = cpu_control(authority, outcome.ty, span)? else {
                return Err(error(
                    "K006",
                    "capture handoff requires the actual task outcome",
                    span,
                ));
            };
            let record = authority.workers().record(worker, span)?;
            captures.iter().all(|value| is_owner(context, value.ty))
                && cpu_values_equal(authority, record.outputs(), provisional_results, span)?
                && cpu_values_equal(authority, record.outputs(), results, span)?
        }
        CpuInstruction::Spawn {
            region,
            worker,
            arguments,
            output,
        } => {
            let record = authority.workers().record(worker, span)?;
            crate::check::cpu_source_semantics::checked_worker_with_instances(
                authority.program(),
                context,
                authority.workers(),
                worker,
                span,
            )?;
            *region != 0
                && cpu_values_equal(authority, record.inputs(), arguments, span)?
                && same(
                    output.ty,
                    control_sort(ControlType::TaskSpawn(worker.clone()))?,
                )?
        }
        CpuInstruction::OutcomeUnpack {
            kind,
            alternative,
            input,
            outputs,
        } => {
            let rows = cpu_match_rows(authority, context, *kind, input.ty, span)?;
            let row = rows.get(*alternative).ok_or_else(|| {
                error(
                    "K006",
                    "CPU outcome alternative is outside its exact family",
                    span,
                )
            })?;
            cpu_values_equal(authority, row, outputs, span)?
        }
        CpuInstruction::Join { input, output } => {
            let ControlType::Task(worker) = cpu_control(authority, input.ty, span)? else {
                return Err(error("K006", "CPU join requires a Task control", span));
            };
            same(
                output.ty,
                control_sort(ControlType::TaskOutcome(worker.clone()))?,
            )?
        }
        CpuInstruction::ControlMove { input, output } => {
            cpu_control(authority, input.ty, span)?;
            same(input.ty, output.ty)?
        }
        CpuInstruction::ControlBorrow {
            input,
            output,
            mode,
        } => {
            cpu_control(authority, input.ty, span)?;
            matches!(mode, ParameterMode::In | ParameterMode::InOut) && same(input.ty, output.ty)?
        }
        CpuInstruction::ControlEnd { input, .. } | CpuInstruction::ControlAdopt { input } => {
            cpu_control(authority, input.ty, span)?;
            true
        }
        CpuInstruction::ChannelNew {
            region,
            payload,
            capacity,
            sender,
            receiver,
        } => {
            transfer_payload(*payload)?;
            *region != 0
                && capacity.ty == InterfaceSort::Data(Type::I64)
                && same(sender.ty, control_sort(ControlType::Sender(*payload))?)?
                && same(receiver.ty, control_sort(ControlType::Receiver(*payload))?)?
        }
        CpuInstruction::Channel {
            operation,
            payload,
            endpoint,
            message,
            outputs,
        } => {
            use CpuChannelOperation::*;
            transfer_payload(*payload)?;
            let expected_endpoint =
                if matches!(operation, Send | TrySend | SenderFork | SenderClose) {
                    ControlType::Sender(*payload)
                } else {
                    ControlType::Receiver(*payload)
                };
            let expected_output = match operation {
                Send | TrySend => Some(control_sort(ControlType::ChannelSend(*payload))?),
                Receive | TryReceive => Some(control_sort(ControlType::ChannelReceive(*payload))?),
                SenderFork => Some(control_sort(ControlType::Sender(*payload))?),
                SenderClose | ReceiverClose => None,
            };
            same(endpoint.ty, control_sort(expected_endpoint)?)?
                && match (operation, message) {
                    (Send | TrySend, Some(value)) => value.ty == InterfaceSort::Data(*payload),
                    (Send | TrySend, None) => false,
                    (_, None) => true,
                    (_, Some(_)) => false,
                }
                && match (expected_output, outputs.as_slice()) {
                    (None, []) => true,
                    (Some(expected), [output]) => same(expected, output.ty)?,
                    _ => false,
                }
        }
        CpuInstruction::Cancel { region } => region.is_none_or(|region| region != 0),
        CpuInstruction::Cancelled { output } => output.ty == InterfaceSort::Data(Type::Bool),
        CpuInstruction::WaitCancelled => true,
        CpuInstruction::FuelOnly => true,
        CpuInstruction::Trap => true,
        CpuInstruction::ErrorPropagate { input } => {
            same(input.ty, control_sort(ControlType::TaskError)?)?
        }
        CpuInstruction::OutcomeBoundary {
            outcome,
            inout_roots,
        } => {
            matches!(
                cpu_control(authority, outcome.ty, span)?,
                ControlType::TaskOutcome(_)
            ) && inout_roots.iter().all(|value| is_owner(context, value.ty))
        }
        CpuInstruction::Atomic {
            operation,
            scalar,
            scope,
            order,
            failure_order,
            arguments,
            outputs,
        } => {
            use ast::CpuAtomicOperation::*;
            let count = match operation {
                New | Load | FetchNeg | FetchNot => 1,
                CompareExchange | CompareExchangeWeak => 3,
                _ => 2,
            };
            if arguments.len() != count {
                return Err(error("K006", "CPU atomic operand arity mismatch", span));
            }
            let mut row = arguments.iter().map(|value| value.ty).collect();
            crate::check::cpu_source_semantics::cpu_operation_stack_with_instances(
                authority.program(),
                context,
                authority.workers(),
                &ast::CpuOperation::Atomic {
                    operation: *operation,
                    scalar: ast::TypeExpr::Ground(*scalar),
                    scope: *scope,
                    order: *order,
                    failure_order: *failure_order,
                },
                &mut row,
                span,
            )?;
            cpu_values_equal(authority, &row, outputs, span)?
        }
    };
    if valid {
        Ok(())
    } else {
        Err(error(
            "K006",
            "CPU KIR operation differs from its exact source interface",
            span,
        ))
    }
}
fn budget(steps: &mut usize, limit: &VerificationLimits) -> Result<(), Diagnostic> {
    if *steps >= limit.max_steps {
        return Err(error(
            "K900",
            "KIR verification step budget exhausted",
            Span::default(),
        ));
    }
    *steps += 1;
    Ok(())
}

fn verify_cpu_fuel_flow(
    function: &Function,
    steps: &mut usize,
    limits: &VerificationLimits,
) -> Result<(), Diagnostic> {
    let fuel = |block: &BasicBlock| {
        matches!(
            &block.terminator,
            Terminator::CpuInvoke {
                operation: Instruction {
                    kind: InstructionKind::Cpu(CpuInstruction::FuelOnly),
                    ..
                },
                ..
            }
        )
    };
    if !fuel(&function.blocks[function.entry.0]) {
        return Err(error(
            "K006",
            "CPU function entry lacks its fixed positive fuel checkpoint",
            Span::default(),
        ));
    }
    // Removing positive-work checkpoints must leave an acyclic graph.
    // This also covers loops whose condition only reuses an existing SSA value.
    let mut incoming = vec![0usize; function.blocks.len()];
    let mut remaining = 0usize;
    for block in &function.blocks {
        budget(steps, limits)?;
        if fuel(block) {
            continue;
        }
        remaining += 1;
        for edge in block.terminator.edges() {
            budget(steps, limits)?;
            if !fuel(&function.blocks[edge.target.0]) {
                incoming[edge.target.0] += 1;
            }
        }
    }
    let mut pending: Vec<_> = function
        .blocks
        .iter()
        .filter(|block| !fuel(block) && incoming[block.id.0] == 0)
        .map(|block| block.id)
        .collect();
    while let Some(id) = pending.pop() {
        budget(steps, limits)?;
        remaining -= 1;
        for edge in function.blocks[id.0].terminator.edges() {
            budget(steps, limits)?;
            if fuel(&function.blocks[edge.target.0]) {
                continue;
            }
            incoming[edge.target.0] -= 1;
            if incoming[edge.target.0] == 0 {
                pending.push(edge.target);
            }
        }
    }
    if remaining != 0 {
        return Err(error(
            "K006",
            "CPU control-flow cycle bypasses positive fuel",
            Span::default(),
        ));
    }
    Ok(())
}

fn verify_cpu_failure_flow(
    function: &Function,
    idom: &[Option<BlockId>],
    steps: &mut usize,
    limits: &VerificationLimits,
) -> Result<(), Diagnostic> {
    // Success definitions and latched failures inhabit disjoint CFG phases.
    let mut reached = vec![0u8; function.blocks.len()];
    let mut pending = vec![(function.entry, 1u8)];
    while let Some((id, phase)) = pending.pop() {
        budget(steps, limits)?;
        if reached[id.0] & phase != 0 {
            continue;
        }
        reached[id.0] |= phase;
        let block = &function.blocks[id.0];
        if phase != 1 {
            for instruction in block.semantic_instructions() {
                budget(steps, limits)?;
                let cleanup = matches!(
                    &instruction.kind,
                    InstructionKind::OwnerDrop {
                        conditional: true,
                        ..
                    } | InstructionKind::BufferDrop {
                        conditional: true,
                        ..
                    } | InstructionKind::ViewEnd {
                        conditional: true,
                        ..
                    } | InstructionKind::FieldProjectEnd { .. }
                        | InstructionKind::OctetProjectEnd { .. }
                        | InstructionKind::Cpu(
                            CpuInstruction::CaptureRelease {
                                conditional: true,
                                ..
                            } | CpuInstruction::ScopeDrain { .. }
                                | CpuInstruction::ControlAdopt { .. }
                                | CpuInstruction::RegionRetire { .. }
                                | CpuInstruction::ControlEnd {
                                    conditional: true,
                                    ..
                                }
                        )
                ) || matches!(&instruction.kind,
                        InstructionKind::Cpu(CpuInstruction::ScopeExit { escaping, .. }) if escaping.is_empty());
                if !cleanup {
                    return Err(error(
                        "K006",
                        "CPU failure path performs a non-cleanup operation",
                        instruction.span,
                    ));
                }
            }
        }
        match &block.terminator {
            Terminator::CpuInvoke {
                operation,
                normal,
                failed,
                cancelled,
                domain,
                ..
            } => {
                if let Some(normal) = normal {
                    pending.push((normal.target, phase));
                }
                let drain = matches!(
                    operation.kind,
                    InstructionKind::Cpu(CpuInstruction::ScopeDrain { .. })
                );
                let fuel = matches!(
                    operation.kind,
                    InstructionKind::Cpu(CpuInstruction::FuelOnly)
                );
                pending.push((
                    failed.target,
                    if !fuel && (phase == 1 || (drain && phase != 4)) {
                        2
                    } else {
                        4
                    },
                ));
                if let Some(cancelled) = cancelled {
                    if phase != 1 {
                        return Err(error(
                            "K006",
                            "mandatory CPU cleanup cannot stop for cancellation",
                            Span::default(),
                        ));
                    }
                    pending.push((cancelled.target, 8));
                }
                pending.push((domain.target, 4));
            }
            Terminator::CpuFailure { boundary, kind, .. } => {
                if phase == 1
                    || (*kind == CpuFailureKind::Ordinary && phase != 2)
                    || (*kind == CpuFailureKind::Cancelled && phase != 8)
                    || (phase == 4 && *kind != CpuFailureKind::Domain)
                {
                    return Err(error(
                        "K006",
                        "CPU failure continuation loses its pending failure phase",
                        Span::default(),
                    ));
                }
                let mut cursor = id;
                while cursor != *boundary && cursor != function.entry {
                    budget(steps, limits)?;
                    cursor = idom[cursor.0].ok_or_else(|| {
                        error(
                            "K006",
                            "CPU failure has no invocation dominator",
                            Span::default(),
                        )
                    })?;
                }
                if cursor != *boundary {
                    return Err(error(
                        "K006",
                        "CPU failure boundary does not dominate cleanup",
                        Span::default(),
                    ));
                }
            }
            Terminator::Return(_) | Terminator::Trap { .. } if phase != 1 => {
                return Err(error(
                    "K006",
                    "CPU failure path resumes ordinary publication",
                    Span::default(),
                ));
            }
            _ => {
                for edge in block.terminator.edges() {
                    pending.push((edge.target, phase));
                }
            }
        }
    }
    Ok(())
}

pub fn verify(
    program: Program,
    limits: &VerificationLimits,
) -> Result<VerifiedProgram, Diagnostic> {
    if program.profile.is_shared() || program.profile.is_cpu() {
        return Err(error(
            "K006",
            "shared source profile requires original-source executable authority",
            Span::default(),
        ));
    }
    if !program.profile.is_text_bytes()
        && program.types.types.iter().any(|definition| {
            matches!(
                definition,
                crate::type_context::TypeDefinition::OwnedText
                    | crate::type_context::TypeDefinition::OwnedBytes
            )
        })
    {
        return Err(error(
            "K006",
            "Text/Bytes descriptors require the text-bytes experiment",
            Span::default(),
        ));
    }
    verify_inner(program, limits, None, None, None, None).map(|(program, _)| program)
}

fn verify_inner(
    program: Program,
    limits: &VerificationLimits,
    checkpoints: Option<(
        &crate::resources::CheckpointRequests,
        &mut crate::ownership::CursorBudget,
    )>,
    shared: Option<&crate::shared_source_types::SharedAffineAuthority<'_>>,
    cpu: Option<&crate::check::CpuSourceAuthority<'_>>,
    cpu_registry: Option<&Arc<CpuSemanticRegistry>>,
) -> Result<(VerifiedProgram, crate::resources::ResourceCheckpoints), Diagnostic> {
    if program.profile.is_cpu() != cpu.is_some() {
        return Err(error(
            "K006",
            "CPU KIR requires private original-source authority",
            Span::default(),
        ));
    }
    if cpu.is_some() != cpu_registry.is_some() {
        return Err(error(
            "K006",
            "CPU KIR requires its sealed original semantic registry",
            Span::default(),
        ));
    }
    if let Some(authority) = cpu {
        authority
            .workers()
            .validate_tables(&program.types, &program.controls, Span::default())?;
    } else if !program.controls.is_empty() {
        return Err(error(
            "K006",
            "control descriptors require CPU source authority",
            Span::default(),
        ));
    }
    // Descriptor graphs, including unused entries, are checked before any raw type use.
    let context_limits = crate::type_context::TypeContextLimits {
        max_types: limits.max_values.min(4096),
        max_edges: limits.max_values.min(65_536),
        max_metadata_bytes: limits.max_metadata_bytes.min(1_048_576),
        max_work: limits.max_steps.min(1_000_000),
    };
    let type_context = crate::type_context::TypeContext::validate(&program.types, &context_limits)
        .map_err(|e| {
            let code = if matches!(
                e,
                crate::type_context::TypeContextError::BudgetExceeded { .. }
                    | crate::type_context::TypeContextError::InvalidLimits
            ) {
                "K900"
            } else {
                "K006"
            };
            error(
                code,
                format!("invalid KIR type table: {e}"),
                Span::default(),
            )
        })?;
    let type_context = if let Some(authority) = shared {
        if !authority.context().matches_raw_table(&program.types) {
            return Err(error(
                "K006",
                "KIR table differs from authenticated source types",
                Span::default(),
            ));
        }
        authority.context().clone()
    } else {
        type_context
    };
    if cpu.is_none()
        && program.types.types.iter().any(|definition| {
            matches!(
                definition,
                crate::type_context::TypeDefinition::ProcessAtomic { .. }
                    | crate::type_context::TypeDefinition::ThreadAtomic { .. }
            )
        })
    {
        return Err(error(
            "K006",
            "numeric atomic descriptors have no executable KIR representation, including unused entries",
            Span::default(),
        ));
    }
    let validate_type = |sort: InterfaceSort, span| {
        if let InterfaceSort::Control(_) = sort {
            let authority =
                cpu.ok_or_else(|| error("K006", "control sort lacks CPU source authority", span))?;
            cpu_control(authority, sort, span)?;
            return Ok(());
        }
        let ty = data_sort(sort, span)?;
        if let Some(authority) = shared {
            if matches!(ty, Type::Defined(_)) {
                authority.validate_type(ty)?;
            } else {
                crate::check::data_type_id_of(&type_context, ty)
                    .map_err(|e| error("K006", e.to_string(), span))?;
            }
            Ok(())
        } else {
            validate_ground_type(ty, &type_context, program.profile, span)
        }
    };
    if shared.is_none() && type_context.has_shared_descriptors() {
        return Err(error(
            "K006",
            "shared/weak and intrinsic outcome descriptors are unsupported in executable KIR, including unused entries",
            Span::default(),
        ));
    }
    if shared.is_none()
        && !program.profile.is_active_variants()
        && program.types.types.iter().any(|definition| {
            matches!(
                definition,
                crate::type_context::TypeDefinition::TaggedUnion { .. }
            )
        })
    {
        return Err(error(
            "K006",
            "tagged union descriptors require active-variants-experiment-0, including unused entries",
            Span::default(),
        ));
    }
    if program.functions.len() > limits.max_functions {
        return Err(error(
            "K900",
            "KIR function budget exhausted",
            Span::default(),
        ));
    }
    let mut signatures = BTreeMap::new();
    let mut metadata_bytes = 0usize;
    let mut signature_work = 0usize;
    for (function_index, f) in program.functions.iter().enumerate() {
        if !crate::parser::valid_identifier(&f.name) {
            return Err(error(
                "K001",
                "invalid KIR function identifier",
                Span::default(),
            ));
        }
        if f.inputs.len().saturating_add(f.outputs.len()) > limits.max_values {
            return Err(error(
                "K900",
                "KIR signature budget exhausted",
                Span::default(),
            ));
        }
        signature_work = signature_work
            .checked_add(f.inputs.len())
            .and_then(|n| n.checked_add(f.outputs.len()))
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| error("K900", "signature work overflow", Span::default()))?;
        if signature_work > limits.max_steps {
            return Err(error(
                "K900",
                "signature work budget exceeded",
                Span::default(),
            ));
        }
        metadata_bytes = metadata_bytes
            .checked_add(
                f.outputs
                    .len()
                    .saturating_mul(std::mem::size_of::<Option<ast::ResultLoan>>()),
            )
            .ok_or_else(|| error("K900", "result category metadata overflow", Span::default()))?;
        for ty in f.inputs.iter().chain(&f.outputs) {
            validate_type(*ty, Span::default())?;
        }
        if f.input_modes.len() != f.inputs.len()
            || f.inputs.iter().zip(&f.input_modes).any(|(ty, mode)| {
                !crate::check::parameter_mode_compatible(
                    crate::check::data_capabilities_of(&type_context, *ty)
                        .is_ok_and(|caps| caps.copy),
                    *mode,
                    shared.is_some() && (program.profile.is_shared() || cpu.is_some()),
                )
            })
        {
            return Err(error(
                "K006",
                "KIR input modes do not match scalar/buffer types",
                Span::default(),
            ));
        }
        if f.result_loans.len() != f.outputs.len() {
            return Err(error(
                "RL021",
                "KIR result category inventory is incomplete",
                Span::default(),
            ));
        }
        for (result_index, (output, relation)) in f.outputs.iter().zip(&f.result_loans).enumerate()
        {
            let Some(relation) = relation else { continue };
            signature_work = signature_work
                .checked_add(relation.path.len())
                .ok_or_else(|| error("K900", "relationship work overflow", Span::default()))?;
            if signature_work > limits.max_steps {
                return Err(error(
                    "K900",
                    "relationship work budget exceeded",
                    Span::default(),
                ));
            }
            if !program.profile.is_returned_loans() && cpu.is_none() {
                return Err(error(
                    "RL028",
                    "returned loans require their explicit language profile",
                    Span::default(),
                ));
            }
            if program
                .source_interfaces
                .get(&f.name)
                .is_some_and(|interface| {
                    interface.signature_origin == ast::SignatureOrigin::Inferred
                })
            {
                return Err(error(
                    "RL001",
                    "inferred signatures cannot acquire borrowed result relationships",
                    Span::default(),
                ));
            }
            metadata_bytes = metadata_bytes
                .checked_add(
                    relation
                        .path
                        .len()
                        .checked_mul(std::mem::size_of::<ast::LoanPathStep>())
                        .ok_or_else(|| {
                            error("K900", "returned path metadata overflow", Span::default())
                        })?,
                )
                .ok_or_else(|| {
                    error(
                        "K900",
                        "returned relationship metadata overflow",
                        Span::default(),
                    )
                })?;
            if relation.path.len() > 256 || metadata_bytes > limits.max_metadata_bytes {
                return Err(error(
                    "K900",
                    "returned relationship budget exceeded",
                    Span::default(),
                ));
            }
            let input = f.inputs.get(relation.input).ok_or_else(|| {
                error(
                    "RL003",
                    "returned relationship input ordinal is invalid",
                    Span::default(),
                )
            })?;
            let mode = f.input_modes[relation.input];
            if !matches!(mode, ParameterMode::In | ParameterMode::InOut)
                || !matches!(relation.mode, ParameterMode::In | ParameterMode::InOut)
                || (relation.mode == ParameterMode::InOut && mode != ParameterMode::InOut)
            {
                return Err(error(
                    "RL004",
                    "returned relationship exceeds its input permission or storage category",
                    Span::default(),
                ));
            }
            if matches!(input, InterfaceSort::Control(_))
                || matches!(output, InterfaceSort::Control(_))
            {
                let authority = cpu.ok_or_else(|| {
                    error(
                        "RL004",
                        "control result loans require original CPU source authority",
                        Span::default(),
                    )
                })?;
                if !matches!(
                    (input, output),
                    (InterfaceSort::Control(_), InterfaceSort::Control(_))
                ) || !relation.path.is_empty()
                    || !authority
                        .workers()
                        .sorts_equal(*input, *output, Span::default())?
                {
                    return Err(error(
                        "RL004",
                        "control result loan must preserve its whole exact input sort",
                        Span::default(),
                    ));
                }
                let original = authority
                    .program()
                    .functions
                    .get(function_index)
                    .ok_or_else(|| {
                        error(
                            "RL004",
                            "control result loan lost its original function",
                            Span::default(),
                        )
                    })?;
                if original.name != f.name
                    || original
                        .result_loans
                        .get(result_index)
                        .and_then(Option::as_ref)
                        != Some(relation)
                    || original.input_modes.get(relation.input) != Some(&mode)
                {
                    return Err(error(
                        "RL004",
                        "control result loan differs from its original output ordinal and permission",
                        Span::default(),
                    ));
                }
                let expected_input = original.inputs.get(relation.input).ok_or_else(|| {
                    error(
                        "RL003",
                        "original control input ordinal is invalid",
                        Span::default(),
                    )
                })?;
                let expected_output = original.outputs.get(result_index).ok_or_else(|| {
                    error(
                        "RL003",
                        "original control output ordinal is invalid",
                        Span::default(),
                    )
                })?;
                if !authority
                    .workers()
                    .sorts_equal(*expected_input, *input, Span::default())?
                    || !authority.workers().sorts_equal(
                        *expected_output,
                        *output,
                        Span::default(),
                    )?
                {
                    return Err(error(
                        "RL004",
                        "control result loan changes its original exact interface",
                        Span::default(),
                    ));
                }
                continue;
            }
            if !is_owner(&type_context, *input) || !is_owner(&type_context, *output) {
                return Err(error(
                    "RL004",
                    "returned data relationship requires affine data storage",
                    Span::default(),
                ));
            }
            if let Some(authority) = shared {
                let projection = authority
                    .authenticate_result_projection(
                        function_index,
                        result_index,
                        data_sort(*input, Span::default())?,
                        &relation.path,
                    )
                    .map_err(|diagnostic| {
                        if matches!(diagnostic.code, "K900" | "ST900" | "DT900") {
                            diagnostic
                        } else {
                            error("RL005", diagnostic.message, Span::default())
                        }
                    })?;
                if InterfaceSort::Data(projection.target().ground_type()) != *output
                    || (projection.crosses_payload() && relation.mode != ParameterMode::In)
                    || (matches!(
                        crate::check::data_definition_of(&type_context, *output),
                        Ok(crate::type_context::TypeDefinition::OwnedText
                            | crate::type_context::TypeDefinition::OwnedBytes)
                    ) && relation.mode != ParameterMode::In)
                {
                    return Err(error(
                        "RL004",
                        "returned source projection differs from result type or immutable permission",
                        Span::default(),
                    ));
                }
                continue;
            }
            let mut projected = data_sort(*input, Span::default())?;
            for step in &relation.path {
                let ast::LoanPathStep::RecordField(field) = step else {
                    return Err(error(
                        "RL005",
                        "shared payload returned paths are unsupported",
                        Span::default(),
                    ));
                };
                let crate::type_context::TypeDefinition::Record { fields, .. } =
                    crate::check::data_definition_of(&type_context, projected)
                        .map_err(|e| error("RL005", e.to_string(), Span::default()))?
                else {
                    return Err(error(
                        "RL005",
                        "returned path crosses unsupported indirection",
                        Span::default(),
                    ));
                };
                projected = type_context
                    .ground_type(
                        fields
                            .get(*field)
                            .ok_or_else(|| {
                                error("RL005", "returned field index is invalid", Span::default())
                            })?
                            .ty,
                    )
                    .map_err(|e| error("RL005", e.to_string(), Span::default()))?;
            }
            if InterfaceSort::Data(projected) != *output {
                return Err(error(
                    "RL004",
                    "returned relationship projected type differs from result",
                    Span::default(),
                ));
            }
            if matches!(
                type_context.definition_of(projected),
                Ok(crate::type_context::TypeDefinition::OwnedText
                    | crate::type_context::TypeDefinition::OwnedBytes)
            ) && relation.mode != ParameterMode::In
            {
                return Err(error(
                    "RL004",
                    "Text/Bytes returned views are immutable",
                    Span::default(),
                ));
            }
        }
        metadata_bytes = metadata_bytes.saturating_add(f.name.len());
        for names in f.source_names.values() {
            for name in names {
                if !crate::parser::valid_identifier(name) {
                    return Err(error(
                        "K007",
                        "invalid source identifier metadata",
                        Span::default(),
                    ));
                }
                metadata_bytes = metadata_bytes.saturating_add(name.len().saturating_add(1));
            }
        }
        if metadata_bytes > limits.max_metadata_bytes {
            return Err(error(
                "K900",
                "KIR metadata budget exhausted",
                Span::default(),
            ));
        }
        if signatures.insert(f.name.as_str(), f).is_some() {
            return Err(error("K001", "duplicate KIR function", Span::default()));
        }
    }
    let mut steps = signature_work;
    let mut total_values = 0;
    let mut total_blocks = 0;
    for f in &program.functions {
        budget(&mut steps, limits)?;
        total_blocks += f.blocks.len();
        if total_blocks > limits.max_blocks {
            return Err(error("K900", "KIR block budget exhausted", Span::default()));
        }
        if f.blocks.is_empty()
            || f.entry.0 >= f.blocks.len()
            || f.blocks.iter().enumerate().any(|(i, b)| b.id.0 != i)
        {
            return Err(error(
                "K001",
                "KIR block identity/entry mismatch",
                Span::default(),
            ));
        }
        if f.blocks[f.entry.0]
            .parameters
            .iter()
            .map(|v| v.ty)
            .collect::<Vec<_>>()
            != f.inputs
        {
            return Err(error("K004", "entry signature mismatch", Span::default()));
        }
        let mut definitions = BTreeMap::new();
        let mut predecessors = vec![Vec::new(); f.blocks.len()];
        for b in &f.blocks {
            if matches!(
                b.terminator,
                Terminator::CpuInvoke { .. } | Terminator::CpuFailure { .. }
            ) && cpu.is_none()
            {
                return Err(error(
                    "K006",
                    "CPU control flow requires original CPU source authority",
                    Span::default(),
                ));
            }
            if let Terminator::CpuInvoke {
                operation,
                normal,
                cancelled,
                ..
            } = &b.terminator
            {
                let terminal = matches!(
                    operation.kind,
                    InstructionKind::Cpu(
                        CpuInstruction::Trap | CpuInstruction::ErrorPropagate { .. }
                    )
                );
                if normal.is_none() != terminal
                    || (terminal && !operation.kind.outputs().is_empty())
                {
                    return Err(error(
                        "K006",
                        "CPU invocation has an invalid success continuation",
                        operation.span,
                    ));
                }
                if cancelled.is_some()
                    && !matches!(
                        operation.kind,
                        InstructionKind::Call { .. }
                            | InstructionKind::Print { .. }
                            | InstructionKind::OctetOperation {
                                operation: crate::octets::Operation::TextPrint,
                                ..
                            }
                    )
                {
                    return Err(error(
                        "K006",
                        "operation has no exceptional CPU cancellation checkpoint",
                        operation.span,
                    ));
                }
            }
            if let Terminator::TagSwitch { input, cases } = &b.terminator {
                if !is_owner(&type_context, input.ty)
                    && !(cpu.is_some() && matches!(input.ty, InterfaceSort::Control(_)))
                {
                    return Err(error(
                        "K006",
                        "direct resource tag switches currently require an affine union",
                        Span::default(),
                    ));
                }
                let count = if matches!(input.ty, InterfaceSort::Control(_)) {
                    let authority = cpu.ok_or_else(|| {
                        error("K006", "CPU switch lacks source authority", Span::default())
                    })?;
                    let kind = cpu_match_kind(authority, input.ty, Span::default())?;
                    cpu_match_rows(authority, &type_context, kind, input.ty, Span::default())?.len()
                } else {
                    match crate::check::data_definition_of(&type_context, input.ty) {
                        Ok(crate::type_context::TypeDefinition::TaggedUnion {
                            variants, ..
                        }) => variants.len(),
                        Ok(
                            crate::type_context::TypeDefinition::LocalUpgrade { .. }
                            | crate::type_context::TypeDefinition::AtomicUpgrade { .. }
                            | crate::type_context::TypeDefinition::LocalUnwrap { .. }
                            | crate::type_context::TypeDefinition::AtomicUnwrap { .. },
                        ) if shared.is_some() => {
                            shared
                                .expect("shared proof")
                                .outcome_shape(data_sort(input.ty, Span::default())?)?;
                            2
                        }
                        _ => {
                            return Err(error(
                                "K006",
                                "tag switch requires a nominal union",
                                Span::default(),
                            ));
                        }
                    }
                };
                if cases.len() > limits.max_values
                    || cases.len() != count
                    || cases
                        .iter()
                        .enumerate()
                        .any(|(tag, (actual, _))| tag != *actual)
                {
                    return Err(error(
                        "K006",
                        "tag switch is not exhaustive and canonical",
                        Span::default(),
                    ));
                }
                let operands = cases
                    .iter()
                    .try_fold(1usize, |n, (_, edge)| n.checked_add(edge.arguments.len()))
                    .ok_or_else(|| error("K900", "tag switch operand overflow", Span::default()))?;
                if operands > limits.max_values {
                    return Err(error(
                        "K900",
                        "tag switch operand budget exceeded",
                        Span::default(),
                    ));
                }
                metadata_bytes = metadata_bytes
                    .checked_add(cases.len() * 32)
                    .ok_or_else(|| {
                        error("K900", "tag switch metadata overflow", Span::default())
                    })?;
                if metadata_bytes > limits.max_metadata_bytes {
                    return Err(error(
                        "K900",
                        "tag switch metadata budget exceeded",
                        Span::default(),
                    ));
                }
            }
            for instruction in b.semantic_instructions() {
                if matches!(
                    instruction.kind,
                    InstructionKind::SharedNew { .. }
                        | InstructionKind::SharedRetain { .. }
                        | InstructionKind::SharedPayloadBorrow { .. }
                        | InstructionKind::SharedDowngrade { .. }
                        | InstructionKind::SharedUpgrade { .. }
                        | InstructionKind::SharedUnwrap { .. }
                        | InstructionKind::WeakEmpty { .. }
                        | InstructionKind::WeakRetain { .. }
                        | InstructionKind::SharedDrop { .. }
                        | InstructionKind::VariantPayloadBorrow { .. }
                ) {
                    if shared.is_none() {
                        return Err(error(
                            "K006",
                            "shared binding primitives require a source-bound affine proof",
                            instruction.span,
                        ));
                    }
                    let values = match instruction.kind {
                        InstructionKind::SharedNew { .. }
                        | InstructionKind::SharedRetain { .. }
                        | InstructionKind::SharedPayloadBorrow { .. }
                        | InstructionKind::SharedDowngrade { .. }
                        | InstructionKind::SharedUpgrade { .. }
                        | InstructionKind::SharedUnwrap { .. }
                        | InstructionKind::VariantPayloadBorrow { .. }
                        | InstructionKind::WeakRetain { .. } => 2usize,
                        _ => 1usize,
                    };
                    metadata_bytes = metadata_bytes
                        .checked_add(values * std::mem::size_of::<Value>())
                        .ok_or_else(|| {
                            error("K900", "shared binding metadata overflow", instruction.span)
                        })?;
                    if metadata_bytes > limits.max_metadata_bytes {
                        return Err(error(
                            "K900",
                            "shared binding metadata budget exceeded",
                            instruction.span,
                        ));
                    }
                }
                if !program.profile.is_returned_loans()
                    && cpu.is_none()
                    && matches!(
                        instruction.kind,
                        InstructionKind::ViewBorrow { .. }
                            | InstructionKind::SharedPayloadBorrow { .. }
                            | InstructionKind::ViewMove { .. }
                            | InstructionKind::ViewEnd { .. }
                            | InstructionKind::ViewAdopt { .. }
                    )
                {
                    return Err(error(
                        "RL028",
                        "retained view instructions require returned-loans profile",
                        instruction.span,
                    ));
                }
                if !program.profile.is_text_views()
                    && cpu.is_none()
                    && matches!(
                        instruction.kind,
                        InstructionKind::OctetProjectBegin { .. }
                            | InstructionKind::OctetProjectEnd { .. }
                    )
                {
                    return Err(error(
                        "TX900",
                        "lexical octet KIR requires its explicit profile",
                        instruction.span,
                    ));
                }
                if let InstructionKind::OctetLiteral { data, .. } = &instruction.kind {
                    steps = steps.checked_add(data.bytes().len()).ok_or_else(|| {
                        error(
                            "K900",
                            "literal verification work overflow",
                            instruction.span,
                        )
                    })?;
                    metadata_bytes =
                        metadata_bytes
                            .checked_add(data.bytes().len())
                            .ok_or_else(|| {
                                error("K900", "literal pool metadata overflow", instruction.span)
                            })?;
                    if steps > limits.max_steps || metadata_bytes > limits.max_metadata_bytes {
                        return Err(error(
                            "K900",
                            "literal pool verification budget exceeded",
                            instruction.span,
                        ));
                    }
                }
                if let InstructionKind::OwnerFieldTake { path, .. }
                | InstructionKind::OwnerFieldInit { path, .. }
                | InstructionKind::OwnerFieldReplace { path, .. } = &instruction.kind
                {
                    if path.len() >= 256 {
                        return Err(error(
                            "K900",
                            "partial record path depth exceeded",
                            instruction.span,
                        ));
                    }
                    steps = steps.checked_add(path.len()).ok_or_else(|| {
                        error("K900", "partial path work overflow", instruction.span)
                    })?;
                    metadata_bytes = metadata_bytes
                        .checked_add(
                            path.len()
                                .checked_mul(std::mem::size_of::<usize>())
                                .ok_or_else(|| {
                                    error(
                                        "K900",
                                        "partial path metadata overflow",
                                        instruction.span,
                                    )
                                })?,
                        )
                        .ok_or_else(|| {
                            error("K900", "partial path metadata overflow", instruction.span)
                        })?;
                    if steps > limits.max_steps || metadata_bytes > limits.max_metadata_bytes {
                        return Err(error(
                            "K900",
                            "partial path verification budget exceeded",
                            instruction.span,
                        ));
                    }
                }
                let (inputs, outputs) = match &instruction.kind {
                    InstructionKind::Cpu(operation) => operation.arity(),
                    InstructionKind::SharedNew { .. }
                    | InstructionKind::SharedRetain { .. }
                    | InstructionKind::SharedPayloadBorrow { .. }
                    | InstructionKind::SharedDowngrade { .. }
                    | InstructionKind::SharedUpgrade { .. }
                    | InstructionKind::SharedUnwrap { .. }
                    | InstructionKind::WeakRetain { .. } => (1, 1),
                    InstructionKind::WeakEmpty { .. } => (0, 1),
                    InstructionKind::SharedDrop { .. } => (1, 0),
                    InstructionKind::RecordConstruct { fields, .. }
                    | InstructionKind::OwnerRecordConstruct { fields, .. } => (fields.len(), 1),
                    InstructionKind::Call {
                        arguments, outputs, ..
                    }
                    | InstructionKind::ForeignCall {
                        arguments, outputs, ..
                    } => (arguments.len(), outputs.len()),
                    _ => (0, 0),
                };
                if inputs.saturating_add(outputs) > limits.max_values {
                    return Err(error(
                        "K900",
                        "KIR instruction value budget exhausted",
                        instruction.span,
                    ));
                }
                if matches!(instruction.kind, InstructionKind::Cpu(_)) {
                    let slots = inputs.checked_add(outputs).ok_or_else(|| {
                        error("K900", "CPU operand inventory overflow", instruction.span)
                    })?;
                    steps = steps.checked_add(slots).ok_or_else(|| {
                        error("K900", "CPU instruction work overflow", instruction.span)
                    })?;
                    metadata_bytes = metadata_bytes
                        .checked_add(slots.checked_mul(std::mem::size_of::<Value>()).ok_or_else(
                            || error("K900", "CPU operand metadata overflow", instruction.span),
                        )?)
                        .ok_or_else(|| error("K900", "CPU metadata overflow", instruction.span))?;
                    if steps > limits.max_steps || metadata_bytes > limits.max_metadata_bytes {
                        return Err(error(
                            "K900",
                            "CPU instruction metadata budget exceeded",
                            instruction.span,
                        ));
                    }
                }
            }
            for (position, value) in b.parameters.iter().map(|v| (0, *v)).chain(
                b.instructions
                    .iter()
                    .enumerate()
                    .flat_map(|(i, op)| op.kind.outputs().into_iter().map(move |v| (i + 1, v))),
            ) {
                budget(&mut steps, limits)?;
                validate_type(value.ty, Span::default())?;
                total_values += 1;
                if total_values > limits.max_values {
                    return Err(error("K900", "KIR value budget exhausted", Span::default()));
                }
                if value.id.0 >= limits.max_values {
                    return Err(error(
                        "K900",
                        "SSA identifier exceeds the value budget",
                        Span::default(),
                    ));
                }
                if definitions
                    .insert(value.id, (value.ty, b.id, position))
                    .is_some()
                {
                    return Err(error(
                        "K002",
                        "duplicate SSA value definition",
                        Span::default(),
                    ));
                }
            }
            for value in b.terminator.operands() {
                validate_type(value.ty, Span::default())?;
            }
            for edge in b.terminator.edges() {
                budget(&mut steps, limits)?;
                if edge.target.0 >= f.blocks.len() {
                    return Err(error("K004", "unknown branch target", Span::default()));
                }
                let target = &f.blocks[edge.target.0];
                let produced = match &b.terminator {
                    Terminator::CpuInvoke {
                        operation,
                        normal: Some(normal),
                        ..
                    } if std::ptr::eq(edge, normal) => operation.kind.outputs(),
                    _ => Vec::new(),
                };
                let forwarded = edge.arguments.len();
                if forwarded.checked_add(produced.len()) != Some(target.parameters.len())
                    || !edge
                        .arguments
                        .iter()
                        .zip(&target.parameters)
                        .all(|(argument, parameter)| argument.ty == parameter.ty)
                    || target.parameters[forwarded..] != produced[..]
                {
                    return Err(error(
                        "K004",
                        "edge argument signature mismatch",
                        Span::default(),
                    ));
                }
                predecessors[edge.target.0].push(b.id);
            }
        }
        if f.source_names
            .keys()
            .any(|id| !definitions.contains_key(id))
        {
            return Err(error(
                "K007",
                "source metadata references an undefined value",
                Span::default(),
            ));
        }
        // Iterative postorder avoids recursive CFG traversal on caller-constructed IR.
        let mut seen = vec![false; f.blocks.len()];
        let mut postorder = Vec::new();
        let mut stack = vec![(f.entry, false)];
        while let Some((id, exit)) = stack.pop() {
            budget(&mut steps, limits)?;
            if exit {
                postorder.push(id);
                continue;
            }
            if seen[id.0] {
                continue;
            }
            seen[id.0] = true;
            stack.push((id, true));
            for edge in f.blocks[id.0].terminator.edges().into_iter().rev() {
                if !seen[edge.target.0] {
                    stack.push((edge.target, false));
                }
            }
        }
        if seen.iter().any(|v| !*v) {
            return Err(error(
                "K001",
                "unreachable KIR block must be removed before verification",
                Span::default(),
            ));
        }
        let order = postorder.into_iter().rev().collect::<Vec<_>>();
        let mut rank = vec![0; order.len()];
        for (i, b) in order.iter().enumerate() {
            rank[b.0] = i;
        }
        // Cooper-style immediate dominators, with deterministic intersection budget.
        let mut idom = vec![None; f.blocks.len()];
        idom[f.entry.0] = Some(f.entry);
        let mut changed = true;
        while changed {
            changed = false;
            for b in order.iter().copied().filter(|b| *b != f.entry) {
                budget(&mut steps, limits)?;
                let mut ready = predecessors[b.0]
                    .iter()
                    .copied()
                    .filter(|p| idom[p.0].is_some());
                let Some(mut candidate) = ready.next() else {
                    continue;
                };
                for mut p in ready {
                    while candidate != p {
                        budget(&mut steps, limits)?;
                        while rank[candidate.0] > rank[p.0] {
                            candidate = idom[candidate.0].ok_or_else(|| {
                                error("K001", "invalid dominator chain", Span::default())
                            })?;
                            budget(&mut steps, limits)?;
                        }
                        while rank[p.0] > rank[candidate.0] {
                            p = idom[p.0].ok_or_else(|| {
                                error("K001", "invalid dominator chain", Span::default())
                            })?;
                            budget(&mut steps, limits)?;
                        }
                    }
                }
                if idom[b.0] != Some(candidate) {
                    idom[b.0] = Some(candidate);
                    changed = true;
                }
            }
        }
        if cpu.is_some() {
            verify_cpu_fuel_flow(f, &mut steps, limits)?;
            verify_cpu_failure_flow(f, &idom, &mut steps, limits)?;
        }
        let check_use = |v: Value,
                         b: BlockId,
                         position: usize,
                         span: Span,
                         steps: &mut usize|
         -> Result<(), Diagnostic> {
            budget(steps, limits)?;
            let Some((defined_ty, owner, at)) = definitions.get(&v.id) else {
                return Err(error(
                    "K003",
                    format!("undefined SSA value {:?}", v.id),
                    span,
                ));
            };
            if *defined_ty != v.ty {
                return Err(error("K003", "SSA value type descriptor mismatch", span));
            }
            if *owner == b {
                if *at > 0 && *at >= position {
                    return Err(error("K005", "SSA use precedes definition", span));
                }
            } else if *owner != f.entry {
                let mut cursor = b;
                while cursor != *owner && cursor != f.entry {
                    budget(steps, limits)?;
                    cursor =
                        idom[cursor.0].ok_or_else(|| error("K001", "missing dominator", span))?;
                }
                if cursor != *owner {
                    return Err(error("K005", "SSA value does not dominate its use", span));
                }
            }
            Ok(())
        };
        let mut variant_tests = BTreeMap::new();
        for block in &f.blocks {
            for instruction in block.semantic_instructions() {
                budget(&mut steps, limits)?;
                if let InstructionKind::VariantTest {
                    output,
                    input,
                    variant,
                } = &instruction.kind
                {
                    metadata_bytes = metadata_bytes.checked_add(96).ok_or_else(|| {
                        error("K900", "variant guard metadata overflow", instruction.span)
                    })?;
                    if metadata_bytes > limits.max_metadata_bytes {
                        return Err(error(
                            "K900",
                            "variant guard metadata budget exceeded",
                            instruction.span,
                        ));
                    }
                    variant_tests.insert(output.id, (*input, *variant));
                }
            }
        }
        for b in &f.blocks {
            for (index, op) in b.semantic_instructions().enumerate() {
                budget(&mut steps, limits)?;
                for value in op.kind.operands() {
                    check_use(value, b.id, index + 1, op.span, &mut steps)?;
                }
                for value in op.kind.operands() {
                    validate_type(value.ty, op.span)?;
                }
                if (shared.is_some() || cpu.is_some())
                    && matches!(op.kind, InstructionKind::ForeignCall { .. })
                {
                    return Err(error(
                        "K006",
                        "operation has no source affine proof",
                        op.span,
                    ));
                }
                validate_instruction(&op.kind, &signatures, &type_context, shared, cpu, op.span)?;
                if let InstructionKind::Cpu(operation) = &op.kind {
                    match operation {
                        CpuInstruction::OutcomeUnpack {
                            input, alternative, ..
                        } => {
                            let mut authenticated = false;
                            for branch in &f.blocks {
                                budget(&mut steps, limits)?;
                                let Terminator::TagSwitch {
                                    input: tested,
                                    cases,
                                } = &branch.terminator
                                else {
                                    continue;
                                };
                                if tested != input {
                                    continue;
                                }
                                let target = cases.iter().find(|(tag, _)| tag == alternative)
                                    .map(|(_, edge)| edge.target)
                                    .ok_or_else(|| error("K006", "CPU unpack alternative is absent from its producer switch", op.span))?;
                                if predecessors[target.0].len() != 1 {
                                    continue;
                                }
                                let mut cursor = b.id;
                                loop {
                                    budget(&mut steps, limits)?;
                                    if cursor == target {
                                        authenticated = true;
                                        break;
                                    }
                                    if cursor == f.entry {
                                        break;
                                    }
                                    cursor = idom[cursor.0].ok_or_else(|| {
                                        error("K001", "CPU alternative lacks a dominator", op.span)
                                    })?;
                                }
                            }
                            if !authenticated {
                                return Err(error(
                                    "K006",
                                    "CPU unpack lacks its exact active producer alternative",
                                    op.span,
                                ));
                            }
                        }
                        CpuInstruction::CaptureHandoff {
                            outcome,
                            provisional_results,
                            ..
                        } => {
                            let previous = index
                                .checked_sub(1)
                                .and_then(|index| b.instructions.get(index));
                            if !matches!(previous.map(|instruction| &instruction.kind),
                                Some(InstructionKind::Cpu(CpuInstruction::OutcomeUnpack {
                                    kind: ast::CpuMatchKind::TaskOutcome, alternative: 0, input, outputs,
                                })) if input == outcome && outputs == provisional_results)
                            {
                                return Err(error(
                                    "K006",
                                    "CPU handoff lacks the complete provisional pack from its actual completed outcome",
                                    op.span,
                                ));
                            }
                        }
                        CpuInstruction::OutcomeBoundary { outcome, .. } => {
                            let joined = predecessors[b.id.0].iter().any(|predecessor| {
                                matches!(&f.blocks[predecessor.0].terminator,
                                    Terminator::CpuInvoke { operation, normal: Some(normal), .. }
                                        if normal.target == b.id && matches!(&operation.kind,
                                            InstructionKind::Cpu(CpuInstruction::Join { output, .. }) if output == outcome))
                            });
                            if !joined {
                                return Err(error(
                                    "K006",
                                    "CPU safe outcome boundary lacks its actual joined result",
                                    op.span,
                                ));
                            }
                        }
                        CpuInstruction::FuelOnly => {
                            if index != b.instructions.len()
                                || !matches!(&b.terminator,
                                    Terminator::CpuInvoke { failed, cancelled: None, domain, .. } if failed == domain)
                            {
                                return Err(error(
                                    "K006",
                                    "fuel-only checkpoint must preserve its exclusive domain exit",
                                    op.span,
                                ));
                            }
                        }
                        CpuInstruction::ErrorPropagate { .. } | CpuInstruction::Trap
                            if (index != b.instructions.len()
                                || !matches!(
                                    &b.terminator,
                                    Terminator::CpuInvoke { normal: None, .. }
                                )) =>
                        {
                            return Err(error(
                                "K006",
                                "CPU error propagation must be terminal",
                                op.span,
                            ));
                        }
                        _ => {}
                    }
                }
                if let InstructionKind::VariantPayload { input, variant, .. }
                | InstructionKind::VariantPayloadBorrow { input, variant, .. } = &op.kind
                {
                    let mut authenticated = false;
                    for branch in &f.blocks {
                        budget(&mut steps, limits)?;
                        if let Terminator::TagSwitch {
                            input: tested,
                            cases,
                        } = &branch.terminator
                        {
                            if tested == input {
                                let target = cases
                                    .iter()
                                    .find(|(tag, _)| tag == variant)
                                    .map(|(_, edge)| edge.target)
                                    .ok_or_else(|| {
                                        error(
                                            "K006",
                                            "payload variant is omitted from switch",
                                            op.span,
                                        )
                                    })?;
                                if predecessors[target.0].len() == 1 {
                                    let mut cursor = b.id;
                                    loop {
                                        budget(&mut steps, limits)?;
                                        if cursor == target {
                                            authenticated = true;
                                            break;
                                        }
                                        if cursor == f.entry {
                                            break;
                                        }
                                        cursor = idom[cursor.0].ok_or_else(|| {
                                            error("K001", "missing tag switch dominator", op.span)
                                        })?;
                                    }
                                }
                            }
                            if authenticated {
                                break;
                            }
                            continue;
                        }
                        let Terminator::Branch {
                            condition,
                            then_edge,
                            ..
                        } = &branch.terminator
                        else {
                            continue;
                        };
                        if variant_tests.get(&condition.id) != Some(&(*input, *variant))
                            || predecessors[then_edge.target.0].len() != 1
                        {
                            continue;
                        }
                        let mut cursor = b.id;
                        loop {
                            budget(&mut steps, limits)?;
                            if cursor == then_edge.target {
                                authenticated = true;
                                break;
                            }
                            if cursor == f.entry {
                                break;
                            }
                            cursor = idom[cursor.0].ok_or_else(|| {
                                error("K001", "missing variant dominator", op.span)
                            })?;
                        }
                        if authenticated {
                            break;
                        }
                    }
                    if !authenticated {
                        return Err(error(
                            "K006",
                            "payload extraction has no dominating authenticated active-tag branch",
                            op.span,
                        ));
                    }
                }
            }
            for value in b.terminator.operands() {
                check_use(
                    value,
                    b.id,
                    b.instructions.len() + 1,
                    Span::default(),
                    &mut steps,
                )?;
            }
            match &b.terminator {
                Terminator::Trap { span }
                    if program.profile == crate::check::LanguageProfile::Legacy =>
                {
                    return Err(error(
                        "K001",
                        "trap requires an experimental language profile",
                        *span,
                    ));
                }
                Terminator::Trap { span } if span.start > span.end => {
                    return Err(error("K001", "invalid trap source span", *span));
                }
                Terminator::Branch { condition, .. }
                    if condition.ty != InterfaceSort::Data(Type::Bool) =>
                {
                    return Err(error(
                        "K004",
                        "branch condition is not bool",
                        Span::default(),
                    ));
                }
                Terminator::Return(v)
                    if v.iter().map(|v| v.ty).collect::<Vec<_>>() != f.outputs =>
                {
                    return Err(error("K004", "return signature mismatch", Span::default()));
                }
                Terminator::CpuFailure { boundary, .. }
                    if !matches!(
                        f.blocks.get(boundary.0).map(|block| &block.terminator),
                        Some(Terminator::CpuInvoke { .. })
                    ) =>
                {
                    return Err(error(
                        "K006",
                        "CPU failure lacks its actual invocation boundary",
                        Span::default(),
                    ));
                }
                _ => {}
            }
        }
    }
    collect_foreign_prototypes(&program)?;
    if !program.profile.is_experimental() {
        if !program.source_interfaces.is_empty() {
            return Err(error(
                "K001",
                "legacy KIR cannot carry experimental source interfaces",
                Span::default(),
            ));
        }
    } else {
        if program.source_interfaces.len() != program.functions.len()
            || program
                .functions
                .iter()
                .any(|f| !program.source_interfaces.contains_key(&f.name))
        {
            return Err(error(
                "K001",
                "experimental KIR requires complete source-interface provenance",
                Span::default(),
            ));
        }
        for (name, interface) in &program.source_interfaces {
            budget(&mut steps, limits)?;
            // Logical interface storage: owned key plus bounded origin,
            // optional six-bit effects and export-policy fields.
            metadata_bytes = metadata_bytes.saturating_add(name.len().saturating_add(8));
            if metadata_bytes > limits.max_metadata_bytes {
                return Err(error(
                    "K900",
                    "KIR source-interface metadata budget exhausted",
                    Span::default(),
                ));
            }
            if interface.signature_origin == ast::SignatureOrigin::Specialized
                && (!matches!(
                    program.profile,
                    crate::check::LanguageProfile::AnnotatedGenericsExperiment0
                        | crate::check::LanguageProfile::DataTypesExperiment0
                        | crate::check::LanguageProfile::ActiveVariantsExperiment0
                        | crate::check::LanguageProfile::TextVariantsExperiment0
                        | crate::check::LanguageProfile::TextBytesExperiment0
                        | crate::check::LanguageProfile::TextViewsExperiment0
                        | crate::check::LanguageProfile::TextViewsVariantsExperiment0
                        | crate::check::LanguageProfile::ReturnedLoansExperiment0
                        | crate::check::LanguageProfile::SharedOwnershipExperiment0
                        | crate::check::LanguageProfile::CpuConcurrencyExperiment0
                ) || interface.declared_effects.is_none()
                    || interface.export_allowed)
            {
                return Err(error(
                    "K001",
                    "specialized KIR requires the generic profile, a declared effect bound and a private export mask",
                    Span::default(),
                ));
            }
        }
        let declared = program
            .source_interfaces
            .iter()
            .filter_map(|(name, i)| i.declared_effects.map(|effects| (name.clone(), effects)))
            .collect();
        let effect_limits = crate::effects::EffectLimits {
            max_functions: limits.max_functions.min(4096),
            max_steps: limits.max_steps.min(100_000_000),
            ..Default::default()
        };
        // The separate affine certificate proves neither effects nor executable
        // source interfaces. Keep the public effect-analysis gate unchanged.
        if let Some(authority) = cpu {
            crate::effects::analyze_cpu_kir(
                &program,
                &declared,
                &effect_limits,
                authority.workers(),
            )?;
        } else if shared.is_none() {
            crate::effects::analyze_kir(&program, &declared, &effect_limits)?;
        }
    }
    // Raw verification creates fresh context identity; tables supply no source authority.
    let (resources, checkpoints) = if let Some(authority) = cpu {
        crate::resources::verify_cpu_affine_kir_with_checkpoints(
            &program,
            &signatures,
            authority,
            shared.ok_or_else(|| {
                error(
                    "K006",
                    "CPU resources require their authenticated data authority",
                    Span::default(),
                )
            })?,
            limits,
            checkpoints,
            cpu_registry.map(Arc::as_ref),
        )?
    } else if let Some(authority) = shared {
        crate::resources::verify_shared_affine_kir_with_checkpoints(
            &program,
            &signatures,
            authority,
            limits,
            checkpoints,
        )?
    } else if let Some((requests, budget)) = checkpoints {
        crate::resources::verify_kir_with_checkpoints(
            &program,
            &signatures,
            &type_context,
            limits,
            requests,
            budget,
        )?
    } else {
        (
            crate::resources::verify_kir(&program, &signatures, &type_context, limits)?,
            BTreeMap::new(),
        )
    };
    Ok((
        VerifiedProgram {
            program,
            resources,
            type_context,
            source_invocation: None,
            source_join_masks: BTreeMap::new(),
            cpu_source: cpu.map(crate::check::CpuSourceAuthority::retain),
            cpu_original_source: None,
            cpu_semantics: cpu_registry.cloned(),
            cpu_omitted_evidence: None,
        },
        checkpoints,
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignPrototype {
    pub inputs: Vec<Type>,
    pub outputs: Vec<Type>,
}
fn collect_foreign_prototypes(
    program: &Program,
) -> Result<BTreeMap<String, ForeignPrototype>, Diagnostic> {
    let internal: BTreeSet<_> = program
        .functions
        .iter()
        .flat_map(|f| [crate::native::symbol(&f.name), format!("@{}", f.name)])
        .collect();
    let mut imports = BTreeMap::new();
    for instruction in program
        .functions
        .iter()
        .flat_map(|f| &f.blocks)
        .flat_map(|b| b.semantic_instructions())
    {
        if let InstructionKind::ForeignCall {
            callee,
            arguments,
            outputs,
        } = &instruction.kind
        {
            let signature = ForeignPrototype {
                inputs: arguments
                    .iter()
                    .map(|v| data_sort(v.ty, instruction.span))
                    .collect::<Result<_, _>>()?,
                outputs: outputs
                    .iter()
                    .map(|v| data_sort(v.ty, instruction.span))
                    .collect::<Result<_, _>>()?,
            };
            crate::c_abi::validate_foreign_interface(
                callee,
                &arguments.iter().map(|value| value.ty).collect::<Vec<_>>(),
                &outputs.iter().map(|value| value.ty).collect::<Vec<_>>(),
            )?;
            if internal.contains(&format!("@{callee}")) {
                return Err(error(
                    "F003",
                    "C import collides with a Khan implementation",
                    instruction.span,
                ));
            }
            if let Some(previous) = imports.insert(callee.clone(), signature.clone())
                && previous != signature
            {
                return Err(error(
                    "F003",
                    "conflicting C import prototypes",
                    instruction.span,
                ));
            }
            if imports.len() > 128 {
                return Err(error(
                    "F003",
                    "C import count budget exceeded",
                    instruction.span,
                ));
            }
        }
    }
    Ok(imports)
}
/// Exact prototypes used by actual verified foreign-call instructions.
pub fn foreign_prototypes(program: &VerifiedProgram) -> BTreeMap<String, ForeignPrototype> {
    collect_foreign_prototypes(program.program()).expect("verified foreign prototypes")
}
/// Fail before effects on a backend without foreign execution. A named entry
/// checks every block in its transitive local call graph, including untaken branches.
pub fn reject_foreign_calls(
    program: &VerifiedProgram,
    entry: Option<&str>,
    backend: &str,
) -> Result<(), Diagnostic> {
    reject_foreign_calls_in(program.program(), entry, backend)
}
pub(crate) fn reject_foreign_calls_in(
    program: &Program,
    entry: Option<&str>,
    backend: &str,
) -> Result<(), Diagnostic> {
    let functions: BTreeMap<_, _> = program
        .functions
        .iter()
        .map(|f| (f.name.as_str(), f))
        .collect();
    let mut pending = match entry {
        Some(name) => vec![name],
        None => functions.keys().copied().collect(),
    };
    let mut visited = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if !visited.insert(name) {
            continue;
        }
        let Some(function) = functions.get(name) else {
            continue;
        };
        for instruction in function
            .blocks
            .iter()
            .flat_map(|b| b.semantic_instructions())
        {
            match &instruction.kind {
                InstructionKind::ForeignCall { .. } => {
                    return Err(error(
                        "F004",
                        format!("{backend} does not execute foreign C calls"),
                        instruction.span,
                    ));
                }
                InstructionKind::Call { callee, .. } => pending.push(callee.as_str()),
                _ => {}
            }
        }
    }
    Ok(())
}
pub(crate) fn is_owner(
    context: &crate::type_context::TypeContext,
    ty: impl Into<InterfaceSort>,
) -> bool {
    crate::check::data_capabilities_of(context, ty).is_ok_and(|caps| !caps.copy)
}
pub(crate) fn record_field_type(
    context: &crate::type_context::TypeContext,
    ty: impl Into<InterfaceSort>,
    field: usize,
) -> Option<Type> {
    match crate::check::data_definition_of(context, ty) {
        Ok(crate::type_context::TypeDefinition::Record { fields, .. }) => fields
            .get(field)
            .and_then(|f| context.ground_type(f.ty).ok()),
        _ => None,
    }
}
fn partial_field_type(
    context: &crate::type_context::TypeContext,
    parent_in: Value,
    parent_out: Value,
    path: &[usize],
    shared: bool,
) -> Option<Type> {
    if parent_in.ty != parent_out.ty
        || parent_in.id == parent_out.id
        || path.is_empty()
        || path.len() >= 256
        || !is_owner(context, parent_in.ty)
    {
        return None;
    }
    if shared {
        let mut ty = parent_in.ty.data()?;
        for field in path {
            // This is a declaration-only record path. Actual selected cases,
            // initialization and permissions are checked against live State.
            ty = record_field_type(context, ty, *field)?;
        }
        return Some(ty);
    }
    let shape = context
        .affine_handle_shape(parent_in.ty.data()?, Default::default())
        .ok()?;
    if !shape.is_record() {
        return None;
    }
    shape.project(path).map(|target| target.ground_type())
}
fn validate_ground_type(
    ty: Type,
    context: &crate::type_context::TypeContext,
    profile: crate::check::LanguageProfile,
    span: Span,
) -> Result<(), Diagnostic> {
    let definition = crate::check::data_definition_of(context, ty)
        .map_err(|e| error("K006", e.to_string(), span))?;
    if matches!(ty, Type::Defined(_)) {
        if !profile.is_data() {
            return Err(error(
                "K006",
                "defined executable types require data-types-experiment-0",
                span,
            ));
        }
        if let crate::type_context::TypeDefinition::TaggedUnion { variants, .. } = definition {
            if !profile.is_active_variants() {
                return Err(error(
                    "K006",
                    "tagged unions require active-variants-experiment-0",
                    span,
                ));
            }
            let _ = variants;
            context
                .union_ownership_shape(ty, Default::default())
                .map_err(|e| error("K006", e.to_string(), span))?;
            return Ok(());
        }
        if !matches!(
            definition,
            crate::type_context::TypeDefinition::Record { .. }
                | crate::type_context::TypeDefinition::OwnedText
                | crate::type_context::TypeDefinition::OwnedBytes
        ) || context.ownership_shape(ty, Default::default()).is_err()
        {
            return Err(error(
                "K006",
                "defined executable types require a bounded record ownership shape",
                span,
            ));
        }
    }
    Ok(())
}
fn validate_instruction(
    op: &InstructionKind,
    signatures: &BTreeMap<&str, &Function>,
    context: &crate::type_context::TypeContext,
    shared: Option<&crate::shared_source_types::SharedAffineAuthority<'_>>,
    cpu: Option<&crate::check::CpuSourceAuthority<'_>>,
    span: Span,
) -> Result<(), Diagnostic> {
    let octet_type = |ty, text| {
        crate::check::data_type(ty)
            .is_ok_and(|ty| crate::check::source_octet_matches(context, ty, text, shared.is_some()))
    };
    let valid = match op {
        InstructionKind::Cpu(operation) => {
            let authority = cpu.ok_or_else(|| {
                error(
                    "K006",
                    "CPU operation lacks original-source authority",
                    span,
                )
            })?;
            return validate_cpu_instruction(operation, authority, context, span);
        }
        InstructionKind::SharedNew { output, input } => {
            match crate::check::data_definition_of(context, output.ty) {
                Ok(
                    crate::type_context::TypeDefinition::LocalShared { payload }
                    | crate::type_context::TypeDefinition::AtomicShared { payload },
                ) => context
                    .type_id(*payload)
                    .zip(crate::check::data_type_id_of(context, input.ty).ok())
                    .is_some_and(|(expected, actual)| expected == actual),
                _ => false,
            }
        }
        InstructionKind::SharedPayloadBorrow { output, input } => {
            shared.is_some()
                && (crate::check::data_capabilities_of(context, output.ty)
                    .is_ok_and(|caps| caps.copy)
                    || shared
                        .and_then(|authority| {
                            input
                                .ty
                                .data()
                                .and_then(|ty| authority.payload_projection(ty))
                        })
                        .is_some())
                && match crate::check::data_definition_of(context, input.ty) {
                    Ok(
                        crate::type_context::TypeDefinition::LocalShared { payload }
                        | crate::type_context::TypeDefinition::AtomicShared { payload },
                    ) => context
                        .type_id(*payload)
                        .zip(crate::check::data_type_id_of(context, output.ty).ok())
                        .is_some_and(|(expected, actual)| expected == actual),
                    _ => false,
                }
        }
        InstructionKind::SharedRetain { output, input } => {
            output.ty == input.ty
                && matches!(
                    crate::check::data_definition_of(context, input.ty),
                    Ok(crate::type_context::TypeDefinition::LocalShared { .. }
                        | crate::type_context::TypeDefinition::AtomicShared { .. })
                )
        }
        InstructionKind::SharedDowngrade { output, input } => {
            match (
                crate::check::data_definition_of(context, input.ty),
                crate::check::data_definition_of(context, output.ty),
            ) {
                (
                    Ok(crate::type_context::TypeDefinition::LocalShared { payload: strong }),
                    Ok(crate::type_context::TypeDefinition::LocalWeak { payload: weak }),
                )
                | (
                    Ok(crate::type_context::TypeDefinition::AtomicShared { payload: strong }),
                    Ok(crate::type_context::TypeDefinition::AtomicWeak { payload: weak }),
                ) => strong == weak,
                _ => false,
            }
        }
        InstructionKind::SharedUpgrade { output, input } => {
            match (
                crate::check::data_definition_of(context, input.ty),
                crate::check::data_definition_of(context, output.ty),
            ) {
                (
                    Ok(crate::type_context::TypeDefinition::LocalWeak { payload: input }),
                    Ok(crate::type_context::TypeDefinition::LocalUpgrade { payload: output }),
                )
                | (
                    Ok(crate::type_context::TypeDefinition::AtomicWeak { payload: input }),
                    Ok(crate::type_context::TypeDefinition::AtomicUpgrade { payload: output }),
                ) => context
                    .type_id(*input)
                    .zip(context.type_id(*output))
                    .is_some_and(|(input, output)| input == output),
                _ => false,
            }
        }
        InstructionKind::SharedUnwrap { output, input } => {
            match (
                crate::check::data_definition_of(context, input.ty),
                crate::check::data_definition_of(context, output.ty),
            ) {
                (
                    Ok(crate::type_context::TypeDefinition::LocalShared { payload: input }),
                    Ok(crate::type_context::TypeDefinition::LocalUnwrap { payload: output }),
                )
                | (
                    Ok(crate::type_context::TypeDefinition::AtomicShared { payload: input }),
                    Ok(crate::type_context::TypeDefinition::AtomicUnwrap { payload: output }),
                ) => context
                    .type_id(*input)
                    .zip(context.type_id(*output))
                    .is_some_and(|(input, output)| input == output),
                _ => false,
            }
        }
        InstructionKind::WeakEmpty { output } => matches!(
            crate::check::data_definition_of(context, output.ty),
            Ok(crate::type_context::TypeDefinition::LocalWeak { .. }
                | crate::type_context::TypeDefinition::AtomicWeak { .. })
        ),
        InstructionKind::WeakRetain { output, input } => {
            output.ty == input.ty
                && matches!(
                    crate::check::data_definition_of(context, input.ty),
                    Ok(crate::type_context::TypeDefinition::LocalWeak { .. }
                        | crate::type_context::TypeDefinition::AtomicWeak { .. })
                )
        }
        InstructionKind::SharedDrop { input } => matches!(
            crate::check::data_definition_of(context, input.ty),
            Ok(crate::type_context::TypeDefinition::LocalShared { .. }
                | crate::type_context::TypeDefinition::LocalWeak { .. }
                | crate::type_context::TypeDefinition::AtomicShared { .. }
                | crate::type_context::TypeDefinition::AtomicWeak { .. })
        ),
        InstructionKind::ViewBorrow {
            output,
            input,
            path,
            mode,
        } => {
            let mut ty = data_sort(input.ty, span)?;
            let mut valid = path.len() <= 256
                && is_owner(context, ty)
                && matches!(mode, ParameterMode::In | ParameterMode::InOut);
            for field in path {
                ty = match crate::check::data_definition_of(context, ty) {
                    Ok(crate::type_context::TypeDefinition::Record { fields, .. }) => {
                        match fields
                            .get(*field)
                            .and_then(|f| context.ground_type(f.ty).ok())
                        {
                            Some(ty) => ty,
                            None => {
                                valid = false;
                                break;
                            }
                        }
                    }
                    _ => {
                        valid = false;
                        break;
                    }
                };
            }
            valid && InterfaceSort::Data(ty) == output.ty && is_owner(context, output.ty)
        }
        InstructionKind::ViewMove {
            output,
            input,
            mode,
        } => {
            output.ty == input.ty
                && is_owner(context, input.ty)
                && matches!(mode, ParameterMode::In | ParameterMode::InOut)
        }
        InstructionKind::ViewEnd { input, .. } | InstructionKind::ViewAdopt { input } => {
            is_owner(context, input.ty)
        }
        InstructionKind::VariantConstruct {
            output,
            payload,
            variant,
        } => {
            if let Some(authority) = shared
                && matches!(
                    crate::check::data_definition_of(context, output.ty),
                    Ok(crate::type_context::TypeDefinition::TaggedUnion { .. })
                )
            {
                authority
                    .union_shape(data_sort(output.ty, span)?)
                    .is_ok_and(|shape| {
                        shape.payload_type(*variant).map(InterfaceSort::Data) == Some(payload.ty)
                    })
            } else {
                crate::check::nominal_variant_payload_type(
                    context,
                    data_sort(output.ty, span)?,
                    *variant,
                    span,
                )
                .ok()
                .map(InterfaceSort::Data)
                    == Some(payload.ty)
            }
        }
        InstructionKind::VariantTest {
            output,
            input,
            variant,
        } => {
            output.ty == InterfaceSort::Data(Type::Bool)
                && crate::check::data_capabilities_of(context, input.ty).is_ok_and(|caps| caps.copy)
                && crate::check::nominal_variant_payload_type(
                    context,
                    data_sort(input.ty, span)?,
                    *variant,
                    span,
                )
                .is_ok()
        }
        InstructionKind::VariantPayloadBorrow {
            output,
            input,
            variant,
        } => {
            shared.is_some()
                && crate::check::nominal_variant_payload_type(
                    context,
                    data_sort(input.ty, span)?,
                    *variant,
                    span,
                )
                .ok()
                .map(InterfaceSort::Data)
                    == Some(output.ty)
        }
        InstructionKind::VariantPayload {
            output,
            input,
            variant,
        } => {
            if let Some(authority) = shared
                && let Ok(outcome) = authority.union_shape(data_sort(input.ty, span)?)
            {
                // Reuse the charged union's static payload type even when
                // one tag contains several nested ownership selections.
                outcome.payload_type(*variant).map(InterfaceSort::Data) == Some(output.ty)
            } else {
                context
                    .affine_variant_payload_type(data_sort(input.ty, span)?, *variant)
                    .ok()
                    .map(InterfaceSort::Data)
                    == Some(output.ty)
            }
        }
        InstructionKind::OwnerFieldTake {
            parent_in,
            parent_out,
            output,
            path,
        } => {
            partial_field_type(context, *parent_in, *parent_out, path, shared.is_some())
                .map(InterfaceSort::Data)
                == Some(output.ty)
                && output.id != parent_out.id
                && output.id != parent_in.id
        }
        InstructionKind::OwnerFieldInit {
            parent_in,
            parent_out,
            incoming,
            path,
        }
        | InstructionKind::OwnerFieldReplace {
            parent_in,
            parent_out,
            incoming,
            path,
        } => {
            partial_field_type(context, *parent_in, *parent_out, path, shared.is_some())
                .map(InterfaceSort::Data)
                == Some(incoming.ty)
                && incoming.id != parent_in.id
                && incoming.id != parent_out.id
        }
        InstructionKind::OwnerRecordConstruct { output, fields } => {
            match crate::check::data_definition_of(context, output.ty) {
                Ok(crate::type_context::TypeDefinition::Record {
                    fields: declared, ..
                }) => {
                    is_owner(context, output.ty)
                        && declared.len() == fields.len()
                        && declared.iter().zip(fields).all(|(d, v)| {
                            context
                                .ground_type(d.ty)
                                .is_ok_and(|ty| InterfaceSort::Data(ty) == v.ty)
                        })
                }
                _ => false,
            }
        }
        InstructionKind::OwnerMove { output, input } => {
            output.ty == input.ty
                && matches!(input.ty, InterfaceSort::Data(Type::Defined(_)))
                && is_owner(context, input.ty)
        }
        InstructionKind::OwnerDrop { owner, .. } => {
            matches!(owner.ty, InterfaceSort::Data(Type::Defined(_))) && is_owner(context, owner.ty)
        }
        InstructionKind::OwnerRecordField {
            output,
            record,
            field,
        } => {
            record_field_type(context, record.ty, *field).map(InterfaceSort::Data)
                == Some(output.ty)
                && is_owner(context, record.ty)
                && !is_owner(context, output.ty)
        }
        InstructionKind::FieldProjectBegin {
            output,
            record,
            field,
            mode,
            region,
        } => {
            record_field_type(context, record.ty, *field).map(InterfaceSort::Data)
                == Some(output.ty)
                && is_owner(context, record.ty)
                && is_owner(context, output.ty)
                && matches!(mode, ParameterMode::In | ParameterMode::InOut)
                && *region != 0
        }
        InstructionKind::FieldProjectEnd { projection, region } => {
            is_owner(context, projection.ty) && *region != 0
        }
        InstructionKind::RecordConstruct { output, fields } => {
            match crate::check::data_definition_of(context, output.ty) {
                Ok(crate::type_context::TypeDefinition::Record {
                    fields: declared, ..
                }) => {
                    crate::check::data_capabilities_of(context, output.ty).is_ok_and(|c| c.copy)
                        && declared.len() == fields.len()
                        && declared.iter().zip(fields).all(|(d, v)| {
                            context
                                .ground_type(d.ty)
                                .is_ok_and(|ty| InterfaceSort::Data(ty) == v.ty)
                        })
                }
                _ => false,
            }
        }
        InstructionKind::RecordField {
            output,
            record,
            field,
        } => match crate::check::data_definition_of(context, record.ty) {
            Ok(crate::type_context::TypeDefinition::Record { fields, .. }) => {
                crate::check::data_capabilities_of(context, record.ty).is_ok_and(|c| c.copy)
                    && fields.get(*field).is_some_and(|f| {
                        context
                            .ground_type(f.ty)
                            .is_ok_and(|ty| InterfaceSort::Data(ty) == output.ty)
                    })
            }
            _ => false,
        },
        InstructionKind::OctetProjectBegin {
            output,
            input,
            start,
            end,
            region,
        } => {
            output.ty == input.ty
                && (octet_type(input.ty, true) || octet_type(input.ty, false))
                && start.ty == InterfaceSort::Data(Type::I64)
                && end.ty == InterfaceSort::Data(Type::I64)
                && *region != 0
        }
        InstructionKind::OctetProjectEnd { projection, region } => {
            (octet_type(projection.ty, true) || octet_type(projection.ty, false)) && *region != 0
        }
        InstructionKind::OctetLiteral { output, data } => octet_type(output.ty, data.is_text()),
        InstructionKind::OctetOperation {
            operation,
            input,
            indices,
            output,
        } => {
            octet_type(input.ty, operation.text_input())
                && indices.len() == operation.indices()
                && indices
                    .iter()
                    .all(|i| i.ty == InterfaceSort::Data(Type::I64))
                && if shared.is_some() {
                    match operation.output_text() {
                        Some(text) => output.is_some_and(|v| octet_type(v.ty, text)),
                        None if *operation == crate::octets::Operation::TextPrint => {
                            output.is_none()
                        }
                        None => output.is_some_and(|v| v.ty == InterfaceSort::Data(Type::I64)),
                    }
                } else {
                    operation
                        .output_type(context)
                        .is_ok_and(|ty| ty.map(InterfaceSort::Data) == output.map(|v| v.ty))
                }
        }
        InstructionKind::BufferNew { output, length } => {
            output.ty == InterfaceSort::Data(Type::BufferI64)
                && length.ty == InterfaceSort::Data(Type::I64)
        }
        InstructionKind::BufferMove { output, input } => {
            output.ty == InterfaceSort::Data(Type::BufferI64)
                && input.ty == InterfaceSort::Data(Type::BufferI64)
        }
        InstructionKind::BufferLen { output, buffer } => {
            output.ty == InterfaceSort::Data(Type::I64)
                && buffer.ty == InterfaceSort::Data(Type::BufferI64)
        }
        InstructionKind::BufferGet {
            output,
            buffer,
            index,
        } => {
            output.ty == InterfaceSort::Data(Type::I64)
                && buffer.ty == InterfaceSort::Data(Type::BufferI64)
                && index.ty == InterfaceSort::Data(Type::I64)
        }
        InstructionKind::BufferSet {
            buffer,
            index,
            value,
        } => {
            buffer.ty == InterfaceSort::Data(Type::BufferI64)
                && index.ty == InterfaceSort::Data(Type::I64)
                && value.ty == InterfaceSort::Data(Type::I64)
        }
        InstructionKind::BufferDrop { buffer, .. } => {
            buffer.ty == InterfaceSort::Data(Type::BufferI64)
        }
        InstructionKind::Constant { output, value } => output.ty == InterfaceSort::Data(value.ty()),
        InstructionKind::Binary {
            output,
            op,
            left,
            right,
        } => {
            left.ty == right.ty
                && left
                    .ty
                    .data()
                    .and_then(|ty| op.output(ty))
                    .map(InterfaceSort::Data)
                    == Some(output.ty)
        }
        InstructionKind::Unary { output, op, input } => {
            output.ty == input.ty
                && match op {
                    UnaryOp::Neg => input.ty.data().is_some_and(Type::is_numeric),
                    UnaryOp::Not => input.ty == InterfaceSort::Data(Type::Bool),
                }
        }
        InstructionKind::Cast { output, input } => {
            output.ty.data().is_some_and(Type::is_numeric)
                && input.ty.data().is_some_and(Type::is_numeric)
        }
        InstructionKind::Call {
            callee,
            arguments,
            outputs,
        } => signatures.get(callee.as_str()).is_some_and(|target| {
            target
                .inputs
                .iter()
                .copied()
                .eq(arguments.iter().map(|v| v.ty))
                && target
                    .outputs
                    .iter()
                    .copied()
                    .eq(outputs.iter().map(|v| v.ty))
        }),
        InstructionKind::ForeignCall {
            callee,
            arguments,
            outputs,
        } => {
            crate::c_abi::validate_foreign_interface(
                callee,
                &arguments.iter().map(|value| value.ty).collect::<Vec<_>>(),
                &outputs.iter().map(|value| value.ty).collect::<Vec<_>>(),
            )?;
            true
        }
        InstructionKind::Print { value, .. } => value.ty.is_scalar(),
    };
    if valid {
        Ok(())
    } else {
        Err(error("K006", "KIR operation type/interface mismatch", span))
    }
}

/// Compilation-private source coverage. The immutable borrow binds identities
/// to this elaborated AST; raw KIR verification cannot manufacture this witness.
pub(crate) struct SourceLowering<'a> {
    source_invocation: Arc<()>,
    cpu_semantics: Option<Arc<CpuSemanticRegistry>>,
    pub(crate) program: &'a ast::Program,
    pub(crate) functions: BTreeMap<usize, SourceFunction<'a>>,
    terminal_boundaries: BTreeMap<(usize, usize), (BlockId, usize)>,
}
#[derive(Clone, Debug)]
struct JoinTransferSlot {
    slot: usize,
    edge_slot: usize,
    inputs: Vec<Value>,
    outputs: Vec<Value>,
    instruction_boundaries: Vec<usize>,
}
#[derive(Clone, Debug)]
struct JoinTransfer {
    merge: BlockId,
    predecessors: Vec<BlockId>,
    slots: Vec<JoinTransferSlot>,
}
pub(crate) type JoinTransferMasks = BTreeMap<(usize, usize), Vec<usize>>;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FieldActionAuthority {
    pub(crate) record_type: Type,
    pub(crate) field: usize,
    pub(crate) action: ast::FieldAction,
    pub(crate) retained_parent: bool,
}
pub(crate) type FieldActionAuthorities = BTreeMap<(usize, usize), FieldActionAuthority>;
struct SourceFieldAction {
    authority: FieldActionAuthority,
    block: BlockId,
    instruction: usize,
    parent_in: Value,
    parent_out: Value,
    field_value: Value,
}
pub(crate) struct SourceFunction<'a> {
    pub(crate) function: &'a ast::Function,
    pub(crate) nodes: Vec<&'a ast::Node>,
    node_ids: BTreeMap<usize, usize>,
    variant_descendants: BTreeSet<usize>,
    pruned_checkpoints: BTreeSet<usize>,
    pub(crate) lowered_nodes: BTreeSet<usize>,
    pub(crate) traps: BTreeMap<usize, TrapCheckpoint>,
    pub(crate) variant_entries: BTreeMap<usize, TrapCheckpoint>,
    pub(crate) projections: BTreeMap<usize, (Value, u32, Value)>,
    joins: BTreeMap<usize, JoinTransfer>,
    field_actions: BTreeMap<usize, SourceFieldAction>,
    cpu_scope_ids: BTreeMap<usize, u32>,
    cpu_projection_ids: BTreeMap<usize, u32>,
    cpu_block_ids: BTreeMap<usize, usize>,
    pub(crate) cpu_sites: BTreeMap<usize, TrapCheckpoint>,
    pub(crate) cpu_calls: BTreeMap<usize, TrapCheckpoint>,
    cpu: bool,
    cpu_pruned_sites: BTreeSet<usize>,
    cpu_semantic_sites: BTreeMap<(BlockId, usize), usize>,
    cpu_semantic_ordinals: BTreeMap<(BlockId, usize), u32>,
    cpu_retirement_ranges: BTreeMap<(BlockId, usize), CpuRetirementRange>,
    emitted_function: usize,
    cpu_cfg_origins: BTreeMap<CpuOriginalCfgRole, CpuCfgEmission>,
}
#[derive(Clone, Copy, Debug)]
struct CpuRetirementRange {
    entry: (BlockId, usize),
    end: (BlockId, usize),
}

struct CpuRetirementStart {
    marker: (BlockId, usize),
    entry: (BlockId, usize),
    cleanup: bool,
}

#[derive(Debug)]
pub(crate) struct CpuRetirementSpan {
    marker: (BlockId, usize),
    range: CpuRetirementRange,
    sites: Vec<(BlockId, usize)>,
}

impl CpuRetirementSpan {
    pub(crate) fn marker(&self) -> (BlockId, usize) {
        self.marker
    }
    pub(crate) fn sites(&self) -> &[(BlockId, usize)] {
        &self.sites
    }

    fn from_range(
        function: &Function,
        marker: (BlockId, usize),
        range: CpuRetirementRange,
        budget: &mut SourceMappingBudget,
    ) -> Result<Self, Diagnostic> {
        let block = function
            .blocks
            .get(marker.0.0)
            .filter(|block| block.id == marker.0)
            .ok_or_else(|| {
                error(
                    "K001",
                    "CPU retirement marker has no actual source block",
                    Span::default(),
                )
            })?;
        let instruction = block.instruction_at(marker.1).ok_or_else(|| {
            error(
                "K001",
                "CPU retirement marker has no actual source instruction",
                Span::default(),
            )
        })?;
        if !matches!(
            instruction.kind,
            InstructionKind::Cpu(CpuInstruction::RegionRetire { .. })
        ) {
            return Err(error(
                "K001",
                "CPU retirement range names another semantic operation",
                instruction.span,
            ));
        }
        let expected_entry = if marker.1 < block.instructions.len() {
            (marker.0, marker.1 + 1)
        } else if let Terminator::CpuInvoke {
            normal: Some(edge), ..
        } = &block.terminator
        {
            (edge.target, 0)
        } else {
            return Err(error(
                "K001",
                "CPU retirement marker has no cleanup continuation",
                instruction.span,
            ));
        };
        if range.entry != expected_entry
            || function.blocks.get(range.end.0.0).is_none_or(|block| {
                block.id != range.end.0 || range.end.1 > block.instructions.len()
            })
        {
            return Err(error(
                "K001",
                "CPU retirement range changed its explicit source phases",
                instruction.span,
            ));
        }
        let mut sites = Vec::new();
        let mut visited = BTreeSet::new();
        let mut phase = range.entry;
        while phase != range.end {
            budget.charge(1, 96, instruction.span)?;
            if !visited.insert(phase) {
                return Err(error(
                    "K001",
                    "CPU retirement span contains a source cycle",
                    instruction.span,
                ));
            }
            let current = function
                .blocks
                .get(phase.0.0)
                .filter(|block| block.id == phase.0)
                .ok_or_else(|| {
                    error(
                        "K001",
                        "CPU retirement span leaves its source graph",
                        instruction.span,
                    )
                })?;
            let (operation, next) = if phase.1 < current.instructions.len() {
                (&current.instructions[phase.1], (phase.0, phase.1 + 1))
            } else if phase.1 == current.instructions.len() {
                match &current.terminator {
                    Terminator::CpuInvoke {
                        operation,
                        normal: Some(edge),
                        ..
                    } if edge.arguments.is_empty()
                        && operation.kind.outputs().is_empty()
                        && function
                            .blocks
                            .get(edge.target.0)
                            .is_some_and(|target| target.parameters.is_empty()) =>
                    {
                        (operation, (edge.target, 0))
                    }
                    Terminator::Jump(edge)
                        if edge.arguments.is_empty()
                            && function
                                .blocks
                                .get(edge.target.0)
                                .is_some_and(|target| target.parameters.is_empty()) =>
                    {
                        phase = (edge.target, 0);
                        continue;
                    }
                    _ => {
                        return Err(error(
                            "K001",
                            "CPU retirement span lacks its exact normal cleanup path",
                            instruction.span,
                        ));
                    }
                }
            } else {
                return Err(error(
                    "K001",
                    "CPU retirement span has an invalid instruction phase",
                    instruction.span,
                ));
            };
            if !matches!(
                operation.kind,
                InstructionKind::ViewEnd { .. }
                    | InstructionKind::ViewAdopt { .. }
                    | InstructionKind::OwnerDrop { .. }
                    | InstructionKind::BufferDrop { .. }
                    | InstructionKind::SharedDrop { .. }
                    | InstructionKind::FieldProjectEnd { .. }
                    | InstructionKind::OctetProjectEnd { .. }
                    | InstructionKind::Cpu(
                        CpuInstruction::ControlEnd { .. }
                            | CpuInstruction::ControlAdopt { .. }
                            | CpuInstruction::CaptureRelease { .. }
                            | CpuInstruction::ScopeExit { .. }
                    )
            ) {
                return Err(error(
                    "K001",
                    "CPU lexical retirement contains a non-retirement operation",
                    operation.span,
                ));
            }
            sites.push(phase);
            phase = next;
        }
        Ok(Self {
            marker,
            range,
            sites,
        })
    }
}

pub(crate) struct TrapCheckpoint {
    pub(crate) block: BlockId,
    pub(crate) instruction_boundary: usize,
    pub(crate) locals: BTreeMap<String, Value>,
    pub(crate) stack: Vec<Value>,
    pub(crate) cleanup_owned: Vec<Value>,
    pub(crate) cursor: crate::ownership::ResourceCursor,
    cpu_snapshot: Option<CpuLoweringSnapshot>,
    kind: CpuCheckpointKind,
    cpu_call: Option<Box<CpuCallContinuation>>,
}
impl TrapCheckpoint {
    pub(crate) fn kind(&self) -> CpuCheckpointKind {
        self.kind
    }
    pub(crate) fn call_continuation(&self) -> Option<&CpuCallContinuation> {
        self.cpu_call.as_deref()
    }
}

struct PendingTrap {
    kind: CpuCheckpointKind,
    block: BlockId,
    instruction_boundary: usize,
    locals: BTreeMap<String, Value>,
    stack: Vec<Value>,
    cleanup_owned: Vec<Value>,
    cpu_snapshot: Option<CpuLoweringSnapshot>,
    cpu_call: Option<Box<CpuCallContinuation>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CpuCheckpointKind {
    Terminal,
    Variant,
    NodeEntry,
    CallContinuation,
}

pub(crate) struct CpuCallContinuation {
    call_site: (BlockId, usize),
    normal_entry: BlockId,
    cleanup_end: (BlockId, usize),
    post_cleanup: CpuLoweringSnapshot,
}

impl CpuCallContinuation {
    pub(crate) fn call_site(&self) -> (BlockId, usize) {
        self.call_site
    }
    pub(crate) fn normal_entry(&self) -> BlockId {
        self.normal_entry
    }
    pub(crate) fn cleanup_end(&self) -> (BlockId, usize) {
        self.cleanup_end
    }

    fn matches_checkpoint(
        &self,
        graph: &Function,
        block: BlockId,
        boundary: usize,
        stack: &[Value],
    ) -> bool {
        let Some(invocation) = graph
            .blocks
            .get(block.0)
            .filter(|invocation| invocation.id == block)
        else {
            return false;
        };
        if self.call_site != (block, invocation.instructions.len())
            || boundary != invocation.instructions.len().saturating_add(1)
        {
            return false;
        }
        let Terminator::CpuInvoke {
            operation:
                Instruction {
                    kind: InstructionKind::Call { outputs, .. },
                    ..
                },
            normal: Some(normal),
            ..
        } = &invocation.terminator
        else {
            return false;
        };
        let Some(target) = graph
            .blocks
            .get(normal.target.0)
            .filter(|target| target.id == normal.target)
        else {
            return false;
        };
        let forwarded = normal.arguments.len();
        normal.target == self.normal_entry
            && forwarded.checked_add(outputs.len()) == Some(target.parameters.len())
            && normal
                .arguments
                .iter()
                .zip(&target.parameters)
                .all(|(argument, parameter)| argument.ty == parameter.ty)
            && target.parameters.get(forwarded..) == Some(outputs.as_slice())
            && stack.ends_with(outputs)
            && graph.blocks.get(self.cleanup_end.0.0).is_some_and(|end| {
                end.id == self.cleanup_end.0 && self.cleanup_end.1 <= end.instructions.len()
            })
    }
}

#[derive(Clone)]
struct CpuLoweringSnapshot {
    aliases: BTreeMap<ValueId, ValueId>,
    retired: BTreeSet<ValueId>,
    cleanup_owned: Vec<Value>,
    borrowed_inputs: Vec<Value>,
    projected: BTreeSet<ValueId>,
    retained: BTreeMap<ValueId, ParameterMode>,
    retained_parents: BTreeMap<ValueId, Vec<Value>>,
    octet_projected: BTreeSet<ValueId>,
    active_projections: Vec<(Value, u32, Value)>,
    source_projections: BTreeMap<usize, (Value, u32, Value)>,
    cpu_scopes: Vec<CpuLoweringScope>,
    cpu_captures: BTreeMap<ValueId, Vec<(usize, Value, ParameterMode)>>,
    cpu_capture_values: BTreeSet<ValueId>,
    cpu_inout_roots: Vec<Value>,
    cpu_node_stack: Vec<Value>,
    cpu_node_locals: Vec<Value>,
    cpu_node_values: Vec<Value>,
    cpu_cleanup: bool,
    cpu_node_event: u32,
    cpu_enclosing_events: Vec<(usize, u32)>,
    cpu_lexical_stack: Vec<CpuLexicalBoundary>,
    cpu_retirement_roles: BTreeMap<ValueId, CpuRetirementOwnership>,
    cpu_active_body: CpuBuilderBody,
    cpu_body_phase: CpuOriginalBodyPhase,
    cpu_lexical_origins: BTreeMap<CpuLexicalBoundary, CpuBuilderBody>,
}

#[derive(Clone)]
pub(crate) enum CpuOmittedSeed<'s> {
    Original(&'s TrapCheckpoint),
    Hypothetical {
        invocation: Arc<()>,
        checkpoint: Rc<TrapCheckpoint>,
    },
}

impl CpuOmittedSeed<'_> {
    pub(crate) fn checkpoint(&self) -> &TrapCheckpoint {
        match self {
            Self::Original(checkpoint) => checkpoint,
            Self::Hypothetical { checkpoint, .. } => checkpoint,
        }
    }
}

pub(crate) struct CpuOmittedRegion<'s> {
    pub(crate) function: usize,
    pub(crate) covered_nodes: BTreeSet<usize>,
    pub(crate) seed: CpuOmittedSeed<'s>,
    pub(crate) graph: Function,
    pub(crate) entry: BlockId,
    pub(crate) entry_bindings: Vec<(Value, Value)>,
    pub(crate) pending: BTreeMap<(usize, BlockId, usize, CpuCheckpointKind), CpuPendingCheckpoint>,
    pub(crate) semantic_sites: Arc<BTreeMap<(BlockId, usize), usize>>,
    pub(crate) semantic_ordinals: Arc<BTreeMap<(BlockId, usize), u32>>,
    source_invocation: Arc<()>,
    cpu_semantics: Arc<CpuSemanticRegistry>,
    pub(crate) source_function: usize,
    pub(crate) construction_work: usize,
    pub(crate) construction_bytes: usize,
    identity: Arc<()>,
    historical_blocks: usize,
    seed_node: usize,
    bottom: Option<bottom::CpuBottomBuilderState>,
}

pub(crate) struct CpuPendingCheckpoint {
    pub(crate) block: BlockId,
    pub(crate) instruction_boundary: usize,
    pub(crate) kind: CpuCheckpointKind,
    cpu_call: Option<Box<CpuCallContinuation>>,
    pub(crate) locals: BTreeMap<String, Value>,
    pub(crate) stack: Vec<Value>,
    pub(crate) cleanup_owned: Vec<Value>,
    snapshot: CpuLoweringSnapshot,
    region: Arc<()>,
    function: usize,
    node: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CpuCheckpointValueRole {
    BorrowedInput(usize),
    InoutRoot(usize),
    Projection(u32),
    ProjectionParent(u32),
    ScopePrefix { region: u32, ordinal: usize },
    Capture { control: ValueId, input: usize },
    NodeTemporary(usize),
}

impl CpuLoweringSnapshot {
    fn role_values(&self) -> impl Iterator<Item = (CpuCheckpointValueRole, Value)> + '_ {
        self.borrowed_inputs
            .iter()
            .copied()
            .enumerate()
            .map(|(index, value)| (CpuCheckpointValueRole::BorrowedInput(index), value))
            .chain(
                self.cpu_inout_roots
                    .iter()
                    .copied()
                    .enumerate()
                    .map(|(index, value)| (CpuCheckpointValueRole::InoutRoot(index), value)),
            )
            .chain(
                self.active_projections
                    .iter()
                    .flat_map(|(view, region, parent)| {
                        [
                            (CpuCheckpointValueRole::Projection(*region), *view),
                            (CpuCheckpointValueRole::ProjectionParent(*region), *parent),
                        ]
                    }),
            )
            .chain(self.cpu_scopes.iter().flat_map(|scope| {
                scope
                    .prefix
                    .iter()
                    .copied()
                    .enumerate()
                    .map(move |(ordinal, value)| {
                        (
                            CpuCheckpointValueRole::ScopePrefix {
                                region: scope.region,
                                ordinal,
                            },
                            value,
                        )
                    })
            }))
            .chain(self.cpu_captures.iter().flat_map(|(control, values)| {
                values.iter().map(move |(input, value, _)| {
                    (
                        CpuCheckpointValueRole::Capture {
                            control: *control,
                            input: *input,
                        },
                        *value,
                    )
                })
            }))
            .chain(
                self.cpu_node_values
                    .iter()
                    .copied()
                    .enumerate()
                    .map(|(index, value)| (CpuCheckpointValueRole::NodeTemporary(index), value)),
            )
    }
}

/// A constructor label authenticated by the original Builder's semantic event
/// inventory. It describes compiler freshness, never a physical storage permit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CpuContinuationBirth {
    node: usize,
    event: u32,
    kind: u8,
    sort: InterfaceSort,
}

/// Constructor events at or above this ordinal are registry-synthesized for implicit
/// cleanup instructions; Builder body events count up from zero and never reach it.
const CPU_SYNTHETIC_EVENT_BASE: u32 = 1 << 31;

/// Exact original-source constructor event. Only the source-bound Builder
/// registry can mint one; physical KIR indexes, names and spans are not issuers.
#[derive(Clone, Debug)]
pub(crate) struct CpuSemanticConstructor {
    invocation: Arc<()>,
    source_function: usize,
    specialization: usize,
    node: usize,
    event: u32,
    span: Span,
    origin: Arc<CpuNodeOrigin>,
}

impl CpuSemanticConstructor {
    fn order_key(&self) -> (usize, usize, usize, usize, u32, usize, usize) {
        (
            Arc::as_ptr(&self.invocation) as usize,
            self.source_function,
            self.specialization,
            self.node,
            self.event,
            self.span.start,
            self.span.end,
        )
    }
}
impl PartialEq for CpuSemanticConstructor {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.invocation, &other.invocation)
            && self.source_function == other.source_function
            && self.specialization == other.specialization
            && self.node == other.node
            && self.event == other.event
            && self.span == other.span
            && Arc::ptr_eq(&self.origin, &other.origin)
    }
}
impl Eq for CpuSemanticConstructor {}
impl PartialOrd for CpuSemanticConstructor {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for CpuSemanticConstructor {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.order_key().cmp(&other.order_key())
    }
}
impl std::hash::Hash for CpuSemanticConstructor {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&self.order_key(), state);
    }
}

fn mint_cpu_semantic_constructor(
    invocation: &Arc<()>,
    source_function: usize,
    specialization: usize,
    mapping: &SourceFunction<'_>,
    node: usize,
    event: u32,
    authority: &crate::check::CpuSourceAuthority<'_>,
) -> Result<CpuSemanticConstructor, Diagnostic> {
    if !authority
        .program()
        .functions
        .get(source_function)
        .is_some_and(|declaration| std::ptr::eq(declaration, mapping.function))
    {
        return Err(error(
            "K001",
            "CPU constructor event belongs to another actual concrete declaration",
            mapping.function.span,
        ));
    }
    let concrete = mapping.nodes.get(node).copied().ok_or_else(|| {
        error(
            "K001",
            "CPU constructor event has no concrete AST occurrence",
            mapping.function.span,
        )
    })?;
    authority.node_types(source_function, concrete)?;
    let expansion = authority.original_expansion();
    if !std::ptr::eq(expansion.source(), authority.source())
        || !std::ptr::eq(expansion.program(), authority.program())
    {
        return Err(error(
            "K001",
            "CPU constructor provenance has another original source or concrete program",
            concrete.span,
        ));
    }
    let origin = Arc::clone(expansion.node(source_function, concrete)?);
    let (declaration, _, _) = expansion.function(source_function)?;
    if origin.original().declaration() != declaration {
        return Err(error(
            "K001",
            "CPU constructor lineage crosses original declarations",
            concrete.span,
        ));
    }
    origin.original().resolve(authority.source())?;
    Ok(CpuSemanticConstructor {
        invocation: Arc::clone(invocation),
        source_function,
        specialization,
        node,
        event,
        span: concrete.span,
        origin,
    })
}

/// Owned, sealed lowering context for one pending continuation. The invocation
/// token and original declaration/node ordinals name immutable authenticated
/// source, including its specialization. No caller-supplied span or role mints it.
pub(crate) struct CpuContinuationContext {
    invocation: Arc<()>,
    source_function: usize,
    function: usize,
    node: usize,
    kind: CpuCheckpointKind,
    post_invoke: bool,
    locals: BTreeMap<String, Value>,
    stack: Vec<Value>,
    cleanup_owned: Vec<Value>,
    snapshot: CpuLoweringSnapshot,
    values: Vec<Value>,
    reachable: BTreeSet<ValueId>,
    births: BTreeMap<(BlockId, usize), CpuContinuationBirth>,
}

fn cpu_continuation_fault(message: &'static str) -> crate::ownership::CursorError {
    crate::ownership::CursorError {
        code: "O107",
        message: message.into(),
    }
}

fn cpu_continuation_limit(message: &'static str) -> crate::ownership::CursorError {
    crate::ownership::CursorError {
        code: "O300",
        message: message.into(),
    }
}

struct CpuContinuationSnapshotRef<'a> {
    block: BlockId,
    instruction_boundary: usize,
    kind: CpuCheckpointKind,
    cpu_call: Option<&'a CpuCallContinuation>,
    locals: &'a BTreeMap<String, Value>,
    stack: &'a Vec<Value>,
    cleanup_owned: &'a Vec<Value>,
    snapshot: &'a CpuLoweringSnapshot,
}

impl CpuLoweringSnapshot {
    fn continuation_copy_cost(&self) -> Result<(usize, usize), crate::ownership::CursorError> {
        let counts = [
            self.aliases.len().checked_mul(2),
            Some(self.retired.len()),
            Some(self.cleanup_owned.len()),
            Some(self.borrowed_inputs.len()),
            Some(self.projected.len()),
            Some(self.retained.len()),
            Some(self.retained_parents.len()),
            Some(self.octet_projected.len()),
            self.active_projections.len().checked_mul(3),
            self.source_projections.len().checked_mul(4),
            Some(self.cpu_scopes.len()),
            Some(self.cpu_captures.len()),
            Some(self.cpu_capture_values.len()),
            Some(self.cpu_inout_roots.len()),
            Some(self.cpu_node_stack.len()),
            Some(self.cpu_node_locals.len()),
            Some(self.cpu_node_values.len()),
            self.cpu_enclosing_events.len().checked_mul(2),
            Some(self.cpu_lexical_origins.len()),
            Some(self.cpu_lexical_stack.len()),
            self.cpu_retirement_roles.len().checked_mul(2),
        ];
        let mut entries = counts
            .into_iter()
            .try_fold(1usize, |n, count| n.checked_add(count?))
            .ok_or_else(|| cpu_continuation_limit("CPU continuation snapshot size overflow"))?;
        let mut names = 0usize;
        for scope in &self.cpu_scopes {
            entries = entries
                .checked_add(scope.prefix.len())
                .ok_or_else(|| cpu_continuation_limit("CPU continuation scope size overflow"))?;
            names = names
                .checked_add(scope.name.len())
                .ok_or_else(|| cpu_continuation_limit("CPU continuation scope bytes overflow"))?;
        }
        for parents in self.retained_parents.values() {
            entries = entries
                .checked_add(parents.len())
                .ok_or_else(|| cpu_continuation_limit("CPU continuation ancestry size overflow"))?;
        }
        for captures in self.cpu_captures.values() {
            entries = captures
                .len()
                .checked_mul(3)
                .and_then(|n| entries.checked_add(n))
                .ok_or_else(|| cpu_continuation_limit("CPU continuation captures size overflow"))?;
        }
        let bytes = entries
            .checked_mul(128)
            .and_then(|n| n.checked_add(names))
            .and_then(|n| n.checked_add(std::mem::size_of::<Self>()))
            .ok_or_else(|| cpu_continuation_limit("CPU continuation snapshot bytes overflow"))?;
        Ok((entries, bytes))
    }

    fn continuation_roots(&self) -> impl Iterator<Item = Value> + '_ {
        self.cleanup_owned
            .iter()
            .chain(&self.borrowed_inputs)
            .chain(&self.cpu_inout_roots)
            .chain(&self.cpu_node_stack)
            .chain(&self.cpu_node_locals)
            .chain(&self.cpu_node_values)
            .copied()
            .chain(
                self.active_projections
                    .iter()
                    .flat_map(|(view, _, parent)| [*view, *parent]),
            )
            .chain(
                self.source_projections
                    .values()
                    .flat_map(|(view, _, parent)| [*view, *parent]),
            )
            .chain(
                self.cpu_scopes
                    .iter()
                    .flat_map(|scope| scope.prefix.iter().copied()),
            )
            .chain(
                self.cpu_captures
                    .values()
                    .flatten()
                    .map(|(_, value, _)| *value),
            )
    }

    fn continuation_alpha(
        &self,
        other: &Self,
        ids: &BTreeMap<ValueId, ValueId>,
        reachable: &BTreeSet<ValueId>,
        other_reachable: &BTreeSet<ValueId>,
    ) -> bool {
        // A new lowering obligation cannot silently disappear from the memo
        // relation: adding a snapshot field requires classifying it here.
        let CpuLoweringSnapshot {
            aliases: _,
            retired: _,
            cleanup_owned: _,
            borrowed_inputs: _,
            projected: _,
            retained: _,
            retained_parents: _,
            octet_projected: _,
            active_projections: _,
            source_projections: _,
            cpu_scopes: _,
            cpu_captures: _,
            cpu_capture_values: _,
            cpu_inout_roots: _,
            cpu_node_stack: _,
            cpu_node_locals: _,
            cpu_node_values: _,
            cpu_cleanup: _,
            cpu_node_event: _,
            cpu_enclosing_events: _,
            cpu_lexical_stack: _,
            cpu_retirement_roles: _,
            cpu_active_body: _,
            cpu_body_phase: _,
            cpu_lexical_origins: _,
        } = self;
        let id = |value: ValueId| ids.get(&value).copied();
        let value = |a: Value, b: Value| a.ty == b.ty && id(a.id) == Some(b.id);
        let row = |a: &[Value], b: &[Value]| {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| value(*a, *b))
        };
        if self.cpu_active_body != other.cpu_active_body
            || self.cpu_body_phase != other.cpu_body_phase
            || self.cpu_lexical_origins != other.cpu_lexical_origins
            || self.cpu_cleanup != other.cpu_cleanup
            || self.cpu_node_event != other.cpu_node_event
            || self.cpu_enclosing_events != other.cpu_enclosing_events
            || self.cpu_lexical_stack != other.cpu_lexical_stack
            || reachable.len() != other_reachable.len()
            || !row(&self.cleanup_owned, &other.cleanup_owned)
            || !row(&self.borrowed_inputs, &other.borrowed_inputs)
            || !row(&self.cpu_inout_roots, &other.cpu_inout_roots)
            || !row(&self.cpu_node_stack, &other.cpu_node_stack)
            || !row(&self.cpu_node_locals, &other.cpu_node_locals)
            || !row(&self.cpu_node_values, &other.cpu_node_values)
            || self.active_projections.len() != other.active_projections.len()
            || self.source_projections.len() != other.source_projections.len()
            || self.cpu_scopes.len() != other.cpu_scopes.len()
            || self.cpu_captures.len() != other.cpu_captures.len()
        {
            return false;
        }
        // These tables are queried only for a value restored in the live
        // snapshot, its alias origin, or a retained ancestor. The producer
        // closes exactly those edges below. Builder allocates every future SSA
        // definition above the complete prefix namespace, so an unreachable
        // historical key can never become a fresh definition or a live query.
        for left in reachable {
            let Some(right) = id(*left).filter(|right| other_reachable.contains(right)) else {
                return false;
            };
            if self.aliases.get(left).map(|parent| id(*parent))
                != other.aliases.get(&right).map(|parent| Some(*parent))
                || self.retired.contains(left) != other.retired.contains(&right)
                || self.projected.contains(left) != other.projected.contains(&right)
                || self.octet_projected.contains(left) != other.octet_projected.contains(&right)
                || self.cpu_capture_values.contains(left)
                    != other.cpu_capture_values.contains(&right)
                || self.retained.get(left) != other.retained.get(&right)
                || self.cpu_retirement_roles.get(left) != other.cpu_retirement_roles.get(&right)
            {
                return false;
            }
            match (
                self.retained_parents.get(left),
                other.retained_parents.get(&right),
            ) {
                (Some(a), Some(b)) if row(a, b) => {}
                (None, None) => {}
                _ => return false,
            }
        }
        for ((a, region, parent), (b, other_region, other_parent)) in self
            .active_projections
            .iter()
            .zip(&other.active_projections)
        {
            if region != other_region || !value(*a, *b) || !value(*parent, *other_parent) {
                return false;
            }
        }
        for ((node, (a, region, parent)), (other_node, (b, other_region, other_parent))) in self
            .source_projections
            .iter()
            .zip(&other.source_projections)
        {
            if node != other_node
                || region != other_region
                || !value(*a, *b)
                || !value(*parent, *other_parent)
            {
                return false;
            }
        }
        for (a, b) in self.cpu_scopes.iter().zip(&other.cpu_scopes) {
            if a.name != b.name || a.region != b.region || !row(&a.prefix, &b.prefix) {
                return false;
            }
        }
        for (control, arguments) in &self.cpu_captures {
            let Some(other_arguments) =
                id(*control).and_then(|control| other.cpu_captures.get(&control))
            else {
                return false;
            };
            if arguments.len() != other_arguments.len()
                || !arguments.iter().zip(other_arguments).all(
                    |((ordinal, a, mode), (other_ordinal, b, other_mode))| {
                        ordinal == other_ordinal && mode == other_mode && value(*a, *b)
                    },
                )
            {
                return false;
            }
        }
        true
    }
}

impl CpuContinuationContext {
    pub(crate) fn values(&self) -> impl Iterator<Item = Value> + '_ {
        self.values.iter().copied()
    }

    pub(crate) fn constructor_birth(
        &self,
        block: BlockId,
        instruction: usize,
    ) -> Option<CpuContinuationBirth> {
        self.births.get(&(block, instruction)).copied()
    }

    pub(crate) fn copy_cost(&self) -> Result<(usize, usize), crate::ownership::CursorError> {
        let (entries, bytes) = self.snapshot.continuation_copy_cost()?;
        let count = self
            .locals
            .len()
            .checked_add(self.stack.len())
            .and_then(|n| n.checked_add(self.cleanup_owned.len()))
            .and_then(|n| n.checked_add(self.values.len()))
            .and_then(|n| n.checked_add(self.reachable.len()))
            .and_then(|n| n.checked_add(self.births.len()))
            .ok_or_else(|| cpu_continuation_limit("CPU continuation context size overflow"))?;
        let names = self
            .locals
            .keys()
            .try_fold(0usize, |n, name| n.checked_add(name.len()))
            .ok_or_else(|| cpu_continuation_limit("CPU continuation binder bytes overflow"))?;
        Ok((
            entries
                .checked_add(count)
                .ok_or_else(|| cpu_continuation_limit("CPU continuation context size overflow"))?,
            count
                .checked_mul(128)
                .and_then(|n| n.checked_add(bytes))
                .and_then(|n| n.checked_add(names))
                .ok_or_else(|| cpu_continuation_limit("CPU continuation context bytes overflow"))?,
        ))
    }

    pub(crate) fn same_source(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.invocation, &other.invocation)
            && self.source_function == other.source_function
            && self.function == other.function
            && self.node == other.node
            && self.kind == other.kind
            && self.post_invoke == other.post_invoke
    }

    pub(crate) fn equivalent(&self, other: &Self, ids: &BTreeMap<ValueId, ValueId>) -> bool {
        let value = |a: Value, b: Value| a.ty == b.ty && ids.get(&a.id) == Some(&b.id);
        self.same_source(other)
            && self.locals.len() == other.locals.len()
            && self
                .locals
                .iter()
                .zip(&other.locals)
                .all(|((name, a), (other_name, b))| name == other_name && value(*a, *b))
            && self.stack.len() == other.stack.len()
            && self
                .stack
                .iter()
                .zip(&other.stack)
                .all(|(a, b)| value(*a, *b))
            && self.cleanup_owned.len() == other.cleanup_owned.len()
            && self
                .cleanup_owned
                .iter()
                .zip(&other.cleanup_owned)
                .all(|(a, b)| value(*a, *b))
            && self.snapshot.continuation_alpha(
                &other.snapshot,
                ids,
                &self.reachable,
                &other.reachable,
            )
    }
}

impl CpuOmittedRegion<'_> {
    pub(crate) fn cpu_semantic_registry(&self) -> Arc<CpuSemanticRegistry> {
        Arc::clone(&self.cpu_semantics)
    }

    pub(crate) fn continuation_context(
        &self,
        node: usize,
        pending: &CpuPendingCheckpoint,
        budget: &mut crate::ownership::CursorBudget,
    ) -> Result<CpuContinuationContext, crate::ownership::CursorError> {
        if pending.function != self.function
            || pending.node != node
            || !Arc::ptr_eq(&pending.region, &self.identity)
        {
            return Err(cpu_continuation_fault(
                "CPU continuation snapshot belongs to another exact Builder site",
            ));
        }
        self.capture_continuation_context(
            node,
            &CpuContinuationSnapshotRef {
                block: pending.block,
                instruction_boundary: pending.instruction_boundary,
                kind: pending.kind,
                locals: &pending.locals,
                stack: &pending.stack,
                cpu_call: pending.cpu_call.as_deref(),
                cleanup_owned: &pending.cleanup_owned,
                snapshot: &pending.snapshot,
            },
            true,
            budget,
        )
    }

    pub(crate) fn seed_context(
        &self,
        budget: &mut crate::ownership::CursorBudget,
    ) -> Result<CpuContinuationContext, crate::ownership::CursorError> {
        if let CpuOmittedSeed::Hypothetical { invocation, .. } = &self.seed
            && !Arc::ptr_eq(invocation, &self.source_invocation)
        {
            return Err(cpu_continuation_fault(
                "CPU continuation seed belongs to another original invocation",
            ));
        }
        let seed = self.seed.checkpoint();
        let snapshot = seed.cpu_snapshot.as_ref().ok_or_else(|| {
            cpu_continuation_fault("CPU continuation seed lacks its actual Builder snapshot")
        })?;
        self.capture_continuation_context(
            self.seed_node,
            &CpuContinuationSnapshotRef {
                block: seed.block,
                instruction_boundary: seed.instruction_boundary,
                kind: seed.kind,
                locals: &seed.locals,
                stack: &seed.stack,
                cpu_call: seed.cpu_call.as_deref(),
                cleanup_owned: &seed.cleanup_owned,
                snapshot,
            },
            false,
            budget,
        )
    }

    fn capture_continuation_context(
        &self,
        node: usize,
        pending: &CpuContinuationSnapshotRef<'_>,
        require_fragment_member: bool,
        budget: &mut crate::ownership::CursorBudget,
    ) -> Result<CpuContinuationContext, crate::ownership::CursorError> {
        // Ghost lowering appends a disjoint graph namespace. Prove that the
        // executable fragment cannot jump back into the historical prefix
        // before quotienting any unreachable alias/retirement table key.
        let graph_entries = self
            .graph
            .blocks
            .len()
            .checked_mul(2)
            .ok_or_else(|| cpu_continuation_limit("CPU continuation graph closure overflow"))?;
        budget.charge_metadata(
            graph_entries,
            graph_entries,
            graph_entries.checked_mul(96).ok_or_else(|| {
                cpu_continuation_limit("CPU continuation graph closure bytes overflow")
            })?,
        )?;
        let mut graph_seen = BTreeSet::new();
        let mut graph_pending = BTreeSet::new();
        graph_pending.insert(self.entry);
        while let Some(current) = graph_pending.pop_first() {
            if current.0 < self.entry.0 {
                return Err(cpu_continuation_fault(
                    "CPU continuation re-enters its historical graph namespace",
                ));
            }
            if !graph_seen.insert(current) {
                continue;
            }
            let current = self
                .graph
                .blocks
                .get(current.0)
                .filter(|block| block.id == current)
                .ok_or_else(|| {
                    cpu_continuation_fault("CPU continuation reaches a missing exact graph block")
                })?;
            let edge_count = match &current.terminator {
                Terminator::TagSwitch { cases, .. } => cases.len(),
                Terminator::CpuInvoke { .. } => 4,
                Terminator::Branch { .. } => 2,
                Terminator::Jump(_) => 1,
                Terminator::CpuFailure { .. } | Terminator::Return(_) | Terminator::Trap { .. } => {
                    0
                }
            };
            budget.charge_metadata(
                edge_count.saturating_add(1),
                edge_count,
                edge_count.saturating_mul(std::mem::size_of::<&Edge>()),
            )?;
            for edge in current.terminator.edges() {
                if edge.target.0 < self.entry.0 {
                    return Err(cpu_continuation_fault(
                        "CPU continuation edge leaves its fresh graph namespace",
                    ));
                }
                if !graph_seen.contains(&edge.target) {
                    graph_pending.insert(edge.target);
                }
            }
        }
        if require_fragment_member && !graph_seen.contains(&pending.block) {
            return Err(cpu_continuation_fault(
                "CPU continuation snapshot is outside its actual ghost fragment",
            ));
        }
        let block = self
            .graph
            .blocks
            .get(pending.block.0)
            .filter(|block| block.id == pending.block)
            .ok_or_else(|| {
                cpu_continuation_fault("CPU continuation snapshot names a missing Builder block")
            })?;
        let call_continuation = pending.kind == CpuCheckpointKind::CallContinuation
            && pending.cpu_call.as_ref().is_some_and(|call| {
                call.matches_checkpoint(
                    &self.graph,
                    pending.block,
                    pending.instruction_boundary,
                    pending.stack,
                )
            });
        if pending.kind == CpuCheckpointKind::CallContinuation && !call_continuation {
            return Err(cpu_continuation_fault(
                "CPU call continuation is not immediately after its genuine source call",
            ));
        }
        let post_invoke = call_continuation
            || (matches!(&block.terminator, Terminator::CpuInvoke { .. })
                && pending.instruction_boundary == block.instructions.len().saturating_add(1));
        if pending.instruction_boundary > block.instructions.len() && !post_invoke {
            return Err(cpu_continuation_fault(
                "CPU continuation snapshot names an invalid instruction phase",
            ));
        }
        let (snapshot_entries, snapshot_bytes) = pending.snapshot.continuation_copy_cost()?;
        let extra = pending
            .locals
            .len()
            .checked_add(pending.stack.len())
            .and_then(|n| n.checked_add(pending.cleanup_owned.len()))
            .ok_or_else(|| cpu_continuation_limit("CPU continuation root count overflow"))?;
        // Each reachable alias and retained-parent edge is visited once; the
        // snapshot count already includes every seed and each possible edge.
        let capacity = snapshot_entries
            .checked_add(extra)
            .ok_or_else(|| cpu_continuation_limit("CPU continuation closure size overflow"))?;
        let names = pending
            .locals
            .keys()
            .try_fold(0usize, |n, name| n.checked_add(name.len()))
            .ok_or_else(|| cpu_continuation_limit("CPU continuation binder bytes overflow"))?;
        let bytes = capacity
            .checked_mul(256)
            .and_then(|n| n.checked_add(snapshot_bytes))
            .and_then(|n| n.checked_add(names))
            .ok_or_else(|| cpu_continuation_limit("CPU continuation closure bytes overflow"))?;
        budget.charge_metadata(capacity, capacity, bytes)?;
        let mut types = BTreeMap::new();
        let mut births = BTreeMap::new();
        for block in &self.graph.blocks {
            budget.charge_metadata(
                block.parameters.len().saturating_add(1),
                block.parameters.len(),
                block.parameters.len().saturating_mul(96),
            )?;
            for value in &block.parameters {
                types.insert(value.id, value.ty);
            }
            for (instruction_index, instruction) in block.semantic_instructions().enumerate() {
                let outputs = match &instruction.kind {
                    InstructionKind::Call { outputs, .. }
                    | InstructionKind::ForeignCall { outputs, .. } => outputs.len(),
                    InstructionKind::Cpu(
                        CpuInstruction::OutcomeUnpack { outputs, .. }
                        | CpuInstruction::Channel { outputs, .. }
                        | CpuInstruction::Atomic { outputs, .. },
                    ) => outputs.len(),
                    InstructionKind::Cpu(CpuInstruction::CaptureHandoff { results, .. }) => {
                        results.len()
                    }
                    _ => 2,
                };
                budget.charge_metadata(
                    outputs.saturating_add(1),
                    outputs.saturating_mul(2),
                    outputs.saturating_mul(192),
                )?;
                for value in instruction.kind.outputs() {
                    types.insert(value.id, value.ty);
                }
                let constructor = match &instruction.kind {
                    InstructionKind::BufferNew { output, .. } => Some((0, *output)),
                    InstructionKind::OctetLiteral { output, .. } => Some((1, *output)),
                    InstructionKind::WeakEmpty { output } => Some((2, *output)),
                    InstructionKind::SharedNew { output, .. } => Some((3, *output)),
                    InstructionKind::OwnerRecordConstruct { output, .. } => Some((4, *output)),
                    InstructionKind::VariantConstruct { output, .. } => Some((5, *output)),
                    _ => None,
                };
                if let Some((kind, output)) = constructor {
                    let site = (block.id, instruction_index);
                    if let Some((&node, &event)) = self
                        .semantic_sites
                        .get(&site)
                        .zip(self.semantic_ordinals.get(&site))
                    {
                        budget.charge_metadata(1, 1, 128)?;
                        births.insert(
                            site,
                            CpuContinuationBirth {
                                node,
                                event,
                                kind,
                                sort: output.ty,
                            },
                        );
                    }
                }
            }
        }
        let mut values = Vec::new();
        values
            .try_reserve_exact(capacity)
            .map_err(|_| cpu_continuation_limit("CPU continuation closure reservation failed"))?;
        values.extend(
            pending
                .locals
                .values()
                .chain(pending.stack)
                .chain(pending.cleanup_owned)
                .copied(),
        );
        values.extend(pending.snapshot.continuation_roots());
        for control in pending.snapshot.cpu_captures.keys() {
            let ty = types.get(control).copied().ok_or_else(|| {
                cpu_continuation_fault("CPU continuation capture lost its actual SSA definition")
            })?;
            values.push(Value { id: *control, ty });
        }
        let mut reachable = BTreeSet::new();
        let mut cursor = 0usize;
        while cursor < values.len() {
            let current = values[cursor];
            cursor += 1;
            if !reachable.insert(current.id) {
                continue;
            }
            if types.get(&current.id) != Some(&current.ty) {
                return Err(cpu_continuation_fault(
                    "CPU continuation changed an actual Builder slot sort",
                ));
            }
            if let Some(parent) = pending.snapshot.aliases.get(&current.id) {
                let ty = types.get(parent).copied().ok_or_else(|| {
                    cpu_continuation_fault("CPU continuation alias lost its actual SSA definition")
                })?;
                if values.len() == capacity {
                    return Err(cpu_continuation_limit(
                        "CPU continuation alias closure exceeded its charge",
                    ));
                }
                values.push(Value { id: *parent, ty });
            }
            if let Some(parents) = pending.snapshot.retained_parents.get(&current.id) {
                if parents.len() > capacity.saturating_sub(values.len()) {
                    return Err(cpu_continuation_limit(
                        "CPU continuation ancestry closure exceeded its charge",
                    ));
                }
                values.extend(parents.iter().copied());
            }
        }
        Ok(CpuContinuationContext {
            invocation: Arc::clone(&self.source_invocation),
            source_function: self.source_function,
            function: self.function,
            node,
            kind: pending.kind,
            post_invoke,
            locals: (*pending.locals).clone(),
            stack: (*pending.stack).clone(),
            cleanup_owned: (*pending.cleanup_owned).clone(),
            snapshot: (*pending.snapshot).clone(),
            values,
            reachable,
            births,
        })
    }
}

struct SourceMappingBudget {
    nodes: usize,
    bytes: usize,
    max_nodes: usize,
    max_bytes: usize,
    max_depth: usize,
}
impl SourceMappingBudget {
    fn charge(&mut self, nodes: usize, bytes: usize, span: Span) -> Result<(), Diagnostic> {
        let next_nodes = self.nodes.checked_add(nodes);
        let next_bytes = self.bytes.checked_add(bytes);
        if next_nodes.is_none_or(|n| n > self.max_nodes)
            || next_bytes.is_none_or(|n| n > self.max_bytes)
        {
            return Err(error(
                "K900",
                "source provenance mapping budget exhausted",
                span,
            ));
        }
        self.nodes = next_nodes.unwrap();
        self.bytes = next_bytes.unwrap();
        Ok(())
    }
}
impl<'a> SourceFunction<'a> {
    fn index(
        function: &'a ast::Function,
        budget: &mut SourceMappingBudget,
        cpu: bool,
        emitted_function: usize,
    ) -> Result<Self, Diagnostic> {
        let mut nodes = Vec::new();
        let mut node_ids = BTreeMap::new();
        let mut cpu_scope_ids = BTreeMap::new();
        let mut cpu_block_ids = BTreeMap::new();
        // Iterators retain only one entry per structural nesting level. Node
        // storage is charged before append, including every omitted subtree.
        if budget.max_depth == 0 {
            return Err(error(
                "K900",
                "source provenance nesting budget exhausted",
                function.span,
            ));
        }
        let mut variant_descendants = BTreeSet::new();
        let mut frames = vec![(function.body.iter(), 0usize, false, None::<usize>)];
        while let Some((frame, depth, enclosed, first_node)) = frames.last_mut() {
            let depth = *depth;
            let enclosed = *enclosed;
            let Some(node) = frame.next() else {
                frames.pop();
                continue;
            };
            budget.charge(1, 64, node.span)?;
            let ordinal = nodes.len();
            let block_first = *first_node.get_or_insert(ordinal);
            if cpu {
                budget.charge(1, 64, node.span)?;
                cpu_block_ids.insert(ordinal, block_first);
            }
            nodes.push(node);
            if enclosed {
                variant_descendants.insert(ordinal);
            }
            node_ids.insert(node as *const ast::Node as usize, ordinal);
            match &node.kind {
                NodeKind::Cpu(ast::CpuOperation::Scope { body, .. }) => {
                    let region = u32::try_from(cpu_scope_ids.len())
                        .ok()
                        .and_then(|count| count.checked_add(1))
                        .ok_or_else(|| {
                            error("K900", "CPU scope identity namespace exhausted", node.span)
                        })?;
                    budget.charge(1, 64, node.span)?;
                    cpu_scope_ids.insert(ordinal, region);
                    if depth + 1 >= budget.max_depth {
                        return Err(error(
                            "K900",
                            "CPU scope provenance nesting exhausted",
                            node.span,
                        ));
                    }
                    frames.push((body.iter(), depth + 1, enclosed, None));
                }
                NodeKind::Cpu(ast::CpuOperation::Match { arms, .. }) => {
                    if depth + 1 >= budget.max_depth {
                        return Err(error(
                            "K900",
                            "CPU match provenance nesting exhausted",
                            node.span,
                        ));
                    }
                    budget.charge(arms.len(), arms.len().saturating_mul(32), node.span)?;
                    for body in arms.iter().rev() {
                        frames.push((body.iter(), depth + 1, true, None));
                    }
                }
                NodeKind::SharedMatch {
                    success_body,
                    failure_body,
                    ..
                } => {
                    if depth + 1 >= budget.max_depth {
                        return Err(error(
                            "K900",
                            "shared match provenance nesting exhausted",
                            node.span,
                        ));
                    }
                    budget.charge(0, 64, node.span)?;
                    frames.push((failure_body.iter(), depth + 1, true, None));
                    frames.push((success_body.iter(), depth + 1, true, None));
                }
                NodeKind::VariantMatch { arms, .. } => {
                    if depth + 1 >= budget.max_depth {
                        return Err(error(
                            "K900",
                            "source variant provenance nesting exhausted",
                            node.span,
                        ));
                    }
                    budget.charge(0, arms.len() * 32, node.span)?;
                    for (_, body) in arms.iter().rev() {
                        frames.push((body.iter(), depth + 1, true, None));
                    }
                }
                NodeKind::If {
                    then_body,
                    else_body,
                } => {
                    if depth + 1 >= budget.max_depth {
                        return Err(error(
                            "K900",
                            "source provenance nesting budget exhausted",
                            node.span,
                        ));
                    }
                    budget.charge(0, 64, node.span)?;
                    frames.push((else_body.iter(), depth + 1, enclosed, None));
                    frames.push((then_body.iter(), depth + 1, enclosed, None));
                }
                NodeKind::FieldWith { body, .. } | NodeKind::OctetWith { body, .. } => {
                    if depth + 1 >= budget.max_depth {
                        return Err(error(
                            "K900",
                            "source provenance nesting budget exhausted",
                            node.span,
                        ));
                    }
                    budget.charge(0, 32, node.span)?;
                    frames.push((body.iter(), depth + 1, enclosed, None));
                }
                NodeKind::While { condition, body } => {
                    if depth + 1 >= budget.max_depth {
                        return Err(error(
                            "K900",
                            "source provenance nesting budget exhausted",
                            node.span,
                        ));
                    }
                    budget.charge(0, 64, node.span)?;
                    frames.push((body.iter(), depth + 1, enclosed, None));
                    frames.push((condition.iter(), depth + 1, enclosed, None));
                }
                _ => {}
            }
        }
        let mut cpu_projection_ids = BTreeMap::new();
        for (ordinal, node) in nodes.iter().enumerate() {
            if matches!(
                node.kind,
                NodeKind::FieldWith { .. } | NodeKind::OctetWith { .. }
            ) {
                let region = cpu_scope_ids
                    .len()
                    .checked_add(cpu_projection_ids.len())
                    .and_then(|count| u32::try_from(count).ok())
                    .and_then(|count| count.checked_add(1))
                    .ok_or_else(|| {
                        error(
                            "K900",
                            "source projection identity namespace exhausted",
                            node.span,
                        )
                    })?;
                budget.charge(1, 64, node.span)?;
                cpu_projection_ids.insert(ordinal, region);
            }
        }
        Ok(Self {
            function,
            nodes,
            node_ids,
            variant_descendants,
            pruned_checkpoints: BTreeSet::new(),
            lowered_nodes: BTreeSet::new(),
            traps: BTreeMap::new(),
            variant_entries: BTreeMap::new(),
            projections: BTreeMap::new(),
            joins: BTreeMap::new(),
            field_actions: BTreeMap::new(),
            cpu_scope_ids,
            cpu_projection_ids,
            cpu_block_ids,
            cpu_sites: BTreeMap::new(),
            cpu_calls: BTreeMap::new(),
            cpu: false,
            cpu_pruned_sites: BTreeSet::new(),
            cpu_semantic_sites: BTreeMap::new(),
            emitted_function,
            cpu_cfg_origins: BTreeMap::new(),
            cpu_semantic_ordinals: BTreeMap::new(),
            cpu_retirement_ranges: BTreeMap::new(),
        })
    }
    pub(crate) fn node_id(&self, node: &ast::Node) -> Result<usize, Diagnostic> {
        self.node_ids
            .get(&(node as *const ast::Node as usize))
            .copied()
            .ok_or_else(|| {
                error(
                    "K001",
                    "node does not belong to the lowered source invocation",
                    node.span,
                )
            })
    }
    fn cpu_continuation_path(
        &self,
        node_id: usize,
        include_node: bool,
        budget: &mut SourceMappingBudget,
    ) -> Result<Vec<CpuContinuationFrame<'a>>, Diagnostic> {
        let target = *self.nodes.get(node_id).ok_or_else(|| {
            error(
                "K001",
                "CPU continuation names no original source node",
                self.function.span,
            )
        })?;
        let mut frames = Vec::new();
        if !Self::find_cpu_continuation(
            &self.function.body,
            target,
            include_node,
            None,
            None,
            &mut frames,
            budget,
            0,
        )? {
            return Err(error(
                "K001",
                "CPU continuation is outside its original source body",
                target.span,
            ));
        }
        Ok(frames)
    }
}

#[derive(Clone, Copy)]
enum CpuContinuationKind {
    Block,
    CpuScope,
    Projection,
    WhileCondition,
    WhileBody,
}

struct CpuContinuationFrame<'a> {
    nodes: &'a [ast::Node],
    resume: usize,
    owner: Option<(&'a ast::Node, CpuContinuationKind)>,
    child: Option<CpuAstChild>,
}

impl SourceLowering<'_> {
    pub(crate) fn field_actions(
        &self,
        ir: &VerifiedProgram,
    ) -> Result<FieldActionAuthorities, Diagnostic> {
        self.validate_ir_binding(ir)?;
        let mut actions = BTreeMap::new();
        for (&function_index, mapping) in &self.functions {
            let function = ir
                .program
                .functions
                .iter()
                .find(|f| f.name == mapping.function.name)
                .ok_or_else(|| {
                    error(
                        "K001",
                        "missing field-action function",
                        mapping.function.span,
                    )
                })?;
            let actual_count = function
                .blocks
                .iter()
                .flat_map(|b| b.semantic_instructions())
                .filter(|i| {
                    matches!(
                        i.kind,
                        InstructionKind::OwnerFieldTake { .. }
                            | InstructionKind::OwnerFieldInit { .. }
                            | InstructionKind::OwnerFieldReplace { .. }
                    )
                })
                .count();
            if actual_count != mapping.field_actions.len() {
                return Err(error(
                    "K001",
                    "incomplete source field-action coverage",
                    mapping.function.span,
                ));
            }
            for (&node_id, action) in &mapping.field_actions {
                let node = mapping.nodes.get(node_id).ok_or_else(|| {
                    error(
                        "K001",
                        "missing field-action source node",
                        mapping.function.span,
                    )
                })?;
                let NodeKind::FieldAction {
                    record_type,
                    field,
                    action: kind,
                } = node.kind
                else {
                    return Err(error("K001", "wrong field-action source kind", node.span));
                };
                let actual = function
                    .blocks
                    .get(action.block.0)
                    .and_then(|b| b.instruction_at(action.instruction))
                    .ok_or_else(|| {
                        error("K001", "missing authentic field instruction", node.span)
                    })?;
                let expected = match kind {
                    ast::FieldAction::Take => InstructionKind::OwnerFieldTake {
                        parent_in: action.parent_in,
                        parent_out: action.parent_out,
                        output: action.field_value,
                        path: vec![field],
                    },
                    ast::FieldAction::Init => InstructionKind::OwnerFieldInit {
                        parent_in: action.parent_in,
                        parent_out: action.parent_out,
                        incoming: action.field_value,
                        path: vec![field],
                    },
                    ast::FieldAction::Replace => InstructionKind::OwnerFieldReplace {
                        parent_in: action.parent_in,
                        parent_out: action.parent_out,
                        incoming: action.field_value,
                        path: vec![field],
                    },
                };
                if actual.kind != expected
                    || record_type != action.authority.record_type
                    || field != action.authority.field
                    || kind != action.authority.action
                    || !mapping.lowered_nodes.contains(&node_id)
                {
                    return Err(error(
                        "K001",
                        "field-action source/SSA authority mismatch",
                        node.span,
                    ));
                }
                actions.insert((function_index, node_id), action.authority.clone());
            }
        }
        Ok(actions)
    }
    /// Only the immutable verified IR returned by this lowering invocation (or
    /// an unchanged clone) may consume its source seeds. Reverification of raw
    /// or transformed IR produces executable proof, not source authority.
    pub(crate) fn validate_ir_binding(&self, ir: &VerifiedProgram) -> Result<(), Diagnostic> {
        if ir
            .source_invocation
            .as_ref()
            .is_some_and(|identity| Arc::ptr_eq(identity, &self.source_invocation))
            && ir.program.types == self.program.types
            && ir.program.controls == self.program.controls
        {
            let functions: BTreeMap<_, _> = ir
                .program
                .functions
                .iter()
                .map(|f| (f.name.as_str(), f))
                .collect();
            if ir.source_join_masks.len()
                != self
                    .functions
                    .values()
                    .map(|mapping| mapping.joins.len())
                    .sum::<usize>()
            {
                return Err(error(
                    "K001",
                    "source join mask coverage disagrees with lowered invocation",
                    Span::default(),
                ));
            }
            for (function_index, mapping) in &self.functions {
                let function = functions
                    .get(mapping.function.name.as_str())
                    .ok_or_else(|| {
                        error(
                            "K001",
                            "source projection function is absent",
                            mapping.function.span,
                        )
                    })?;
                let actual: BTreeMap<_, _> = function
                    .blocks
                    .iter()
                    .flat_map(|b| b.semantic_instructions())
                    .filter_map(|instruction| match &instruction.kind {
                        InstructionKind::FieldProjectBegin {
                            output,
                            record,
                            field,
                            mode,
                            region,
                        } => Some((
                            output.id,
                            (*output, *record, *field, *mode, *region, instruction.span),
                        )),
                        _ => None,
                    })
                    .collect();
                let actual_octets: BTreeMap<_, _> = function
                    .blocks
                    .iter()
                    .flat_map(|b| b.semantic_instructions())
                    .filter_map(|i| match i.kind {
                        InstructionKind::OctetProjectBegin {
                            output,
                            input,
                            start,
                            end,
                            region,
                        } => Some((output.id, (output, input, start, end, region, i.span))),
                        _ => None,
                    })
                    .collect();
                if actual.len() + actual_octets.len() != mapping.projections.len() {
                    return Err(error(
                        "K001",
                        "incomplete source projection coverage",
                        mapping.function.span,
                    ));
                }
                for (node_id, join) in &mapping.joins {
                    if ir
                        .source_join_masks
                        .get(&(*function_index, *node_id))
                        .is_none_or(|mask| {
                            mask.len() != join.slots.len()
                                || mask
                                    .iter()
                                    .zip(&join.slots)
                                    .any(|(slot, actual)| *slot != actual.slot)
                        })
                    {
                        return Err(error(
                            "K001",
                            "source join mask differs from compiler-owned slots",
                            mapping.function.span,
                        ));
                    }
                    let node = mapping.nodes.get(*node_id).ok_or_else(|| {
                        error("K001", "source join node is absent", mapping.function.span)
                    })?;
                    if !matches!(
                        node.kind,
                        NodeKind::If { .. }
                            | NodeKind::VariantMatch { .. }
                            | NodeKind::SharedMatch { .. }
                            | NodeKind::Cpu(ast::CpuOperation::Match { .. })
                    ) || !mapping.lowered_nodes.contains(node_id)
                        || join.slots.is_empty()
                    {
                        return Err(error(
                            "K001",
                            "source join mapping is not a real lowered If",
                            node.span,
                        ));
                    }
                    let merge = function
                        .blocks
                        .get(join.merge.0)
                        .ok_or_else(|| error("K001", "source join target is absent", node.span))?;
                    let mut previous = None;
                    for slot in &join.slots {
                        if previous.is_some_and(|old| old >= slot.slot)
                            || merge.parameters.get(slot.edge_slot).is_none_or(|p| {
                                !is_owner(ir.type_context(), p.ty)
                                    || p.ty != slot.outputs[0].ty
                                    || p.ty != slot.outputs[1].ty
                            })
                        {
                            return Err(error(
                                "K001",
                                "source join transfer slots are invalid",
                                node.span,
                            ));
                        }
                        previous = Some(slot.slot);
                        for arm in 0..join.predecessors.len() {
                            let predecessor = function
                                .blocks
                                .get(join.predecessors[arm].0)
                                .ok_or_else(|| {
                                    error("K001", "source join predecessor is absent", node.span)
                                })?;
                            let instruction = predecessor
                                .instructions
                                .get(slot.instruction_boundaries[arm])
                                .ok_or_else(|| {
                                    error("K001", "source join move is absent", node.span)
                                })?;
                            let actual = match instruction.kind {
                                InstructionKind::OwnerMove { input, output }
                                | InstructionKind::BufferMove { input, output } => {
                                    Some((input, output))
                                }
                                _ => None,
                            };
                            if actual != Some((slot.inputs[arm], slot.outputs[arm]))
                                || !matches!(&predecessor.terminator, Terminator::Jump(edge) if edge.target == join.merge && edge.arguments.get(slot.edge_slot) == Some(&slot.outputs[arm]))
                            {
                                return Err(error(
                                    "K001",
                                    "source join transfer disagrees with consuming CFG edge",
                                    node.span,
                                ));
                            }
                        }
                    }
                }
                for (node_id, (view, region, receiver)) in &mapping.projections {
                    let node = mapping.nodes.get(*node_id).ok_or_else(|| {
                        error(
                            "K001",
                            "source projection node is absent",
                            mapping.function.span,
                        )
                    })?;
                    if let NodeKind::OctetWith { text, .. } = &node.kind {
                        let observed = actual_octets.get(&view.id);
                        if !crate::check::source_octet_matches(
                            ir.type_context(),
                            data_sort(receiver.ty, node.span)?,
                            *text,
                            ir.program().profile.is_shared() || ir.program().profile.is_cpu(),
                        ) || observed.is_none_or(|(out, input, _, _, r, span)| {
                            out != view || input != receiver || r != region || *span != node.span
                        }) {
                            return Err(error(
                                "K001",
                                "source octet projection mapping disagrees with executable instruction",
                                node.span,
                            ));
                        }
                        continue;
                    }
                    let NodeKind::FieldWith {
                        record_type,
                        field,
                        mode,
                        ..
                    } = &node.kind
                    else {
                        return Err(error(
                            "K001",
                            "source projection mapping points at a different operation",
                            node.span,
                        ));
                    };
                    if receiver.ty != InterfaceSort::Data(*record_type)
                        || actual.get(&view.id)
                            != Some(&(*view, *receiver, *field, *mode, *region, node.span))
                    {
                        return Err(error(
                            "K001",
                            "source projection mapping disagrees with executable instruction",
                            node.span,
                        ));
                    }
                }
            }
            Ok(())
        } else {
            Err(error(
                "K001",
                "source ownership witness does not belong to this verified IR invocation",
                Span::default(),
            ))
        }
    }
    pub(crate) fn join_transfer_masks(
        &self,
        ir: &VerifiedProgram,
    ) -> Result<JoinTransferMasks, Diagnostic> {
        self.validate_source_coverage()?;
        self.validate_ir_binding(ir)?;
        Ok(ir.source_join_masks.clone())
    }
    /// This proves complete prefix mapping, not the legality of omitted source.
    /// The subsequent source ownership gate must validate those omitted nodes.
    pub(crate) fn validate_source_coverage(&self) -> Result<(), Diagnostic> {
        let expected = self
            .program
            .functions
            .iter()
            .filter(|f| f.kind != ast::FunctionKind::ExternC)
            .count();
        if expected != self.functions.len() {
            return Err(error(
                "K001",
                "incomplete source function provenance",
                Span::default(),
            ));
        }
        for (&index, mapping) in &self.functions {
            if mapping.function.kind == ast::FunctionKind::ExternC
                || !self
                    .program
                    .functions
                    .get(index)
                    .is_some_and(|f| std::ptr::eq(f, mapping.function))
                || mapping.nodes.len() != mapping.node_ids.len()
                || mapping
                    .lowered_nodes
                    .iter()
                    .any(|id| *id >= mapping.nodes.len())
                || mapping.traps.keys().any(|id| {
                    !mapping.lowered_nodes.contains(id)
                        || !mapping.nodes.get(*id).is_some_and(|node| {
                            matches!(
                                node.kind,
                                NodeKind::Trap | NodeKind::Cpu(ast::CpuOperation::ErrorPropagate)
                            )
                        })
                })
            {
                return Err(error(
                    "K001",
                    "source invocation provenance mismatch",
                    mapping.function.span,
                ));
            }
            if mapping.cpu
                && (mapping.cpu_sites.iter().any(|(node, checkpoint)| {
                    !mapping.lowered_nodes.contains(node)
                        || checkpoint.kind != CpuCheckpointKind::NodeEntry
                        || checkpoint.cpu_snapshot.is_none()
                }) || mapping.lowered_nodes.iter().any(|node| {
                    !mapping.cpu_sites.contains_key(node)
                        && !mapping.cpu_pruned_sites.contains(node)
                }))
            {
                return Err(error(
                    "K001",
                    "CPU source node-entry snapshot coverage is incomplete",
                    mapping.function.span,
                ));
            }
            if mapping.joins.keys().any(|id| {
                !mapping.lowered_nodes.contains(id)
                    || mapping.nodes.get(*id).is_none_or(|node| {
                        !matches!(
                            node.kind,
                            NodeKind::If { .. }
                                | NodeKind::VariantMatch { .. }
                                | NodeKind::SharedMatch { .. }
                                | NodeKind::Cpu(ast::CpuOperation::Match { .. })
                        )
                    })
            }) {
                return Err(error(
                    "K001",
                    "source join coverage is invalid",
                    mapping.function.span,
                ));
            }
            let mut frames = vec![mapping.function.body.iter()];
            let mut ordinal = 0usize;
            while let Some(frame) = frames.last_mut() {
                let Some(node) = frame.next() else {
                    frames.pop();
                    continue;
                };
                if !mapping
                    .nodes
                    .get(ordinal)
                    .is_some_and(|indexed| std::ptr::eq(*indexed, node))
                {
                    return Err(error(
                        "K001",
                        "missing, duplicate or reordered source node coverage",
                        node.span,
                    ));
                }
                ordinal += 1;
                match &node.kind {
                    NodeKind::Cpu(ast::CpuOperation::Scope { body, .. }) => {
                        frames.push(body.iter())
                    }
                    NodeKind::Cpu(ast::CpuOperation::Match { arms, .. }) => {
                        for body in arms.iter().rev() {
                            frames.push(body.iter());
                        }
                    }
                    NodeKind::SharedMatch {
                        success_body,
                        failure_body,
                        ..
                    } => {
                        frames.push(failure_body.iter());
                        frames.push(success_body.iter());
                    }
                    NodeKind::VariantMatch { arms, .. } => {
                        for (_, body) in arms.iter().rev() {
                            frames.push(body.iter());
                        }
                    }
                    NodeKind::If {
                        then_body,
                        else_body,
                    } => {
                        frames.push(else_body.iter());
                        frames.push(then_body.iter());
                    }
                    NodeKind::FieldWith { body, .. } | NodeKind::OctetWith { body, .. } => {
                        frames.push(body.iter())
                    }
                    NodeKind::While { condition, body } => {
                        frames.push(body.iter());
                        frames.push(condition.iter());
                    }
                    _ => {}
                }
            }
            if ordinal != mapping.nodes.len() {
                return Err(error(
                    "K001",
                    "extra source node coverage",
                    mapping.function.span,
                ));
            }
            for (id, node) in mapping.nodes.iter().enumerate() {
                if mapping.node_id(node)? != id {
                    return Err(error("K001", "source node provenance mismatch", node.span));
                }
                let real_projection = mapping.lowered_nodes.contains(&id)
                    && matches!(
                        node.kind,
                        NodeKind::FieldWith { .. } | NodeKind::OctetWith { .. }
                    );
                if real_projection != mapping.projections.contains_key(&id) {
                    return Err(error(
                        "K001",
                        "incomplete source projection checkpoint coverage",
                        node.span,
                    ));
                }
                if mapping.pruned_checkpoints.contains(&id)
                    && (!mapping.variant_descendants.contains(&id)
                        || !mapping.lowered_nodes.contains(&id)
                        || !matches!(
                            node.kind,
                            NodeKind::Trap
                                | NodeKind::VariantMatch { .. }
                                | NodeKind::SharedMatch { .. }
                                | NodeKind::Cpu(ast::CpuOperation::Match { .. })
                        ))
                {
                    return Err(error(
                        "K001",
                        "pruned checkpoint has no enclosing match source contract",
                        node.span,
                    ));
                }
                let real_trap = mapping.lowered_nodes.contains(&id)
                    && matches!(
                        node.kind,
                        NodeKind::Trap | NodeKind::Cpu(ast::CpuOperation::ErrorPropagate)
                    )
                    && !mapping.pruned_checkpoints.contains(&id)
                    && !mapping.cpu_pruned_sites.contains(&id);
                if real_trap != mapping.traps.contains_key(&id) {
                    return Err(error(
                        "K001",
                        "incomplete source trap checkpoint coverage",
                        node.span,
                    ));
                }
                if mapping.traps.get(&id).is_some_and(|trap| {
                    self.terminal_boundaries.get(&(index, id))
                        != Some(&(trap.block, trap.instruction_boundary))
                }) {
                    return Err(error(
                        "K001",
                        "source checkpoint disagrees with verified terminal boundary",
                        node.span,
                    ));
                }
            }
        }
        if self.terminal_boundaries.len()
            != self
                .functions
                .values()
                .map(|f| f.traps.len())
                .sum::<usize>()
        {
            return Err(error(
                "K001",
                "incomplete verified terminal boundary coverage",
                Span::default(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CpuSemanticRegistry {
    base: Arc<CpuSemanticRegistryBase>,
    functions: Arc<BTreeMap<usize, Arc<CpuSemanticFunction>>>,
    folds: Arc<BTreeMap<(usize, BlockId, usize), Instruction>>,
}

#[derive(Debug)]
struct CpuSemanticRegistryBase {
    invocation: Arc<()>,
    source: Arc<crate::check::RetainedCpuSourceAuthority>,
    profile: crate::check::LanguageProfile,
    interfaces: BTreeMap<String, SourceInterface>,
}

#[derive(Debug)]
struct CpuSemanticFunction {
    source_function: usize,
    name: String,
    inputs: Vec<InterfaceSort>,
    input_modes: Vec<ParameterMode>,
    outputs: Vec<InterfaceSort>,
    result_loans: Vec<Option<ast::ResultLoan>>,
    entry: BlockId,
    names: BTreeMap<ValueId, Vec<String>>,
    blocks: Vec<CpuSemanticBlock>,
    instructions: BTreeMap<(BlockId, usize), CpuSemanticInstruction>,
    retirements: BTreeMap<(BlockId, usize), CpuRetirementSpan>,
    constructor_sites: BTreeMap<CpuSemanticConstructor, (BlockId, usize)>,
    cfg_origins: BTreeMap<CpuOriginalCfgRole, CpuCfgEmission>,
    source_nodes: Vec<usize>,
}

#[derive(Debug)]
struct CpuSemanticBlock {
    parameters: Vec<Value>,
    instructions: usize,
    terminator: CpuSemanticTerminator,
}

#[derive(Debug, PartialEq)]
enum CpuSemanticTerminator {
    Invoke {
        normal: Option<Edge>,
        failed: Edge,
        cancelled: Option<Edge>,
        domain: Edge,
    },
    Other(Terminator),
}

impl CpuSemanticTerminator {
    fn from_terminator(terminator: &Terminator) -> Self {
        match terminator {
            Terminator::CpuInvoke {
                normal,
                failed,
                cancelled,
                domain,
                ..
            } => Self::Invoke {
                normal: normal.clone(),
                failed: failed.clone(),
                cancelled: cancelled.clone(),
                domain: domain.clone(),
            },
            _ => Self::Other(terminator.clone()),
        }
    }

    fn matches(&self, terminator: &Terminator) -> bool {
        match (self, terminator) {
            (
                Self::Invoke {
                    normal: a,
                    failed: b,
                    cancelled: c,
                    domain: d,
                },
                Terminator::CpuInvoke {
                    normal,
                    failed,
                    cancelled,
                    domain,
                    ..
                },
            ) => a == normal && b == failed && c == cancelled && d == domain,
            (Self::Other(expected), actual) => expected == actual,
            _ => false,
        }
    }
}

#[derive(Debug)]
struct CpuSemanticInstruction {
    instruction: Instruction,
    constructor: Option<CpuSemanticConstructor>,
}

impl CpuSemanticFunction {
    fn matches_interface(&self, function: &Function) -> bool {
        self.name == function.name
            && self.inputs == function.inputs
            && self.input_modes == function.input_modes
            && self.outputs == function.outputs
            && self.result_loans == function.result_loans
            && self.entry == function.entry
    }

    fn matches_shape(&self, function: &Function) -> bool {
        self.matches_interface(function)
            && self.names == function.source_names
            && self.blocks.len() == function.blocks.len()
            && self.blocks.iter().zip(&function.blocks).enumerate().all(
                |(index, (expected, actual))| {
                    actual.id == BlockId(index)
                        && expected.parameters == actual.parameters
                        && expected.instructions == actual.instructions.len()
                        && expected.terminator.matches(&actual.terminator)
                },
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn from_source(
        invocation: &Arc<()>,
        source_function: usize,
        specialization: usize,
        function: &Function,
        mapping: &SourceFunction<'_>,
        sites: &BTreeMap<(BlockId, usize), usize>,
        ordinals: &BTreeMap<(BlockId, usize), u32>,
        retirement_ranges: &BTreeMap<(BlockId, usize), CpuRetirementRange>,
        cfg_origins: &BTreeMap<CpuOriginalCfgRole, CpuCfgEmission>,
        authority: &crate::check::CpuSourceAuthority<'_>,
        budget: &mut SourceMappingBudget,
    ) -> Result<Arc<Self>, Diagnostic> {
        if !authority
            .program()
            .functions
            .get(source_function)
            .is_some_and(|original| std::ptr::eq(original, mapping.function))
        {
            return Err(error(
                "K001",
                "semantic registry has a foreign source declaration",
                mapping.function.span,
            ));
        }
        let mut instructions = BTreeMap::new();
        let mut blocks = Vec::new();
        let mut scope_drains = BTreeMap::<usize, u32>::new();
        let mut retirements = BTreeMap::new();
        // Lexical teardown of a live control is lowered outside the active body
        // phase; its original constructor is the lexical boundary node that owns
        // the retirement span.
        let mut teardown_owners = BTreeMap::<(BlockId, usize), usize>::new();
        for (&marker, &range) in retirement_ranges {
            let span = CpuRetirementSpan::from_range(function, marker, range, budget)?;
            let boundary = function
                .blocks
                .get(marker.0.0)
                .and_then(|block| block.instruction_at(marker.1))
                .and_then(|instruction| match &instruction.kind {
                    InstructionKind::Cpu(CpuInstruction::RegionRetire { boundary, .. }) => {
                        Some(*boundary)
                    }
                    _ => None,
                });
            let owner = match boundary {
                Some(CpuLexicalBoundary::Scope { node, .. })
                | Some(CpuLexicalBoundary::Projection { node, .. })
                | Some(CpuLexicalBoundary::Block { first_node: node }) => Some(node),
                _ => None,
            };
            if let Some(owner) = owner {
                for site in span.sites() {
                    teardown_owners.insert(*site, owner);
                }
            }
            retirements.insert(marker, span);
        }
        for block in &function.blocks {
            budget.charge(
                1,
                128usize.saturating_add(block.parameters.len().saturating_mul(32)),
                mapping.function.span,
            )?;
            blocks.push(CpuSemanticBlock {
                parameters: block.parameters.clone(),
                instructions: block.instructions.len(),
                terminator: CpuSemanticTerminator::from_terminator(&block.terminator),
            });
            for (index, instruction) in block.semantic_instructions().enumerate() {
                let extra = match &instruction.kind {
                    InstructionKind::OctetLiteral { data, .. } => data.bytes().len(),
                    InstructionKind::Call { callee, .. } => callee.len(),
                    _ => 0,
                };
                let values = instruction
                    .kind
                    .operands()
                    .len()
                    .saturating_add(instruction.kind.outputs().len());
                budget.charge(
                    1,
                    256usize
                        .saturating_add(extra)
                        .saturating_add(values.saturating_mul(64)),
                    instruction.span,
                )?;
                let constructor = if let Some(node) = sites.get(&(block.id, index)) {
                    let event = *ordinals.get(&(block.id, index)).ok_or_else(|| {
                        error(
                            "K001",
                            "source semantic instruction has no original event ordinal",
                            instruction.span,
                        )
                    })?;
                    Some(mint_cpu_semantic_constructor(
                        invocation,
                        source_function,
                        specialization,
                        mapping,
                        *node,
                        event,
                        authority,
                    )?)
                } else {
                    if ordinals.contains_key(&(block.id, index))
                        || !Self::implicit_instruction(
                            function,
                            mapping,
                            block.id,
                            index,
                            instruction,
                        )
                    {
                        return Err(error(
                            "K001",
                            "CPU instruction has no authenticated source or implicit role",
                            instruction.span,
                        ));
                    }
                    // ScopeDrain is lowered outside the active body phase, so no Builder
                    // node event names it. Its exact original constructor is the lexical
                    // scope node that owns the drained region, with a synthetic event in
                    // the reserved upper half so that no body event can collide with it.
                    if let InstructionKind::Cpu(CpuInstruction::ScopeDrain { region }) =
                        &instruction.kind
                    {
                        let node = mapping
                            .cpu_scope_ids
                            .iter()
                            .find(|(_, known)| *known == region)
                            .map(|(node, _)| *node)
                            .ok_or_else(|| {
                                error(
                                    "K001",
                                    "CPU ScopeDrain names no original lexical scope",
                                    instruction.span,
                                )
                            })?;
                        let ordinal = scope_drains.entry(node).or_insert(0u32);
                        let event =
                            CPU_SYNTHETIC_EVENT_BASE
                                .checked_add(*ordinal)
                                .ok_or_else(|| {
                                    error(
                                        "K900",
                                        "CPU ScopeDrain event ordinal exhausted",
                                        instruction.span,
                                    )
                                })?;
                        *ordinal += 1;
                        Some(mint_cpu_semantic_constructor(
                            invocation,
                            source_function,
                            specialization,
                            mapping,
                            node,
                            event,
                            authority,
                        )?)
                    } else if let (
                        InstructionKind::Cpu(CpuInstruction::ControlEnd {
                            conditional: true, ..
                        }),
                        Some(node),
                    ) = (&instruction.kind, teardown_owners.get(&(block.id, index)))
                    {
                        let ordinal = scope_drains.entry(*node).or_insert(0u32);
                        let event =
                            CPU_SYNTHETIC_EVENT_BASE
                                .checked_add(*ordinal)
                                .ok_or_else(|| {
                                    error(
                                        "K900",
                                        "CPU control teardown event ordinal exhausted",
                                        instruction.span,
                                    )
                                })?;
                        *ordinal += 1;
                        Some(mint_cpu_semantic_constructor(
                            invocation,
                            source_function,
                            specialization,
                            mapping,
                            *node,
                            event,
                            authority,
                        )?)
                    } else {
                        None
                    }
                };
                instructions.insert(
                    (block.id, index),
                    CpuSemanticInstruction {
                        instruction: instruction.clone(),
                        constructor,
                    },
                );
            }
        }
        if sites.keys().any(|site| !instructions.contains_key(site))
            || sites.len() != ordinals.len()
        {
            return Err(error(
                "K001",
                "CPU semantic registry contains a stale emitted source site",
                mapping.function.span,
            ));
        }
        if instructions.iter().any(|(site, record)| {
            matches!(
                record.instruction.kind,
                InstructionKind::Cpu(CpuInstruction::RegionRetire { .. })
            ) && !retirements.contains_key(site)
        }) {
            return Err(error(
                "K001",
                "CPU lexical retirement has no completed exact source span",
                mapping.function.span,
            ));
        }
        let interface_slots = function
            .inputs
            .len()
            .saturating_add(function.outputs.len())
            .saturating_add(function.result_loans.len())
            .saturating_add(function.source_names.len());
        let name_bytes = function
            .source_names
            .values()
            .flatten()
            .fold(function.name.len(), |bytes, name| {
                bytes.saturating_add(name.len()).saturating_add(32)
            });
        budget.charge(
            interface_slots,
            interface_slots
                .saturating_mul(128)
                .saturating_add(name_bytes),
            mapping.function.span,
        )?;
        let mut record = Self {
            source_function,
            name: function.name.clone(),
            inputs: function.inputs.clone(),
            input_modes: function.input_modes.clone(),
            outputs: function.outputs.clone(),
            result_loans: function.result_loans.clone(),
            entry: function.entry,
            names: function.source_names.clone(),
            blocks,
            instructions,
            retirements,
            constructor_sites: BTreeMap::new(),
            cfg_origins: BTreeMap::new(),
            source_nodes: Vec::new(),
        };
        record.bind_original_cfg(
            mapping,
            source_function,
            cfg_origins,
            function,
            authority,
            budget,
        )?;
        Ok(Arc::new(record))
    }

    fn implicit_instruction(
        function: &Function,
        mapping: &SourceFunction<'_>,
        block: BlockId,
        index: usize,
        instruction: &Instruction,
    ) -> bool {
        match &instruction.kind {
            InstructionKind::Cpu(CpuInstruction::FuelOnly) => {
                block == function.entry
                    && index == function.blocks[block.0].instructions.len()
                    && matches!(
                        &function.blocks[block.0].terminator,
                        Terminator::CpuInvoke {
                            operation: Instruction {
                                kind: InstructionKind::Cpu(CpuInstruction::FuelOnly),
                                ..
                            },
                            ..
                        }
                    )
            }
            InstructionKind::ViewBorrow {
                input, path, mode, ..
            } => {
                path.is_empty()
                    && function.blocks[function.entry.0]
                        .parameters
                        .iter()
                        .zip(&function.input_modes)
                        .any(|(parameter, input_mode)| {
                            parameter == input
                                && matches!(input_mode, ParameterMode::In | ParameterMode::InOut)
                                && (*mode == ParameterMode::In
                                    || *input_mode == ParameterMode::InOut)
                        })
            }
            InstructionKind::Cpu(CpuInstruction::ControlBorrow { input, mode, .. }) => function
                .blocks[function.entry.0]
                .parameters
                .iter()
                .zip(&function.input_modes)
                .any(|(parameter, input_mode)| {
                    parameter == input
                        && matches!(input_mode, ParameterMode::In | ParameterMode::InOut)
                        && (*mode == ParameterMode::In || *input_mode == ParameterMode::InOut)
                }),
            InstructionKind::OwnerMove { .. }
            | InstructionKind::BufferMove { .. }
            | InstructionKind::ViewMove { .. }
            | InstructionKind::ViewAdopt { .. }
            | InstructionKind::ViewEnd {
                conditional: true, ..
            }
            | InstructionKind::OwnerDrop {
                conditional: true, ..
            }
            | InstructionKind::BufferDrop {
                conditional: true, ..
            }
            | InstructionKind::FieldProjectEnd { .. }
            | InstructionKind::OctetProjectEnd { .. }
            | InstructionKind::SharedDrop { .. }
            | InstructionKind::Cpu(
                CpuInstruction::ControlMove { .. }
                | CpuInstruction::ControlAdopt { .. }
                | CpuInstruction::ControlEnd {
                    conditional: true, ..
                }
                | CpuInstruction::CaptureRelease {
                    conditional: true, ..
                },
            ) => true,
            InstructionKind::Cpu(CpuInstruction::ScopeExit {
                region, escaping, ..
            }) => {
                escaping.is_empty() && mapping.cpu_scope_ids.values().any(|known| known == region)
            }
            InstructionKind::Cpu(CpuInstruction::ScopeDrain { region }) => {
                mapping.cpu_scope_ids.values().any(|known| known == region)
            }
            InstructionKind::Cpu(CpuInstruction::RegionRetire {
                boundary,
                inventory,
            }) => {
                let known = match boundary {
                    CpuLexicalBoundary::Function => true,
                    CpuLexicalBoundary::Block { first_node } => {
                        mapping.cpu_block_ids.get(first_node) == Some(first_node)
                    }
                    CpuLexicalBoundary::Scope { node, region } => {
                        mapping.cpu_scope_ids.get(node) == Some(region)
                    }
                    CpuLexicalBoundary::Projection { node, region } => {
                        mapping.cpu_projection_ids.get(node) == Some(region)
                    }
                };
                known
                    && inventory.iter().all(|item| match item.role {
                        CpuRetirementRole::Parameter { input } => input < function.inputs.len(),
                        CpuRetirementRole::Binding { node } => mapping
                            .nodes
                            .get(node)
                            .is_some_and(|node| matches!(node.kind, NodeKind::Let(_))),
                        CpuRetirementRole::Temporary { node, .. } => node < mapping.nodes.len(),
                    })
            }
            _ => false,
        }
    }
}

impl CpuSemanticRegistry {
    fn from_source(
        invocation: &Arc<()>,
        functions: &[Function],
        interfaces: &BTreeMap<String, SourceInterface>,
        profile: crate::check::LanguageProfile,
        mappings: &BTreeMap<usize, SourceFunction<'_>>,
        authority: &crate::check::CpuSourceAuthority<'_>,
        budget: &mut SourceMappingBudget,
    ) -> Result<Arc<Self>, Diagnostic> {
        let mut emitted = BTreeMap::new();
        for (&source_function, mapping) in mappings {
            budget.charge(1, 96, mapping.function.span)?;
            if emitted
                .insert(mapping.emitted_function, (source_function, mapping))
                .is_some()
            {
                return Err(error(
                    "K001",
                    "canonical function emitter duplicated native function identity",
                    mapping.function.span,
                ));
            }
        }
        if emitted.len() != functions.len() {
            return Err(error(
                "K001",
                "canonical native function mapping is incomplete",
                Span::default(),
            ));
        }
        let mut records = BTreeMap::new();
        for (index, function) in functions.iter().enumerate() {
            let &(source_function, mapping) = emitted.get(&index).ok_or_else(|| {
                error(
                    "K001",
                    "CPU semantic registry lacks exact canonical emitted function mapping",
                    Span::default(),
                )
            })?;
            records.insert(
                index,
                CpuSemanticFunction::from_source(
                    invocation,
                    source_function,
                    index,
                    function,
                    mapping,
                    &mapping.cpu_semantic_sites,
                    &mapping.cpu_semantic_ordinals,
                    &mapping.cpu_retirement_ranges,
                    &mapping.cpu_cfg_origins,
                    authority,
                    budget,
                )?,
            );
        }
        budget.charge(
            records.len(),
            records.len().saturating_mul(128),
            Span::default(),
        )?;
        Ok(Arc::new(Self {
            base: Arc::new(CpuSemanticRegistryBase {
                invocation: Arc::clone(invocation),
                source: authority.retain(),
                profile,
                interfaces: interfaces.clone(),
            }),
            functions: Arc::new(records),
            folds: Arc::new(BTreeMap::new()),
        }))
    }

    #[allow(clippy::too_many_arguments)]
    fn with_function(
        &self,
        function_index: usize,
        source_function: usize,
        function: &Function,
        mapping: &SourceFunction<'_>,
        sites: &BTreeMap<(BlockId, usize), usize>,
        ordinals: &BTreeMap<(BlockId, usize), u32>,
        retirement_ranges: &BTreeMap<(BlockId, usize), CpuRetirementRange>,
        cfg_origins: &BTreeMap<CpuOriginalCfgRole, CpuCfgEmission>,
        authority: &crate::check::CpuSourceAuthority<'_>,
        budget: &mut SourceMappingBudget,
    ) -> Result<Arc<Self>, Diagnostic> {
        self.validate_authority(authority)?;
        let previous = self.functions.get(&function_index).ok_or_else(|| {
            error(
                "K001",
                "CPU semantic extension names a foreign function",
                mapping.function.span,
            )
        })?;
        if previous.source_function != source_function || !previous.matches_interface(function) {
            return Err(error(
                "K001",
                "CPU semantic extension changed its source interface",
                mapping.function.span,
            ));
        }
        let replacement = CpuSemanticFunction::from_source(
            &self.base.invocation,
            source_function,
            function_index,
            function,
            mapping,
            sites,
            ordinals,
            retirement_ranges,
            cfg_origins,
            authority,
            budget,
        )?;
        budget.charge(
            self.functions.len(),
            self.functions.len().saturating_mul(64),
            mapping.function.span,
        )?;
        let mut functions = self.functions.as_ref().clone();
        functions.insert(function_index, replacement);
        let folds = self
            .folds
            .iter()
            .filter(|((index, _, _), _)| *index != function_index)
            .map(|(site, instruction)| (*site, instruction.clone()))
            .collect();
        Ok(Arc::new(Self {
            base: Arc::clone(&self.base),
            functions: Arc::new(functions),
            folds: Arc::new(folds),
        }))
    }

    pub(crate) fn same_snapshot(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.base, &other.base)
            && Arc::ptr_eq(&self.functions, &other.functions)
            && Arc::ptr_eq(&self.folds, &other.folds)
    }

    pub(crate) fn retirement_span(
        &self,
        function: usize,
        block: BlockId,
        instruction: usize,
    ) -> Result<Option<&CpuRetirementSpan>, Diagnostic> {
        let function = self.functions.get(&function).ok_or_else(|| {
            error(
                "K001",
                "CPU cleanup span names a foreign source function",
                Span::default(),
            )
        })?;
        let site = (block, instruction);
        let record = function.instructions.get(&site).ok_or_else(|| {
            error(
                "K001",
                "CPU cleanup span names a foreign source operation",
                Span::default(),
            )
        })?;
        match function.retirements.get(&site) {
            Some(span) => Ok(Some(span)),
            None if !matches!(
                record.instruction.kind,
                InstructionKind::Cpu(CpuInstruction::RegionRetire { .. })
            ) =>
            {
                Ok(None)
            }
            None => Err(error(
                "K001",
                "CPU cleanup marker lacks its exact sealed retirement span",
                record.instruction.span,
            )),
        }
    }

    pub(crate) fn validate_authority(
        &self,
        authority: &crate::check::CpuSourceAuthority<'_>,
    ) -> Result<(), Diagnostic> {
        if !self
            .base
            .source
            .authority()
            .same_original_authority(authority)
        {
            return Err(error(
                "K001",
                "CPU semantic registry belongs to another original source",
                Span::default(),
            ));
        }
        Ok(())
    }

    pub(crate) fn validate_program(&self, program: &Program) -> Result<(), Diagnostic> {
        self.validate_program_layout(program, &[])
    }

    pub(crate) fn validate_program_overlay(
        &self,
        program: &Program,
        function: usize,
        graph: &Function,
    ) -> Result<(), Diagnostic> {
        self.validate_program_layout(program, &[(function, graph)])
    }

    /// Overlays replace the program's own graph for each named function. A retained root
    /// graph and the callee being replayed under it are both authentic actual graphs.
    pub(crate) fn validate_program_overlays(
        &self,
        program: &Program,
        overlays: &[(usize, &Function)],
    ) -> Result<(), Diagnostic> {
        self.validate_program_layout(program, overlays)
    }

    fn validate_program_layout(
        &self,
        program: &Program,
        overlays: &[(usize, &Function)],
    ) -> Result<(), Diagnostic> {
        let authority = self.base.source.authority();
        if program.profile != self.base.profile
            || program.types != authority.program().types
            || program.controls != authority.program().controls
            || program.source_interfaces.len() != self.base.interfaces.len()
            || program.source_interfaces.iter().any(|(name, actual)| {
                self.base.interfaces.get(name).is_none_or(|expected| {
                    actual.signature_origin != expected.signature_origin
                        || actual.declared_effects != expected.declared_effects
                        || (actual.export_allowed && !expected.export_allowed)
                })
            })
            || program.functions.len() != self.functions.len()
            || overlays
                .iter()
                .any(|(function, _)| *function >= program.functions.len())
            || program
                .functions
                .iter()
                .enumerate()
                .any(|(index, function)| {
                    let actual = overlays
                        .iter()
                        .find(|(target, _)| *target == index)
                        .map_or(function, |(_, graph)| *graph);
                    self.functions.get(&index).is_none_or(|expected| {
                        !expected.matches_interface(function) || !expected.matches_shape(actual)
                    })
                })
        {
            return Err(error(
                "K001",
                "CPU graph changed its sealed source semantic layout",
                Span::default(),
            ));
        }
        Ok(())
    }

    pub(crate) fn site(
        &self,
        function: usize,
        block: BlockId,
        instruction: usize,
        actual: &Instruction,
    ) -> Result<Option<CpuSemanticConstructor>, Diagnostic> {
        let record = self
            .functions
            .get(&function)
            .and_then(|function| function.instructions.get(&(block, instruction)))
            .ok_or_else(|| {
                error(
                    "K001",
                    "CPU graph names an unauthenticated semantic instruction",
                    actual.span,
                )
            })?;
        let expected = self
            .folds
            .get(&(function, block, instruction))
            .unwrap_or(&record.instruction);
        if expected != actual {
            return Err(error(
                "K001",
                "CPU semantic instruction changed outside its sealed source transform",
                actual.span,
            ));
        }
        Ok(record.constructor.clone())
    }

    /// The body phase of an instruction the Builder emitted for a lexical body rather than for a
    /// source node (the implicit moves of a function exit). Such an occurrence has no node
    /// constructor by construction, so its sealed registry entry is the exact emission lineage:
    /// the same unchanged instruction at the same physical site, emitted under a body origin.
    /// `None` for node-origin occurrences and for anything the registry did not emit.
    pub(crate) fn body_emission_phase(
        &self,
        function: usize,
        block: BlockId,
        instruction: usize,
        actual: &Instruction,
    ) -> Result<Option<CpuOriginalBodyPhase>, Diagnostic> {
        if self.site(function, block, instruction, actual)?.is_some() {
            return Ok(None);
        }
        let record = self.functions.get(&function).ok_or_else(|| {
            error(
                "K001",
                "CPU graph names an unauthenticated semantic function",
                actual.span,
            )
        })?;
        Ok(
            match record
                .cfg_origins
                .get(&CpuOriginalCfgRole::Instruction {
                    block,
                    index: instruction,
                })
                .map(|emission| emission.origin)
            {
                Some(CpuBuilderOrigin::Body { phase, .. }) => Some(phase),
                _ => None,
            },
        )
    }

    pub(crate) fn with_scalar_folds(&self, program: &Program) -> Result<Arc<Self>, Diagnostic> {
        self.validate_program(program)?;
        let mut folds = self.folds.as_ref().clone();
        for (function_index, function) in program.functions.iter().enumerate() {
            let mut constants = BTreeMap::new();
            for block in &function.blocks {
                for (instruction_index, actual) in block.semantic_instructions().enumerate() {
                    let site = (function_index, block.id, instruction_index);
                    let record = &self.functions[&function_index].instructions
                        [&(block.id, instruction_index)];
                    let expected = self.folds.get(&site).unwrap_or(&record.instruction);
                    if expected != actual {
                        let valid = match (&expected.kind, &actual.kind) {
                            (
                                InstructionKind::Binary {
                                    output,
                                    op,
                                    left,
                                    right,
                                },
                                InstructionKind::Constant {
                                    output: result,
                                    value,
                                },
                            ) if output == result && expected.span == actual.span => {
                                constants
                                    .get(&left.id)
                                    .copied()
                                    .zip(constants.get(&right.id).copied())
                                    .and_then(|(left, right)| folded(*op, left, right))
                                    == Some(*value)
                            }
                            _ => false,
                        };
                        if !valid {
                            return Err(error(
                                "K001",
                                "CPU transform is not an exact scalar constant fold",
                                actual.span,
                            ));
                        }
                        folds.insert(site, actual.clone());
                    }
                    if let InstructionKind::Constant { output, value } = actual.kind {
                        constants.insert(output.id, value);
                    }
                }
            }
        }
        Ok(Arc::new(Self {
            base: Arc::clone(&self.base),
            functions: Arc::clone(&self.functions),
            folds: Arc::new(folds),
        }))
    }
}

impl<'a> SourceLowering<'a> {
    pub(crate) fn cpu_omitted_regions<'s>(
        &'s self,
        ir: &VerifiedProgram,
        signatures: &BTreeMap<String, crate::check::Signature>,
        limits: &crate::source::Limits,
        authority: &crate::check::CpuSourceAuthority<'_>,
    ) -> Result<Vec<CpuOmittedArtifact<'s>>, Diagnostic> {
        self.validate_ir_binding(ir)?;
        if !std::ptr::eq(self.program, authority.program()) {
            return Err(error(
                "K001",
                "CPU omitted source belongs to another source invocation",
                Span::default(),
            ));
        }
        let mut budget = SourceMappingBudget {
            nodes: 0,
            bytes: 0,
            max_nodes: limits.max_steps.min(8_000_000),
            max_bytes: limits
                .max_source_bytes
                .saturating_mul(16)
                .min(64 * 1024 * 1024),
            max_depth: limits.max_depth.min(256),
        };
        let mut regions = Vec::new();
        let semantic_registry = self.cpu_semantics.as_ref().ok_or_else(|| {
            error(
                "K006",
                "CPU omitted source lacks its sealed original constructor registry",
                Span::default(),
            )
        })?;
        for (&source_function, mapping) in &self.functions {
            let function = ir
                .program
                .functions
                .iter()
                .position(|function| function.name == mapping.function.name)
                .ok_or_else(|| {
                    error(
                        "K001",
                        "CPU omitted source has no original KIR function",
                        mapping.function.span,
                    )
                })?;
            let mut receipt_budget = crate::ownership::CursorBudget::new(
                budget.max_nodes,
                budget.max_nodes.saturating_mul(8),
                budget.max_bytes,
            );
            let mut call_seeds = BTreeMap::new();
            for (&node, checkpoint) in &mapping.cpu_calls {
                let Some(receipts) = checkpoint
                    .cursor
                    .cpu_no_normal_call_receipts(&mut receipt_budget)
                    .map_err(|cause| error(cause.code, cause.message, mapping.nodes[node].span))?
                else {
                    continue;
                };
                let call = checkpoint.call_continuation().ok_or_else(|| {
                    error(
                        "K001",
                        "CPU no-normal call lost its exact pre-cleanup source continuation",
                        mapping.nodes[node].span,
                    )
                })?;
                if receipts.is_empty()
                    || receipts.iter().any(|receipt| {
                        receipt.site() != (function, call.call_site().0.0, call.call_site().1)
                            || receipt.callee() != receipts[0].callee()
                    })
                {
                    return Err(error(
                        "K001",
                        "CPU no-normal call continuation mixes unrelated actual call receipts",
                        mapping.nodes[node].span,
                    ));
                }
                budget.charge(
                    receipts.len().saturating_add(1),
                    receipts.len().saturating_mul(256),
                    mapping.nodes[node].span,
                )?;
                if call_seeds
                    .insert(call.call_site(), (node, checkpoint))
                    .is_some()
                {
                    return Err(error(
                        "K001",
                        "CPU no-normal source call has competing pre-cleanup snapshots",
                        mapping.nodes[node].span,
                    ));
                }
            }
            let root = mapping.cpu_sites.first_key_value();
            for (&node, checkpoint) in root
                .into_iter()
                .chain(&mapping.traps)
                .chain(&mapping.variant_entries)
            {
                if let Some(receipts) = checkpoint
                    .cursor
                    .cpu_no_normal_call_receipts(&mut receipt_budget)
                    .map_err(|cause| error(cause.code, cause.message, mapping.nodes[node].span))?
                {
                    budget.charge(
                        receipts.len(),
                        receipts.len().saturating_mul(256),
                        mapping.nodes[node].span,
                    )?;
                    if receipts.is_empty()
                        || receipts.iter().any(|receipt| {
                            receipt.site().0 != function
                                || !call_seeds
                                    .contains_key(&(BlockId(receipt.site().1), receipt.site().2))
                        })
                    {
                        return Err(error(
                            "K001",
                            "CPU omitted source has no exact earliest pre-cleanup call snapshot",
                            mapping.nodes[node].span,
                        ));
                    }
                    // The earliest authenticated call seed replays the whole
                    // lexical suffix. A later skipped producer is not a free
                    // owner, result, or replacement input.
                    continue;
                }
                regions.push(self.build_cpu_omitted_region(
                    &ir.program.functions[function],
                    mapping,
                    source_function,
                    function,
                    node,
                    &mapping.cpu_semantic_sites,
                    &mapping.cpu_semantic_ordinals,
                    semantic_registry,
                    CpuOmittedSeed::Original(checkpoint),
                    None,
                    ir.type_context(),
                    signatures,
                    limits,
                    authority,
                    &mut budget,
                )?);
                if checkpoint.kind == CpuCheckpointKind::Variant {
                    for receipt in crate::resources::cpu_excluded_alternatives(
                        self,
                        ir,
                        &ir.program.functions[function],
                        semantic_registry,
                        function,
                        source_function,
                        node,
                        checkpoint,
                        authority,
                        &mut receipt_budget,
                    )? {
                        regions.push(self.build_cpu_omitted_region(
                            &ir.program.functions[function],
                            mapping,
                            source_function,
                            function,
                            node,
                            &mapping.cpu_semantic_sites,
                            &mapping.cpu_semantic_ordinals,
                            semantic_registry,
                            CpuOmittedSeed::Original(checkpoint),
                            Some(receipt),
                            ir.type_context(),
                            signatures,
                            limits,
                            authority,
                            &mut budget,
                        )?);
                    }
                }
            }
            for (_, (node, checkpoint)) in call_seeds {
                regions.push(self.build_cpu_omitted_region(
                    &ir.program.functions[function],
                    mapping,
                    source_function,
                    function,
                    node,
                    &mapping.cpu_semantic_sites,
                    &mapping.cpu_semantic_ordinals,
                    semantic_registry,
                    CpuOmittedSeed::Original(checkpoint),
                    None,
                    ir.type_context(),
                    signatures,
                    limits,
                    authority,
                    &mut budget,
                )?);
            }
        }
        Ok(regions)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn cpu_resume_omitted_regions<'s>(
        &'s self,
        ir: &VerifiedProgram,
        region: &CpuOmittedRegion<'s>,
        node: usize,
        pending: CpuPendingCheckpoint,
        cursor: crate::ownership::ResourceCursor,
        signatures: &BTreeMap<String, crate::check::Signature>,
        limits: &crate::source::Limits,
        authority: &crate::check::CpuSourceAuthority<'_>,
    ) -> Result<Vec<CpuOmittedArtifact<'s>>, Diagnostic> {
        self.validate_ir_binding(ir)?;
        if pending.function != region.function
            || pending.node != node
            || !Arc::ptr_eq(&pending.region, &region.identity)
        {
            return Err(error(
                "K001",
                "CPU hypothetical snapshot was transplanted from another graph site",
                Span::default(),
            ));
        }
        if let CpuOmittedSeed::Original(checkpoint) = &region.seed {
            let belongs = self.functions.values().any(|mapping| {
                mapping
                    .traps
                    .values()
                    .chain(mapping.variant_entries.values())
                    .chain(mapping.cpu_sites.values())
                    .chain(mapping.cpu_calls.values())
                    .any(|actual| std::ptr::eq(actual, *checkpoint))
            });
            if !belongs {
                return Err(error(
                    "K001",
                    "CPU omitted checkpoint belongs to another source witness",
                    Span::default(),
                ));
            }
        }
        if let CpuOmittedSeed::Hypothetical { invocation, .. } = &region.seed
            && !Arc::ptr_eq(invocation, &self.source_invocation)
        {
            return Err(error(
                "K001",
                "CPU hypothetical checkpoint belongs to another invocation",
                Span::default(),
            ));
        }
        let original = ir.program.functions.get(region.function).ok_or_else(|| {
            error(
                "K001",
                "CPU hypothetical checkpoint names a foreign function",
                Span::default(),
            )
        })?;
        if region.graph.inputs != original.inputs
            || region.graph.input_modes != original.input_modes
            || region.graph.outputs != original.outputs
            || region.graph.result_loans != original.result_loans
            || region.graph.entry != original.entry
            || !region.graph.blocks.starts_with(&original.blocks)
        {
            return Err(error(
                "K001",
                "CPU hypothetical graph changed original source KIR",
                Span::default(),
            ));
        }
        let (&source_function, mapping) = self
            .functions
            .iter()
            .find(|(_, mapping)| mapping.emitted_function == region.function)
            .ok_or_else(|| {
                error(
                    "K001",
                    "CPU hypothetical checkpoint lacks original source mapping",
                    Span::default(),
                )
            })?;
        let checkpoint = TrapCheckpoint {
            block: pending.block,
            instruction_boundary: pending.instruction_boundary,
            locals: pending.locals,
            stack: pending.stack,
            cleanup_owned: pending.cleanup_owned,
            cursor,
            cpu_snapshot: Some(pending.snapshot),
            kind: pending.kind,
            cpu_call: pending.cpu_call,
        };
        let mut budget = SourceMappingBudget {
            nodes: 0,
            bytes: 0,
            max_nodes: limits.max_steps.min(8_000_000),
            max_bytes: limits
                .max_source_bytes
                .saturating_mul(16)
                .min(64 * 1024 * 1024),
            max_depth: limits.max_depth.min(256),
        };
        budget.charge(
            1,
            std::mem::size_of::<TrapCheckpoint>().saturating_add(2 * std::mem::size_of::<usize>()),
            mapping.nodes[node].span,
        )?;
        let checkpoint = Rc::new(checkpoint);
        let mut receipt_budget = crate::ownership::CursorBudget::new(
            budget.max_nodes,
            budget.max_nodes.saturating_mul(8),
            budget.max_bytes,
        );
        if let Some(receipts) = checkpoint
            .cursor
            .cpu_no_normal_call_receipts(&mut receipt_budget)
            .map_err(|cause| error(cause.code, cause.message, mapping.nodes[node].span))?
        {
            // A cursor that already carries a no-normal call receipt is replayed by that
            // call's own earliest continuation seed. Only the call's post-call checkpoint
            // resumes as a bottom region; every later checkpoint of the same replay is
            // covered by it and is not a free owner, result, or replacement input.
            let own_call = checkpoint.kind == CpuCheckpointKind::CallContinuation
                && checkpoint.call_continuation().is_some_and(|call| {
                    !receipts.is_empty()
                        && receipts.iter().all(|receipt| {
                            receipt.site()
                                == (region.function, call.call_site().0.0, call.call_site().1)
                        })
                });
            if !own_call {
                return Ok(Vec::new());
            }
        }
        let exclusions = if checkpoint.kind == CpuCheckpointKind::Variant {
            crate::resources::cpu_excluded_alternatives(
                self,
                ir,
                &region.graph,
                &region.cpu_semantics,
                region.function,
                source_function,
                node,
                &checkpoint,
                authority,
                &mut receipt_budget,
            )?
        } else {
            Vec::new()
        };
        budget.charge(
            exclusions.len().saturating_add(1),
            exclusions.len().saturating_add(1).saturating_mul(
                std::mem::size_of::<CpuOmittedArtifact<'_>>()
                    + std::mem::size_of::<CpuBottomDescriptor<'_>>(),
            ),
            mapping.nodes[node].span,
        )?;
        let mut artifacts = Vec::new();
        artifacts
            .try_reserve_exact(exclusions.len().saturating_add(1))
            .map_err(|_| {
                error(
                    "K900",
                    "CPU omitted artifact reservation failed",
                    mapping.nodes[node].span,
                )
            })?;
        let seed = CpuOmittedSeed::Hypothetical {
            invocation: Arc::clone(&self.source_invocation),
            checkpoint,
        };
        artifacts.push(self.build_cpu_omitted_region(
            &region.graph,
            mapping,
            source_function,
            region.function,
            node,
            &region.semantic_sites,
            &region.semantic_ordinals,
            &region.cpu_semantics,
            seed.clone(),
            None,
            ir.type_context(),
            signatures,
            limits,
            authority,
            &mut budget,
        )?);
        for receipt in exclusions {
            artifacts.push(self.build_cpu_omitted_region(
                &region.graph,
                mapping,
                source_function,
                region.function,
                node,
                &region.semantic_sites,
                &region.semantic_ordinals,
                &region.cpu_semantics,
                seed.clone(),
                Some(receipt),
                ir.type_context(),
                signatures,
                limits,
                authority,
                &mut budget,
            )?);
        }
        Ok(artifacts)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_cpu_omitted_graph<'s>(
        &'s self,
        base: &Function,
        mapping: &SourceFunction<'a>,
        source_function: usize,
        function: usize,
        node: usize,
        semantic_sites: &BTreeMap<(BlockId, usize), usize>,
        semantic_ordinals: &BTreeMap<(BlockId, usize), u32>,
        semantic_registry: &Arc<CpuSemanticRegistry>,
        seed: CpuOmittedSeed<'s>,
        context: &crate::type_context::TypeContext,
        signatures: &BTreeMap<String, crate::check::Signature>,
        limits: &crate::source::Limits,
        authority: &crate::check::CpuSourceAuthority<'_>,
        budget: &mut SourceMappingBudget,
        declaration: bool,
    ) -> Result<CpuOmittedRegion<'s>, Diagnostic> {
        let checkpoint = seed.checkpoint();
        let source = *mapping.nodes.get(node).ok_or_else(|| {
            error(
                "K001",
                "CPU omitted checkpoint lacks its original node",
                mapping.function.span,
            )
        })?;
        authority.node_types(source_function, source)?;
        let initial_work = budget.nodes;
        let initial_bytes = budget.bytes;
        let paths = mapping.cpu_continuation_path(
            node,
            matches!(
                checkpoint.kind,
                CpuCheckpointKind::NodeEntry | CpuCheckpointKind::Variant
            ),
            budget,
        )?;
        let original_values = base.blocks.iter().flat_map(|block| {
            block
                .parameters
                .iter()
                .copied()
                .chain(block.semantic_instructions().flat_map(|instruction| {
                    instruction
                        .kind
                        .operands()
                        .into_iter()
                        .chain(instruction.kind.outputs())
                }))
        });
        let mut next = 0usize;
        let mut entries = base.blocks.len();
        let mut next_region = u32::try_from(
            mapping
                .cpu_scope_ids
                .len()
                .saturating_add(mapping.cpu_projection_ids.len()),
        )
        .ok()
        .and_then(|count| count.checked_add(1))
        .ok_or_else(|| error("K900", "CPU omitted scope namespace exhausted", source.span))?;
        for value in original_values {
            next = next.max(value.id.0.checked_add(1).ok_or_else(|| {
                error("K900", "CPU omitted SSA namespace exhausted", source.span)
            })?);
            entries = entries.saturating_add(1);
        }
        for instruction in base
            .blocks
            .iter()
            .flat_map(BasicBlock::semantic_instructions)
        {
            let bytes = match &instruction.kind {
                InstructionKind::OctetLiteral { data, .. } => data.bytes().len(),
                InstructionKind::Call { callee, .. } => callee.len(),
                InstructionKind::Cpu(CpuInstruction::Spawn { worker, .. }) => {
                    worker.callee.len().saturating_add(
                        worker
                            .type_arguments
                            .len()
                            .saturating_mul(std::mem::size_of::<Type>()),
                    )
                }
                _ => 0,
            };
            budget.charge(1, bytes, source.span)?;
            let region = match &instruction.kind {
                InstructionKind::FieldProjectBegin { region, .. }
                | InstructionKind::OctetProjectBegin { region, .. }
                | InstructionKind::Cpu(CpuInstruction::ScopeEnter { region, .. }) => Some(*region),
                _ => None,
            };
            if let Some(region) = region {
                next_region = next_region.max(region.checked_add(1).ok_or_else(|| {
                    error(
                        "K900",
                        "CPU omitted region namespace exhausted",
                        source.span,
                    )
                })?);
            }
        }
        budget.charge(entries, entries.saturating_mul(256), source.span)?;
        let name_bytes = base
            .source_names
            .values()
            .flatten()
            .fold(0usize, |bytes, name| {
                bytes.saturating_add(name.len()).saturating_add(32)
            });
        budget.charge(base.source_names.len(), name_bytes, source.span)?;
        let snapshot = checkpoint.cpu_snapshot.as_ref().ok_or_else(|| {
            error(
                "K001",
                "CPU omitted checkpoint has no actual Builder snapshot",
                source.span,
            )
        })?;
        let snapshot = snapshot.clone();
        let mut actual = BTreeMap::new();
        for value in checkpoint
            .locals
            .values()
            .chain(&checkpoint.stack)
            .chain(&checkpoint.cleanup_owned)
            .chain(&snapshot.borrowed_inputs)
            .chain(&snapshot.cpu_inout_roots)
            .chain(&snapshot.cpu_node_stack)
            .chain(&snapshot.cpu_node_locals)
            .chain(&snapshot.cpu_node_values)
            .chain(snapshot.retained_parents.values().flatten())
            .chain(snapshot.cpu_scopes.iter().flat_map(|scope| &scope.prefix))
            .chain(
                snapshot
                    .cpu_captures
                    .values()
                    .flatten()
                    .map(|(_, value, _)| value),
            )
        {
            budget.charge(1, 64, source.span)?;
            if actual
                .insert(value.id, *value)
                .is_some_and(|old: Value| old.ty != value.ty)
            {
                return Err(error(
                    "K001",
                    "CPU snapshot changes an actual SSA sort",
                    source.span,
                ));
            }
        }
        for (projection, _, parent) in &snapshot.active_projections {
            actual.insert(projection.id, *projection);
            actual.insert(parent.id, *parent);
        }
        semantic_registry.validate_authority(authority)?;
        let inherited = semantic_registry
            .functions
            .get(&function)
            .filter(|inherited| {
                inherited.source_function == source_function && inherited.matches_interface(base)
            })
            .ok_or_else(|| {
                error(
                    "K001",
                    "CPU continuation registry belongs to another exact source function",
                    source.span,
                )
            })?;
        budget.charge(
            inherited.retirements.len(),
            inherited.retirements.len().saturating_mul(96),
            source.span,
        )?;
        let retirement_ranges = inherited
            .retirements
            .iter()
            .map(|(marker, span)| (*marker, span.range))
            .collect();
        let cfg = semantic_registry.retained_original_cfg(function)?;
        budget.charge(cfg.len(), cfg.len().saturating_mul(128), source.span)?;
        let next_cfg = cfg
            .values()
            .map(|entry| entry.ordinal)
            .max()
            .map_or(Ok(0), |ordinal| {
                ordinal
                    .checked_add(1)
                    .ok_or_else(|| error("K900", "CPU occurrence ordinal exhausted", source.span))
            })?;
        let mut b = Builder {
            signatures,
            type_context: context,
            shared_source: true,
            cpu: Some(authority),
            cpu_bottom: declaration.then(|| bottom::CpuBottomBuilderState::new(source_function)),
            cpu_scopes: snapshot.cpu_scopes,
            cpu_captures: snapshot.cpu_captures,
            cpu_scope_ids: Some(&mapping.cpu_scope_ids),
            cpu_projection_ids: Some(&mapping.cpu_projection_ids),
            cpu_block_ids: Some(&mapping.cpu_block_ids),
            cpu_lexical_stack: snapshot.cpu_lexical_stack,
            cpu_retirement_roles: snapshot.cpu_retirement_roles,
            cpu_capture_values: snapshot.cpu_capture_values,
            cpu_inout_roots: snapshot.cpu_inout_roots,
            cpu_node_stack: snapshot.cpu_node_stack,
            cpu_node_locals: snapshot.cpu_node_locals,
            cpu_node_values: snapshot.cpu_node_values,
            cpu_cleanup: snapshot.cpu_cleanup,
            cpu_node_event: snapshot.cpu_node_event,
            cpu_enclosing_events: snapshot.cpu_enclosing_events,
            blocks: base
                .blocks
                .iter()
                .map(|block| BuildingBlock {
                    parameters: block.parameters.clone(),
                    instructions: block.instructions.clone(),
                    terminator: Some(block.terminator.clone()),
                })
                .collect(),
            current: BlockId(base.blocks.len()),
            next,
            names: base.source_names.clone(),
            aliases: snapshot.aliases,
            retired: snapshot.retired,
            max_depth: limits.max_depth.min(256),
            instruction_count: 0,
            max_instructions: limits.max_steps.min(8_000_000),
            cleanup_owned: snapshot.cleanup_owned,
            borrowed_inputs: snapshot.borrowed_inputs,
            projected: snapshot.projected,
            retained: snapshot.retained,
            retained_parents: snapshot.retained_parents,
            octet_projected: snapshot.octet_projected,
            active_projections: snapshot.active_projections,
            source_projections: snapshot.source_projections,
            source_joins: BTreeMap::new(),
            source_field_actions: BTreeMap::new(),
            source_variant_entries: BTreeMap::new(),
            cpu_sites: BTreeMap::new(),
            cpu_calls: Vec::new(),
            cpu_semantic_sites: semantic_sites.clone(),
            cpu_semantic_ordinals: semantic_ordinals.clone(),
            cpu_retirement_ranges: retirement_ranges,
            cpu_current_node: None,
            cpu_cfg_origins: cfg.clone(),
            cpu_next_cfg_ordinal: next_cfg,
            cpu_active_body: snapshot.cpu_active_body,
            cpu_body_phase: snapshot.cpu_body_phase,
            cpu_lexical_origins: snapshot.cpu_lexical_origins,
            cpu_terminator_origin: None,
            next_region,
            node_ids: Some(&mapping.node_ids),
            lowered_nodes: BTreeSet::new(),
            traps: Vec::new(),
            mapping_budget: budget,
        };
        let (entry, resume) = if checkpoint.kind == CpuCheckpointKind::CallContinuation {
            if !declaration {
                return Err(error(
                    "K001",
                    "CPU call continuation requires its sealed no-normal declaration lane",
                    source.span,
                ));
            }
            let call = checkpoint.call_continuation().ok_or_else(|| {
                error(
                    "K001",
                    "CPU call continuation lost its original pre-cleanup source snapshot",
                    source.span,
                )
            })?;
            if !call.matches_checkpoint(
                base,
                checkpoint.block,
                checkpoint.instruction_boundary,
                &checkpoint.stack,
            ) {
                return Err(error(
                    "K001",
                    "CPU call continuation changed its exact output declarations or normal cleanup entry",
                    source.span,
                ));
            }
            let copied = bottom::clone_call_cleanup(
                base,
                call.normal_entry(),
                call.cleanup_end(),
                BlockId(b.blocks.len()),
                semantic_sites,
                semantic_ordinals,
                &b.cpu_retirement_ranges,
                &b.cpu_cfg_origins,
                b.mapping_budget,
                source.span,
            )?;
            let entry = copied.entry;
            let resume = copied.resume;
            b.blocks.extend(copied.blocks);
            b.cpu_semantic_sites.extend(copied.semantic_sites);
            b.cpu_semantic_ordinals.extend(copied.semantic_ordinals);
            b.cpu_retirement_ranges.extend(copied.retirement_ranges);
            b.cpu_cfg_origins.extend(copied.cfg_origins);
            let (work, bytes) = call
                .post_cleanup
                .continuation_copy_cost()
                .map_err(|cause| error(cause.code, cause.message, source.span))?;
            b.mapping_budget.charge(work, bytes, source.span)?;
            // Metadata follows the copied canonical cleanup. The immutable
            // actual cursor and its pre-cleanup masks/loans remain untouched.
            b.cpu_install_snapshot(call.post_cleanup.clone());
            (entry, resume)
        } else {
            let entry = if declaration {
                b.block_id(std::iter::empty())?
            } else {
                b.block_id(actual.values().map(|value| value.ty))?
            };
            (entry, entry)
        };
        let entry_bindings: Vec<_> = if declaration {
            Vec::new()
        } else {
            b.blocks[entry.0]
                .parameters
                .iter()
                .copied()
                .zip(actual.values().copied())
                .collect()
        };
        let replacements: BTreeMap<_, _> = entry_bindings
            .iter()
            .map(|(parameter, actual)| (actual.id, *parameter))
            .collect();
        for (parameter, actual) in &entry_bindings {
            let origin = b.origin(actual.id);
            b.aliases.insert(parameter.id, origin);
            if let Some(names) = b.names.get(&actual.id).cloned() {
                b.names.insert(parameter.id, names);
            }
        }
        b.cpu_remap_snapshot(&replacements);
        b.current = resume;
        let remap = |value: &Value| replacements.get(&value.id).copied().unwrap_or(*value);
        let mut locals: BTreeMap<_, _> = checkpoint
            .locals
            .iter()
            .map(|(name, value)| (name.clone(), remap(value)))
            .collect();
        let mut stack: Vec<_> = if checkpoint.kind == CpuCheckpointKind::Terminal {
            for value in checkpoint.stack.iter().map(remap) {
                if b.is_affine(value.ty)
                    && !b.is_named(value, &locals)
                    && !b
                        .cleanup_owned
                        .iter()
                        .any(|old| b.origin(old.id) == b.origin(value.id))
                {
                    b.cleanup_owned.push(value);
                }
            }
            Vec::new()
        } else {
            checkpoint.stack.iter().map(remap).collect()
        };
        let mut live = true;
        for (depth, frame) in paths.iter().enumerate() {
            b.cpu_active_body = mapping.original_continuation_body(frame)?;
            b.cpu_body_phase = CpuOriginalBodyPhase::Active;
            let source_depth = paths.len().saturating_sub(depth + 1);
            b.cpu_resume_enclosing(frame.owner.map(|(owner, _)| owner))?;
            if live {
                live = if depth == 0
                    && checkpoint.kind == CpuCheckpointKind::Variant
                    && matches!(source.kind, NodeKind::SharedMatch { .. })
                {
                    let enclosing_node = b.cpu_current_node;
                    let enclosing_event = b.cpu_node_event;
                    let enclosing_depth = b.cpu_enclosing_events.len();
                    if let Some(enclosing) = enclosing_node {
                        b.mapping_budget.charge(
                            1,
                            std::mem::size_of::<(usize, u32)>(),
                            source.span,
                        )?;
                        b.cpu_enclosing_events.push((enclosing, enclosing_event));
                    }
                    b.cpu_current_node = Some(node);
                    b.cpu_node_event = checkpoint
                        .cpu_snapshot
                        .as_ref()
                        .expect("CPU checkpoint snapshot authenticated")
                        .cpu_node_event;
                    let live = b.lower_prepared_variant_match(
                        source,
                        Some(node),
                        &mut stack,
                        &mut locals,
                        source_depth,
                    )?;
                    b.cpu_current_node = enclosing_node;
                    b.cpu_node_event = enclosing_event;
                    b.cpu_enclosing_events.truncate(enclosing_depth);
                    if live {
                        b.lower_block_with_exit(
                            &frame.nodes[frame.resume + 1..],
                            &mut stack,
                            &mut locals,
                            source_depth,
                            frame.owner.is_none(),
                        )?
                    } else {
                        false
                    }
                } else {
                    b.lower_block_with_exit(
                        &frame.nodes[frame.resume..],
                        &mut stack,
                        &mut locals,
                        source_depth,
                        frame.owner.is_none(),
                    )?
                };
            }
            if !live {
                break;
            }
            b.cpu_close_prefix(
                frame.nodes,
                frame.resume,
                &mut stack,
                &mut locals,
                source.span,
                frame.owner.is_none(),
            )?;
            if let Some((owner, kind)) = frame.owner {
                live =
                    b.cpu_close_continuation(owner, kind, &mut stack, &mut locals, source_depth)?;
            }
        }
        if live {
            b.cpu_body_phase = CpuOriginalBodyPhase::ContinuationStop;
            b.cpu_current_node = None;
            b.cpu_cleanup = true;
            b.set_cpu_node_state(&stack, &locals, source.span)?;
            b.cleanup_trap(&stack, source.span)?;
            b.terminate(Terminator::Trap { span: source.span })?;
        }
        for covered in &b.lowered_nodes {
            authority.node_types(source_function, mapping.nodes[*covered])?;
        }
        let mut pending = BTreeMap::new();
        b.mapping_budget.charge(1, 32, source.span)?;
        let identity = Arc::new(());
        for (node, checkpoint) in std::mem::take(&mut b.traps)
            .into_iter()
            .chain(std::mem::take(&mut b.cpu_calls))
            .chain(std::mem::take(&mut b.cpu_sites))
            .chain(std::mem::take(&mut b.source_variant_entries))
        {
            let snapshot = checkpoint.cpu_snapshot.ok_or_else(|| {
                error(
                    "K001",
                    "hypothetical CPU terminal lost its Builder snapshot",
                    source.span,
                )
            })?;
            pending.insert(
                (
                    node,
                    checkpoint.block,
                    checkpoint.instruction_boundary,
                    checkpoint.kind,
                ),
                CpuPendingCheckpoint {
                    region: Arc::clone(&identity),
                    function,
                    node,
                    block: checkpoint.block,
                    instruction_boundary: checkpoint.instruction_boundary,
                    kind: checkpoint.kind,
                    locals: checkpoint.locals,
                    stack: checkpoint.stack,
                    cleanup_owned: checkpoint.cleanup_owned,
                    snapshot,
                    cpu_call: checkpoint.cpu_call,
                },
            );
        }
        let cfg_origins = b.cpu_cfg_origins;
        let semantic_sites = Arc::new(b.cpu_semantic_sites);
        let semantic_ordinals = Arc::new(b.cpu_semantic_ordinals);
        let blocks = b
            .blocks
            .into_iter()
            .enumerate()
            .map(|(index, block)| {
                Ok(BasicBlock {
                    id: BlockId(index),
                    parameters: block.parameters,
                    instructions: block.instructions,
                    terminator: block.terminator.ok_or_else(|| {
                        error(
                            "K001",
                            "CPU omitted Builder left an unterminated block",
                            source.span,
                        )
                    })?,
                })
            })
            .collect::<Result<_, Diagnostic>>()?;
        let graph = Function {
            name: base.name.clone(),
            inputs: base.inputs.clone(),
            input_modes: base.input_modes.clone(),
            outputs: base.outputs.clone(),
            result_loans: base.result_loans.clone(),
            entry: base.entry,
            blocks,
            source_names: b.names,
        };
        let cpu_semantics = semantic_registry.with_function(
            function,
            source_function,
            &graph,
            mapping,
            &semantic_sites,
            &semantic_ordinals,
            &b.cpu_retirement_ranges,
            &cfg_origins,
            authority,
            b.mapping_budget,
        )?;
        let construction_work = b.mapping_budget.nodes.saturating_sub(initial_work);
        let construction_bytes = b.mapping_budget.bytes.saturating_sub(initial_bytes);
        Ok(CpuOmittedRegion {
            function,
            covered_nodes: b.lowered_nodes,
            seed,
            graph,
            entry,
            entry_bindings,
            pending,
            semantic_sites,
            semantic_ordinals,
            cpu_semantics,
            source_invocation: Arc::clone(&self.source_invocation),
            source_function,
            construction_work,
            construction_bytes,
            seed_node: node,
            identity,
            historical_blocks: base.blocks.len(),
            bottom: b.cpu_bottom,
        })
    }
}

struct BuildingBlock {
    parameters: Vec<Value>,
    instructions: Vec<Instruction>,
    terminator: Option<Terminator>,
}
struct LoopHeader {
    keys: Vec<String>,
    visible: usize,
    header: BlockId,
    header_slots: Vec<usize>,
    parameters: Vec<Value>,
    condition_locals: BTreeMap<String, Value>,
    carried: Vec<Value>,
}
struct LoopBody {
    header: Box<LoopHeader>,
    condition_values: Vec<Value>,
    condition_cleanup: Vec<Value>,
    condition_retired: BTreeSet<ValueId>,
    condition_projections: Vec<(Value, u32, Value)>,
    condition_slots: Vec<usize>,
    body_locals: BTreeMap<String, Value>,
    after: Vec<Value>,
    exit: BlockId,
    visible_after: usize,
}
struct BranchArm {
    retired: BTreeSet<ValueId>,
    live: bool,
    end: BlockId,
    stack: Vec<Value>,
    locals: BTreeMap<String, Value>,
    initial: BTreeMap<String, Value>,
    projections: Vec<(Value, u32, Value)>,
    cleanup: Vec<Value>,
}
type VariantArmResult = (
    BlockId,
    Vec<Value>,
    BTreeMap<String, Value>,
    Vec<Value>,
    Vec<(Value, u32, Value)>,
);

// Keep only live match state in the recursive lowering frame. Preparation and
// SSA join construction have disjoint scratch space in nonrecursive helpers.
struct VariantMatchState<'a> {
    union_type: InterfaceSort,
    arms: SourceMatchArms<'a>,
    empty_failure: bool,
    cpu: Option<(ast::CpuMatchKind, Vec<Vec<InterfaceSort>>)>,
    input: Value,
    borrowed_variant: bool,
    prefix: Vec<Value>,
    original_locals: BTreeMap<String, Value>,
    original_cleanup: Vec<Value>,
    original_projections: Vec<(Value, u32, Value)>,
    original_retired: BTreeSet<ValueId>,
    entries: Vec<(usize, BlockId)>,
    results: Vec<VariantArmResult>,
    retired: BTreeSet<ValueId>,
    exit_children: BTreeMap<BlockId, CpuAstChild>,
}

struct VariantArmState {
    row: Vec<Value>,
    bindings: BTreeMap<String, Value>,
}

pub(crate) enum SourceMatchArms<'a> {
    Nominal(&'a [(usize, ast::Block)]),
    Shared([&'a ast::Block; 2]),
    Cpu(&'a [ast::Block]),
}
impl<'a> SourceMatchArms<'a> {
    pub(crate) fn new(node: &'a ast::Node) -> Option<Self> {
        match &node.kind {
            NodeKind::Cpu(ast::CpuOperation::Match { arms, .. }) => Some(Self::Cpu(arms)),
            NodeKind::VariantMatch { arms, .. } => Some(Self::Nominal(arms)),
            NodeKind::SharedMatch {
                success_body,
                failure_body,
                ..
            } => Some(Self::Shared([success_body, failure_body])),
            _ => None,
        }
    }
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Nominal(arms) => arms.len(),
            Self::Shared(_) => 2,
            Self::Cpu(arms) => arms.len(),
        }
    }
    pub(crate) fn arm(&self, index: usize) -> (&'a usize, &'a ast::Block) {
        match self {
            Self::Nominal(arms) => {
                let (tag, body) = &arms[index];
                (tag, body)
            }
            Self::Shared(arms) => (if index == 0 { &0 } else { &1 }, arms[index]),
            Self::Cpu(arms) => {
                const TAGS: [usize; 6] = [0, 1, 2, 3, 4, 5];
                (&TAGS[index], &arms[index])
            }
        }
    }
}
#[derive(Clone)]
struct CpuLoweringScope {
    name: String,
    region: u32,
    prefix: Vec<Value>,
}

struct Builder<'a> {
    signatures: &'a BTreeMap<String, crate::check::Signature>,
    type_context: &'a crate::type_context::TypeContext,
    shared_source: bool,
    cpu: Option<&'a crate::check::CpuSourceAuthority<'a>>,
    cpu_scopes: Vec<CpuLoweringScope>,
    cpu_captures: BTreeMap<ValueId, Vec<(usize, Value, ParameterMode)>>,
    cpu_scope_ids: Option<&'a BTreeMap<usize, u32>>,
    cpu_projection_ids: Option<&'a BTreeMap<usize, u32>>,
    cpu_block_ids: Option<&'a BTreeMap<usize, usize>>,
    cpu_lexical_stack: Vec<CpuLexicalBoundary>,
    cpu_retirement_roles: BTreeMap<ValueId, CpuRetirementOwnership>,
    cpu_bottom: Option<bottom::CpuBottomBuilderState>,
    cpu_capture_values: BTreeSet<ValueId>,
    cpu_inout_roots: Vec<Value>,
    cpu_node_stack: Vec<Value>,
    cpu_node_locals: Vec<Value>,
    cpu_node_values: Vec<Value>,
    cpu_cleanup: bool,
    cpu_sites: BTreeMap<usize, PendingTrap>,
    cpu_calls: Vec<(usize, PendingTrap)>,
    cpu_semantic_sites: BTreeMap<(BlockId, usize), usize>,
    cpu_semantic_ordinals: BTreeMap<(BlockId, usize), u32>,
    cpu_retirement_ranges: BTreeMap<(BlockId, usize), CpuRetirementRange>,
    cpu_node_event: u32,
    cpu_enclosing_events: Vec<(usize, u32)>,
    cpu_current_node: Option<usize>,
    blocks: Vec<BuildingBlock>,
    current: BlockId,
    next: usize,
    names: BTreeMap<ValueId, Vec<String>>,
    aliases: BTreeMap<ValueId, ValueId>,
    retired: BTreeSet<ValueId>,
    max_depth: usize,
    instruction_count: usize,
    max_instructions: usize,
    cleanup_owned: Vec<Value>,
    borrowed_inputs: Vec<Value>,
    projected: BTreeSet<ValueId>,
    retained: BTreeMap<ValueId, ParameterMode>,
    retained_parents: BTreeMap<ValueId, Vec<Value>>,
    octet_projected: BTreeSet<ValueId>,
    active_projections: Vec<(Value, u32, Value)>,
    source_projections: BTreeMap<usize, (Value, u32, Value)>,
    source_joins: BTreeMap<usize, JoinTransfer>,
    source_field_actions: BTreeMap<usize, SourceFieldAction>,
    source_variant_entries: BTreeMap<usize, PendingTrap>,
    next_region: u32,
    node_ids: Option<&'a BTreeMap<usize, usize>>,
    lowered_nodes: BTreeSet<usize>,
    traps: Vec<(usize, PendingTrap)>,
    mapping_budget: &'a mut SourceMappingBudget,
    cpu_cfg_origins: BTreeMap<CpuOriginalCfgRole, CpuCfgEmission>,
    cpu_next_cfg_ordinal: u64,
    cpu_active_body: CpuBuilderBody,
    cpu_body_phase: CpuOriginalBodyPhase,
    cpu_lexical_origins: BTreeMap<CpuLexicalBoundary, CpuBuilderBody>,
    cpu_terminator_origin: Option<CpuBuilderOrigin>,
}
impl Builder<'_> {
    fn cpu_enter_lexical_block(
        &mut self,
        nodes: &[ast::Node],
        depth: usize,
    ) -> Result<(Option<CpuLexicalBoundary>, bool), Diagnostic> {
        if self.cpu.is_none() {
            return Ok((None, false));
        }
        let span = nodes.first().map_or(Span::default(), |node| node.span);
        if depth == 0 {
            if self.cpu_lexical_stack.last() != Some(&CpuLexicalBoundary::Function) {
                return Err(error(
                    "K001",
                    "CPU function body has an unclosed lexical descendant",
                    span,
                ));
            }
            return Ok((Some(CpuLexicalBoundary::Function), false));
        }
        if let Some(
            boundary @ (CpuLexicalBoundary::Scope { node, .. }
            | CpuLexicalBoundary::Projection { node, .. }),
        ) = self.cpu_lexical_stack.last().copied()
            && self.cpu_current_node == Some(node)
        {
            return Ok((Some(boundary), false));
        }
        let Some(first) = nodes.first() else {
            return Ok((None, false));
        };
        let node = self
            .node_ids
            .and_then(|ids| ids.get(&(first as *const ast::Node as usize)))
            .copied()
            .ok_or_else(|| {
                error(
                    "K001",
                    "CPU lexical block lacks its original first source node",
                    span,
                )
            })?;
        let first_node = self
            .cpu_block_ids
            .and_then(|ids| ids.get(&node))
            .copied()
            .ok_or_else(|| {
                error(
                    "K001",
                    "CPU lexical block lacks its frozen direct-body identity",
                    span,
                )
            })?;
        let boundary = CpuLexicalBoundary::Block { first_node };
        if self.cpu_lexical_stack.last() == Some(&boundary) {
            return Ok((Some(boundary), false));
        }
        self.cpu_push_boundary(boundary, span)?;
        Ok((Some(boundary), true))
    }

    fn projection_region(&mut self, node: &ast::Node) -> Result<u32, Diagnostic> {
        if self.cpu.is_some() {
            let node_id = self
                .node_ids
                .and_then(|ids| ids.get(&(node as *const ast::Node as usize)))
                .copied()
                .ok_or_else(|| {
                    error(
                        "K001",
                        "CPU projection has no original source identity",
                        node.span,
                    )
                })?;
            return self
                .cpu_projection_ids
                .and_then(|ids| ids.get(&node_id))
                .copied()
                .ok_or_else(|| {
                    error(
                        "K001",
                        "CPU projection lacks its pre-reserved lexical region",
                        node.span,
                    )
                });
        }
        let region = self.next_region;
        self.next_region = region
            .checked_add(1)
            .ok_or_else(|| error("K900", "projection region namespace exhausted", node.span))?;
        Ok(region)
    }

    fn cpu_snapshot(&mut self, span: Span) -> Result<Option<CpuLoweringSnapshot>, Diagnostic> {
        if self.cpu.is_none() {
            return Ok(None);
        }
        let entries = self
            .aliases
            .len()
            .saturating_add(self.retired.len())
            .saturating_add(self.cleanup_owned.len())
            .saturating_add(self.borrowed_inputs.len())
            .saturating_add(self.projected.len())
            .saturating_add(self.retained.len())
            .saturating_add(self.retained_parents.len())
            .saturating_add(self.retained_parents.values().map(Vec::len).sum::<usize>())
            .saturating_add(self.octet_projected.len())
            .saturating_add(self.active_projections.len())
            .saturating_add(self.source_projections.len())
            .saturating_add(self.cpu_scopes.len())
            .saturating_add(
                self.cpu_scopes
                    .iter()
                    .map(|scope| scope.prefix.len())
                    .sum::<usize>(),
            )
            .saturating_add(self.cpu_captures.len())
            .saturating_add(self.cpu_captures.values().map(Vec::len).sum::<usize>())
            .saturating_add(self.cpu_capture_values.len())
            .saturating_add(self.cpu_inout_roots.len())
            .saturating_add(self.cpu_node_stack.len())
            .saturating_add(self.cpu_node_locals.len())
            .saturating_add(self.cpu_node_values.len())
            .saturating_add(self.cpu_enclosing_events.len())
            .saturating_add(self.cpu_lexical_stack.len())
            .saturating_add(self.cpu_lexical_origins.len())
            .saturating_add(self.cpu_retirement_roles.len());
        let names = self
            .cpu_scopes
            .iter()
            .map(|scope| scope.name.len())
            .sum::<usize>();
        self.mapping_budget.charge(
            entries,
            entries.saturating_mul(128).saturating_add(names),
            span,
        )?;
        Ok(Some(CpuLoweringSnapshot {
            aliases: self.aliases.clone(),
            retired: self.retired.clone(),
            cleanup_owned: self.cleanup_owned.clone(),
            borrowed_inputs: self.borrowed_inputs.clone(),
            projected: self.projected.clone(),
            retained: self.retained.clone(),
            retained_parents: self.retained_parents.clone(),
            octet_projected: self.octet_projected.clone(),
            active_projections: self.active_projections.clone(),
            source_projections: self.source_projections.clone(),
            cpu_scopes: self.cpu_scopes.clone(),
            cpu_captures: self.cpu_captures.clone(),
            cpu_capture_values: self.cpu_capture_values.clone(),
            cpu_inout_roots: self.cpu_inout_roots.clone(),
            cpu_node_stack: self.cpu_node_stack.clone(),
            cpu_node_locals: self.cpu_node_locals.clone(),
            cpu_node_values: self.cpu_node_values.clone(),
            cpu_cleanup: self.cpu_cleanup,
            cpu_node_event: self.cpu_node_event,
            cpu_enclosing_events: self.cpu_enclosing_events.clone(),
            cpu_active_body: self.cpu_active_body,
            cpu_body_phase: self.cpu_body_phase,
            cpu_lexical_origins: self.cpu_lexical_origins.clone(),
            cpu_lexical_stack: self.cpu_lexical_stack.clone(),
            cpu_retirement_roles: self.cpu_retirement_roles.clone(),
        }))
    }
    fn cpu_resume_enclosing(&mut self, owner: Option<&ast::Node>) -> Result<(), Diagnostic> {
        let Some(owner) = owner else {
            self.cpu_current_node = None;
            self.cpu_node_event = 0;
            self.cpu_enclosing_events.clear();
            return Ok(());
        };
        let node = self
            .node_ids
            .and_then(|ids| ids.get(&(owner as *const ast::Node as usize)))
            .copied()
            .ok_or_else(|| {
                error(
                    "K001",
                    "CPU continuation ancestor lacks original source identity",
                    owner.span,
                )
            })?;
        let position = self
            .cpu_enclosing_events
            .iter()
            .rposition(|(source, _)| *source == node)
            .ok_or_else(|| {
                error(
                    "K001",
                    "CPU continuation lost its saved ancestor event phase",
                    owner.span,
                )
            })?;
        self.cpu_current_node = Some(node);
        self.cpu_node_event = self.cpu_enclosing_events[position].1;
        self.cpu_enclosing_events.truncate(position);
        Ok(())
    }

    fn cpu_remap_snapshot(&mut self, replacements: &BTreeMap<ValueId, Value>) {
        let remap = |value: &mut Value| {
            if let Some(parameter) = replacements.get(&value.id) {
                *value = *parameter;
            }
        };
        for value in self
            .cleanup_owned
            .iter_mut()
            .chain(&mut self.borrowed_inputs)
            .chain(&mut self.cpu_inout_roots)
            .chain(&mut self.cpu_node_stack)
            .chain(&mut self.cpu_node_locals)
            .chain(&mut self.cpu_node_values)
            .chain(self.retained_parents.values_mut().flatten())
        {
            remap(value);
        }
        for (projection, _, parent) in &mut self.active_projections {
            remap(projection);
            remap(parent);
        }
        for (projection, _, parent) in self.source_projections.values_mut() {
            remap(projection);
            remap(parent);
        }
        for scope in &mut self.cpu_scopes {
            for value in &mut scope.prefix {
                remap(value);
            }
        }
        for (_, value, _) in self.cpu_captures.values_mut().flatten() {
            remap(value);
        }
        self.cpu_capture_values = self
            .cpu_capture_values
            .iter()
            .map(|id| replacements.get(id).map_or(*id, |value| value.id))
            .collect();
        self.cpu_retirement_roles = std::mem::take(&mut self.cpu_retirement_roles)
            .into_iter()
            .map(|(id, role)| (replacements.get(&id).map_or(id, |value| value.id), role))
            .collect();
    }

    fn cpu_close_prefix(
        &mut self,
        nodes: &[ast::Node],
        prefix_len: usize,
        stack: &mut [Value],
        locals: &mut BTreeMap<String, Value>,
        span: Span,
        root: bool,
    ) -> Result<(), Diagnostic> {
        let prefix = nodes.get(..prefix_len).ok_or_else(|| {
            error(
                "K001",
                "CPU continuation prefix exceeds its original block",
                span,
            )
        })?;
        let boundary = *self.cpu_lexical_stack.last().ok_or_else(|| {
            error(
                "K001",
                "CPU continuation has no active lexical boundary",
                span,
            )
        })?;
        if let Some(first) = nodes.first() {
            let id = self
                .node_ids
                .and_then(|ids| ids.get(&(first as *const ast::Node as usize)))
                .copied()
                .ok_or_else(|| {
                    error(
                        "K001",
                        "CPU continuation block lost its original first node",
                        span,
                    )
                })?;
            let direct = self
                .cpu_block_ids
                .and_then(|ids| ids.get(&id))
                .copied()
                .ok_or_else(|| {
                    error(
                        "K001",
                        "CPU continuation has no frozen direct block identity",
                        span,
                    )
                })?;
            if matches!(boundary, CpuLexicalBoundary::Block { first_node } if first_node != direct)
            {
                return Err(error(
                    "K001",
                    "CPU continuation closes a different lexical block",
                    span,
                ));
            }
        }
        let mut values = Vec::new();
        for node in prefix.iter().rev() {
            let NodeKind::Let(name) = &node.kind else {
                continue;
            };
            if root {
                locals.remove(name);
            } else if let Some(value) = locals.get(name).copied()
                && self.is_affine(value.ty)
            {
                self.mapping_budget
                    .charge(1, std::mem::size_of::<Value>(), span)?;
                values.push(value);
            }
        }
        if !root {
            let start = self.cpu_retire_boundary(boundary, &values, span)?;
            for value in values {
                let origin = self.origin(value.id);
                for output in stack.iter_mut() {
                    if self.origin(output.id) == origin {
                        *output = self.move_buffer(*output, span)?;
                    }
                }
                if self.ends_result_ancestor(value, stack, span)? {
                    self.emit(self.adopt_instruction(value), span)?;
                } else {
                    self.end_value(value, true, span)?;
                }
                let aliases = &self.aliases;
                self.cleanup_owned.retain(|candidate| {
                    let mut id = candidate.id;
                    while let Some(parent) = aliases.get(&id) {
                        if *parent == id {
                            break;
                        }
                        id = *parent;
                    }
                    id != origin
                });
            }
            self.cpu_finish_retirement(start, span)?;
            for node in prefix {
                if let NodeKind::Let(name) = &node.kind {
                    locals.remove(name);
                }
            }
        }
        if matches!(boundary, CpuLexicalBoundary::Block { .. }) {
            self.cpu_pop_boundary(boundary, stack, span)?;
        }
        Ok(())
    }

    fn cpu_close_continuation(
        &mut self,
        owner: &ast::Node,
        kind: CpuContinuationKind,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        depth: usize,
    ) -> Result<bool, Diagnostic> {
        self.cpu_current_node = self
            .node_ids
            .and_then(|ids| ids.get(&(owner as *const ast::Node as usize)).copied());
        match kind {
            CpuContinuationKind::Block => Ok(true),
            CpuContinuationKind::CpuScope => {
                let (scope_region, prefix_len) = self
                    .cpu_scopes
                    .last()
                    .map(|scope| (scope.region, scope.prefix.len()))
                    .ok_or_else(|| {
                        error(
                            "K001",
                            "CPU continuation lost its actual enclosing scope",
                            owner.span,
                        )
                    })?;
                let NodeKind::Cpu(ast::CpuOperation::Scope { name, .. }) = &owner.kind else {
                    return Err(error(
                        "K001",
                        "CPU continuation scope owner changed source kind",
                        owner.span,
                    ));
                };
                if self
                    .cpu_scopes
                    .last()
                    .is_none_or(|scope| scope.name != *name)
                {
                    return Err(error(
                        "K001",
                        "CPU continuation changed scope nesting",
                        owner.span,
                    ));
                }
                let prefix = stack
                    .get(..prefix_len)
                    .ok_or_else(|| {
                        error(
                            "K006",
                            "CPU continuation consumed its protected scope prefix",
                            owner.span,
                        )
                    })?
                    .to_vec();
                let escaping = stack[prefix_len..].to_vec();
                for (index, current) in prefix.iter().enumerate() {
                    let original = self
                        .cpu_scopes
                        .last()
                        .and_then(|scope| scope.prefix.get(index))
                        .copied()
                        .ok_or_else(|| {
                            error(
                                "K001",
                                "CPU continuation lost original prefix ownership",
                                owner.span,
                            )
                        })?;
                    self.cpu_copy_retirement(*current, original, owner.span)?;
                }
                self.emit(
                    InstructionKind::Cpu(CpuInstruction::ScopeExit {
                        region: scope_region,
                        prefix,
                        escaping,
                    }),
                    owner.span,
                )?;
                let node = self
                    .node_ids
                    .and_then(|ids| ids.get(&(owner as *const ast::Node as usize)))
                    .copied()
                    .ok_or_else(|| {
                        error(
                            "K001",
                            "CPU scope continuation lost its exact source node",
                            owner.span,
                        )
                    })?;
                self.cpu_pop_boundary(
                    CpuLexicalBoundary::Scope {
                        node,
                        region: scope_region,
                    },
                    stack,
                    owner.span,
                )?;
                self.cpu_scopes.pop();
                Ok(true)
            }
            CpuContinuationKind::Projection => {
                let (projection, region, parent) =
                    self.active_projections.last().copied().ok_or_else(|| {
                        error(
                            "K001",
                            "CPU continuation lost its actual enclosing projection",
                            owner.span,
                        )
                    })?;
                let origin = self.origin(projection.id);
                if stack.iter().any(|value| self.origin(value.id) == origin) {
                    return Err(error(
                        "O101",
                        "a projected view escapes its lexical region",
                        owner.span,
                    ));
                }
                self.emit(self.projection_end(projection, region), owner.span)?;
                let boundary = self
                    .cpu_projection_boundary(owner, region)?
                    .ok_or_else(|| {
                        error(
                            "K001",
                            "CPU projection continuation lost its original boundary",
                            owner.span,
                        )
                    })?;
                self.cpu_pop_boundary(boundary, stack, owner.span)?;
                self.active_projections.pop();
                self.projected.remove(&origin);
                self.drop_temporary(parent, locals, owner.span)?;
                Ok(true)
            }
            CpuContinuationKind::WhileBody => {
                self.cpu_node_event = 0;
                self.lower_while(owner, stack, locals, depth)
            }
            CpuContinuationKind::WhileCondition => {
                self.cpu_finish_condition_continuation(owner, stack, locals, depth)
            }
        }
    }

    fn cpu_finish_condition_continuation(
        &mut self,
        node: &ast::Node,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        depth: usize,
    ) -> Result<bool, Diagnostic> {
        let NodeKind::While { body, .. } = &node.kind else {
            return Err(error(
                "K001",
                "CPU condition continuation lost its original loop",
                node.span,
            ));
        };
        if stack
            .last()
            .is_none_or(|value| value.ty != InterfaceSort::Data(Type::Bool))
        {
            return Err(error(
                "K004",
                "CPU loop condition continuation requires its actual bool result",
                node.span,
            ));
        }
        let (mut active, mut exit) = self.prepare_if(node, stack, locals)?;
        let entering_retired = self.retired.clone();
        self.current = active.end;
        self.cleanup_owned = active.cleanup.clone();
        self.active_projections = active.projections.clone();
        active.live = self.lower_original_child(
            node,
            CpuAstChild::LoopBody,
            body,
            &mut active.stack,
            &mut active.locals,
            depth + 1,
        )?;
        if active.live {
            self.cpu_node_event = 0;
            active.live = self.lower_while(node, &mut active.stack, &mut active.locals, depth)?;
        }
        active.end = self.current;
        active.cleanup = std::mem::take(&mut self.cleanup_owned);
        active.projections = std::mem::take(&mut self.active_projections);
        active.retired = self.retired.clone();
        self.current = exit.end;
        self.cleanup_owned = exit.cleanup.clone();
        self.active_projections = exit.projections.clone();
        self.retired = entering_retired;
        exit.live = true;
        exit.retired = self.retired.clone();
        self.finish_if(node, None, stack, locals, [active, exit])
    }
}

impl Builder<'_> {
    fn cpu_projection_boundary(
        &self,
        node: &ast::Node,
        region: u32,
    ) -> Result<Option<CpuLexicalBoundary>, Diagnostic> {
        if self.cpu.is_none() {
            return Ok(None);
        }
        let source = self
            .node_ids
            .and_then(|ids| ids.get(&(node as *const ast::Node as usize)))
            .copied()
            .ok_or_else(|| {
                error(
                    "K001",
                    "CPU projection lacks its original lexical boundary",
                    node.span,
                )
            })?;
        Ok(Some(CpuLexicalBoundary::Projection {
            node: source,
            region,
        }))
    }

    fn cpu_check_capture_lifetime(
        &mut self,
        input: Value,
        target: u32,
        mode: ParameterMode,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !is_owner(self.type_context, input.ty) {
            return Err(error(
                "K006",
                "CPU borrowed capture requires admitted non-Copy data storage",
                span,
            ));
        }
        let ownership = self
            .cpu_retirement_roles
            .get(&input.id)
            .copied()
            .ok_or_else(|| {
                error(
                    "K001",
                    "CPU borrowed capture has no actual lexical ownership role",
                    span,
                )
            })?;
        if mode == ParameterMode::InOut
            && matches!(
                ownership.kind,
                CpuRetirementKind::Loan {
                    mode: ParameterMode::In
                }
            )
        {
            return Err(error(
                "K006",
                "CPU borrowed capture cannot widen immutable access",
                span,
            ));
        }
        self.mapping_budget
            .charge(self.cpu_lexical_stack.len().saturating_mul(2), 0, span)?;
        let source = self
            .cpu_lexical_stack
            .iter()
            .position(|boundary| *boundary == ownership.boundary)
            .ok_or_else(|| {
                error(
                    "K006",
                    "CPU capture binding no longer has an active enclosing lifetime",
                    span,
                )
            })?;
        let destination = self
            .cpu_lexical_stack
            .iter()
            .position(|boundary| {
                matches!(boundary,
            CpuLexicalBoundary::Scope { region, .. } if *region == target)
            })
            .ok_or_else(|| {
                error(
                    "K006",
                    "CPU capture target has no active original scope",
                    span,
                )
            })?;
        if source >= destination {
            return Err(error(
                "K006",
                "CPU capture binding must strictly enclose its target scope",
                span,
            ));
        }
        Ok(())
    }

    fn cpu_push_boundary(
        &mut self,
        boundary: CpuLexicalBoundary,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.cpu.is_none() {
            return Ok(());
        }
        self.mapping_budget
            .charge(1, std::mem::size_of::<CpuLexicalBoundary>(), span)?;
        if matches!(
            boundary,
            CpuLexicalBoundary::Function | CpuLexicalBoundary::Block { .. }
        ) {
            self.cpu_register_lexical_body(boundary, self.cpu_active_body, span)?;
        }
        self.cpu_lexical_stack.push(boundary);
        Ok(())
    }

    fn cpu_record_retirement(
        &mut self,
        value: Value,
        ownership: CpuRetirementOwnership,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.cpu.is_none() {
            return Ok(());
        }
        let bytes = if self.cpu_retirement_roles.contains_key(&value.id) {
            0
        } else {
            48 + std::mem::size_of::<CpuRetirementOwnership>()
        };
        self.mapping_budget.charge(1, bytes, span)?;
        self.cpu_retirement_roles.insert(value.id, ownership);
        Ok(())
    }

    fn cpu_record_parameter(
        &mut self,
        value: Value,
        input: usize,
        mode: ParameterMode,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.cpu.is_none() || !self.is_affine(value.ty) {
            return Ok(());
        }
        let borrowed = matches!(mode, ParameterMode::In | ParameterMode::InOut);
        let kind = if matches!(value.ty, InterfaceSort::Control(_)) {
            CpuRetirementKind::Control {
                mode: borrowed.then_some(mode),
            }
        } else if borrowed {
            CpuRetirementKind::Loan { mode }
        } else {
            CpuRetirementKind::Owner
        };
        self.cpu_record_retirement(
            value,
            CpuRetirementOwnership {
                boundary: CpuLexicalBoundary::Function,
                role: CpuRetirementRole::Parameter { input },
                kind,
            },
            span,
        )
    }

    fn cpu_record_temporary(
        &mut self,
        value: Value,
        kind: CpuRetirementKind,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.cpu.is_none() {
            return Ok(());
        }
        // Function-entry parameters and prologue loans are recorded by input ordinal.
        let Some(node) = self.cpu_current_node else {
            return Ok(());
        };
        let boundary = *self
            .cpu_lexical_stack
            .last()
            .ok_or_else(|| error("K001", "CPU temporary has no active lexical boundary", span))?;
        let ordinal = u32::try_from(self.cpu_node_values.len())
            .map_err(|_| error("K900", "CPU temporary ordinal exhausted", span))?;
        self.cpu_record_retirement(
            value,
            CpuRetirementOwnership {
                boundary,
                kind,
                role: CpuRetirementRole::Temporary {
                    node,
                    event: self.cpu_node_event,
                    ordinal,
                },
            },
            span,
        )
    }

    fn cpu_copy_retirement(
        &mut self,
        output: Value,
        input: Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.cpu.is_none() || !self.is_affine(input.ty) {
            return Ok(());
        }
        let ownership = self
            .cpu_retirement_roles
            .get(&input.id)
            .copied()
            .ok_or_else(|| {
                error(
                    "K001",
                    "CPU move lacks its actual input ownership role",
                    span,
                )
            })?;
        self.cpu_record_retirement(output, ownership, span)
    }

    fn cpu_mark_retirement_kind(
        &mut self,
        output: Value,
        kind: CpuRetirementKind,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.cpu.is_none() {
            return Ok(());
        }
        if let Some(mut ownership) = self.cpu_retirement_roles.get(&output.id).copied() {
            ownership.kind = kind;
            self.cpu_record_retirement(output, ownership, span)?;
        } else {
            self.cpu_record_temporary(output, kind, span)?;
        }
        Ok(())
    }

    fn cpu_rehome_retirement(
        &mut self,
        value: Value,
        boundary: CpuLexicalBoundary,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.cpu.is_none() || !self.is_affine(value.ty) {
            return Ok(());
        }
        let mut ownership = self
            .cpu_retirement_roles
            .get(&value.id)
            .copied()
            .ok_or_else(|| {
                error(
                    "K001",
                    "CPU escaping value lost its lexical ownership role",
                    span,
                )
            })?;
        ownership.boundary = boundary;
        self.cpu_record_retirement(value, ownership, span)
    }

    fn cpu_pop_boundary(
        &mut self,
        boundary: CpuLexicalBoundary,
        escaping: &[Value],
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.cpu.is_none() {
            return Ok(());
        }
        if self.cpu_lexical_stack.last() != Some(&boundary) || self.cpu_lexical_stack.len() < 2 {
            return Err(error(
                "K001",
                "CPU lexical boundary closes out of order",
                span,
            ));
        }
        let parent = self.cpu_lexical_stack[self.cpu_lexical_stack.len() - 2];
        for value in escaping {
            if !self.is_affine(value.ty) {
                continue;
            }
            let ownership = self.cpu_retirement_roles.get(&value.id).ok_or_else(|| {
                error(
                    "K001",
                    "CPU escaping operand has no actual ownership role",
                    span,
                )
            })?;
            if ownership.boundary == boundary {
                self.cpu_rehome_retirement(*value, parent, span)?;
            }
        }
        self.cpu_lexical_stack.pop();
        Ok(())
    }

    fn cpu_retire_boundary(
        &mut self,
        boundary: CpuLexicalBoundary,
        candidates: &[Value],
        span: Span,
    ) -> Result<Option<CpuRetirementStart>, Diagnostic> {
        if self.cpu.is_none() {
            return Ok(None);
        }
        let mut inventory = Vec::new();
        let mut seen = BTreeSet::new();
        for value in candidates {
            if !self.is_affine(value.ty) && !self.cpu_capture_values.contains(&value.id) {
                continue;
            }
            if !seen.insert(value.id) {
                continue;
            }
            let ownership = self
                .cpu_retirement_roles
                .get(&value.id)
                .copied()
                .ok_or_else(|| {
                    error(
                        "K001",
                        "CPU retirement lacks its actual lexical ownership role",
                        span,
                    )
                })?;
            if ownership.boundary != boundary {
                continue;
            }
            self.mapping_budget
                .charge(1, std::mem::size_of::<CpuRetirement>(), span)?;
            inventory.push(CpuRetirement {
                value: *value,
                kind: ownership.kind,
                role: ownership.role,
            });
        }
        if inventory.is_empty() {
            return Ok(None);
        }
        let cleanup = self.cpu_cleanup;
        self.cpu_cleanup = true;
        let marker = (self.current, self.blocks[self.current.0].instructions.len());
        self.emit(
            InstructionKind::Cpu(CpuInstruction::RegionRetire {
                boundary,
                inventory,
            }),
            span,
        )?;
        Ok(Some(CpuRetirementStart {
            marker,
            entry: (self.current, self.blocks[self.current.0].instructions.len()),
            cleanup,
        }))
    }

    fn cpu_finish_retirement(
        &mut self,
        start: Option<CpuRetirementStart>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let Some(start) = start else {
            return Ok(());
        };
        self.mapping_budget.charge(1, 96, span)?;
        let range = CpuRetirementRange {
            entry: start.entry,
            end: (self.current, self.blocks[self.current.0].instructions.len()),
        };
        if self
            .cpu_retirement_ranges
            .insert(start.marker, range)
            .is_some()
        {
            return Err(error(
                "K001",
                "CPU lexical retirement span is completed twice",
                span,
            ));
        }
        self.cpu_cleanup = start.cleanup;
        Ok(())
    }

    fn cpu_prepare_retirement(
        &mut self,
        kind: &InstructionKind,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.cpu.is_none() {
            return Ok(());
        }
        match kind {
            InstructionKind::OwnerMove { input, output }
            | InstructionKind::BufferMove { input, output }
            | InstructionKind::ViewMove { input, output, .. }
            | InstructionKind::Cpu(CpuInstruction::ControlMove { input, output }) => {
                self.cpu_copy_retirement(*output, *input, span)?;
            }
            InstructionKind::OwnerFieldTake {
                parent_in,
                parent_out,
                ..
            }
            | InstructionKind::OwnerFieldInit {
                parent_in,
                parent_out,
                ..
            }
            | InstructionKind::OwnerFieldReplace {
                parent_in,
                parent_out,
                ..
            } => {
                self.cpu_copy_retirement(*parent_out, *parent_in, span)?;
            }
            _ => {}
        }
        match kind {
            InstructionKind::ViewBorrow { output, mode, .. }
            | InstructionKind::ViewMove { output, mode, .. }
            | InstructionKind::FieldProjectBegin { output, mode, .. } => {
                self.cpu_mark_retirement_kind(
                    *output,
                    CpuRetirementKind::Loan { mode: *mode },
                    span,
                )?;
            }
            InstructionKind::OctetProjectBegin { output, .. } => {
                self.cpu_mark_retirement_kind(
                    *output,
                    CpuRetirementKind::Loan {
                        mode: ParameterMode::In,
                    },
                    span,
                )?;
            }
            InstructionKind::Cpu(CpuInstruction::ControlBorrow { output, mode, .. }) => {
                self.cpu_mark_retirement_kind(
                    *output,
                    CpuRetirementKind::Control { mode: Some(*mode) },
                    span,
                )?;
            }
            InstructionKind::Cpu(CpuInstruction::CaptureAcquire { output, .. }) => {
                self.cpu_mark_retirement_kind(*output, CpuRetirementKind::Capture, span)?;
            }
            _ => {}
        }
        let mut updated = Ok(());
        kind.for_each_output(|output| {
            if updated.is_err() {
                return;
            }
            if let Some(mode) = self.retained.get(&self.origin(output.id)).copied() {
                let kind = if matches!(output.ty, InterfaceSort::Control(_)) {
                    CpuRetirementKind::Control { mode: Some(mode) }
                } else {
                    CpuRetirementKind::Loan { mode }
                };
                updated = self.cpu_mark_retirement_kind(output, kind, span);
            }
        });
        updated?;
        Ok(())
    }

    fn is_affine(&self, ty: impl Into<InterfaceSort>) -> bool {
        let sort = ty.into();
        (self.cpu.is_some() && matches!(sort, InterfaceSort::Control(_)))
            || is_owner(self.type_context, sort)
    }

    fn set_cpu_node_state(
        &mut self,
        stack: &[Value],
        locals: &BTreeMap<String, Value>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.cpu.is_none() {
            return Ok(());
        }
        let count = stack.len().saturating_add(locals.len());
        self.mapping_budget.charge(
            count,
            count.saturating_mul(std::mem::size_of::<Value>()),
            span,
        )?;
        self.cpu_node_stack.clear();
        self.cpu_node_stack.extend_from_slice(stack);
        self.cpu_node_locals.clear();
        self.cpu_node_locals.extend(locals.values().copied());
        self.cpu_node_values.clear();
        Ok(())
    }

    fn cpu_fallible(&self, kind: &InstructionKind) -> bool {
        if self.cpu.is_none() {
            return false;
        }
        !matches!(
            kind,
            InstructionKind::Constant { .. }
                | InstructionKind::OwnerMove { .. }
                | InstructionKind::BufferMove { .. }
                | InstructionKind::ViewBorrow { .. }
                | InstructionKind::ViewMove { .. }
                | InstructionKind::ViewEnd { .. }
                | InstructionKind::ViewAdopt { .. }
                | InstructionKind::FieldProjectBegin { .. }
                | InstructionKind::FieldProjectEnd { .. }
                | InstructionKind::OctetProjectEnd { .. }
                | InstructionKind::RecordField { .. }
                | InstructionKind::OwnerRecordField { .. }
                | InstructionKind::VariantTest { .. }
                | InstructionKind::VariantPayload { .. }
                | InstructionKind::VariantPayloadBorrow { .. }
                | InstructionKind::Cpu(
                    CpuInstruction::ControlMove { .. }
                        | CpuInstruction::ControlBorrow { .. }
                        | CpuInstruction::ControlAdopt { .. }
                        | CpuInstruction::OutcomeUnpack { .. }
                        | CpuInstruction::CaptureRelease { .. }
                )
        )
    }

    fn cpu_block_with_parameters(
        &mut self,
        parameters: Vec<Value>,
        span: Span,
    ) -> Result<BlockId, Diagnostic> {
        if self.blocks.len() >= 16384 {
            return Err(error(
                "K900",
                "CPU exceptional CFG block budget exhausted",
                span,
            ));
        }
        self.mapping_budget.charge(
            1 + parameters.len(),
            96usize.saturating_add(
                parameters
                    .len()
                    .saturating_mul(std::mem::size_of::<Value>()),
            ),
            span,
        )?;
        let id = BlockId(self.blocks.len());
        self.blocks.push(BuildingBlock {
            parameters,
            instructions: Vec::new(),
            terminator: None,
        });
        Ok(id)
    }

    fn emit_cpu_invoke(&mut self, kind: InstructionKind, span: Span) -> Result<(), Diagnostic> {
        let boundary = self.current;
        let outputs = kind.outputs();
        let output_ids: BTreeSet<_> = outputs.iter().map(|value| value.id).collect();
        let cleanup = self.cpu_cleanup;
        let drained = if let InstructionKind::Cpu(CpuInstruction::ScopeDrain { region }) = &kind {
            Some(*region)
        } else {
            None
        };
        let nonreturning = matches!(
            kind,
            InstructionKind::Cpu(CpuInstruction::Trap | CpuInstruction::ErrorPropagate { .. })
        );
        let normal = if nonreturning {
            None
        } else {
            Some(self.cpu_block_with_parameters(outputs, span)?)
        };
        let direct_domain = (self.cpu_cleanup && drained.is_none())
            || matches!(
                kind,
                InstructionKind::Cpu(CpuInstruction::ScopeExit { .. })
                    | InstructionKind::OwnerDrop {
                        conditional: true,
                        ..
                    }
                    | InstructionKind::BufferDrop {
                        conditional: true,
                        ..
                    }
                    | InstructionKind::Cpu(CpuInstruction::ControlEnd {
                        conditional: true,
                        ..
                    })
            );
        if direct_domain {
            let domain = self.cpu_block_with_parameters(Vec::new(), span)?;
            self.current = domain;
            self.terminate(Terminator::CpuFailure {
                boundary,
                kind: CpuFailureKind::Domain,
                inout_roots: self.cpu_inout_roots.clone(),
            })?;
            self.current = boundary;
            self.terminate(Terminator::CpuInvoke {
                operation: Instruction { kind, span },
                normal: normal.map(|target| Edge {
                    target,
                    arguments: Vec::new(),
                }),
                failed: Edge {
                    target: domain,
                    arguments: Vec::new(),
                },
                cancelled: None,
                domain: Edge {
                    target: domain,
                    arguments: Vec::new(),
                },
            })?;
            if let Some(normal) = normal {
                self.current = normal;
            }
            return Ok(());
        }
        let operands = kind.operands();
        let count = self
            .cleanup_owned
            .len()
            .saturating_add(self.cpu_node_stack.len())
            .saturating_add(self.cpu_node_locals.len())
            .saturating_add(self.cpu_node_values.len())
            .saturating_add(self.borrowed_inputs.len())
            .saturating_add(operands.len())
            .saturating_add(self.active_projections.len());
        self.mapping_budget.charge(
            count,
            count.saturating_mul(std::mem::size_of::<Value>()),
            span,
        )?;
        let candidates: Vec<_> = self
            .cleanup_owned
            .iter()
            .chain(&self.cpu_node_stack)
            .chain(&self.cpu_node_locals)
            .chain(&self.cpu_node_values)
            .chain(&operands)
            .chain(
                self.borrowed_inputs
                    .iter()
                    .filter(|value| matches!(value.ty, InterfaceSort::Control(_))),
            )
            .chain(self.active_projections.iter().map(|(_, _, parent)| parent))
            .filter(|value| !output_ids.contains(&value.id))
            .copied()
            .collect();
        let cleanup_values = self.cpu_cleanup_values(&candidates, span)?;
        self.mapping_budget.charge(
            self.cpu_lexical_stack.len(),
            self.cpu_lexical_stack
                .len()
                .saturating_mul(std::mem::size_of::<CpuLexicalBoundary>()),
            span,
        )?;
        let plan = self.cpu_lexical_stack.clone();
        let retired = self.retired.clone();
        let fuel_only = matches!(kind, InstructionKind::Cpu(CpuInstruction::FuelOnly));
        let failed = self.cpu_block_with_parameters(Vec::new(), span)?;
        let domain = if fuel_only {
            failed
        } else {
            self.cpu_block_with_parameters(Vec::new(), span)?
        };
        let cancelled = if matches!(
            kind,
            InstructionKind::Call { .. }
                | InstructionKind::Print { .. }
                | InstructionKind::OctetOperation {
                    operation: crate::octets::Operation::TextPrint,
                    ..
                }
        ) {
            Some(self.cpu_block_with_parameters(Vec::new(), span)?)
        } else {
            None
        };
        let source_phase = self.cpu_body_phase;
        self.cpu_body_phase = CpuOriginalBodyPhase::FailureCleanup;
        self.cpu_cleanup = true;
        for (entry, failure_kind) in [
            Some((
                failed,
                if fuel_only {
                    CpuFailureKind::Domain
                } else {
                    CpuFailureKind::Ordinary
                },
            )),
            cancelled.map(|entry| (entry, CpuFailureKind::Cancelled)),
            (domain != failed).then_some((domain, CpuFailureKind::Domain)),
        ]
        .into_iter()
        .flatten()
        {
            self.current = entry;
            self.retired.clone_from(&retired);
            if drained.is_some() && failure_kind == CpuFailureKind::Domain {
                self.cpu_failure_terminal(boundary, failure_kind)?;
            } else {
                self.cpu_cleanup_plan(
                    &plan,
                    &cleanup_values,
                    boundary,
                    Some(failure_kind),
                    drained,
                    span,
                )?;
            }
        }
        self.cpu_cleanup = cleanup;
        self.cpu_body_phase = source_phase;
        self.retired = retired;
        self.current = boundary;
        self.terminate(Terminator::CpuInvoke {
            operation: Instruction { kind, span },
            normal: normal.map(|target| Edge {
                target,
                arguments: Vec::new(),
            }),
            failed: Edge {
                target: failed,
                arguments: Vec::new(),
            },
            cancelled: cancelled.map(|target| Edge {
                target,
                arguments: Vec::new(),
            }),
            domain: Edge {
                target: domain,
                arguments: Vec::new(),
            },
        })?;
        if let Some(normal) = normal {
            self.current = normal;
        }
        Ok(())
    }

    fn record_cpu_terminal(
        &mut self,
        block: BlockId,
        instruction_boundary: usize,
        stack: &[Value],
        locals: &BTreeMap<String, Value>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if let Some(node_id) = self.cpu_current_node {
            let cpu_snapshot = self.cpu_snapshot(span)?;
            self.mapping_budget.charge(
                stack.len().saturating_add(locals.len()),
                128usize
                    .saturating_add(stack.len().saturating_add(locals.len()).saturating_mul(48)),
                span,
            )?;
            self.traps.push((
                node_id,
                PendingTrap {
                    kind: CpuCheckpointKind::Terminal,
                    block,
                    instruction_boundary,
                    locals: locals.clone(),
                    stack: stack.to_vec(),
                    cleanup_owned: self.cleanup_owned.clone(),
                    cpu_snapshot,
                    cpu_call: None,
                },
            ));
        }
        Ok(())
    }

    fn copy_cpu_captures(
        &mut self,
        output: Value,
        input: Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let origin = self.origin(input.id);
        if let Some(count) = self.cpu_captures.get(&origin).map(Vec::len) {
            self.mapping_budget
                .charge(count + 1, 64 + count * 48, span)?;
            let captures = self.cpu_captures[&origin].clone();
            self.cpu_captures.insert(output.id, captures);
        }
        Ok(())
    }

    fn cpu_region(&self, name: &str, span: Span) -> Result<u32, Diagnostic> {
        self.cpu_scopes
            .iter()
            .rev()
            .find(|scope| scope.name == name)
            .map(|scope| scope.region)
            .ok_or_else(|| {
                error(
                    "K006",
                    "CPU operation names no active lexical task scope",
                    span,
                )
            })
    }

    fn cpu_ground(&self, expression: ast::TypeExpr, span: Span) -> Result<Type, Diagnostic> {
        let ast::TypeExpr::Ground(ty) = expression else {
            return Err(error(
                "G901",
                "CPU data expression must be elaborated before lowering",
                span,
            ));
        };
        self.type_context
            .type_id_of(ty)
            .map_err(|e| error("K006", e.to_string(), span))?;
        Ok(ty)
    }

    fn lower_cpu_scope(
        &mut self,
        node: &ast::Node,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        depth: usize,
    ) -> Result<bool, Diagnostic> {
        let NodeKind::Cpu(ast::CpuOperation::Scope { name, body }) = &node.kind else {
            return Err(error(
                "K001",
                "CPU scope lowering dispatch mismatch",
                node.span,
            ));
        };
        self.cpu
            .ok_or_else(|| error("K006", "CPU scope lacks source authority", node.span))?;
        if locals.contains_key(name)
            || self.signatures.contains_key(name)
            || self.cpu_scopes.iter().any(|scope| scope.name == *name)
        {
            return Err(error(
                "K006",
                "CPU scope binder shadows a live declaration",
                node.span,
            ));
        }
        let limit = Self::pop(stack, node.span)?;
        let node_id = self
            .node_ids
            .and_then(|ids| ids.get(&(node as *const ast::Node as usize)))
            .ok_or_else(|| error("K001", "CPU scope has no original source site", node.span))?;
        let region = self
            .cpu_scope_ids
            .and_then(|ids| ids.get(node_id))
            .copied()
            .ok_or_else(|| error("K001", "CPU scope has no frozen region identity", node.span))?;
        let parent = self.cpu_scopes.last().map(|scope| scope.region);
        let prefix_len = stack.len();
        self.mapping_budget.charge(
            prefix_len.saturating_mul(2).saturating_add(1),
            prefix_len
                .saturating_mul(2 * std::mem::size_of::<Value>())
                .saturating_add(name.len() + 64),
            node.span,
        )?;
        let prefix = stack.clone();
        self.emit(
            InstructionKind::Cpu(CpuInstruction::ScopeEnter {
                region,
                parent,
                limit,
                prefix: prefix.clone(),
            }),
            node.span,
        )?;
        self.cpu_scopes.push(CpuLoweringScope {
            name: name.clone(),
            region,
            prefix,
        });
        let boundary = CpuLexicalBoundary::Scope {
            node: *node_id,
            region,
        };
        self.cpu_push_boundary(boundary, node.span)?;
        let live =
            self.lower_original_child(node, CpuAstChild::Scope, body, stack, locals, depth + 1)?;
        if live {
            let prefix = stack
                .get(..prefix_len)
                .ok_or_else(|| {
                    error(
                        "K006",
                        "CPU scope consumes its protected input prefix",
                        node.span,
                    )
                })?
                .to_vec();
            let escaping = stack[prefix_len..].to_vec();
            for (index, value) in prefix.iter().enumerate() {
                let original = self
                    .cpu_scopes
                    .last()
                    .and_then(|scope| scope.prefix.get(index))
                    .copied()
                    .ok_or_else(|| {
                        error(
                            "K001",
                            "CPU scope lost its original prefix ownership",
                            node.span,
                        )
                    })?;
                self.cpu_copy_retirement(*value, original, node.span)?;
            }
            self.set_cpu_node_state(stack, locals, node.span)?;
            self.emit(
                InstructionKind::Cpu(CpuInstruction::ScopeExit {
                    region,
                    prefix,
                    escaping,
                }),
                node.span,
            )?;
        }
        self.cpu_pop_boundary(boundary, if live { stack } else { &[] }, node.span)?;
        self.cpu_scopes.pop();
        Ok(live)
    }

    fn lower_cpu_leaf(
        &mut self,
        operation: &ast::CpuOperation,
        stack: &mut Vec<Value>,
        locals: &BTreeMap<String, Value>,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        let authority = self
            .cpu
            .ok_or_else(|| error("K006", "CPU operation lacks source authority", span))?;
        use ast::CpuOperation::*;
        match operation {
            Spawn { scope, worker } => {
                let region = self.cpu_region(scope, span)?;
                let worker = ast::WorkerReference {
                    callee: worker.callee.clone(),
                    type_arguments: worker
                        .type_arguments
                        .iter()
                        .map(|ty| self.cpu_ground(*ty, span))
                        .collect::<Result<_, _>>()?,
                    span: worker.span,
                };
                let record = authority.workers().record(&worker, span)?;
                let count = record.inputs().len();
                let start = stack
                    .len()
                    .checked_sub(count)
                    .ok_or_else(|| error("K003", "CPU capture stack underflow", span))?;
                let mut arguments = stack.split_off(start);
                let mut captures = Vec::new();
                for (ordinal, (argument, mode)) in
                    arguments.iter_mut().zip(record.input_modes()).enumerate()
                {
                    match mode {
                        ParameterMode::Take => {
                            if self.retained.contains_key(&self.origin(argument.id)) {
                                return Err(error(
                                    "RL008",
                                    "CPU take cannot consume a borrowed view",
                                    span,
                                ));
                            }
                            *argument = self.move_buffer(*argument, span)?;
                        }
                        ParameterMode::In | ParameterMode::InOut => {
                            let input = *argument;
                            self.cpu_check_capture_lifetime(input, region, *mode, span)?;
                            let output = self.value(input.ty)?;
                            self.cpu_capture_values.insert(output.id);
                            self.emit(
                                InstructionKind::Cpu(CpuInstruction::CaptureAcquire {
                                    region,
                                    input_ordinal: ordinal,
                                    mode: *mode,
                                    input,
                                    output,
                                }),
                                span,
                            )?;
                            captures.push((ordinal, output, *mode));
                            *argument = output;
                        }
                        ParameterMode::Copy => {}
                    }
                }
                let output = self.value(
                    authority
                        .workers()
                        .control_sort(&ast::ControlType::TaskSpawn(worker.clone()), span)?,
                )?;
                self.mapping_budget
                    .charge(captures.len() + 1, 64 + captures.len() * 48, span)?;
                self.cpu_captures.insert(output.id, captures);
                self.emit(
                    InstructionKind::Cpu(CpuInstruction::Spawn {
                        region,
                        worker,
                        arguments,
                        output,
                    }),
                    span,
                )?;
                stack.push(output);
            }
            Join => {
                let input = Self::pop(stack, span)?;
                if self.retained.contains_key(&self.origin(input.id)) {
                    return Err(error(
                        "K006",
                        "CPU join cannot consume a borrowed Task",
                        span,
                    ));
                }
                let ast::ControlType::Task(worker) = cpu_control(authority, input.ty, span)? else {
                    return Err(error("K006", "CPU join requires Task", span));
                };
                let sort = authority
                    .workers()
                    .control_sort(&ast::ControlType::TaskOutcome(worker.clone()), span)?;
                let input = self.move_buffer(input, span)?;
                let output = self.value(sort)?;
                self.copy_cpu_captures(output, input, span)?;
                self.emit(
                    InstructionKind::Cpu(CpuInstruction::Join { input, output }),
                    span,
                )?;
                let inout_roots = self
                    .cpu_captures
                    .get(&output.id)
                    .into_iter()
                    .flatten()
                    .filter(|(_, value, mode)| {
                        *mode == ParameterMode::InOut && is_owner(self.type_context, value.ty)
                    })
                    .map(|(_, value, _)| *value)
                    .collect();
                self.emit(
                    InstructionKind::Cpu(CpuInstruction::OutcomeBoundary {
                        outcome: output,
                        inout_roots,
                    }),
                    span,
                )?;
                stack.push(output);
            }
            ChannelNew { scope, payload } => {
                let region = self.cpu_region(scope, span)?;
                let payload = self.cpu_ground(*payload, span)?;
                let capacity = Self::pop(stack, span)?;
                let sender = self.value(
                    authority
                        .workers()
                        .control_sort(&ast::ControlType::Sender(payload), span)?,
                )?;
                let receiver = self.value(
                    authority
                        .workers()
                        .control_sort(&ast::ControlType::Receiver(payload), span)?,
                )?;
                self.emit(
                    InstructionKind::Cpu(CpuInstruction::ChannelNew {
                        region,
                        payload,
                        capacity,
                        sender,
                        receiver,
                    }),
                    span,
                )?;
                stack.extend([sender, receiver]);
            }
            Channel { operation, payload } => {
                use ast::CpuChannelOperation::*;
                let payload = self.cpu_ground(*payload, span)?;
                let message = if matches!(operation, Send | TrySend) {
                    let input = Self::pop(stack, span)?;
                    Some(if self.is_affine(input.ty) {
                        self.move_buffer(input, span)?
                    } else {
                        input
                    })
                } else {
                    None
                };
                let endpoint = Self::pop(stack, span)?;
                let mode = if matches!(operation, Receive | TryReceive | ReceiverClose) {
                    ParameterMode::InOut
                } else {
                    ParameterMode::In
                };
                let borrowed = self.borrow_whole_view(endpoint, mode, span)?;
                let output_sort = match operation {
                    Send | TrySend => Some(ast::ControlType::ChannelSend(payload)),
                    Receive | TryReceive => Some(ast::ControlType::ChannelReceive(payload)),
                    SenderFork => Some(ast::ControlType::Sender(payload)),
                    SenderClose | ReceiverClose => None,
                };
                let mut outputs = Vec::new();
                if let Some(sort) = output_sort {
                    outputs.push(self.value(authority.workers().control_sort(&sort, span)?)?);
                }
                stack.extend(outputs.iter().copied());
                self.emit(
                    InstructionKind::Cpu(CpuInstruction::Channel {
                        operation: *operation,
                        payload,
                        endpoint: borrowed,
                        message,
                        outputs,
                    }),
                    span,
                )?;
                self.end_value(borrowed, false, span)?;
                self.drop_temporary(endpoint, locals, span)?;
            }
            Cancel { scope } => {
                let region = Some(self.cpu_region(scope, span)?);
                self.emit(
                    InstructionKind::Cpu(CpuInstruction::Cancel { region }),
                    span,
                )?;
            }
            CancelCurrent => self.emit(
                InstructionKind::Cpu(CpuInstruction::Cancel { region: None }),
                span,
            )?,
            Cancelled => {
                let output = self.value(Type::Bool)?;
                self.emit(
                    InstructionKind::Cpu(CpuInstruction::Cancelled { output }),
                    span,
                )?;
                stack.push(output);
            }
            WaitCancelled => {
                self.emit(InstructionKind::Cpu(CpuInstruction::WaitCancelled), span)?
            }
            ErrorPropagate => {
                let input = Self::pop(stack, span)?;
                let input = self.move_buffer(input, span)?;
                let boundary = self.current;
                let instruction_boundary = self.blocks[boundary.0].instructions.len() + 1;
                self.emit(
                    InstructionKind::Cpu(CpuInstruction::ErrorPropagate { input }),
                    span,
                )?;
                self.record_cpu_terminal(boundary, instruction_boundary, stack, locals, span)?;
                return Ok(false);
            }
            Atomic {
                operation,
                scalar,
                scope,
                order,
                failure_order,
            } => {
                use ast::CpuAtomicOperation::*;
                let scalar = self.cpu_ground(*scalar, span)?;
                let count = match operation {
                    New | Load | FetchNeg | FetchNot => 1,
                    CompareExchange | CompareExchangeWeak => 3,
                    _ => 2,
                };
                let start = stack
                    .len()
                    .checked_sub(count)
                    .ok_or_else(|| error("K003", "CPU atomic stack underflow", span))?;
                let arguments = stack.split_off(start);
                let mut sorts = arguments.iter().map(|value| value.ty).collect();
                crate::check::cpu_source_semantics::cpu_operation_stack_with_instances(
                    authority.program(),
                    self.type_context,
                    authority.workers(),
                    &ast::CpuOperation::Atomic {
                        operation: *operation,
                        scalar: ast::TypeExpr::Ground(scalar),
                        scope: *scope,
                        order: *order,
                        failure_order: *failure_order,
                    },
                    &mut sorts,
                    span,
                )?;
                let outputs = sorts
                    .into_iter()
                    .map(|sort| self.value(sort))
                    .collect::<Result<Vec<_>, _>>()?;
                let cell = arguments[0];
                stack.extend(outputs.iter().copied());
                self.emit(
                    InstructionKind::Cpu(CpuInstruction::Atomic {
                        operation: *operation,
                        scalar,
                        scope: *scope,
                        order: *order,
                        failure_order: *failure_order,
                        arguments,
                        outputs,
                    }),
                    span,
                )?;
                if *operation != New {
                    self.drop_temporary(cell, locals, span)?;
                }
            }
            Scope { .. } | Match { .. } => {
                return Err(error(
                    "K001",
                    "recursive CPU form reached leaf lowering",
                    span,
                ));
            }
        }
        Ok(true)
    }
    fn remap_projections(
        &mut self,
        from: &[Value],
        to: &[Value],
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.mapping_budget.charge(
            self.active_projections
                .len()
                .saturating_mul(from.len())
                .saturating_mul(2),
            0,
            span,
        )?;
        for (view, _, parent) in &mut self.active_projections {
            for value in [view, parent] {
                if let Some(index) = from.iter().position(|old| old.id == value.id) {
                    *value = to[index];
                }
            }
        }
        Ok(())
    }
    fn compact_interface(
        &mut self,
        values: &[Value],
        span: Span,
    ) -> Result<(Vec<Value>, Vec<usize>), Diagnostic> {
        self.mapping_budget.charge(
            values
                .len()
                .saturating_mul(values.len().max(1).ilog2() as usize + 2),
            values
                .len()
                .saturating_mul(64 + std::mem::size_of::<Value>()),
            span,
        )?;
        let mut positions = BTreeMap::new();
        let mut arguments = Vec::new();
        let mut slots = Vec::new();
        for value in values {
            let existing = self
                .is_affine(value.ty)
                .then(|| positions.get(&value.id).copied())
                .flatten();
            let slot = existing.unwrap_or_else(|| {
                let slot = arguments.len();
                arguments.push(*value);
                positions.insert(value.id, slot);
                slot
            });
            slots.push(slot);
        }
        Ok((arguments, slots))
    }
    fn adopt_instruction(&self, input: Value) -> InstructionKind {
        if matches!(input.ty, InterfaceSort::Control(_)) {
            InstructionKind::Cpu(CpuInstruction::ControlAdopt { input })
        } else {
            InstructionKind::ViewAdopt { input }
        }
    }

    fn drop_instruction(&self, owner: Value, conditional: bool) -> InstructionKind {
        if self.cpu.is_some()
            && let Some(ownership) = self.cpu_retirement_roles.get(&owner.id)
        {
            match ownership.kind {
                CpuRetirementKind::Loan { .. } => {
                    return InstructionKind::ViewEnd {
                        input: owner,
                        conditional,
                    };
                }
                CpuRetirementKind::Control { .. } => {
                    return InstructionKind::Cpu(CpuInstruction::ControlEnd {
                        input: owner,
                        conditional,
                    });
                }
                CpuRetirementKind::Capture => {
                    return InstructionKind::Cpu(CpuInstruction::CaptureRelease {
                        input: owner,
                        conditional,
                    });
                }
                CpuRetirementKind::Owner => {}
            }
        }
        if self.cpu_capture_values.contains(&owner.id) {
            return InstructionKind::Cpu(CpuInstruction::CaptureRelease {
                input: owner,
                conditional,
            });
        }
        if matches!(owner.ty, InterfaceSort::Control(_)) {
            return InstructionKind::Cpu(CpuInstruction::ControlEnd {
                input: owner,
                conditional,
            });
        }
        if self.retained.contains_key(&self.origin(owner.id)) {
            InstructionKind::ViewEnd {
                input: owner,
                conditional,
            }
        } else if owner.ty == InterfaceSort::Data(Type::BufferI64) {
            InstructionKind::BufferDrop {
                buffer: owner,
                conditional,
            }
        } else {
            InstructionKind::OwnerDrop { owner, conditional }
        }
    }
    fn origin(&self, mut id: ValueId) -> ValueId {
        while let Some(next) = self.aliases.get(&id) {
            if *next == id {
                break;
            }
            id = *next;
        }
        id
    }
    fn aliases_for_edge(&mut self, block: BlockId, values: &[Value]) -> Result<(), Diagnostic> {
        for (index, value) in values
            .iter()
            .take(self.blocks[block.0].parameters.len())
            .enumerate()
        {
            let parameter = self.blocks[block.0].parameters[index];
            if self.is_affine(value.ty) {
                self.aliases.insert(parameter.id, self.origin(value.id));
                self.cpu_copy_retirement(parameter, *value, Span::default())?;
                if let Some(mode) = self.retained.get(&self.origin(value.id)).copied() {
                    self.retained.insert(parameter.id, mode);
                }
            }
        }
        Ok(())
    }
    fn is_named(&self, value: Value, locals: &BTreeMap<String, Value>) -> bool {
        if self.projected.contains(&value.id) {
            return true;
        }
        let origin = self.origin(value.id);
        if self.projected.contains(&origin) {
            return true;
        }
        if self
            .borrowed_inputs
            .iter()
            .any(|input| self.origin(input.id) == origin)
        {
            return true;
        }
        locals
            .values()
            .any(|local| self.is_affine(local.ty) && self.origin(local.id) == origin)
    }
    fn move_buffer(&mut self, input: Value, span: Span) -> Result<Value, Diagnostic> {
        if matches!(input.ty, InterfaceSort::Control(_)) {
            let output = self.value(input.ty)?;
            self.copy_cpu_captures(output, input, span)?;
            if let Some(mode) = self.retained.get(&self.origin(input.id)).copied() {
                self.retained.insert(output.id, mode);
                self.copy_view_parents(output, input, span)?;
            }
            self.emit(
                InstructionKind::Cpu(CpuInstruction::ControlMove { input, output }),
                span,
            )?;
            return Ok(output);
        }
        if let Some(mode) = self.retained.get(&self.origin(input.id)).copied() {
            return self.move_view(input, mode, span);
        }
        let output = self.value(input.ty)?;
        self.emit(
            if input.ty == InterfaceSort::Data(Type::BufferI64) {
                InstructionKind::BufferMove { output, input }
            } else {
                InstructionKind::OwnerMove { output, input }
            },
            span,
        )?;
        Ok(output)
    }
    fn borrow_whole_view(
        &mut self,
        input: Value,
        mode: ParameterMode,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let output = self.value(input.ty)?;
        self.emit(
            if matches!(input.ty, InterfaceSort::Control(_)) {
                InstructionKind::Cpu(CpuInstruction::ControlBorrow {
                    output,
                    input,
                    mode,
                })
            } else {
                InstructionKind::ViewBorrow {
                    output,
                    input,
                    path: Vec::new(),
                    mode,
                }
            },
            span,
        )?;
        self.retained.insert(output.id, mode);
        if matches!(input.ty, InterfaceSort::Control(_)) {
            self.inherit_view_parent(output, input, span)?;
        }
        Ok(output)
    }
    fn move_view(
        &mut self,
        input: Value,
        mode: ParameterMode,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        if matches!(input.ty, InterfaceSort::Control(_))
            && self
                .retained
                .get(&self.origin(input.id))
                .is_some_and(|previous| *previous != mode)
        {
            return self.borrow_whole_view(input, mode, span);
        }
        let output = self.value(input.ty)?;
        self.emit(
            if matches!(input.ty, InterfaceSort::Control(_)) {
                InstructionKind::Cpu(CpuInstruction::ControlMove { output, input })
            } else {
                InstructionKind::ViewMove {
                    output,
                    input,
                    mode,
                }
            },
            span,
        )?;
        self.retained.insert(output.id, mode);
        if matches!(output.ty, InterfaceSort::Control(_)) {
            self.cpu_mark_retirement_kind(
                output,
                CpuRetirementKind::Control { mode: Some(mode) },
                span,
            )?;
        }
        self.copy_view_parents(output, input, span)?;
        Ok(output)
    }
    fn copy_view_parents(
        &mut self,
        output: Value,
        input: Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let origin = self.origin(input.id);
        let Some(count) = self.retained_parents.get(&origin).map(Vec::len) else {
            return Ok(());
        };
        self.mapping_budget.charge(
            count.saturating_add(1),
            count.saturating_mul(std::mem::size_of::<Value>()),
            span,
        )?;
        let mut parents = Vec::new();
        parents
            .try_reserve_exact(count)
            .map_err(|_| error("K900", "retained parent copy reservation failed", span))?;
        parents.extend(self.retained_parents[&origin].iter().copied());
        self.retained_parents.insert(output.id, parents);
        Ok(())
    }
    fn inherit_view_parent(
        &mut self,
        output: Value,
        input: Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let origin = self.origin(input.id);
        if self.retained.contains_key(&origin) {
            let ancestors = self.retained_parents.get(&origin).map_or(0, Vec::len);
            if ancestors >= 256 {
                return Err(error("K900", "retained parent depth exceeded", span));
            }
            self.mapping_budget.charge(
                ancestors.saturating_add(1),
                ancestors
                    .saturating_add(1)
                    .saturating_mul(std::mem::size_of::<Value>()),
                span,
            )?;
            let mut parents = Vec::new();
            parents
                .try_reserve_exact(ancestors + 1)
                .map_err(|_| error("K900", "retained parent reservation failed", span))?;
            parents.push(input);
            if let Some(ancestors) = self.retained_parents.get(&origin) {
                parents.extend(ancestors.iter().copied());
            }
            self.retained_parents.insert(output.id, parents);
        }
        Ok(())
    }
    fn ends_result_ancestor(
        &mut self,
        parent: Value,
        results: &[Value],
        span: Span,
    ) -> Result<bool, Diagnostic> {
        self.mapping_budget.charge(results.len(), 0, span)?;
        let origin = self.origin(parent.id);
        for result in results {
            let result_origin = self.origin(result.id);
            let count = self
                .retained_parents
                .get(&result_origin)
                .map_or(0, Vec::len);
            self.mapping_budget
                .charge(count.saturating_add(1), 0, span)?;
            if self
                .retained_parents
                .get(&result_origin)
                .is_some_and(|parents| parents.iter().any(|p| self.origin(p.id) == origin))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn end_value(&mut self, value: Value, conditional: bool, span: Span) -> Result<(), Diagnostic> {
        self.emit(self.drop_instruction(value, conditional), span)
    }
    fn drop_temporary(
        &mut self,
        value: Value,
        locals: &BTreeMap<String, Value>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.is_affine(value.ty) && !self.is_named(value, locals) {
            self.end_value(value, false, span)?;
        }
        Ok(())
    }
    fn projection_end(&self, projection: Value, region: u32) -> InstructionKind {
        if self.octet_projected.contains(&self.origin(projection.id)) {
            InstructionKind::OctetProjectEnd { projection, region }
        } else {
            InstructionKind::FieldProjectEnd { projection, region }
        }
    }
    fn cpu_cleanup_values(
        &mut self,
        candidates: &[Value],
        span: Span,
    ) -> Result<Vec<Value>, Diagnostic> {
        let mut values = Vec::new();
        let mut seen = BTreeSet::new();
        for value in candidates {
            if !self.is_affine(value.ty) || !seen.insert(value.id) {
                continue;
            }
            if self.projected.contains(&self.origin(value.id)) {
                continue;
            }
            let ownership = self.cpu_retirement_roles.get(&value.id).ok_or_else(|| {
                error(
                    "K001",
                    "CPU cleanup operand has no actual lexical ownership role",
                    span,
                )
            })?;
            let external_data = matches!(value.ty, InterfaceSort::Data(_))
                && matches!(ownership.role, CpuRetirementRole::Parameter { .. })
                && matches!(ownership.kind, CpuRetirementKind::Loan { .. })
                && !self.retained.contains_key(&self.origin(value.id));
            if external_data {
                continue;
            }
            self.mapping_budget
                .charge(1, std::mem::size_of::<Value>(), span)?;
            values.push(*value);
        }
        Ok(values)
    }

    fn cpu_owned_queue_outcome(&self, value: Value, kind: CpuRetirementKind) -> bool {
        let (Some(authority), InterfaceSort::Control(ast::ControlRef(index))) =
            (self.cpu, value.ty)
        else {
            return false;
        };
        matches!(kind, CpuRetirementKind::Control { mode: None })
            && matches!(
                authority.program().controls.get(index),
                Some(ast::ControlType::ChannelSend(_) | ast::ControlType::ChannelReceive(_))
            )
    }

    /// A scope drain refuses live selected channel outcome packets, so the
    /// scope's own unconsumed outcomes are retired on the failure path first.
    fn cpu_cleanup_queue_outcomes(
        &mut self,
        boundary: CpuLexicalBoundary,
        candidates: &[Value],
        span: Span,
    ) -> Result<(), Diagnostic> {
        let mut outcomes = Vec::new();
        for value in candidates.iter().rev() {
            let ownership = self
                .cpu_retirement_roles
                .get(&value.id)
                .copied()
                .ok_or_else(|| error("K001", "CPU cleanup lost its exact operand role", span))?;
            if ownership.boundary != boundary
                || !self.cpu_owned_queue_outcome(*value, ownership.kind)
            {
                continue;
            }
            self.mapping_budget
                .charge(1, std::mem::size_of::<Value>(), span)?;
            outcomes.push(*value);
        }
        let start = self.cpu_retire_boundary(boundary, &outcomes, span)?;
        for value in outcomes {
            self.emit(
                InstructionKind::Cpu(CpuInstruction::ControlEnd {
                    input: value,
                    conditional: true,
                }),
                span,
            )?;
        }
        self.cpu_finish_retirement(start, span)
    }

    fn cpu_cleanup_boundary(
        &mut self,
        boundary: CpuLexicalBoundary,
        candidates: &[Value],
        span: Span,
    ) -> Result<(), Diagnostic> {
        let mut loans = Vec::new();
        let mut owners = Vec::new();
        for value in candidates.iter().rev() {
            let ownership = self
                .cpu_retirement_roles
                .get(&value.id)
                .copied()
                .ok_or_else(|| error("K001", "CPU cleanup lost its exact operand role", span))?;
            if ownership.boundary != boundary {
                continue;
            }
            // Selected channel outcomes were retired before the scope drain.
            if matches!(boundary, CpuLexicalBoundary::Scope { .. })
                && self.cpu_owned_queue_outcome(*value, ownership.kind)
            {
                continue;
            }
            self.mapping_budget
                .charge(1, std::mem::size_of::<Value>(), span)?;
            if matches!(
                ownership.kind,
                CpuRetirementKind::Loan { .. } | CpuRetirementKind::Control { mode: Some(_) }
            ) {
                loans.push(*value);
            } else {
                owners.push(*value);
            }
        }
        loans.extend(owners);
        let start = self.cpu_retire_boundary(boundary, &loans, span)?;
        for value in loans {
            let ownership = self
                .cpu_retirement_roles
                .get(&value.id)
                .copied()
                .ok_or_else(|| {
                    error("K001", "CPU authorized cleanup lost its operand role", span)
                })?;
            let operation = match ownership.kind {
                CpuRetirementKind::Loan { .. } => InstructionKind::ViewEnd {
                    input: value,
                    conditional: true,
                },
                CpuRetirementKind::Control { .. } => {
                    InstructionKind::Cpu(CpuInstruction::ControlEnd {
                        input: value,
                        conditional: true,
                    })
                }
                CpuRetirementKind::Capture => {
                    InstructionKind::Cpu(CpuInstruction::CaptureRelease {
                        input: value,
                        conditional: true,
                    })
                }
                CpuRetirementKind::Owner => self.drop_instruction(value, true),
            };
            self.emit(operation, span)?;
        }
        self.cpu_finish_retirement(start, span)
    }

    fn cpu_failure_terminal(
        &mut self,
        boundary: BlockId,
        kind: CpuFailureKind,
    ) -> Result<(), Diagnostic> {
        self.terminate(Terminator::CpuFailure {
            boundary,
            kind,
            inout_roots: self.cpu_inout_roots.clone(),
        })
    }

    fn cpu_cleanup_plan(
        &mut self,
        plan: &[CpuLexicalBoundary],
        candidates: &[Value],
        owner: BlockId,
        pending: Option<CpuFailureKind>,
        drained: Option<u32>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let original_body = self.cpu_active_body;
        let mut count = plan.len();
        while count != 0 {
            count -= 1;
            let boundary = plan[count];
            self.cpu_active_body = *self.cpu_lexical_origins.get(&boundary).ok_or_else(|| {
                error(
                    "K001",
                    "cleanup target lacks genuine original lexical body",
                    span,
                )
            })?;
            if let CpuLexicalBoundary::Scope { region, .. } = boundary
                && drained != Some(region)
            {
                if self.instruction_count >= self.max_instructions {
                    return Err(error(
                        "K900",
                        "CPU drain instruction budget exhausted",
                        span,
                    ));
                }
                self.instruction_count += 1;
                self.cpu_cleanup_queue_outcomes(boundary, candidates, span)?;
                let invocation = self.current;
                let normal = self.cpu_block_with_parameters(Vec::new(), span)?;
                let needs_failed_tail =
                    pending.is_none() || pending == Some(CpuFailureKind::Cancelled);
                let failed = if needs_failed_tail {
                    self.cpu_block_with_parameters(Vec::new(), span)?
                } else {
                    normal
                };
                let domain = self.cpu_block_with_parameters(Vec::new(), span)?;
                self.terminate(Terminator::CpuInvoke {
                    operation: Instruction {
                        kind: InstructionKind::Cpu(CpuInstruction::ScopeDrain { region }),
                        span,
                    },
                    normal: Some(Edge {
                        target: normal,
                        arguments: Vec::new(),
                    }),
                    failed: Edge {
                        target: failed,
                        arguments: Vec::new(),
                    },
                    cancelled: None,
                    domain: Edge {
                        target: domain,
                        arguments: Vec::new(),
                    },
                })?;
                self.current = domain;
                self.cpu_failure_terminal(invocation, CpuFailureKind::Domain)?;
                if needs_failed_tail {
                    self.mapping_budget.charge(
                        self.retired.len(),
                        self.retired.len().saturating_mul(32),
                        span,
                    )?;
                    let retired = self.retired.clone();
                    self.current = failed;
                    self.cpu_cleanup_plan(
                        &plan[..count + 1],
                        candidates,
                        if pending.is_some() { owner } else { invocation },
                        Some(CpuFailureKind::Ordinary),
                        Some(region),
                        span,
                    )?;
                    self.retired = retired;
                }
                self.current = normal;
            }
            self.cpu_cleanup_boundary(boundary, candidates, span)?;
            match boundary {
                CpuLexicalBoundary::Scope { region, .. } => {
                    let scope = self
                        .cpu_scopes
                        .iter()
                        .find(|scope| scope.region == region)
                        .ok_or_else(|| {
                            error("K001", "CPU cleanup scope lost its original prefix", span)
                        })?;
                    self.mapping_budget.charge(
                        scope.prefix.len(),
                        scope
                            .prefix
                            .len()
                            .saturating_mul(std::mem::size_of::<Value>()),
                        span,
                    )?;
                    let prefix = scope.prefix.clone();
                    self.emit(
                        InstructionKind::Cpu(CpuInstruction::ScopeExit {
                            region,
                            prefix,
                            escaping: Vec::new(),
                        }),
                        span,
                    )?;
                }
                CpuLexicalBoundary::Projection { region, .. } => {
                    let projection = self
                        .active_projections
                        .iter()
                        .find(|(_, active, _)| *active == region)
                        .map(|(value, _, _)| *value)
                        .ok_or_else(|| {
                            error(
                                "K001",
                                "CPU cleanup projection lost its exact live anchor",
                                span,
                            )
                        })?;
                    self.emit(self.projection_end(projection, region), span)?;
                }
                CpuLexicalBoundary::Function | CpuLexicalBoundary::Block { .. } => {}
            }
        }
        self.cpu_active_body = original_body;
        if let Some(kind) = pending {
            self.cpu_failure_terminal(owner, kind)?;
        }
        Ok(())
    }

    fn cleanup_trap(&mut self, stack: &[Value], span: Span) -> Result<(), Diagnostic> {
        if self.cpu.is_some() {
            let count = self
                .cleanup_owned
                .len()
                .saturating_add(stack.len())
                .saturating_add(self.active_projections.len())
                .saturating_add(self.borrowed_inputs.len());
            self.mapping_budget.charge(
                count,
                count.saturating_mul(std::mem::size_of::<Value>()),
                span,
            )?;
            let candidates: Vec<_> = self
                .cleanup_owned
                .iter()
                .chain(stack)
                .chain(
                    self.borrowed_inputs
                        .iter()
                        .filter(|value| matches!(value.ty, InterfaceSort::Control(_))),
                )
                .chain(self.active_projections.iter().map(|(_, _, parent)| parent))
                .copied()
                .collect();
            let values = self.cpu_cleanup_values(&candidates, span)?;
            self.mapping_budget.charge(
                self.cpu_lexical_stack.len(),
                self.cpu_lexical_stack
                    .len()
                    .saturating_mul(std::mem::size_of::<CpuLexicalBoundary>()),
                span,
            )?;
            let plan = self.cpu_lexical_stack.clone();
            let cleanup = self.cpu_cleanup;
            let source_phase = self.cpu_body_phase;
            self.cpu_body_phase = CpuOriginalBodyPhase::FailureCleanup;
            self.cpu_cleanup = true;
            let result = self.cpu_cleanup_plan(&plan, &values, self.current, None, None, span);
            self.cpu_cleanup = cleanup;
            self.cpu_body_phase = source_phase;
            return result;
        }
        let borrowed: BTreeSet<_> = self
            .borrowed_inputs
            .iter()
            .map(|v| self.origin(v.id))
            .collect();
        let mut owned = BTreeMap::new();
        for value in self
            .cleanup_owned
            .iter()
            .chain(stack)
            .chain(self.active_projections.iter().map(|(_, _, record)| record))
        {
            if self.is_affine(value.ty) {
                let origin = self.origin(value.id);
                if !borrowed.contains(&origin) && !self.projected.contains(&origin) {
                    owned.insert(origin, *value);
                }
            }
        }
        let retained: Vec<_> = owned
            .iter()
            .filter_map(|(origin, value)| {
                self.retained
                    .contains_key(origin)
                    .then_some((*origin, *value))
            })
            .collect();
        for (origin, value) in retained.into_iter().rev() {
            self.end_value(value, true, span)?;
            owned.remove(&origin);
        }
        for (projection, region, _) in self.active_projections.clone().into_iter().rev() {
            self.emit(self.projection_end(projection, region), span)?;
        }
        for (_, buffer) in owned.into_iter().rev() {
            self.emit(self.drop_instruction(buffer, true), span)?;
        }
        Ok(())
    }
    fn value(&mut self, ty: impl Into<InterfaceSort>) -> Result<Value, Diagnostic> {
        if self.next >= 1_000_000 {
            return Err(error(
                "K900",
                "SSA lowering value budget exhausted",
                Span::default(),
            ));
        }
        let ty = canonical_sort(self.cpu, ty.into(), Span::default())?;
        let v = Value {
            id: ValueId(self.next),
            ty,
        };
        if self.cpu.is_some() && self.is_affine(v.ty) {
            let kind = if matches!(v.ty, InterfaceSort::Control(_)) {
                CpuRetirementKind::Control { mode: None }
            } else {
                CpuRetirementKind::Owner
            };
            self.cpu_record_temporary(v, kind, Span::default())?;
            self.cpu_node_values.push(v);
        }
        self.next += 1;
        Ok(v)
    }
    fn block_id(
        &mut self,
        types: impl IntoIterator<Item = InterfaceSort>,
    ) -> Result<BlockId, Diagnostic> {
        if self.blocks.len() >= 16384 {
            return Err(error(
                "K900",
                "SSA lowering block budget exhausted",
                Span::default(),
            ));
        }
        let parameters = types
            .into_iter()
            .map(|t| self.value(t))
            .collect::<Result<Vec<_>, _>>()?;
        let id = BlockId(self.blocks.len());
        self.blocks.push(BuildingBlock {
            parameters,
            instructions: vec![],
            terminator: None,
        });
        Ok(id)
    }
    fn emit(&mut self, kind: InstructionKind, span: Span) -> Result<(), Diagnostic> {
        self.cpu_prepare_retirement(&kind, span)?;
        if let Some(node) = self
            .cpu_current_node
            .filter(|_| !self.cpu_cleanup && self.cpu_body_phase == CpuOriginalBodyPhase::Active)
        {
            let site = (self.current, self.blocks[self.current.0].instructions.len());
            self.mapping_budget.charge(2, 96, span)?;
            self.cpu_semantic_sites.insert(site, node);
            self.cpu_semantic_ordinals.insert(site, self.cpu_node_event);
            self.cpu_node_event = self
                .cpu_node_event
                .checked_add(1)
                .ok_or_else(|| error("K900", "CPU source event ordinal exhausted", span))?;
        }
        if self.instruction_count >= self.max_instructions {
            return Err(error(
                "K900",
                "SSA lowering instruction budget exhausted",
                span,
            ));
        }
        let consumed = match &kind {
            InstructionKind::Cpu(
                CpuInstruction::ControlMove { input, .. }
                | CpuInstruction::ControlEnd { input, .. }
                | CpuInstruction::ControlAdopt { input }
                | CpuInstruction::Join { input, .. }
                | CpuInstruction::OutcomeUnpack { input, .. }
                | CpuInstruction::ErrorPropagate { input },
            ) => Some(input.id),
            InstructionKind::SharedNew { input, .. } if self.is_affine(input.ty) => Some(input.id),
            InstructionKind::SharedUnwrap { input, .. } | InstructionKind::SharedDrop { input } => {
                Some(input.id)
            }
            InstructionKind::VariantPayload { input, .. } if self.is_affine(input.ty) => {
                Some(input.id)
            }
            InstructionKind::OwnerMove { input, .. } => Some(input.id),
            InstructionKind::BufferMove { input, .. } => Some(input.id),
            InstructionKind::OwnerDrop { owner, .. } => Some(owner.id),
            InstructionKind::BufferDrop { buffer, .. } => Some(buffer.id),
            InstructionKind::OwnerFieldTake { parent_in, .. }
            | InstructionKind::OwnerFieldInit { parent_in, .. }
            | InstructionKind::OwnerFieldReplace { parent_in, .. } => Some(parent_in.id),
            _ => None,
        };
        if let Some(id) = consumed {
            self.mapping_budget.charge(1, 32, span)?;
            self.retired.insert(id);
        }
        self.instruction_count += 1;
        if self.cpu_fallible(&kind) {
            return self.emit_cpu_invoke(kind, span);
        }
        self.cpu_record_cfg_occurrence(
            CpuOriginalCfgRole::Instruction {
                block: self.current,
                index: self.blocks[self.current.0].instructions.len(),
            },
            span,
        )?;
        self.blocks[self.current.0]
            .instructions
            .push(Instruction { kind, span });
        Ok(())
    }

    fn pop(stack: &mut Vec<Value>, span: Span) -> Result<Value, Diagnostic> {
        stack
            .pop()
            .ok_or_else(|| error("K003", "lowering stack underflow", span))
    }
    #[inline(never)]
    fn lower_foreign_call(
        &mut self,
        name: &str,
        span: Span,
        stack: &mut Vec<Value>,
    ) -> Result<(), Diagnostic> {
        let signature = &self.signatures[name];
        let arguments = stack.split_off(stack.len() - signature.inputs.len());
        let types = signature.outputs.clone();
        let outputs = types
            .into_iter()
            .map(|ty| self.value(ty))
            .collect::<Result<Vec<_>, _>>()?;
        self.emit(
            InstructionKind::ForeignCall {
                callee: name.to_owned(),
                arguments,
                outputs: outputs.clone(),
            },
            span,
        )?;
        stack.extend(outputs);
        Ok(())
    }
    // Keep primitive/call emission off the recursive control traversal frame.
    // This path never recursively lowers a source block.
    #[inline(never)]
    fn lower_word(
        &mut self,
        name: &str,
        span: Span,
        stack: &mut Vec<Value>,
        locals: &BTreeMap<String, Value>,
    ) -> Result<(), Diagnostic> {
        if let Some(value) = locals.get(name) {
            stack.push(*value);
            return Ok(());
        }
        if let Some(op) = BinaryOp::parse(name) {
            let right = Self::pop(stack, span)?;
            let left = Self::pop(stack, span)?;
            let t = left
                .ty
                .data()
                .and_then(|ty| op.output(ty))
                .map(InterfaceSort::Data)
                .ok_or_else(|| error("K006", "unsupported binary type", span))?;
            let output = self.value(t)?;
            self.emit(
                InstructionKind::Binary {
                    output,
                    op,
                    left,
                    right,
                },
                span,
            )?;
            stack.push(output);
            return Ok(());
        }
        use crate::primitive::Primitive as P;
        match P::parse(name) {
            Some(P::Dup) => {
                stack.push(
                    *stack
                        .last()
                        .ok_or_else(|| error("K003", "dup stack underflow", span))?,
                );
            }
            Some(P::Drop | P::BufferDrop) => {
                let value = Self::pop(stack, span)?;
                if name == "buffer.drop" && self.retained.contains_key(&self.origin(value.id)) {
                    return Err(error("RL008", "buffer.drop cannot consume a view", span));
                }
                if self.is_affine(value.ty) {
                    self.end_value(value, false, span)?;
                }
            }
            Some(P::Swap) => {
                let b = Self::pop(stack, span)?;
                let a = Self::pop(stack, span)?;
                stack.extend([b, a]);
            }
            Some(P::Over) => {
                if stack.len() < 2 {
                    return Err(error("K003", "over underflow", span));
                }
                stack.push(stack[stack.len() - 2]);
            }
            Some(P::Rot) => {
                let c = Self::pop(stack, span)?;
                let b = Self::pop(stack, span)?;
                let a = Self::pop(stack, span)?;
                stack.extend([b, c, a]);
            }
            Some(P::Print | P::Println) => {
                let value = Self::pop(stack, span)?;
                self.emit(
                    InstructionKind::Print {
                        value,
                        newline: name == "println",
                    },
                    span,
                )?;
            }
            Some(P::Not | P::Neg) => {
                let input = Self::pop(stack, span)?;
                let output = self.value(input.ty)?;
                self.emit(
                    InstructionKind::Unary {
                        output,
                        op: if name == "not" {
                            UnaryOp::Not
                        } else {
                            UnaryOp::Neg
                        },
                        input,
                    },
                    span,
                )?;
                stack.push(output);
            }
            Some(P::CastI32 | P::CastI64 | P::CastF32 | P::CastF64) => {
                let input = Self::pop(stack, span)?;
                let target = match name {
                    "i32.cast" => Type::I32,
                    "i64.cast" => Type::I64,
                    "f32.cast" => Type::F32,
                    _ => Type::F64,
                };
                let output = self.value(target)?;
                self.emit(InstructionKind::Cast { output, input }, span)?;
                stack.push(output);
            }
            Some(P::BufferNew) => {
                let length = Self::pop(stack, span)?;
                let output = self.value(Type::BufferI64)?;
                self.emit(InstructionKind::BufferNew { output, length }, span)?;
                stack.push(output);
            }
            Some(P::BufferLen) => {
                let buffer = Self::pop(stack, span)?;
                let output = self.value(Type::I64)?;
                self.emit(InstructionKind::BufferLen { output, buffer }, span)?;
                self.drop_temporary(buffer, locals, span)?;
                stack.push(output);
            }
            Some(P::BufferGet) => {
                let index = Self::pop(stack, span)?;
                let buffer = Self::pop(stack, span)?;
                let output = self.value(Type::I64)?;
                self.emit(
                    InstructionKind::BufferGet {
                        output,
                        buffer,
                        index,
                    },
                    span,
                )?;
                self.drop_temporary(buffer, locals, span)?;
                stack.push(output);
            }
            Some(P::BufferSet) => {
                let value = Self::pop(stack, span)?;
                let index = Self::pop(stack, span)?;
                let buffer = Self::pop(stack, span)?;
                self.emit(
                    InstructionKind::BufferSet {
                        buffer,
                        index,
                        value,
                    },
                    span,
                )?;
                self.drop_temporary(buffer, locals, span)?;
            }
            _ => {
                let signatures = self.signatures;
                let signature = signatures
                    .get(name)
                    .ok_or_else(|| error("K003", "unknown KIR callee", span))?;
                if stack.len() < signature.inputs.len() {
                    return Err(error("K003", "callee stack underflow", span));
                }
                let mut arguments = stack.split_off(stack.len() - signature.inputs.len());
                let types = &signature.outputs;
                let modes = &signature.modes;
                let result_loans = &signature.result_loans;
                for (result, relation) in result_loans.iter().enumerate() {
                    let Some(relation) = relation else {
                        continue;
                    };
                    let source = arguments.get(relation.input).copied().ok_or_else(|| {
                        error("RL003", "returned loan input ordinal is invalid", span)
                    })?;
                    if !self.is_named(source, locals)
                        && !self.retained.contains_key(&self.origin(source.id))
                    {
                        return Err(error(
                            "RL010",
                            format!(
                                "returned loan result {result} requires an original named owner or authenticated view",
                            ),
                            span,
                        ));
                    }
                }
                let mut temporaries = Vec::new();
                let mut control_borrows = Vec::new();
                for (argument, mode) in arguments.iter_mut().zip(modes.iter().copied()) {
                    if self.is_affine(argument.ty) {
                        if mode == ParameterMode::Take {
                            if self.retained.contains_key(&self.origin(argument.id)) {
                                return Err(error("RL008", "take cannot consume a view", span));
                            }
                            *argument = self.move_buffer(*argument, span)?;
                        } else if matches!(argument.ty, InterfaceSort::Control(_))
                            && matches!(mode, ParameterMode::In | ParameterMode::InOut)
                        {
                            let input = *argument;
                            if !self.is_named(input, locals) && !temporaries.contains(&input) {
                                temporaries.push(input);
                            }
                            let borrowed = self.borrow_whole_view(input, mode, span)?;
                            control_borrows.push(borrowed);
                            *argument = borrowed;
                        } else if !self.is_named(*argument, locals)
                            && !temporaries.contains(argument)
                        {
                            temporaries.push(*argument);
                        }
                    }
                }
                let outputs = types
                    .iter()
                    .copied()
                    .map(|t| self.value(t))
                    .collect::<Result<Vec<_>, _>>()?;
                let mut adopted = BTreeMap::new();
                for (output, relation) in outputs.iter().zip(result_loans) {
                    if let Some(relation) = relation {
                        self.retained.insert(output.id, relation.mode);
                        let source = arguments[relation.input];
                        self.inherit_view_parent(*output, source, span)?;
                        if !self.is_named(source, locals)
                            && self.retained.contains_key(&self.origin(source.id))
                        {
                            adopted.insert(source.id, source);
                        }
                    }
                }
                let call_site = (self.current, self.blocks[self.current.0].instructions.len());
                self.emit(
                    InstructionKind::Call {
                        callee: name.to_owned(),
                        arguments,
                        outputs: outputs.clone(),
                    },
                    span,
                )?;
                let call_continuation =
                    if let Some(node) = self.cpu_current_node.filter(|_| self.cpu.is_some()) {
                        let entries = stack
                            .len()
                            .saturating_add(outputs.len())
                            .saturating_add(locals.len())
                            .saturating_add(self.cleanup_owned.len());
                        let names = locals
                            .keys()
                            .fold(0usize, |bytes, name| bytes.saturating_add(name.len()));
                        self.mapping_budget.charge(
                            entries,
                            entries.saturating_mul(128).saturating_add(names),
                            span,
                        )?;
                        let mut conditional_stack = stack.clone();
                        conditional_stack.extend_from_slice(&outputs);
                        let snapshot = self.cpu_snapshot(span)?;
                        Some((
                            node,
                            self.current,
                            PendingTrap {
                                kind: CpuCheckpointKind::CallContinuation,
                                block: call_site.0,
                                instruction_boundary: call_site.1 + 1,
                                locals: locals.clone(),
                                stack: conditional_stack,
                                cleanup_owned: self.cleanup_owned.clone(),
                                cpu_snapshot: snapshot,
                                cpu_call: None,
                            },
                        ))
                    } else {
                        None
                    };
                for parent in adopted.into_values() {
                    self.emit(self.adopt_instruction(parent), span)?;
                }
                for borrowed in control_borrows {
                    if !self.ends_result_ancestor(borrowed, &outputs, span)? {
                        self.end_value(borrowed, false, span)?;
                    }
                }
                for buffer in temporaries {
                    if !self.ends_result_ancestor(buffer, &outputs, span)? {
                        self.end_value(buffer, false, span)?;
                    }
                }
                stack.extend(outputs);
                if let Some((node, normal_entry, mut checkpoint)) = call_continuation {
                    let post_cleanup = self.cpu_snapshot(span)?.ok_or_else(|| {
                        error(
                            "K001",
                            "CPU source call lost its post-cleanup Builder state",
                            span,
                        )
                    })?;
                    self.mapping_budget.charge(
                        1,
                        std::mem::size_of::<CpuCallContinuation>(),
                        span,
                    )?;
                    checkpoint.cpu_call = Some(Box::new(CpuCallContinuation {
                        call_site,
                        normal_entry,
                        cleanup_end: (self.current, self.blocks[self.current.0].instructions.len()),
                        post_cleanup,
                    }));
                    self.cpu_calls.push((node, checkpoint));
                }
            }
        }
        Ok(())
    }
    #[inline(never)]
    fn lower_octet_projection(
        &mut self,
        node: &ast::Node,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        depth: usize,
    ) -> Result<bool, Diagnostic> {
        let NodeKind::OctetWith { text, body } = &node.kind else {
            unreachable!()
        };
        let end = Self::pop(stack, node.span)?;
        let start = Self::pop(stack, node.span)?;
        let input = Self::pop(stack, node.span)?;
        if start.ty != InterfaceSort::Data(Type::I64)
            || end.ty != InterfaceSort::Data(Type::I64)
            || !crate::check::source_octet_matches(
                self.type_context,
                data_sort(input.ty, node.span)?,
                *text,
                self.shared_source,
            )
        {
            return Err(error(
                "K006",
                "octet projection receiver/index mismatch",
                node.span,
            ));
        }
        let output = self.value(input.ty)?;
        let region = self.projection_region(node)?;
        self.emit(
            InstructionKind::OctetProjectBegin {
                output,
                input,
                start,
                end,
                region,
            },
            node.span,
        )?;
        if let Some(ids) = self.node_ids {
            let id = ids[&(node as *const ast::Node as usize)];
            self.mapping_budget.charge(0, 128, node.span)?;
            self.source_projections.insert(id, (output, region, input));
        }
        self.mapping_budget.charge(1, 32, node.span)?;
        self.octet_projected.insert(output.id);
        self.projected.insert(output.id);
        self.active_projections.push((output, region, input));
        let boundary = self.cpu_projection_boundary(node, region)?;
        if let Some(boundary) = boundary {
            self.cpu_push_boundary(boundary, node.span)?;
        }
        stack.push(output);
        let retained = self.is_named(input, locals);
        let live = self.lower_original_child(
            node,
            CpuAstChild::OctetBody,
            body,
            stack,
            locals,
            depth + 1,
        )?;
        if live {
            if stack.iter().any(|v| self.origin(v.id) == output.id) {
                return Err(error(
                    "O107",
                    "octet view escapes its lexical region",
                    node.span,
                ));
            }
            self.emit(
                InstructionKind::OctetProjectEnd {
                    projection: self.active_projections.last().expect("active octet view").0,
                    region,
                },
                node.span,
            )?;
            if let Some(boundary) = boundary {
                self.cpu_pop_boundary(boundary, stack, node.span)?;
            }
            self.active_projections.pop();
            if !retained {
                self.emit(self.drop_instruction(input, false), node.span)?;
            }
        } else {
            if let Some(boundary) = boundary {
                self.cpu_pop_boundary(boundary, &[], node.span)?;
            }
            self.active_projections.pop();
        }
        self.projected.remove(&output.id);
        Ok(live)
    }
    #[inline(never)]
    fn lower_projection(
        &mut self,
        node: &ast::Node,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        depth: usize,
    ) -> Result<bool, Diagnostic> {
        let NodeKind::FieldWith {
            record_type,
            field,
            mode,
            body,
        } = &node.kind
        else {
            unreachable!("projection dispatch")
        };
        let record = Self::pop(stack, node.span)?;
        if record.ty != InterfaceSort::Data(*record_type) {
            return Err(error(
                "K006",
                "projection receiver type mismatch",
                node.span,
            ));
        }
        let ty = record_field_type(self.type_context, record.ty, *field)
            .ok_or_else(|| error("K006", "unknown projection field", node.span))?;
        let output = self.value(ty)?;
        let region = self.projection_region(node)?;
        self.emit(
            InstructionKind::FieldProjectBegin {
                output,
                record,
                field: *field,
                mode: *mode,
                region,
            },
            node.span,
        )?;
        if let Some(ids) = self.node_ids {
            let id = ids[&(node as *const ast::Node as usize)];
            self.mapping_budget.charge(0, 128, node.span)?;
            self.source_projections.insert(id, (output, region, record));
        }
        self.projected.insert(output.id);
        self.active_projections.push((output, region, record));
        let boundary = self.cpu_projection_boundary(node, region)?;
        if let Some(boundary) = boundary {
            self.cpu_push_boundary(boundary, node.span)?;
        }
        stack.push(output);
        let retained_receiver = self.is_named(record, locals);
        let live = self.lower_original_child(
            node,
            CpuAstChild::FieldBody,
            body,
            stack,
            locals,
            depth + 1,
        )?;
        if live {
            if stack.iter().any(|value| self.origin(value.id) == output.id) {
                return Err(error(
                    "O101",
                    "a projected field cannot escape its lexical region",
                    node.span,
                ));
            }
            self.emit(
                InstructionKind::FieldProjectEnd {
                    projection: self
                        .active_projections
                        .last()
                        .expect("active lexical projection")
                        .0,
                    region,
                },
                node.span,
            )?;
            if let Some(boundary) = boundary {
                self.cpu_pop_boundary(boundary, stack, node.span)?;
            }
            self.active_projections.pop();
            if !retained_receiver {
                self.emit(self.drop_instruction(record, false), node.span)?;
            }
        } else {
            if let Some(boundary) = boundary {
                self.cpu_pop_boundary(boundary, &[], node.span)?;
            }
            self.active_projections.pop();
        }
        self.projected.remove(&output.id);
        Ok(live)
    }
    #[inline(never)]
    fn prepare_variant_match<'n>(
        &mut self,
        node: &'n ast::Node,
        node_id: Option<usize>,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        prepared: bool,
    ) -> Result<VariantMatchState<'n>, Diagnostic> {
        if prepared && !matches!(node.kind, NodeKind::SharedMatch { .. }) {
            return Err(error(
                "K001",
                "prepared match is not its exact original shared-outcome operation",
                node.span,
            ));
        }
        let (union_type, arms, empty_failure) = match &node.kind {
            NodeKind::Cpu(ast::CpuOperation::Match { .. }) => {
                let sort = stack
                    .last()
                    .ok_or_else(|| error("K003", "CPU match stack underflow", node.span))?
                    .ty;
                (
                    sort,
                    SourceMatchArms::new(node)
                        .ok_or_else(|| error("K001", "CPU match arms missing", node.span))?,
                    false,
                )
            }
            NodeKind::VariantMatch { union_type, .. } => (
                InterfaceSort::Data(*union_type),
                SourceMatchArms::new(node).expect("nominal match"),
                false,
            ),
            NodeKind::SharedMatch {
                operation,
                family,
                payload,
                ..
            } => {
                let (expected, outcome, _) = crate::check::shared_match_descriptor(
                    self.type_context,
                    *operation,
                    *family,
                    *payload,
                    node.span,
                )?;
                if prepared {
                    if stack
                        .last()
                        .is_none_or(|value| value.ty != InterfaceSort::Data(outcome))
                    {
                        return Err(error(
                            "K006",
                            "prepared shared match lost its actual intrinsic outcome",
                            node.span,
                        ));
                    }
                } else {
                    let mut input = Self::pop(stack, node.span)?;
                    if input.ty != InterfaceSort::Data(expected) {
                        return Err(error(
                            "K006",
                            "shared match input family or payload mismatch",
                            node.span,
                        ));
                    }
                    if *operation == ast::SharedMatchOperation::Unwrap {
                        input = self.move_buffer(input, node.span)?;
                    }
                    let output = self.value(outcome)?;
                    self.emit(
                        if *operation == ast::SharedMatchOperation::Upgrade {
                            InstructionKind::SharedUpgrade { output, input }
                        } else {
                            InstructionKind::SharedUnwrap { output, input }
                        },
                        node.span,
                    )?;
                    if *operation == ast::SharedMatchOperation::Upgrade {
                        self.drop_temporary(input, locals, node.span)?;
                    }
                    stack.push(output);
                }
                (
                    InterfaceSort::Data(outcome),
                    SourceMatchArms::new(node).expect("shared match"),
                    *operation == ast::SharedMatchOperation::Upgrade,
                )
            }
            _ => unreachable!(),
        };
        self.mapping_budget.charge(
            arms.len().saturating_mul(
                stack
                    .len()
                    .saturating_add(locals.len())
                    .saturating_add(self.cleanup_owned.len())
                    .saturating_add(1),
            ),
            arms.len()
                .saturating_mul(
                    stack
                        .len()
                        .saturating_add(locals.len())
                        .saturating_add(self.cleanup_owned.len())
                        .saturating_add(1),
                )
                .saturating_mul(128),
            node.span,
        )?;
        if let Some(id) = node_id {
            let cpu_snapshot = self.cpu_snapshot(node.span)?;
            self.source_variant_entries.insert(
                id,
                PendingTrap {
                    kind: CpuCheckpointKind::Variant,
                    block: self.current,
                    instruction_boundary: self.blocks[self.current.0].instructions.len(),
                    locals: locals.clone(),
                    stack: stack.clone(),
                    cleanup_owned: self.cleanup_owned.clone(),
                    cpu_snapshot,
                    cpu_call: None,
                },
            );
        }
        let mut input = Self::pop(stack, node.span)?;
        if input.ty != union_type {
            return Err(error(
                "K006",
                "variant match nominal input mismatch",
                node.span,
            ));
        }
        let cpu = if let NodeKind::Cpu(ast::CpuOperation::Match { kind, .. }) = &node.kind {
            let authority = self
                .cpu
                .ok_or_else(|| error("K006", "CPU match lacks source authority", node.span))?;
            let rows = cpu_match_rows(authority, self.type_context, *kind, input.ty, node.span)?;
            if rows.len() != arms.len() {
                return Err(error(
                    "K006",
                    "CPU match omits an exact outcome alternative",
                    node.span,
                ));
            }
            Some((*kind, rows))
        } else {
            None
        };
        let borrowed_variant = self.retained.contains_key(&self.origin(input.id));
        if self.is_affine(input.ty) && !borrowed_variant {
            input = self.move_buffer(input, node.span)?;
        }
        let prefix = stack.clone();
        let original_locals = locals.clone();
        let original_cleanup = self.cleanup_owned.clone();
        let original_projections = self.active_projections.clone();
        let original_retired = self.retired.clone();
        let mut entries = Vec::new();
        for index in 0..arms.len() {
            let (tag, _) = arms.arm(index);
            entries.push((*tag, self.block_id(prefix.iter().map(|v| v.ty))?));
        }
        self.terminate(Terminator::TagSwitch {
            input,
            cases: entries
                .iter()
                .map(|(tag, id)| {
                    (
                        *tag,
                        Edge {
                            target: *id,
                            arguments: prefix.clone(),
                        },
                    )
                })
                .collect(),
        })?;
        let retired = original_retired.clone();
        Ok(VariantMatchState {
            union_type,
            arms,
            empty_failure,
            cpu,
            input,
            borrowed_variant,
            prefix,
            original_locals,
            original_cleanup,
            original_projections,
            original_retired,
            entries,
            results: Vec::new(),
            exit_children: BTreeMap::new(),
            retired,
        })
    }
    #[inline(never)]
    fn lower_variant_match(
        &mut self,
        node: &ast::Node,
        node_id: Option<usize>,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        depth: usize,
    ) -> Result<bool, Diagnostic> {
        let mut state = self.prepare_variant_match(node, node_id, stack, locals, false)?;
        for index in 0..state.entries.len() {
            let mut arm = self.prepare_variant_arm(node, &state, index)?;
            let (_, body) = state.arms.arm(index);
            let child = Self::cpu_match_child(node, index)?;
            let live = self.lower_original_child(
                node,
                child,
                body,
                &mut arm.row,
                &mut arm.bindings,
                depth + 1,
            )?;
            self.record_variant_arm(&mut state, node, index, arm, live)?;
        }
        self.finish_variant_match(node, node_id, stack, locals, state)
    }
    fn lower_prepared_variant_match(
        &mut self,
        node: &ast::Node,
        node_id: Option<usize>,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        depth: usize,
    ) -> Result<bool, Diagnostic> {
        if let Some(node) = node_id {
            self.lowered_nodes.insert(node);
        }
        let mut state = self.prepare_variant_match(node, node_id, stack, locals, true)?;
        for index in 0..state.entries.len() {
            let mut arm = self.prepare_variant_arm(node, &state, index)?;
            let (_, body) = state.arms.arm(index);
            let child = Self::cpu_match_child(node, index)?;
            let live = self.lower_original_child(
                node,
                child,
                body,
                &mut arm.row,
                &mut arm.bindings,
                depth + 1,
            )?;
            self.record_variant_arm(&mut state, node, index, arm, live)?;
        }
        self.finish_variant_match(node, node_id, stack, locals, state)
    }
    #[inline(never)]
    fn prepare_variant_arm(
        &mut self,
        node: &ast::Node,
        state: &VariantMatchState<'_>,
        index: usize,
    ) -> Result<VariantArmState, Diagnostic> {
        let arms = &state.arms;
        let (_, entry) = state.entries[index];
        let prefix = &state.prefix;
        let original_locals = &state.original_locals;
        let original_cleanup = &state.original_cleanup;
        let original_projections = &state.original_projections;
        let original_retired = &state.original_retired;
        let input = state.input;
        let union_type = state.union_type;
        let empty_failure = state.empty_failure;
        let borrowed_variant = state.borrowed_variant;
        let (tag, _) = arms.arm(index);
        self.current = entry;
        self.retired = original_retired.clone();
        self.cleanup_owned = original_cleanup.clone();
        self.active_projections = original_projections.clone();
        let mut row = self.blocks[entry.0].parameters.clone();
        let mut bindings = original_locals.clone();
        for (old, new) in prefix.iter().zip(&row) {
            self.aliases.insert(new.id, self.origin(old.id));
            for value in bindings.values_mut().chain(self.cleanup_owned.iter_mut()) {
                if value.id == old.id {
                    *value = *new;
                }
            }
        }
        self.remap_projections(prefix, &row, node.span)?;
        if let Some((kind, rows)) = &state.cpu {
            let authority = self
                .cpu
                .ok_or_else(|| error("K006", "CPU arm lacks source authority", node.span))?;
            let provisional = rows[index]
                .iter()
                .copied()
                .map(|sort| self.value(sort))
                .collect::<Result<Vec<_>, _>>()?;
            self.emit(
                InstructionKind::Cpu(CpuInstruction::OutcomeUnpack {
                    kind: *kind,
                    alternative: *tag,
                    input,
                    outputs: provisional.clone(),
                }),
                node.span,
            )?;
            let captures = self
                .cpu_captures
                .get(&self.origin(input.id))
                .cloned()
                .unwrap_or_default();
            let outputs = if *kind == ast::CpuMatchKind::TaskOutcome && *tag == 0 {
                let ast::ControlType::TaskOutcome(worker) =
                    cpu_control(authority, input.ty, node.span)?
                else {
                    return Err(error(
                        "K006",
                        "completed CPU arm has no exact worker",
                        node.span,
                    ));
                };
                let record = authority.workers().record(worker, node.span)?;
                for (value, relation) in provisional.iter().zip(record.result_loans()) {
                    if let Some(relation) = relation {
                        self.retained.insert(value.id, relation.mode);
                        self.cpu_mark_retirement_kind(
                            *value,
                            CpuRetirementKind::Loan {
                                mode: relation.mode,
                            },
                            node.span,
                        )?;
                        if let Some((_, parent, _)) = captures
                            .iter()
                            .find(|(ordinal, _, _)| *ordinal == relation.input)
                        {
                            self.inherit_view_parent(*value, *parent, node.span)?;
                        }
                    }
                }
                let outputs = rows[index]
                    .iter()
                    .copied()
                    .map(|sort| self.value(sort))
                    .collect::<Result<Vec<_>, _>>()?;
                self.emit(
                    InstructionKind::Cpu(CpuInstruction::CaptureHandoff {
                        outcome: input,
                        captures: captures.iter().map(|(_, value, _)| *value).collect(),
                        provisional_results: provisional,
                        results: outputs.clone(),
                    }),
                    node.span,
                )?;
                for (output, relation) in outputs.iter().zip(record.result_loans()) {
                    if let Some(relation) = relation {
                        self.retained.insert(output.id, relation.mode);
                        self.cpu_mark_retirement_kind(
                            *output,
                            CpuRetirementKind::Loan {
                                mode: relation.mode,
                            },
                            node.span,
                        )?;
                        if let Some((_, parent, _)) = captures
                            .iter()
                            .find(|(ordinal, _, _)| *ordinal == relation.input)
                        {
                            self.inherit_view_parent(*output, *parent, node.span)?;
                        }
                    }
                }
                outputs
            } else {
                if *kind == ast::CpuMatchKind::TaskSpawn && *tag == 0 {
                    self.copy_cpu_captures(provisional[0], input, node.span)?;
                } else if matches!(
                    kind,
                    ast::CpuMatchKind::TaskSpawn | ast::CpuMatchKind::TaskOutcome
                ) {
                    for (_, capture, _) in &captures {
                        self.emit(
                            InstructionKind::Cpu(CpuInstruction::CaptureRelease {
                                input: *capture,
                                conditional: false,
                            }),
                            node.span,
                        )?;
                    }
                }
                provisional
            };
            row.extend(outputs);
            return Ok(VariantArmState { row, bindings });
        }
        if empty_failure && *tag == 1 {
            self.emit(
                InstructionKind::OwnerDrop {
                    owner: input,
                    conditional: false,
                },
                node.span,
            )?;
        } else {
            let payload_type = self
                .type_context
                .affine_variant_payload_type(data_sort(union_type, node.span)?, *tag)
                .map_err(|e| error("K006", e.to_string(), node.span))?;
            let payload = self.value(payload_type)?;
            if borrowed_variant {
                self.emit(
                    InstructionKind::VariantPayloadBorrow {
                        output: payload,
                        input,
                        variant: *tag,
                    },
                    node.span,
                )?;
                if self.is_affine(payload.ty) {
                    self.retained.insert(payload.id, ParameterMode::In);
                    self.inherit_view_parent(payload, input, node.span)?;
                    if !self.is_named(input, &bindings) {
                        self.emit(InstructionKind::ViewAdopt { input }, node.span)?;
                    }
                } else {
                    self.drop_temporary(input, &bindings, node.span)?;
                }
            } else {
                self.emit(
                    InstructionKind::VariantPayload {
                        output: payload,
                        input,
                        variant: *tag,
                    },
                    node.span,
                )?;
            }
            row.push(payload);
        }
        Ok(VariantArmState { row, bindings })
    }
    #[inline(never)]
    fn record_variant_arm(
        &mut self,
        state: &mut VariantMatchState<'_>,
        node: &ast::Node,
        index: usize,
        arm: VariantArmState,
        live: bool,
    ) -> Result<(), Diagnostic> {
        let retired = &mut state.retired;
        let results = &mut state.results;
        let VariantArmState { row, bindings } = arm;
        retired.extend(self.retired.iter().copied());
        if live {
            state
                .exit_children
                .insert(self.current, Self::cpu_match_child(node, index)?);
            results.push((
                self.current,
                row,
                bindings,
                self.cleanup_owned.clone(),
                self.active_projections.clone(),
            ));
        }
        Ok(())
    }
    #[inline(never)]
    fn finish_variant_match(
        &mut self,
        node: &ast::Node,
        node_id: Option<usize>,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        state: VariantMatchState<'_>,
    ) -> Result<bool, Diagnostic> {
        let VariantMatchState {
            original_locals,
            mut results,
            exit_children,
            retired,
            ..
        } = state;
        self.retired = retired;
        if results.is_empty() {
            return Ok(false);
        }
        let visible = results[0].1.len();
        if results.iter().any(|(_, row, _, _, _)| {
            row.iter().map(|v| v.ty).collect::<Vec<_>>()
                != results[0].1.iter().map(|v| v.ty).collect::<Vec<_>>()
        }) {
            return Err(error(
                "K004",
                "variant arm output signatures differ",
                node.span,
            ));
        }
        let hidden: Vec<_> = original_locals
            .iter()
            .filter(|(name, value)| {
                self.is_affine(value.ty)
                    && results.iter().all(|(_, _, bindings, _, _)| {
                        bindings
                            .get(*name)
                            .is_some_and(|v| !self.retired.contains(&v.id))
                    })
                    && results.iter().any(|(_, _, bindings, _, _)| {
                        bindings.get(*name).is_some_and(|v| v.id != value.id)
                    })
            })
            .map(|(name, _)| name.clone())
            .collect();
        for (_, row, bindings, _, projections) in &mut results {
            for name in &hidden {
                row.push(bindings[name]);
            }
            row.extend(projections.iter().map(|(view, _, _)| *view));
        }
        let mut transfers = Vec::new();
        for slot in 0..visible {
            if !self.is_affine(results[0].1[slot].ty)
                || results.iter().all(|(_, row, _, _, _)| {
                    self.origin(row[slot].id) == self.origin(results[0].1[slot].id)
                })
            {
                continue;
            }
            let view_mode = results.iter().find_map(|(_, row, _, _, _)| {
                self.retained.get(&self.origin(row[slot].id)).copied()
            });
            if let Some(mode) = view_mode {
                for (end, row, bindings, _, _) in &mut results {
                    let value = row[slot];
                    // A CPU join may mix a returned view of a local owner with that
                    // owner's own named alias; the alias is re-borrowed with the
                    // same permission so both arms publish the same category.
                    if !self.retained.contains_key(&self.origin(value.id))
                        && (self
                            .borrowed_inputs
                            .iter()
                            .any(|input| self.origin(input.id) == self.origin(value.id))
                            || (self.cpu.is_some()
                                && bindings
                                    .values()
                                    .any(|bound| self.origin(bound.id) == self.origin(value.id))))
                    {
                        self.current = *end;
                        row[slot] = self.borrow_whole_view(value, mode, node.span)?;
                    }
                }
            }
            if results.iter().any(|(_, row, _, _, _)| {
                self.retained.get(&self.origin(row[slot].id)).copied() != view_mode
            }) {
                return Err(error(
                    "RL013",
                    "variant arm result categories or view permissions differ",
                    node.span,
                ));
            }
            let record_transfer = node_id.is_some()
                && view_mode.is_none()
                && !matches!(results[0].1[slot].ty, InterfaceSort::Control(_));
            let mut inputs = Vec::new();
            let mut outputs = Vec::new();
            let mut boundaries = Vec::new();
            if record_transfer {
                self.mapping_budget.charge(
                    results.len(),
                    std::mem::size_of::<JoinTransferSlot>()
                        + results.len().saturating_mul(
                            2 * std::mem::size_of::<Value>() + std::mem::size_of::<usize>(),
                        ),
                    node.span,
                )?;
            }
            for (end, row, _, _, _) in &mut results {
                self.current = *end;
                if record_transfer {
                    inputs.push(row[slot]);
                    boundaries.push(self.blocks[end.0].instructions.len());
                }
                row[slot] = self.move_buffer(row[slot], node.span)?;
                if record_transfer {
                    outputs.push(row[slot]);
                }
            }
            if record_transfer {
                transfers.push(JoinTransferSlot {
                    slot,
                    edge_slot: slot,
                    inputs,
                    outputs,
                    instruction_boundaries: boundaries,
                });
            }
        }
        let join = self.block_id(results[0].1.iter().map(|v| v.ty))?;
        let parameters = self.blocks[join.0].parameters.clone();
        for (end, row, _, _, _) in &results {
            self.current = *end;
            let child = *exit_children.get(end).ok_or_else(|| {
                error(
                    "K001",
                    "canonical match exit lost its actual selected original arm",
                    node.span,
                )
            })?;
            self.terminate_original_child(
                Terminator::Jump(Edge {
                    target: join,
                    arguments: row.clone(),
                }),
                node,
                child,
            )?;
        }
        if let Some(id) = node_id
            && !transfers.is_empty()
        {
            self.source_joins.insert(
                id,
                JoinTransfer {
                    merge: join,
                    predecessors: results.iter().map(|(end, _, _, _, _)| *end).collect(),
                    slots: transfers,
                },
            );
        }
        self.current = join;
        self.cleanup_owned = results[0].3.clone();
        self.active_projections = results[0].4.clone();
        self.remap_projections(&results[0].1, &parameters, node.span)?;
        for (name, value) in locals.iter_mut() {
            if let Some(slot) = results[0]
                .1
                .iter()
                .position(|v| results[0].2.get(name).is_some_and(|local| local.id == v.id))
                && results.iter().all(|(_, row, bindings, _, _)| {
                    bindings
                        .get(name)
                        .is_some_and(|local| row.get(slot).is_some_and(|v| local.id == v.id))
                })
            {
                *value = parameters[slot];
            }
        }
        for (slot, name) in hidden.iter().enumerate() {
            locals.insert(name.clone(), parameters[visible + slot]);
        }
        for value in &mut self.cleanup_owned {
            if let Some(slot) = results[0].1.iter().position(|v| v.id == value.id) {
                *value = parameters[slot];
            }
        }
        for (slot, value) in parameters.iter().enumerate() {
            let origin = self.origin(results[0].1[slot].id);
            if results
                .iter()
                .all(|(_, row, _, _, _)| self.origin(row[slot].id) == origin)
            {
                self.aliases.insert(value.id, origin);
            }
            let mode = self
                .retained
                .get(&self.origin(results[0].1[slot].id))
                .copied();
            if results.iter().any(|(_, row, _, _, _)| {
                self.retained.get(&self.origin(row[slot].id)).copied() != mode
            }) {
                return Err(error(
                    "RL013",
                    "joined view permissions or categories differ",
                    node.span,
                ));
            }
            if let Some(mode) = mode {
                self.retained.insert(value.id, mode);
                self.copy_view_parents(*value, results[0].1[slot], node.span)?;
            }
        }
        *stack = parameters[..visible].to_vec();
        Ok(true)
    }
    #[inline(never)]
    fn lower_if(
        &mut self,
        node: &ast::Node,
        node_id: Option<usize>,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        depth: usize,
    ) -> Result<bool, Diagnostic> {
        let NodeKind::If {
            then_body,
            else_body,
        } = &node.kind
        else {
            unreachable!("if lowering dispatch")
        };
        let (mut a, mut b) = self.prepare_if(node, stack, locals)?;
        self.charge_retired(self.retired.len(), node.span)?;
        let entering_retired = self.retired.clone();
        self.enter_if_arm(node, &a)?;
        a.live = self.lower_original_child(
            node,
            CpuAstChild::Then,
            then_body,
            &mut a.stack,
            &mut a.locals,
            depth + 1,
        )?;
        self.leave_if_arm(&mut a);
        self.charge_retired(self.retired.len(), node.span)?;
        let then_retired = self.retired.clone();
        self.charge_retired(then_retired.len(), node.span)?;
        a.retired = then_retired.clone();
        self.retired = entering_retired;
        self.enter_if_arm(node, &b)?;
        b.live = self.lower_original_child(
            node,
            CpuAstChild::Else,
            else_body,
            &mut b.stack,
            &mut b.locals,
            depth + 1,
        )?;
        self.leave_if_arm(&mut b);
        self.charge_retired(then_retired.len(), node.span)?;
        self.charge_retired(self.retired.len(), node.span)?;
        b.retired = self.retired.clone();
        match (a.live, b.live) {
            (true, true) => self.retired.extend(then_retired),
            (true, false) => self.retired = then_retired,
            _ => {}
        }
        self.finish_if(node, node_id, stack, locals, [a, b])
    }
    #[inline(never)]
    fn charge_retired(&mut self, len: usize, span: Span) -> Result<(), Diagnostic> {
        self.mapping_budget
            .charge(len, len.saturating_mul(32), span)
    }
    /// Arm setup is kept out of the recursive `lower_if` frame.
    #[inline(never)]
    fn enter_if_arm(&mut self, node: &ast::Node, arm: &BranchArm) -> Result<(), Diagnostic> {
        self.current = arm.end;
        self.mapping_budget.charge(
            arm.cleanup.len(),
            arm.cleanup
                .len()
                .saturating_mul(std::mem::size_of::<Value>()),
            node.span,
        )?;
        self.cleanup_owned = arm.cleanup.clone();
        self.mapping_budget.charge(
            arm.projections.len(),
            arm.projections
                .len()
                .saturating_mul(std::mem::size_of::<(Value, u32, Value)>()),
            node.span,
        )?;
        self.active_projections = arm.projections.clone();
        Ok(())
    }
    #[inline(never)]
    fn leave_if_arm(&mut self, arm: &mut BranchArm) {
        arm.projections = std::mem::take(&mut self.active_projections);
        arm.cleanup = std::mem::take(&mut self.cleanup_owned);
        arm.end = self.current;
    }
    #[inline(never)]
    fn prepare_if(
        &mut self,
        node: &ast::Node,
        stack: &mut Vec<Value>,
        locals: &BTreeMap<String, Value>,
    ) -> Result<(Box<BranchArm>, Box<BranchArm>), Diagnostic> {
        self.mapping_budget.charge(
            locals
                .len()
                .saturating_mul(stack.len().saturating_add(locals.len()))
                .saturating_mul(8),
            locals
                .keys()
                .map(|name| name.len().saturating_add(64))
                .sum::<usize>()
                .saturating_mul(6)
                .saturating_add(
                    stack
                        .len()
                        .saturating_mul(std::mem::size_of::<Value>())
                        .saturating_mul(6),
                ),
            node.span,
        )?;
        let condition = Self::pop(stack, node.span)?;
        let before = stack.clone();
        let entry_values = before.clone();
        let (arguments, slots) = self.compact_interface(&before, node.span)?;
        let then_id = self.block_id(arguments.iter().map(|v| v.ty))?;
        let else_id = self.block_id(arguments.iter().map(|v| v.ty))?;
        self.aliases_for_edge(then_id, &arguments)?;
        self.aliases_for_edge(else_id, &arguments)?;
        self.terminate(Terminator::Branch {
            condition,
            then_edge: Edge {
                target: then_id,
                arguments: arguments.clone(),
            },
            else_edge: Edge {
                target: else_id,
                arguments,
            },
        })?;
        self.mapping_budget
            .charge(2, 4 * std::mem::size_of::<BranchArm>(), node.span)?;
        self.mapping_budget.charge(
            self.active_projections
                .len()
                .saturating_mul(entry_values.len())
                .saturating_mul(4),
            self.active_projections
                .len()
                .saturating_mul(std::mem::size_of::<(Value, u32, Value)>())
                .saturating_mul(2),
            node.span,
        )?;
        self.mapping_budget.charge(
            self.cleanup_owned
                .len()
                .saturating_mul(entry_values.len().saturating_add(1))
                .saturating_mul(2),
            self.cleanup_owned
                .len()
                .saturating_mul(std::mem::size_of::<Value>())
                .saturating_mul(2),
            node.span,
        )?;
        let prepare = |id: BlockId| {
            let values: Vec<_> = slots
                .iter()
                .map(|slot| self.blocks[id.0].parameters[*slot])
                .collect();
            let mut bindings = locals.clone();
            for value in bindings.values_mut() {
                if let Some(index) = entry_values.iter().position(|old| old.id == value.id) {
                    *value = values[index];
                }
            }
            let mut projections = self.active_projections.clone();
            let mut cleanup = self.cleanup_owned.clone();
            for value in &mut cleanup {
                if let Some(index) = entry_values.iter().position(|old| old.id == value.id) {
                    *value = values[index];
                }
            }
            for (view, _, parent) in &mut projections {
                for value in [view, parent] {
                    if let Some(index) = entry_values.iter().position(|old| old.id == value.id) {
                        *value = values[index];
                    }
                }
            }
            Box::new(BranchArm {
                retired: BTreeSet::new(),
                live: false,
                end: id,
                stack: values,
                initial: bindings.clone(),
                locals: bindings,
                projections,
                cleanup,
            })
        };
        Ok((prepare(then_id), prepare(else_id)))
    }
    #[inline(never)]
    fn finish_if(
        &mut self,
        node: &ast::Node,
        node_id: Option<usize>,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        arms: [Box<BranchArm>; 2],
    ) -> Result<bool, Diagnostic> {
        let [a, b] = arms;
        let [
            BranchArm {
                retired: a_retired,
                live: a_live,
                end: then_end,
                stack: mut a,
                locals: a_locals,
                initial: a_initial,
                projections: a_projections,
                cleanup: a_cleanup,
            },
            BranchArm {
                retired: b_retired,
                live: b_live,
                end: else_end,
                stack: mut b,
                locals: b_locals,
                initial: b_initial,
                projections: b_projections,
                cleanup: b_cleanup,
            },
        ] = [*a, *b];
        let visible = if a_live { a.len() } else { b.len() };
        self.mapping_budget.charge(
            locals.len().saturating_mul(a.len().saturating_add(b.len())),
            locals
                .keys()
                .map(|name| name.len().saturating_add(32))
                .sum(),
            node.span,
        )?;
        let keys: Vec<_> = locals
            .iter()
            .filter(|(name, value)| {
                self.is_affine(value.ty)
                    // A changed incoming name is carried only while it remains
                    // live in every continuing predecessor. A branch-local name
                    // can consume that owner and return a distinct stack result.
                    && (!a_live || a_locals.get(*name).is_some_and(|v| !a_retired.contains(&v.id)))
                    && (!b_live || b_locals.get(*name).is_some_and(|v| !b_retired.contains(&v.id)))
                    && ((a_live
                        && a_locals.get(*name).is_some_and(|v| {
                            a_initial.get(*name).is_some_and(|old| old.id != v.id)
                        }))
                        || (b_live
                            && b_locals.get(*name).is_some_and(|v| {
                                b_initial.get(*name).is_some_and(|old| old.id != v.id)
                            })))
            })
            .map(|(name, _)| name.clone())
            .collect();
        self.mapping_budget
            .charge(0, keys.iter().map(|name| name.len() + 64).sum(), node.span)?;
        for name in &keys {
            if a_live {
                a.push(a_locals[name]);
            }
            if b_live {
                b.push(b_locals[name]);
            }
        }
        // A read consumes the source reference, while its lexical view stays
        // live until FieldProjectEnd. Transport that view through the join
        // even when neither arm leaves it on the visible operand stack.
        self.mapping_budget.charge(
            a_projections.len().saturating_add(b_projections.len()),
            a_projections
                .len()
                .saturating_add(b_projections.len())
                .saturating_mul(std::mem::size_of::<Value>()),
            node.span,
        )?;
        if a_live {
            a.extend(a_projections.iter().map(|(view, _, _)| *view));
        }
        if b_live {
            b.extend(b_projections.iter().map(|(view, _, _)| *view));
        }
        // Follow each named binding's actual outgoing SSA value. Incoming slot
        // positions are not stable across consumption or stack permutations.
        let carried_locals: Vec<_> = locals
            .keys()
            .filter_map(|name| {
                let a_slot = a_locals
                    .get(name)
                    .and_then(|value| a.iter().position(|v| v.id == value.id));
                let b_slot = b_locals
                    .get(name)
                    .and_then(|value| b.iter().position(|v| v.id == value.id));
                let slot = match (a_live, b_live) {
                    (true, true) if a_slot == b_slot => a_slot,
                    (true, false) => a_slot,
                    (false, true) => b_slot,
                    _ => None,
                }?;
                Some((name.clone(), slot))
            })
            .collect();
        self.mapping_budget.charge(
            a.len().saturating_add(b.len()),
            a.len()
                .max(b.len())
                .saturating_mul(std::mem::size_of::<Value>()),
            node.span,
        )?;
        let projected_from = if a_live { a.clone() } else { b.clone() };
        let projections = if a_live { a_projections } else { b_projections };
        let cleanup = if a_live { a_cleanup } else { b_cleanup };
        let live = self.merge_if(
            node,
            [(a_live, then_end, a), (b_live, else_end, b)],
            stack,
            node.span,
            node_id,
            visible,
        )?;
        if live {
            self.active_projections = projections;
            self.cleanup_owned = cleanup;
            self.mapping_budget.charge(
                self.cleanup_owned
                    .len()
                    .saturating_mul(projected_from.len()),
                0,
                node.span,
            )?;
            for value in &mut self.cleanup_owned {
                if let Some(index) = projected_from.iter().position(|old| old.id == value.id) {
                    *value = stack[index];
                }
            }
            self.cleanup_owned
                .retain(|value| !self.retired.contains(&value.id));
            self.remap_projections(&projected_from, stack, node.span)?;
            for (name, index) in carried_locals {
                locals.insert(name, stack[index]);
            }
            let values = stack.split_off(visible);
            for (name, value) in keys.into_iter().zip(values) {
                let previous = locals[&name];
                locals.insert(name.clone(), value);
                self.names.entry(value.id).or_default().push(name);
                for owned in &mut self.cleanup_owned {
                    if owned.id == previous.id {
                        *owned = value;
                    }
                }
            }
        }
        Ok(live)
    }
    // Join construction runs only after child traversal has returned.
    #[inline(never)]
    fn merge_if(
        &mut self,
        owner: &ast::Node,
        arms: [(bool, BlockId, Vec<Value>); 2],
        stack: &mut Vec<Value>,
        span: Span,
        node_id: Option<usize>,
        visible_slots: usize,
    ) -> Result<bool, Diagnostic> {
        let [(a_live, then_end, mut a), (b_live, else_end, mut b)] = arms;
        if !a_live && !b_live {
            return Ok(false);
        }
        if a_live
            && b_live
            && a.iter().map(|v| v.ty).collect::<Vec<_>>()
                != b.iter().map(|v| v.ty).collect::<Vec<_>>()
        {
            return Err(error("K004", "lowering branch signature mismatch", span));
        }
        let mut join_slots = Vec::new();
        if a_live && b_live {
            // A distinct owning result consumes either predecessor's value.
            // Keep its phi place separate from surviving named input bindings.
            for (slot, (left, right)) in a.iter_mut().zip(&mut b).enumerate().take(visible_slots) {
                if self.is_affine(left.ty) && self.origin(left.id) != self.origin(right.id) {
                    let left_view = self.retained.get(&self.origin(left.id)).copied();
                    let right_view = self.retained.get(&self.origin(right.id)).copied();
                    // An interface reference may supply its annotated whole-object
                    // result on one edge while the other already holds a control.
                    // Materialize that edge; resource verification still compares
                    // the actual root, path, permission and parent provenance.
                    match (left_view, right_view) {
                        (None, Some(mode))
                            if self
                                .borrowed_inputs
                                .iter()
                                .any(|input| self.origin(input.id) == self.origin(left.id)) =>
                        {
                            self.current = then_end;
                            *left = self.borrow_whole_view(*left, mode, span)?;
                        }
                        (Some(mode), None)
                            if self
                                .borrowed_inputs
                                .iter()
                                .any(|input| self.origin(input.id) == self.origin(right.id)) =>
                        {
                            self.current = else_end;
                            *right = self.borrow_whole_view(*right, mode, span)?;
                        }
                        _ => {}
                    }
                    let left_view = self.retained.get(&self.origin(left.id)).copied();
                    let right_view = self.retained.get(&self.origin(right.id)).copied();
                    if left_view != right_view {
                        return Err(error(
                            "RL013",
                            "branch result categories or view permissions differ",
                            span,
                        ));
                    }
                    let inputs = [*left, *right];
                    let instruction_boundaries = [
                        self.blocks[then_end.0].instructions.len(),
                        self.blocks[else_end.0].instructions.len(),
                    ];
                    self.current = then_end;
                    *left = self.move_buffer(*left, span)?;
                    self.current = else_end;
                    *right = self.move_buffer(*right, span)?;
                    if node_id.is_some() && left_view.is_none() {
                        self.mapping_budget.charge(
                            1,
                            std::mem::size_of::<JoinTransferSlot>()
                                + 3 * std::mem::size_of::<usize>(),
                            span,
                        )?;
                        join_slots.push(JoinTransferSlot {
                            slot,
                            edge_slot: slot,
                            inputs: inputs.to_vec(),
                            outputs: vec![*left, *right],
                            instruction_boundaries: instruction_boundaries.to_vec(),
                        });
                    }
                }
            }
        }
        // Physical phi inputs transport one affine owner; logical source slots
        // may retain several deferred references to that same binding.
        self.mapping_budget.charge(
            a.len().saturating_add(b.len()).saturating_mul(4),
            a.len().max(b.len()).saturating_mul(128),
            span,
        )?;
        let count = if a_live { a.len() } else { b.len() };
        let mut pairs = BTreeMap::new();
        let mut slots = Vec::new();
        let mut first = Vec::new();
        for slot in 0..count {
            let value = if a_live { a[slot] } else { b[slot] };
            let key = (a_live.then(|| a[slot].id), b_live.then(|| b[slot].id));
            let existing = self
                .is_affine(value.ty)
                .then(|| pairs.get(&key).copied())
                .flatten();
            let physical = existing.unwrap_or_else(|| {
                let physical = first.len();
                first.push(slot);
                pairs.insert(key, physical);
                physical
            });
            slots.push(physical);
        }
        if a_live {
            a = first.iter().map(|slot| a[*slot]).collect();
        }
        if b_live {
            b = first.iter().map(|slot| b[*slot]).collect();
        }
        for slot in &mut join_slots {
            slot.edge_slot = slots[slot.slot];
        }
        let live = if a_live { &a } else { &b };
        let merge = self.block_id(live.iter().map(|v| v.ty))?;
        if let Some(node_id) = node_id
            && !join_slots.is_empty()
        {
            self.mapping_budget.charge(1, 288, span)?;
            self.source_joins.insert(
                node_id,
                JoinTransfer {
                    merge,
                    predecessors: vec![then_end, else_end],
                    slots: join_slots,
                },
            );
        }
        if a_live && b_live {
            for (slot, (left, right)) in a.iter().zip(&b).enumerate() {
                let parameter = self.blocks[merge.0].parameters[slot];
                if self.is_affine(parameter.ty) && self.origin(left.id) == self.origin(right.id) {
                    self.aliases.insert(parameter.id, self.origin(left.id));
                    self.cpu_copy_retirement(parameter, *left, span)?;
                }
                let left_view = self.retained.get(&self.origin(left.id)).copied();
                let right_view = self.retained.get(&self.origin(right.id)).copied();
                if left_view != right_view {
                    return Err(error(
                        "RL013",
                        "joined view permissions or categories differ",
                        span,
                    ));
                }
                if let Some(mode) = left_view {
                    self.retained.insert(parameter.id, mode);
                    if self.cpu.is_some() {
                        let kind = if matches!(parameter.ty, InterfaceSort::Control(_)) {
                            CpuRetirementKind::Control { mode: Some(mode) }
                        } else {
                            CpuRetirementKind::Loan { mode }
                        };
                        self.cpu_mark_retirement_kind(parameter, kind, span)?;
                    }
                    self.copy_view_parents(parameter, *left, span)?;
                }
            }
        } else {
            self.aliases_for_edge(merge, live)?;
        }
        if a_live {
            self.current = then_end;
            self.terminate_if_arm_exit(
                Terminator::Jump(Edge {
                    target: merge,
                    arguments: a,
                }),
                owner,
                0,
            )?;
        }
        if b_live {
            self.current = else_end;
            self.terminate_if_arm_exit(
                Terminator::Jump(Edge {
                    target: merge,
                    arguments: b,
                }),
                owner,
                1,
            )?;
        }
        self.current = merge;
        *stack = slots
            .iter()
            .map(|slot| self.blocks[merge.0].parameters[*slot])
            .collect();
        Ok(true)
    }
    #[inline(never)]
    fn lower_while(
        &mut self,
        node: &ast::Node,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        depth: usize,
    ) -> Result<bool, Diagnostic> {
        let NodeKind::While { condition, body } = &node.kind else {
            unreachable!("while lowering dispatch")
        };
        let mut header = self.prepare_loop(node, stack, locals)?;
        if !self.lower_original_child(
            node,
            CpuAstChild::Condition,
            condition,
            &mut header.carried,
            &mut header.condition_locals,
            depth + 1,
        )? {
            return Ok(false);
        }
        let mut state = self.prepare_loop_body(node, &mut header)?;
        drop(header);
        let live = self.lower_original_child(
            node,
            CpuAstChild::LoopBody,
            body,
            &mut state.after,
            &mut state.body_locals,
            depth + 1,
        )?;
        self.finish_loop(node, stack, locals, &mut state, live)
    }
    #[inline(never)]
    fn prepare_loop(
        &mut self,
        node: &ast::Node,
        stack: &[Value],
        locals: &BTreeMap<String, Value>,
    ) -> Result<Box<LoopHeader>, Diagnostic> {
        let NodeKind::While { condition, body } = &node.kind else {
            unreachable!("while lowering dispatch")
        };
        self.mapping_budget.charge(
            2,
            2 * std::mem::size_of::<std::slice::Iter<'_, ast::Node>>(),
            node.span,
        )?;
        let mut todo = vec![condition.iter(), body.iter()];
        let mut partial = false;
        while let Some(nodes) = todo.last_mut() {
            let Some(node) = nodes.next() else {
                todo.pop();
                continue;
            };
            self.mapping_budget.charge(1, 0, node.span)?;
            match &node.kind {
                NodeKind::Cpu(ast::CpuOperation::Scope { body, .. }) => todo.push(body.iter()),
                NodeKind::Cpu(ast::CpuOperation::Match { arms, .. }) => {
                    self.mapping_budget.charge(
                        arms.len(),
                        arms.len().saturating_mul(32),
                        node.span,
                    )?;
                    for body in arms.iter().rev() {
                        todo.push(body.iter());
                    }
                }
                NodeKind::SharedMatch {
                    success_body,
                    failure_body,
                    ..
                } => {
                    self.mapping_budget.charge(2, 64, node.span)?;
                    todo.push(failure_body.iter());
                    todo.push(success_body.iter());
                }
                NodeKind::VariantMatch { arms, .. } => {
                    self.mapping_budget
                        .charge(arms.len(), arms.len() * 32, node.span)?;
                    for (_, body) in arms.iter().rev() {
                        todo.push(body.iter());
                    }
                }
                NodeKind::FieldAction { .. } => {
                    partial = true;
                    break;
                }
                NodeKind::If {
                    then_body,
                    else_body,
                } => {
                    self.mapping_budget.charge(
                        2,
                        2 * std::mem::size_of::<std::slice::Iter<'_, ast::Node>>(),
                        node.span,
                    )?;
                    todo.push(then_body.iter());
                    todo.push(else_body.iter());
                }
                NodeKind::While { condition, body } => {
                    self.mapping_budget.charge(
                        2,
                        2 * std::mem::size_of::<std::slice::Iter<'_, ast::Node>>(),
                        node.span,
                    )?;
                    todo.push(condition.iter());
                    todo.push(body.iter());
                }
                NodeKind::FieldWith { body, .. } | NodeKind::OctetWith { body, .. } => {
                    self.mapping_budget.charge(
                        1,
                        std::mem::size_of::<std::slice::Iter<'_, ast::Node>>(),
                        node.span,
                    )?;
                    todo.push(body.iter());
                }
                _ => {}
            }
        }
        self.mapping_budget.charge(
            locals
                .len()
                .saturating_add(self.cleanup_owned.len())
                .saturating_mul(stack.len().saturating_add(locals.len()))
                .saturating_mul(8),
            locals
                .keys()
                .map(|name| name.len().saturating_add(64))
                .sum::<usize>()
                .saturating_mul(4)
                .saturating_add(
                    self.cleanup_owned
                        .len()
                        .saturating_mul(std::mem::size_of::<Value>()),
                ),
            node.span,
        )?;
        let keys: Vec<_> = if partial {
            locals
                .iter()
                .filter(|(_, value)| {
                    self.is_affine(value.ty)
                        && !self.retired.contains(&value.id)
                        && !stack.iter().any(|v| v.id == value.id)
                })
                .map(|(name, _)| name.clone())
                .collect()
        } else {
            vec![]
        };
        self.mapping_budget
            .charge(0, keys.iter().map(|name| name.len() + 96).sum(), node.span)?;
        let visible = stack.len();
        let mut entering = stack.to_vec();
        entering.extend(keys.iter().map(|name| locals[name]));
        let (mut arguments, header_slots) = self.compact_interface(&entering, node.span)?;
        for value in &mut arguments {
            if self.is_affine(value.ty)
                && matches!(
                    crate::check::data_definition_of(self.type_context, value.ty),
                    Ok(crate::type_context::TypeDefinition::TaggedUnion { .. })
                )
            {
                *value = self.move_buffer(*value, node.span)?;
            }
        }
        let header = self.block_id(arguments.iter().map(|value| value.ty))?;
        self.aliases_for_edge(header, &arguments)?;
        self.terminate(Terminator::Jump(Edge {
            target: header,
            arguments,
        }))?;
        self.current = header;
        let parameters: Vec<_> = header_slots
            .iter()
            .map(|slot| self.blocks[header.0].parameters[*slot])
            .collect();
        self.remap_projections(&entering, &parameters, node.span)?;
        let mut condition_locals = locals.clone();
        for value in condition_locals.values_mut() {
            if self.is_affine(value.ty)
                && let Some(index) = entering.iter().position(|old| old.id == value.id)
            {
                *value = parameters[index];
            }
        }
        for owned in &mut self.cleanup_owned {
            if let Some(index) = entering.iter().position(|value| value.id == owned.id) {
                *owned = parameters[index];
            }
        }
        let carried = parameters[..visible].to_vec();
        if self.cpu.is_some() {
            self.set_cpu_node_state(&carried, &condition_locals, node.span)?;
            self.emit(InstructionKind::Cpu(CpuInstruction::FuelOnly), node.span)?;
        }
        self.mapping_budget
            .charge(1, 2 * std::mem::size_of::<LoopHeader>(), node.span)?;
        Ok(Box::new(LoopHeader {
            keys,
            visible,
            header,
            header_slots,
            parameters,
            condition_locals,
            carried,
        }))
    }
    #[inline(never)]
    fn prepare_loop_body(
        &mut self,
        node: &ast::Node,
        header_state: &mut LoopHeader,
    ) -> Result<Box<LoopBody>, Diagnostic> {
        let keys = std::mem::take(&mut header_state.keys);
        let visible = header_state.visible;
        let header = header_state.header;
        let header_slots = std::mem::take(&mut header_state.header_slots);
        let parameters = std::mem::take(&mut header_state.parameters);
        let condition_locals = std::mem::take(&mut header_state.condition_locals);
        let mut carried = std::mem::take(&mut header_state.carried);
        let test = Self::pop(&mut carried, node.span)?;
        let visible_after = carried.len();
        self.mapping_budget.charge(
            condition_locals
                .len()
                .saturating_add(self.cleanup_owned.len())
                .saturating_mul(visible_after.saturating_add(keys.len()))
                .saturating_mul(4),
            0,
            node.span,
        )?;
        carried.extend(keys.iter().map(|name| condition_locals[name]));
        let (arguments, condition_slots) = self.compact_interface(&carried, node.span)?;
        let body_id = self.block_id(arguments.iter().map(|value| value.ty))?;
        let exit = self.block_id(arguments.iter().map(|value| value.ty))?;
        self.aliases_for_edge(body_id, &arguments)?;
        self.aliases_for_edge(exit, &arguments)?;
        let condition_values = carried.clone();
        let condition_cleanup = self.cleanup_owned.clone();
        self.mapping_budget.charge(
            self.retired.len(),
            self.retired.len().saturating_mul(32),
            node.span,
        )?;
        let condition_retired = self.retired.clone();
        self.mapping_budget.charge(
            self.active_projections.len(),
            self.active_projections
                .len()
                .saturating_mul(std::mem::size_of::<(Value, u32, Value)>()),
            node.span,
        )?;
        let condition_projections = self.active_projections.clone();
        self.terminate(Terminator::Branch {
            condition: test,
            then_edge: Edge {
                target: body_id,
                arguments: arguments.clone(),
            },
            else_edge: Edge {
                target: exit,
                arguments,
            },
        })?;
        self.current = body_id;
        let body_parameters: Vec<_> = condition_slots
            .iter()
            .map(|slot| self.blocks[body_id.0].parameters[*slot])
            .collect();
        self.remap_projections(&condition_values, &body_parameters, node.span)?;
        for owned in &mut self.cleanup_owned {
            if let Some(index) = condition_values
                .iter()
                .position(|value| value.id == owned.id)
            {
                *owned = body_parameters[index];
            }
        }
        let mut body_locals = condition_locals.clone();
        for value in body_locals.values_mut() {
            if self.is_affine(value.ty)
                && let Some(index) = condition_values.iter().position(|old| old.id == value.id)
            {
                *value = body_parameters[index];
            }
        }
        let after = body_parameters[..visible_after].to_vec();
        self.mapping_budget.charge(
            1,
            2 * std::mem::size_of::<LoopBody>() + 2 * std::mem::size_of::<LoopHeader>(),
            node.span,
        )?;
        Ok(Box::new(LoopBody {
            header: Box::new(LoopHeader {
                keys,
                visible,
                header,
                header_slots,
                parameters,
                condition_locals,
                carried,
            }),
            condition_values,
            condition_cleanup,
            condition_retired,
            condition_projections,
            condition_slots,
            body_locals,
            after,
            exit,
            visible_after,
        }))
    }
    #[inline(never)]
    fn finish_loop(
        &mut self,
        node: &ast::Node,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        state: &mut LoopBody,
        body_live: bool,
    ) -> Result<bool, Diagnostic> {
        let condition_values = std::mem::take(&mut state.condition_values);
        let condition_cleanup = std::mem::take(&mut state.condition_cleanup);
        let condition_retired = std::mem::take(&mut state.condition_retired);
        let condition_projections = std::mem::take(&mut state.condition_projections);
        let condition_slots = std::mem::take(&mut state.condition_slots);
        let body_locals = std::mem::take(&mut state.body_locals);
        let mut after = std::mem::take(&mut state.after);
        let exit = state.exit;
        let visible_after = state.visible_after;
        let keys = std::mem::take(&mut state.header.keys);
        let visible = state.header.visible;
        let header = state.header.header;
        let header_slots = std::mem::take(&mut state.header.header_slots);
        let parameters = std::mem::take(&mut state.header.parameters);
        let condition_locals = std::mem::take(&mut state.header.condition_locals);
        if body_live {
            after.extend(keys.iter().map(|name| body_locals[name]));
            if after.len() != header_slots.len() {
                return Err(error(
                    "K004",
                    "loop returning logical interface differs",
                    node.span,
                ));
            }
            self.mapping_budget.charge(
                after.len(),
                self.blocks[header.0]
                    .parameters
                    .len()
                    .saturating_mul(std::mem::size_of::<Option<Value>>()),
                node.span,
            )?;
            let mut arguments = vec![None; self.blocks[header.0].parameters.len()];
            for (value, slot) in after.into_iter().zip(&header_slots) {
                if arguments[*slot].is_some_and(|previous: Value| previous.id != value.id) {
                    return Err(error(
                        "K004",
                        "returning references no longer share their authenticated owner",
                        node.span,
                    ));
                }
                arguments[*slot] = Some(value);
            }
            let mut arguments = arguments
                .into_iter()
                .map(|value| value.expect("complete header interface"))
                .collect::<Vec<_>>();
            for value in &mut arguments {
                if self.is_affine(value.ty)
                    && matches!(
                        crate::check::data_definition_of(self.type_context, value.ty),
                        Ok(crate::type_context::TypeDefinition::TaggedUnion { .. })
                    )
                {
                    *value = self.move_buffer(*value, node.span)?;
                }
            }
            if self.cpu.is_some() {
                self.set_cpu_node_state(&arguments, &body_locals, node.span)?;
                self.emit(InstructionKind::Cpu(CpuInstruction::FuelOnly), node.span)?;
            }
            self.terminate_original_child(
                Terminator::Jump(Edge {
                    target: header,
                    arguments,
                }),
                node,
                CpuAstChild::LoopBody,
            )?;
        }
        self.current = exit;
        self.cleanup_owned = condition_cleanup;
        self.retired = condition_retired;
        self.active_projections = condition_projections;
        let outputs: Vec<_> = condition_slots
            .iter()
            .map(|slot| self.blocks[exit.0].parameters[*slot])
            .collect();
        self.remap_projections(&condition_values, &outputs, node.span)?;
        *stack = outputs[..visible_after].to_vec();
        for (name, value) in locals.iter_mut() {
            if let Some(index) = condition_values.iter().position(|old| {
                condition_locals
                    .get(name)
                    .is_some_and(|v| v.id == old.id && self.is_affine(v.ty))
            }) {
                let previous = *value;
                *value = outputs[index];
                for owned in &mut self.cleanup_owned {
                    if owned.id == previous.id
                        || parameters.get(index).is_some_and(|p| p.id == owned.id)
                        || condition_values[index].id == owned.id
                    {
                        *owned = *value;
                    }
                }
            }
        }
        for (index, name) in keys.iter().enumerate() {
            let previous = locals[name];
            let value = outputs[visible_after + index];
            locals.insert(name.clone(), value);
            self.names.entry(value.id).or_default().push(name.clone());
            for owned in &mut self.cleanup_owned {
                if owned.id == previous.id
                    || parameters
                        .get(visible + index)
                        .is_some_and(|old| old.id == owned.id)
                {
                    *owned = value;
                }
            }
        }
        Ok(true)
    }
    // Large instruction temporaries must never remain on recursive control frames.
    #[inline(never)]
    fn lower_leaf(
        &mut self,
        node: &ast::Node,
        node_id: Option<usize>,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        declared_owned: &mut Vec<Value>,
    ) -> Result<bool, Diagnostic> {
        match &node.kind {
            NodeKind::Cpu(operation) => {
                return self.lower_cpu_leaf(operation, stack, locals, node.span);
            }
            NodeKind::SharedOperation {
                operation,
                family,
                payload,
            } => {
                let (input_type, output_type) = crate::check::shared_operation_types(
                    self.type_context,
                    *operation,
                    *family,
                    *payload,
                    node.span,
                )?;
                let mut input = if let Some(expected) = input_type {
                    let input = Self::pop(stack, node.span)?;
                    if input.ty != InterfaceSort::Data(expected) {
                        return Err(error(
                            "K006",
                            "shared operation input type mismatch",
                            node.span,
                        ));
                    }
                    Some(input)
                } else {
                    None
                };
                if matches!(
                    operation,
                    ast::SharedOperation::New | ast::SharedOperation::Drop
                ) && let Some(value) = input.as_mut()
                    && self.is_affine(value.ty)
                {
                    *value = self.move_buffer(*value, node.span)?;
                }
                let output = output_type.map(|ty| self.value(ty)).transpose()?;
                let kind = match operation {
                    ast::SharedOperation::New => InstructionKind::SharedNew {
                        output: output.unwrap(),
                        input: input.unwrap(),
                    },
                    ast::SharedOperation::Retain
                        if matches!(
                            family,
                            crate::type_context::SharedHandleFamily::LocalWeak
                                | crate::type_context::SharedHandleFamily::AtomicWeak
                        ) =>
                    {
                        InstructionKind::WeakRetain {
                            output: output.unwrap(),
                            input: input.unwrap(),
                        }
                    }
                    ast::SharedOperation::Retain => InstructionKind::SharedRetain {
                        output: output.unwrap(),
                        input: input.unwrap(),
                    },
                    ast::SharedOperation::Downgrade => InstructionKind::SharedDowngrade {
                        output: output.unwrap(),
                        input: input.unwrap(),
                    },
                    ast::SharedOperation::Empty => InstructionKind::WeakEmpty {
                        output: output.unwrap(),
                    },
                    ast::SharedOperation::Drop => InstructionKind::SharedDrop {
                        input: input.unwrap(),
                    },
                    ast::SharedOperation::Payload => {
                        let input = input.unwrap();
                        let output = output.unwrap();
                        if self.is_affine(output.ty) {
                            if !self.is_named(input, locals)
                                && !self.retained.contains_key(&self.origin(input.id))
                            {
                                return Err(error(
                                    "RL010",
                                    "payload view requires a named strong owner or live view",
                                    node.span,
                                ));
                            }
                            self.retained.insert(output.id, ParameterMode::In);
                            self.inherit_view_parent(output, input, node.span)?;
                        }
                        InstructionKind::SharedPayloadBorrow { output, input }
                    }
                };
                self.emit(kind, node.span)?;
                if !matches!(
                    operation,
                    ast::SharedOperation::New | ast::SharedOperation::Drop
                ) && let Some(input) = input
                {
                    if *operation != ast::SharedOperation::Payload
                        || !output.is_some_and(|value| self.is_affine(value.ty))
                    {
                        self.drop_temporary(input, locals, node.span)?;
                    } else if !self.is_named(input, locals)
                        && self.retained.contains_key(&self.origin(input.id))
                    {
                        self.emit(InstructionKind::ViewAdopt { input }, node.span)?;
                    }
                }
                if let Some(output) = output {
                    stack.push(output);
                }
            }
            NodeKind::SharedMatch { .. } => {
                unreachable!("shared control lowers through match helper")
            }
            NodeKind::FieldBorrow {
                record_type,
                field,
                mode,
            } => {
                let input = Self::pop(stack, node.span)?;
                if input.ty != InterfaceSort::Data(*record_type) {
                    return Err(error(
                        "RL005",
                        "field.borrow receiver nominal type mismatch",
                        node.span,
                    ));
                }
                if !self.is_named(input, locals)
                    && !self.retained.contains_key(&self.origin(input.id))
                {
                    return Err(error(
                        "RL010",
                        "field.borrow requires a named owner or a live view",
                        node.span,
                    ));
                }
                let ty = record_field_type(self.type_context, *record_type, *field).ok_or_else(
                    || error("RL005", "field.borrow field index is invalid", node.span),
                )?;
                let output = self.value(ty)?;
                self.emit(
                    InstructionKind::ViewBorrow {
                        output,
                        input,
                        path: vec![*field],
                        mode: *mode,
                    },
                    node.span,
                )?;
                self.retained.insert(output.id, *mode);
                self.inherit_view_parent(output, input, node.span)?;
                if !self.is_named(input, locals)
                    && self.retained.contains_key(&self.origin(input.id))
                {
                    self.emit(InstructionKind::ViewAdopt { input }, node.span)?;
                }
                stack.push(output);
            }
            NodeKind::VariantMatch { .. } => {
                return Err(error(
                    "K001",
                    "variant control reached leaf lowering",
                    node.span,
                ));
            }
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
                let input = Self::pop(stack, node.span)?;
                let payload = self
                    .type_context
                    .affine_variant_payload_type(*union_type, *variant)
                    .map_err(|e| error("K006", e.to_string(), node.span))?;
                let output = self.value(if matches!(node.kind, NodeKind::VariantNew { .. }) {
                    *union_type
                } else if matches!(node.kind, NodeKind::VariantTest { .. }) {
                    Type::Bool
                } else {
                    payload
                })?;
                let kind = match node.kind {
                    NodeKind::VariantNew { .. } => InstructionKind::VariantConstruct {
                        output,
                        payload: input,
                        variant: *variant,
                    },
                    NodeKind::VariantTest { .. } => InstructionKind::VariantTest {
                        output,
                        input,
                        variant: *variant,
                    },
                    _ => InstructionKind::VariantPayload {
                        output,
                        input,
                        variant: *variant,
                    },
                };
                self.emit(kind, node.span)?;
                stack.push(output);
            }
            NodeKind::FieldAction {
                record_type,
                field,
                action,
            } => {
                let parent_in = Self::pop(stack, node.span)?;
                if parent_in.ty != InterfaceSort::Data(*record_type)
                    || !self.is_affine(*record_type)
                {
                    return Err(error(
                        "K006",
                        "partial field receiver type mismatch",
                        node.span,
                    ));
                }
                let retained_parent = self.is_named(parent_in, locals);
                if !retained_parent && *action != ast::FieldAction::Take {
                    return Err(error(
                        "O107",
                        "field installation requires a named owner",
                        node.span,
                    ));
                }
                let field_type = record_field_type(self.type_context, *record_type, *field)
                    .ok_or_else(|| error("K006", "invalid partial field", node.span))?;
                let parent_out = self.value(parent_in.ty)?;
                let field_value = if *action == ast::FieldAction::Take {
                    self.value(field_type)?
                } else {
                    Self::pop(stack, node.span)?
                };
                if field_value.ty != InterfaceSort::Data(field_type) {
                    return Err(error(
                        "K006",
                        "partial field incoming type mismatch",
                        node.span,
                    ));
                }
                let kind = match action {
                    ast::FieldAction::Take => InstructionKind::OwnerFieldTake {
                        parent_in,
                        parent_out,
                        output: field_value,
                        path: vec![*field],
                    },
                    ast::FieldAction::Init => InstructionKind::OwnerFieldInit {
                        parent_in,
                        parent_out,
                        incoming: field_value,
                        path: vec![*field],
                    },
                    ast::FieldAction::Replace => InstructionKind::OwnerFieldReplace {
                        parent_in,
                        parent_out,
                        incoming: field_value,
                        path: vec![*field],
                    },
                };
                let boundary = self.blocks[self.current.0].instructions.len();
                let action_block = self.current;
                self.emit(kind, node.span)?;
                if let Some(mode) = self.retained.get(&self.origin(parent_in.id)).copied() {
                    self.retained.insert(parent_out.id, mode);
                    self.copy_view_parents(parent_out, parent_in, node.span)?;
                }
                if let Some(node_id) = node_id {
                    self.mapping_budget.charge(0, 192, node.span)?;
                    self.source_field_actions.insert(
                        node_id,
                        SourceFieldAction {
                            authority: FieldActionAuthority {
                                record_type: *record_type,
                                field: *field,
                                action: *action,
                                retained_parent,
                            },
                            block: action_block,
                            instruction: boundary,
                            parent_in,
                            parent_out,
                            field_value,
                        },
                    );
                }
                if retained_parent {
                    let origin = self.origin(parent_in.id);
                    self.aliases.insert(parent_out.id, origin);
                    for (_, _, parent) in &mut self.active_projections {
                        if parent.id == parent_in.id {
                            *parent = parent_out;
                        }
                    }
                    for value in locals
                        .values_mut()
                        .chain(stack.iter_mut())
                        .chain(declared_owned.iter_mut())
                    {
                        if self.origin(value.id) == origin && self.is_affine(value.ty) {
                            *value = parent_out;
                        }
                    }
                    for value in &mut self.cleanup_owned {
                        if value.id == parent_in.id {
                            *value = parent_out;
                        }
                    }
                    if let Some(names) = self.names.get(&parent_in.id).cloned() {
                        self.names.insert(parent_out.id, names);
                    }
                } else {
                    self.emit(self.drop_instruction(parent_out, false), node.span)?;
                }
                if *action == ast::FieldAction::Take {
                    stack.push(field_value);
                }
            }
            NodeKind::RecordNew(ty) => {
                let count = match crate::check::data_definition_of(self.type_context, *ty) {
                    Ok(crate::type_context::TypeDefinition::Record { fields, .. }) => fields.len(),
                    _ => {
                        return Err(error(
                            "K006",
                            "record construction requires a declared record",
                            node.span,
                        ));
                    }
                };
                if stack.len() < count {
                    return Err(error(
                        "K006",
                        "record construction stack underflow",
                        node.span,
                    ));
                }
                let fields = stack.split_off(stack.len() - count);
                let output = self.value(*ty)?;
                self.emit(
                    if self.is_affine(*ty) {
                        InstructionKind::OwnerRecordConstruct { output, fields }
                    } else {
                        InstructionKind::RecordConstruct { output, fields }
                    },
                    node.span,
                )?;
                stack.push(output);
            }
            NodeKind::RecordGet { record_type, field } => {
                let ty = match crate::check::data_definition_of(self.type_context, *record_type) {
                    Ok(crate::type_context::TypeDefinition::Record { fields, .. }) => {
                        fields.get(*field).map(|f| f.ty)
                    }
                    _ => None,
                }
                .ok_or_else(|| error("K006", "unknown record field", node.span))?;
                let ty = self
                    .type_context
                    .ground_type(ty)
                    .map_err(|e| error("K006", e.to_string(), node.span))?;
                let record = Self::pop(stack, node.span)?;
                if record.ty != InterfaceSort::Data(*record_type) {
                    return Err(error(
                        "K006",
                        "record field receiver nominal type mismatch",
                        node.span,
                    ));
                }
                let output = self.value(ty)?;
                self.emit(
                    if self.is_affine(record.ty) {
                        InstructionKind::OwnerRecordField {
                            output,
                            record,
                            field: *field,
                        }
                    } else {
                        InstructionKind::RecordField {
                            output,
                            record,
                            field: *field,
                        }
                    },
                    node.span,
                )?;
                self.drop_temporary(record, locals, node.span)?;
                stack.push(output);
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
                    "generic call must be elaborated before KIR lowering",
                    node.span,
                ));
            }
            NodeKind::Trap => {
                if self.cpu.is_some() {
                    let boundary = self.current;
                    let instruction_boundary = self.blocks[boundary.0].instructions.len() + 1;
                    self.emit(InstructionKind::Cpu(CpuInstruction::Trap), node.span)?;
                    self.record_cpu_terminal(
                        boundary,
                        instruction_boundary,
                        stack,
                        locals,
                        node.span,
                    )?;
                    return Ok(false);
                }
                if let Some(node_id) = node_id {
                    let local_bytes = locals
                        .iter()
                        .try_fold(0usize, |bytes, (name, _)| {
                            bytes.checked_add(name.len().saturating_add(32))
                        })
                        .ok_or_else(|| {
                            error("K900", "source checkpoint metadata overflow", node.span)
                        })?;
                    let values = stack.len().saturating_add(self.cleanup_owned.len());
                    self.mapping_budget.charge(
                        0,
                        local_bytes
                            .saturating_add(values.saturating_mul(24))
                            .saturating_add(128),
                        node.span,
                    )?;
                    let cpu_snapshot = self.cpu_snapshot(node.span)?;
                    self.traps.push((
                        node_id,
                        PendingTrap {
                            kind: CpuCheckpointKind::Terminal,
                            block: self.current,
                            instruction_boundary: self.blocks[self.current.0].instructions.len(),
                            locals: locals.clone(),
                            stack: stack.clone(),
                            cleanup_owned: self.cleanup_owned.clone(),
                            cpu_snapshot,
                            cpu_call: None,
                        },
                    ));
                }
                self.cleanup_trap(stack, node.span)?;
                self.terminate(Terminator::Trap { span: node.span })?;
                return Ok(false);
            }
            NodeKind::OctetLiteral { ty, data } => {
                let output = self.value(*ty)?;
                self.emit(
                    InstructionKind::OctetLiteral {
                        output,
                        data: data.clone(),
                    },
                    node.span,
                )?;
                stack.push(output);
            }
            NodeKind::OctetOperation(operation) => {
                let mut indices = Vec::new();
                for _ in 0..operation.indices() {
                    indices.push(Self::pop(stack, node.span)?);
                }
                indices.reverse();
                let input = Self::pop(stack, node.span)?;
                let input = if operation.consumes() {
                    self.move_buffer(input, node.span)?
                } else {
                    input
                };
                let output = crate::check::source_octet_output(
                    self.type_context,
                    *operation,
                    self.shared_source,
                )?
                .map(|ty| self.value(ty))
                .transpose()?;
                self.emit(
                    InstructionKind::OctetOperation {
                        operation: *operation,
                        input,
                        indices,
                        output,
                    },
                    node.span,
                )?;
                if !operation.consumes() {
                    self.drop_temporary(input, locals, node.span)?;
                }
                if let Some(output) = output {
                    stack.push(output);
                }
            }
            NodeKind::Push(value) => {
                let output = self.value(value.ty())?;
                self.emit(
                    InstructionKind::Constant {
                        output,
                        value: *value,
                    },
                    node.span,
                )?;
                stack.push(output);
            }
            NodeKind::Let(name) => {
                let mut v = Self::pop(stack, node.span)?;
                if self.is_affine(v.ty) {
                    v = self.move_buffer(v, node.span)?;
                    if self.cpu.is_some() {
                        let source_node = node_id.ok_or_else(|| {
                            error(
                                "K001",
                                "CPU binding lacks its original source node",
                                node.span,
                            )
                        })?;
                        let mut ownership = self
                            .cpu_retirement_roles
                            .get(&v.id)
                            .copied()
                            .ok_or_else(|| {
                                error(
                                    "K001",
                                    "CPU binding lost its operand ownership role",
                                    node.span,
                                )
                            })?;
                        ownership.boundary = *self.cpu_lexical_stack.last().ok_or_else(|| {
                            error("K001", "CPU binding lacks its lexical boundary", node.span)
                        })?;
                        ownership.role = CpuRetirementRole::Binding { node: source_node };
                        self.cpu_record_retirement(v, ownership, node.span)?;
                    }
                    declared_owned.push(v);
                    self.cleanup_owned.push(v);
                }
                locals.insert(name.clone(), v);
                self.names.entry(v.id).or_default().push(name.clone());
            }
            NodeKind::If { .. }
            | NodeKind::While { .. }
            | NodeKind::FieldWith { .. }
            | NodeKind::OctetWith { .. } => {
                unreachable!("leaf lowering dispatch")
            }
            NodeKind::Word(name) => self.lower_word(name, node.span, stack, locals)?,
            NodeKind::ForeignCall(name) => self.lower_foreign_call(name, node.span, stack)?,
        }
        Ok(true)
    }
    #[inline(never)]
    fn lower_block(
        &mut self,
        nodes: &[ast::Node],
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        depth: usize,
    ) -> Result<bool, Diagnostic> {
        self.lower_block_with_exit(nodes, stack, locals, depth, false)
    }

    #[inline(never)]
    fn lower_block_with_exit(
        &mut self,
        nodes: &[ast::Node],
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        depth: usize,
        discard: bool,
    ) -> Result<bool, Diagnostic> {
        if depth >= self.max_depth {
            return Err(error(
                "K900",
                "SSA lowering nesting budget exhausted",
                Span::default(),
            ));
        }
        let (lexical_boundary, lexical_pushed) = self.cpu_enter_lexical_block(nodes, depth)?;
        let scope_start = self.cleanup_owned.len();
        let mut declared_owned = Vec::new();
        let mut declared_names = Vec::new();
        for node in nodes {
            if let NodeKind::Let(name) = &node.kind {
                declared_names.push(name.clone());
            }
            let entry = self.lower_node_enter(node, stack, locals)?;
            let node_id = entry.node_id;
            let prepared = self.lower_node_prepared(node, node_id, stack, locals)?;
            let live: Result<bool, Diagnostic> = if prepared {
                Ok(true)
            } else if matches!(node.kind, NodeKind::If { .. }) {
                self.lower_if(node, node_id, stack, locals, depth)
            } else if matches!(
                node.kind,
                NodeKind::VariantMatch { .. }
                    | NodeKind::SharedMatch { .. }
                    | NodeKind::Cpu(ast::CpuOperation::Match { .. })
            ) {
                self.lower_variant_match(node, node_id, stack, locals, depth)
            } else if matches!(node.kind, NodeKind::OctetWith { .. }) {
                self.lower_octet_projection(node, stack, locals, depth)
            } else if matches!(node.kind, NodeKind::FieldWith { .. }) {
                self.lower_projection(node, stack, locals, depth)
            } else if matches!(node.kind, NodeKind::While { .. }) {
                self.lower_while(node, stack, locals, depth)
            } else if matches!(node.kind, NodeKind::Cpu(ast::CpuOperation::Scope { .. })) {
                self.lower_cpu_scope(node, stack, locals, depth)
            } else {
                self.lower_leaf(node, node_id, stack, locals, &mut declared_owned)
            };
            let live = live?;
            self.lower_node_leave(&entry);
            if !live {
                if self.cpu_bottom.is_some() {
                    self.cpu_bottom_continue(node, node_id, stack, locals)?;
                    continue;
                }
                self.cleanup_owned.truncate(scope_start);
                if lexical_pushed {
                    self.cpu_pop_boundary(
                        lexical_boundary.expect("pushed CPU lexical boundary"),
                        &[],
                        node.span,
                    )?;
                }
                return Ok(false);
            }
        }
        self.lower_block_exit(
            nodes,
            stack,
            locals,
            depth,
            discard,
            declared_owned,
            declared_names,
            lexical_boundary,
            lexical_pushed,
            scope_start,
        )
    }

    /// Source-node entry bookkeeping lives outside the recursive lowering frame
    /// so nested source depth pays only for dispatch.
    #[inline(never)]
    fn lower_node_enter(
        &mut self,
        node: &ast::Node,
        stack: &mut [Value],
        locals: &mut BTreeMap<String, Value>,
    ) -> Result<LowerNodeEntry, Diagnostic> {
        let node_id = self
            .node_ids
            .map(|ids| {
                ids.get(&(node as *const ast::Node as usize))
                    .copied()
                    .ok_or_else(|| {
                        error(
                            "K001",
                            "lowering encountered an unindexed source node",
                            node.span,
                        )
                    })
            })
            .transpose()?;
        if let Some(id) = node_id {
            self.lowered_nodes.insert(id);
        }
        let enclosing_node = self.cpu_current_node;
        let enclosing_event = self.cpu_node_event;
        let enclosing_depth = self.cpu_enclosing_events.len();
        if let Some(enclosing) = enclosing_node {
            self.mapping_budget
                .charge(1, std::mem::size_of::<(usize, u32)>(), node.span)?;
            self.cpu_enclosing_events.push((enclosing, enclosing_event));
        }
        if self.cpu.is_some() {
            self.set_cpu_node_state(stack, locals, node.span)?;
            if let Some(id) = node_id {
                let mut cpu_snapshot = self.cpu_snapshot(node.span)?;
                if let Some(snapshot) = &mut cpu_snapshot {
                    snapshot.cpu_node_event = 0;
                }
                self.cpu_sites.insert(
                    id,
                    PendingTrap {
                        kind: CpuCheckpointKind::NodeEntry,
                        block: self.current,
                        instruction_boundary: self.blocks[self.current.0].instructions.len(),
                        locals: locals.clone(),
                        stack: stack.to_vec(),
                        cleanup_owned: self.cleanup_owned.clone(),
                        cpu_snapshot,
                        cpu_call: None,
                    },
                );
            }
        }
        self.cpu_node_event = 0;
        self.cpu_current_node = if self.cpu.is_some() { node_id } else { None };
        Ok(LowerNodeEntry {
            node_id,
            enclosing_node,
            enclosing_event,
            enclosing_depth,
        })
    }

    #[inline(never)]
    fn lower_node_leave(&mut self, entry: &LowerNodeEntry) {
        self.cpu_current_node = entry.enclosing_node;
        self.cpu_node_event = entry.enclosing_event;
        self.cpu_enclosing_events.truncate(entry.enclosing_depth);
    }

    /// Lexical exit and cleanup retirement, separated from the recursive node walk.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn lower_block_exit(
        &mut self,
        nodes: &[ast::Node],
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        depth: usize,
        discard: bool,
        mut declared_owned: Vec<Value>,
        declared_names: Vec<String>,
        lexical_boundary: Option<CpuLexicalBoundary>,
        lexical_pushed: bool,
        scope_start: usize,
    ) -> Result<bool, Diagnostic> {
        let span = nodes.last().map_or(Span::default(), |n| n.span);
        let original_phase = self.cpu_body_phase;
        self.cpu_body_phase = CpuOriginalBodyPhase::LexicalExit;
        self.set_cpu_node_state(stack, locals, span)?;
        if let Some(CpuLexicalBoundary::Scope { region, .. }) = lexical_boundary {
            self.emit(
                InstructionKind::Cpu(CpuInstruction::ScopeDrain { region }),
                span,
            )?;
        }
        let incoming_cleanup = self.cpu_cleanup;
        if discard || self.cpu.is_some() {
            self.cpu_cleanup = true;
        }
        for value in stack.iter_mut().filter(|_| !discard) {
            if self.is_affine(value.ty)
                && declared_owned
                    .iter()
                    .any(|local| self.origin(local.id) == self.origin(value.id))
            {
                *value = self.move_buffer(*value, span)?;
            }
        }
        declared_owned.reverse();
        let mut count = 0;
        let mut adopted = Vec::new();
        for index in 0..declared_owned.len() {
            let buffer = declared_owned[index];
            let buffer = self
                .names
                .get(&buffer.id)
                .and_then(|names| names.iter().find_map(|name| locals.get(name)))
                .copied()
                .unwrap_or(buffer);
            if depth == 0 && !discard && self.ends_result_ancestor(buffer, stack, span)? {
                if self.cpu.is_some() {
                    self.mapping_budget
                        .charge(1, std::mem::size_of::<Value>(), span)?;
                    adopted.push(buffer);
                }
                continue;
            }
            declared_owned[count] = buffer;
            count += 1;
        }
        declared_owned.truncate(count);
        let retirement =
            if let Some(boundary) = lexical_boundary {
                if discard {
                    self.mapping_budget.charge(
                        stack.len(),
                        stack.len().saturating_mul(std::mem::size_of::<Value>()),
                        span,
                    )?;
                    declared_owned.extend(stack.iter().rev().copied().filter(|value| {
                        self.is_affine(value.ty) && !self.is_named(*value, locals)
                    }));
                }
                let retirement = self.cpu_retire_boundary(boundary, &declared_owned, span)?;
                declared_owned.truncate(count);
                retirement
            } else {
                None
            };
        for parent in adopted {
            self.emit(self.adopt_instruction(parent), span)?;
        }
        if discard {
            let temporaries = std::mem::take(stack);
            // Ordinary cleanup ends child views before their backing owners,
            // independent of a user-permuted operand stack.
            for borrowed in [true, false] {
                for value in temporaries.iter().rev().copied() {
                    if self.retained.contains_key(&self.origin(value.id)) == borrowed {
                        self.drop_temporary(value, locals, span)?;
                    }
                }
            }
            self.set_cpu_node_state(stack, locals, span)?;
        }
        for buffer in declared_owned {
            self.end_value(buffer, true, span)?;
        }
        self.cpu_finish_retirement(retirement, span)?;
        self.cleanup_owned.truncate(scope_start);
        for name in declared_names {
            locals.remove(&name);
            if let Some(bottom) = &mut self.cpu_bottom {
                bottom.remove_local(&name);
            }
        }
        if lexical_pushed {
            self.cpu_pop_boundary(
                lexical_boundary.expect("pushed CPU lexical boundary"),
                stack,
                span,
            )?;
        }
        self.cpu_cleanup = incoming_cleanup;
        self.cpu_body_phase = original_phase;
        Ok(true)
    }
}

struct LowerNodeEntry {
    node_id: Option<usize>,
    enclosing_node: Option<usize>,
    enclosing_event: u32,
    enclosing_depth: usize,
}
pub fn lower(checked: &CheckedProgram) -> Result<VerifiedProgram, Diagnostic> {
    if checked.typed_ir.program.profile.is_cpu() && checked.typed_ir.cpu_original_source.is_none() {
        return Err(error(
            "K006",
            "CPU lowering requires its finalized original-source witness",
            Span::default(),
        ));
    }
    Ok(checked.typed_ir.clone())
}

#[cfg(test)]
pub(crate) fn lower_typed_with_profile(
    program: &ast::Program,
    signatures: &BTreeMap<String, crate::check::Signature>,
    limits: &crate::source::Limits,
    profile: crate::check::LanguageProfile,
) -> Result<VerifiedProgram, Diagnostic> {
    lower_typed_inner(program, signatures, limits, profile, false, None, None).map(|(ir, _)| ir)
}

pub(crate) fn lower_typed_for_source_validation<'a>(
    program: &'a ast::Program,
    signatures: &BTreeMap<String, crate::check::Signature>,
    limits: &crate::source::Limits,
    profile: crate::check::LanguageProfile,
    shared: Option<&crate::shared_source_types::SharedAffineAuthority<'_>>,
) -> Result<(VerifiedProgram, SourceLowering<'a>), Diagnostic> {
    let (ir, witness) =
        lower_typed_inner(program, signatures, limits, profile, true, shared, None)?;
    Ok((ir, witness.expect("source capture requested")))
}

pub(crate) fn lower_typed_for_cpu_source_validation<'a>(
    program: &'a ast::Program,
    signatures: &BTreeMap<String, crate::check::Signature>,
    limits: &crate::source::Limits,
    authority: &crate::check::CpuSourceAuthority<'_>,
) -> Result<(VerifiedProgram, SourceLowering<'a>), Diagnostic> {
    if !std::ptr::eq(program, authority.program()) {
        return Err(error(
            "K006",
            "CPU lowering source differs from its private authority",
            Span::default(),
        ));
    }
    let types = authority.source_types();
    let data = crate::shared_source_types::SharedAffineAuthority::new_cpu_data(
        types,
        types.roots(),
        &VerificationLimits::default(),
        authority,
    )?;
    let (ir, witness) = lower_typed_inner(
        program,
        signatures,
        limits,
        crate::check::LanguageProfile::CpuConcurrencyExperiment0,
        true,
        Some(&data),
        Some(authority),
    )?;
    let witness = witness.ok_or_else(|| {
        error(
            "K001",
            "CPU lowering omitted original source coverage",
            Span::default(),
        )
    })?;
    Ok((ir, witness))
}

fn lower_typed_inner<'a>(
    program: &'a ast::Program,
    signatures: &BTreeMap<String, crate::check::Signature>,
    limits: &crate::source::Limits,
    profile: crate::check::LanguageProfile,
    capture_source: bool,
    shared: Option<&crate::shared_source_types::SharedAffineAuthority<'_>>,
    cpu: Option<&crate::check::CpuSourceAuthority<'_>>,
) -> Result<(VerifiedProgram, Option<SourceLowering<'a>>), Diagnostic> {
    if profile.is_cpu() != cpu.is_some() {
        return Err(error(
            "K006",
            "CPU lowering requires private source authority",
            Span::default(),
        ));
    }
    let context = if let Some(authority) = shared {
        if !(profile.is_shared() || cpu.is_some())
            || !authority.context().matches_raw_table(&program.types)
        {
            return Err(error(
                "K006",
                "source lowering authority mismatch",
                Span::default(),
            ));
        }
        authority.context().clone()
    } else {
        crate::type_context::TypeContext::validate(&program.types, &Default::default())
            .map_err(|e| error("K006", e.to_string(), Span::default()))?
    };
    let mut functions = Vec::new();
    let mut source_functions = BTreeMap::new();
    let source_invocation = capture_source.then(|| Arc::new(()));
    let mut pending_traps = BTreeMap::new();
    let mut requests = crate::resources::CheckpointRequests::new();
    let mut mapping_budget = SourceMappingBudget {
        nodes: 0,
        bytes: 0,
        max_nodes: limits.max_steps.min(8_000_000),
        max_bytes: limits
            .max_source_bytes
            .saturating_mul(16)
            .min(64 * 1024 * 1024),
        max_depth: limits.max_depth.min(256),
    };
    let mut remaining_instructions = limits.max_steps.min(8_000_000);
    for (function_index, function) in program.functions.iter().enumerate() {
        if function.kind == ast::FunctionKind::ExternC {
            continue;
        }
        let mut source_function = if capture_source {
            mapping_budget.charge(
                0,
                function.name.len().saturating_mul(3).saturating_add(64),
                function.span,
            )?;
            Some(SourceFunction::index(
                function,
                &mut mapping_budget,
                cpu.is_some(),
                functions.len(),
            )?)
        } else {
            None
        };
        let input_modes = signatures[&function.name].modes.clone();
        let mut b = Builder {
            signatures,
            type_context: &context,
            shared_source: shared.is_some(),
            cpu,
            cpu_bottom: None,
            cpu_scopes: Vec::new(),
            cpu_captures: BTreeMap::new(),
            cpu_scope_ids: source_function
                .as_ref()
                .map(|function| &function.cpu_scope_ids),
            cpu_projection_ids: source_function
                .as_ref()
                .map(|function| &function.cpu_projection_ids),
            cpu_block_ids: source_function
                .as_ref()
                .map(|function| &function.cpu_block_ids),
            cpu_lexical_stack: if cpu.is_some() {
                vec![CpuLexicalBoundary::Function]
            } else {
                Vec::new()
            },
            cpu_retirement_roles: BTreeMap::new(),
            cpu_capture_values: BTreeSet::new(),
            cpu_inout_roots: Vec::new(),
            cpu_node_stack: Vec::new(),
            cpu_node_locals: Vec::new(),
            cpu_node_values: Vec::new(),
            cpu_cleanup: false,
            cpu_sites: BTreeMap::new(),
            cpu_calls: Vec::new(),
            cpu_semantic_sites: BTreeMap::new(),
            cpu_semantic_ordinals: BTreeMap::new(),
            cpu_retirement_ranges: BTreeMap::new(),
            cpu_node_event: 0,
            cpu_enclosing_events: Vec::new(),
            cpu_current_node: None,
            cpu_cfg_origins: BTreeMap::new(),
            cpu_next_cfg_ordinal: 0,
            cpu_active_body: CpuBuilderBody::root(),
            cpu_body_phase: CpuOriginalBodyPhase::Entry,
            cpu_lexical_origins: if cpu.is_some() {
                BTreeMap::from([(CpuLexicalBoundary::Function, CpuBuilderBody::root())])
            } else {
                BTreeMap::new()
            },
            cpu_terminator_origin: None,
            blocks: vec![],
            current: BlockId(0),
            next: 0,
            names: BTreeMap::new(),
            aliases: BTreeMap::new(),
            retired: BTreeSet::new(),
            max_depth: limits.max_depth.min(256),
            instruction_count: 0,
            max_instructions: remaining_instructions,
            cleanup_owned: Vec::new(),
            borrowed_inputs: Vec::new(),
            projected: BTreeSet::new(),
            octet_projected: BTreeSet::new(),
            retained: BTreeMap::new(),
            retained_parents: BTreeMap::new(),
            active_projections: Vec::new(),
            source_projections: BTreeMap::new(),
            source_joins: BTreeMap::new(),
            source_field_actions: BTreeMap::new(),
            source_variant_entries: BTreeMap::new(),
            next_region: u32::try_from(source_function.as_ref().filter(|_| cpu.is_some()).map_or(
                0,
                |function| {
                    function
                        .cpu_scope_ids
                        .len()
                        .saturating_add(function.cpu_projection_ids.len())
                },
            ))
            .ok()
            .and_then(|count| count.checked_add(1))
            .ok_or_else(|| {
                error(
                    "K900",
                    "CPU lexical region namespace exhausted",
                    function.span,
                )
            })?,
            node_ids: source_function.as_ref().map(|f| &f.node_ids),
            lowered_nodes: BTreeSet::new(),
            traps: Vec::new(),
            mapping_budget: &mut mapping_budget,
        };
        let entry = b.block_id(function.inputs.iter().copied())?;
        let args = b.blocks[entry.0].parameters.clone();
        for (input, (value, mode)) in args.iter().zip(&input_modes).enumerate() {
            b.cpu_record_parameter(*value, input, *mode, function.span)?;
            if cpu.is_some()
                && matches!(value.ty, InterfaceSort::Control(_))
                && matches!(mode, ParameterMode::In | ParameterMode::InOut)
            {
                b.retained.insert(value.id, *mode);
            }
        }
        let owned_inputs = args
            .iter()
            .zip(&input_modes)
            .filter(|(v, m)| b.is_affine(v.ty) && **m == ParameterMode::Take)
            .map(|(v, _)| *v)
            .collect::<Vec<_>>();
        b.cleanup_owned = owned_inputs.clone();
        b.borrowed_inputs = args
            .iter()
            .zip(&input_modes)
            .filter(|(v, m)| {
                b.is_affine(v.ty) && matches!(m, ParameterMode::In | ParameterMode::InOut)
            })
            .map(|(v, _)| *v)
            .collect();
        if cpu.is_some() {
            b.cpu_inout_roots = args
                .iter()
                .zip(&input_modes)
                .filter(|(value, mode)| {
                    **mode == ParameterMode::InOut && is_owner(&context, value.ty)
                })
                .map(|(value, _)| *value)
                .collect();
        }
        let mut locals = BTreeMap::new();
        for (p, v) in function.params.iter().zip(&args) {
            locals.insert(p.name.clone(), *v);
            b.names.entry(v.id).or_default().push(p.name.clone());
        }
        let input_arguments = args.clone();
        let mut stack = if function.kind == ast::FunctionKind::Word {
            args
        } else {
            vec![]
        };
        if (profile.is_returned_loans() || cpu.is_some())
            && function.kind == ast::FunctionKind::Word
        {
            for (input, (value, mode)) in stack.iter_mut().zip(&input_modes).enumerate() {
                if matches!(mode, ParameterMode::In | ParameterMode::InOut) {
                    *value = b.borrow_whole_view(*value, *mode, function.span)?;
                    if cpu.is_some() {
                        b.cpu_record_parameter(*value, input, *mode, function.span)?;
                        b.mapping_budget
                            .charge(1, std::mem::size_of::<Value>(), function.span)?;
                        b.cleanup_owned.push(*value);
                    }
                }
            }
        }
        if cpu.is_some() {
            b.set_cpu_node_state(&stack, &locals, function.span)?;
            b.emit(
                InstructionKind::Cpu(CpuInstruction::FuelOnly),
                function.span,
            )?;
        }
        b.cpu_body_phase = CpuOriginalBodyPhase::Active;
        if b.lower_block(&function.body, &mut stack, &mut locals, 0)? {
            b.cpu_body_phase = CpuOriginalBodyPhase::FunctionExit;
            for (value, relation) in stack.iter_mut().zip(&function.result_loans) {
                if let Some(relation) = relation {
                    if b.retained.contains_key(&b.origin(value.id)) {
                        *value = b.move_view(*value, relation.mode, function.span)?;
                    } else {
                        // Only an exact deferred interface reference can materialize
                        // a borrowed result; a declared path never generates a body.
                        if !relation.path.is_empty()
                            || b.origin(value.id) != b.origin(input_arguments[relation.input].id)
                        {
                            return Err(error(
                                "RL008",
                                "borrowed result operand does not match annotated input path",
                                function.span,
                            ));
                        }
                        *value = b.borrow_whole_view(*value, relation.mode, function.span)?;
                    }
                } else if b.is_affine(value.ty) {
                    if b.retained.contains_key(&b.origin(value.id)) {
                        return Err(error(
                            "RL001",
                            "borrowed result requires an explicit input relationship",
                            function.span,
                        ));
                    }
                    *value = b.move_buffer(*value, function.span)?;
                }
            }
            if cpu.is_some() {
                let cleanup = b.cpu_cleanup;
                b.cpu_cleanup = true;
                let count = b.cleanup_owned.len().saturating_add(
                    b.borrowed_inputs
                        .iter()
                        .filter(|value| matches!(value.ty, InterfaceSort::Control(_)))
                        .count(),
                );
                b.mapping_budget.charge(
                    count,
                    count.saturating_mul(std::mem::size_of::<Value>()),
                    function.span,
                )?;
                let mut candidates = Vec::with_capacity(count);
                candidates.extend(b.cleanup_owned.iter().copied());
                candidates.extend(
                    b.borrowed_inputs
                        .iter()
                        .copied()
                        .filter(|value| matches!(value.ty, InterfaceSort::Control(_))),
                );
                candidates.reverse();
                let mut adopting = Vec::new();
                let mut retained = 0;
                for index in 0..candidates.len() {
                    let value = candidates[index];
                    if b.ends_result_ancestor(value, &stack, function.span)? {
                        b.mapping_budget
                            .charge(1, std::mem::size_of::<Value>(), function.span)?;
                        adopting.push(value);
                    } else {
                        candidates[retained] = value;
                        retained += 1;
                    }
                }
                candidates.truncate(retained);
                let retirement = b.cpu_retire_boundary(
                    CpuLexicalBoundary::Function,
                    &candidates,
                    function.span,
                )?;
                for parent in adopting {
                    b.emit(b.adopt_instruction(parent), function.span)?;
                }
                for value in candidates {
                    b.end_value(value, true, function.span)?;
                }
                b.cpu_finish_retirement(retirement, function.span)?;
                b.cpu_cleanup = cleanup;
            } else {
                for buffer in b.cleanup_owned.clone().into_iter().rev() {
                    if !b.ends_result_ancestor(buffer, &stack, function.span)? {
                        b.end_value(buffer, true, function.span)?;
                    }
                }
            }
            b.terminate(Terminator::Return(stack))?;
        }
        remaining_instructions -= b.instruction_count;
        let Builder {
            blocks,
            names,
            traps,
            lowered_nodes,
            source_projections,
            source_joins,
            source_field_actions,
            source_variant_entries,
            cpu_sites,
            cpu_calls,
            cpu_semantic_sites,
            cpu_semantic_ordinals,
            cpu_retirement_ranges,
            cpu_cfg_origins,
            ..
        } = b;
        if let Some(mapping) = source_function.as_mut() {
            let traps: Vec<_> = traps
                .into_iter()
                .chain(source_variant_entries)
                .chain(cpu_sites)
                .chain(cpu_calls)
                .collect();
            requests.insert(
                function.name.clone(),
                traps
                    .iter()
                    .map(|(_, checkpoint)| (checkpoint.block, checkpoint.instruction_boundary))
                    .collect(),
            );
            pending_traps.insert(function_index, traps);
            mapping.lowered_nodes = lowered_nodes;
            mapping.projections = source_projections;
            mapping.joins = source_joins;
            mapping.field_actions = source_field_actions;
            mapping.cpu = cpu.is_some();
            mapping.cpu_semantic_sites = cpu_semantic_sites;
            mapping.cpu_semantic_ordinals = cpu_semantic_ordinals;
            mapping.cpu_retirement_ranges = cpu_retirement_ranges;
            mapping.cpu_cfg_origins = cpu_cfg_origins;
        }
        let blocks = blocks
            .into_iter()
            .enumerate()
            .map(|(i, v)| {
                Ok(BasicBlock {
                    id: BlockId(i),
                    parameters: v.parameters,
                    instructions: v.instructions,
                    terminator: v
                        .terminator
                        .ok_or_else(|| error("K001", "unterminated KIR block", function.span))?,
                })
            })
            .collect::<Result<Vec<_>, Diagnostic>>()?;
        functions.push(Function {
            name: function.name.clone(),
            inputs: function
                .inputs
                .iter()
                .copied()
                .map(|sort| canonical_sort(cpu, sort, function.span))
                .collect::<Result<_, _>>()?,
            input_modes,
            outputs: function
                .outputs
                .iter()
                .copied()
                .map(|sort| canonical_sort(cpu, sort, function.span))
                .collect::<Result<_, _>>()?,
            result_loans: function.result_loans.clone(),
            entry,
            blocks,
            source_names: names,
        });
        if let Some(mapping) = source_function {
            source_functions.insert(function_index, mapping);
        }
    }
    let source_interfaces = if profile.is_experimental() {
        program
            .functions
            .iter()
            .filter(|f| f.kind != ast::FunctionKind::ExternC)
            .map(|f| {
                (
                    f.name.clone(),
                    SourceInterface {
                        signature_origin: f.signature_origin,
                        declared_effects: f.declared_effects,
                        export_allowed: f.signature_origin != ast::SignatureOrigin::Specialized,
                    },
                )
            })
            .collect()
    } else {
        BTreeMap::new()
    };
    let cpu_semantics = cpu
        .map(|authority| {
            CpuSemanticRegistry::from_source(
                source_invocation.as_ref().ok_or_else(|| {
                    error(
                        "K006",
                        "CPU lowering requires original source capture",
                        Span::default(),
                    )
                })?,
                &functions,
                &source_interfaces,
                profile,
                &source_functions,
                authority,
                &mut mapping_budget,
            )
        })
        .transpose()?;
    let mut cursor_budget = crate::ownership::CursorBudget::new(
        limits.max_steps.min(1_000_000),
        limits.max_steps.saturating_mul(8).min(16_000_000),
        limits
            .max_source_bytes
            .saturating_mul(16)
            .min(64 * 1024 * 1024),
    );
    let (mut verified, mut cursors) = verify_inner(
        Program {
            types: program.types.clone(),
            controls: program.controls.clone(),
            functions,
            profile,
            source_interfaces,
        },
        &VerificationLimits::default(),
        if capture_source {
            Some((&requests, &mut cursor_budget))
        } else {
            None
        },
        shared,
        cpu,
        cpu_semantics.as_ref(),
    )?;
    let mut terminal_boundaries = BTreeMap::new();
    let mut verified_functions = BTreeMap::new();
    if capture_source {
        for function in &verified.program.functions {
            mapping_budget.charge(0, 32, Span::default())?;
            verified_functions.insert(function.name.as_str(), function);
        }
    }
    for (index, traps) in pending_traps {
        let mapping = source_functions
            .get_mut(&index)
            .expect("indexed source function");
        let function_cursors = cursors.get_mut(&mapping.function.name).ok_or_else(|| {
            error(
                "K001",
                "missing verified source function checkpoints",
                mapping.function.span,
            )
        })?;
        let actual_function = verified_functions
            .get(mapping.function.name.as_str())
            .ok_or_else(|| {
                error(
                    "K001",
                    "missing verified source function",
                    mapping.function.span,
                )
            })?;
        let mut counts = BTreeMap::new();
        for (_, pending) in &traps {
            *counts
                .entry((pending.block, pending.instruction_boundary))
                .or_insert(0usize) += 1;
        }
        for (node_id, pending) in traps {
            let actual_block = actual_function.blocks.get(pending.block.0).ok_or_else(|| {
                error(
                    "K001",
                    "missing verified source trap block",
                    mapping.nodes[node_id].span,
                )
            })?;
            if pending.kind == CpuCheckpointKind::Terminal {
                let valid = if mapping.cpu {
                    matches!(&actual_block.terminator,
                        Terminator::CpuInvoke { operation, normal: None, .. }
                        if operation.span == mapping.nodes[node_id].span
                            && matches!(operation.kind, InstructionKind::Cpu(
                                CpuInstruction::Trap | CpuInstruction::ErrorPropagate { .. }))
                            && pending.instruction_boundary == actual_block.instructions.len() + 1)
                } else {
                    matches!(actual_block.terminator, Terminator::Trap { span } if span == mapping.nodes[node_id].span)
                        && pending.instruction_boundary <= actual_block.instructions.len()
                        && actual_block.instructions[pending.instruction_boundary..]
                            .iter()
                            .all(|instruction| {
                                matches!(
                                    instruction.kind,
                                    InstructionKind::BufferDrop {
                                        conditional: true,
                                        ..
                                    } | InstructionKind::OwnerDrop {
                                        conditional: true,
                                        ..
                                    } | InstructionKind::FieldProjectEnd { .. }
                                        | InstructionKind::OctetProjectEnd { .. }
                                        | InstructionKind::ViewEnd {
                                            conditional: true,
                                            ..
                                        }
                                )
                            })
                };
                if !valid {
                    return Err(error(
                        "K001",
                        "source checkpoint is not at its genuine terminal cleanup boundary",
                        mapping.nodes[node_id].span,
                    ));
                }
            } else if pending.kind == CpuCheckpointKind::NodeEntry
                && (!mapping.cpu
                    || pending.cpu_snapshot.is_none()
                    || pending.instruction_boundary > actual_block.instructions.len())
            {
                return Err(error(
                    "K001",
                    "CPU node entry lacks its genuine source snapshot",
                    mapping.nodes[node_id].span,
                ));
            }
            if pending.kind == CpuCheckpointKind::CallContinuation {
                let continuation = pending.cpu_call.as_ref().ok_or_else(|| {
                    error(
                        "K001",
                        "CPU call continuation lost its exact cleanup source phases",
                        mapping.nodes[node_id].span,
                    )
                })?;
                let valid = mapping.cpu
                    && pending.cpu_snapshot.is_some()
                    && continuation.matches_checkpoint(
                        actual_function,
                        pending.block,
                        pending.instruction_boundary,
                        &pending.stack,
                    )
                    && mapping.cpu_semantic_sites.get(&continuation.call_site) == Some(&node_id)
                    && matches!(&actual_block.terminator,
                        Terminator::CpuInvoke { operation, normal: Some(edge), .. }
                            if matches!(operation.kind, InstructionKind::Call { .. })
                                && operation.span == mapping.nodes[node_id].span
                                && edge.target == continuation.normal_entry)
                    && actual_function
                        .blocks
                        .get(continuation.cleanup_end.0.0)
                        .is_some_and(|block| {
                            continuation.cleanup_end.1 <= block.instructions.len()
                        });
                if !valid {
                    return Err(error(
                        "K001",
                        "CPU call continuation is not its genuine post-invoke pre-cleanup source phase",
                        mapping.nodes[node_id].span,
                    ));
                }
            }
            if pending.kind == CpuCheckpointKind::Variant {
                let original = pending.stack.last().ok_or_else(|| {
                    error(
                        "K001",
                        "variant source entry has no input",
                        mapping.nodes[node_id].span,
                    )
                })?;
                let valid = matches!(
                    mapping.nodes[node_id].kind,
                    NodeKind::VariantMatch { .. }
                        | NodeKind::SharedMatch { .. }
                        | NodeKind::Cpu(ast::CpuOperation::Match { .. })
                ) && (matches!((actual_block.instruction_at(pending.instruction_boundary).map(|i|&i.kind),&actual_block.terminator),
                    (Some(InstructionKind::OwnerMove {input,output}
                        | InstructionKind::Cpu(CpuInstruction::ControlMove {input,output})),Terminator::TagSwitch {input:test,..})
                    if input==original && output==test)
                    || pending.instruction_boundary == actual_block.instructions.len()
                        && matches!(&actual_block.terminator, Terminator::TagSwitch { input, .. } if input == original));
                if !valid {
                    return Err(error(
                        "K001",
                        "variant entry is not a genuine consuming tag switch checkpoint",
                        mapping.nodes[node_id].span,
                    ));
                }
            } else if pending.kind == CpuCheckpointKind::Terminal {
                terminal_boundaries.insert(
                    (index, node_id),
                    (pending.block, pending.instruction_boundary),
                );
            }
            let boundary = (pending.block, pending.instruction_boundary);
            let remaining = counts
                .get_mut(&boundary)
                .expect("counted source checkpoint");
            *remaining -= 1;
            let cursor = if *remaining == 0 {
                function_cursors.remove(&boundary)
            } else {
                function_cursors
                    .get(&boundary)
                    .map(|cursor| cursor.fork(&mut cursor_budget))
                    .transpose()
                    .map_err(|fault| {
                        error(fault.code, fault.message, mapping.nodes[node_id].span)
                    })?
            };
            let Some(cursor) = cursor else {
                if mapping.cpu {
                    mapping.cpu_pruned_sites.insert(node_id);
                } else if mapping.variant_descendants.contains(&node_id) {
                    mapping.pruned_checkpoints.insert(node_id);
                } else {
                    return Err(error(
                        "K001",
                        "missing verified pre-cleanup source checkpoint",
                        mapping.nodes[node_id].span,
                    ));
                }
                if pending.kind == CpuCheckpointKind::Terminal {
                    terminal_boundaries.remove(&(index, node_id));
                }
                continue;
            };
            // A sealed nonreturning source call supplies an explicit checkpoint,
            // not fabricated output owners or permission to omit coverage.
            let may_return = mapping.cpu || cursor.source_may_return();
            let target = match pending.kind {
                CpuCheckpointKind::Variant => &mut mapping.variant_entries,
                CpuCheckpointKind::Terminal => &mut mapping.traps,
                CpuCheckpointKind::NodeEntry => &mut mapping.cpu_sites,
                CpuCheckpointKind::CallContinuation => &mut mapping.cpu_calls,
            };
            target.insert(
                node_id,
                TrapCheckpoint {
                    block: pending.block,
                    instruction_boundary: pending.instruction_boundary,
                    locals: if may_return {
                        pending.locals
                    } else {
                        BTreeMap::new()
                    },
                    stack: if may_return {
                        pending.stack
                    } else {
                        Vec::new()
                    },
                    cleanup_owned: if may_return {
                        pending.cleanup_owned
                    } else {
                        Vec::new()
                    },
                    cursor,
                    cpu_snapshot: pending.cpu_snapshot,
                    kind: pending.kind,
                    cpu_call: pending.cpu_call,
                },
            );
        }
        if !function_cursors.is_empty() {
            return Err(error(
                "K001",
                "unclaimed verified source checkpoint",
                mapping.function.span,
            ));
        }
    }
    let witness = if capture_source {
        mapping_budget.charge(0, 32, Span::default())?;
        let source_invocation =
            source_invocation.expect("source capture token allocated before lowering");
        verified.source_invocation = Some(Arc::clone(&source_invocation));
        verified.source_join_masks = source_functions
            .iter()
            .flat_map(|(function, mapping)| {
                mapping.joins.iter().map(move |(node, join)| {
                    (
                        (*function, *node),
                        join.slots.iter().map(|s| s.slot).collect(),
                    )
                })
            })
            .collect();
        let witness = SourceLowering {
            source_invocation,
            cpu_semantics,
            program,
            functions: source_functions,
            terminal_boundaries,
        };
        witness.validate_source_coverage()?;
        Some(witness)
    } else {
        None
    };
    Ok((verified, witness))
}
fn folded(op: BinaryOp, a: Literal, b: Literal) -> Option<Literal> {
    macro_rules! int {
        ($a:expr,$b:expr,$variant:ident) => {{
            let a = $a;
            let b = $b;
            Some(match op {
                BinaryOp::Add => Literal::$variant(a.wrapping_add(b)),
                BinaryOp::Sub => Literal::$variant(a.wrapping_sub(b)),
                BinaryOp::Mul => Literal::$variant(a.wrapping_mul(b)),
                BinaryOp::BitAnd => Literal::$variant(a & b),
                BinaryOp::BitOr => Literal::$variant(a | b),
                BinaryOp::BitXor => Literal::$variant(a ^ b),
                BinaryOp::Eq => Literal::Bool(a == b),
                BinaryOp::Ne => Literal::Bool(a != b),
                BinaryOp::Lt => Literal::Bool(a < b),
                BinaryOp::Le => Literal::Bool(a <= b),
                BinaryOp::Gt => Literal::Bool(a > b),
                BinaryOp::Ge => Literal::Bool(a >= b),
                _ => return None,
            })
        }};
    }
    match (a, b) {
        (Literal::I64(a), Literal::I64(b)) => int!(a, b, I64),
        (Literal::I32(a), Literal::I32(b)) => int!(a, b, I32),
        (Literal::Bool(a), Literal::Bool(b)) => Some(Literal::Bool(match op {
            BinaryOp::Eq => a == b,
            BinaryOp::Ne => a != b,
            BinaryOp::And => a && b,
            BinaryOp::Or => a || b,
            _ => return None,
        })),
        _ => None,
    }
}
fn reverify_transform(
    original: &VerifiedProgram,
    program: Program,
) -> Result<VerifiedProgram, Diagnostic> {
    let Some(retained) = &original.cpu_source else {
        return verify(program, &VerificationLimits::default());
    };
    let witness = original.cpu_original_source.as_ref().ok_or_else(|| {
        error(
            "K006",
            "CPU transformation requires its finalized original-source witness",
            Span::default(),
        )
    })?;
    if program.profile != original.program.profile
        || program.source_interfaces != original.program.source_interfaces
        || program.functions.len() != original.program.functions.len()
        || program
            .functions
            .iter()
            .zip(&original.program.functions)
            .any(|(after, before)| {
                after.name != before.name
                    || after.inputs != before.inputs
                    || after.input_modes != before.input_modes
                    || after.outputs != before.outputs
                    || after.result_loans != before.result_loans
            })
    {
        return Err(error(
            "K006",
            "CPU transformation changes its original source interface",
            Span::default(),
        ));
    }
    let authority = retained.authority();
    let types = authority.source_types();
    let data = crate::shared_source_types::SharedAffineAuthority::new_cpu_data(
        types,
        types.roots(),
        &VerificationLimits::default(),
        &authority,
    )?;
    let registry = original.cpu_semantics.as_ref().ok_or_else(|| {
        error(
            "K006",
            "CPU transformation lacks its sealed original semantic registry",
            Span::default(),
        )
    })?;
    let registry = registry.with_scalar_folds(&program)?;
    let (mut verified, _) = verify_inner(
        program,
        &VerificationLimits::default(),
        None,
        Some(&data),
        Some(&authority),
        Some(&registry),
    )?;
    verified.cpu_source = Some(Arc::clone(retained));
    verified.cpu_original_source = Some(Arc::clone(witness));
    Ok(verified)
}

pub fn fold_constants(program: &VerifiedProgram) -> Result<VerifiedProgram, Diagnostic> {
    let mut p = program.program.clone();
    for function in &mut p.functions {
        let mut constants = BTreeMap::new();
        for block in &mut function.blocks {
            for instruction in block.semantic_instructions_mut() {
                let replacement = match &instruction.kind {
                    InstructionKind::Constant { output, value } => {
                        constants.insert(output.id, *value);
                        None
                    }
                    InstructionKind::Binary {
                        output,
                        op,
                        left,
                        right,
                    } => constants
                        .get(&left.id)
                        .copied()
                        .zip(constants.get(&right.id).copied())
                        .and_then(|(a, b)| folded(*op, a, b))
                        .map(|value| {
                            constants.insert(output.id, value);
                            InstructionKind::Constant {
                                output: *output,
                                value,
                            }
                        }),
                    _ => None,
                };
                if let Some(r) = replacement {
                    instruction.kind = r;
                }
            }
        }
    }
    reverify_transform(program, p)
}

#[cfg(test)]
mod trap_cleanup_budget_tests {
    #[test]
    fn terminal_cleanup_is_charged_before_lowering_allocates_more_instructions() {
        let frontend = crate::source::Limits::default();
        let tokens = crate::lexer::lex("fn f() effects [allocation trap]{1 buffer.new 2 buffer.new 3 buffer.new 4 buffer.new trap}", &frontend).unwrap();
        let source = crate::parser::parse_with_profile(
            &tokens,
            &frontend,
            crate::check::LanguageProfile::RowEffectsExperiment0,
        )
        .unwrap();
        let signatures = std::collections::BTreeMap::from([(
            "f".into(),
            crate::check::Signature {
                inputs: vec![],
                outputs: vec![],
                modes: vec![],
                result_loans: vec![],
            },
        )]);
        let limited = crate::source::Limits {
            max_steps: 11,
            ..frontend.clone()
        };
        let error = super::lower_typed_with_profile(
            &source,
            &signatures,
            &limited,
            crate::check::LanguageProfile::RowEffectsExperiment0,
        )
        .unwrap_err();
        assert_eq!(error.code, "K900");
        assert!(error.message.contains("instruction"));
        super::lower_typed_with_profile(
            &source,
            &signatures,
            &frontend,
            crate::check::LanguageProfile::RowEffectsExperiment0,
        )
        .unwrap();
    }
}

#[cfg(test)]
mod source_prefix_mapping_tests {
    use super::*;
    use crate::check::LanguageProfile;
    use crate::source::Limits;

    fn parsed(
        source: &str,
        limits: &Limits,
    ) -> (ast::Program, BTreeMap<String, crate::check::Signature>) {
        let tokens = crate::lexer::lex(source, limits).unwrap();
        let ast = crate::parser::parse_with_profile(
            &tokens,
            limits,
            LanguageProfile::RowEffectsExperiment0,
        )
        .unwrap();
        let signatures = ast
            .functions
            .iter()
            .map(|f| {
                (
                    f.name.clone(),
                    crate::check::Signature {
                        inputs: f.inputs.clone(),
                        outputs: f.outputs.clone(),
                        modes: f.input_modes.clone(),
                        result_loans: f.result_loans.clone(),
                    },
                )
            })
            .collect();
        (ast, signatures)
    }
    fn mapped<'a>(
        ast: &'a ast::Program,
        signatures: &BTreeMap<String, crate::check::Signature>,
        limits: &Limits,
    ) -> (VerifiedProgram, SourceLowering<'a>) {
        lower_typed_for_source_validation(
            ast,
            signatures,
            limits,
            LanguageProfile::RowEffectsExperiment0,
            None,
        )
        .unwrap()
    }
    #[test]
    fn source_witness_requires_the_original_immutable_ir_invocation() {
        let limits = Limits::default();
        let (ast, signatures) = parsed("fn main() effects [trap] {trap drop}", &limits);
        let (ir, witness) = mapped(&ast, &signatures, &limits);
        witness.validate_ir_binding(&ir.clone()).unwrap();
        let (other, _) = mapped(&ast, &signatures, &limits);
        assert_eq!(
            witness.validate_ir_binding(&other).unwrap_err().code,
            "K001"
        );
        let rebuilt = verify(ir.clone().into_program(), &VerificationLimits::default()).unwrap();
        assert_eq!(
            witness.validate_ir_binding(&rebuilt).unwrap_err().code,
            "K001"
        );
        let restricted = ir.restrict_exports(&BTreeSet::new());
        assert_eq!(
            witness.validate_ir_binding(&restricted).unwrap_err().code,
            "K001"
        );
    }
    #[test]
    fn seed_is_before_generated_cleanup_and_keeps_moved_binding_tombstone() {
        for (source, live) in [
            (
                "fn main() effects [allocation trap] {1 buffer.new let b trap drop}",
                true,
            ),
            (
                "fn main() effects [allocation trap] {1 buffer.new let b b buffer.drop trap drop}",
                false,
            ),
        ] {
            let limits = Limits::default();
            let (ast, signatures) = parsed(source, &limits);
            let (ir, witness) = mapped(&ast, &signatures, &limits);
            let mapping = &witness.functions[&0];
            let seed = mapping.traps.values().next().unwrap();
            let resource = &ir.resource_ir().functions()["main"];
            let place = resource.places()[&seed.locals["b"].id];
            assert_eq!(seed.cursor.owns(place), live);
            assert_eq!(seed.cleanup_owned.len(), 1);
            assert!(seed.stack.is_empty());
            let block = &ir.program().functions[0].blocks[seed.block.0];
            assert!(matches!(
                block.instructions[seed.instruction_boundary].kind,
                InstructionKind::BufferDrop {
                    conditional: true,
                    ..
                }
            ));
            assert_eq!(
                resource.certificate().exit_summaries()[0].retained_allocations,
                0
            );
            assert_eq!(mapping.nodes.len() - mapping.lowered_nodes.len(), 1);
            witness.validate_source_coverage().unwrap();
            let old = lower_typed_with_profile(
                &ast,
                &signatures,
                &limits,
                LanguageProfile::RowEffectsExperiment0,
            )
            .unwrap();
            assert_eq!(ir, old);
        }
    }
    #[test]
    fn borrowed_input_seed_stays_borrowed() {
        let limits = Limits::default();
        let (ast, signatures) =
            parsed("fn f(in b Buffer<i64>) effects [trap] {trap drop}", &limits);
        let (ir, witness) = mapped(&ast, &signatures, &limits);
        let seed = witness.functions[&0].traps.values().next().unwrap();
        let place = ir.resource_ir().functions()["f"].places()[&seed.locals["b"].id];
        assert!(seed.cursor.is_borrowed(place));
        assert_eq!(seed.instruction_boundary, 0);
        assert!(seed.cleanup_owned.is_empty());
    }
    #[test]
    fn repeated_spans_have_distinct_identity_and_complete_omitted_subtrees() {
        let limits = Limits::default();
        let (mut ast, signatures) = parsed(
            "fn main() effects [trap] {true if {trap +} else {trap not} true if {drop} else {drop}}",
            &limits,
        );
        fn zero_spans(nodes: &mut ast::Block) {
            for node in nodes {
                node.span = Span::default();
                if let NodeKind::If {
                    then_body,
                    else_body,
                } = &mut node.kind
                {
                    zero_spans(then_body);
                    zero_spans(else_body);
                }
            }
        }
        zero_spans(&mut ast.functions[0].body);
        let (_, witness) = mapped(&ast, &signatures, &limits);
        let mapping = &witness.functions[&0];
        assert_eq!(mapping.nodes.len(), 10);
        assert_eq!(mapping.lowered_nodes.len(), 4);
        assert_eq!(
            mapping.traps.keys().copied().collect::<Vec<_>>(),
            vec![2, 4]
        );
        for (ordinal, node) in mapping.nodes.iter().enumerate() {
            assert_eq!(mapping.node_id(node).unwrap(), ordinal);
        }
        let copied_node = mapping.nodes[2].clone();
        assert_eq!(mapping.node_id(&copied_node).unwrap_err().code, "K001");
        witness.validate_source_coverage().unwrap();
    }
    #[test]
    fn missing_reordered_and_extra_coverage_fail_closed() {
        let limits = Limits::default();
        let (ast, signatures) = parsed("fn main() effects [trap] {trap + not}", &limits);
        let (_, mut witness) = mapped(&ast, &signatures, &limits);
        witness.functions.get_mut(&0).unwrap().traps.clear();
        assert_eq!(witness.validate_source_coverage().unwrap_err().code, "K001");
        let (_, mut witness) = mapped(&ast, &signatures, &limits);
        witness.functions.get_mut(&0).unwrap().nodes.swap(1, 2);
        assert_eq!(witness.validate_source_coverage().unwrap_err().code, "K001");
        let (_, mut witness) = mapped(&ast, &signatures, &limits);
        let mapping = witness.functions.get_mut(&0).unwrap();
        let removed = mapping.nodes.pop().unwrap();
        mapping
            .node_ids
            .remove(&(removed as *const ast::Node as usize));
        assert_eq!(witness.validate_source_coverage().unwrap_err().code, "K001");
        let (_, mut witness) = mapped(&ast, &signatures, &limits);
        let mapping = witness.functions.get_mut(&0).unwrap();
        let checkpoint = mapping.traps.remove(&0).unwrap();
        mapping.traps.insert(99, checkpoint);
        assert_eq!(witness.validate_source_coverage().unwrap_err().code, "K001");
        let (_, mut witness) = mapped(&ast, &signatures, &limits);
        witness
            .functions
            .get_mut(&0)
            .unwrap()
            .traps
            .get_mut(&0)
            .unwrap()
            .instruction_boundary += 1;
        assert_eq!(witness.validate_source_coverage().unwrap_err().code, "K001");
    }
    #[test]
    fn condition_trap_inventory_includes_entire_omitted_loop_body() {
        let limits = Limits::default();
        let (ast, signatures) = parsed(
            "fn main() effects [trap] {while {trap +} {true if {drop} else {not}} drop}",
            &limits,
        );
        let (_, witness) = mapped(&ast, &signatures, &limits);
        let mapping = &witness.functions[&0];
        assert_eq!(mapping.nodes.len(), 8);
        assert_eq!(mapping.lowered_nodes.len(), 2);
        assert_eq!(mapping.traps.len(), 1);
    }
    #[test]
    fn mapping_is_bounded_before_dead_node_or_name_snapshot_copy() {
        let limits = Limits::default();
        let (ast, signatures) = parsed("fn main() effects [trap] {trap + not drop}", &limits);
        let limited = Limits {
            max_steps: 2,
            ..limits.clone()
        };
        let error = match lower_typed_for_source_validation(
            &ast,
            &signatures,
            &limited,
            LanguageProfile::RowEffectsExperiment0,
            None,
        ) {
            Err(error) => error,
            Ok(_) => panic!("unbounded omitted node inventory"),
        };
        assert_eq!(error.code, "K900");
        assert!(error.message.contains("provenance"));
        let long_name = "b".repeat(1024);
        let source =
            format!("fn main() effects [allocation trap] {{1 buffer.new let {long_name} trap}}");
        let (ast, signatures) = parsed(&source, &limits);
        let limited = Limits {
            max_source_bytes: 32,
            ..limits.clone()
        };
        let error = match lower_typed_for_source_validation(
            &ast,
            &signatures,
            &limited,
            LanguageProfile::RowEffectsExperiment0,
            None,
        ) {
            Err(error) => error,
            Ok(_) => panic!("unbounded name snapshot"),
        };
        assert_eq!(error.code, "K900");
    }
    #[test]
    fn normal_thread_depth_contract_is_preserved_with_source_mapping() {
        for depth in [90, 127, 255] {
            let limits = Limits {
                max_depth: if depth == 255 { 256 } else { 128 },
                ..Limits::default()
            };
            let source = format!(
                "fn main() effects [trap] {{{}trap{}}}",
                "true if {".repeat(depth),
                "} else {trap}".repeat(depth)
            );
            let (ast, signatures) = parsed(&source, &limits);
            let (ir, witness) = mapped(&ast, &signatures, &limits);
            witness.validate_source_coverage().unwrap();
            assert_eq!(witness.functions[&0].traps.len(), depth + 1);
            assert_eq!(
                ir.resource_ir().functions()["main"]
                    .certificate()
                    .exit_summaries()
                    .len(),
                depth + 1
            );
        }
    }

    #[test]
    fn normal_thread_nested_loop_lowering_respects_the_depth_contract() {
        let depth = 255;
        let limits = Limits {
            max_depth: 256,
            ..Limits::default()
        };
        let source = format!(
            "fn main() effects [trap nontermination-possible] {{{}trap{}}}",
            "while {true} {".repeat(depth),
            "}".repeat(depth)
        );
        let (ast, signatures) = parsed(&source, &limits);
        let (ir, witness) = mapped(&ast, &signatures, &limits);
        witness.validate_source_coverage().unwrap();
        assert_eq!(witness.functions[&0].traps.len(), 1);
        assert!(!ir.program().functions[0].blocks.is_empty());
    }
    #[test]
    fn join_masks_bind_exact_moves_and_source_ordinals() {
        let limits = Limits::default();
        let (ast, signatures) = parsed(
            "fn main() effects [allocation trap] {1 buffer.new let x true if {x} else {x drop 2 buffer.new} buffer.drop}",
            &limits,
        );
        let (ir, witness) = mapped(&ast, &signatures, &limits);
        let masks = witness.join_transfer_masks(&ir).unwrap();
        assert_eq!(masks.len(), 1);
        assert_eq!(masks.values().next().unwrap(), &vec![0]);
        for mutation in 0..7 {
            // Pair mutations with their own genuine lowering invocation.
            let (own_ir, mut witness) = mapped(&ast, &signatures, &limits);
            let mapping = witness.functions.get_mut(&0).unwrap();
            if mutation == 0 {
                mapping.joins.clear();
            } else {
                let key = *mapping.joins.keys().next().unwrap();
                let join = mapping.joins.get_mut(&key).unwrap();
                match mutation {
                    1 => join.slots[0].slot = usize::MAX,
                    2 => join.slots[0].instruction_boundaries[0] = usize::MAX,
                    3 => join.predecessors[0] = BlockId(usize::MAX),
                    4 => join.merge = BlockId(usize::MAX),
                    5 => join.slots[0].inputs[0].id = ValueId(usize::MAX),
                    6 => {
                        let join = mapping.joins.remove(&key).unwrap();
                        mapping.joins.insert(0, join);
                    }
                    _ => unreachable!(),
                }
            }
            assert_eq!(
                witness.join_transfer_masks(&own_ir).unwrap_err().code,
                "K001"
            );
        }
        let raw = verify(ir.program().clone(), &Default::default()).unwrap();
        assert_eq!(witness.join_transfer_masks(&raw).unwrap_err().code, "K001");
    }
}

#[cfg(test)]
mod cpu_source_lowering_tests {
    use super::*;

    fn cpu(source: &str) -> VerifiedProgram {
        let checked = crate::compile_with_profile(
            source,
            &crate::source::Limits::default(),
            crate::check::LanguageProfile::CpuConcurrencyExperiment0,
        )
        .unwrap();
        lower(&checked).unwrap()
    }

    fn recheck_cpu_mutation(
        original: &VerifiedProgram,
        changed: Program,
    ) -> Result<VerifiedProgram, Diagnostic> {
        let authority = original.cpu_source.as_ref().unwrap().authority();
        let types = authority.source_types();
        let limits = VerificationLimits::default();
        let data = crate::shared_source_types::SharedAffineAuthority::new_cpu_data(
            types,
            types.roots(),
            &limits,
            &authority,
        )?;
        verify_inner(
            changed,
            &limits,
            None,
            Some(&data),
            Some(&authority),
            original.cpu_semantics.as_ref(),
        )
        .map(|(verified, _)| verified)
    }

    #[test]
    fn source_task_outcomes_lower_real_alternatives_and_complete_handoff() {
        let ir = cpu("fn worker() effects [] {} \
             fn main() effects [allocation trap nontermination-possible] {\
               1 task.scope s {\
                 task.spawn s worker[] \
                 task.spawn.match {\
                   task.join task.join.match {} {} {drop}\
                 } {} {} {} {} {}\
               }\
             }");
        let operations: Vec<_> = ir
            .program()
            .functions
            .iter()
            .flat_map(|function| &function.blocks)
            .flat_map(|block| block.semantic_instructions())
            .filter_map(|instruction| match &instruction.kind {
                InstructionKind::Cpu(operation) => Some(operation),
                _ => None,
            })
            .collect();
        assert!(
            operations
                .iter()
                .any(|operation| matches!(operation, CpuInstruction::ScopeEnter { .. }))
        );
        assert!(
            operations
                .iter()
                .any(|operation| matches!(operation, CpuInstruction::ScopeExit { .. }))
        );
        assert!(
            operations
                .iter()
                .any(|operation| matches!(operation, CpuInstruction::Spawn { .. }))
        );
        assert!(
            operations
                .iter()
                .any(|operation| matches!(operation, CpuInstruction::Join { .. }))
        );
        assert!(
            operations
                .iter()
                .any(|operation| matches!(operation, CpuInstruction::OutcomeBoundary { .. }))
        );
        assert!(operations.iter().any(|operation| matches!(operation,
            CpuInstruction::CaptureHandoff { provisional_results, results, .. }
                if provisional_results.is_empty() && results.is_empty()
        )));
        assert_eq!(
            operations
                .iter()
                .filter(|operation| matches!(
                    operation,
                    CpuInstruction::OutcomeUnpack {
                        kind: ast::CpuMatchKind::TaskSpawn,
                        ..
                    }
                ))
                .count(),
            6
        );
        assert_eq!(
            operations
                .iter()
                .filter(|operation| matches!(
                    operation,
                    CpuInstruction::OutcomeUnpack {
                        kind: ast::CpuMatchKind::TaskOutcome,
                        ..
                    }
                ))
                .count(),
            3
        );
        assert_eq!(
            verify(ir.program().clone(), &VerificationLimits::default())
                .unwrap_err()
                .code,
            "K006"
        );
    }

    #[test]
    fn named_channel_endpoints_lower_explicit_borrows_and_recovery_packs() {
        let ir = cpu(
            "fn main() effects [allocation trap nontermination-possible] {\
               1 task.scope s {\
                 1 channel.new s [i64] let receiver let sender \
                 sender 7 channel.try_send [i64] \
                 channel.send.match {} {drop} {drop} {drop} {drop} \
                 receiver channel.try_receive [i64] \
                 channel.receive.match {drop} {} {} {} {}\
               }\
             }",
        );
        let operations: Vec<_> = ir
            .program()
            .functions
            .iter()
            .flat_map(|function| &function.blocks)
            .flat_map(|block| block.semantic_instructions())
            .filter_map(|instruction| match &instruction.kind {
                InstructionKind::Cpu(operation) => Some(operation),
                _ => None,
            })
            .collect();
        assert!(
            operations
                .iter()
                .any(|operation| matches!(operation, CpuInstruction::ChannelNew { .. }))
        );
        assert!(operations.iter().any(|operation| matches!(
            operation,
            CpuInstruction::ControlBorrow {
                mode: ParameterMode::In,
                ..
            }
        )));
        assert!(operations.iter().any(|operation| matches!(
            operation,
            CpuInstruction::ControlBorrow {
                mode: ParameterMode::InOut,
                ..
            }
        )));
        for operation in operations {
            if let CpuInstruction::OutcomeUnpack {
                kind,
                alternative,
                outputs,
                ..
            } = operation
            {
                match kind {
                    ast::CpuMatchKind::ChannelSend => {
                        assert_eq!(outputs.len(), usize::from(*alternative != 0))
                    }
                    ast::CpuMatchKind::ChannelReceive => {
                        assert_eq!(outputs.len(), usize::from(*alternative == 0))
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn numeric_atomic_source_lowering_keeps_exact_scope_and_orders() {
        let ir = cpu("fn main() effects [allocation trap] {\
               0i32 atomic.new [i32] scope.process let a \
               a 7i32 atomic.store [i32] order.release scope.process \
               a atomic.load [i32] order.acquire scope.process drop\
             }");
        let operations: Vec<_> = ir
            .program()
            .functions
            .iter()
            .flat_map(|function| &function.blocks)
            .flat_map(|block| block.semantic_instructions())
            .filter_map(|instruction| match &instruction.kind {
                InstructionKind::Cpu(CpuInstruction::Atomic {
                    operation,
                    scalar,
                    scope,
                    order,
                    ..
                }) => Some((*operation, *scalar, *scope, *order)),
                _ => None,
            })
            .collect();
        assert_eq!(
            operations,
            [
                (
                    ast::CpuAtomicOperation::New,
                    Type::I32,
                    crate::cpu_atomic_contract::Scope::Process,
                    None
                ),
                (
                    ast::CpuAtomicOperation::Store,
                    Type::I32,
                    crate::cpu_atomic_contract::Scope::Process,
                    Some(crate::cpu_atomic_contract::Order::Release)
                ),
                (
                    ast::CpuAtomicOperation::Load,
                    Type::I32,
                    crate::cpu_atomic_contract::Scope::Process,
                    Some(crate::cpu_atomic_contract::Order::Acquire)
                ),
            ]
        );
    }

    #[test]
    fn cpu_constant_fold_rechecks_exceptional_cfg_and_retains_source_facts() {
        let original = cpu("fn main() effects [trap] {1 2 + drop}");
        let folded = fold_constants(&original).unwrap();
        assert!(Arc::ptr_eq(
            original.cpu_source.as_ref().unwrap(),
            folded.cpu_source.as_ref().unwrap()
        ));
        assert!(Arc::ptr_eq(
            original.cpu_original_source.as_ref().unwrap(),
            folded.cpu_original_source.as_ref().unwrap()
        ));
        assert!(folded.source_invocation.is_none());
        assert!(folded.program().functions.iter().flat_map(|function| &function.blocks)
            .any(|block| matches!(&block.terminator, Terminator::CpuInvoke { operation, .. }
                if matches!(operation.kind, InstructionKind::Constant { value: Literal::I64(3), .. }))));
        assert_eq!(
            verify(folded.program().clone(), &VerificationLimits::default())
                .unwrap_err()
                .code,
            "K006"
        );
    }

    #[test]
    fn cpu_success_outputs_cannot_reach_failure_or_change_normal_definitions() {
        let original = cpu("fn main() effects [trap] {1 2 + drop}");
        let mut changed = original.program().clone();
        let function = &mut changed.functions[0];
        let (failed, output) = function
            .blocks
            .iter()
            .find_map(|block| {
                if let Terminator::CpuInvoke {
                    operation, failed, ..
                } = &block.terminator
                {
                    operation
                        .kind
                        .outputs()
                        .first()
                        .copied()
                        .map(|output| (failed.target, output))
                } else {
                    None
                }
            })
            .unwrap();
        function.blocks[failed.0].terminator = Terminator::Return(vec![output]);
        assert!(recheck_cpu_mutation(&original, changed).is_err());

        let mut changed = original.program().clone();
        let operation = changed.functions[0]
            .blocks
            .iter_mut()
            .find_map(|block| match &mut block.terminator {
                Terminator::CpuInvoke { operation, .. }
                    if matches!(operation.kind, InstructionKind::Binary { .. }) =>
                {
                    Some(operation)
                }
                _ => None,
            })
            .unwrap();
        let InstructionKind::Binary { output, .. } = &mut operation.kind else {
            panic!("expected scalar binary invocation")
        };
        output.id = ValueId(999_999);
        assert_eq!(
            recheck_cpu_mutation(&original, changed).unwrap_err().code,
            "K004"
        );
    }

    #[test]
    fn cancellation_requests_queries_and_waits_keep_their_normal_return() {
        let ir = cpu(
            "fn main() effects [allocation trap nontermination-possible] {\
               1 task.scope s {task.cancel.current task.cancelled drop task.wait_cancelled}\
             }",
        );
        let mut observed = 0;
        for block in ir
            .program()
            .functions
            .iter()
            .flat_map(|function| &function.blocks)
        {
            if let Terminator::CpuInvoke {
                operation,
                normal,
                cancelled,
                ..
            } = &block.terminator
                && matches!(
                    operation.kind,
                    InstructionKind::Cpu(
                        CpuInstruction::Cancel { .. }
                            | CpuInstruction::Cancelled { .. }
                            | CpuInstruction::WaitCancelled
                    )
                )
            {
                observed += 1;
                assert!(normal.is_some());
                assert!(cancelled.is_none());
            }
        }
        assert_eq!(observed, 3);
    }

    #[test]
    fn call_cancellation_has_no_success_definitions_and_cannot_become_failed() {
        let original = cpu("fn helper() effects [] {} fn main() effects [] {helper}");
        let mut changed = original.program().clone();
        let function = changed
            .functions
            .iter_mut()
            .find(|function| function.name == "main")
            .unwrap();
        let cancelled = function
            .blocks
            .iter()
            .find_map(|block| match &block.terminator {
                Terminator::CpuInvoke {
                    operation:
                        Instruction {
                            kind: InstructionKind::Call { .. },
                            ..
                        },
                    cancelled: Some(edge),
                    ..
                } => Some(edge.target),
                _ => None,
            })
            .unwrap();
        assert!(function.blocks[cancelled.0].parameters.is_empty());
        let Terminator::CpuFailure { kind, .. } = &mut function.blocks[cancelled.0].terminator
        else {
            panic!("empty caller cancellation must finish its actual cancellation phase")
        };
        assert_eq!(*kind, CpuFailureKind::Cancelled);
        *kind = CpuFailureKind::Ordinary;
        assert_eq!(
            recheck_cpu_mutation(&original, changed).unwrap_err().code,
            "K006"
        );
    }

    #[test]
    fn cpu_original_witness_binding_requires_exact_program_and_finalization() {
        let compile = || {
            crate::compile_with_profile(
                "fn main() effects [] {}",
                &crate::source::Limits::default(),
                crate::check::LanguageProfile::CpuConcurrencyExperiment0,
            )
            .unwrap()
        };
        let mut checked = compile();
        let other = compile();
        let mut ir = lower(&checked).unwrap();
        let own_witness = Arc::clone(checked.source_witness.as_ref().unwrap());
        ir.bind_cpu_original_source(checked.program(), own_witness)
            .unwrap();
        assert_eq!(
            ir.bind_cpu_original_source(
                other.program(),
                Arc::clone(other.source_witness.as_ref().unwrap()),
            )
            .unwrap_err()
            .code,
            "K006"
        );
        assert_eq!(
            ir.bind_cpu_original_source(
                checked.program(),
                Arc::clone(other.source_witness.as_ref().unwrap()),
            )
            .unwrap_err()
            .code,
            "K006"
        );
        checked.typed_ir.cpu_original_source = None;
        assert_eq!(lower(&checked).unwrap_err().code, "K006");
        assert_eq!(fold_constants(&checked.typed_ir).unwrap_err().code, "K006");
    }

    #[test]
    fn natural_backedges_renew_loop_local_events_for_every_iteration() {
        for source in [
            "fn main() effects [trap nontermination-possible] {true while {dup} {drop 1 2 + drop false} drop}",
            "fn main() effects [trap nontermination-possible] {\
               true while {dup} {drop true while {dup} {drop 1 2 + drop false} drop false} drop}",
            "fn main() effects [trap nontermination-possible] {\
               true while {dup} {drop 1 2 + 3 + drop true if {1 2 + drop} else {3 4 + drop} false} drop}",
        ] {
            let ir = cpu(source);
            let function = &ir.program().functions[0];
            // Every loop re-enters its header through a genuine natural backedge, and the
            // verified program still proves positive fuel on each cycle.
            assert!(
                function
                    .blocks
                    .iter()
                    .filter(|block| matches!(&block.terminator,
                Terminator::CpuInvoke { operation, cancelled: None, .. }
                    if matches!(operation.kind, InstructionKind::Cpu(CpuInstruction::FuelOnly))))
                    .count()
                    >= 2
            );
        }
    }

    #[test]
    fn empty_loops_and_call_entries_have_positive_domain_only_fuel() {
        let original = cpu("fn main() effects [nontermination-possible] {while {true} {}}");
        let function = &original.program().functions[0];
        assert!(matches!(&function.blocks[function.entry.0].terminator,
            Terminator::CpuInvoke { operation, cancelled: None, .. }
                if matches!(operation.kind, InstructionKind::Cpu(CpuInstruction::FuelOnly))));
        let checkpoints = function
            .blocks
            .iter()
            .filter(|block| {
                matches!(&block.terminator,
            Terminator::CpuInvoke { operation, cancelled: None, .. }
                if matches!(operation.kind, InstructionKind::Cpu(CpuInstruction::FuelOnly)))
            })
            .count();
        assert!(checkpoints >= 3);
        let mut changed = original.program().clone();
        let function = &mut changed.functions[0];
        for block in &mut function.blocks {
            if block.id == function.entry {
                continue;
            }
            if let Terminator::CpuInvoke { operation, .. } = &mut block.terminator
                && matches!(
                    operation.kind,
                    InstructionKind::Cpu(CpuInstruction::FuelOnly)
                )
            {
                operation.kind = InstructionKind::Cpu(CpuInstruction::WaitCancelled);
            }
        }
        let diagnostic = recheck_cpu_mutation(&original, changed).unwrap_err();
        assert_eq!(diagnostic.code, "K006");
        assert_eq!(
            diagnostic.message,
            "CPU control-flow cycle bypasses positive fuel"
        );
    }

    #[test]
    fn call_checkpoint_accepts_only_exact_invoked_normal_parameter_suffix() {
        let original = cpu(
            "fn identity(x i64) -> i64 effects [] {x} fn main() -> i64 effects [] {7 identity}",
        );
        let authority = original.cpu_source.as_ref().unwrap().authority();
        let signatures = authority
            .program()
            .functions
            .iter()
            .map(|function| {
                (
                    function.name.clone(),
                    crate::check::Signature {
                        inputs: function.inputs.clone(),
                        outputs: function.outputs.clone(),
                        modes: function.input_modes.clone(),
                        result_loans: function.result_loans.clone(),
                    },
                )
            })
            .collect();
        let (rebuilt, lowering) = lower_typed_for_cpu_source_validation(
            authority.program(),
            &signatures,
            &crate::source::Limits::default(),
            &authority,
        )
        .unwrap();
        let mapping = lowering
            .functions
            .values()
            .find(|mapping| mapping.function.name == "main")
            .unwrap();
        let checkpoint = mapping.cpu_calls.values().next().unwrap();
        let call = checkpoint.call_continuation().unwrap();
        let mut graph = rebuilt
            .program
            .functions
            .iter()
            .find(|function| function.name == "main")
            .unwrap()
            .clone();
        assert!(call.matches_checkpoint(
            &graph,
            checkpoint.block,
            checkpoint.instruction_boundary,
            &checkpoint.stack
        ));
        assert!(!call.matches_checkpoint(
            &graph,
            checkpoint.block,
            call.call_site.1,
            &checkpoint.stack
        ));
        let argument = match &graph.blocks[checkpoint.block.0].terminator {
            Terminator::CpuInvoke {
                operation:
                    Instruction {
                        kind: InstructionKind::Call { arguments, .. },
                        ..
                    },
                ..
            } => arguments[0],
            _ => panic!("source call must remain an actual invocation"),
        };
        let prefix = Value {
            id: ValueId(usize::MAX),
            ty: argument.ty,
        };
        graph.blocks[call.normal_entry.0]
            .parameters
            .insert(0, prefix);
        let Terminator::CpuInvoke {
            normal: Some(normal),
            ..
        } = &mut graph.blocks[checkpoint.block.0].terminator
        else {
            panic!("source call must retain its normal declaration edge");
        };
        normal.arguments.push(argument);
        assert!(call.matches_checkpoint(
            &graph,
            checkpoint.block,
            checkpoint.instruction_boundary,
            &checkpoint.stack
        ));
        graph.blocks[call.normal_entry.0].parameters.swap(0, 1);
        assert!(!call.matches_checkpoint(
            &graph,
            checkpoint.block,
            checkpoint.instruction_boundary,
            &checkpoint.stack
        ));
    }

    #[test]
    fn no_normal_call_keeps_full_conditional_outputs_without_actual_owners() {
        let original = cpu(
            "fn stop() -> (i64, Buffer<i64>, bool) effects [trap] {trap} \
             fn main() effects [trap] {stop drop buffer.drop drop}",
        );
        let authority = original.cpu_source.as_ref().unwrap().authority();
        let signatures = authority
            .program()
            .functions
            .iter()
            .map(|function| {
                (
                    function.name.clone(),
                    crate::check::Signature {
                        inputs: function.inputs.clone(),
                        outputs: function.outputs.clone(),
                        modes: function.input_modes.clone(),
                        result_loans: function.result_loans.clone(),
                    },
                )
            })
            .collect();
        let limits = crate::source::Limits::default();
        let (rebuilt, lowering) = lower_typed_for_cpu_source_validation(
            authority.program(),
            &signatures,
            &limits,
            &authority,
        )
        .unwrap();
        let regions = lowering
            .cpu_omitted_regions(&rebuilt, &signatures, &limits, &authority)
            .unwrap();
        let descriptor = regions
            .iter()
            .find_map(|region| match region {
                CpuOmittedArtifact::Bottom(descriptor) if descriptor.no_normal_call().is_some() => {
                    Some(descriptor)
                }
                _ => None,
            })
            .expect("sealed stop call must retain its earliest actual post-call checkpoint");
        let mut budget =
            crate::ownership::CursorBudget::new(1_000_000, 4_000_000, 64 * 1024 * 1024);
        let binding = descriptor
            .validate(&lowering, &rebuilt, &authority, &mut budget)
            .unwrap();
        assert_eq!(
            binding.original_block_count(),
            rebuilt.program.functions[descriptor.function()]
                .blocks
                .len()
        );
        assert!(binding.historical_block_count() >= binding.original_block_count());
        assert_eq!(
            descriptor.checkpoint().kind(),
            CpuCheckpointKind::CallContinuation
        );
        assert!(!descriptor.actual().source_may_return());
        let ((_, block, instruction), call) = descriptor.no_normal_call().unwrap();
        let InstructionKind::Call { outputs, .. } = &call.kind else {
            panic!("expected original stop call");
        };
        assert_eq!(outputs.len(), 3);
        for (full_output_ordinal, output) in outputs.iter().enumerate() {
            assert_eq!(
                descriptor.no_normal_output(output.id),
                Some(CpuBottomDefinition::Operation {
                    block,
                    instruction,
                    full_output_ordinal,
                })
            );
        }
        let place = rebuilt.resource_ir().functions()["main"].places()[&outputs[1].id];
        assert_eq!(
            descriptor
                .actual()
                .cpu_temporary_data_end(place, &mut budget)
                .unwrap(),
            crate::ownership::CpuTemporaryDataEnd::Absent
        );
    }

    #[test]
    fn excluded_blocking_modes_bind_original_packet_without_forcing_actual_tag() {
        let original = cpu(
            "fn main() effects [allocation trap nontermination-possible] {\
                1 task.scope s {\
                    1 channel.new s [Buffer<i64>] let receiver let sender \
                    sender 1 buffer.new channel.send [Buffer<i64>] \
                    channel.send.match {} {buffer.drop} {buffer.drop} {buffer.drop} {buffer.drop} \
                    receiver channel.receive [Buffer<i64>] \
                    channel.receive.match {buffer.drop} {} {} {} {}\
                }\
            }",
        );
        let authority = original.cpu_source.as_ref().unwrap().authority();
        let signatures = authority
            .program()
            .functions
            .iter()
            .map(|function| {
                (
                    function.name.clone(),
                    crate::check::Signature {
                        inputs: function.inputs.clone(),
                        outputs: function.outputs.clone(),
                        modes: function.input_modes.clone(),
                        result_loans: function.result_loans.clone(),
                    },
                )
            })
            .collect();
        let limits = crate::source::Limits::default();
        let (rebuilt, lowering) = lower_typed_for_cpu_source_validation(
            authority.program(),
            &signatures,
            &limits,
            &authority,
        )
        .unwrap();
        let regions = lowering
            .cpu_omitted_regions(&rebuilt, &signatures, &limits, &authority)
            .unwrap();
        let mut send = false;
        let mut receive = false;
        for descriptor in regions.iter().filter_map(|artifact| match artifact {
            CpuOmittedArtifact::Bottom(descriptor)
                if descriptor.excluded_alternative().is_some() =>
            {
                Some(descriptor)
            }
            _ => None,
        }) {
            let receipt = descriptor.excluded_alternative().unwrap();
            if receipt.alternative() != 1 {
                continue;
            }
            let mut budget =
                crate::ownership::CursorBudget::new(1_000_000, 4_000_000, 64 * 1024 * 1024);
            descriptor
                .validate(&lowering, &rebuilt, &authority, &mut budget)
                .unwrap();
            match receipt.kind() {
                ast::CpuMatchKind::ChannelSend => {
                    assert_eq!(receipt.outputs(), &[InterfaceSort::Data(Type::BufferI64)]);
                    send = true;
                }
                ast::CpuMatchKind::ChannelReceive => {
                    assert!(receipt.outputs().is_empty());
                    receive = true;
                }
                _ => continue,
            }
            let actual = descriptor.actual().cpu_cases(&mut budget).unwrap();
            assert_eq!(actual.len(), receipt.descriptors().len());
            for (case, sealed) in actual.iter().zip(receipt.descriptors()) {
                let current = case
                    .cpu_resources()
                    .unwrap()
                    .describe_control(receipt.input(), &mut budget)
                    .unwrap()
                    .unwrap();
                assert_eq!(&current, sealed);
            }
            assert!(
                !receipt
                    .matches_checkpoint(
                        descriptor.function(),
                        descriptor.source_function(),
                        descriptor.source_node() + 1,
                        descriptor.graph(),
                        descriptor.checkpoint(),
                        &mut budget,
                    )
                    .unwrap()
            );
        }
        assert!(
            send,
            "blocking send Full needs its conditional-only original message pack"
        );
        assert!(
            receive,
            "blocking receive Empty needs its conditional-only original mode receipt"
        );
    }

    #[test]
    fn excluded_worker_outcomes_keep_conditional_full_pack_and_task_error() {
        for (worker, completed, alternative) in [
            (
                "fn worker() -> (Buffer<i64>, bool) effects [trap] {trap}",
                "drop buffer.drop",
                0,
            ),
            ("fn worker() effects [] {}", "", 2),
        ] {
            let source = format!(
                "{worker} fn main() effects [allocation trap nontermination-possible] {{\
                    1 task.scope s {{\
                        task.spawn s worker [] \
                        task.spawn.match {{task.join task.join.match {{{completed}}} {{}} {{drop}}}} \
                            {{}} {{}} {{}} {{}} {{}}\
                    }}\
                }}",
            );
            let original = cpu(&source);
            let authority = original.cpu_source.as_ref().unwrap().authority();
            let signatures = authority
                .program()
                .functions
                .iter()
                .map(|function| {
                    (
                        function.name.clone(),
                        crate::check::Signature {
                            inputs: function.inputs.clone(),
                            outputs: function.outputs.clone(),
                            modes: function.input_modes.clone(),
                            result_loans: function.result_loans.clone(),
                        },
                    )
                })
                .collect();
            let limits = crate::source::Limits::default();
            let (rebuilt, lowering) = lower_typed_for_cpu_source_validation(
                authority.program(),
                &signatures,
                &limits,
                &authority,
            )
            .unwrap();
            let regions = lowering
                .cpu_omitted_regions(&rebuilt, &signatures, &limits, &authority)
                .unwrap();
            let descriptor = regions
                .iter()
                .find_map(|artifact| match artifact {
                    CpuOmittedArtifact::Bottom(descriptor)
                        if descriptor.excluded_alternative().is_some_and(|receipt| {
                            receipt.kind() == ast::CpuMatchKind::TaskOutcome
                                && receipt.alternative() == alternative
                        }) =>
                    {
                        Some(descriptor)
                    }
                    _ => None,
                })
                .expect(
                    "closed original worker outcomes must retain globally excluded syntactic arms",
                );
            let receipt = descriptor.excluded_alternative().unwrap();
            let mut budget =
                crate::ownership::CursorBudget::new(1_000_000, 4_000_000, 64 * 1024 * 1024);
            descriptor
                .validate(&lowering, &rebuilt, &authority, &mut budget)
                .unwrap();
            if alternative == 0 {
                assert_eq!(
                    receipt.outputs(),
                    &[
                        InterfaceSort::Data(Type::BufferI64),
                        InterfaceSort::Data(Type::Bool)
                    ]
                );
                assert!(
                    receipt
                        .descriptors()
                        .iter()
                        .all(|actual| actual.completion_kind()
                            != Some(crate::ownership::CpuCompletionKind::Completed))
                );
            } else {
                assert_eq!(receipt.outputs().len(), 1);
                assert!(matches!(
                    cpu_control(&authority, receipt.outputs()[0], Span::default()).unwrap(),
                    ast::ControlType::TaskError
                ));
                assert!(
                    receipt
                        .descriptors()
                        .iter()
                        .all(|actual| actual.completion_kind()
                            != Some(crate::ownership::CpuCompletionKind::Failed))
                );
            }
        }
    }
}

#[cfg(test)]
mod cpu_scope_prefix_tests {
    use super::*;

    #[test]
    fn equal_scalar_replacement_cannot_forge_a_preserved_scope_prefix() {
        assert!(
            crate::compile_with_profile(
                "fn main() effects [allocation trap nontermination-possible] {\
                   9 1 task.scope s {drop 9} drop\
                 }",
                &crate::source::Limits::default(),
                crate::check::LanguageProfile::CpuConcurrencyExperiment0,
            )
            .is_err()
        );
    }

    #[test]
    fn unchanged_scalar_prefix_survives_real_branch_parameters() {
        let checked = crate::compile_with_profile(
            "fn main() effects [allocation trap nontermination-possible] {\
               9 1 task.scope s {true if {} else {}} drop\
             }",
            &crate::source::Limits::default(),
            crate::check::LanguageProfile::CpuConcurrencyExperiment0,
        )
        .unwrap();
        let ir = lower(&checked).unwrap();
        let main = ir
            .program()
            .functions
            .iter()
            .find(|function| function.name == "main")
            .unwrap();
        let prefixes = main
            .blocks
            .iter()
            .flat_map(|block| block.semantic_instructions())
            .filter_map(|instruction| match &instruction.kind {
                InstructionKind::Cpu(
                    CpuInstruction::ScopeEnter { prefix, .. }
                    | CpuInstruction::ScopeExit { prefix, .. },
                ) => Some(prefix),
                _ => None,
            })
            .collect::<Vec<_>>();
        // One ScopeEnter, the normal ScopeExit (which must carry the joined
        // branch parameter), and the ScopeExit of the failed-ScopeDrain cleanup
        // path: a scope whose drain fails must still close with its original
        // prefix, so that exit is required and distinct from the normal one.
        assert_eq!(prefixes.len(), 3);
        for prefix in &prefixes {
            assert_eq!(prefix.len(), 1);
            assert_eq!(prefix[0].ty, InterfaceSort::Data(Type::I64));
        }
    }
}

use crate::generics::{CpuAstChild, CpuBodyOrigin, CpuNodeOrigin};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CpuOriginalCfgRole {
    Instruction { block: BlockId, index: usize },
    Edge { from: BlockId, arm: usize },
    Terminal { block: BlockId },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum CpuOriginalBodyPhase {
    Entry,
    Active,
    LexicalExit,
    FunctionExit,
    FailureCleanup,
    ContinuationStop,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CpuBuilderBody {
    parent: Option<usize>,
    child: Option<CpuAstChild>,
}
impl CpuBuilderBody {
    fn root() -> Self {
        Self {
            parent: None,
            child: None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CpuBuilderOrigin {
    Node(usize),
    Body {
        body: CpuBuilderBody,
        phase: CpuOriginalBodyPhase,
    },
    BranchArm {
        node: usize,
        arm: usize,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CpuCfgEmission {
    ordinal: u64,
    origin: CpuBuilderOrigin,
}

/// Immutable canonical emission lineage, not source closure or execution permission.
#[derive(Clone, Debug)]
pub(crate) struct CpuOriginalFunctionProof {
    authority: Arc<crate::check::RetainedCpuSourceAuthority>,
    concrete: usize,
}
impl PartialEq for CpuOriginalFunctionProof {
    fn eq(&self, other: &Self) -> bool {
        self.concrete == other.concrete
            && self
                .authority
                .authority()
                .same_original_authority(&other.authority.authority())
    }
}
impl Eq for CpuOriginalFunctionProof {}
impl CpuOriginalFunctionProof {
    pub(crate) fn source(&self) -> &ast::SourceProgram {
        self.authority.original_source()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CpuOriginalNodeProof {
    function: CpuOriginalFunctionProof,
    origin: Arc<CpuNodeOrigin>,
    constructor: Option<CpuSemanticConstructor>,
}
impl PartialEq for CpuOriginalNodeProof {
    fn eq(&self, other: &Self) -> bool {
        self.function == other.function
            && Arc::ptr_eq(&self.origin, &other.origin)
            && self.constructor == other.constructor
    }
}
impl Eq for CpuOriginalNodeProof {}
impl CpuOriginalNodeProof {
    pub(crate) fn source(&self) -> &ast::SourceProgram {
        self.function.source()
    }
    pub(crate) fn original_node(&self) -> Result<&ast::Node, Diagnostic> {
        self.origin.original().resolve(self.source())
    }
    pub(crate) fn constructor(&self) -> Option<&CpuSemanticConstructor> {
        self.constructor.as_ref()
    }
    pub(crate) fn span(&self) -> Result<Span, Diagnostic> {
        self.original_node().map(|node| node.span)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CpuOriginalBodyProof {
    function: CpuOriginalFunctionProof,
    origin: Arc<CpuBodyOrigin>,
    phase: CpuOriginalBodyPhase,
}
impl PartialEq for CpuOriginalBodyProof {
    fn eq(&self, other: &Self) -> bool {
        self.function == other.function
            && Arc::ptr_eq(&self.origin, &other.origin)
            && self.phase == other.phase
    }
}
impl Eq for CpuOriginalBodyProof {}
impl CpuOriginalBodyProof {
    pub(crate) fn source(&self) -> &ast::SourceProgram {
        self.function.source()
    }
    pub(crate) fn span(&self) -> Result<Span, Diagnostic> {
        match self.origin.as_ref() {
            CpuBodyOrigin::Generated { node, .. } => {
                node.resolve(self.source()).map(|node| node.span)
            }
            CpuBodyOrigin::Original(path) => path.enclosing_span(self.source()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CpuOriginalCfgOccurrenceKind {
    Node(CpuOriginalNodeProof),
    BlockExit(CpuOriginalBodyProof),
    Branch {
        node: CpuOriginalNodeProof,
        arm: usize,
    },
}
#[derive(Clone, Debug)]
pub(crate) struct CpuOriginalCfgOccurrenceProof {
    registry: CpuSemanticRegistry,
    function: usize,
    role: CpuOriginalCfgRole,
    emission: CpuCfgEmission,
    origin: CpuOriginalCfgOccurrenceKind,
    physical_span: Span,
}
impl PartialEq for CpuOriginalCfgOccurrenceProof {
    fn eq(&self, other: &Self) -> bool {
        self.registry.same_snapshot(&other.registry)
            && self.function == other.function
            && self.role == other.role
            && self.emission == other.emission
            && self.origin == other.origin
            && self.physical_span == other.physical_span
    }
}
impl Eq for CpuOriginalCfgOccurrenceProof {}
impl CpuOriginalCfgOccurrenceProof {
    pub(crate) fn constructor(&self) -> Option<&CpuSemanticConstructor> {
        self.node().and_then(CpuOriginalNodeProof::constructor)
    }
    pub(crate) fn node(&self) -> Option<&CpuOriginalNodeProof> {
        match &self.origin {
            CpuOriginalCfgOccurrenceKind::Node(node)
            | CpuOriginalCfgOccurrenceKind::Branch { node, .. } => Some(node),
            _ => None,
        }
    }
}

impl CpuSemanticRegistry {
    fn original_function(
        &self,
        authority: &crate::check::CpuSourceAuthority<'_>,
        function: usize,
    ) -> Result<CpuOriginalFunctionProof, Diagnostic> {
        self.validate_authority(authority)?;
        let source_function = self
            .functions
            .get(&function)
            .ok_or_else(|| {
                error(
                    "K001",
                    "original provenance names a foreign emitted function",
                    Span::default(),
                )
            })?
            .source_function;
        let expansion = authority.original_expansion();
        if !std::ptr::eq(expansion.source(), authority.source())
            || !std::ptr::eq(expansion.program(), authority.program())
        {
            return Err(error(
                "K001",
                "canonical provenance belongs to another actual source or program",
                Span::default(),
            ));
        }
        expansion.function(source_function)?;
        Ok(CpuOriginalFunctionProof {
            authority: Arc::clone(&self.base.source),
            concrete: source_function,
        })
    }
    pub(crate) fn original_occurrence(
        &self,
        authority: &crate::check::CpuSourceAuthority<'_>,
        emitted_function: usize,
        role: CpuOriginalCfgRole,
        actual: &Function,
    ) -> Result<CpuOriginalCfgOccurrenceProof, Diagnostic> {
        let function = self.original_function(authority, emitted_function)?;
        let record = self.functions.get(&emitted_function).ok_or_else(|| {
            error(
                "K001",
                "occurrence names a foreign native function",
                Span::default(),
            )
        })?;
        let block_id = match role {
            CpuOriginalCfgRole::Instruction { block, .. }
            | CpuOriginalCfgRole::Terminal { block } => block,
            CpuOriginalCfgRole::Edge { from, .. } => from,
        };
        let block = actual.blocks.get(block_id.0).ok_or_else(|| {
            error(
                "K001",
                "occurrence names an absent native block",
                Span::default(),
            )
        })?;
        let expected = record.blocks.get(block_id.0).ok_or_else(|| {
            error(
                "K001",
                "occurrence names an unregistered native block",
                Span::default(),
            )
        })?;
        if !record.matches_interface(actual)
            || actual.blocks.len() != record.blocks.len()
            || block.id != block_id
            || expected.parameters != block.parameters
            || expected.instructions != block.instructions.len()
            || !expected.terminator.matches(&block.terminator)
        {
            return Err(error(
                "K001",
                "occurrence block changed its genuine source semantic shape",
                Span::default(),
            ));
        }
        let emission = *record.cfg_origins.get(&role).ok_or_else(|| {
            error(
                "K001",
                "occurrence lacks literal Builder emission provenance",
                Span::default(),
            )
        })?;
        let (constructor, branch) = match role {
            CpuOriginalCfgRole::Instruction { block, index } => {
                let instruction = actual
                    .blocks
                    .get(block.0)
                    .and_then(|block| block.semantic_instructions().nth(index))
                    .ok_or_else(|| {
                        error(
                            "K001",
                            "original semantic instruction is absent",
                            Span::default(),
                        )
                    })?;
                (
                    self.site(emitted_function, block, index, instruction)?,
                    false,
                )
            }
            CpuOriginalCfgRole::Edge { from, arm } => {
                let block = actual.blocks.get(from.0).ok_or_else(|| {
                    error("K001", "original edge block is absent", Span::default())
                })?;
                if arm >= cpu_original_edge_count(&block.terminator) {
                    return Err(error(
                        "K001",
                        "original edge successor slot is absent",
                        Span::default(),
                    ));
                }
                let constructor = if let Terminator::CpuInvoke { operation, .. } = &block.terminator
                {
                    self.site(emitted_function, from, block.instructions.len(), operation)?
                } else {
                    None
                };
                (
                    constructor,
                    matches!(
                        block.terminator,
                        Terminator::Branch { .. } | Terminator::TagSwitch { .. }
                    ),
                )
            }
            CpuOriginalCfgRole::Terminal { block } => {
                let actual_block = actual.blocks.get(block.0).ok_or_else(|| {
                    error("K001", "original terminal block is absent", Span::default())
                })?;
                let constructor =
                    if let Terminator::CpuInvoke { operation, .. } = &actual_block.terminator {
                        self.site(
                            emitted_function,
                            block,
                            actual_block.instructions.len(),
                            operation,
                        )?
                    } else {
                        None
                    };
                (constructor, false)
            }
        };
        let selected_arm = match emission.origin {
            CpuBuilderOrigin::BranchArm { arm, .. } => Some(arm),
            _ => None,
        };
        let origin = match emission.origin {
            CpuBuilderOrigin::Node(node) | CpuBuilderOrigin::BranchArm { node, .. } => {
                let pointer = *record.source_nodes.get(node).ok_or_else(|| {
                    error(
                        "K001",
                        "Builder occurrence lost its exact concrete source node",
                        Span::default(),
                    )
                })?;
                let origin = authority
                    .original_expansion()
                    .node_key(record.source_function, pointer)?;
                if let Some(constructor) = &constructor
                    && !Arc::ptr_eq(origin, &constructor.origin)
                {
                    return Err(error(
                        "K001",
                        "instruction constructor and Builder origin disagree",
                        constructor.span,
                    ));
                }
                let node = CpuOriginalNodeProof {
                    function,
                    origin: Arc::clone(origin),
                    constructor,
                };
                node.original_node()?;
                if let Some(arm) = selected_arm {
                    CpuOriginalCfgOccurrenceKind::Branch { node, arm }
                } else if branch {
                    let CpuOriginalCfgRole::Edge { arm, .. } = role else {
                        unreachable!()
                    };
                    CpuOriginalCfgOccurrenceKind::Branch { node, arm }
                } else {
                    CpuOriginalCfgOccurrenceKind::Node(node)
                }
            }
            CpuBuilderOrigin::Body { body, phase } => {
                if constructor.is_some() {
                    return Err(error(
                        "K001",
                        "lexical body occurrence borrowed a node constructor",
                        Span::default(),
                    ));
                }
                let parent = body
                    .parent
                    .map(|ordinal| {
                        record.source_nodes.get(ordinal).copied().ok_or_else(|| {
                            error(
                                "K001",
                                "Builder body lost its actual concrete parent",
                                Span::default(),
                            )
                        })
                    })
                    .transpose()?;
                let origin = authority.original_expansion().body_key(
                    record.source_function,
                    parent,
                    body.child,
                )?;
                CpuOriginalCfgOccurrenceKind::BlockExit(CpuOriginalBodyProof {
                    function,
                    origin: Arc::clone(origin),
                    phase,
                })
            }
        };
        let physical_span = match role {
            CpuOriginalCfgRole::Instruction { block, index } => {
                actual.blocks[block.0]
                    .semantic_instructions()
                    .nth(index)
                    .ok_or_else(|| {
                        error(
                            "K001",
                            "instruction span lost source occurrence",
                            Span::default(),
                        )
                    })?
                    .span
            }
            CpuOriginalCfgRole::Edge { from: block, .. }
            | CpuOriginalCfgRole::Terminal { block } => match &actual.blocks[block.0].terminator {
                Terminator::CpuInvoke { operation, .. } => operation.span,
                Terminator::Trap { span } => *span,
                _ => match &origin {
                    CpuOriginalCfgOccurrenceKind::Node(node)
                    | CpuOriginalCfgOccurrenceKind::Branch { node, .. } => node.span()?,
                    CpuOriginalCfgOccurrenceKind::BlockExit(body) => body.span()?,
                },
            },
        };
        Ok(CpuOriginalCfgOccurrenceProof {
            registry: self.clone(),
            function: emitted_function,
            role,
            emission,
            origin,
            physical_span,
        })
    }
}

fn cpu_original_edge_count(terminator: &Terminator) -> usize {
    match terminator {
        Terminator::CpuInvoke {
            normal, cancelled, ..
        } => 2 + usize::from(normal.is_some()) + usize::from(cancelled.is_some()),
        Terminator::Jump(_) => 1,
        Terminator::Branch { .. } => 2,
        Terminator::TagSwitch { cases, .. } => cases.len(),
        Terminator::Return(_) | Terminator::Trap { .. } | Terminator::CpuFailure { .. } => 0,
    }
}
impl Builder<'_> {
    fn cpu_cfg_origin(&self) -> CpuBuilderOrigin {
        if let Some(origin) = self.cpu_terminator_origin {
            return origin;
        }
        if !self.cpu_cleanup
            && self.cpu_body_phase == CpuOriginalBodyPhase::Active
            && let Some(node) = self.cpu_current_node
        {
            return CpuBuilderOrigin::Node(node);
        }
        CpuBuilderOrigin::Body {
            body: self.cpu_active_body,
            phase: self.cpu_body_phase,
        }
    }
    fn cpu_record_cfg_occurrence(
        &mut self,
        role: CpuOriginalCfgRole,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.cpu.is_none() {
            return Ok(());
        }
        let origin = self.cpu_cfg_origin();
        let ordinal = self.cpu_next_cfg_ordinal;
        let next = ordinal
            .checked_add(1)
            .ok_or_else(|| error("K900", "CPU canonical occurrence ordinal exhausted", span))?;
        self.mapping_budget.charge(
            1,
            std::mem::size_of::<(CpuOriginalCfgRole, CpuCfgEmission)>().saturating_add(64),
            span,
        )?;
        if self
            .cpu_cfg_origins
            .insert(role, CpuCfgEmission { ordinal, origin })
            .is_some()
        {
            return Err(error(
                "K001",
                "canonical Builder overwrote original CFG occurrence",
                span,
            ));
        }
        self.cpu_next_cfg_ordinal = next;
        Ok(())
    }
    fn terminate(&mut self, term: Terminator) -> Result<(), Diagnostic> {
        if self.blocks[self.current.0].terminator.is_some() {
            return Err(error(
                "K001",
                "lowering overwrote block terminator",
                Span::default(),
            ));
        }
        let span = match &term {
            Terminator::CpuInvoke { operation, .. } => operation.span,
            Terminator::Trap { span } => *span,
            _ => Span::default(),
        };
        if matches!(term, Terminator::CpuInvoke { .. }) {
            self.cpu_record_cfg_occurrence(
                CpuOriginalCfgRole::Instruction {
                    block: self.current,
                    index: self.blocks[self.current.0].instructions.len(),
                },
                span,
            )?;
        }
        self.cpu_record_cfg_occurrence(
            CpuOriginalCfgRole::Terminal {
                block: self.current,
            },
            span,
        )?;
        for arm in 0..cpu_original_edge_count(&term) {
            self.cpu_record_cfg_occurrence(
                CpuOriginalCfgRole::Edge {
                    from: self.current,
                    arm,
                },
                span,
            )?;
        }
        self.blocks[self.current.0].terminator = Some(term);
        Ok(())
    }
    /// CPU bottom-profile preparation of one source node; `false` when absent.
    #[inline(never)]
    fn lower_node_prepared(
        &mut self,
        node: &ast::Node,
        node_id: Option<usize>,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
    ) -> Result<bool, Diagnostic> {
        if self.cpu_bottom.is_some() {
            self.cpu_bottom_prepare(node, node_id, stack, locals)
        } else {
            Ok(false)
        }
    }
    fn lower_original_child(
        &mut self,
        owner: &ast::Node,
        child: CpuAstChild,
        nodes: &[ast::Node],
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
        depth: usize,
    ) -> Result<bool, Diagnostic> {
        if self.cpu.is_none() {
            return self.lower_block(nodes, stack, locals, depth);
        }
        let (previous, phase) = self.enter_original_child(owner, child, nodes)?;
        let result = self.lower_block(nodes, stack, locals, depth);
        self.cpu_active_body = previous;
        self.cpu_body_phase = phase;
        result
    }
    #[inline(never)]
    fn enter_original_child(
        &mut self,
        owner: &ast::Node,
        child: CpuAstChild,
        nodes: &[ast::Node],
    ) -> Result<(CpuBuilderBody, CpuOriginalBodyPhase), Diagnostic> {
        if !std::ptr::eq(child.body(owner)?.as_slice(), nodes) {
            return Err(error(
                "K001",
                "canonical child caller passed another actual AST body",
                owner.span,
            ));
        }
        let parent = self
            .node_ids
            .and_then(|ids| ids.get(&(owner as *const ast::Node as usize)))
            .copied()
            .ok_or_else(|| {
                error(
                    "K001",
                    "canonical child owner has no actual source identity",
                    owner.span,
                )
            })?;
        self.cpu_bind_child_lexical_body(parent, child, owner.span)?;
        let previous = self.cpu_active_body;
        let phase = self.cpu_body_phase;
        self.cpu_active_body = CpuBuilderBody {
            parent: Some(parent),
            child: Some(child),
        };
        self.cpu_body_phase = CpuOriginalBodyPhase::Active;
        Ok((previous, phase))
    }
    fn cpu_match_child(node: &ast::Node, index: usize) -> Result<CpuAstChild, Diagnostic> {
        match &node.kind {
            NodeKind::Cpu(ast::CpuOperation::Match { arms, .. }) if index < arms.len() => {
                Ok(CpuAstChild::CpuArm(index))
            }
            NodeKind::VariantMatch { arms, .. } if index < arms.len() => {
                Ok(CpuAstChild::VariantArm(index))
            }
            NodeKind::SharedMatch { .. } if index == 0 => Ok(CpuAstChild::SharedSuccess),
            NodeKind::SharedMatch { .. } if index == 1 => Ok(CpuAstChild::SharedFailure),
            _ => Err(error(
                "K001",
                "canonical match arm lost its actual AST child",
                node.span,
            )),
        }
    }
}

impl CpuSemanticFunction {
    fn bind_original_cfg(
        &mut self,
        mapping: &SourceFunction<'_>,
        source_function: usize,
        origins: &BTreeMap<CpuOriginalCfgRole, CpuCfgEmission>,
        function: &Function,
        authority: &crate::check::CpuSourceAuthority<'_>,
        budget: &mut SourceMappingBudget,
    ) -> Result<(), Diagnostic> {
        let expansion = authority.original_expansion();
        budget.charge(
            mapping.nodes.len(),
            mapping
                .nodes
                .len()
                .saturating_mul(std::mem::size_of::<usize>()),
            mapping.function.span,
        )?;
        self.source_nodes = mapping
            .nodes
            .iter()
            .map(|node| *node as *const ast::Node as usize)
            .collect();
        expansion.body(source_function, None, None)?;
        for node in &mapping.nodes {
            expansion.node(source_function, node)?;
            crate::generics::cpu_for_each_child(&node.kind, |child, _| {
                budget.charge(1, 0, node.span)?;
                expansion.body(source_function, Some(node), Some(child))?;
                Ok(())
            })?;
        }
        let mut required = 0usize;
        for block in &function.blocks {
            for (index, _) in block.semantic_instructions().enumerate() {
                let role = CpuOriginalCfgRole::Instruction {
                    block: block.id,
                    index,
                };
                self.require_original_cfg(origins, role, authority, mapping.function.span)?;
                required = required.checked_add(1).ok_or_else(|| {
                    error(
                        "K900",
                        "CPU occurrence inventory overflow",
                        mapping.function.span,
                    )
                })?;
            }
            self.require_original_cfg(
                origins,
                CpuOriginalCfgRole::Terminal { block: block.id },
                authority,
                mapping.function.span,
            )?;
            required = required.checked_add(1).ok_or_else(|| {
                error(
                    "K900",
                    "CPU occurrence inventory overflow",
                    mapping.function.span,
                )
            })?;
            for arm in 0..cpu_original_edge_count(&block.terminator) {
                self.require_original_cfg(
                    origins,
                    CpuOriginalCfgRole::Edge {
                        from: block.id,
                        arm,
                    },
                    authority,
                    mapping.function.span,
                )?;
                required = required.checked_add(1).ok_or_else(|| {
                    error(
                        "K900",
                        "CPU occurrence inventory overflow",
                        mapping.function.span,
                    )
                })?;
            }
        }
        if origins.len() != required {
            return Err(error(
                "K001",
                "Builder provenance contains stale or missing CFG occurrences",
                mapping.function.span,
            ));
        }
        budget.charge(
            required,
            required.saturating_mul(128),
            mapping.function.span,
        )?;
        self.cfg_origins = origins.clone();
        self.constructor_sites.clear();
        for (&site, instruction) in &self.instructions {
            if let Some(constructor) = &instruction.constructor {
                self.constructor_sites
                    .entry(constructor.clone())
                    .or_insert(site);
            }
        }
        Ok(())
    }
    fn require_original_cfg(
        &self,
        origins: &BTreeMap<CpuOriginalCfgRole, CpuCfgEmission>,
        role: CpuOriginalCfgRole,
        authority: &crate::check::CpuSourceAuthority<'_>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let emission = origins.get(&role).ok_or_else(|| {
            error(
                "K001",
                "CFG occurrence was not emitted by canonical Builder",
                span,
            )
        })?;
        let expansion = authority.original_expansion();
        match emission.origin {
            CpuBuilderOrigin::Node(node) | CpuBuilderOrigin::BranchArm { node, .. } => {
                let pointer = *self
                    .source_nodes
                    .get(node)
                    .ok_or_else(|| error("K001", "Builder source node is absent", span))?;
                expansion.node_key(self.source_function, pointer)?;
            }
            CpuBuilderOrigin::Body { body, .. } => {
                let parent = body
                    .parent
                    .map(|node| {
                        self.source_nodes.get(node).copied().ok_or_else(|| {
                            error("K001", "Builder source body parent is absent", span)
                        })
                    })
                    .transpose()?;
                expansion.body_key(self.source_function, parent, body.child)?;
            }
        }
        Ok(())
    }
}

impl crate::ownership::CpuWholeCallAlpha for Value {
    fn cpu_alpha(
        &mut self,
        io: &mut crate::ownership::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), crate::ownership::CursorError> {
        io.atom(self)
    }
    fn cpu_alpha_copy_cost(&self) -> Result<(usize, usize), crate::ownership::CursorError> {
        Ok((1, std::mem::size_of::<Self>()))
    }
}

impl crate::ownership::CpuWholeCallAlpha for CpuOriginalCfgOccurrenceProof {
    fn cpu_alpha(
        &mut self,
        io: &mut crate::ownership::CpuWholeCallAlphaIo<'_>,
    ) -> Result<(), crate::ownership::CursorError> {
        io.atom(self)
    }
    fn cpu_alpha_copy_cost(&self) -> Result<(usize, usize), crate::ownership::CursorError> {
        Ok((1, std::mem::size_of::<Self>()))
    }
}

impl<'a> SourceFunction<'a> {
    #[allow(clippy::too_many_arguments)]
    fn find_cpu_continuation(
        nodes: &'a [ast::Node],
        target: &'a ast::Node,
        include_node: bool,
        owner: Option<(&'a ast::Node, CpuContinuationKind)>,
        child: Option<CpuAstChild>,
        frames: &mut Vec<CpuContinuationFrame<'a>>,
        budget: &mut SourceMappingBudget,
        depth: usize,
    ) -> Result<bool, Diagnostic> {
        if depth >= budget.max_depth {
            return Err(error(
                "K900",
                "CPU continuation nesting exhausted",
                target.span,
            ));
        }
        for (index, node) in nodes.iter().enumerate() {
            budget.charge(1, 0, node.span)?;
            let direct = std::ptr::eq(node, target);
            let found = if direct {
                true
            } else {
                let mut descend = |body: &'a [ast::Node], kind, edge| {
                    Self::find_cpu_continuation(
                        body,
                        target,
                        include_node,
                        Some((node, kind)),
                        Some(edge),
                        frames,
                        budget,
                        depth + 1,
                    )
                };
                match &node.kind {
                    NodeKind::Cpu(ast::CpuOperation::Scope { body, .. }) => {
                        descend(body, CpuContinuationKind::CpuScope, CpuAstChild::Scope)?
                    }
                    NodeKind::Cpu(ast::CpuOperation::Match { arms, .. }) => {
                        let mut found = false;
                        for (index, body) in arms.iter().enumerate() {
                            if descend(
                                body,
                                CpuContinuationKind::Block,
                                CpuAstChild::CpuArm(index),
                            )? {
                                found = true;
                                break;
                            }
                        }
                        found
                    }
                    NodeKind::If {
                        then_body,
                        else_body,
                    } => {
                        descend(then_body, CpuContinuationKind::Block, CpuAstChild::Then)?
                            || descend(else_body, CpuContinuationKind::Block, CpuAstChild::Else)?
                    }
                    NodeKind::SharedMatch {
                        success_body,
                        failure_body,
                        ..
                    } => {
                        descend(
                            success_body,
                            CpuContinuationKind::Block,
                            CpuAstChild::SharedSuccess,
                        )? || descend(
                            failure_body,
                            CpuContinuationKind::Block,
                            CpuAstChild::SharedFailure,
                        )?
                    }
                    NodeKind::VariantMatch { arms, .. } => {
                        let mut found = false;
                        for (index, (_, body)) in arms.iter().enumerate() {
                            if descend(
                                body,
                                CpuContinuationKind::Block,
                                CpuAstChild::VariantArm(index),
                            )? {
                                found = true;
                                break;
                            }
                        }
                        found
                    }
                    NodeKind::FieldWith { body, .. } => descend(
                        body,
                        CpuContinuationKind::Projection,
                        CpuAstChild::FieldBody,
                    )?,
                    NodeKind::OctetWith { body, .. } => descend(
                        body,
                        CpuContinuationKind::Projection,
                        CpuAstChild::OctetBody,
                    )?,
                    NodeKind::While { condition, body } => {
                        descend(
                            condition,
                            CpuContinuationKind::WhileCondition,
                            CpuAstChild::Condition,
                        )? || descend(body, CpuContinuationKind::WhileBody, CpuAstChild::LoopBody)?
                    }
                    _ => false,
                }
            };
            if found {
                budget.charge(
                    1,
                    std::mem::size_of::<CpuContinuationFrame<'a>>(),
                    node.span,
                )?;
                frames.push(CpuContinuationFrame {
                    nodes,
                    resume: if direct && include_node {
                        index
                    } else {
                        index + 1
                    },
                    owner,
                    child,
                });
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn original_continuation_body(
        &self,
        frame: &CpuContinuationFrame<'_>,
    ) -> Result<CpuBuilderBody, Diagnostic> {
        match (frame.owner, frame.child) {
            (None, None) => {
                if !std::ptr::eq(frame.nodes, self.function.body.as_slice()) {
                    return Err(error(
                        "K001",
                        "root continuation lost its actual declaration body",
                        self.function.span,
                    ));
                }
                Ok(CpuBuilderBody::root())
            }
            (Some((owner, _)), Some(child)) => {
                if !std::ptr::eq(child.body(owner)?.as_slice(), frame.nodes) {
                    return Err(error(
                        "K001",
                        "continuation lost its exact original child selection",
                        owner.span,
                    ));
                }
                Ok(CpuBuilderBody {
                    parent: Some(self.node_id(owner)?),
                    child: Some(child),
                })
            }
            _ => Err(error(
                "K001",
                "continuation owner and actual AST child disagree",
                self.function.span,
            )),
        }
    }
}

fn copy_original_cfg_fragment(
    base: &Function,
    end: (BlockId, usize),
    ids: &BTreeMap<BlockId, BlockId>,
    source: &BTreeMap<CpuOriginalCfgRole, CpuCfgEmission>,
    budget: &mut SourceMappingBudget,
    span: Span,
) -> Result<BTreeMap<CpuOriginalCfgRole, CpuCfgEmission>, Diagnostic> {
    let mut result = BTreeMap::new();
    let mut retain = |old: CpuOriginalCfgRole, new: CpuOriginalCfgRole| -> Result<(), Diagnostic> {
        let emission = *source.get(&old).ok_or_else(|| {
            error(
                "K001",
                "canonical cleanup copier lost literal source occurrence provenance",
                span,
            )
        })?;
        budget.charge(
            1,
            std::mem::size_of::<(CpuOriginalCfgRole, CpuCfgEmission)>().saturating_add(64),
            span,
        )?;
        if result.insert(new, emission).is_some() {
            return Err(error(
                "K001",
                "canonical cleanup copier duplicated source occurrence provenance",
                span,
            ));
        }
        Ok(())
    };
    for (&old, &new) in ids {
        let original = base
            .blocks
            .get(old.0)
            .filter(|block| block.id == old)
            .ok_or_else(|| {
                error(
                    "K001",
                    "canonical provenance clone names foreign block",
                    span,
                )
            })?;
        let limit = if old == end.0 {
            end.1
        } else {
            original.instructions.len()
        };
        if limit > original.instructions.len() {
            return Err(error(
                "K001",
                "canonical provenance clone exceeds original instruction phase",
                span,
            ));
        }
        let count = limit
            .checked_add(usize::from(
                old != end.0 && matches!(original.terminator, Terminator::CpuInvoke { .. }),
            ))
            .ok_or_else(|| error("K900", "canonical occurrence clone count overflow", span))?;
        for index in 0..count {
            retain(
                CpuOriginalCfgRole::Instruction { block: old, index },
                CpuOriginalCfgRole::Instruction { block: new, index },
            )?;
        }
        if old != end.0 {
            retain(
                CpuOriginalCfgRole::Terminal { block: old },
                CpuOriginalCfgRole::Terminal { block: new },
            )?;
            for arm in 0..cpu_original_edge_count(&original.terminator) {
                retain(
                    CpuOriginalCfgRole::Edge { from: old, arm },
                    CpuOriginalCfgRole::Edge { from: new, arm },
                )?;
            }
        }
    }
    Ok(result)
}

impl CpuSemanticRegistry {
    fn retained_original_cfg(
        &self,
        function: usize,
    ) -> Result<&BTreeMap<CpuOriginalCfgRole, CpuCfgEmission>, Diagnostic> {
        self.functions
            .get(&function)
            .map(|function| &function.cfg_origins)
            .ok_or_else(|| {
                error(
                    "K001",
                    "omitted Builder lost original native occurrence inventory",
                    Span::default(),
                )
            })
    }
}

impl Builder<'_> {
    fn cpu_register_lexical_body(
        &mut self,
        boundary: CpuLexicalBoundary,
        body: CpuBuilderBody,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.cpu.is_none() {
            return Ok(());
        }
        self.mapping_budget.charge(
            1,
            if self.cpu_lexical_origins.contains_key(&boundary) {
                0
            } else {
                std::mem::size_of::<(CpuLexicalBoundary, CpuBuilderBody)>().saturating_add(64)
            },
            span,
        )?;
        if self
            .cpu_lexical_origins
            .get(&boundary)
            .is_some_and(|known| *known != body)
        {
            return Err(error(
                "K001",
                "lexical cleanup boundary changed its actual original body",
                span,
            ));
        }
        self.cpu_lexical_origins.insert(boundary, body);
        Ok(())
    }
    fn cpu_bind_child_lexical_body(
        &mut self,
        parent: usize,
        child: CpuAstChild,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let body = CpuBuilderBody {
            parent: Some(parent),
            child: Some(child),
        };
        if let Some(boundary) = self.cpu_lexical_stack.last().copied() {
            let owns = match boundary {
                CpuLexicalBoundary::Scope { node, .. } => {
                    node == parent && child == CpuAstChild::Scope
                }
                CpuLexicalBoundary::Projection { node, .. } => {
                    node == parent
                        && matches!(child, CpuAstChild::FieldBody | CpuAstChild::OctetBody)
                }
                CpuLexicalBoundary::Function | CpuLexicalBoundary::Block { .. } => false,
            };
            if owns {
                self.cpu_register_lexical_body(boundary, body, span)?;
            }
        }
        Ok(())
    }
}

impl Builder<'_> {
    fn terminate_original_child(
        &mut self,
        term: Terminator,
        owner: &ast::Node,
        child: CpuAstChild,
    ) -> Result<(), Diagnostic> {
        if self.cpu.is_none() {
            return self.terminate(term);
        }
        child.body(owner)?; // Real typed child, including the actual empty Vec.
        let parent = self
            .node_ids
            .and_then(|ids| ids.get(&(owner as *const ast::Node as usize)))
            .copied()
            .ok_or_else(|| {
                error(
                    "K001",
                    "canonical exit lost original child owner",
                    owner.span,
                )
            })?;
        let previous = self.cpu_terminator_origin;
        self.cpu_terminator_origin = Some(CpuBuilderOrigin::Body {
            body: CpuBuilderBody {
                parent: Some(parent),
                child: Some(child),
            },
            phase: CpuOriginalBodyPhase::LexicalExit,
        });
        let result = self.terminate(term);
        self.cpu_terminator_origin = previous;
        result
    }
    fn terminate_original_branch_arm(
        &mut self,
        term: Terminator,
        owner: &ast::Node,
        arm: usize,
    ) -> Result<(), Diagnostic> {
        if self.cpu.is_none() {
            return self.terminate(term);
        }
        if !matches!(owner.kind, NodeKind::While { .. }) || arm > 1 {
            return Err(error(
                "K001",
                "canonical synthetic loop-arm exit has no original loop",
                owner.span,
            ));
        }
        let node = self
            .node_ids
            .and_then(|ids| ids.get(&(owner as *const ast::Node as usize)))
            .copied()
            .ok_or_else(|| {
                error(
                    "K001",
                    "canonical loop-arm exit lost original node",
                    owner.span,
                )
            })?;
        let previous = self.cpu_terminator_origin;
        self.cpu_terminator_origin = Some(CpuBuilderOrigin::BranchArm { node, arm });
        let result = self.terminate(term);
        self.cpu_terminator_origin = previous;
        result
    }
    fn terminate_if_arm_exit(
        &mut self,
        term: Terminator,
        owner: &ast::Node,
        arm: usize,
    ) -> Result<(), Diagnostic> {
        match (&owner.kind, arm) {
            (NodeKind::If { .. }, 0) => {
                self.terminate_original_child(term, owner, CpuAstChild::Then)
            }
            (NodeKind::If { .. }, 1) => {
                self.terminate_original_child(term, owner, CpuAstChild::Else)
            }
            (NodeKind::While { .. }, 0) => self.terminate_original_branch_arm(term, owner, arm),
            (NodeKind::While { .. }, 1) => self.terminate_original_branch_arm(term, owner, arm),
            _ => Err(error(
                "K001",
                "canonical merge exit lost exact original arm",
                owner.span,
            )),
        }
    }
}
impl CpuOriginalCfgOccurrenceProof {}

#[derive(Clone, Copy, Debug)]
pub(crate) enum CpuOriginalCfgTerminatorRef<'a> {
    Invoke {
        operation: &'a Instruction,
        normal: Option<&'a Edge>,
        failed: &'a Edge,
        cancelled: Option<&'a Edge>,
        domain: &'a Edge,
    },
    Other(&'a Terminator),
}
impl CpuOriginalCfgOccurrenceProof {
    pub(crate) fn emitted_function(&self) -> usize {
        self.function
    }
    pub(crate) fn instruction(&self) -> Option<&Instruction> {
        let CpuOriginalCfgRole::Instruction { block, index } = self.role else {
            return None;
        };
        let record = self
            .registry
            .functions
            .get(&self.function)?
            .instructions
            .get(&(block, index))?;
        Some(
            self.registry
                .folds
                .get(&(self.function, block, index))
                .unwrap_or(&record.instruction),
        )
    }
    pub(crate) fn terminator(&self) -> Option<CpuOriginalCfgTerminatorRef<'_>> {
        let block = match self.role {
            CpuOriginalCfgRole::Instruction { .. } => return None,
            CpuOriginalCfgRole::Edge { from, .. } => from,
            CpuOriginalCfgRole::Terminal { block } => block,
        };
        let function = self.registry.functions.get(&self.function)?;
        let expected = function.blocks.get(block.0)?;
        Some(match &expected.terminator {
            CpuSemanticTerminator::Invoke {
                normal,
                failed,
                cancelled,
                domain,
            } => {
                let site = (block, expected.instructions);
                let record = function.instructions.get(&site)?;
                let operation = self
                    .registry
                    .folds
                    .get(&(self.function, block, expected.instructions))
                    .unwrap_or(&record.instruction);
                CpuOriginalCfgTerminatorRef::Invoke {
                    operation,
                    normal: normal.as_ref(),
                    failed,
                    cancelled: cancelled.as_ref(),
                    domain,
                }
            }
            CpuSemanticTerminator::Other(terminator) => {
                CpuOriginalCfgTerminatorRef::Other(terminator)
            }
        })
    }
    pub(crate) fn edge(&self) -> Option<&Edge> {
        let CpuOriginalCfgRole::Edge { arm, .. } = self.role else {
            return None;
        };
        match self.terminator()? {
            CpuOriginalCfgTerminatorRef::Invoke {
                normal,
                failed,
                cancelled,
                domain,
                ..
            } => {
                let mut index = arm;
                if let Some(edge) = normal {
                    if index == 0 {
                        return Some(edge);
                    }
                    index -= 1;
                }
                if index == 0 {
                    return Some(failed);
                }
                index -= 1;
                if let Some(edge) = cancelled {
                    if index == 0 {
                        return Some(edge);
                    }
                    index -= 1;
                }
                (index == 0).then_some(domain)
            }
            CpuOriginalCfgTerminatorRef::Other(Terminator::Jump(edge)) => {
                (arm == 0).then_some(edge)
            }
            CpuOriginalCfgTerminatorRef::Other(Terminator::Branch {
                then_edge,
                else_edge,
                ..
            }) => match arm {
                0 => Some(then_edge),
                1 => Some(else_edge),
                _ => None,
            },
            CpuOriginalCfgTerminatorRef::Other(Terminator::TagSwitch { cases, .. }) => {
                cases.get(arm).map(|(_, edge)| edge)
            }
            CpuOriginalCfgTerminatorRef::Other(
                Terminator::CpuInvoke { .. }
                | Terminator::Return(_)
                | Terminator::Trap { .. }
                | Terminator::CpuFailure { .. },
            ) => None,
        }
    }
}

impl CpuSemanticRegistry {
    pub(crate) fn validate_exact_semantic_program(
        &self,
        program: &Program,
        budget: &mut crate::ownership::CursorBudget,
    ) -> Result<(), Diagnostic> {
        self.validate_program(program)?;
        for (function, graph) in program.functions.iter().enumerate() {
            for block in &graph.blocks {
                budget
                    .charge_metadata(1, 0, 0)
                    .map_err(|cause| error(cause.code, cause.message, Span::default()))?;
                for (index, instruction) in block.semantic_instructions().enumerate() {
                    budget
                        .charge_metadata(1, 0, 0)
                        .map_err(|cause| error(cause.code, cause.message, instruction.span))?;
                    self.site(function, block.id, index, instruction)?;
                }
            }
        }
        Ok(())
    }
}
impl VerifiedProgram {
    pub(crate) fn bind_cpu_omitted_evidence(
        &mut self,
        evidence: crate::resources::CpuOmittedSourceEvidence,
        budget: &mut crate::ownership::CursorBudget,
    ) -> Result<(), Diagnostic> {
        if !self.program.profile.is_cpu() || self.cpu_omitted_evidence.is_some() {
            return Err(error(
                "K006",
                "CPU omitted observation evidence requires one original CPU binding",
                Span::default(),
            ));
        }
        let authority = self.cpu_source.as_ref().ok_or_else(|| {
            error(
                "K006",
                "CPU omitted observation evidence requires retained original source",
                Span::default(),
            )
        })?;
        let registry = self.cpu_semantics.as_ref().ok_or_else(|| {
            error(
                "K006",
                "CPU omitted observation evidence requires canonical source semantic registry",
                Span::default(),
            )
        })?;
        registry.validate_authority(&authority.authority())?;
        if !evidence.matches_original(&self.program, registry, budget)? {
            return Err(error(
                "K006",
                "CPU omitted observation evidence belongs to another actual semantic snapshot",
                Span::default(),
            ));
        }
        evidence
            .validate_retained(budget)
            .map_err(|cause| error(cause.code, cause.message, Span::default()))?;
        self.cpu_omitted_evidence = Some(evidence);
        Ok(())
    }
}
