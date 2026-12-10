use crate::source::Span;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Type {
    I64,
    I32,
    Bool,
    F32,
    F64,
    BufferI64,
    /// Untrusted program-local descriptor index; resolve through its sealed context.
    Defined(usize),
}

impl Type {
    /// Closed primitive properties. Defined references require a checked
    /// TypeContext query; these helpers grant them no capabilities.
    pub const fn capabilities(self) -> crate::type_context::Capabilities {
        crate::type_context::primitive_capabilities(self)
    }
    pub const fn is_copy(self) -> bool {
        self.capabilities().copy
    }
    pub const fn is_integer(self) -> bool {
        self.capabilities().integer
    }
    pub const fn is_numeric(self) -> bool {
        self.capabilities().numeric
    }
    /// The current scalar ABI family, independently of Copy capabilities.
    pub const fn is_scalar(self) -> bool {
        matches!(
            self,
            Self::I64 | Self::I32 | Self::Bool | Self::F32 | Self::F64
        )
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Self::Defined(index) = self {
            return write!(f, "type#{index}");
        }
        f.write_str(match self {
            Self::I64 => "i64",
            Self::I32 => "i32",
            Self::Bool => "bool",
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::BufferI64 => "Buffer<i64>",
            Self::Defined(_) => unreachable!(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Literal {
    I64(i64),
    I32(i32),
    Bool(bool),
    F32(f32),
    F64(f64),
}

impl Literal {
    pub fn ty(self) -> Type {
        match self {
            Self::I64(_) => Type::I64,
            Self::I32(_) => Type::I32,
            Self::Bool(_) => Type::Bool,
            Self::F32(_) => Type::F32,
            Self::F64(_) => Type::F64,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FunctionKind {
    Fn,
    Word,
    ExternC,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ParameterMode {
    Copy,
    In,
    InOut,
    Take,
}

/// An untrusted program-local reference into the separate control-sort table.
/// Only source-bound checking can authenticate the referenced interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ControlRef(pub usize);

/// A source-local control expression, never a generic data argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ControlExprRef(pub usize);

/// Function and operand sorts. `Type` remains the closed data vocabulary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InterfaceSort {
    Data(Type),
    Control(ControlRef),
}

impl InterfaceSort {
    pub const fn data(self) -> Option<Type> {
        match self {
            Self::Data(ty) => Some(ty),
            Self::Control(_) => None,
        }
    }

    /// Primitive-only data facts; defined data requires a checked TypeContext.
    /// Raw control references grant no capabilities.
    pub const fn is_copy(self) -> bool {
        matches!(self, Self::Data(ty) if ty.is_copy())
    }

    pub const fn is_numeric(self) -> bool {
        matches!(self, Self::Data(ty) if ty.is_numeric())
    }

    pub const fn is_integer(self) -> bool {
        matches!(self, Self::Data(ty) if ty.is_integer())
    }

    pub const fn is_scalar(self) -> bool {
        matches!(self, Self::Data(ty) if ty.is_scalar())
    }
}

impl From<Type> for InterfaceSort {
    fn from(ty: Type) -> Self {
        Self::Data(ty)
    }
}

impl fmt::Display for InterfaceSort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Data(ty) => fmt::Display::fmt(ty, f),
            Self::Control(ControlRef(index)) => write!(f, "control#{index}"),
        }
    }
}

/// Symbolic interfaces preserve controls without widening `TypeExpr`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum InterfaceExpr {
    Data(TypeExpr),
    Control(ControlExprRef),
}

impl InterfaceExpr {
    pub const fn data(self) -> Option<TypeExpr> {
        match self {
            Self::Data(ty) => Some(ty),
            Self::Control(_) => None,
        }
    }
}

impl From<TypeExpr> for InterfaceExpr {
    fn from(ty: TypeExpr) -> Self {
        Self::Data(ty)
    }
}

/// Written worker selection; a name or descriptor alone grants no authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerReference {
    pub callee: String,
    pub type_arguments: Vec<Type>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerReferenceExpr {
    pub callee: String,
    pub type_arguments: Vec<TypeExpr>,
    pub span: Span,
}

/// Raw control descriptions resolve separately from ordinary data descriptors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlType {
    Task(WorkerReference),
    TaskSpawn(WorkerReference),
    TaskOutcome(WorkerReference),
    Sender(Type),
    Receiver(Type),
    ChannelSend(Type),
    ChannelReceive(Type),
    TaskError,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlExpr {
    Task(WorkerReferenceExpr),
    TaskSpawn(WorkerReferenceExpr),
    TaskOutcome(WorkerReferenceExpr),
    Sender(TypeExpr),
    Receiver(TypeExpr),
    ChannelSend(TypeExpr),
    ChannelReceive(TypeExpr),
    TaskError,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Parameter {
    pub name: String,
    pub ty: InterfaceSort,
    pub span: Span,
    pub mode: ParameterMode,
}

/// Tagged input-relative projection. A payload step is never a record-field ordinal.
/// Current executable profiles admit record fields only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LoanPathStep {
    RecordField(usize),
    SharedPayload {
        family: crate::type_context::SharedHandleFamily,
    },
}

/// Normalized input-relative authority for one borrowed output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultLoan {
    pub input: usize,
    pub path: Vec<LoanPathStep>,
    pub mode: ParameterMode,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    pub name: String,
    pub kind: FunctionKind,
    pub params: Vec<Parameter>,
    pub inputs: Vec<InterfaceSort>,
    pub outputs: Vec<InterfaceSort>,
    pub input_modes: Vec<ParameterMode>,
    pub result_loans: Vec<Option<ResultLoan>>,
    pub body: Block,
    pub span: Span,
    pub signature_origin: SignatureOrigin,
    pub declared_effects: Option<crate::effects::EffectSet>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignatureOrigin {
    Explicit,
    Inferred,
    Specialized,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeDeclarationOrigin {
    pub name: String,
    pub ty: Type,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub types: crate::type_context::RawTypeTable,
    pub controls: Vec<ControlType>,
    pub type_origins: Vec<TypeDeclarationOrigin>,
    pub functions: Vec<Function>,
}

/// Source-only declarations. Generic expressions must be elaborated before
/// entering the concrete Program/KIR certificate boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceProgram {
    pub constructors: crate::constructors::Catalogue,
    pub profile: crate::check::LanguageProfile,
    pub types: crate::type_context::RawTypeTable,
    pub controls: Vec<ControlType>,
    pub control_expressions: Vec<ControlExpr>,
    pub type_origins: Vec<TypeDeclarationOrigin>,
    pub declarations: Vec<Declaration>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Declaration {
    Function(Function),
    GenericWord(GenericWord),
}

#[derive(Clone, Debug, PartialEq)]
pub struct GenericWord {
    pub name: String,
    pub binders: Vec<TypeParameter>,
    pub inputs: Vec<InterfaceExpr>,
    pub outputs: Vec<InterfaceExpr>,
    pub input_modes: Vec<ParameterMode>,
    pub result_loans: Vec<Option<ResultLoan>>,
    pub declared_effects: crate::effects::EffectSet,
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeParameter {
    pub name: String,
    pub bounds: CapabilitySet,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TypeConstraint {
    Copy,
    Numeric,
    Integer,
    Transfer,
    Share,
}

impl TypeConstraint {
    pub const ALL: [Self; 5] = [
        Self::Copy,
        Self::Numeric,
        Self::Integer,
        Self::Transfer,
        Self::Share,
    ];
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "Copy" => Self::Copy,
            "Numeric" => Self::Numeric,
            "Integer" => Self::Integer,
            "Transfer" => Self::Transfer,
            "Share" => Self::Share,
            _ => return None,
        })
    }
}

/// Normalized capability conjunction. Integer implies Numeric and Copy only.
/// Private bits prevent invalid or non-normalized AST bounds.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct CapabilitySet(u8);

impl CapabilitySet {
    pub const EMPTY: Self = Self(0);
    pub const fn single(bound: TypeConstraint) -> Self {
        Self(match bound {
            TypeConstraint::Copy => 1,
            TypeConstraint::Numeric => 3,
            TypeConstraint::Integer => 7,
            TypeConstraint::Transfer => 8,
            TypeConstraint::Share => 16,
        })
    }
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    pub const fn implies(self, required: Self) -> bool {
        self.0 & required.0 == required.0
    }
    pub const fn contains(self, bound: TypeConstraint) -> bool {
        self.implies(Self::single(bound))
    }
    pub const fn bits(self) -> u8 {
        self.0
    }
    /// Exact old-profile contracts, not an arbitrary strongest-bound choice.
    pub const fn legacy_constraint(self) -> Option<TypeConstraint> {
        match self.0 {
            1 => Some(TypeConstraint::Copy),
            3 => Some(TypeConstraint::Numeric),
            7 => Some(TypeConstraint::Integer),
            _ => None,
        }
    }
    pub const fn satisfied_by(self, caps: crate::type_context::Capabilities) -> bool {
        (!self.contains(TypeConstraint::Copy) || caps.copy)
            && (!self.contains(TypeConstraint::Numeric) || caps.numeric)
            && (!self.contains(TypeConstraint::Integer) || caps.integer)
            && (!self.contains(TypeConstraint::Transfer) || caps.transfer)
            && (!self.contains(TypeConstraint::Share) || caps.share)
    }
    /// Minimal canonical facts, omitting implied Copy/Numeric pairs.
    pub fn facts(self) -> impl Iterator<Item = TypeConstraint> {
        TypeConstraint::ALL.into_iter().filter(move |bound| {
            self.contains(*bound)
                && match bound {
                    TypeConstraint::Copy => !self.contains(TypeConstraint::Numeric),
                    TypeConstraint::Numeric => !self.contains(TypeConstraint::Integer),
                    _ => true,
                }
        })
    }
}

impl fmt::Debug for CapabilitySet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(bound) = self.legacy_constraint() {
            return fmt::Debug::fmt(&bound, f);
        }
        f.debug_set().entries(self.facts()).finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TypeExpr {
    Application(usize),
    Ground(Type),
    Parameter(u8),
}

pub type Block = Vec<Node>;

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub kind: NodeKind,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldAction {
    Take,
    Init,
    Replace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharedOperation {
    New,
    Retain,
    Downgrade,
    Empty,
    Drop,
    Payload,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharedMatchOperation {
    Upgrade,
    Unwrap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuMatchKind {
    TaskSpawn,
    TaskOutcome,
    ChannelSend,
    ChannelReceive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuChannelOperation {
    Send,
    TrySend,
    Receive,
    TryReceive,
    SenderFork,
    SenderClose,
    ReceiverClose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuAtomicOperation {
    New,
    Load,
    Store,
    Exchange,
    CompareExchange,
    CompareExchangeWeak,
    FetchAdd,
    FetchSub,
    FetchMul,
    FetchDiv,
    FetchRem,
    FetchShl,
    FetchShr,
    FetchAnd,
    FetchOr,
    FetchXor,
    FetchNeg,
    FetchNot,
}

/// CPU-only source forms. Their presence in a raw AST is not execution proof.
#[derive(Clone, Debug, PartialEq)]
pub enum CpuOperation {
    Scope {
        name: String,
        body: Block,
    },
    Spawn {
        scope: String,
        worker: WorkerReferenceExpr,
    },
    Join,
    Match {
        kind: CpuMatchKind,
        arms: Vec<Block>,
    },
    ChannelNew {
        scope: String,
        payload: TypeExpr,
    },
    Channel {
        operation: CpuChannelOperation,
        payload: TypeExpr,
    },
    Cancel {
        scope: String,
    },
    CancelCurrent,
    Cancelled,
    WaitCancelled,
    ErrorPropagate,
    Atomic {
        operation: CpuAtomicOperation,
        scalar: TypeExpr,
        scope: crate::cpu_atomic_contract::Scope,
        order: Option<crate::cpu_atomic_contract::Order>,
        failure_order: Option<crate::cpu_atomic_contract::Order>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum NodeKind {
    Cpu(CpuOperation),
    SharedOperation {
        operation: SharedOperation,
        family: crate::type_context::SharedHandleFamily,
        payload: TypeExpr,
    },
    SharedMatch {
        operation: SharedMatchOperation,
        family: crate::type_context::SharedHandleFamily,
        payload: TypeExpr,
        success_body: Block,
        failure_body: Block,
    },
    VariantMatchExpr {
        union_type: TypeExpr,
        arms: Vec<(usize, Block)>,
    },
    VariantNewExpr {
        union_type: TypeExpr,
        variant: usize,
    },
    VariantMatch {
        union_type: Type,
        arms: Vec<(usize, Block)>,
    },
    VariantNew {
        union_type: Type,
        variant: usize,
    },
    VariantTest {
        union_type: Type,
        variant: usize,
    },
    VariantPayload {
        union_type: Type,
        variant: usize,
    },
    OctetLiteral {
        ty: Type,
        data: crate::octets::Data,
    },
    OctetOperation(crate::octets::Operation),
    /// Immutable byte-range loan that ends at this lexical body.
    OctetWith {
        text: bool,
        body: Vec<Node>,
    },
    FieldAction {
        record_type: Type,
        field: usize,
        action: FieldAction,
    },
    FieldActionExpr {
        record_type: TypeExpr,
        field: usize,
        action: FieldAction,
    },
    FieldBorrow {
        record_type: Type,
        field: usize,
        mode: ParameterMode,
    },
    FieldBorrowExpr {
        record_type: TypeExpr,
        field: usize,
        mode: ParameterMode,
    },
    FieldWith {
        record_type: Type,
        field: usize,
        mode: ParameterMode,
        body: Block,
    },
    FieldWithExpr {
        record_type: TypeExpr,
        field: usize,
        mode: ParameterMode,
        body: Block,
    },
    RecordNewExpr(TypeExpr),
    RecordGetExpr {
        record_type: TypeExpr,
        field: usize,
    },
    RecordNew(Type),
    RecordGet {
        record_type: Type,
        field: usize,
    },
    GenericCall {
        callee: String,
        type_arguments: Vec<TypeExpr>,
    },
    Trap,
    Push(Literal),
    Word(String),
    ForeignCall(String),
    Let(String),
    If {
        then_body: Block,
        else_body: Block,
    },
    While {
        condition: Block,
        body: Block,
    },
}
