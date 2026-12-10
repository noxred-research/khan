//! Experimental checked elementwise GPU IR, WGSL emission and host layout.
//! Naga validation and CPU models are not browser/driver qualification.
use crate::lexer::{self, Token, TokenKind};
use crate::parser::valid_identifier;
use crate::source::{Diagnostic, Limits, Span};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuType {
    F32,
    I32,
    U32,
    Bool,
    F64,
    I64,
    F16,
}
impl GpuType {
    pub fn name(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::I32 => "i32",
            Self::U32 => "u32",
            Self::Bool => "bool",
            Self::F64 => "f64",
            Self::I64 => "i64",
            Self::F16 => "f16",
        }
    }
    pub(crate) fn wire(self) -> &'static str {
        if self == Self::Bool {
            "u32"
        } else {
            self.name()
        }
    }
    fn supported(self) -> bool {
        matches!(self, Self::F32 | Self::I32 | Self::U32 | Self::Bool)
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scalar {
    F32(f32),
    I32(i32),
    U32(u32),
    Bool(bool),
}
impl Scalar {
    pub fn ty(self) -> GpuType {
        match self {
            Self::F32(_) => GpuType::F32,
            Self::I32(_) => GpuType::I32,
            Self::U32(_) => GpuType::U32,
            Self::Bool(_) => GpuType::Bool,
        }
    }
    pub(crate) fn finite(self) -> bool {
        match self {
            Self::F32(v) => v.is_finite(),
            _ => true,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    InOut,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParameterKind {
    Scalar(GpuType),
    Storage { element: GpuType, access: Access },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parameter {
    pub name: String,
    pub kind: ParameterKind,
    pub span: Span,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    WrapAdd,
    WrapSub,
    WrapMul,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}
#[derive(Clone, Debug, PartialEq)]
pub enum OperationKind {
    Constant(Scalar),
    Parameter(usize),
    Index,
    Load {
        binding: usize,
        index: usize,
    },
    Binary {
        op: BinaryOp,
        left: usize,
        right: usize,
    },
    Select {
        otherwise: usize,
        selected: usize,
        condition: usize,
    },
    Store {
        binding: usize,
        index: usize,
        value: usize,
    },
    /// Proposed `elementwise-atomic-add-0`: relaxed integer add modulo 2^32 to
    /// `binding[index]` with a checked, data-dependent index and no result.
    AtomicAdd {
        binding: usize,
        index: usize,
        value: usize,
    },
    Unsupported(String),
}
#[derive(Clone, Debug, PartialEq)]
pub struct Operation {
    pub kind: OperationKind,
    pub span: Span,
}
/// Mutable input is not a certificate. verify() rechecks every operand and bound.
#[derive(Clone, Debug, PartialEq)]
pub struct KernelIr {
    pub name: String,
    pub parameters: Vec<Parameter>,
    pub operations: Vec<Operation>,
    pub source_bytes: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Uniformity {
    Uniform,
    InvocationVarying,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumericMode {
    PortableFinite,
    Strict,
}
#[derive(Clone, Debug)]
pub struct GpuLimits {
    pub source: Limits,
    pub max_instructions: usize,
    pub max_storage_bindings: usize,
    pub max_scalar_parameters: usize,
    pub max_artifact_bytes: usize,
    pub max_reference_elements: usize,
    pub max_reference_steps: u64,
    pub numeric_mode: NumericMode,
}
impl Default for GpuLimits {
    fn default() -> Self {
        Self {
            source: Limits::default(),
            max_instructions: 4096,
            max_storage_bindings: 4,
            max_scalar_parameters: 16,
            max_artifact_bytes: 1048576,
            max_reference_elements: 1048576,
            max_reference_steps: 16_777_216,
            numeric_mode: NumericMode::PortableFinite,
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Schedule {
    pub workgroup_size: u32,
}
impl Default for Schedule {
    fn default() -> Self {
        Self { workgroup_size: 64 }
    }
}
/// Only verify()/compile() can construct this immutable target certificate.
#[derive(Clone, Debug)]
pub struct CheckedKernel {
    ir: KernelIr,
    types: Vec<Option<GpuType>>,
    uniformity: Vec<Option<Uniformity>>,
    schedule: Schedule,
    limits: GpuLimits,
    source_fingerprint: u64,
    source_identity: std::sync::Arc<[u8]>,
    // Only compile() binds original source bytes to the parser-produced spans.
    // verify() seals arbitrary checked IR and must not grant source correlation.
    has_checked_source: bool,
}
impl CheckedKernel {
    pub fn ir(&self) -> &KernelIr {
        &self.ir
    }
    pub fn value_types(&self) -> &[Option<GpuType>] {
        &self.types
    }
    pub fn uniformity(&self) -> &[Option<Uniformity>] {
        &self.uniformity
    }
    pub(crate) fn schedule(&self) -> Schedule {
        self.schedule
    }
    pub(crate) fn artifact_limit(&self) -> usize {
        self.limits.max_artifact_bytes
    }
    pub(crate) fn source_identity(&self) -> &std::sync::Arc<[u8]> {
        &self.source_identity
    }
    pub fn parameter_bytes(&self) -> usize {
        ((self.scalar_parameters().len() + 1) * 4).div_ceil(16) * 16
    }
    /// Parameter indices of bindings used by `gpu.atomic.add`. Such a binding has
    /// no plain access in this kernel and its extent is independent of the logical length.
    pub fn atomic_bindings(&self) -> BTreeSet<usize> {
        self.ir
            .operations
            .iter()
            .filter_map(|op| match op.kind {
                OperationKind::AtomicAdd { binding, .. } => Some(binding),
                _ => None,
            })
            .collect()
    }
    pub fn has_atomics(&self) -> bool {
        self.ir
            .operations
            .iter()
            .any(|op| matches!(op.kind, OperationKind::AtomicAdd { .. }))
    }
    fn scalar_parameters(&self) -> Vec<(usize, &Parameter, GpuType)> {
        self.ir
            .parameters
            .iter()
            .enumerate()
            .filter_map(|(i, p)| match p.kind {
                ParameterKind::Scalar(t) => Some((i, p, t)),
                _ => None,
            })
            .collect()
    }
    fn storage_parameters(&self) -> Vec<(usize, &Parameter, GpuType, Access)> {
        self.ir
            .parameters
            .iter()
            .enumerate()
            .filter_map(|(i, p)| match p.kind {
                ParameterKind::Storage { element, access } => Some((i, p, element, access)),
                _ => None,
            })
            .collect()
    }
    pub fn pack_parameters(&self, length: u32, values: &[Scalar]) -> Result<Vec<u8>, Diagnostic> {
        let fields = self.scalar_parameters();
        if fields.len() != values.len() {
            return Err(fail(
                "E0504",
                "uniform scalar count mismatch",
                Span::default(),
            ));
        }
        let mut bytes = vec![0; self.parameter_bytes()];
        bytes[..4].copy_from_slice(&length.to_le_bytes());
        for (i, ((_, _, ty), value)) in fields.iter().zip(values).enumerate() {
            if value.ty() != *ty || !value.finite() {
                return Err(fail(
                    "E0504",
                    "uniform scalar type/nonfinite value mismatch",
                    Span::default(),
                ));
            }
            let bits = match value {
                Scalar::F32(v) => v.to_bits(),
                Scalar::I32(v) => *v as u32,
                Scalar::U32(v) => *v,
                Scalar::Bool(v) => u32::from(*v),
            };
            bytes[4 + i * 4..8 + i * 4].copy_from_slice(&bits.to_le_bytes());
        }
        Ok(bytes)
    }
    pub fn unpack_parameters(&self, bytes: &[u8]) -> Result<(u32, Vec<Scalar>), Diagnostic> {
        let fields = self.scalar_parameters();
        if bytes.len() != self.parameter_bytes()
            || bytes[(fields.len() + 1) * 4..].iter().any(|b| *b != 0)
        {
            return Err(fail(
                "E0504",
                "uniform size/padding mismatch",
                Span::default(),
            ));
        }
        let word = |offset| {
            u32::from_le_bytes(
                bytes[offset..offset + 4]
                    .try_into()
                    .expect("checked uniform length"),
            )
        };
        let mut values = Vec::new();
        for (i, (_, _, ty)) in fields.iter().enumerate() {
            let bits = word(4 + i * 4);
            let value = match ty {
                GpuType::F32 => Scalar::F32(f32::from_bits(bits)),
                GpuType::I32 => Scalar::I32(bits as i32),
                GpuType::U32 => Scalar::U32(bits),
                GpuType::Bool if bits <= 1 => Scalar::Bool(bits == 1),
                _ => {
                    return Err(fail(
                        "E0504",
                        "invalid uniform boolean representation",
                        Span::default(),
                    ));
                }
            };
            if !value.finite() {
                return Err(fail("E0504", "nonfinite uniform value", Span::default()));
            }
            values.push(value);
        }
        Ok((word(0), values))
    }
}
fn fail(code: &'static str, message: impl Into<String>, span: Span) -> Diagnostic {
    Diagnostic::new(code, message, span)
}
pub(crate) fn fingerprint(bytes: &[u8], mut hash: u64) -> u64 {
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}
pub(crate) fn initial_hash() -> u64 {
    0xcbf29ce484222325
}

pub fn verify(
    ir: KernelIr,
    limits: &GpuLimits,
    schedule: &Schedule,
) -> Result<CheckedKernel, Diagnostic> {
    if limits.numeric_mode != NumericMode::PortableFinite {
        return Err(fail(
            "E0503",
            "strict cross-device float semantics are unsupported",
            Span::default(),
        ));
    }
    if schedule.workgroup_size == 0 || schedule.workgroup_size > 256 {
        return Err(fail(
            "E0502",
            "workgroup size must be 1..256 in the portable baseline",
            Span::default(),
        ));
    }
    if ir.source_bytes > limits.source.max_source_bytes
        || ir.operations.len() > limits.max_instructions
        || ir.operations.len() > 4096
        || ir.parameters.len() > 32
    {
        return Err(fail("E0502", "GPU IR budget exhausted", Span::default()));
    }
    if !valid_identifier(&ir.name) || ir.name.len() > 64 {
        return Err(fail("E0501", "invalid GPU kernel name", Span::default()));
    }
    let mut names = BTreeSet::new();
    let mut storage = 0;
    let mut scalars = 0;
    let mut writable = 0;
    for p in &ir.parameters {
        if !valid_identifier(&p.name)
            || p.name.len() > 64
            || !names.insert(&p.name)
            || p.span.start > p.span.end
            || p.span.end > ir.source_bytes
        {
            return Err(fail(
                "E0501",
                "invalid/duplicate GPU parameter or source span",
                p.span,
            ));
        }
        match p.kind {
            ParameterKind::Scalar(t) if t.supported() => scalars += 1,
            ParameterKind::Storage {
                element: GpuType::F32 | GpuType::I32 | GpuType::U32,
                access,
            } => {
                storage += 1;
                writable += usize::from(access == Access::InOut);
            }
            _ => {
                return Err(fail(
                    "E0503",
                    "unsupported host-shareable GPU type or storage bool",
                    p.span,
                ));
            }
        }
    }
    if storage == 0
        || writable == 0
        || storage > limits.max_storage_bindings.min(4)
        || scalars > limits.max_scalar_parameters.min(16)
    {
        return Err(fail(
            "E0502",
            "GPU binding/parameter limits or initialized inout output requirement violated",
            Span::default(),
        ));
    }
    let mut types = Vec::new();
    let mut uniformity = Vec::new();
    let mut writes = 0;
    for (id, instruction) in ir.operations.iter().enumerate() {
        if instruction.span.start > instruction.span.end || instruction.span.end > ir.source_bytes {
            return Err(fail(
                "E0501",
                "invalid GPU operation source span",
                instruction.span,
            ));
        }
        let value = |operand: usize| -> Result<GpuType, Diagnostic> {
            types.get(operand).copied().flatten().ok_or_else(|| {
                fail(
                    "E0501",
                    format!("undefined/non-value GPU SSA operand {operand} at {id}"),
                    instruction.span,
                )
            })
        };
        let index = |operand: usize| -> Result<(), Diagnostic> {
            value(operand)?;
            if !matches!(
                ir.operations.get(operand).map(|v| &v.kind),
                Some(OperationKind::Index)
            ) {
                return Err(fail(
                    "E0503",
                    "GPU accesses require the proved gpu.index; arbitrary/scatter indexing is unsupported",
                    instruction.span,
                ));
            }
            Ok(())
        };
        let binding = |number: usize| -> Result<(GpuType, Access), Diagnostic> {
            match ir.parameters.get(number).map(|p| &p.kind) {
                Some(ParameterKind::Storage { element, access }) => Ok((*element, *access)),
                _ => Err(fail(
                    "E0501",
                    "GPU storage binding operand mismatch",
                    instruction.span,
                )),
            }
        };
        let (ty, uniform) = match &instruction.kind {
            OperationKind::Constant(v) if v.finite() => (Some(v.ty()), Some(Uniformity::Uniform)),
            OperationKind::Constant(_) => {
                return Err(fail(
                    "E0505",
                    "nonfinite GPU constant outside portable finite domain",
                    instruction.span,
                ));
            }
            OperationKind::Parameter(p) => match ir.parameters.get(*p).map(|p| &p.kind) {
                Some(ParameterKind::Scalar(t)) => (Some(*t), Some(Uniformity::Uniform)),
                _ => {
                    return Err(fail(
                        "E0501",
                        "GPU scalar parameter operand mismatch",
                        instruction.span,
                    ));
                }
            },
            OperationKind::Index => (Some(GpuType::U32), Some(Uniformity::InvocationVarying)),
            OperationKind::Load {
                binding: b,
                index: i,
            } => {
                index(*i)?;
                let (t, _) = binding(*b)?;
                (Some(t), Some(Uniformity::InvocationVarying))
            }
            OperationKind::Binary { op, left, right } => {
                let a = value(*left)?;
                let b = value(*right)?;
                if a != b {
                    return Err(fail(
                        "E0501",
                        "GPU binary operand types differ",
                        instruction.span,
                    ));
                }
                let result = match op {
                    BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul if a == GpuType::F32 => a,
                    BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul => {
                        return Err(fail(
                            "E0503",
                            "checked integer arithmetic needs a fault lowering; use explicit gpu.*.wrap",
                            instruction.span,
                        ));
                    }
                    BinaryOp::WrapAdd | BinaryOp::WrapSub | BinaryOp::WrapMul
                        if matches!(a, GpuType::I32 | GpuType::U32) =>
                    {
                        a
                    }
                    BinaryOp::Eq | BinaryOp::Ne => GpuType::Bool,
                    BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge
                        if a != GpuType::Bool =>
                    {
                        GpuType::Bool
                    }
                    BinaryOp::And | BinaryOp::Or if a == GpuType::Bool => a,
                    _ => {
                        return Err(fail(
                            "E0501",
                            "unsupported GPU operation/type combination",
                            instruction.span,
                        ));
                    }
                };
                let uniform = if uniformity[*left] == Some(Uniformity::Uniform)
                    && uniformity[*right] == Some(Uniformity::Uniform)
                {
                    Uniformity::Uniform
                } else {
                    Uniformity::InvocationVarying
                };
                (Some(result), Some(uniform))
            }
            OperationKind::Select {
                otherwise,
                selected,
                condition,
            } => {
                let ty = value(*otherwise)?;
                if value(*selected)? != ty || value(*condition)? != GpuType::Bool {
                    return Err(fail("E0501", "GPU select type mismatch", instruction.span));
                }
                let u = if [*otherwise, *selected, *condition]
                    .iter()
                    .all(|i| uniformity[*i] == Some(Uniformity::Uniform))
                {
                    Uniformity::Uniform
                } else {
                    Uniformity::InvocationVarying
                };
                (Some(ty), Some(u))
            }
            OperationKind::Store {
                binding: b,
                index: i,
                value: v,
            } => {
                index(*i)?;
                let (t, a) = binding(*b)?;
                if a != Access::InOut || value(*v)? != t {
                    return Err(fail(
                        "E0501",
                        "GPU store requires matching initialized inout storage",
                        instruction.span,
                    ));
                }
                writes += 1;
                (None, None)
            }
            OperationKind::AtomicAdd {
                binding: b,
                index: i,
                value: v,
            } => {
                let (t, a) = binding(*b)?;
                if a != Access::InOut {
                    return Err(fail(
                        "E0501",
                        "GPU atomic add requires initialized inout storage",
                        instruction.span,
                    ));
                }
                if t == GpuType::F32 {
                    return Err(fail(
                        "E0503",
                        "f32 atomic add is unsupported: unordered floating-point atomics need an explicit numeric contract",
                        instruction.span,
                    ));
                }
                if value(*i)? != GpuType::U32 {
                    return Err(fail(
                        "E0501",
                        "GPU atomic index must be u32",
                        instruction.span,
                    ));
                }
                if value(*v)? != t {
                    return Err(fail(
                        "E0501",
                        "GPU atomic add value must match the binding element type",
                        instruction.span,
                    ));
                }
                writes += 1;
                (None, None)
            }
            OperationKind::Unsupported(name) => {
                return Err(fail(
                    "E0503",
                    format!("unsupported GPU target feature: {name}"),
                    instruction.span,
                ));
            }
        };
        types.push(ty);
        uniformity.push(uniform);
    }
    if writes == 0 {
        return Err(fail(
            "E0501",
            "elementwise kernel requires a store or atomic add",
            Span::default(),
        ));
    }
    // A binding bound atomically in a dispatch admits no plain access in it.
    let atomic: BTreeSet<usize> = ir
        .operations
        .iter()
        .filter_map(|op| match op.kind {
            OperationKind::AtomicAdd { binding, .. } => Some(binding),
            _ => None,
        })
        .collect();
    for instruction in &ir.operations {
        if let OperationKind::Load { binding, .. } | OperationKind::Store { binding, .. } =
            instruction.kind
            && atomic.contains(&binding)
        {
            return Err(fail(
                "E0501",
                "GPU binding is used atomically in this dispatch; plain load/store of it is forbidden",
                instruction.span,
            ));
        }
    }
    let source_identity: std::sync::Arc<[u8]> = format!("{ir:?}").into_bytes().into();
    let source_fingerprint = fingerprint(&source_identity, initial_hash());
    Ok(CheckedKernel {
        ir,
        types,
        uniformity,
        schedule: *schedule,
        limits: limits.clone(),
        source_fingerprint,
        source_identity,
        has_checked_source: false,
    })
}

#[derive(Clone, Copy)]
enum StackItem {
    Value(usize),
    Binding(usize),
}
pub(crate) struct Parser<'a> {
    tokens: Vec<Token>,
    at: usize,
    limits: &'a GpuLimits,
}
impl<'a> Parser<'a> {
    pub(crate) fn new(source: &str, limits: &'a GpuLimits) -> Result<Self, Diagnostic> {
        Ok(Parser {
            tokens: lexer::lex(source, &limits.source)?,
            at: 0,
            limits,
        })
    }
    pub(crate) fn span(&self) -> Span {
        self.tokens.get(self.at).map_or_else(
            || {
                self.tokens
                    .last()
                    .map_or(Span::default(), |t| Span::new(t.span.end, t.span.end))
            },
            |t| t.span,
        )
    }
    fn take(&mut self) -> Result<Token, Diagnostic> {
        let t = self
            .tokens
            .get(self.at)
            .cloned()
            .ok_or_else(|| fail("E0500", "unexpected end of GPU source", self.span()))?;
        self.at += 1;
        Ok(t)
    }
    pub(crate) fn expect(&mut self, k: TokenKind) -> Result<(), Diagnostic> {
        if self.tokens.get(self.at).is_some_and(|t| t.kind == k) {
            self.at += 1;
            Ok(())
        } else {
            Err(fail(
                "E0500",
                format!("expected GPU token {k:?}"),
                self.span(),
            ))
        }
    }
    pub(crate) fn atom(&mut self) -> Result<(String, Span), Diagnostic> {
        let t = self.take()?;
        if let TokenKind::Atom(s) = t.kind {
            Ok((s, t.span))
        } else {
            Err(fail("E0500", "expected GPU word", t.span))
        }
    }
    fn type_named(name: &str, span: Span) -> Result<GpuType, Diagnostic> {
        match name {
            "f32" => Ok(GpuType::F32),
            "i32" => Ok(GpuType::I32),
            "u32" => Ok(GpuType::U32),
            "bool" => Ok(GpuType::Bool),
            _ => Err(fail("E0503", format!("unsupported GPU type {name}"), span)),
        }
    }
    pub(crate) fn finished(&self) -> bool {
        self.at == self.tokens.len()
    }
    /// The next token's kind without consuming it.
    pub(crate) fn peek(&self) -> Option<&TokenKind> {
        self.tokens.get(self.at).map(|t| &t.kind)
    }
    /// Consume and return the next token's kind and span.
    pub(crate) fn take_token(&mut self) -> Result<Token, Diagnostic> {
        self.take()
    }
    /// Shared declaration grammar. The caller checks its own body and profile.
    /// A `secret` role is defined only for the structured workgroup profile, so
    /// this entry point refuses it.
    pub(crate) fn header(&mut self) -> Result<(String, Vec<Parameter>), Diagnostic> {
        let (name, parameters, secret) = self.header_roles()?;
        if let Some(index) = secret.iter().position(|s| *s) {
            return Err(fail(
                "E0503",
                "the secret parameter role is defined only for the structured workgroup profile",
                parameters[index].span,
            ));
        }
        Ok((name, parameters))
    }
    /// Declaration grammar with the structured profile's optional `secret` role marker:
    /// `in secret key Buffer<u32>` or `secret k u32`. The returned flags are per parameter.
    pub(crate) fn header_roles(
        &mut self,
    ) -> Result<(String, Vec<Parameter>, Vec<bool>), Diagnostic> {
        let (keyword, span) = self.atom()?;
        if keyword != "kernel" {
            return Err(fail(
                "E0500",
                "expected experimental kernel declaration",
                span,
            ));
        }
        let (name, _) = self.atom()?;
        self.expect(TokenKind::LParen)?;
        let mut parameters = Vec::new();
        let mut secrets = Vec::new();
        let is_type = |word: &str| matches!(word, "f32" | "i32" | "u32" | "bool");
        let is_buffer = |word: &str| word.starts_with("Buffer<");
        while !self
            .tokens
            .get(self.at)
            .is_some_and(|t| t.kind == TokenKind::RParen)
        {
            if parameters.len() >= 32 {
                return Err(fail("E0502", "GPU parameter budget exhausted", self.span()));
            }
            let (first, start) = self.atom()?;
            let mut secret = false;
            let (name, kind) = if first == "in" || first == "inout" {
                let (mut name, _) = self.atom()?;
                let mut ty_token = self.atom()?;
                if name == "secret" && !is_buffer(&ty_token.0) {
                    secret = true;
                    name = ty_token.0;
                    ty_token = self.atom()?;
                }
                let (ty, span) = ty_token;
                let element = match ty.as_str() {
                    "Buffer<f32>" => GpuType::F32,
                    "Buffer<i32>" => GpuType::I32,
                    "Buffer<u32>" => GpuType::U32,
                    _ => {
                        return Err(fail(
                            "E0503",
                            "GPU storage supports only Buffer<f32/i32/u32>",
                            span,
                        ));
                    }
                };
                (
                    name,
                    ParameterKind::Storage {
                        element,
                        access: if first == "in" {
                            Access::Read
                        } else {
                            Access::InOut
                        },
                    },
                )
            } else if first == "out" || first == "take" {
                return Err(fail(
                    "E0503",
                    "GPU baseline requires borrowed in/initialized inout bindings",
                    start,
                ));
            } else {
                let (second, second_span) = self.atom()?;
                if first == "secret" && !is_type(&second) {
                    secret = true;
                    let (ty_name, ty_span) = self.atom()?;
                    (
                        second,
                        ParameterKind::Scalar(Self::type_named(&ty_name, ty_span)?),
                    )
                } else {
                    (
                        first,
                        ParameterKind::Scalar(Self::type_named(&second, second_span)?),
                    )
                }
            };
            parameters.push(Parameter {
                name,
                kind,
                span: start,
            });
            secrets.push(secret);
            if !self
                .tokens
                .get(self.at)
                .is_some_and(|t| t.kind == TokenKind::RParen)
            {
                self.expect(TokenKind::Comma)?;
            }
        }
        self.expect(TokenKind::RParen)?;
        self.expect(TokenKind::LBrace)?;
        Ok((name, parameters, secrets))
    }
}
fn stack_value(stack: &mut Vec<StackItem>, span: Span) -> Result<usize, Diagnostic> {
    match stack.pop() {
        Some(StackItem::Value(v)) => Ok(v),
        _ => Err(fail("E0501", "GPU stack requires scalar value", span)),
    }
}
fn stack_binding(stack: &mut Vec<StackItem>, span: Span) -> Result<usize, Diagnostic> {
    match stack.pop() {
        Some(StackItem::Binding(v)) => Ok(v),
        _ => Err(fail("E0501", "GPU stack requires storage binding", span)),
    }
}
pub(crate) fn literal(word: &str, span: Span) -> Result<Option<Scalar>, Diagnostic> {
    if word == "true" {
        return Ok(Some(Scalar::Bool(true)));
    }
    if word == "false" {
        return Ok(Some(Scalar::Bool(false)));
    }
    if !(word.as_bytes().first().is_some_and(u8::is_ascii_digit)
        || (word.starts_with(['-', '+']) && word.as_bytes().get(1).is_some_and(u8::is_ascii_digit)))
    {
        return Ok(None);
    }
    let parsed = if let Some(v) = word.strip_suffix("f32") {
        v.parse::<f32>().ok().map(Scalar::F32)
    } else if let Some(v) = word.strip_suffix("i32") {
        v.parse::<i32>().ok().map(Scalar::I32)
    } else if let Some(v) = word.strip_suffix("u32") {
        v.parse::<u32>().ok().map(Scalar::U32)
    } else {
        return Err(fail(
            "E0503",
            "GPU numeric literals need an explicit f32/i32/u32 suffix",
            span,
        ));
    };
    parsed
        .filter(|v| v.finite())
        .map(Some)
        .ok_or_else(|| fail("E0501", "invalid/out-of-range GPU literal", span))
}
pub fn compile(
    source: &str,
    limits: &GpuLimits,
    schedule: &Schedule,
) -> Result<CheckedKernel, Diagnostic> {
    let mut p = Parser::new(source, limits)?;
    let (name, parameters) = p.header()?;
    let mut stack = Vec::new();
    let mut locals = BTreeMap::new();
    let mut operations = Vec::new();
    while !p
        .tokens
        .get(p.at)
        .is_some_and(|t| t.kind == TokenKind::RBrace)
    {
        let (word, span) = p.atom()?;
        if operations.len() >= limits.max_instructions.min(4096)
            || stack.len() >= limits.source.max_stack_items.min(4096)
        {
            return Err(fail(
                "E0502",
                "GPU instruction/stack budget exhausted",
                span,
            ));
        }
        let mut kind = None;
        if let Some(value) = literal(&word, span)? {
            kind = Some(OperationKind::Constant(value));
        } else if let Some((index, param)) =
            parameters.iter().enumerate().find(|(_, v)| v.name == word)
        {
            match param.kind {
                ParameterKind::Storage { .. } => stack.push(StackItem::Binding(index)),
                ParameterKind::Scalar(_) => kind = Some(OperationKind::Parameter(index)),
            }
        } else if let Some(value) = locals.get(&word) {
            stack.push(*value);
        } else {
            match word.as_str() {
                "let" => {
                    let (name, span) = p.atom()?;
                    let value = stack
                        .pop()
                        .ok_or_else(|| fail("E0501", "GPU let stack underflow", span))?;
                    if !valid_identifier(&name)
                        || locals.contains_key(&name)
                        || parameters.iter().any(|p| p.name == name)
                        || locals.len() >= p.limits.source.max_locals
                    {
                        return Err(fail("E0501", "invalid/duplicate GPU local", span));
                    }
                    locals.insert(name, value);
                }
                "dup" => {
                    let value = *stack
                        .last()
                        .ok_or_else(|| fail("E0501", "GPU dup stack underflow", span))?;
                    stack.push(value);
                }
                "swap" => {
                    if stack.len() < 2 {
                        return Err(fail("E0501", "GPU swap stack underflow", span));
                    }
                    let n = stack.len();
                    stack.swap(n - 1, n - 2);
                }
                "drop" => {
                    stack
                        .pop()
                        .ok_or_else(|| fail("E0501", "GPU drop stack underflow", span))?;
                }
                "gpu.index" => kind = Some(OperationKind::Index),
                "gpu.load" => {
                    let index = stack_value(&mut stack, span)?;
                    let binding = stack_binding(&mut stack, span)?;
                    kind = Some(OperationKind::Load { binding, index });
                }
                "gpu.store" => {
                    let value = stack_value(&mut stack, span)?;
                    let index = stack_value(&mut stack, span)?;
                    let binding = stack_binding(&mut stack, span)?;
                    kind = Some(OperationKind::Store {
                        binding,
                        index,
                        value,
                    });
                }
                "gpu.atomic.add" => {
                    let value = stack_value(&mut stack, span)?;
                    let index = stack_value(&mut stack, span)?;
                    let binding = stack_binding(&mut stack, span)?;
                    kind = Some(OperationKind::AtomicAdd {
                        binding,
                        index,
                        value,
                    });
                }
                "select" => {
                    let condition = stack_value(&mut stack, span)?;
                    let selected = stack_value(&mut stack, span)?;
                    let otherwise = stack_value(&mut stack, span)?;
                    kind = Some(OperationKind::Select {
                        otherwise,
                        selected,
                        condition,
                    });
                }
                "+" | "-" | "*" | "gpu.add.wrap" | "gpu.sub.wrap" | "gpu.mul.wrap" | "=="
                | "!=" | "<" | "<=" | ">" | ">=" | "and" | "or" => {
                    let right = stack_value(&mut stack, span)?;
                    let left = stack_value(&mut stack, span)?;
                    let op = match word.as_str() {
                        "+" => BinaryOp::Add,
                        "-" => BinaryOp::Sub,
                        "*" => BinaryOp::Mul,
                        "gpu.add.wrap" => BinaryOp::WrapAdd,
                        "gpu.sub.wrap" => BinaryOp::WrapSub,
                        "gpu.mul.wrap" => BinaryOp::WrapMul,
                        "==" => BinaryOp::Eq,
                        "!=" => BinaryOp::Ne,
                        "<" => BinaryOp::Lt,
                        "<=" => BinaryOp::Le,
                        ">" => BinaryOp::Gt,
                        ">=" => BinaryOp::Ge,
                        "and" => BinaryOp::And,
                        _ => BinaryOp::Or,
                    };
                    kind = Some(OperationKind::Binary { op, left, right });
                }
                _ => {
                    return Err(fail(
                        "E0503",
                        format!("unsupported GPU word/call/collective: {word}"),
                        span,
                    ));
                }
            }
        }
        if let Some(kind) = kind {
            let produces = !matches!(
                kind,
                OperationKind::Store { .. } | OperationKind::AtomicAdd { .. }
            );
            let id = operations.len();
            operations.push(Operation { kind, span });
            if produces {
                stack.push(StackItem::Value(id));
            }
        }
    }
    p.expect(TokenKind::RBrace)?;
    if p.at != p.tokens.len() || !stack.is_empty() {
        return Err(fail(
            "E0501",
            "GPU baseline requires one kernel and an empty final stack",
            p.span(),
        ));
    }
    let mut checked = verify(
        KernelIr {
            name,
            parameters,
            operations,
            source_bytes: source.len(),
        },
        limits,
        schedule,
    )?;
    checked.source_fingerprint = fingerprint(source.as_bytes(), initial_hash());
    checked.source_identity = source.as_bytes().into();
    checked.has_checked_source = true;
    Ok(checked)
}

#[derive(Clone, Debug)]
pub struct GpuArtifact {
    pub wgsl: String,
    pub reflection: String,
    pub private_source_map: String,
    pub build_id: String,
}
pub(crate) fn json(text: &str) -> String {
    let mut result = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => result.push_str("\\\""),
            '\\' => result.push_str("\\\\"),
            '\n' => result.push_str("\\n"),
            '\r' => result.push_str("\\r"),
            '\t' => result.push_str("\\t"),
            c if c <= '\u{1f}' => result.push_str(&format!("\\u{:04x}", c as u32)),
            c => result.push(c),
        }
    }
    result.push('"');
    result
}
fn literal_wgsl(value: Scalar) -> String {
    match value {
        Scalar::F32(v) => format!("bitcast<f32>(0x{:08x}u)", v.to_bits()),
        Scalar::I32(v) => format!("bitcast<i32>(0x{:08x}u)", v as u32),
        Scalar::U32(v) => format!("{v}u"),
        Scalar::Bool(v) => v.to_string(),
    }
}
fn operator(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add | BinaryOp::WrapAdd => "+",
        BinaryOp::Sub | BinaryOp::WrapSub => "-",
        BinaryOp::Mul | BinaryOp::WrapMul => "*",
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::Lt => "<",
        BinaryOp::Le => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Ge => ">=",
        BinaryOp::And => "&&",
        BinaryOp::Or => "||",
    }
}
pub fn emit(kernel: &CheckedKernel, source_name: &str) -> Result<GpuArtifact, Diagnostic> {
    if source_name.len() > 65536 {
        return Err(fail(
            "E0502",
            "private source name budget exhausted",
            Span::default(),
        ));
    }
    if kernel.has_atomics() {
        return crate::gpu_collective_wgsl::emit_atomic_kernel(kernel, source_name);
    }
    let storage = kernel.storage_parameters();
    let scalars = kernel.scalar_parameters();
    let binding_numbers: BTreeMap<_, _> = storage
        .iter()
        .enumerate()
        .map(|(number, (index, ..))| (*index, number))
        .collect();
    let scalar_numbers: BTreeMap<_, _> = scalars
        .iter()
        .enumerate()
        .map(|(number, (index, ..))| (*index, number))
        .collect();
    let entry = format!(
        "khan_kernel_{}",
        kernel
            .ir
            .name
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let mut wgsl = String::from(
        "// Experimental Khan elementwise-wgsl-0; no browser qualification implied.\nstruct Params {\n  @align(16) length: u32,\n",
    );
    for (i, (_, _, ty)) in scalars.iter().enumerate() {
        wgsl.push_str(&format!("  p{i}: {},\n", ty.wire()));
    }
    wgsl.push_str("}\n");
    for (i, (_, _, ty, access)) in storage.iter().enumerate() {
        wgsl.push_str(&format!(
            "@group(0) @binding({i}) var<storage, {}> b{i}: array<{}>;\n",
            if *access == Access::Read {
                "read"
            } else {
                "read_write"
            },
            ty.name()
        ));
    }
    wgsl.push_str(&format!("@group(0) @binding({}) var<uniform> params: Params;\n@group(0) @binding({}) var<storage, read_write> fault: atomic<u32>;\n@compute @workgroup_size({}, 1, 1)\nfn {entry}(@builtin(global_invocation_id) id: vec3<u32>) {{\n  let i = id.x;\n  if (i >= params.length) {{ return; }}\n",storage.len(),storage.len()+1,kernel.schedule.workgroup_size));
    let guard = storage
        .iter()
        .enumerate()
        .map(|(i, _)| format!("i >= arrayLength(&b{i})"))
        .collect::<Vec<_>>()
        .join(" || ");
    wgsl.push_str(&format!(
        "  if ({guard}) {{\n    _ = atomicMin(&fault, i);\n    return;\n  }}\n"
    ));
    let mut map = Vec::new();
    let mut generated_line = wgsl.bytes().filter(|b| *b == b'\n').count() + 1;
    for (id, op) in kernel.ir.operations.iter().enumerate() {
        let expression = match &op.kind {
            OperationKind::Constant(v) => literal_wgsl(*v),
            OperationKind::Parameter(p) => {
                let n = scalar_numbers[p];
                if kernel.types[id] == Some(GpuType::Bool) {
                    format!("params.p{n} != 0u")
                } else {
                    format!("params.p{n}")
                }
            }
            OperationKind::Index => "i".into(),
            OperationKind::Load { binding, index } => {
                format!("b{}[v{index}]", binding_numbers[binding])
            }
            OperationKind::Binary { op, left, right } => {
                format!("v{left} {} v{right}", operator(*op))
            }
            OperationKind::Select {
                otherwise,
                selected,
                condition,
            } => format!("select(v{otherwise}, v{selected}, v{condition})"),
            OperationKind::Store {
                binding,
                index,
                value,
            } => format!("b{}[v{index}] = v{value}", binding_numbers[binding]),
            OperationKind::AtomicAdd { .. } => {
                unreachable!("atomic kernels are refused before WGSL emission")
            }
            OperationKind::Unsupported(_) => {
                unreachable!("verified target excludes unsupported instructions")
            }
        };
        let statement = if let Some(ty) = kernel.types[id] {
            format!("  let v{id}: {} = {expression};\n", ty.name())
        } else {
            format!("  {expression};\n")
        };
        wgsl.push_str(&statement);
        map.push(format!(
            "{{\"generatedLine\":{generated_line},\"sourceStart\":{},\"sourceEnd\":{}}}",
            op.span.start, op.span.end
        ));
        generated_line += statement.bytes().filter(|b| *b == b'\n').count();
        if wgsl.len() > kernel.limits.max_artifact_bytes {
            return Err(fail(
                "E0502",
                "WGSL artifact byte budget exhausted",
                op.span,
            ));
        }
    }
    wgsl.push_str("}\n");
    let mut bindings = Vec::new();
    for (i, (_, p, ty, access)) in storage.iter().enumerate() {
        bindings.push(format!("{{\"group\":0,\"binding\":{i},\"name\":{},\"role\":\"storage\",\"access\":{},\"elementType\":{},\"elementBytes\":4,\"usage\":140,\"initialized\":true}}",json(&p.name),json(if *access==Access::Read {"read"}else{"read_write"}),json(ty.name())));
    }
    let uniform = storage.len();
    let fault = storage.len() + 1;
    let parameter_bytes = kernel.parameter_bytes();
    bindings.push(format!("{{\"group\":0,\"binding\":{uniform},\"name\":\"params\",\"role\":\"uniform\",\"access\":\"read\",\"elementType\":\"Params\",\"elementBytes\":{parameter_bytes},\"usage\":72,\"initialized\":true}}"));
    bindings.push(format!("{{\"group\":0,\"binding\":{fault},\"name\":\"fault\",\"role\":\"fault\",\"access\":\"read_write\",\"elementType\":\"atomic<u32>\",\"elementBytes\":4,\"usage\":140,\"initialized\":true}}"));
    let fields = scalars
        .iter()
        .enumerate()
        .map(|(i, (_, p, t))| {
            format!(
                "{{\"name\":{},\"type\":{},\"wireType\":{},\"offset\":{}}}",
                json(&p.name),
                json(t.name()),
                json(t.wire()),
                4 + i * 4
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let requires_float_domain = kernel.types.contains(&Some(GpuType::F32))
        || kernel.ir.parameters.iter().any(|p| {
            matches!(
                p.kind,
                ParameterKind::Scalar(GpuType::F32)
                    | ParameterKind::Storage {
                        element: GpuType::F32,
                        ..
                    }
            )
        });
    let base = format!(
        "\"schemaVersion\":1,\"kind\":\"khan-wgsl-kernel\",\"abiVersion\":\"elementwise-wgsl-0\",\"packingSchema\":\"gpu-scalars-le-0\",\"entryPoint\":{},\"workgroupSize\":[{},1,1],\"dispatchContract\":{{\"dimensions\":1,\"workgroupsY\":1,\"workgroupsZ\":1,\"workgroupsX\":\"ceil(logicalLength/workgroupSizeX)\",\"mandatory\":true}},\"parameterBytes\":{parameter_bytes},\"parameters\":[{fields}],\"bindings\":[{}],\"requiredFeatures\":[],\"requiredLimits\":{{\"maxComputeWorkgroupSizeX\":{},\"maxComputeInvocationsPerWorkgroup\":{},\"maxStorageBuffersPerShaderStage\":{},\"maxUniformBuffersPerShaderStage\":1,\"maxUniformBufferBindingSize\":{parameter_bytes},\"maxBindingsPerBindGroup\":{}}},\"aliasPolicy\":\"disjoint-storage-bindings\",\"numericContract\":{{\"floatMode\":\"portable-finite-f32\",\"requiresFloatDomain\":{requires_float_domain},\"finiteDomain\":[\"inputs\",\"intermediates\",\"outputs\"],\"domainProof\":\"not-proved\",\"shaderFaultCoverage\":\"bounds-only\",\"comparison\":\"algorithm-declared-tolerance\",\"signedZero\":\"numeric-equivalence\",\"integerMode\":\"explicit-wrapping\"}},\"faultProtocol\":{{\"kind\":\"bounds-min-lane-v0\",\"binding\":{fault},\"initialValue\":4294967295,\"faultCode\":\"R005\",\"completion\":\"queue-and-fault-readback\",\"failedOutputs\":\"invalid\"}},\"zeroLength\":\"host-no-dispatch-no-allocation\"",
        json(&entry),
        kernel.schedule.workgroup_size,
        bindings.join(","),
        kernel.schedule.workgroup_size,
        kernel.schedule.workgroup_size,
        storage.len() + 1,
        storage.len() + 2
    );
    let mut hash = fingerprint(wgsl.as_bytes(), kernel.source_fingerprint);
    hash = fingerprint(base.as_bytes(), hash);
    let build_id = format!("private-fnv64-{hash:016x}");
    let reflection = format!("{{\"buildId\":{},{} }}\n", json(&build_id), base);
    // Reserved semantic record is inside final WGSL bytes and therefore inside
    // the externally pinned SHA-256. It is not a producer authentication proof.
    wgsl.push_str(&format!(
        "// khan.abi {{\"schemaVersion\":1,\"kind\":\"khan-wgsl-abi\",\"reflection\":{}}}\n",
        reflection.trim()
    ));
    let private_source_map = format!(
        "{{\"schemaVersion\":1,\"kind\":\"khan-private-wgsl-source-map\",\"visibility\":\"private\",\"buildId\":{},\"sourceName\":{},\"mappings\":[{}]}}\n",
        json(&build_id),
        json(source_name),
        map.join(",")
    );
    if [wgsl.len(), reflection.len(), private_source_map.len()]
        .iter()
        .any(|size| *size > kernel.limits.max_artifact_bytes)
    {
        return Err(fail(
            "E0502",
            "GPU artifact byte budget exhausted",
            Span::default(),
        ));
    }
    Ok(GpuArtifact {
        wgsl,
        reflection,
        private_source_map,
        build_id,
    })
}

#[derive(Clone, Debug)]
pub struct BindingDescriptor {
    pub identity: u64,
    pub element_count: u64,
    pub byte_length: u64,
    pub byte_offset: u64,
    pub initialized: bool,
}
#[derive(Clone, Debug)]
pub struct LaunchLimits {
    pub max_buffer_bytes: u64,
    pub max_storage_binding_bytes: u64,
    pub max_total_bytes: u64,
    pub min_storage_offset_alignment: u64,
    pub max_workgroups_per_dimension: u32,
}
impl Default for LaunchLimits {
    fn default() -> Self {
        Self {
            max_buffer_bytes: 67108864,
            max_storage_binding_bytes: 67108864,
            max_total_bytes: 67108864,
            min_storage_offset_alignment: 256,
            max_workgroups_per_dimension: 65535,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DispatchPlan {
    pub workgroups: u32,
    pub logical_length: u32,
    pub total_bytes: u64,
}
impl DispatchPlan {
    /// The index/disjoint-write proof is valid only for a one-dimensional launch.
    pub fn dimensions(self) -> [u32; 3] {
        [self.workgroups, 1, 1]
    }
}
/// Shared checked descriptor arithmetic for the one-pass and collective planners.
pub(crate) fn checked_binding_extent(
    binding: &BindingDescriptor,
) -> Result<(u64, u64), Diagnostic> {
    let bytes = binding
        .element_count
        .checked_mul(4)
        .ok_or_else(|| fail("E0504", "GPU element byte size overflow", Span::default()))?;
    let end = binding
        .byte_offset
        .checked_add(bytes)
        .ok_or_else(|| fail("E0504", "GPU binding end overflow", Span::default()))?;
    Ok((bytes, end))
}

pub(crate) fn checked_dispatch_groups(
    length: u32,
    width: u32,
    maximum: u32,
) -> Result<u32, Diagnostic> {
    if width == 0 {
        return Err(fail("E0504", "zero GPU workgroup width", Span::default()));
    }
    let groups = u64::from(length).div_ceil(u64::from(width));
    if groups > u64::from(maximum) || groups * u64::from(width) > u64::from(u32::MAX) + 1 {
        return Err(fail(
            "E0504",
            "GPU dispatch dimension/invocation/byte budget exceeded",
            Span::default(),
        ));
    }
    Ok(groups as u32)
}

/// Plan only the sealed rank-one u32 tensor collective target subset.
pub fn plan_collective_dag(
    program: &crate::gpu_collectives::CheckedProgram,
    bindings: &[BindingDescriptor],
    launch: &LaunchLimits,
    limits: &crate::gpu_collective_dag::Limits,
) -> Result<crate::gpu_collective_dag::CollectivePlan, Diagnostic> {
    crate::gpu_collective_dag::plan(program, bindings, launch, limits)
}

pub fn plan_dispatch(
    kernel: &CheckedKernel,
    length: u32,
    bindings: &[BindingDescriptor],
    limits: &LaunchLimits,
) -> Result<Option<DispatchPlan>, Diagnostic> {
    if bindings.len() != kernel.storage_parameters().len() {
        return Err(fail(
            "E0504",
            "GPU launch binding count mismatch",
            Span::default(),
        ));
    }
    if length == 0 {
        return Ok(None);
    }
    if limits.min_storage_offset_alignment == 0
        || !limits.min_storage_offset_alignment.is_power_of_two()
    {
        return Err(fail(
            "E0504",
            "invalid granted GPU storage alignment",
            Span::default(),
        ));
    }
    let mut identities = BTreeSet::new();
    let mut total = kernel.parameter_bytes() as u64 + 4;
    let atomic = kernel.atomic_bindings();
    let storage_parameters: Vec<usize> = kernel
        .storage_parameters()
        .iter()
        .map(|(i, ..)| *i)
        .collect();
    for (slot, b) in bindings.iter().enumerate() {
        let atomic_binding = atomic.contains(&storage_parameters[slot]);
        let (bytes, end) = checked_binding_extent(b)?;
        if !identities.insert(b.identity)
            || !b.initialized
            || (!atomic_binding && b.element_count < u64::from(length))
            || bytes == 0
            || bytes > limits.max_storage_binding_bytes
            || b.byte_length > limits.max_buffer_bytes
            || end > b.byte_length
            || b.byte_offset % limits.min_storage_offset_alignment != 0
            || b.byte_length % 4 != 0
        {
            return Err(fail(
                "E0504",
                "GPU alias/initialization/bounds/alignment/granted limit mismatch",
                Span::default(),
            ));
        }
        total = total
            .checked_add(b.byte_length)
            .ok_or_else(|| fail("E0504", "GPU total byte budget overflow", Span::default()))?;
    }
    let groups = checked_dispatch_groups(
        length,
        kernel.schedule.workgroup_size,
        limits.max_workgroups_per_dimension,
    )?;
    if total > limits.max_total_bytes {
        return Err(fail(
            "E0504",
            "GPU dispatch dimension/invocation/byte budget exceeded",
            Span::default(),
        ));
    }
    Ok(Some(DispatchPlan {
        workgroups: groups,
        logical_length: length,
        total_bytes: total,
    }))
}

#[derive(Clone, Debug, PartialEq)]
pub enum StorageData {
    F32(Vec<f32>),
    I32(Vec<i32>),
    U32(Vec<u32>),
}
impl StorageData {
    pub(crate) fn ty(&self) -> GpuType {
        match self {
            Self::F32(_) => GpuType::F32,
            Self::I32(_) => GpuType::I32,
            Self::U32(_) => GpuType::U32,
        }
    }
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::F32(v) => v.len(),
            Self::I32(v) => v.len(),
            Self::U32(v) => v.len(),
        }
    }
    pub(crate) fn get(&self, i: usize) -> Scalar {
        match self {
            Self::F32(v) => Scalar::F32(v[i]),
            Self::I32(v) => Scalar::I32(v[i]),
            Self::U32(v) => Scalar::U32(v[i]),
        }
    }
    pub(crate) fn set(&mut self, i: usize, value: Scalar) {
        match (self, value) {
            (Self::F32(v), Scalar::F32(x)) => v[i] = x,
            (Self::I32(v), Scalar::I32(x)) => v[i] = x,
            (Self::U32(v), Scalar::U32(x)) => v[i] = x,
            _ => unreachable!("checked IR storage value type"),
        }
    }
}
fn eval_binary(op: BinaryOp, a: Scalar, b: Scalar, span: Span) -> Result<Scalar, Diagnostic> {
    let value = match (a, b) {
        (Scalar::F32(a), Scalar::F32(b)) => match op {
            BinaryOp::Add => Scalar::F32(a + b),
            BinaryOp::Sub => Scalar::F32(a - b),
            BinaryOp::Mul => Scalar::F32(a * b),
            BinaryOp::Eq => Scalar::Bool(a == b),
            BinaryOp::Ne => Scalar::Bool(a != b),
            BinaryOp::Lt => Scalar::Bool(a < b),
            BinaryOp::Le => Scalar::Bool(a <= b),
            BinaryOp::Gt => Scalar::Bool(a > b),
            BinaryOp::Ge => Scalar::Bool(a >= b),
            _ => unreachable!("verified float operation"),
        },
        (Scalar::I32(a), Scalar::I32(b)) => match op {
            BinaryOp::WrapAdd => Scalar::I32(a.wrapping_add(b)),
            BinaryOp::WrapSub => Scalar::I32(a.wrapping_sub(b)),
            BinaryOp::WrapMul => Scalar::I32(a.wrapping_mul(b)),
            BinaryOp::Eq => Scalar::Bool(a == b),
            BinaryOp::Ne => Scalar::Bool(a != b),
            BinaryOp::Lt => Scalar::Bool(a < b),
            BinaryOp::Le => Scalar::Bool(a <= b),
            BinaryOp::Gt => Scalar::Bool(a > b),
            BinaryOp::Ge => Scalar::Bool(a >= b),
            _ => unreachable!("verified integer operation"),
        },
        (Scalar::U32(a), Scalar::U32(b)) => match op {
            BinaryOp::WrapAdd => Scalar::U32(a.wrapping_add(b)),
            BinaryOp::WrapSub => Scalar::U32(a.wrapping_sub(b)),
            BinaryOp::WrapMul => Scalar::U32(a.wrapping_mul(b)),
            BinaryOp::Eq => Scalar::Bool(a == b),
            BinaryOp::Ne => Scalar::Bool(a != b),
            BinaryOp::Lt => Scalar::Bool(a < b),
            BinaryOp::Le => Scalar::Bool(a <= b),
            BinaryOp::Gt => Scalar::Bool(a > b),
            BinaryOp::Ge => Scalar::Bool(a >= b),
            _ => unreachable!("verified unsigned operation"),
        },
        (Scalar::Bool(a), Scalar::Bool(b)) => match op {
            BinaryOp::And => Scalar::Bool(a && b),
            BinaryOp::Or => Scalar::Bool(a || b),
            BinaryOp::Eq => Scalar::Bool(a == b),
            BinaryOp::Ne => Scalar::Bool(a != b),
            _ => unreachable!("verified boolean operation"),
        },
        _ => unreachable!("verified matching operand types"),
    };
    if !value.finite() {
        return Err(fail(
            "E0505",
            "reference result outside finite GPU numeric domain",
            span,
        ));
    }
    Ok(value)
}
/// A CPU algorithm oracle, never a claim that emitted WGSL/device work executed.
pub fn evaluate(
    kernel: &CheckedKernel,
    length: u32,
    parameters: &[Scalar],
    mut buffers: Vec<StorageData>,
) -> Result<Vec<StorageData>, Diagnostic> {
    kernel.pack_parameters(length, parameters)?;
    let storage = kernel.storage_parameters();
    let scalars = kernel.scalar_parameters();
    if buffers.len() != storage.len() || length as usize > kernel.limits.max_reference_elements {
        return Err(fail(
            "E0502",
            "GPU reference buffer/element budget mismatch",
            Span::default(),
        ));
    }
    // Charge input scanning, each instruction, scratch reset/initialization,
    // and binding/parameter work before inspecting or mutating owned buffers.
    let operations = kernel.ir.operations.len() as u64;
    let fixed_work = operations
        .checked_add(storage.len() as u64)
        .and_then(|n| n.checked_add(scalars.len() as u64));
    let work = operations
        .checked_mul(2)
        .and_then(|n| n.checked_add(storage.len() as u64))
        .and_then(|n| n.checked_mul(u64::from(length)))
        .and_then(|n| fixed_work.and_then(|fixed| n.checked_add(fixed)))
        .ok_or_else(|| {
            fail(
                "E0502",
                "GPU reference work budget arithmetic overflow",
                Span::default(),
            )
        })?;
    if work > kernel.limits.max_reference_steps {
        return Err(fail(
            "E0502",
            "GPU reference work budget exhausted",
            Span::default(),
        ));
    }
    let atomic_bindings = kernel.atomic_bindings();
    for (buffer, (parameter_index, _, ty, _)) in buffers.iter().zip(&storage) {
        // An atomically bound buffer's extent is independent of the logical length.
        let extent = if atomic_bindings.contains(parameter_index) {
            0
        } else {
            length as usize
        };
        if buffer.ty() != *ty || buffer.len() < extent {
            return Err(fail(
                "R005",
                "GPU reference storage type/bounds mismatch",
                Span::default(),
            ));
        }
        if (0..extent).any(|i| !buffer.get(i).finite()) {
            return Err(fail(
                "E0505",
                "GPU reference inputs must be finite",
                Span::default(),
            ));
        }
    }
    let binding_numbers: BTreeMap<_, _> = storage
        .iter()
        .enumerate()
        .map(|(i, (p, ..))| (*p, i))
        .collect();
    let scalar_numbers: BTreeMap<_, _> = scalars
        .iter()
        .enumerate()
        .map(|(i, (p, ..))| (*p, i))
        .collect();
    let mut values = vec![None; kernel.ir.operations.len()];
    for lane in 0..length as usize {
        values.fill(None);
        for (id, operation) in kernel.ir.operations.iter().enumerate() {
            let get = |i: usize| values[i].expect("verified prior scalar operand");
            values[id] = match &operation.kind {
                OperationKind::Constant(v) => Some(*v),
                OperationKind::Parameter(p) => Some(parameters[scalar_numbers[p]]),
                OperationKind::Index => Some(Scalar::U32(lane as u32)),
                OperationKind::Load { binding, .. } => {
                    Some(buffers[binding_numbers[binding]].get(lane))
                }
                OperationKind::Binary { op, left, right } => {
                    Some(eval_binary(*op, get(*left), get(*right), operation.span)?)
                }
                OperationKind::Select {
                    otherwise,
                    selected,
                    condition,
                } => Some(if get(*condition) == Scalar::Bool(true) {
                    get(*selected)
                } else {
                    get(*otherwise)
                }),
                OperationKind::Store { binding, value, .. } => {
                    buffers[binding_numbers[binding]].set(lane, get(*value));
                    None
                }
                OperationKind::AtomicAdd {
                    binding,
                    index,
                    value,
                } => {
                    let buffer = &mut buffers[binding_numbers[binding]];
                    let Scalar::U32(at) = get(*index) else {
                        unreachable!("verified u32 atomic index")
                    };
                    // Ascending lanes make the first failure the minimum failing invocation.
                    if at as usize >= buffer.len() {
                        return Err(fail(
                            "R005",
                            format!(
                                "GPU reference atomic index {at} out of bounds at invocation {lane}; every output invalid"
                            ),
                            operation.span,
                        ));
                    }
                    let updated = match (buffer.get(at as usize), get(*value)) {
                        (Scalar::U32(a), Scalar::U32(b)) => Scalar::U32(a.wrapping_add(b)),
                        (Scalar::I32(a), Scalar::I32(b)) => Scalar::I32(a.wrapping_add(b)),
                        _ => unreachable!("verified integer atomic operands"),
                    };
                    buffer.set(at as usize, updated);
                    None
                }
                OperationKind::Unsupported(_) => unreachable!("verified GPU target"),
            };
        }
    }
    Ok(buffers)
}

/// Explicit experimental base architectures; architecture/family suffixes are
/// deliberately excluded until separate feature and compatibility profiles exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NvidiaArchitecture {
    Sm70,
    Sm80,
    Sm90,
    Sm120,
}
impl NvidiaArchitecture {
    pub fn parse(name: &str) -> Result<Self, Diagnostic> {
        match name {
            "sm_70" => Ok(Self::Sm70),
            "sm_80" => Ok(Self::Sm80),
            "sm_90" => Ok(Self::Sm90),
            "sm_120" => Ok(Self::Sm120),
            _ => Err(fail(
                "N001",
                "unsupported NVIDIA base architecture; expected sm_70, sm_80, sm_90 or sm_120; f/a tiers require separate profiles",
                Span::default(),
            )),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Sm70 => "sm_70",
            Self::Sm80 => "sm_80",
            Self::Sm90 => "sm_90",
            Self::Sm120 => "sm_120",
        }
    }
    pub fn compute_capability(self) -> (u32, u32) {
        match self {
            Self::Sm70 => (7, 0),
            Self::Sm80 => (8, 0),
            Self::Sm90 => (9, 0),
            Self::Sm120 => (12, 0),
        }
    }
    pub fn ptx_isa(self) -> &'static str {
        match self {
            Self::Sm70 => "6.0",
            Self::Sm80 => "7.0",
            Self::Sm90 => "7.8",
            Self::Sm120 => "8.7",
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct NvptxOptions {
    pub architecture: NvidiaArchitecture,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NvptxBinding {
    pub name: String,
    pub element: GpuType,
    pub access: Access,
    /// Bound by `gpu.atomic.add`: its extent is independent of the logical length
    /// and its output is the whole binding.
    pub atomic: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NvptxParameterKind {
    StoragePointer { binding: usize },
    StorageLength { binding: usize },
    Scalar { parameter: usize, ty: GpuType },
    LogicalLength,
    FaultPointer,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NvptxParameter {
    pub kind: NvptxParameterKind,
    pub offset: usize,
    pub size: usize,
    pub alignment: usize,
}
/// Sealed lowering of the checked elementwise IR; metadata cannot be substituted.
#[derive(Clone, Debug)]
pub struct NvptxArtifact {
    llvm_ir: String,
    reflection: String,
    entry_point: String,
    architecture: NvidiaArchitecture,
    workgroup_size: u32,
    parameters: Vec<NvptxParameter>,
    bindings: Vec<NvptxBinding>,
    requires_float_domain: bool,
    max_artifact_bytes: usize,
    source_identity: std::sync::Arc<[u8]>,
    contract_identity: String,
    debug: Option<NvptxDebugSource>,
}
impl NvptxArtifact {
    pub fn llvm_ir(&self) -> &str {
        &self.llvm_ir
    }
    pub fn reflection(&self) -> &str {
        &self.reflection
    }
    pub fn entry_point(&self) -> &str {
        &self.entry_point
    }
    pub fn architecture(&self) -> NvidiaArchitecture {
        self.architecture
    }
    pub fn workgroup_size(&self) -> u32 {
        self.workgroup_size
    }
    pub fn parameters(&self) -> &[NvptxParameter] {
        &self.parameters
    }
    pub fn bindings(&self) -> &[NvptxBinding] {
        &self.bindings
    }
    pub fn requires_float_domain(&self) -> bool {
        self.requires_float_domain
    }
    pub(crate) fn same_contract(&self, other: &Self) -> bool {
        self.source_identity == other.source_identity
            && self.contract_identity == other.contract_identity
    }
    pub fn llc_args(&self) -> Vec<String> {
        vec![
            "-mtriple=nvptx64-nvidia-cuda".into(),
            format!("-mcpu={}", self.architecture.name()),
            format!(
                "-mattr=+ptx{}",
                self.architecture.ptx_isa().replace('.', "")
            ),
            "-fp-contract=off".into(),
            "-nvptx-fma-level=0".into(),
        ]
    }
    /// Present only for an explicitly requested private line-correlation profile.
    pub fn debug_source(&self) -> Option<&NvptxDebugSource> {
        self.debug.as_ref()
    }
}
pub(crate) fn llvm_gpu_type(ty: GpuType) -> &'static str {
    match ty {
        GpuType::F32 => "float",
        GpuType::Bool => "i1",
        GpuType::I32 | GpuType::U32 => "i32",
        _ => unreachable!("verified GPU type"),
    }
}
pub(crate) fn llvm_gpu_binary(op: BinaryOp, ty: GpuType) -> &'static str {
    match op {
        BinaryOp::Add => "fadd",
        BinaryOp::Sub => "fsub",
        BinaryOp::Mul => "fmul",
        BinaryOp::WrapAdd => "add",
        BinaryOp::WrapSub => "sub",
        BinaryOp::WrapMul => "mul",
        BinaryOp::And => "and",
        BinaryOp::Or => "or",
        BinaryOp::Eq if ty == GpuType::F32 => "fcmp oeq",
        BinaryOp::Ne if ty == GpuType::F32 => "fcmp une",
        BinaryOp::Lt if ty == GpuType::F32 => "fcmp olt",
        BinaryOp::Le if ty == GpuType::F32 => "fcmp ole",
        BinaryOp::Gt if ty == GpuType::F32 => "fcmp ogt",
        BinaryOp::Ge if ty == GpuType::F32 => "fcmp oge",
        BinaryOp::Eq => "icmp eq",
        BinaryOp::Ne => "icmp ne",
        BinaryOp::Lt if ty == GpuType::I32 => "icmp slt",
        BinaryOp::Le if ty == GpuType::I32 => "icmp sle",
        BinaryOp::Gt if ty == GpuType::I32 => "icmp sgt",
        BinaryOp::Ge if ty == GpuType::I32 => "icmp sge",
        BinaryOp::Lt => "icmp ult",
        BinaryOp::Le => "icmp ule",
        BinaryOp::Gt => "icmp ugt",
        BinaryOp::Ge => "icmp uge",
    }
}

pub(crate) fn llvm_gpu_parameter_numbers(
    kernel: &CheckedKernel,
) -> (BTreeMap<usize, usize>, BTreeMap<usize, usize>) {
    let mut storage = BTreeMap::new();
    let mut scalars = BTreeMap::new();
    for (i, parameter) in kernel.ir.parameters.iter().enumerate() {
        match parameter.kind {
            ParameterKind::Storage { .. } => {
                storage.insert(i, storage.len());
            }
            ParameterKind::Scalar(_) => {
                scalars.insert(i, scalars.len());
            }
        }
    }
    (storage, scalars)
}

/// Target-neutral checked scalar operations. Target preludes own lane and pointer ABI.
pub(crate) fn emit_llvm_gpu_body(
    kernel: &CheckedKernel,
    llvm: &mut String,
    storage_numbers: &BTreeMap<usize, usize>,
    scalar_numbers: &BTreeMap<usize, usize>,
) -> Result<(), Diagnostic> {
    use std::fmt::Write;
    for (id, instruction) in kernel.ir.operations.iter().enumerate() {
        match &instruction.kind {
            OperationKind::Load { binding, .. } | OperationKind::Store { binding, .. } => {
                let n = storage_numbers[binding];
                let ty = match &instruction.kind {
                    OperationKind::Store { value, .. } => kernel.types[*value],
                    _ => kernel.types[id],
                }
                .expect("checked storage type");
                writeln!(
                    llvm,
                    "  %address{id} = getelementptr {}, ptr addrspace(1) %b{n}, i64 %lane",
                    llvm_gpu_type(ty)
                )
                .unwrap();
            }
            _ => {}
        }
        if kernel.types[id].is_some() {
            write!(llvm, "  %v{id} = ").unwrap();
        } else {
            llvm.push_str("  ");
        }
        match &instruction.kind {
            OperationKind::Constant(Scalar::F32(v)) => {
                writeln!(llvm, "bitcast i32 {} to float", v.to_bits()).unwrap()
            }
            OperationKind::Constant(Scalar::I32(v)) => writeln!(llvm, "add i32 0, {v}").unwrap(),
            OperationKind::Constant(Scalar::U32(v)) => writeln!(llvm, "add i32 0, {v}").unwrap(),
            OperationKind::Constant(Scalar::Bool(v)) => writeln!(llvm, "or i1 false, {v}").unwrap(),
            OperationKind::Parameter(p) => {
                let n = scalar_numbers[p];
                let ty = kernel.types[id].expect("checked value");
                if ty == GpuType::Bool {
                    writeln!(llvm, "icmp ne i32 %p{n}, 0").unwrap();
                } else {
                    let t = llvm_gpu_type(ty);
                    writeln!(llvm, "select i1 true, {t} %p{n}, {t} %p{n}").unwrap();
                }
            }
            OperationKind::Index => llvm.push_str("trunc i64 %lane to i32\n"),
            OperationKind::Load { .. } => {
                writeln!(
                    llvm,
                    "load {}, ptr addrspace(1) %address{id}, align 4",
                    llvm_gpu_type(kernel.types[id].expect("load type"))
                )
                .unwrap();
            }
            OperationKind::Binary { op, left, right } => {
                let ty = kernel.types[*left].expect("operand type");
                writeln!(
                    llvm,
                    "{} {} %v{left}, %v{right}",
                    llvm_gpu_binary(*op, ty),
                    llvm_gpu_type(ty)
                )
                .unwrap();
            }
            OperationKind::Select {
                otherwise,
                selected,
                condition,
            } => {
                let ty = llvm_gpu_type(kernel.types[id].expect("select type"));
                writeln!(
                    llvm,
                    "select i1 %v{condition}, {ty} %v{selected}, {ty} %v{otherwise}"
                )
                .unwrap();
            }
            OperationKind::Store { value, .. } => {
                let ty = llvm_gpu_type(kernel.types[*value].expect("store type"));
                writeln!(
                    llvm,
                    "store {ty} %v{value}, ptr addrspace(1) %address{id}, align 4"
                )
                .unwrap();
            }
            OperationKind::AtomicAdd {
                binding,
                index,
                value,
            } => {
                let n = storage_numbers[binding];
                writeln!(
                    llvm,
                    "%atomicindex{id} = zext i32 %v{index} to i64\n  %atomicoob{id} = icmp uge i64 %atomicindex{id}, %len{n}\n  br i1 %atomicoob{id}, label %atomicfault{id}, label %atomic{id}\natomicfault{id}:\n  %atomiclane{id} = trunc i64 %lane to i32\n  %atomicold{id} = atomicrmw umin ptr addrspace(1) %fault, i32 %atomiclane{id} monotonic, align 4\n  br label %exit\natomic{id}:\n  %atomicaddress{id} = getelementptr i32, ptr addrspace(1) %b{n}, i64 %atomicindex{id}\n  %atomicprev{id} = atomicrmw add ptr addrspace(1) %atomicaddress{id}, i32 %v{value} monotonic, align 4"
                )
                .unwrap();
            }
            OperationKind::Unsupported(_) => unreachable!("checked target instructions"),
        }
        if llvm.len() > kernel.limits.max_artifact_bytes {
            return Err(fail(
                "N002",
                "LLVM GPU artifact byte budget exhausted",
                instruction.span,
            ));
        }
    }
    Ok(())
}
/// Lower the same immutable IR used by WGSL, with no parser or unchecked escape.
pub fn emit_nvptx(
    kernel: &CheckedKernel,
    options: &NvptxOptions,
) -> Result<NvptxArtifact, Diagnostic> {
    let storage = kernel.storage_parameters();
    let scalars = kernel.scalar_parameters();
    let (storage_numbers, scalar_numbers) = llvm_gpu_parameter_numbers(kernel);
    let entry_point = format!(
        "khan_kernel_{}",
        kernel
            .ir
            .name
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let mut parameters = Vec::new();
    let mut declarations = Vec::new();
    let mut offset = 0usize;
    let mut parameter = |kind, size, alignment| {
        offset = offset.div_ceil(alignment) * alignment;
        parameters.push(NvptxParameter {
            kind,
            offset,
            size,
            alignment,
        });
        offset += size;
    };
    for (n, _) in storage.iter().enumerate() {
        parameter(NvptxParameterKind::StoragePointer { binding: n }, 8, 8);
        declarations.push(format!("ptr addrspace(1) %b{n}"));
        parameter(NvptxParameterKind::StorageLength { binding: n }, 8, 8);
        declarations.push(format!("i64 %len{n}"));
    }
    for (n, (_, _, ty)) in scalars.iter().enumerate() {
        parameter(
            NvptxParameterKind::Scalar {
                parameter: n,
                ty: *ty,
            },
            4,
            4,
        );
        declarations.push(format!(
            "{} %p{n}",
            if *ty == GpuType::F32 { "float" } else { "i32" }
        ));
    }
    parameter(NvptxParameterKind::LogicalLength, 4, 4);
    declarations.push("i32 %length".into());
    parameter(NvptxParameterKind::FaultPointer, 8, 8);
    declarations.push("ptr addrspace(1) %fault".into());
    let mut llvm = String::from(
        "; Khan experimental elementwise-nvptx-0, no device qualification.\ntarget triple = \"nvptx64-nvidia-cuda\"\n",
    );
    for register in ["tid.x", "ntid.x", "ctaid.x", "ctaid.y", "ctaid.z"] {
        llvm += &format!("declare i32 @llvm.nvvm.read.ptx.sreg.{register}()\n");
    }
    llvm += &format!(
        "define ptx_kernel void @{entry_point}({}) \"nvvm.reqntid\"=\"{},1,1\" {{\nentry:\n",
        declarations.join(", "),
        kernel.schedule.workgroup_size
    );
    llvm += "  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()\n  %ntid = call i32 @llvm.nvvm.read.ptx.sreg.ntid.x()\n  %block = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()\n  %blocky = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()\n  %blockz = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.z()\n  %offy = icmp ne i32 %blocky, 0\n  %offz = icmp ne i32 %blockz, 0\n  %offaxis = or i1 %offy, %offz\n  %tid64 = zext i32 %tid to i64\n  %ntid64 = zext i32 %ntid to i64\n  %block64 = zext i32 %block to i64\n  %base = mul i64 %block64, %ntid64\n  %lane = add i64 %base, %tid64\n  %length64 = zext i32 %length to i64\n  %outside = icmp uge i64 %lane, %length64\n  %skip = or i1 %offaxis, %outside\n  br i1 %skip, label %exit, label %bounds\nbounds:\n";
    // Atomically bound buffers are bounds-checked per atomic add, not per lane.
    let atomic_bindings = kernel.atomic_bindings();
    let mut short = String::new();
    for (n, (parameter_index, ..)) in storage.iter().enumerate() {
        if atomic_bindings.contains(parameter_index) {
            continue;
        }
        llvm += &format!("  %short{n} = icmp uge i64 %lane, %len{n}\n");
        if short.is_empty() {
            short = format!("%short{n}");
        } else {
            llvm += &format!("  %anyshort{n} = or i1 {short}, %short{n}\n");
            short = format!("%anyshort{n}");
        }
    }
    if short.is_empty() {
        short = "false".into();
    }
    llvm += &format!(
        "  br i1 {short}, label %faulted, label %body\nfaulted:\n  %faultlane = trunc i64 %lane to i32\n  %oldfault = atomicrmw umin ptr addrspace(1) %fault, i32 %faultlane monotonic, align 4\n  br label %exit\nbody:\n"
    );
    emit_llvm_gpu_body(kernel, &mut llvm, &storage_numbers, &scalar_numbers)?;
    llvm += "  br label %exit\nexit:\n  ret void\n}\n";
    let bindings = storage
        .iter()
        .map(|(parameter_index, p, element, access)| NvptxBinding {
            name: p.name.clone(),
            element: *element,
            access: *access,
            atomic: atomic_bindings.contains(parameter_index),
        })
        .collect::<Vec<_>>();
    let requires_float_domain = kernel.types.contains(&Some(GpuType::F32))
        || kernel.ir.parameters.iter().any(|p| {
            matches!(
                p.kind,
                ParameterKind::Scalar(GpuType::F32)
                    | ParameterKind::Storage {
                        element: GpuType::F32,
                        ..
                    }
            )
        });
    let fields = parameters
        .iter()
        .enumerate()
        .map(|(index, p)| {
            let kind = match p.kind {
                NvptxParameterKind::StoragePointer { binding } => {
                    format!("\"kind\":\"storage-pointer\",\"binding\":{binding}")
                }
                NvptxParameterKind::StorageLength { binding } => {
                    format!("\"kind\":\"storage-length-u64\",\"binding\":{binding}")
                }
                NvptxParameterKind::Scalar { parameter, ty } => format!(
                    "\"kind\":\"scalar\",\"parameter\":{parameter},\"type\":{},\"wireType\":{}",
                    json(ty.name()),
                    json(ty.wire())
                ),
                NvptxParameterKind::LogicalLength => "\"kind\":\"logical-length-u32\"".into(),
                NvptxParameterKind::FaultPointer => "\"kind\":\"fault-pointer\"".into(),
            };
            format!(
                "{{\"index\":{index},{kind},\"offset\":{},\"size\":{},\"alignment\":{}}}",
                p.offset, p.size, p.alignment
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let binding_json = bindings
        .iter()
        .map(|b| {
            format!(
                "{{\"name\":{},\"element\":{},\"access\":{},\"initialized\":true{}}}",
                json(&b.name),
                json(b.element.name()),
                json(if b.access == Access::Read {
                    "read"
                } else {
                    "read_write"
                }),
                if b.atomic { ",\"atomic\":true" } else { "" }
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let reflection = format!(
        "{{\"schemaVersion\":1,\"kind\":\"khan-nvptx-kernel\",\"abiVersion\":\"elementwise-nvptx-0\",\"targetTriple\":\"nvptx64-nvidia-cuda\",\"architecture\":{},\"ptxIsa\":{},\"entryPoint\":{},\"block\":[{},1,1],\"launch\":\"ceil(logicalLength/blockX),1,1\",\"parameterBytes\":{offset},\"parameters\":[{fields}],\"bindings\":[{binding_json}],\"aliasPolicy\":\"disjoint-data-and-fault-allocations\",\"requiresFloatDomain\":{requires_float_domain},\"floatDomain\":\"caller-assumed-finite-inputs-intermediates-outputs\",\"fault\":{{\"kind\":\"bounds-min-lane-v0\",\"initialValue\":4294967295,\"code\":\"R005\",\"completion\":\"stream-completion-and-fault-readback\",\"failedOutputs\":\"invalid\"}},\"qualification\":\"not-qualified\"}}\n",
        json(options.architecture.name()),
        json(options.architecture.ptx_isa()),
        json(&entry_point),
        kernel.schedule.workgroup_size
    );
    if llvm.len() > kernel.limits.max_artifact_bytes
        || reflection.len() > kernel.limits.max_artifact_bytes
    {
        return Err(fail(
            "N002",
            "NVPTX artifact byte budget exhausted",
            Span::default(),
        ));
    }
    let contract_identity = format!(
        "elementwise-nvptx-0|{:?}|{}|{:?}|{:?}|{}",
        kernel.limits.numeric_mode,
        kernel.schedule.workgroup_size,
        parameters,
        bindings,
        requires_float_domain
    );
    Ok(NvptxArtifact {
        llvm_ir: llvm,
        reflection,
        entry_point,
        architecture: options.architecture,
        workgroup_size: kernel.schedule.workgroup_size,
        parameters,
        bindings,
        requires_float_domain,
        max_artifact_bytes: kernel.limits.max_artifact_bytes.min(1_048_576),
        source_identity: kernel.source_identity.clone(),
        contract_identity,
        debug: None,
    })
}

/// Description of one fixed collective/tensor pass kernel. Passes reuse the
/// elementwise native parameter ABI (pointer/length per binding, scalars, logical
/// length, private fault pointer) so the same pinned llc, ptxas and cubin validation
/// apply. Callers write the body after the `entry:` label; it may use `%b{n}`,
/// `%len{n}` (i64 element counts), `%p{n}`, `%length` and `%fault`.
pub(crate) struct NativePassSpec<'a> {
    pub family: &'a str,
    pub entry: String,
    pub declarations: &'a str,
    pub body: String,
    pub bindings: Vec<NvptxBinding>,
    pub scalars: Vec<GpuType>,
    pub workgroup_size: u32,
    /// Marks the function convergent so its body may bind convergence-control
    /// tokens to its barriers.
    pub convergent: bool,
    pub identity: Vec<u8>,
    /// Present only for optimized schedules: distinguishes portable exact kernels from
    /// specialized (target-instruction) variants in the sealed reflection and contract.
    pub variant: Option<NativeVariant<'a>>,
}
/// How an optimized native pass is classified in its artifact (K008-AC04).
pub(crate) struct NativeVariant<'a> {
    /// `portable-exact` or `specialized-nvidia`.
    pub class: &'a str,
    pub schedule: &'a str,
    pub numeric: &'a str,
}
pub(crate) fn assemble_native_pass(
    spec: NativePassSpec<'_>,
    options: &NvptxOptions,
) -> Result<NvptxArtifact, Diagnostic> {
    let mut parameters = Vec::new();
    let mut declarations = Vec::new();
    let mut offset = 0usize;
    let mut parameter = |kind, size, alignment| {
        offset = offset.div_ceil(alignment) * alignment;
        parameters.push(NvptxParameter {
            kind,
            offset,
            size,
            alignment,
        });
        offset += size;
    };
    for n in 0..spec.bindings.len() {
        parameter(NvptxParameterKind::StoragePointer { binding: n }, 8, 8);
        declarations.push(format!("ptr addrspace(1) %b{n}"));
        parameter(NvptxParameterKind::StorageLength { binding: n }, 8, 8);
        declarations.push(format!("i64 %len{n}"));
    }
    for (n, ty) in spec.scalars.iter().enumerate() {
        parameter(
            NvptxParameterKind::Scalar {
                parameter: n,
                ty: *ty,
            },
            4,
            4,
        );
        declarations.push(format!(
            "{} %p{n}",
            if *ty == GpuType::F32 { "float" } else { "i32" }
        ));
    }
    parameter(NvptxParameterKind::LogicalLength, 4, 4);
    declarations.push("i32 %length".into());
    parameter(NvptxParameterKind::FaultPointer, 8, 8);
    declarations.push("ptr addrspace(1) %fault".into());
    let llvm = format!(
        "; Khan experimental collective-nvptx-0, no device qualification.\ntarget triple = \"nvptx64-nvidia-cuda\"\n{}define ptx_kernel void @{}({}) {}\"nvvm.reqntid\"=\"{},1,1\" {{\nentry:\n{}}}\n",
        spec.declarations,
        spec.entry,
        declarations.join(", "),
        if spec.convergent { "convergent " } else { "" },
        spec.workgroup_size,
        spec.body
    );
    let fields = parameters
        .iter()
        .enumerate()
        .map(|(index, p)| {
            let kind = match p.kind {
                NvptxParameterKind::StoragePointer { binding } => {
                    format!("\"kind\":\"storage-pointer\",\"binding\":{binding}")
                }
                NvptxParameterKind::StorageLength { binding } => {
                    format!("\"kind\":\"storage-length-u64\",\"binding\":{binding}")
                }
                NvptxParameterKind::Scalar { parameter, ty } => format!(
                    "\"kind\":\"scalar\",\"parameter\":{parameter},\"type\":{},\"wireType\":{}",
                    json(ty.name()),
                    json(ty.wire())
                ),
                NvptxParameterKind::LogicalLength => "\"kind\":\"logical-length-u32\"".into(),
                NvptxParameterKind::FaultPointer => "\"kind\":\"fault-pointer\"".into(),
            };
            format!(
                "{{\"index\":{index},{kind},\"offset\":{},\"size\":{},\"alignment\":{}}}",
                p.offset, p.size, p.alignment
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let binding_json = spec
        .bindings
        .iter()
        .map(|b| {
            format!(
                "{{\"name\":{},\"element\":{},\"access\":{},\"initialized\":true}}",
                json(&b.name),
                json(b.element.name()),
                json(if b.access == Access::Read {
                    "read"
                } else {
                    "read_write"
                })
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let variant_json = spec.variant.as_ref().map_or(String::new(), |variant| {
        format!(
            "\"variant\":{{\"class\":{},\"schedule\":{},\"numeric\":{}}},",
            json(variant.class),
            json(variant.schedule),
            json(variant.numeric)
        )
    });
    let reflection = format!(
        "{{\"schemaVersion\":1,\"kind\":\"khan-nvptx-kernel\",\"abiVersion\":\"collective-nvptx-0\",\"family\":{},{variant_json}\"targetTriple\":\"nvptx64-nvidia-cuda\",\"architecture\":{},\"ptxIsa\":{},\"entryPoint\":{},\"block\":[{},1,1],\"parameterBytes\":{offset},\"parameters\":[{fields}],\"bindings\":[{binding_json}],\"aliasPolicy\":\"disjoint-data-and-fault-allocations\",\"requiresFloatDomain\":false,\"fault\":{{\"kind\":\"min-logical-index-v0\",\"initialValue\":4294967295,\"completion\":\"stream-completion-and-fault-readback\",\"failedOutputs\":\"invalid\"}},\"qualification\":\"not-qualified\"}}\n",
        json(spec.family),
        json(options.architecture.name()),
        json(options.architecture.ptx_isa()),
        json(&spec.entry),
        spec.workgroup_size
    );
    let max_artifact_bytes = GpuLimits::default().max_artifact_bytes;
    if llvm.len() > max_artifact_bytes || reflection.len() > max_artifact_bytes {
        return Err(fail(
            "N002",
            "NVPTX artifact byte budget exhausted",
            Span::default(),
        ));
    }
    let mut contract_identity = format!(
        "collective-nvptx-0|{}|{}|{:?}|{:?}",
        spec.family, spec.workgroup_size, parameters, spec.bindings
    );
    if let Some(variant) = &spec.variant {
        contract_identity.push_str(&format!(
            "|variant={}/{}/{}",
            variant.class, variant.schedule, variant.numeric
        ));
    }
    Ok(NvptxArtifact {
        llvm_ir: llvm,
        reflection,
        entry_point: spec.entry,
        architecture: options.architecture,
        workgroup_size: spec.workgroup_size,
        parameters,
        bindings: spec.bindings,
        requires_float_domain: false,
        max_artifact_bytes,
        source_identity: spec.identity.into(),
        contract_identity,
        debug: None,
    })
}

/// A checked source operation, not a promise that optimization retains an instruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NvptxDebugLocation {
    pub operation: usize,
    pub span: Span,
    pub line: u32,
    /// One-based UTF-8 byte column, matching Khan's source spans.
    pub column: u32,
    /// `checked-operation` for the elementwise profile; for the native-program
    /// profile the role classification of the generated LLVM instruction.
    pub role: &'static str,
}

/// Elementwise profile: lines of the checked Khan source.
pub(crate) const PROFILE_NATIVE_LINES: &str = "native-lines-v1";
/// Native-program profile: lines of the generated, content-addressed kernel LLVM text.
pub(crate) const PROFILE_NATIVE_PROGRAM_LINES: &str = "native-program-lines-v1";

/// Khan source witness of a native program: the exact source bytes and the span of the
/// tensor word that produced it. Only crate lowerings that hold a checked source witness
/// can construct one, so a caller cannot attach provenance to a program.
#[derive(Clone, Debug)]
pub struct NativeKhanOrigin {
    source: std::sync::Arc<str>,
    source_sha256: String,
    span: Span,
    line: u32,
    column: u32,
}
impl NativeKhanOrigin {
    pub(crate) fn new(source: &str, source_sha256: &str, span: Span) -> Result<Self, Diagnostic> {
        if crate::digest::sha256_hex(source.as_bytes()) != source_sha256 {
            return Err(nvptx_tool_error(
                "native debug origin differs from the checked source digest",
            ));
        }
        if span.start >= span.end
            || span.end > source.len()
            || !source.is_char_boundary(span.start)
            || !source.is_char_boundary(span.end)
            || source.len() > 1_048_576
        {
            return Err(nvptx_tool_error(
                "native debug origin span is not a checked UTF-8 source range",
            ));
        }
        let line = source[..span.start].bytes().filter(|b| *b == b'\n').count() + 1;
        let column = span.start - source[..span.start].rfind('\n').map_or(0, |i| i + 1) + 1;
        if column > u16::MAX as usize {
            return Err(nvptx_tool_error(
                "native debug origin column exceeds LLVM location range",
            ));
        }
        Ok(Self {
            source: source.into(),
            source_sha256: source_sha256.into(),
            span,
            line: line as u32,
            column: column as u32,
        })
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn source_sha256(&self) -> &str {
        &self.source_sha256
    }
    /// Virtual filename of the private source snapshot, content-addressed.
    pub fn filename(&self) -> String {
        format!("khan-{}.kh", self.source_sha256)
    }
    /// The tensor word's half-open byte span.
    pub fn span(&self) -> Span {
        self.span
    }
    pub fn line(&self) -> u32 {
        self.line
    }
    pub fn column(&self) -> u32 {
        self.column
    }
    /// The exact tensor word text.
    pub fn word(&self) -> &str {
        &self.source[self.span.start..self.span.end]
    }
    pub(crate) fn json(&self) -> String {
        format!(
            "{{\"file\":{},\"sha256\":{},\"start\":{},\"end\":{},\"line\":{},\"byteColumn\":{},\"word\":{}}}",
            json(&self.filename()),
            json(&self.source_sha256),
            self.span.start,
            self.span.end,
            self.line,
            self.column,
            json(self.word())
        )
    }
}

/// Private source correlation. Construction requires the original checked source
/// (elementwise) or a sealed generated kernel (native program).
#[derive(Clone, Debug)]
pub struct NvptxDebugSource {
    profile: &'static str,
    filename: String,
    source: std::sync::Arc<[u8]>,
    locations: Vec<NvptxDebugLocation>,
    line_map: String,
    origin: Option<NativeKhanOrigin>,
}
impl NvptxDebugSource {
    pub fn profile(&self) -> &str {
        self.profile
    }
    pub fn filename(&self) -> &str {
        &self.filename
    }
    pub fn source(&self) -> &[u8] {
        &self.source
    }
    pub fn locations(&self) -> &[NvptxDebugLocation] {
        &self.locations
    }
    pub fn line_map(&self) -> &str {
        &self.line_map
    }
    /// Khan source witness of the program that produced this generated kernel, if any.
    pub fn origin(&self) -> Option<&NativeKhanOrigin> {
        self.origin.as_ref()
    }
}

/// Explicitly opt into private line tables. No caller path or source is embedded
/// in ordinary artifacts. The virtual filename is relative and content-addressed.
pub fn emit_nvptx_debug(
    kernel: &CheckedKernel,
    options: &NvptxOptions,
    source: &str,
) -> Result<NvptxArtifact, Diagnostic> {
    use std::fmt::Write;
    if kernel.has_atomics() {
        return Err(fail(
            "E0503",
            "the native debug profile covers only straight-line kernels; gpu.atomic.add branches on its bounds check",
            Span::default(),
        ));
    }
    if !kernel.has_checked_source || source.as_bytes() != kernel.source_identity.as_ref() {
        return Err(nvptx_tool_error(
            "debug source differs from checked source and spans",
        ));
    }
    let mut artifact = emit_nvptx(kernel, options)?;
    let source_sha = crate::digest::sha256_hex(source.as_bytes());
    let filename = format!("khan-{source_sha}.kh");
    let mut locations = Vec::with_capacity(kernel.ir.operations.len());
    let mut rows = String::new();
    let line_starts = std::iter::once(0)
        .chain(
            source
                .bytes()
                .enumerate()
                .filter_map(|(index, byte)| (byte == b'\n').then_some(index + 1)),
        )
        .collect::<Vec<_>>();
    for (operation, instruction) in kernel.ir.operations.iter().enumerate() {
        let span = instruction.span;
        if span.start >= span.end
            || span.end > source.len()
            || !source.is_char_boundary(span.start)
            || !source.is_char_boundary(span.end)
        {
            return Err(nvptx_tool_error(
                "debug span is not a checked UTF-8 source range",
            ));
        }
        let line = line_starts.partition_point(|start| *start <= span.start);
        let column = span.start - line_starts[line - 1] + 1;
        if line > u32::MAX as usize || column > u16::MAX as usize {
            return Err(nvptx_tool_error(
                "debug line/column exceeds LLVM location range",
            ));
        }
        if operation != 0 {
            rows.push(',');
        }
        write!(
            rows,
            "{{\"operation\":{operation},\"start\":{},\"end\":{},\"line\":{line},\"byteColumn\":{column},\"llvmLocation\":{}}}",
            span.start, span.end, operation + 10
        ).unwrap();
        locations.push(NvptxDebugLocation {
            operation,
            span,
            line: line as u32,
            column: column as u32,
            role: "checked-operation",
        });
    }
    // Keep the shared scalar emitter and AMD output unchanged. Its checked,
    // straight-line operation groups have one instruction, plus one address
    // instruction for loads/stores. Reject a changed emitter shape explicitly.
    let (prelude, rest) = artifact
        .llvm_ir
        .split_once("body:\n")
        .ok_or_else(|| nvptx_tool_error("NVPTX debug body boundary missing"))?;
    let (body, epilogue) = rest
        .split_once("  br label %exit\nexit:\n")
        .ok_or_else(|| nvptx_tool_error("NVPTX debug exit boundary missing"))?;
    let mut lines = body.lines();
    let mut annotated = String::with_capacity(artifact.llvm_ir.len() + rows.len());
    annotated.push_str(prelude);
    annotated.push_str("body:\n");
    for location in &locations {
        let id = location.operation;
        let instruction = &kernel.ir.operations[id];
        if matches!(
            instruction.kind,
            OperationKind::Load { .. } | OperationKind::Store { .. }
        ) {
            let address = lines
                .next()
                .ok_or_else(|| nvptx_tool_error("NVPTX debug address instruction missing"))?;
            if !address.starts_with(&format!("  %address{id} = getelementptr ")) {
                return Err(nvptx_tool_error("NVPTX debug address instruction drift"));
            }
            writeln!(annotated, "{address}, !dbg !{}", id + 10).unwrap();
        }
        let line = lines
            .next()
            .ok_or_else(|| nvptx_tool_error("NVPTX debug scalar instruction missing"))?;
        let expected = if kernel.types[id].is_some() {
            format!("  %v{id} = ")
        } else {
            "  store ".into()
        };
        if !line.starts_with(&expected) {
            return Err(nvptx_tool_error("NVPTX debug scalar instruction drift"));
        }
        writeln!(annotated, "{line}, !dbg !{}", id + 10).unwrap();
    }
    if lines.next().is_some() {
        return Err(nvptx_tool_error(
            "NVPTX debug unexpected scalar instruction",
        ));
    }
    annotated.push_str("  br label %exit\nexit:\n");
    annotated.push_str(epilogue);
    let declaration = format!(
        "\"nvvm.reqntid\"=\"{},1,1\" {{",
        kernel.schedule.workgroup_size
    );
    if annotated.matches(&declaration).count() != 1 {
        return Err(nvptx_tool_error("NVPTX debug kernel declaration drift"));
    }
    annotated = annotated.replacen(
        &declaration,
        &format!(
            "\"nvvm.reqntid\"=\"{},1,1\" !dbg !2 {{",
            kernel.schedule.workgroup_size
        ),
        1,
    );
    writeln!(
        annotated,
        "!llvm.dbg.cu = !{{!0}}\n!llvm.module.flags = !{{!5, !6}}\n\
         !0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, producer: \"Khan native line correlation v1\", isOptimized: true, runtimeVersion: 0, emissionKind: DebugDirectivesOnly)\n\
         !1 = !DIFile(filename: \"{filename}\", directory: \".\")\n\
         !2 = distinct !DISubprogram(name: \"{}\", linkageName: \"{}\", scope: !1, file: !1, line: 1, type: !3, scopeLine: 1, spFlags: DISPFlagDefinition | DISPFlagOptimized, unit: !0)\n\
         !3 = !DISubroutineType(types: !4)\n!4 = !{{}}\n\
         !5 = !{{i32 2, !\"Debug Info Version\", i32 3}}\n\
         !6 = !{{i32 2, !\"Dwarf Version\", i32 2}}",
        artifact.entry_point, artifact.entry_point
    ).unwrap();
    for location in &locations {
        writeln!(
            annotated,
            "!{} = !DILocation(line: {}, column: {}, scope: !2)",
            location.operation + 10,
            location.line,
            location.column
        )
        .unwrap();
    }
    let line_map = format!(
        "{{\"schemaVersion\":1,\"kind\":\"khan-private-nvptx-line-map\",\"profile\":\"native-lines-v1\",\"filename\":{},\"sourceSha256\":{},\"llvmSha256\":{},\"architecture\":{},\"ptxIsa\":{},\"entryPoint\":{},\"contractSha256\":{},\"reflectionSha256\":{},\"locations\":[{rows}],\"scope\":\"checked-elementwise-operations;optimized-many-to-many;no-locals-or-stepping-guarantee\"}}\n",
        json(&filename),
        json(&source_sha),
        json(&crate::digest::sha256_hex(annotated.as_bytes())),
        json(artifact.architecture.name()),
        json(artifact.architecture.ptx_isa()),
        json(&artifact.entry_point),
        json(&crate::digest::sha256_hex(
            artifact.contract_identity.as_bytes()
        )),
        json(&crate::digest::sha256_hex(artifact.reflection.as_bytes()))
    );
    if annotated.len() > artifact.max_artifact_bytes
        || line_map.len() > artifact.max_artifact_bytes
        || source.len() > artifact.max_artifact_bytes
    {
        return Err(nvptx_tool_error("NVPTX private debug artifact byte budget"));
    }
    artifact.llvm_ir = annotated;
    artifact.debug = Some(NvptxDebugSource {
        profile: PROFILE_NATIVE_LINES,
        filename,
        source: kernel.source_identity.clone(),
        locations,
        line_map,
        origin: None,
    });
    Ok(artifact)
}

/// Role of one generated LLVM instruction. The kernels are fixed templates, so the role
/// comes from the instruction text and its basic block, not from a Khan statement.
/// `guards` accumulates the values derived from the logical or physical length.
fn native_line_role(
    line: &str,
    block: &str,
    guards: &mut std::collections::HashSet<String>,
) -> &'static str {
    let text = line.trim();
    let (result, op) = match text.split_once(" = ") {
        Some((lhs, rhs)) if lhs.starts_with('%') && !lhs.contains(' ') => (Some(lhs), rhs),
        _ => (None, text),
    };
    let opcode = op.split_whitespace().next().unwrap_or("");
    if op.contains("@llvm.nvvm.barrier") {
        return "barrier";
    }
    if op.contains("@llvm.experimental.convergence") {
        return "convergence-token";
    }
    if op.contains("@llvm.nvvm.read.ptx.sreg") {
        return "thread-index";
    }
    if block.contains("fault") || opcode == "atomicrmw" && op.contains("%fault") {
        return "fault-path";
    }
    match opcode {
        "atomicrmw" | "cmpxchg" => return "atomic",
        "load" => {
            return if op.contains("addrspace(3)") {
                "shared-load"
            } else {
                "global-load"
            };
        }
        "store" => {
            return if op.contains("addrspace(3)") {
                "shared-store"
            } else {
                "global-store"
            };
        }
        "getelementptr" => return "address",
        _ => {}
    }
    // Initial guard values are the logical length, the physical binding lengths and the
    // extent scalars (`%length`, `%lenN`, `%pN`); compares derived from them are guards.
    let is_guard_operand = |token: &str, guards: &std::collections::HashSet<String>| {
        let numbered = |prefix: &str| {
            token
                .strip_prefix(prefix)
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        };
        token == "%length" || numbered("%len") || numbered("%p") || guards.contains(token)
    };
    let guarded = op
        .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '%' | '_' | '.')))
        .filter(|token| token.starts_with('%'))
        .any(|token| is_guard_operand(token, guards));
    if guarded && matches!(opcode, "icmp" | "or" | "and" | "xor" | "zext" | "trunc") {
        if let Some(result) = result {
            guards.insert(result.to_owned());
        }
        return "bounds-guard";
    }
    if opcode == "br" && op.starts_with("br i1 ") && guarded {
        return "bounds-guard";
    }
    if op.contains("@llvm.nvvm.mma") {
        return "tensor-core-mma";
    }
    if op.contains("@llvm.nvvm.cp.async") {
        return "async-copy";
    }
    if matches!(opcode, "br" | "ret" | "phi" | "unreachable") {
        return "control-flow";
    }
    if opcode.starts_with('f')
        || matches!(opcode, "uitofp" | "sitofp")
        || op.contains("@llvm.floor.")
        || op.contains("@llvm.fma.")
    {
        return "float-arithmetic";
    }
    if matches!(
        opcode,
        "add"
            | "sub"
            | "mul"
            | "udiv"
            | "sdiv"
            | "urem"
            | "srem"
            | "shl"
            | "lshr"
            | "ashr"
            | "and"
            | "or"
            | "xor"
            | "icmp"
            | "zext"
            | "sext"
            | "trunc"
    ) {
        return "integer-arithmetic";
    }
    "arithmetic"
}

/// Explicit private line profile (`native-program-lines-v1`) for one fixed generated
/// collective, softmax or tile kernel. These kernels are not parsed from Khan statements,
/// so SASS correlates to lines of the generated LLVM text. That text is the content-addressed
/// virtual file `khan-<sha256 of the ordinary, unannotated LLVM>.ll`; annotation only
/// appends `, !dbg` to existing instruction lines, so every line number names the same line
/// in the ordinary artifact. The map records each line's role and the originating Khan
/// tensor word, when a checked source witness produced the program.
pub(crate) fn emit_native_pass_debug(
    base: &NvptxArtifact,
    origin: Option<&NativeKhanOrigin>,
) -> Result<NvptxArtifact, Diagnostic> {
    use std::fmt::Write;
    if base.debug.is_some() {
        return Err(nvptx_tool_error(
            "native pass already carries a private debug profile",
        ));
    }
    let family = base
        .contract_identity
        .strip_prefix("collective-nvptx-0|")
        .and_then(|rest| rest.split('|').next())
        .ok_or_else(|| nvptx_tool_error("native program debug requires a generated native pass"))?;
    let text = base.llvm_ir.as_str();
    if text.contains("!dbg") || text.contains("!llvm") || text.contains("\n!") {
        return Err(nvptx_tool_error(
            "generated native pass already carries metadata",
        ));
    }
    let virtual_sha = crate::digest::sha256_hex(text.as_bytes());
    let filename = format!("khan-{virtual_sha}.ll");
    let declaration = format!("\"nvvm.reqntid\"=\"{},1,1\" {{", base.workgroup_size);
    let mut annotated = String::with_capacity(text.len() * 2);
    let mut locations = Vec::new();
    let mut rows = String::new();
    let mut counts = std::collections::BTreeMap::<&'static str, usize>::new();
    let mut guards = std::collections::HashSet::new();
    let mut block = String::new();
    // 0: before the kernel definition, 1: expecting `entry:`, 2: body, 3: after the closing brace.
    let mut state = 0;
    let mut offset = 0usize;
    for (index, raw) in text.split_inclusive('\n').enumerate() {
        let line = raw.strip_suffix('\n').unwrap_or(raw);
        let start = offset;
        offset += raw.len();
        match state {
            0 if line.starts_with("define ptx_kernel void @") => {
                if !line.ends_with(&declaration) {
                    return Err(nvptx_tool_error("NVPTX debug kernel declaration drift"));
                }
                annotated.push_str(&line[..line.len() - 1]);
                annotated.push_str("!dbg !2 {\n");
                state = 1;
            }
            0 | 3 => {
                if state == 3 && !line.trim().is_empty() {
                    return Err(nvptx_tool_error("NVPTX debug trailing text after kernel"));
                }
                annotated.push_str(raw);
            }
            1 => {
                if line != "entry:" {
                    return Err(nvptx_tool_error("NVPTX debug entry block drift"));
                }
                block = "entry".into();
                annotated.push_str(raw);
                state = 2;
            }
            _ if line == "}" => {
                annotated.push_str(raw);
                state = 3;
            }
            _ if line.starts_with("  ") && !line.trim().is_empty() => {
                if line.contains(';') || !raw.ends_with('\n') {
                    return Err(nvptx_tool_error(
                        "NVPTX debug instruction has an unsupported comment or ending",
                    ));
                }
                let ordinal = locations.len();
                let indent = line.len() - line.trim_start().len();
                let role = native_line_role(line, &block, &mut guards);
                *counts.entry(role).or_default() += 1;
                writeln!(annotated, "{line}, !dbg !{}", ordinal + 10).unwrap();
                if ordinal != 0 {
                    rows.push(',');
                }
                write!(
                    rows,
                    "{{\"ordinal\":{ordinal},\"line\":{},\"role\":{},\"block\":{}}}",
                    index + 1,
                    json(role),
                    json(&block)
                )
                .unwrap();
                locations.push(NvptxDebugLocation {
                    operation: ordinal,
                    span: Span {
                        start: start + indent,
                        end: start + line.len(),
                    },
                    line: u32::try_from(index + 1)
                        .map_err(|_| nvptx_tool_error("debug line exceeds LLVM location range"))?,
                    column: (indent + 1) as u32,
                    role,
                });
            }
            _ if !line.starts_with(' ') && line.ends_with(':') && !line.contains(' ') => {
                block = line[..line.len() - 1].into();
                annotated.push_str(raw);
            }
            _ => return Err(nvptx_tool_error("NVPTX debug unexpected kernel text")),
        }
    }
    if state != 3 || locations.is_empty() {
        return Err(nvptx_tool_error("NVPTX debug kernel boundary missing"));
    }
    writeln!(
        annotated,
        "!llvm.dbg.cu = !{{!0}}\n!llvm.module.flags = !{{!5, !6}}\n\
         !0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, producer: \"Khan native program line correlation v1\", isOptimized: true, runtimeVersion: 0, emissionKind: DebugDirectivesOnly)\n\
         !1 = !DIFile(filename: \"{filename}\", directory: \".\")\n\
         !2 = distinct !DISubprogram(name: \"{}\", linkageName: \"{}\", scope: !1, file: !1, line: 1, type: !3, scopeLine: 1, spFlags: DISPFlagDefinition | DISPFlagOptimized, unit: !0)\n\
         !3 = !DISubroutineType(types: !4)\n!4 = !{{}}\n\
         !5 = !{{i32 2, !\"Debug Info Version\", i32 3}}\n\
         !6 = !{{i32 2, !\"Dwarf Version\", i32 2}}",
        base.entry_point, base.entry_point
    )
    .unwrap();
    for location in &locations {
        writeln!(
            annotated,
            "!{} = !DILocation(line: {}, column: {}, scope: !2)",
            location.operation + 10,
            location.line,
            location.column
        )
        .unwrap();
    }
    let role_counts = counts
        .iter()
        .map(|(role, count)| format!("{}:{count}", json(role)))
        .collect::<Vec<_>>()
        .join(",");
    let line_map = format!(
        "{{\"schemaVersion\":1,\"kind\":\"khan-private-nvptx-line-map\",\"profile\":{},\"filename\":{},\"sourceSha256\":{},\"llvmSha256\":{},\"architecture\":{},\"ptxIsa\":{},\"entryPoint\":{},\"family\":{},\"contractSha256\":{},\"reflectionSha256\":{},\"khanSource\":{},\"provenance\":{},\"locations\":[{rows}],\"roleCounts\":{{{role_counts}}},\"scope\":\"generated-kernel-llvm-lines;optimized-many-to-many;no-locals-or-stepping-guarantee\"}}\n",
        json(PROFILE_NATIVE_PROGRAM_LINES),
        json(&filename),
        json(&virtual_sha),
        json(&crate::digest::sha256_hex(annotated.as_bytes())),
        json(base.architecture.name()),
        json(base.architecture.ptx_isa()),
        json(&base.entry_point),
        json(family),
        json(&crate::digest::sha256_hex(
            base.contract_identity.as_bytes()
        )),
        json(&crate::digest::sha256_hex(base.reflection.as_bytes())),
        origin.map_or_else(|| "null".to_owned(), NativeKhanOrigin::json),
        json(if origin.is_some() {
            "checked-source-witness"
        } else {
            "fixed-generated-template-without-khan-source-word"
        })
    );
    if annotated.len() > base.max_artifact_bytes
        || line_map.len() > base.max_artifact_bytes
        || text.len() > base.max_artifact_bytes
    {
        return Err(nvptx_tool_error("NVPTX private debug artifact byte budget"));
    }
    let mut artifact = base.clone();
    artifact.llvm_ir = annotated;
    artifact.debug = Some(NvptxDebugSource {
        profile: PROFILE_NATIVE_PROGRAM_LINES,
        filename,
        source: text.as_bytes().into(),
        locations,
        line_map,
        origin: origin.cloned(),
    });
    Ok(artifact)
}

fn validate_debug_ptx(ptx: &str, debug: &NvptxDebugSource) -> Result<(), Diagnostic> {
    let mut file = false;
    let mut correlated = false;
    for line in ptx.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix(".file") {
            let (ordinal, path) = rest
                .trim()
                .split_once(char::is_whitespace)
                .ok_or_else(|| nvptx_tool_error("malformed private PTX file directive"))?;
            let path = path
                .trim()
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .ok_or_else(|| nvptx_tool_error("malformed private PTX filename"))?;
            if file || ordinal != "1" || path.strip_prefix("./").unwrap_or(path) != debug.filename {
                return Err(nvptx_tool_error(
                    "private PTX source filename differs from sealed map",
                ));
            }
            file = true;
        } else if let Some(rest) = line.strip_prefix(".loc") {
            let mut fields = rest.split_whitespace();
            let mut number = || {
                fields
                    .next()
                    .and_then(|v| v.parse::<u32>().ok())
                    .ok_or_else(|| nvptx_tool_error("malformed private PTX location"))
            };
            let ordinal = number()?;
            let line = number()?;
            let column = number()?;
            if ordinal != 1 {
                return Err(nvptx_tool_error(
                    "private PTX source file ordinal differs from sealed map",
                ));
            }
            let checked = debug.locations.iter().any(|location| {
                location.line == line && (column == 0 || location.column == column)
            });
            if !checked && line != 0 && !(line == 1 && column == 0) {
                return Err(nvptx_tool_error(
                    "private PTX location differs from checked spans",
                ));
            }
            correlated |= checked;
        }
    }
    if !file || !correlated {
        return Err(nvptx_tool_error(
            "private PTX checked source correlation missing",
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NvptxAssemblerResources {
    pub registers: u32,
    pub stack_frame_bytes: u32,
    pub spill_store_bytes: u32,
    pub spill_load_bytes: u32,
}
#[derive(Clone, Debug)]
struct NvptxNativeDebug {
    ptx: String,
    assembler_report: String,
    resources: NvptxAssemblerResources,
}

fn parse_ptxas_resources(
    report: &str,
    artifact: &NvptxArtifact,
) -> Result<NvptxAssemblerResources, Diagnostic> {
    let compilation = format!(
        "Compiling entry function '{}' for '{}'",
        artifact.entry_point,
        artifact.architecture.name()
    );
    let properties = format!("Function properties for {}", artifact.entry_point);
    let mut compilation_count = 0;
    let mut properties_count = 0;
    for line in report.lines() {
        let Some(message) = line
            .strip_prefix("ptxas info")
            .and_then(|rest| rest.trim_start().strip_prefix(':'))
            .map(str::trim)
        else {
            continue;
        };
        if message.starts_with("Compiling entry function ") {
            if message != compilation {
                return Err(nvptx_tool_error(
                    "assembler resource report target/entry mismatch",
                ));
            }
            compilation_count += 1;
        } else if message.starts_with("Function properties for ") {
            if message != properties {
                return Err(nvptx_tool_error(
                    "assembler resource report target/entry mismatch",
                ));
            }
            properties_count += 1;
        }
    }
    if compilation_count != 1 || properties_count != 1 {
        return Err(nvptx_tool_error(
            "assembler resource report target/entry mismatch",
        ));
    }
    fn number(report: &str, suffix: &str) -> Result<u32, Diagnostic> {
        let mut values = report
            .lines()
            .flat_map(|line| line.split(','))
            .filter_map(|field| field.trim().strip_suffix(suffix))
            .map(|prefix| {
                prefix
                    .split_whitespace()
                    .last()
                    .unwrap_or("")
                    .parse::<u32>()
            });
        let value = values
            .next()
            .ok_or_else(|| nvptx_tool_error("assembler resource report field missing"))?
            .map_err(|_| nvptx_tool_error("invalid assembler resource report count"))?;
        if values.next().is_some() {
            return Err(nvptx_tool_error(
                "duplicate assembler resource report field",
            ));
        }
        Ok(value)
    }
    let registers = number(report, " registers")?;
    if registers == 0 {
        return Err(nvptx_tool_error("invalid assembler register count"));
    }
    Ok(NvptxAssemblerResources {
        registers,
        stack_frame_bytes: number(report, " bytes stack frame")?,
        spill_store_bytes: number(report, " bytes spill stores")?,
        spill_load_bytes: number(report, " bytes spill loads")?,
    })
}

fn validate_debug_cubin(bytes: &[u8]) -> Result<(), Diagnostic> {
    let mut elf = CubinElf {
        bytes,
        sections: 0,
        count: 0,
    };
    elf.sections = elf.usize64(40)?;
    elf.count = elf.u16(60)? as usize;
    let names = elf.data(elf.u16(62)? as usize)?;
    let mut line = false;
    for index in 1..elf.count {
        let header = elf.section(index)?;
        if CubinElf::string(names, elf.u32(header)? as usize)? == ".debug_line" {
            if line
                || elf.u32(header + 4)? != 1
                || elf.usize64(header + 8)? != 0
                || elf.data(index)?.is_empty()
            {
                return Err(nvptx_tool_error("invalid native debug line section"));
            }
            line = true;
        }
    }
    if !line {
        return Err(nvptx_tool_error(
            "assembler discarded native source line tables",
        ));
    }
    Ok(())
}

fn validate_debug_sass(sass: &str, artifact: &NvptxArtifact) -> Result<(), Diagnostic> {
    let debug = artifact
        .debug
        .as_ref()
        .ok_or_else(|| nvptx_tool_error("native artifact has no private debug profile"))?;
    let section_name = format!(".text.{}", artifact.entry_point);
    let entry_label = format!("{}:", artifact.entry_point);
    let mut in_kernel = false;
    let mut entry = false;
    let mut checked_line = false;
    let mut correlated = false;
    let mut sections = 0;
    for line in sass.lines().map(str::trim) {
        if let Some(section) = line
            .strip_prefix(".section")
            .filter(|rest| rest.starts_with(char::is_whitespace))
        {
            let name = section.trim_start().split(',').next().unwrap_or("");
            in_kernel = name == section_name;
            entry = false;
            checked_line = false;
            sections += usize::from(in_kernel);
        } else if in_kernel && line == entry_label {
            if entry {
                return Err(nvptx_tool_error("duplicate native debug entry label"));
            }
            entry = true;
        } else if let Some(location) = line.strip_prefix("//## File ") {
            let (filename, number) = location
                .strip_prefix('"')
                .and_then(|rest| rest.split_once("\", line "))
                .ok_or_else(|| nvptx_tool_error("malformed native source line annotation"))?;
            let number = number
                .parse::<u32>()
                .map_err(|_| nvptx_tool_error("malformed native source line number"))?;
            if !in_kernel
                || !entry
                || filename.strip_prefix("./").unwrap_or(filename) != debug.filename
            {
                return Err(nvptx_tool_error(
                    "native source annotation differs from sealed kernel/file",
                ));
            }
            checked_line = debug
                .locations
                .iter()
                .any(|location| location.line == number);
            if !checked_line && number != 0 && number != 1 {
                return Err(nvptx_tool_error(
                    "native source annotation differs from checked spans",
                ));
            }
        } else if in_kernel && entry && checked_line {
            // nvdisasm -g -c emits an address comment followed by a SASS
            // instruction. A source comment alone is not native correlation.
            let Some((address, instruction)) = line
                .strip_prefix("/*")
                .and_then(|rest| rest.split_once("*/"))
            else {
                continue;
            };
            if !address.is_empty()
                && address.bytes().all(|byte| byte.is_ascii_hexdigit())
                && instruction.split_once(';').is_some_and(|(body, _)| {
                    !body.trim().is_empty() && !body.trim_start().starts_with("//")
                })
            {
                correlated = true;
            }
        }
    }
    if sections != 1 || !correlated {
        return Err(nvptx_tool_error(
            "native disassembly lacks checked source instruction correlation",
        ));
    }
    Ok(())
}

/// Actual pinned disassembler output, bound to one native image and line map.
/// This is inspection evidence, not a profiler or device execution certificate.
#[derive(Clone, Debug)]
pub struct NativeGpuInspection {
    sass: String,
    tool: NvptxToolIdentity,
    cubin_sha256: String,
    line_map_sha256: String,
}
impl NativeGpuInspection {
    pub fn sass(&self) -> &str {
        &self.sass
    }
    pub fn tool_identity(&self) -> &NvptxToolIdentity {
        &self.tool
    }
}

impl CompiledCubinArtifact {
    pub fn assembler_resources(&self) -> Option<&NvptxAssemblerResources> {
        self.debug.as_ref().map(|debug| &debug.resources)
    }
    pub fn assembler_report(&self) -> Option<&str> {
        self.debug
            .as_ref()
            .map(|debug| debug.assembler_report.as_str())
    }
    /// Reject substituted sidecars, including maps from another target or source.
    pub fn validate_debug_inputs(&self, source: &[u8], line_map: &[u8]) -> Result<(), Diagnostic> {
        let debug = self
            .artifact
            .debug
            .as_ref()
            .ok_or_else(|| nvptx_tool_error("native artifact has no private debug profile"))?;
        if source != debug.source.as_ref() || line_map != debug.line_map.as_bytes() {
            return Err(nvptx_tool_error(
                "private debug source/map differs from compiler seal",
            ));
        }
        Ok(())
    }
    pub fn inspect_debug(
        &self,
        nvdisasm_path: &std::path::Path,
    ) -> Result<NativeGpuInspection, Diagnostic> {
        use std::{fs, process::Command};
        let debug = self
            .artifact
            .debug
            .as_ref()
            .ok_or_else(|| nvptx_tool_error("native artifact has no private debug profile"))?;
        let work = NvptxWork::create()?;
        let tool = nvptx_executable(nvdisasm_path)?;
        let mut version_command = Command::new(&tool);
        version_command.arg("--version");
        let version = work.run(version_command, None, 1_048_576)?;
        if !version
            .lines()
            .any(|line| line == "Cuda compilation tools, release 12.9, V12.9.88")
        {
            return Err(nvptx_tool_error(
                "native debug inspection requires nvdisasm 12.9.88",
            ));
        }
        let tool_sha = work.sha256(&tool)?;
        let input = work.0.join("kernel.cubin");
        fs::write(&input, self.cubin()).map_err(|e| nvptx_tool_error(e.to_string()))?;
        if work.sha256(&input)? != self.cubin_sha256 {
            return Err(nvptx_tool_error(
                "native debug inspection image digest drift",
            ));
        }
        let mut disassemble = Command::new(&tool);
        disassemble
            .args(["--print-line-info", "--print-code"])
            .arg(&input);
        let sass = work.run(disassemble, None, self.artifact.max_artifact_bytes)?;
        validate_debug_sass(&sass, &self.artifact)?;
        let mut version_command = Command::new(&tool);
        version_command.arg("--version");
        if work.sha256(&tool)? != tool_sha
            || work.run(version_command, None, 1_048_576)? != version
            || work.sha256(&input)? != self.cubin_sha256
        {
            return Err(nvptx_tool_error(
                "native disassembler/input identity changed during inspection",
            ));
        }
        Ok(NativeGpuInspection {
            sass,
            tool: NvptxToolIdentity {
                path: tool.to_string_lossy().into_owned(),
                version,
                sha256: tool_sha,
            },
            cubin_sha256: self.cubin_sha256.clone(),
            line_map_sha256: crate::digest::sha256_hex(debug.line_map.as_bytes()),
        })
    }
    pub(crate) fn debug_receipt(
        &self,
        inspection: &NativeGpuInspection,
    ) -> Result<String, Diagnostic> {
        let source = self
            .artifact
            .debug
            .as_ref()
            .ok_or_else(|| nvptx_tool_error("native artifact has no private debug profile"))?;
        let debug = self
            .debug
            .as_ref()
            .ok_or_else(|| nvptx_tool_error("native assembler debug evidence missing"))?;
        let map_sha = crate::digest::sha256_hex(source.line_map.as_bytes());
        if inspection.cubin_sha256 != self.cubin_sha256 || inspection.line_map_sha256 != map_sha {
            return Err(nvptx_tool_error(
                "native inspection differs from image/source/target/map seal",
            ));
        }
        let resources = &debug.resources;
        let receipt = format!(
            "{{\"schemaVersion\":1,\"kind\":\"khan-private-native-debug-bundle\",\"profile\":{},\"image\":{},\"lineMapSha256\":{},\"assemblerReportSha256\":{},\"sassSha256\":{},\"inspectionTool\":{{\"path\":{},\"version\":{},\"sha256\":{}}},\"resources\":{{\"registers\":{},\"stackFrameBytes\":{},\"spillStoreBytes\":{},\"spillLoadBytes\":{}}},\"deviceExecution\":false,\"profilerQualification\":false}}\n",
            json(source.profile),
            self.manifest().trim(),
            json(&map_sha),
            json(&crate::digest::sha256_hex(
                debug.assembler_report.as_bytes()
            )),
            json(&crate::digest::sha256_hex(inspection.sass.as_bytes())),
            json(&inspection.tool.path),
            json(&inspection.tool.version),
            json(&inspection.tool.sha256),
            resources.registers,
            resources.stack_frame_bytes,
            resources.spill_store_bytes,
            resources.spill_load_bytes
        );
        if receipt.len() > self.artifact.max_artifact_bytes {
            return Err(nvptx_tool_error("native private debug receipt byte budget"));
        }
        Ok(receipt)
    }
    /// Publish only into a newly reserved private directory. Never overwrite,
    /// reuse a caller source path, or silently publish debug output by default.
    pub fn publish_debug_bundle(
        &self,
        destination: &std::path::Path,
        inspection: &NativeGpuInspection,
    ) -> Result<(), Diagnostic> {
        use std::{fs, io::Write};
        let receipt = self.debug_receipt(inspection)?;
        let source = self
            .artifact
            .debug
            .as_ref()
            .ok_or_else(|| nvptx_tool_error("native artifact has no private debug profile"))?;
        let debug = self
            .debug
            .as_ref()
            .ok_or_else(|| nvptx_tool_error("native assembler debug evidence missing"))?;
        let mut directory = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            directory.mode(0o700);
        }
        directory
            .create(destination)
            .map_err(|e| nvptx_tool_error(e.to_string()))?;
        let result = (|| {
            for (name, bytes) in [
                (source.filename.as_str(), source.source.as_ref()),
                ("kernel.ll", self.artifact.llvm_ir.as_bytes()),
                ("kernel.ptx", debug.ptx.as_bytes()),
                ("kernel.cubin", self.cubin()),
                ("kernel.sass", inspection.sass.as_bytes()),
                ("line-map.json", source.line_map.as_bytes()),
                ("reflection.json", self.artifact.reflection.as_bytes()),
                ("ptxas-report.txt", debug.assembler_report.as_bytes()),
                ("receipt.json", receipt.as_bytes()),
            ] {
                let mut options = fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                let mut file = options
                    .open(destination.join(name))
                    .map_err(|e| nvptx_tool_error(e.to_string()))?;
                file.write_all(bytes)
                    .map_err(|e| nvptx_tool_error(e.to_string()))?;
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(destination);
        }
        result
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NvptxToolIdentity {
    pub path: String,
    pub version: String,
    pub sha256: String,
}
/// PTX can only be minted by running the fixed LLVM pipeline on a sealed input.
#[derive(Clone, Debug)]
pub struct CompiledPtxArtifact {
    artifact: NvptxArtifact,
    ptx: String,
    tool: NvptxToolIdentity,
    llvm_sha256: String,
    ptx_sha256: String,
}
impl CompiledPtxArtifact {
    pub fn artifact(&self) -> &NvptxArtifact {
        &self.artifact
    }
    pub fn ptx(&self) -> &str {
        &self.ptx
    }
    pub fn tool_identity(&self) -> &NvptxToolIdentity {
        &self.tool
    }
    pub fn llvm_sha256(&self) -> &str {
        &self.llvm_sha256
    }
    pub fn ptx_sha256(&self) -> &str {
        &self.ptx_sha256
    }
}
fn nvptx_tool_error(message: impl Into<String>) -> Diagnostic {
    fail("N003", message, Span::default())
}
pub(crate) struct NvptxWork(pub(crate) std::path::PathBuf);
impl NvptxWork {
    pub(crate) fn create() -> Result<Self, Diagnostic> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| nvptx_tool_error(e.to_string()))?
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "khan-nvptx-{}-{time}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&path)
            .map_err(|e| nvptx_tool_error(e.to_string()))?;
        Ok(Self(path))
    }
    pub(crate) fn run(
        &self,
        mut command: std::process::Command,
        artifact: Option<&std::path::Path>,
        limit: usize,
    ) -> Result<String, Diagnostic> {
        use std::{
            fs,
            process::Stdio,
            time::{Duration, Instant},
        };
        let stdout = self.0.join("tool.stdout");
        let stderr = self.0.join("tool.stderr");
        let out = fs::File::create(&stdout).map_err(|e| nvptx_tool_error(e.to_string()))?;
        let err = fs::File::create(&stderr).map_err(|e| nvptx_tool_error(e.to_string()))?;
        command
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .current_dir(&self.0);
        let mut child = crate::tool_process::ToolChild::spawn(&mut command, limit as u64)
            .map_err(|e| nvptx_tool_error(format!("cannot start NVPTX tool: {e}")))?;
        let started = Instant::now();
        let status = loop {
            let oversized = [Some(stdout.as_path()), Some(stderr.as_path()), artifact]
                .into_iter()
                .flatten()
                .any(|p| fs::metadata(p).is_ok_and(|m| m.len() > limit as u64));
            if oversized || started.elapsed() > Duration::from_secs(30) {
                let _ = child.terminate();
                return Err(nvptx_tool_error("NVPTX tool time/output budget exhausted"));
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => {
                    let _ = child.terminate();
                    return Err(nvptx_tool_error(e.to_string()));
                }
            }
        };
        if crate::tool_process::file_limit_exhausted(status) {
            return Err(nvptx_tool_error(
                "NVPTX tool file quota/output budget exhausted",
            ));
        }
        let output = nvptx_read(&stdout, limit)?;
        let errors = nvptx_read(&stderr, limit)?;
        if !status.success() {
            return Err(nvptx_tool_error(format!(
                "NVPTX tool failed ({status}): {}",
                String::from_utf8_lossy(&errors)
                    .chars()
                    .take(4096)
                    .collect::<String>()
            )));
        }
        if let Some(path) = artifact {
            let metadata = fs::metadata(path).map_err(|e| nvptx_tool_error(e.to_string()))?;
            if !metadata.is_file() || metadata.len() > limit as u64 {
                return Err(nvptx_tool_error("NVPTX artifact type/size limit"));
            }
        }
        String::from_utf8(output)
            .map_err(|e| nvptx_tool_error(format!("non-UTF8 NVPTX tool output: {e}")))
    }
    pub(crate) fn sha256(&self, path: &std::path::Path) -> Result<String, Diagnostic> {
        let mut command =
            std::process::Command::new(nvptx_executable(std::path::Path::new("sha256sum"))?);
        command.args(["--zero", "--"]).arg(path);
        let output = self.run(command, None, 1_048_576)?;
        let sha = output
            .get(..64)
            .ok_or_else(|| nvptx_tool_error("invalid SHA256 output"))?;
        if !sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(nvptx_tool_error("invalid SHA256 digest"));
        }
        Ok(sha.into())
    }
}
impl Drop for NvptxWork {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
pub(crate) fn nvptx_read(path: &std::path::Path, limit: usize) -> Result<Vec<u8>, Diagnostic> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A tool can replace its output with a FIFO. Open without waiting for
        // a writer, then validate the opened descriptor rather than its path.
        options.custom_flags(libc::O_NONBLOCK);
    }
    let mut file = options
        .open(path)
        .map_err(|e| nvptx_tool_error(e.to_string()))?;
    let metadata = file
        .metadata()
        .map_err(|e| nvptx_tool_error(e.to_string()))?;
    if !metadata.is_file() || metadata.len() > limit as u64 {
        return Err(nvptx_tool_error("NVPTX artifact type/size limit"));
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| nvptx_tool_error(e.to_string()))?;
    if bytes.len() > limit {
        return Err(nvptx_tool_error("NVPTX artifact byte budget exhausted"));
    }
    Ok(bytes)
}
pub(crate) fn nvptx_executable(path: &std::path::Path) -> Result<std::path::PathBuf, Diagnostic> {
    let actual = if path.components().count() == 1 {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|p| p.join(path))
            .find(|p| p.is_file())
            .ok_or_else(|| {
                nvptx_tool_error(format!("NVPTX tool unavailable: {}", path.display()))
            })?
    } else {
        path.to_owned()
    };
    // Multicall tools select a driver from argv[0]. Preserve the invoked name;
    // callers separately bind the resolved executable bytes.
    let actual = std::path::absolute(actual).map_err(|e| nvptx_tool_error(e.to_string()))?;
    if !actual
        .canonicalize()
        .map_err(|e| nvptx_tool_error(e.to_string()))?
        .is_file()
    {
        return Err(nvptx_tool_error("NVPTX tool must be a regular executable"));
    }
    Ok(actual)
}
impl NvptxArtifact {
    pub fn compile_ptx(
        &self,
        llc_path: &std::path::Path,
    ) -> Result<CompiledPtxArtifact, Diagnostic> {
        use std::{fs, process::Command};
        let work = NvptxWork::create()?;
        let llc = nvptx_executable(llc_path)?;
        let mut version_command = Command::new(&llc);
        version_command.arg("--version");
        let version = work.run(version_command, None, 1_048_576)?;
        if !version.contains("LLVM version ") || !version.contains("nvptx64") {
            return Err(nvptx_tool_error(
                "selected llc does not report LLVM NVPTX64 support",
            ));
        }
        if self.debug.is_some()
            && !version
                .lines()
                .any(|line| line.trim() == "LLVM version 23.1.7")
        {
            return Err(nvptx_tool_error(
                "native debug profile requires LLVM 23.1.7",
            ));
        }
        let tool_sha = work.sha256(&llc)?;
        let input = work.0.join("kernel.ll");
        let output = work.0.join("kernel.ptx");
        fs::write(&input, &self.llvm_ir).map_err(|e| nvptx_tool_error(e.to_string()))?;
        let llvm_sha256 = work.sha256(&input)?;
        if llvm_sha256 != crate::digest::sha256_hex(self.llvm_ir.as_bytes()) {
            return Err(nvptx_tool_error(
                "LLVM input digest differs from compiler seal",
            ));
        }
        let mut compile = Command::new(&llc);
        compile
            .args(self.llc_args())
            .arg(&input)
            .arg("-o")
            .arg(&output);
        work.run(compile, Some(&output), self.max_artifact_bytes)?;
        let ptx = String::from_utf8(nvptx_read(&output, self.max_artifact_bytes)?)
            .map_err(|e| nvptx_tool_error(e.to_string()))?;
        if !ptx.contains(&format!(".target {}", self.architecture.name()))
            || !ptx.contains(&format!(".visible .entry {}", self.entry_point))
            || !ptx.contains(".address_size 64")
            || !ptx.contains(&format!(".version {}", self.architecture.ptx_isa()))
        {
            return Err(nvptx_tool_error(
                "PTX target/entry/address-size/ISA disagrees with sealed artifact",
            ));
        }
        if let Some(debug) = &self.debug {
            validate_debug_ptx(&ptx, debug)?;
        }
        let ptx_sha256 = crate::digest::sha256_hex(ptx.as_bytes());
        let mut version_command = Command::new(&llc);
        version_command.arg("--version");
        if work.sha256(&llc)? != tool_sha
            || work.run(version_command, None, 1_048_576)? != version
            || work.sha256(&input)? != llvm_sha256
            || nvptx_read(&output, self.max_artifact_bytes)? != ptx.as_bytes()
            || work.sha256(&output)? != ptx_sha256
        {
            return Err(nvptx_tool_error(
                "NVPTX tool, LLVM input or PTX output changed during compilation",
            ));
        }
        Ok(CompiledPtxArtifact {
            artifact: self.clone(),
            ptx,
            tool: NvptxToolIdentity {
                path: llc.to_string_lossy().into_owned(),
                version,
                sha256: tool_sha,
            },
            llvm_sha256,
            ptx_sha256,
        })
    }
}

/// A native CUDA image minted only by the pinned, bounded PTX assembler route.
#[derive(Clone, Debug)]
pub struct CompiledCubinArtifact {
    artifact: NvptxArtifact,
    cubin: std::sync::Arc<[u8]>,
    ptx_tool: NvptxToolIdentity,
    assembler: NvptxToolIdentity,
    llvm_sha256: String,
    ptx_sha256: String,
    cubin_sha256: String,
    source_sha256: String,
    contract_sha256: String,
    target_sha256: String,
    reflection_sha256: String,
    debug: Option<NvptxNativeDebug>,
}
impl CompiledCubinArtifact {
    pub fn artifact(&self) -> &NvptxArtifact {
        &self.artifact
    }
    pub fn cubin(&self) -> &[u8] {
        &self.cubin
    }
    pub(crate) fn retained_cubin(&self) -> std::sync::Arc<[u8]> {
        self.cubin.clone()
    }
    pub fn ptx_tool_identity(&self) -> &NvptxToolIdentity {
        &self.ptx_tool
    }
    pub fn assembler_identity(&self) -> &NvptxToolIdentity {
        &self.assembler
    }
    pub fn llvm_sha256(&self) -> &str {
        &self.llvm_sha256
    }
    pub fn ptx_sha256(&self) -> &str {
        &self.ptx_sha256
    }
    pub fn cubin_sha256(&self) -> &str {
        &self.cubin_sha256
    }
    pub fn source_sha256(&self) -> &str {
        &self.source_sha256
    }
    pub fn contract_sha256(&self) -> &str {
        &self.contract_sha256
    }
    pub fn target_sha256(&self) -> &str {
        &self.target_sha256
    }
    pub fn reflection_sha256(&self) -> &str {
        &self.reflection_sha256
    }
    /// External deployment bytes must match the compiler-sealed image exactly.
    /// An ELF-shaped replacement is not an artifact certificate.
    pub fn validate_deployment_bytes(&self, bytes: &[u8]) -> Result<(), Diagnostic> {
        if bytes != self.cubin() {
            return Err(nvptx_tool_error(
                "deployed cubin differs from sealed output",
            ));
        }
        validate_cubin(bytes, &self.artifact)
    }
    pub fn manifest(&self) -> String {
        let profile = cubin_profile(self.artifact.architecture);
        let mut manifest = format!(
            "{{\"schemaVersion\":1,\"kind\":\"khan-native-cubin\",\"architecture\":{},\"tier\":\"base\",\"nativeElfAbi\":{},\"parameterBankBase\":{},\"entryPoint\":{},\"sourceSha256\":{},\"contractSha256\":{},\"targetSha256\":{},\"llvmSha256\":{},\"ptxSha256\":{},\"cubinSha256\":{},\"llvmTool\":{{\"path\":{},\"version\":{},\"sha256\":{}}},\"assembler\":{{\"path\":{},\"version\":{},\"sha256\":{}}},\"driverJit\":false,\"reflectionSha256\":{},\"reflection\":{}}}\n",
            json(self.artifact.architecture.name()),
            profile.abi_version,
            profile.parameter_base,
            json(&self.artifact.entry_point),
            json(&self.source_sha256),
            json(&self.contract_sha256),
            json(&self.target_sha256),
            json(&self.llvm_sha256),
            json(&self.ptx_sha256),
            json(&self.cubin_sha256),
            json(&self.ptx_tool.path),
            json(&self.ptx_tool.version),
            json(&self.ptx_tool.sha256),
            json(&self.assembler.path),
            json(&self.assembler.version),
            json(&self.assembler.sha256),
            json(&self.reflection_sha256),
            self.artifact.reflection.trim()
        );
        if let (Some(source), Some(debug)) = (&self.artifact.debug, &self.debug) {
            use std::fmt::Write;
            manifest.truncate(manifest.len() - 2);
            writeln!(
                manifest,
                ",\"debug\":{{\"profile\":{},\"lineMapSha256\":{},\"assemblerReportSha256\":{}}}}}",
                json(source.profile),
                json(&crate::digest::sha256_hex(source.line_map.as_bytes())),
                json(&crate::digest::sha256_hex(
                    debug.assembler_report.as_bytes()
                ))
            )
            .unwrap();
        }
        manifest
    }
}

/// Bounded native-only package. No PTX member or fallback is accepted.
#[derive(Clone, Debug)]
pub struct CudaImagePackage {
    images: Vec<CompiledCubinArtifact>,
}
impl CudaImagePackage {
    pub fn new(mut images: Vec<CompiledCubinArtifact>) -> Result<Self, Diagnostic> {
        if images.is_empty() || images.len() > 16 {
            return Err(nvptx_tool_error("native package image-count budget"));
        }
        let first = &images[0];
        if images
            .iter()
            .any(|image| !image.artifact.same_contract(&first.artifact))
        {
            return Err(nvptx_tool_error(
                "native package source/numeric/ABI/schedule mismatch",
            ));
        }
        images.sort_by_key(|image| image.artifact.architecture.compute_capability());
        if images
            .windows(2)
            .any(|pair| pair[0].artifact.architecture == pair[1].artifact.architecture)
        {
            return Err(nvptx_tool_error("duplicate native package architecture"));
        }
        if images.iter().map(|image| image.cubin.len()).sum::<usize>() > 16 * 1_048_576 {
            return Err(nvptx_tool_error("native package byte budget"));
        }
        Ok(Self { images })
    }
    pub fn images(&self) -> &[CompiledCubinArtifact] {
        &self.images
    }
    /// Base cubins support only the same major and same-or-higher minor device.
    /// The highest compatible target wins independently of insertion order.
    pub fn select(
        &self,
        device: (u32, u32),
        expected: &NvptxArtifact,
    ) -> Result<&CompiledCubinArtifact, Diagnostic> {
        if !self.images[0].artifact.same_contract(expected) {
            return Err(nvptx_tool_error(
                "native package expected source/numeric/ABI/schedule drift",
            ));
        }
        self.images
            .iter()
            .rev()
            .find(|image| {
                let target = image.artifact.architecture.compute_capability();
                target.0 == device.0 && target.1 <= device.1
            })
            .ok_or_else(|| {
                // Stable code N005 with the requested device and every available image target;
                // image selection never calls the driver (ADR-K010-AC02).
                let available = self
                    .images
                    .iter()
                    .map(|image| image.artifact.architecture.name())
                    .collect::<Vec<_>>()
                    .join(",");
                fail(
                    "N005",
                    format!(
                        "no compatible native CUDA image; PTX fallback forbidden; requested device sm_{}{}; available native images [{available}]; driver not called",
                        device.0, device.1
                    ),
                    Span::default(),
                )
            })
    }
    pub fn manifest(&self) -> String {
        format!(
            "{{\"schemaVersion\":1,\"kind\":\"khan-native-cuda-package\",\"driverJit\":false,\"images\":[{}]}}\n",
            self.images
                .iter()
                .map(|image| image.manifest().trim().to_owned())
                .collect::<Vec<_>>()
                .join(",")
        )
    }
}

/// `ptxas --verbose` resource use of one kernel for one architecture (P006-T02): registers,
/// shared and constant bytes, barriers and local-memory spills, parsed from the real assembler
/// output of the pinned tool. The raw report is retained verbatim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PtxasResourceReport {
    pub entry: String,
    pub architecture: &'static str,
    pub registers: u32,
    pub barriers: u32,
    pub shared_bytes: u32,
    pub constant_bytes: u32,
    pub stack_frame_bytes: u32,
    pub spill_store_bytes: u32,
    pub spill_load_bytes: u32,
    pub raw: String,
}
fn ptxas_field(report: &str, suffix: &str) -> Option<u32> {
    report
        .lines()
        .flat_map(|line| line.split(','))
        .map(str::trim)
        .find_map(|field| {
            let field = field.strip_suffix(suffix)?;
            field.split_whitespace().last()?.parse::<u32>().ok()
        })
}
impl CompiledPtxArtifact {
    /// Run the pinned `ptxas --verbose` with the same flags as [`Self::compile_cubin`] and
    /// return its parsed resource report. Registers, shared memory and spills are properties
    /// of the assembler's output for this PTX, so this is a measured report, not an estimate.
    pub fn resource_report(
        &self,
        ptxas_path: &std::path::Path,
    ) -> Result<PtxasResourceReport, Diagnostic> {
        use std::{fs, process::Command};
        let work = NvptxWork::create()?;
        let assembler = nvptx_executable(ptxas_path)?;
        let mut version_command = Command::new(&assembler);
        version_command.arg("--version");
        let version = work.run(version_command, None, 1_048_576)?;
        if !version
            .lines()
            .any(|line| line == "Cuda compilation tools, release 12.9, V12.9.86")
        {
            return Err(nvptx_tool_error("native CUDA route requires ptxas 12.9.86"));
        }
        let input = work.0.join("kernel.ptx");
        let output = work.0.join("kernel.cubin");
        fs::write(&input, &self.ptx).map_err(|e| nvptx_tool_error(e.to_string()))?;
        if work.sha256(&input)? != self.ptx_sha256 {
            return Err(nvptx_tool_error(
                "PTX input digest differs from compiler seal",
            ));
        }
        let mut compile = Command::new(&assembler);
        compile
            .arg(format!("--gpu-name={}", self.artifact.architecture.name()))
            .args([
                "--machine=64",
                "--fmad=false",
                "--opt-level=3",
                "--split-compile=1",
                "--warning-as-error",
                "--verbose",
            ])
            .arg(&input)
            .arg("--output-file")
            .arg(&output);
        let stdout = work.run(compile, Some(&output), self.artifact.max_artifact_bytes)?;
        let stderr = String::from_utf8(nvptx_read(
            &work.0.join("tool.stderr"),
            self.artifact.max_artifact_bytes,
        )?)
        .map_err(|e| nvptx_tool_error(e.to_string()))?;
        let raw = format!("{stdout}{stderr}");
        let compiling = format!(
            "Compiling entry function '{}' for '{}'",
            self.artifact.entry_point,
            self.artifact.architecture.name()
        );
        if raw.matches("Compiling entry function ").count() != 1 || !raw.contains(&compiling) {
            return Err(nvptx_tool_error(
                "assembler resource report target/entry mismatch",
            ));
        }
        let field = |suffix: &str| {
            ptxas_field(&raw, suffix).ok_or_else(|| {
                nvptx_tool_error(format!("assembler resource report lacks `{suffix}`"))
            })
        };
        Ok(PtxasResourceReport {
            entry: self.artifact.entry_point.clone(),
            architecture: self.artifact.architecture.name(),
            registers: field(" registers")?,
            barriers: field(" barriers")?,
            // A kernel with no static shared memory prints no `smem` field.
            shared_bytes: ptxas_field(&raw, " bytes smem").unwrap_or(0),
            constant_bytes: ptxas_field(&raw, " bytes cmem[0]").unwrap_or(0),
            stack_frame_bytes: field(" bytes stack frame")?,
            spill_store_bytes: field(" bytes spill stores")?,
            spill_load_bytes: field(" bytes spill loads")?,
            raw,
        })
    }
    /// Compile native SASS with CUDA 12.9.86; never ask the driver to assemble PTX.
    pub fn compile_cubin(
        &self,
        ptxas_path: &std::path::Path,
    ) -> Result<CompiledCubinArtifact, Diagnostic> {
        use std::{fs, process::Command};
        let work = NvptxWork::create()?;
        let assembler = nvptx_executable(ptxas_path)?;
        let mut version_command = Command::new(&assembler);
        version_command.arg("--version");
        let version = work.run(version_command, None, 1_048_576)?;
        if !version
            .lines()
            .any(|line| line == "Cuda compilation tools, release 12.9, V12.9.86")
        {
            return Err(nvptx_tool_error("native CUDA route requires ptxas 12.9.86"));
        }
        let tool_sha = work.sha256(&assembler)?;
        let input = work.0.join("kernel.ptx");
        let output = work.0.join("kernel.cubin");
        let source = work.0.join("source.identity");
        let contract = work.0.join("contract.identity");
        let target = work.0.join("target.identity");
        let profile = cubin_profile(self.artifact.architecture);
        let mut target_identity = format!(
            "{}|ptx{}|tier=base|machine=64|fmad=false|opt-level=3|split-compile=1|warning-as-error|elf={}:{}:{}:{:08x}:{:08x}:{:x}",
            self.artifact.architecture.name(),
            self.artifact.architecture.ptx_isa(),
            profile.os_abi,
            profile.abi_version,
            profile.version,
            cubin_flags(self.artifact.architecture, self.artifact.debug.is_some()),
            profile.info_type,
            profile.parameter_base
        );
        if let Some(debug) = &self.artifact.debug {
            target_identity.push_str(&format!("|{}|generate-line-info|verbose", debug.profile));
        }
        fs::write(&input, &self.ptx).map_err(|e| nvptx_tool_error(e.to_string()))?;
        fs::write(&source, &self.artifact.source_identity)
            .map_err(|e| nvptx_tool_error(e.to_string()))?;
        fs::write(&contract, &self.artifact.contract_identity)
            .map_err(|e| nvptx_tool_error(e.to_string()))?;
        fs::write(&target, &target_identity).map_err(|e| nvptx_tool_error(e.to_string()))?;
        if work.sha256(&input)? != self.ptx_sha256 {
            return Err(nvptx_tool_error(
                "PTX input digest differs from compiler seal",
            ));
        }
        let source_sha256 = work.sha256(&source)?;
        let contract_sha256 = work.sha256(&contract)?;
        let target_sha256 = work.sha256(&target)?;
        let mut compile = Command::new(&assembler);
        compile
            .arg(format!("--gpu-name={}", self.artifact.architecture.name()))
            .args([
                "--machine=64",
                "--fmad=false",
                "--opt-level=3",
                "--split-compile=1",
                "--warning-as-error",
            ]);
        if self.artifact.debug.is_some() {
            compile.args(["--generate-line-info", "--verbose"]);
        }
        compile.arg(&input).arg("--output-file").arg(&output);
        let assembler_stdout =
            work.run(compile, Some(&output), self.artifact.max_artifact_bytes)?;
        let debug = if self.artifact.debug.is_some() {
            let stderr = String::from_utf8(nvptx_read(
                &work.0.join("tool.stderr"),
                self.artifact.max_artifact_bytes,
            )?)
            .map_err(|e| nvptx_tool_error(e.to_string()))?;
            let report = format!("{assembler_stdout}{stderr}");
            if report.len() > self.artifact.max_artifact_bytes {
                return Err(nvptx_tool_error("native assembler report byte budget"));
            }
            let resources = parse_ptxas_resources(&report, &self.artifact)?;
            Some(NvptxNativeDebug {
                ptx: self.ptx.clone(),
                assembler_report: report,
                resources,
            })
        } else {
            None
        };
        let cubin = nvptx_read(&output, self.artifact.max_artifact_bytes)?;
        validate_cubin(&cubin, &self.artifact)?;
        if debug.is_some() {
            validate_debug_cubin(&cubin)?;
        }
        let cubin_sha256 = work.sha256(&output)?;
        let mut version_command = Command::new(&assembler);
        version_command.arg("--version");
        if work.sha256(&assembler)? != tool_sha
            || work.run(version_command, None, 1_048_576)? != version
            || work.sha256(&input)? != self.ptx_sha256
            || work.sha256(&source)? != source_sha256
            || work.sha256(&contract)? != contract_sha256
            || work.sha256(&target)? != target_sha256
            || nvptx_read(&output, self.artifact.max_artifact_bytes)? != cubin
            || work.sha256(&output)? != cubin_sha256
        {
            return Err(nvptx_tool_error(
                "CUDA assembler/input/output identity changed during compilation",
            ));
        }
        Ok(CompiledCubinArtifact {
            artifact: self.artifact.clone(),
            cubin: cubin.into(),
            ptx_tool: self.tool.clone(),
            assembler: NvptxToolIdentity {
                path: assembler.to_string_lossy().into_owned(),
                version,
                sha256: tool_sha,
            },
            llvm_sha256: self.llvm_sha256.clone(),
            ptx_sha256: self.ptx_sha256.clone(),
            cubin_sha256,
            source_sha256,
            contract_sha256,
            target_sha256,
            reflection_sha256: crate::digest::sha256_hex(self.artifact.reflection.as_bytes()),
            debug,
        })
    }
}

// CUDA's ELF and .nv.info layout are specific to the pinned assembler output.
// Reject unfamiliar or inconsistent metadata instead of inferring a launch ABI.
struct CubinElf<'a> {
    bytes: &'a [u8],
    sections: usize,
    count: usize,
}
impl<'a> CubinElf<'a> {
    fn range(&self, offset: usize, size: usize) -> Result<&'a [u8], Diagnostic> {
        let end = offset
            .checked_add(size)
            .ok_or_else(|| nvptx_tool_error("cubin offset overflow"))?;
        self.bytes
            .get(offset..end)
            .ok_or_else(|| nvptx_tool_error("truncated cubin"))
    }
    fn u16(&self, at: usize) -> Result<u16, Diagnostic> {
        Ok(u16::from_le_bytes(self.range(at, 2)?.try_into().unwrap()))
    }
    fn u32(&self, at: usize) -> Result<u32, Diagnostic> {
        Ok(u32::from_le_bytes(self.range(at, 4)?.try_into().unwrap()))
    }
    fn usize64(&self, at: usize) -> Result<usize, Diagnostic> {
        usize::try_from(u64::from_le_bytes(self.range(at, 8)?.try_into().unwrap()))
            .map_err(|_| nvptx_tool_error("cubin offset exceeds host size"))
    }
    fn section(&self, index: usize) -> Result<usize, Diagnostic> {
        if index >= self.count {
            return Err(nvptx_tool_error("invalid cubin section index"));
        }
        Ok(self.sections + index * 64)
    }
    fn data(&self, index: usize) -> Result<&'a [u8], Diagnostic> {
        let header = self.section(index)?;
        self.range(self.usize64(header + 24)?, self.usize64(header + 32)?)
    }
    fn string(table: &[u8], offset: usize) -> Result<&str, Diagnostic> {
        let tail = table
            .get(offset..)
            .ok_or_else(|| nvptx_tool_error("invalid cubin string offset"))?;
        let end = tail
            .iter()
            .position(|b| *b == 0)
            .ok_or_else(|| nvptx_tool_error("unterminated cubin string"))?;
        std::str::from_utf8(&tail[..end]).map_err(|_| nvptx_tool_error("non-UTF8 cubin name"))
    }
}
// Layouts observed from ptxas 12.9.86 metadata probes, not device qualification.
// Blackwell's ELF8 target encoding and Hopper's parameter base differ from ELF7.
struct CubinProfile {
    os_abi: u8,
    abi_version: u8,
    version: u32,
    flags: u32,
    info_type: u32,
    parameter_base: usize,
}
fn cubin_profile(architecture: NvidiaArchitecture) -> CubinProfile {
    if architecture == NvidiaArchitecture::Sm120 {
        CubinProfile {
            os_abi: 0x41,
            abi_version: 8,
            version: 1,
            flags: 0x0600_7802,
            // SASS launch metadata stays CUDA_INFO; 0x70000083 belongs only
            // to the separate .nv.merc.nv.info sections in ELF8.
            info_type: 0x7000_0000,
            parameter_base: 0x380,
        }
    } else {
        let capability = architecture.compute_capability();
        let sm = capability.0 * 10 + capability.1;
        CubinProfile {
            os_abi: 0x33,
            abi_version: 7,
            version: 129,
            flags: sm | 0x500 | (sm << 16),
            info_type: 0x7000_0000,
            parameter_base: if architecture == NvidiaArchitecture::Sm90 {
                0x210
            } else {
                0x160
            },
        }
    }
}
fn cubin_flags(architecture: NvidiaArchitecture, debug: bool) -> u32 {
    if debug && architecture == NvidiaArchitecture::Sm120 {
        // Exact ELF8 line-info encoding observed from pinned ptxas 12.9.86.
        // All target/tier bits remain checked; do not mask unfamiliar flags.
        0x0900_7802
    } else {
        cubin_profile(architecture).flags
    }
}
fn validate_cubin_virtual_sm(data: &[u8], sm: u32) -> Result<(), Diagnostic> {
    if data.len() != 36
        || data[..12] != [12, 0, 0, 0, 12, 0, 0, 0, 0xe8, 3, 0, 0]
        || &data[12..24] != b"NVIDIA Corp\0"
        || u16::from_le_bytes(data[24..26].try_into().unwrap()) != 1
        || u16::from_le_bytes(data[26..28].try_into().unwrap()) as u32 != sm
    {
        return Err(nvptx_tool_error(
            "cubin virtual-SM note disagrees with sealed PTX target",
        ));
    }
    Ok(())
}
fn validate_cubin(bytes: &[u8], artifact: &NvptxArtifact) -> Result<(), Diagnostic> {
    if bytes.len() > artifact.max_artifact_bytes {
        return Err(nvptx_tool_error("native cubin byte budget"));
    }
    let mut elf = CubinElf {
        bytes,
        sections: 0,
        count: 0,
    };
    let profile = cubin_profile(artifact.architecture);
    if elf.range(0, 7)? != b"\x7fELF\x02\x01\x01"
        || elf.u16(16)? != 2
        || elf.u16(18)? != 190
        || elf.u32(20)? != profile.version
        || elf.u16(52)? != 64
        || elf.u16(58)? != 64
        || elf.range(7, 2)? != [profile.os_abi, profile.abi_version]
    {
        return Err(nvptx_tool_error(
            "native image must be CUDA ELF64 little-endian executable",
        ));
    }
    let program_headers = elf.usize64(32)?;
    let program_count = elf.u16(56)? as usize;
    if program_count > 128 || program_count != 0 && elf.u16(54)? != 56 {
        return Err(nvptx_tool_error(
            "invalid cubin program-header count/stride",
        ));
    }
    elf.range(program_headers, program_count * 56)?;
    for index in 0..program_count {
        let header = program_headers + index * 56;
        let file_size = elf.usize64(header + 32)?;
        if elf.usize64(header + 40)? < file_size {
            return Err(nvptx_tool_error(
                "cubin segment memory size is smaller than file size",
            ));
        }
        elf.range(elf.usize64(header + 8)?, file_size)?;
    }
    let target = artifact.architecture.compute_capability();
    let sm = target.0 * 10 + target.1;
    let flags = elf.u32(48)?;
    if flags != cubin_flags(artifact.architecture, artifact.debug.is_some()) {
        return Err(nvptx_tool_error(
            "cubin real/virtual target or feature tier disagrees with sealed base target",
        ));
    }
    elf.sections = elf.usize64(40)?;
    elf.count = elf.u16(60)? as usize;
    if elf.count == 0 || elf.count > 4096 {
        return Err(nvptx_tool_error("cubin section-count budget"));
    }
    elf.range(elf.sections, elf.count * 64)?;
    let names = elf.data(elf.u16(62)? as usize)?;
    let text_name = format!(".text.{}", artifact.entry_point);
    let info_name = format!(".nv.info.{}", artifact.entry_point);
    let bank_name = format!(".nv.constant0.{}", artifact.entry_point);
    let mut text = None;
    let mut info = None;
    let mut symbols = None;
    let mut bank = None;
    let mut virtual_sm = false;
    let mut debug_ptx = [false; 2];
    for index in 1..elf.count {
        let section = elf.section(index)?;
        let name = CubinElf::string(names, elf.u32(section)? as usize)?;
        let ty = elf.u32(section + 4)?;
        if ty != 8 {
            elf.data(index)?;
        }
        if name == text_name {
            if text.replace(index).is_some()
                || ty != 1
                || elf.usize64(section + 8)? & 6 != 6
                || elf.data(index)?.is_empty()
            {
                return Err(nvptx_tool_error(
                    "missing/duplicate/nonexecutable cubin kernel text",
                ));
            }
        } else if name == info_name {
            if info.replace(index).is_some() {
                return Err(nvptx_tool_error("duplicate cubin kernel metadata"));
            }
            if ty != profile.info_type {
                return Err(nvptx_tool_error("unexpected CUDA kernel info ABI"));
            }
        } else if name == bank_name {
            if bank.replace(index).is_some() || ty != 1 || elf.usize64(section + 8)? & 2 == 0 {
                return Err(nvptx_tool_error(
                    "invalid or duplicate CUDA parameter bank section",
                ));
            }
        } else if name == ".note.nv.cuver" {
            if virtual_sm || ty != 7 {
                return Err(nvptx_tool_error("invalid CUDA virtual-SM note section"));
            }
            validate_cubin_virtual_sm(elf.data(index)?, sm)?;
            virtual_sm = true;
        } else if ty == 2 && symbols.replace(index).is_some() {
            return Err(nvptx_tool_error("duplicate cubin symbol table"));
        }
        let debug_ptx_index = match name {
            ".nv_debug_ptx_txt" => Some(0),
            ".nv.merc.nv_debug_ptx_txt" => Some(1),
            _ => None,
        };
        if let Some(slot) = debug_ptx_index {
            // ptxas line-info embeds non-loadable, NUL-delimited PTX text.
            // This exact debug metadata is not a driver PTX fallback member.
            let expected_flags = if slot == 0 { 0 } else { 0x1000_0000 };
            if artifact.debug.is_none()
                || slot == 1 && artifact.architecture != NvidiaArchitecture::Sm120
                || debug_ptx[slot]
                || ty != 1
                || elf.usize64(section + 8)? != expected_flags
                || !elf.data(index)?.starts_with(&[0; 4])
                || elf.data(index)?.last() != Some(&0)
                || elf.data(index)?.len() <= 4
            {
                return Err(nvptx_tool_error(
                    "invalid native PTX debug metadata section",
                ));
            }
            debug_ptx[slot] = true;
        }
        if name.starts_with(".text.") && name != text_name
            || name.starts_with(".nv.info.") && name != info_name
            || name.contains("ptx") && debug_ptx_index.is_none()
            || name.contains("fatbin")
        {
            return Err(nvptx_tool_error(
                "unexpected kernel or PTX fallback member in native cubin",
            ));
        }
    }
    if artifact.debug.is_some()
        && (!debug_ptx[0] || artifact.architecture == NvidiaArchitecture::Sm120 && !debug_ptx[1])
    {
        return Err(nvptx_tool_error("native PTX debug metadata missing"));
    }
    let text = text.ok_or_else(|| nvptx_tool_error("cubin kernel text missing"))?;
    let info = info.ok_or_else(|| nvptx_tool_error("cubin kernel metadata missing"))?;
    let symbols = symbols.ok_or_else(|| nvptx_tool_error("cubin symbol table missing"))?;
    let bank = bank.ok_or_else(|| nvptx_tool_error("cubin constant parameter bank missing"))?;
    if profile.abi_version == 8 && !virtual_sm {
        return Err(nvptx_tool_error("Blackwell cubin virtual-SM note missing"));
    }
    let info_header = elf.section(info)?;
    let bank_header = elf.section(bank)?;
    if elf.u32(info_header + 40)? as usize != symbols
        || elf.u32(info_header + 44)? as usize != text
        || elf.u32(bank_header + 44)? as usize != text
    {
        return Err(nvptx_tool_error(
            "cubin kernel info/parameter-bank section binding mismatch",
        ));
    }
    let parameter_extent = artifact.parameters.last().map_or(0, |p| p.offset + p.size);
    if elf.usize64(bank_header + 32)? < profile.parameter_base + parameter_extent {
        return Err(nvptx_tool_error(
            "cubin constant bank cannot contain sealed parameter ABI",
        ));
    }
    let sym_header = elf.section(symbols)?;
    let strings = elf.data(elf.u32(sym_header + 40)? as usize)?;
    let sym_bytes = elf.data(symbols)?;
    if elf.usize64(sym_header + 56)? != 24 || sym_bytes.len() % 24 != 0 {
        return Err(nvptx_tool_error("invalid cubin symbol table stride"));
    }
    let text_header = elf.section(text)?;
    let text_address = elf.usize64(text_header + 16)? as u64;
    let text_size = elf.usize64(text_header + 32)? as u64;
    let mut found = 0;
    let mut bank_symbol = None;
    for (symbol_index, symbol) in sym_bytes.as_chunks::<24>().0.iter().enumerate() {
        let name = CubinElf::string(
            strings,
            u32::from_le_bytes(symbol[..4].try_into().unwrap()) as usize,
        )?;
        if name == artifact.entry_point {
            let value = u64::from_le_bytes(symbol[8..16].try_into().unwrap());
            let size = u64::from_le_bytes(symbol[16..24].try_into().unwrap());
            if symbol[4] != 0x12
                || symbol[5] & 0x10 == 0
                || u16::from_le_bytes(symbol[6..8].try_into().unwrap()) as usize != text
                || value != text_address
                || size == 0
                || size > text_size
            {
                return Err(nvptx_tool_error(
                    "cubin kernel symbol entry flag/value/extent disagrees with executable text",
                ));
            }
            found += 1;
        }
        if name == bank_name
            && (bank_symbol.replace(symbol_index).is_some()
                || symbol[4] != 3
                || u16::from_le_bytes(symbol[6..8].try_into().unwrap()) as usize != bank
                || symbol[8..24].iter().any(|byte| *byte != 0))
        {
            return Err(nvptx_tool_error(
                "cubin parameter bank must bind its unique constant-section symbol",
            ));
        }
    }
    if found != 1 {
        return Err(nvptx_tool_error(
            "cubin must define exactly one expected global kernel symbol",
        ));
    }
    let bank_symbol =
        bank_symbol.ok_or_else(|| nvptx_tool_error("cubin parameter bank symbol missing"))?;
    validate_cubin_parameters(
        elf.data(info)?,
        artifact,
        bank_symbol,
        profile.parameter_base,
    )
}
fn validate_cubin_parameters(
    mut data: &[u8],
    artifact: &NvptxArtifact,
    bank_symbol: usize,
    parameter_base: usize,
) -> Result<(), Diagnostic> {
    let mut parameters = vec![false; artifact.parameters.len()];
    let mut block = false;
    let mut parameter_bytes = false;
    let mut bank_binding = false;
    while !data.is_empty() {
        if data.len() < 4 {
            return Err(nvptx_tool_error("truncated CUDA kernel attribute"));
        }
        let format = data[0];
        let attribute = data[1];
        let value = u16::from_le_bytes([data[2], data[3]]) as usize;
        data = &data[4..];
        let payload = match format {
            1..=3 => &[][..],
            4 => {
                let payload = data
                    .get(..value)
                    .ok_or_else(|| nvptx_tool_error("truncated CUDA kernel metadata payload"))?;
                data = &data[value..];
                payload
            }
            _ => return Err(nvptx_tool_error("unknown CUDA kernel attribute format")),
        };
        if attribute == 0x0a {
            if bank_binding || format != 4 || payload.len() != 8 {
                return Err(nvptx_tool_error(
                    "invalid or duplicate CUDA parameter-bank binding",
                ));
            }
            let symbol = u32::from_le_bytes(payload[..4].try_into().unwrap()) as usize;
            let base = u16::from_le_bytes(payload[4..6].try_into().unwrap()) as usize;
            let size = u16::from_le_bytes(payload[6..8].try_into().unwrap()) as usize;
            let expected = artifact.parameters.last().map_or(0, |p| p.offset + p.size);
            if symbol != bank_symbol || base != parameter_base || size != expected {
                return Err(nvptx_tool_error(
                    "cubin parameter-bank symbol/base/extent disagrees with pinned ABI",
                ));
            }
            bank_binding = true;
        }
        if attribute == 0x19 {
            let expected = artifact.parameters.last().map_or(0, |p| p.offset + p.size);
            if parameter_bytes || format != 3 || value != expected {
                return Err(nvptx_tool_error(
                    "cubin parameter-bank extent disagrees with sealed ABI",
                ));
            }
            parameter_bytes = true;
        }
        if attribute == 0x10 {
            if block || payload.len() != 12 {
                return Err(nvptx_tool_error("invalid CUDA required block metadata"));
            }
            let dimensions = [
                u32::from_le_bytes(payload[0..4].try_into().unwrap()),
                u32::from_le_bytes(payload[4..8].try_into().unwrap()),
                u32::from_le_bytes(payload[8..12].try_into().unwrap()),
            ];
            if dimensions != [artifact.workgroup_size, 1, 1] {
                return Err(nvptx_tool_error("cubin schedule metadata mismatch"));
            }
            block = true;
        } else if attribute == 0x17 {
            if payload.len() != 12 {
                return Err(nvptx_tool_error("invalid CUDA parameter metadata size"));
            }
            let ordinal = u16::from_le_bytes(payload[4..6].try_into().unwrap()) as usize;
            let offset = u16::from_le_bytes(payload[6..8].try_into().unwrap()) as usize;
            let flags = u32::from_le_bytes(payload[8..12].try_into().unwrap());
            let size = ((flags >> 18) & 0x3fff) as usize;
            let parameter = artifact
                .parameters
                .get(ordinal)
                .ok_or_else(|| nvptx_tool_error("unexpected CUDA parameter ordinal"))?;
            let index = u32::from_le_bytes(payload[..4].try_into().unwrap());
            let expected_space = match parameter.kind {
                NvptxParameterKind::StoragePointer { .. } | NvptxParameterKind::FaultPointer => 4,
                _ => 0,
            };
            // Pointee logAlignment is not the argument's ABI alignment.
            // The pinned descriptors use one CBANK and global pointer arguments.
            if index != 0
                || (flags >> 8) & 0xf != expected_space
                || (flags >> 12) & 0x1f != 0x1f
                || flags & 0x0002_0000 != 0
            {
                return Err(nvptx_tool_error(
                    "cubin parameter index/address-space/bank disagrees with sealed ABI",
                ));
            }
            if parameters[ordinal] || parameter.offset != offset || parameter.size != size {
                return Err(nvptx_tool_error(
                    "cubin parameter ordinal/offset/size disagrees with sealed ABI",
                ));
            }
            parameters[ordinal] = true;
        }
    }
    if !block || !parameter_bytes || !bank_binding || parameters.iter().any(|seen| !seen) {
        return Err(nvptx_tool_error(
            "cubin required schedule/parameter metadata missing",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod native_cubin_rejection_tests {
    use super::*;
    #[test]
    fn real_cubin_launch_info_uses_exact_sass_type_on_all_supported_targets() {
        let checked = compile(
            "kernel native_bounds(inout y Buffer<u32>){y gpu.index 1u32 gpu.store}",
            &GpuLimits::default(),
            &Schedule::default(),
        )
        .unwrap();
        for architecture in [
            NvidiaArchitecture::Sm70,
            NvidiaArchitecture::Sm80,
            NvidiaArchitecture::Sm90,
            NvidiaArchitecture::Sm120,
        ] {
            let artifact = emit_nvptx(&checked, &NvptxOptions { architecture }).unwrap();
            let image = artifact
                .compile_ptx(std::path::Path::new("llc"))
                .unwrap()
                .compile_cubin(std::path::Path::new("ptxas"))
                .unwrap();
            let bytes = image.cubin();
            let mut elf = CubinElf {
                bytes,
                sections: 0,
                count: 0,
            };
            elf.sections = elf.usize64(40).unwrap();
            elf.count = elf.u16(60).unwrap() as usize;
            let names = elf.data(elf.u16(62).unwrap() as usize).unwrap();
            let info_name = format!(".nv.info.{}", artifact.entry_point);
            let section = (1..elf.count)
                .map(|index| elf.section(index).unwrap())
                .find(|section| {
                    CubinElf::string(names, elf.u32(*section).unwrap() as usize).unwrap()
                        == info_name
                })
                .unwrap();
            assert_eq!(elf.u32(section + 4).unwrap(), 0x7000_0000);
            for wrong_type in [1u32, 0x7000_0083] {
                let mut drift = bytes.to_vec();
                drift[section + 4..section + 8].copy_from_slice(&wrong_type.to_le_bytes());
                assert!(
                    validate_cubin(&drift, &artifact).is_err(),
                    "{} launch info must not accept PROGBITS or MERC metadata",
                    architecture.name()
                );
            }
        }
    }
    #[test]
    fn real_cubin_validator_rejects_target_table_and_launch_metadata_drift() {
        let checked = compile(
            "kernel native_bounds(inout y Buffer<u32>){y gpu.index 1u32 gpu.store}",
            &GpuLimits::default(),
            &Schedule::default(),
        )
        .unwrap();
        let artifact = emit_nvptx(
            &checked,
            &NvptxOptions {
                architecture: NvidiaArchitecture::Sm120,
            },
        )
        .unwrap();
        let image = artifact
            .compile_ptx(std::path::Path::new("llc"))
            .unwrap()
            .compile_cubin(std::path::Path::new("ptxas"))
            .unwrap();
        let mut wrong_target = image.cubin().to_vec();
        wrong_target[49] = 80;
        assert!(validate_cubin(&wrong_target, &artifact).is_err());
        let mut overflow = image.cubin().to_vec();
        overflow[40..48].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(validate_cubin(&overflow, &artifact).is_err());
        for length in [0, 6, 63] {
            assert!(validate_cubin(&image.cubin()[..length], &artifact).is_err());
        }
        let bytes = image.cubin();
        let mut elf = CubinElf {
            bytes,
            sections: 0,
            count: 0,
        };
        elf.sections = elf.usize64(40).unwrap();
        elf.count = elf.u16(60).unwrap() as usize;
        let names = elf.data(elf.u16(62).unwrap() as usize).unwrap();
        let virtual_sm = (1..elf.count)
            .find(|index| {
                CubinElf::string(
                    names,
                    elf.u32(elf.section(*index).unwrap()).unwrap() as usize,
                )
                .unwrap()
                    == ".note.nv.cuver"
            })
            .unwrap();
        let virtual_header = elf.section(virtual_sm).unwrap();
        let virtual_base = elf.usize64(virtual_header + 24).unwrap();
        let mut wrong_virtual_target = bytes.to_vec();
        wrong_virtual_target[virtual_base + 26..virtual_base + 28]
            .copy_from_slice(&90u16.to_le_bytes());
        assert!(validate_cubin(&wrong_virtual_target, &artifact).is_err());
        let symbols = (1..elf.count)
            .find(|index| elf.u32(elf.section(*index).unwrap() + 4).unwrap() == 2)
            .unwrap();
        let sym_header = elf.section(symbols).unwrap();
        let strings = elf
            .data(elf.u32(sym_header + 40).unwrap() as usize)
            .unwrap();
        let symbol_index = elf
            .data(symbols)
            .unwrap()
            .as_chunks::<24>()
            .0
            .iter()
            .position(|symbol| {
                CubinElf::string(
                    strings,
                    u32::from_le_bytes(symbol[..4].try_into().unwrap()) as usize,
                )
                .unwrap()
                    == artifact.entry_point
            })
            .unwrap();
        let symbol_base = elf.usize64(sym_header + 24).unwrap() + symbol_index * 24;
        let mut no_entry = bytes.to_vec();
        no_entry[symbol_base + 5] &= !0x10;
        assert!(validate_cubin(&no_entry, &artifact).is_err());
        let mut wrong_entry = bytes.to_vec();
        wrong_entry[symbol_base + 8] ^= 1;
        assert!(validate_cubin(&wrong_entry, &artifact).is_err());
        for size in [0u64, u64::MAX] {
            let mut bad_extent = bytes.to_vec();
            bad_extent[symbol_base + 16..symbol_base + 24].copy_from_slice(&size.to_le_bytes());
            assert!(validate_cubin(&bad_extent, &artifact).is_err());
        }
        let info_name = format!(".nv.info.{}", artifact.entry_point);
        let index = (1..elf.count)
            .find(|index| {
                let section = elf.section(*index).unwrap();
                CubinElf::string(names, elf.u32(section).unwrap() as usize).unwrap() == info_name
            })
            .unwrap();
        let section = elf.section(index).unwrap();
        let base = elf.usize64(section + 24).unwrap();
        let metadata = elf.data(index).unwrap();
        let mut offset = 0;
        let mut changed = 0;
        while offset < metadata.len() {
            let format = metadata[offset];
            let attribute = metadata[offset + 1];
            let size =
                u16::from_le_bytes(metadata[offset + 2..offset + 4].try_into().unwrap()) as usize;
            if attribute == 0x0a {
                for field in [4, 8, 10] {
                    let mut drift = bytes.to_vec();
                    drift[base + offset + field] ^= 1;
                    assert!(
                        validate_cubin(&drift, &artifact).is_err(),
                        "parameter bank binding/base/extent drift"
                    );
                    changed += 1;
                }
            } else if attribute == 0x17 {
                for (field, mask) in [(4, 1), (10, 1), (13, 1), (13, 0x10), (14, 2)] {
                    let mut drift = bytes.to_vec();
                    drift[base + offset + field] ^= mask;
                    assert!(
                        validate_cubin(&drift, &artifact).is_err(),
                        "parameter ordinal/bank/address-space drift"
                    );
                    changed += 1;
                }
            } else if attribute == 0x10 || attribute == 0x19 {
                let mut drift = bytes.to_vec();
                let field = if attribute == 0x10 {
                    offset + 4
                } else {
                    offset + 2
                };
                drift[base + field] ^= 1;
                assert!(
                    validate_cubin(&drift, &artifact).is_err(),
                    "launch metadata drift {attribute:#x}"
                );
                changed += 1;
            }
            offset += 4 + if format == 4 { size } else { 0 };
        }
        assert!(changed >= artifact.parameters.len() + 5);
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn nvptx_tool_accepts_outputs_exactly_at_file_quota() {
    let work = NvptxWork::create().unwrap();
    let artifact = work.0.join("artifact");
    let mut command = std::process::Command::new("/bin/sh");
    command.args([
        "-c",
        "dd if=/dev/zero of=artifact bs=64 count=1 status=none; \
         printf %064d 0; printf %064d 0 >&2",
    ]);
    let output = work.run(command, Some(&artifact), 64).unwrap();
    assert_eq!(output.len(), 64);
    assert_eq!(
        std::fs::metadata(work.0.join("tool.stderr")).unwrap().len(),
        64
    );
    assert_eq!(nvptx_read(&artifact, 64).unwrap(), [0u8; 64]);
}

#[cfg(all(test, target_os = "linux"))]
mod nvptx_tool_supervision_tests {
    use super::NvptxWork;
    use std::{
        fs,
        process::Command,
        time::{Duration, Instant},
    };

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    fn assert_descendant_stopped(work: &NvptxWork) {
        let pid: i32 = fs::read_to_string(work.0.join("child.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match fs::read_to_string(format!("/proc/{pid}/stat")) {
                Err(error)
                    if error.kind() == std::io::ErrorKind::NotFound
                        || error.raw_os_error() == Some(libc::ESRCH) =>
                {
                    // A task may exit after procfs lookup but before its stat read.
                    return;
                }
                Ok(stat) if stat.rsplit_once(") ").unwrap().1.starts_with('Z') => return,
                Ok(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                state => {
                    // Do not leave the actor running if this regression test fails.
                    unsafe {
                        libc::kill(pid, libc::SIGKILL);
                    }
                    panic!("owned tool descendant remains runnable: {state:?}");
                }
            }
        }
    }

    #[test]
    fn successful_and_failed_tools_stop_descendants_and_preserve_output() {
        for success in [true, false] {
            let work = NvptxWork::create().unwrap();
            let artifact = work.0.join("artifact");
            let script = format!(
                "sleep 60 & echo $! > child.pid; printf artifact > artifact; \
                 printf preserved; printf diagnostic >&2; exit {}",
                if success { 0 } else { 7 }
            );
            let result = work.run(shell(&script), Some(&artifact), 64);
            assert_descendant_stopped(&work);
            assert_eq!(fs::read(&artifact).unwrap(), b"artifact");
            assert_eq!(fs::read(work.0.join("tool.stdout")).unwrap(), b"preserved");
            assert_eq!(fs::read(work.0.join("tool.stderr")).unwrap(), b"diagnostic");
            if success {
                assert_eq!(result.unwrap(), "preserved");
            } else {
                let error = result.unwrap_err();
                assert_eq!(error.code, "N003");
            }
        }
    }

    #[test]
    fn child_quota_caps_logs_artifact_and_unmonitored_files() {
        for destination in ["tool.stdout", "tool.stderr", "artifact", "scratch"] {
            let work = NvptxWork::create().unwrap();
            let artifact = work.0.join("artifact");
            let script = format!(
                "sleep 60 & echo $! > child.pid; printf artifact > artifact; \
                 exec dd if=/dev/zero of={destination} bs=4096 count=1 status=none"
            );
            let result = work.run(shell(&script), Some(&artifact), 64);
            assert_descendant_stopped(&work);
            let error = result.unwrap_err();
            assert_eq!(error.code, "N003");
            assert_eq!(fs::metadata(work.0.join(destination)).unwrap().len(), 64);
            for path in ["tool.stdout", "tool.stderr", "artifact", "scratch"] {
                if let Ok(metadata) = fs::metadata(work.0.join(path)) {
                    assert!(metadata.len() <= 64, "{path} exceeded child quota");
                }
            }
        }
    }

    #[test]
    fn post_exit_artifact_admission_rejects_renamed_oversized_files_and_directories() {
        for directory in [false, true] {
            let work = NvptxWork::create().unwrap();
            let prepared = work.0.join("prepared");
            if directory {
                fs::create_dir(&prepared).unwrap();
            } else {
                fs::write(&prepared, [0u8; 65]).unwrap();
            }
            let artifact = work.0.join("artifact");
            let error = work
                .run(shell("mv prepared artifact"), Some(&artifact), 64)
                .unwrap_err();
            assert_eq!(error.code, "N003");
        }
    }

    #[test]
    fn fifo_outputs_fail_without_waiting_for_a_writer() {
        use std::os::unix::fs::FileTypeExt;
        for destination in ["tool.stdout", "tool.stderr", "artifact"] {
            let work = NvptxWork::create().unwrap();
            let artifact = work.0.join("artifact");
            let script = format!(
                "sleep 60 & echo $! > child.pid; printf artifact > artifact; \
                 rm -f {destination}; mkfifo {destination}"
            );
            let started = Instant::now();
            let result = work.run(shell(&script), Some(&artifact), 64);
            assert!(started.elapsed() < Duration::from_secs(2));
            assert_descendant_stopped(&work);
            assert_eq!(result.unwrap_err().code, "N003");
            assert!(
                fs::symlink_metadata(work.0.join(destination))
                    .unwrap()
                    .file_type()
                    .is_fifo()
            );
        }
    }

    #[test]
    fn inherited_lower_limit_and_ignored_blocked_signal_cannot_hide_exhaustion() {
        use std::os::unix::process::CommandExt;
        let work = NvptxWork::create().unwrap();
        let mut command = shell("exec dd if=/dev/zero of=scratch bs=4096 count=1 status=none");
        unsafe {
            command.pre_exec(|| {
                let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();
                if libc::getrlimit(libc::RLIMIT_FSIZE, limit.as_mut_ptr()) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let mut limit = limit.assume_init();
                limit.rlim_cur = limit.rlim_cur.min(32);
                limit.rlim_max = limit.rlim_max.min(32);
                if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                let mut signals: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut signals);
                libc::sigaddset(&mut signals, libc::SIGXFSZ);
                if libc::sigprocmask(libc::SIG_BLOCK, &signals, std::ptr::null_mut()) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let error = work.run(command, None, 64).unwrap_err();
        assert_eq!(error.code, "N003");
        assert_eq!(fs::metadata(work.0.join("scratch")).unwrap().len(), 32);
    }

    #[test]
    fn thirty_second_timeout_stops_tool_group() {
        let work = NvptxWork::create().unwrap();
        let started = Instant::now();
        let result = work.run(shell("sleep 60 & echo $! > child.pid; wait"), None, 64);
        assert_descendant_stopped(&work);
        let error = result.unwrap_err();
        assert_eq!(error.code, "N003");
        assert!(started.elapsed() >= Duration::from_secs(30));
        assert!(started.elapsed() < Duration::from_secs(40));
    }
}

#[cfg(test)]
mod native_debug_rejection_tests {
    use super::*;
    const SOURCE: &str =
        "kernel debug_store(inout y Buffer<u32>) {\n y gpu.index\n 1u32 gpu.store\n}\n";

    #[test]
    fn source_provenance_is_granted_only_by_source_compilation() {
        let checked = compile(SOURCE, &Default::default(), &Default::default()).unwrap();
        assert!(checked.has_checked_source);
        let mut raw = verify(checked.ir.clone(), &Default::default(), &Default::default()).unwrap();
        assert!(!raw.has_checked_source);
        // Even internally substituted identity bytes do not grant provenance.
        // Public callers cannot write either field.
        raw.source_identity = checked.source_identity.clone();
        let options = NvptxOptions {
            architecture: NvidiaArchitecture::Sm120,
        };
        assert!(emit_nvptx_debug(&raw, &options, SOURCE).is_err());
        assert!(emit_nvptx_debug(&checked, &options, SOURCE).is_ok());
    }

    #[test]
    fn actual_private_ptx_rejects_substituted_file_ordinals_lines_and_private_paths() {
        let checked = compile(SOURCE, &Default::default(), &Default::default()).unwrap();
        let artifact = emit_nvptx_debug(
            &checked,
            &NvptxOptions {
                architecture: NvidiaArchitecture::Sm120,
            },
            SOURCE,
        )
        .unwrap();
        let ptx = artifact.compile_ptx(std::path::Path::new("llc")).unwrap();
        let debug = artifact.debug.as_ref().unwrap();
        validate_debug_ptx(ptx.ptx(), debug).unwrap();
        assert!(
            validate_debug_ptx(
                &ptx.ptx()
                    .replace(&debug.filename, "/private/substituted-source.kh"),
                debug
            )
            .is_err()
        );
        let without_files = ptx
            .ptx()
            .lines()
            .filter(|line| !line.trim().starts_with(".file"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(validate_debug_ptx(&without_files, debug).is_err());
        for location in [
            ".loc 2 3 0",
            ".loc 1 4294967295 0",
            ".loc 1 3 9999",
            ".loc 1 broken 0",
        ] {
            assert!(validate_debug_ptx(&format!("{}\n{location}\n", ptx.ptx()), debug).is_err());
        }
    }

    #[test]
    fn actual_native_debug_line_section_and_resource_reports_are_required() {
        let checked = compile(SOURCE, &Default::default(), &Default::default()).unwrap();
        let artifact = emit_nvptx_debug(
            &checked,
            &NvptxOptions {
                architecture: NvidiaArchitecture::Sm120,
            },
            SOURCE,
        )
        .unwrap();
        let image = artifact
            .compile_ptx(std::path::Path::new("llc"))
            .unwrap()
            .compile_cubin(std::path::Path::new("ptxas"))
            .unwrap();
        let report = image.assembler_report().unwrap();
        assert!(parse_ptxas_resources(&report.replace("sm_120", "sm_80"), &artifact).is_err());
        assert!(
            parse_ptxas_resources(&report.replace(" registers", " registerz"), &artifact).is_err()
        );
        assert!(parse_ptxas_resources(&format!("{report}{report}"), &artifact).is_err());
        let compilation = format!(
            "ptxas info    : Compiling entry function '{}' for '{}'\n",
            artifact.entry_point,
            artifact.architecture.name()
        );
        let properties = format!(
            "ptxas info    : Function properties for {}\n",
            artifact.entry_point
        );
        assert!(parse_ptxas_resources(&format!("{report}{compilation}"), &artifact).is_err());
        assert!(parse_ptxas_resources(&format!("{report}{properties}"), &artifact).is_err());
        assert!(
            parse_ptxas_resources(
                &report.replace(" registers", " registers, 1 registers"),
                &artifact
            )
            .is_err()
        );
        assert!(
            parse_ptxas_resources(
                &report.replace(" registers", " registers-substituted"),
                &artifact
            )
            .is_err()
        );
        assert!(
            parse_ptxas_resources(
                &report.replace(
                    &format!("Function properties for {}", artifact.entry_point),
                    &format!(
                        "Function properties for {}_substituted",
                        artifact.entry_point
                    )
                ),
                &artifact
            )
            .is_err()
        );
        let mut bytes = image.cubin().to_vec();
        let position = bytes
            .windows(b".debug_line\0".len())
            .position(|window| window == b".debug_line\0")
            .unwrap();
        bytes[position + 1] = b'X';
        assert!(validate_debug_cubin(&bytes).is_err());
        assert!(image.validate_deployment_bytes(&bytes).is_err());
    }

    #[test]
    fn actual_debug_ptx_metadata_is_nonloadable_and_never_an_ordinary_fallback() {
        let checked = compile(SOURCE, &Default::default(), &Default::default()).unwrap();
        for architecture in [
            NvidiaArchitecture::Sm70,
            NvidiaArchitecture::Sm80,
            NvidiaArchitecture::Sm90,
            NvidiaArchitecture::Sm120,
        ] {
            let options = NvptxOptions { architecture };
            let artifact = emit_nvptx_debug(&checked, &options, SOURCE).unwrap();
            let image = artifact
                .compile_ptx(std::path::Path::new("llc"))
                .unwrap()
                .compile_cubin(std::path::Path::new("ptxas"))
                .unwrap();
            let ordinary = emit_nvptx(&checked, &options).unwrap();
            assert!(validate_cubin(image.cubin(), &ordinary).is_err());
            let elf = CubinElf {
                bytes: image.cubin(),
                sections: u64::from_le_bytes(image.cubin()[40..48].try_into().unwrap()) as usize,
                count: u16::from_le_bytes(image.cubin()[60..62].try_into().unwrap()) as usize,
            };
            let names = elf.data(elf.u16(62).unwrap() as usize).unwrap();
            for index in 1..elf.count {
                let header = elf.section(index).unwrap();
                let name = CubinElf::string(names, elf.u32(header).unwrap() as usize).unwrap();
                if name.ends_with("nv_debug_ptx_txt") || name == ".debug_line" {
                    for forbidden in [2u64, 4u64] {
                        let mut changed = image.cubin().to_vec();
                        let flags = elf.usize64(header + 8).unwrap() as u64 | forbidden;
                        changed[header + 8..header + 16].copy_from_slice(&flags.to_le_bytes());
                        assert!(
                            validate_cubin(&changed, &artifact)
                                .and_then(|_| validate_debug_cubin(&changed))
                                .is_err()
                        );
                    }
                }
            }
            let mut changed_target = image.cubin().to_vec();
            changed_target[49] ^= 1;
            assert!(validate_cubin(&changed_target, &artifact).is_err());
        }
    }

    #[test]
    fn actual_sass_requires_exact_kernel_file_and_correlated_native_instructions() {
        let checked = compile(SOURCE, &Default::default(), &Default::default()).unwrap();
        let artifact = emit_nvptx_debug(
            &checked,
            &NvptxOptions {
                architecture: NvidiaArchitecture::Sm120,
            },
            SOURCE,
        )
        .unwrap();
        let image = artifact
            .compile_ptx(std::path::Path::new("llc"))
            .unwrap()
            .compile_cubin(std::path::Path::new("ptxas"))
            .unwrap();
        let inspection = image
            .inspect_debug(std::path::Path::new("nvdisasm"))
            .unwrap();
        let sass = inspection.sass();
        let debug = artifact.debug.as_ref().unwrap();
        validate_debug_sass(sass, &artifact).unwrap();
        for filename in [
            format!("/private/{}", debug.filename),
            format!("{}.substituted", debug.filename),
        ] {
            assert!(
                validate_debug_sass(&sass.replace(&debug.filename, &filename), &artifact).is_err()
            );
        }
        assert!(
            validate_debug_sass(
                &sass.replace(
                    &artifact.entry_point,
                    &format!("{}_substituted", artifact.entry_point)
                ),
                &artifact
            )
            .is_err()
        );
        let without_instructions = sass
            .lines()
            .filter(|line| !line.trim_start().starts_with("/*"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(validate_debug_sass(&without_instructions, &artifact).is_err());
        let without_locations = sass
            .lines()
            .filter(|line| !line.trim_start().starts_with("//## File "))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(validate_debug_sass(&without_locations, &artifact).is_err());
        assert!(
            validate_debug_sass(
                &format!(
                    "{}\n{} line {}\n",
                    artifact.entry_point, debug.filename, debug.locations[0].line
                ),
                &artifact
            )
            .is_err()
        );
        assert!(
            validate_debug_sass(
                &format!(
                    "{sass}\n//## File \"{}\", line 4294967295\n",
                    debug.filename
                ),
                &artifact
            )
            .is_err()
        );
    }

    #[test]
    fn private_debug_profile_rejects_out_of_range_columns_and_output_budget_exhaustion() {
        let source = format!(
            "kernel debug_store(inout y Buffer<u32>) {{\n{}y gpu.index 1u32 gpu.store\n}}\n",
            " ".repeat(65_536)
        );
        let checked = compile(&source, &Default::default(), &Default::default()).unwrap();
        assert!(
            emit_nvptx_debug(
                &checked,
                &NvptxOptions {
                    architecture: NvidiaArchitecture::Sm120,
                },
                &source
            )
            .is_err()
        );
        let checked = compile(SOURCE, &Default::default(), &Default::default()).unwrap();
        let mut bounded = checked.clone();
        // Permit ordinary lowering but not the larger private metadata/map.
        bounded.limits.max_artifact_bytes = emit_nvptx(
            &checked,
            &NvptxOptions {
                architecture: NvidiaArchitecture::Sm120,
            },
        )
        .unwrap()
        .llvm_ir()
        .len();
        assert!(
            emit_nvptx_debug(
                &bounded,
                &NvptxOptions {
                    architecture: NvidiaArchitecture::Sm120,
                },
                SOURCE
            )
            .is_err()
        );
    }

    fn native_pass(body: &str) -> NvptxArtifact {
        assemble_native_pass(
            NativePassSpec {
                family: "debug-unit",
                entry: "khan_native_debug_unit".into(),
                declarations: "",
                body: body.into(),
                bindings: vec![],
                scalars: vec![],
                workgroup_size: 64,
                convergent: false,
                identity: b"debug-unit".to_vec(),
                variant: None,
            },
            &NvptxOptions {
                architecture: NvidiaArchitecture::Sm120,
            },
        )
        .unwrap()
    }

    #[test]
    fn native_line_roles_follow_the_generated_instruction_text() {
        let mut guards = std::collections::HashSet::new();
        let mut role = |line: &str, block: &str| native_line_role(line, block, &mut guards);
        assert_eq!(
            role(
                "  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()",
                "entry"
            ),
            "thread-index"
        );
        assert_eq!(
            role("  %length64 = zext i32 %length to i64", "entry"),
            "bounds-guard"
        );
        assert_eq!(
            role("  %outside = icmp uge i64 %lane, %length64", "entry"),
            "bounds-guard"
        );
        assert_eq!(
            role("  br i1 %outside, label %exit, label %bounds", "entry"),
            "bounds-guard"
        );
        assert_eq!(
            role("  br i1 %other, label %exit, label %bounds", "entry"),
            "control-flow"
        );
        assert_eq!(
            role("  %short = icmp uge i64 %lane, %len0", "bounds"),
            "bounds-guard"
        );
        assert_eq!(
            role(
                "  %slot = getelementptr i32, ptr addrspace(1) %b0, i64 %lane",
                "body"
            ),
            "address"
        );
        assert_eq!(
            role("  %x = load i32, ptr addrspace(1) %slot, align 4", "body"),
            "global-load"
        );
        assert_eq!(
            role("  %y = load i32, ptr addrspace(3) %slot, align 4", "body"),
            "shared-load"
        );
        assert_eq!(
            role("  store i32 %x, ptr addrspace(3) %slot, align 4", "body"),
            "shared-store"
        );
        assert_eq!(
            role("  store i32 %x, ptr addrspace(1) %slot, align 4", "body"),
            "global-store"
        );
        assert_eq!(
            role(
                "  %old = atomicrmw add ptr addrspace(1) %slot, i32 1 monotonic, align 4",
                "count"
            ),
            "atomic"
        );
        assert_eq!(
            role(
                "  %old = atomicrmw umin ptr addrspace(1) %fault, i32 %k monotonic, align 4",
                "body"
            ),
            "fault-path"
        );
        assert_eq!(
            role(
                "  %old = atomicrmw add ptr addrspace(1) %slot, i32 1 monotonic, align 4",
                "faulted"
            ),
            "fault-path"
        );
        assert_eq!(
            role(
                "  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ \"convergencectrl\"(token %conv) ]",
                "body"
            ),
            "barrier"
        );
        assert_eq!(
            role(
                "  %conv = call token @llvm.experimental.convergence.entry()",
                "entry"
            ),
            "convergence-token"
        );
        assert_eq!(role("  %s = fadd float %a, %b", "body"), "float-arithmetic");
        assert_eq!(role("  %s = add i32 %a, %b", "body"), "integer-arithmetic");
        assert_eq!(
            role("  %s = select i1 %c, i32 %a, i32 %b", "body"),
            "arithmetic"
        );
        assert_eq!(
            role("  call void @llvm.nvvm.cp.async.commit.group()", "body"),
            "async-copy"
        );
        assert_eq!(
            role(
                "  %d = call { float } @llvm.nvvm.mma.m16n8k16.row.col.f32.f32(i32 %a)",
                "body"
            ),
            "tensor-core-mma"
        );
        assert_eq!(role("  ret void", "exit"), "control-flow");
    }

    #[test]
    fn native_program_debug_is_only_for_untouched_generated_passes() {
        let base = native_pass("  ret void\n");
        let debug = emit_native_pass_debug(&base, None).unwrap();
        let sealed = debug.debug.as_ref().unwrap();
        assert_eq!(sealed.profile, PROFILE_NATIVE_PROGRAM_LINES);
        assert_eq!(sealed.locations.len(), 1);
        assert!(debug.llvm_ir.contains("  ret void, !dbg !10\n"));
        // The ordinary artifact is unchanged and an already-debug pass is refused.
        assert!(base.debug.is_none() && !base.llvm_ir.contains("!dbg"));
        assert!(emit_native_pass_debug(&debug, None).is_err());
        // Only generated native passes qualify: an elementwise-contract artifact does not.
        let mut elementwise = base.clone();
        elementwise.contract_identity = "elementwise-nvptx-0|x".into();
        assert!(emit_native_pass_debug(&elementwise, None).is_err());
        // Comments, foreign metadata, declaration drift and byte budgets fail closed.
        for tampered in [
            base.llvm_ir.replace("ret void", "ret void ; note"),
            format!("{}!7 = !{{}}\n", base.llvm_ir),
            base.llvm_ir
                .replace("\"nvvm.reqntid\"=\"64,1,1\"", "\"nvvm.reqntid\"=\"32,1,1\""),
            base.llvm_ir
                .replace("entry:\n", "entry:\n  %x = add i32 1, 2 ; c\n"),
            base.llvm_ir.replace("entry:\n", "start:\n"),
            base.llvm_ir
                .replace("  ret void\n", "  ret void\nstray text\n"),
        ] {
            let mut artifact = base.clone();
            artifact.llvm_ir = tampered;
            assert!(emit_native_pass_debug(&artifact, None).is_err());
        }
        let mut bounded = base.clone();
        bounded.max_artifact_bytes = base.llvm_ir.len();
        assert!(emit_native_pass_debug(&bounded, None).is_err());
    }

    #[test]
    fn native_khan_origin_binds_exact_source_digest_and_utf8_span() {
        let source = "# λ\nkernel k() { x tensor.histogram }\n";
        let digest = crate::digest::sha256_hex(source.as_bytes());
        let start = source.find("tensor.histogram").unwrap();
        let span = Span {
            start,
            end: start + "tensor.histogram".len(),
        };
        let origin = NativeKhanOrigin::new(source, &digest, span).unwrap();
        assert_eq!((origin.line(), origin.column()), (2, 16));
        assert_eq!(origin.word(), "tensor.histogram");
        assert_eq!(origin.filename(), format!("khan-{digest}.kh"));
        assert!(NativeKhanOrigin::new(source, &"0".repeat(64), span).is_err());
        assert!(NativeKhanOrigin::new(&format!("{source} "), &digest, span).is_err());
        for bad in [
            Span { start: 3, end: 3 },
            Span { start: 4, end: 3 },
            Span {
                start: 0,
                end: source.len() + 1,
            },
            // Inside the two-byte `λ`.
            Span { start: 3, end: 5 },
        ] {
            assert!(NativeKhanOrigin::new(source, &digest, bad).is_err());
        }
    }
}
