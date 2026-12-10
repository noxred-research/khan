//! Proposed `structured-workgroup-0`: structured control flow, workgroup memory and the
//! workgroup barrier for the elementwise kernel source profile (P004-T01, P010-T01, K014).
//!
//! The profile is a separate checked IR so every existing elementwise artifact stays
//! byte-identical. [`compile`] parses the postfix source, [`verify`] mints an immutable
//! [`CheckedStructured`] witness, and the witness feeds a CPU reference ([`evaluate`]), a WGSL
//! emitter ([`emit_wgsl`]) and a native NVPTX emitter ([`emit_nvptx`]). Nothing here is a
//! browser/driver qualification.
//!
//! The central rule is K014: a workgroup barrier must be reached by every invocation of its
//! workgroup. Verification tracks uniformity at three execution scopes (launch, workgroup,
//! invocation) together with the *source* of every non-uniform value, so a barrier under a
//! varying condition is rejected with the value that makes the condition vary (E0521). The same
//! pass applies the secret-role source-shape lint (E0524, no constant-time claim) and a
//! conservative workgroup-memory race and initialization discipline (E0522).
use crate::gpu::{
    self, Access, BindingDescriptor, GpuArtifact, GpuLimits, GpuType, LaunchLimits, NvptxArtifact,
    NvptxBinding, NvptxOptions, Parameter, ParameterKind, Scalar, Schedule, StorageData,
};
use crate::lexer::TokenKind;
use crate::parser::valid_identifier;
use crate::source::{Diagnostic, Span};
use std::collections::{BTreeMap, BTreeSet};

/// WGSL ABI of the structured profile; distinct from `elementwise-wgsl-0` so a consumer that
/// does not know workgroup memory and barriers refuses the package.
pub const WGSL_ABI: &str = "structured-workgroup-wgsl-0";
pub const PROFILE: &str = "structured-workgroup-0";
/// Maximum nesting depth of `if`/`repeat` blocks.
pub const MAX_DEPTH: usize = 8;
/// Maximum trip count of one `repeat`; the unrolled instruction budget bounds the total.
pub const MAX_REPEAT: u32 = 1024;
pub const MAX_ARRAYS: usize = 4;
/// Default WebGPU `maxComputeWorkgroupStorageSize`.
pub const MAX_WORKGROUP_BYTES: u32 = 16384;

fn fail(code: &'static str, message: impl Into<String>, span: Span) -> Diagnostic {
    Diagnostic::new(code, message, span)
}

/// Execution scope at which a value is the same for every participant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Identical for every invocation of the launch (constants, scalar parameters, loop indices).
    Launch,
    /// Identical for every invocation of one workgroup (the workgroup id and values derived from it).
    Workgroup,
    /// May differ between invocations of one workgroup.
    Invocation,
}
impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Self::Launch => "launch-uniform",
            Self::Workgroup => "workgroup-uniform",
            Self::Invocation => "invocation-varying",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SBinary {
    WrapAdd,
    WrapSub,
    WrapMul,
    /// Left shift by `right mod 32` (u32 only).
    ShlMod,
    /// Logical right shift by `right mod 32` (u32 only).
    ShrMod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}
impl SBinary {
    pub fn word(self) -> &'static str {
        match self {
            Self::WrapAdd => "gpu.add.wrap",
            Self::WrapSub => "gpu.sub.wrap",
            Self::WrapMul => "gpu.mul.wrap",
            Self::ShlMod => "gpu.shl.mod",
            Self::ShrMod => "gpu.shr.mod",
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
}

#[derive(Clone, Debug, PartialEq)]
pub enum ValueKind {
    Constant(Scalar),
    Parameter(usize),
    /// `gpu.index`: the global invocation index (the only index global storage accepts).
    GlobalIndex,
    /// `gpu.local.index`: the invocation index within its workgroup.
    LocalIndex,
    /// `gpu.workgroup.id`: the workgroup index.
    WorkgroupId,
    /// `gpu.workgroup.size`: the scheduled workgroup size (a compile-time constant).
    WorkgroupSize,
    /// `gpu.active`: `gpu.index < logical length`.
    Active,
    /// `gpu.repeat.index`: the current iteration of the innermost enclosing `repeat`.
    RepeatIndex,
    /// `binding gpu.index gpu.load`: zero for an inactive lane.
    Load {
        binding: usize,
    },
    /// `array index gpu.workgroup.load`.
    WorkgroupLoad {
        array: usize,
        index: usize,
    },
    Binary {
        op: SBinary,
        left: usize,
        right: usize,
    },
    Select {
        otherwise: usize,
        selected: usize,
        condition: usize,
    },
}
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Value {
        id: usize,
        kind: ValueKind,
        span: Span,
    },
    /// `binding gpu.index value gpu.store`: skipped for an inactive lane.
    Store {
        binding: usize,
        value: usize,
        span: Span,
    },
    /// `array index value gpu.workgroup.store`; the index must be `gpu.local.index`.
    WorkgroupStore {
        array: usize,
        index: usize,
        value: usize,
        span: Span,
    },
    Barrier {
        span: Span,
    },
    If {
        condition: usize,
        then: Vec<Node>,
        otherwise: Vec<Node>,
        span: Span,
    },
    Repeat {
        count: u32,
        body: Vec<Node>,
        span: Span,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkgroupArray {
    pub name: String,
    pub element: GpuType,
    pub span: Span,
}
/// Mutable untrusted input; [`verify`] re-checks everything.
#[derive(Clone, Debug, PartialEq)]
pub struct StructuredIr {
    pub name: String,
    pub parameters: Vec<Parameter>,
    /// One flag per parameter: the `secret` role.
    pub secret: Vec<bool>,
    pub arrays: Vec<WorkgroupArray>,
    pub body: Vec<Node>,
    pub source_bytes: usize,
}

/// Only [`verify`]/[`compile`] construct this witness.
#[derive(Clone, Debug)]
pub struct CheckedStructured {
    ir: StructuredIr,
    types: Vec<Option<GpuType>>,
    levels: Vec<Level>,
    schedule: Schedule,
    limits: GpuLimits,
    unrolled_nodes: u64,
    barriers_static: usize,
    barriers_unrolled: u64,
    source_fingerprint: u64,
    source_identity: std::sync::Arc<[u8]>,
}
impl CheckedStructured {
    pub fn ir(&self) -> &StructuredIr {
        &self.ir
    }
    pub fn value_types(&self) -> &[Option<GpuType>] {
        &self.types
    }
    pub fn levels(&self) -> &[Level] {
        &self.levels
    }
    pub fn workgroup_size(&self) -> u32 {
        self.schedule.workgroup_size
    }
    /// Barriers written in the source.
    pub fn barriers_static(&self) -> usize {
        self.barriers_static
    }
    /// Barriers one invocation executes after bounded loops are unrolled.
    pub fn barriers_executed(&self) -> u64 {
        self.barriers_unrolled
    }
    /// Instruction nodes one invocation executes after bounded loops are unrolled.
    pub fn unrolled_nodes(&self) -> u64 {
        self.unrolled_nodes
    }
    pub fn workgroup_bytes(&self) -> u32 {
        self.ir.arrays.len() as u32 * 4 * self.schedule.workgroup_size
    }
    pub fn source_identity(&self) -> &[u8] {
        &self.source_identity
    }
    pub fn parameter_bytes(&self) -> usize {
        ((self.scalar_parameters().len() + 1) * 4).div_ceil(16) * 16
    }
    pub fn storage_parameters(&self) -> Vec<(usize, &Parameter, GpuType, Access)> {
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
    pub fn scalar_parameters(&self) -> Vec<(usize, &Parameter, GpuType)> {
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
    /// Same wire layout as the elementwise profile: logical length at 0, scalars at 4+4i.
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
            if value.ty() != *ty {
                return Err(fail(
                    "E0504",
                    "uniform scalar type mismatch",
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
}

// ---------------------------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------------------------

/// Words and declarations that select this profile. Only body tokens count, so a parameter
/// named like one of them stays in the elementwise profile.
const PROFILE_WORDS: [&str; 14] = [
    "workgroup",
    "if",
    "else",
    "repeat",
    "gpu.workgroup.barrier",
    "gpu.workgroup.load",
    "gpu.workgroup.store",
    "gpu.local.index",
    "gpu.workgroup.id",
    "gpu.workgroup.size",
    "gpu.active",
    "gpu.repeat.index",
    "gpu.shl.mod",
    "gpu.shr.mod",
];
/// True when the source uses a word of the structured workgroup profile in its body, or a
/// `secret` role marker in its parameter list. A source that does not lex is left to the
/// elementwise front end, which reports the lexical error.
pub fn uses_structured_profile(source: &str) -> bool {
    let Ok(tokens) = crate::lexer::lex(source, &crate::source::Limits::default()) else {
        return false;
    };
    let Some(open) = tokens.iter().position(|t| t.kind == TokenKind::LBrace) else {
        return false;
    };
    let atom = |i: usize| match tokens.get(i).map(|t| &t.kind) {
        Some(TokenKind::Atom(word)) => Some(word.as_str()),
        _ => None,
    };
    // `secret` is a marker unless it is itself the parameter name, which the token after it
    // (a type or a buffer type) gives away.
    let marker = (0..open).any(|i| {
        atom(i) == Some("secret")
            && atom(i + 1).is_some_and(|next| {
                !matches!(next, "f32" | "i32" | "u32" | "bool") && !next.starts_with("Buffer<")
            })
    });
    // A parameter may be named like a profile word; the parameter list shadows that word in the
    // body, so such a use does not select this profile.
    let parameters: BTreeSet<&str> = (0..open).filter_map(atom).collect();
    marker
        || tokens[open..].iter().any(|t| {
            matches!(&t.kind, TokenKind::Atom(word)
                if PROFILE_WORDS.contains(&word.as_str()) && !parameters.contains(word.as_str()))
        })
}

#[derive(Clone, Copy)]
enum Item {
    Value(usize),
    Binding(usize),
    Array(usize),
}
struct Scope {
    stack: Vec<Item>,
    locals: BTreeMap<String, Item>,
}
struct Builder<'a> {
    p: gpu::Parser<'a>,
    parameters: Vec<Parameter>,
    arrays: Vec<WorkgroupArray>,
    kinds: Vec<ValueKind>,
    nodes: usize,
    limits: &'a GpuLimits,
}
impl Builder<'_> {
    fn count(&mut self, span: Span) -> Result<(), Diagnostic> {
        self.nodes += 1;
        if self.nodes > self.limits.max_instructions.min(4096) {
            return Err(fail("E0502", "GPU instruction budget exhausted", span));
        }
        Ok(())
    }
    fn value(
        &mut self,
        scope: &mut Scope,
        nodes: &mut Vec<Node>,
        kind: ValueKind,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.count(span)?;
        let id = self.kinds.len();
        self.kinds.push(kind.clone());
        nodes.push(Node::Value { id, kind, span });
        scope.stack.push(Item::Value(id));
        Ok(())
    }
    fn pop_value(scope: &mut Scope, span: Span) -> Result<usize, Diagnostic> {
        match scope.stack.pop() {
            Some(Item::Value(v)) => Ok(v),
            _ => Err(fail("E0501", "GPU stack requires scalar value", span)),
        }
    }
    fn pop_binding(scope: &mut Scope, span: Span) -> Result<usize, Diagnostic> {
        match scope.stack.pop() {
            Some(Item::Binding(v)) => Ok(v),
            _ => Err(fail("E0501", "GPU stack requires storage binding", span)),
        }
    }
    fn pop_array(scope: &mut Scope, span: Span) -> Result<usize, Diagnostic> {
        match scope.stack.pop() {
            Some(Item::Array(v)) => Ok(v),
            _ => Err(fail("E0501", "GPU stack requires workgroup array", span)),
        }
    }
    fn gid_index(&self, index: usize, span: Span) -> Result<(), Diagnostic> {
        if self.kinds.get(index) == Some(&ValueKind::GlobalIndex) {
            Ok(())
        } else {
            Err(fail(
                "E0503",
                "GPU accesses require the proved gpu.index; arbitrary/scatter indexing is unsupported",
                span,
            ))
        }
    }
    fn open_block(&mut self, what: &str) -> Result<(), Diagnostic> {
        self.p.expect(TokenKind::LBrace).map_err(|d| {
            fail(
                "E0500",
                format!("{what} requires a braced block: {}", d.message),
                d.span,
            )
        })
    }
    /// Parse words up to the matching `}` (consumed). A block never consumes values pushed
    /// by its parent: it starts with an empty stack and must end with an empty stack.
    fn block(
        &mut self,
        locals: &BTreeMap<String, Item>,
        depth: usize,
        loops: usize,
        top: bool,
    ) -> Result<Vec<Node>, Diagnostic> {
        if depth > MAX_DEPTH {
            return Err(fail(
                "E0502",
                "GPU control nesting budget exhausted",
                self.p.span(),
            ));
        }
        let mut scope = Scope {
            stack: Vec::new(),
            locals: locals.clone(),
        };
        let mut nodes = Vec::new();
        let mut declarations_open = top;
        loop {
            match self.p.peek() {
                None => return Err(fail("E0500", "unexpected end of GPU source", self.p.span())),
                Some(TokenKind::RBrace) => {
                    self.p.take_token()?;
                    break;
                }
                _ => {}
            }
            let (word, span) = self.p.atom()?;
            if scope.stack.len() >= self.limits.source.max_stack_items.min(4096) {
                return Err(fail(
                    "E0502",
                    "GPU instruction/stack budget exhausted",
                    span,
                ));
            }
            if word != "workgroup" {
                declarations_open = false;
            }
            if let Some(value) = gpu::literal(&word, span)? {
                if matches!(value, Scalar::F32(_)) {
                    return Err(fail(
                        "E0503",
                        "f32 is not admitted in the structured workgroup profile",
                        span,
                    ));
                }
                self.value(&mut scope, &mut nodes, ValueKind::Constant(value), span)?;
                continue;
            }
            if let Some((index, parameter)) = self
                .parameters
                .iter()
                .enumerate()
                .find(|(_, v)| v.name == word)
            {
                match parameter.kind {
                    ParameterKind::Storage { .. } => scope.stack.push(Item::Binding(index)),
                    ParameterKind::Scalar(_) => {
                        self.value(&mut scope, &mut nodes, ValueKind::Parameter(index), span)?;
                    }
                }
                continue;
            }
            if let Some(index) = self.arrays.iter().position(|a| a.name == word) {
                scope.stack.push(Item::Array(index));
                continue;
            }
            if let Some(item) = scope.locals.get(&word) {
                scope.stack.push(*item);
                continue;
            }
            match word.as_str() {
                "workgroup" => {
                    if !declarations_open || !nodes.is_empty() || !scope.stack.is_empty() {
                        return Err(fail(
                            "E0501",
                            "workgroup declarations must precede every other body word",
                            span,
                        ));
                    }
                    let (name, name_span) = self.p.atom()?;
                    let (ty, ty_span) = self.p.atom()?;
                    let element = match ty.as_str() {
                        "u32" => GpuType::U32,
                        "i32" => GpuType::I32,
                        "f32" | "bool" => {
                            return Err(fail(
                                "E0503",
                                "workgroup memory holds only u32 or i32 elements in this profile",
                                ty_span,
                            ));
                        }
                        _ => {
                            return Err(fail(
                                "E0503",
                                format!("unsupported GPU type {ty}"),
                                ty_span,
                            ));
                        }
                    };
                    if !valid_identifier(&name)
                        || self.parameters.iter().any(|p| p.name == name)
                        || self.arrays.iter().any(|a| a.name == name)
                        || scope.locals.contains_key(&name)
                    {
                        return Err(fail(
                            "E0501",
                            "invalid/duplicate workgroup array name",
                            name_span,
                        ));
                    }
                    if self.arrays.len() >= MAX_ARRAYS {
                        return Err(fail("E0502", "workgroup array budget exhausted", span));
                    }
                    self.arrays.push(WorkgroupArray {
                        name,
                        element,
                        span,
                    });
                }
                "let" => {
                    let (name, name_span) = self.p.atom()?;
                    let item = scope
                        .stack
                        .pop()
                        .ok_or_else(|| fail("E0501", "GPU let stack underflow", name_span))?;
                    if !valid_identifier(&name)
                        || scope.locals.contains_key(&name)
                        || self.parameters.iter().any(|p| p.name == name)
                        || self.arrays.iter().any(|a| a.name == name)
                        || scope.locals.len() >= self.limits.source.max_locals
                    {
                        return Err(fail("E0501", "invalid/duplicate GPU local", name_span));
                    }
                    scope.locals.insert(name, item);
                }
                "dup" => {
                    let item = *scope
                        .stack
                        .last()
                        .ok_or_else(|| fail("E0501", "GPU dup stack underflow", span))?;
                    scope.stack.push(item);
                }
                "swap" => {
                    let n = scope.stack.len();
                    if n < 2 {
                        return Err(fail("E0501", "GPU swap stack underflow", span));
                    }
                    scope.stack.swap(n - 1, n - 2);
                }
                "drop" => {
                    scope
                        .stack
                        .pop()
                        .ok_or_else(|| fail("E0501", "GPU drop stack underflow", span))?;
                }
                "gpu.index" => self.value(&mut scope, &mut nodes, ValueKind::GlobalIndex, span)?,
                "gpu.local.index" => {
                    self.value(&mut scope, &mut nodes, ValueKind::LocalIndex, span)?;
                }
                "gpu.workgroup.id" => {
                    self.value(&mut scope, &mut nodes, ValueKind::WorkgroupId, span)?;
                }
                "gpu.workgroup.size" => {
                    self.value(&mut scope, &mut nodes, ValueKind::WorkgroupSize, span)?;
                }
                "gpu.active" => self.value(&mut scope, &mut nodes, ValueKind::Active, span)?,
                "gpu.repeat.index" => {
                    if loops == 0 {
                        return Err(fail(
                            "E0501",
                            "gpu.repeat.index is only defined inside a repeat block",
                            span,
                        ));
                    }
                    self.value(&mut scope, &mut nodes, ValueKind::RepeatIndex, span)?;
                }
                "gpu.load" => {
                    let index = Self::pop_value(&mut scope, span)?;
                    let binding = Self::pop_binding(&mut scope, span)?;
                    self.gid_index(index, span)?;
                    self.value(&mut scope, &mut nodes, ValueKind::Load { binding }, span)?;
                }
                "gpu.store" => {
                    let value = Self::pop_value(&mut scope, span)?;
                    let index = Self::pop_value(&mut scope, span)?;
                    let binding = Self::pop_binding(&mut scope, span)?;
                    self.gid_index(index, span)?;
                    self.count(span)?;
                    nodes.push(Node::Store {
                        binding,
                        value,
                        span,
                    });
                }
                "gpu.workgroup.load" => {
                    let index = Self::pop_value(&mut scope, span)?;
                    let array = Self::pop_array(&mut scope, span)?;
                    self.value(
                        &mut scope,
                        &mut nodes,
                        ValueKind::WorkgroupLoad { array, index },
                        span,
                    )?;
                }
                "gpu.workgroup.store" => {
                    let value = Self::pop_value(&mut scope, span)?;
                    let index = Self::pop_value(&mut scope, span)?;
                    let array = Self::pop_array(&mut scope, span)?;
                    self.count(span)?;
                    nodes.push(Node::WorkgroupStore {
                        array,
                        index,
                        value,
                        span,
                    });
                }
                "gpu.workgroup.barrier" => {
                    self.count(span)?;
                    nodes.push(Node::Barrier { span });
                }
                "select" => {
                    let condition = Self::pop_value(&mut scope, span)?;
                    let selected = Self::pop_value(&mut scope, span)?;
                    let otherwise = Self::pop_value(&mut scope, span)?;
                    self.value(
                        &mut scope,
                        &mut nodes,
                        ValueKind::Select {
                            otherwise,
                            selected,
                            condition,
                        },
                        span,
                    )?;
                }
                "gpu.add.wrap" | "gpu.sub.wrap" | "gpu.mul.wrap" | "gpu.shl.mod"
                | "gpu.shr.mod" | "==" | "!=" | "<" | "<=" | ">" | ">=" | "and" | "or" => {
                    let right = Self::pop_value(&mut scope, span)?;
                    let left = Self::pop_value(&mut scope, span)?;
                    let op = match word.as_str() {
                        "gpu.add.wrap" => SBinary::WrapAdd,
                        "gpu.sub.wrap" => SBinary::WrapSub,
                        "gpu.mul.wrap" => SBinary::WrapMul,
                        "gpu.shl.mod" => SBinary::ShlMod,
                        "gpu.shr.mod" => SBinary::ShrMod,
                        "==" => SBinary::Eq,
                        "!=" => SBinary::Ne,
                        "<" => SBinary::Lt,
                        "<=" => SBinary::Le,
                        ">" => SBinary::Gt,
                        ">=" => SBinary::Ge,
                        "and" => SBinary::And,
                        _ => SBinary::Or,
                    };
                    self.value(
                        &mut scope,
                        &mut nodes,
                        ValueKind::Binary { op, left, right },
                        span,
                    )?;
                }
                "+" | "-" | "*" => {
                    return Err(fail(
                        "E0503",
                        "checked integer arithmetic needs a fault lowering; use explicit gpu.*.wrap",
                        span,
                    ));
                }
                "if" => {
                    let condition = Self::pop_value(&mut scope, span)?;
                    self.count(span)?;
                    self.open_block("if")?;
                    let then = self.block(&scope.locals, depth + 1, loops, false)?;
                    let otherwise = if matches!(self.p.peek(), Some(TokenKind::Atom(w)) if w == "else")
                    {
                        self.p.atom()?;
                        self.open_block("else")?;
                        self.block(&scope.locals, depth + 1, loops, false)?
                    } else {
                        Vec::new()
                    };
                    nodes.push(Node::If {
                        condition,
                        then,
                        otherwise,
                        span,
                    });
                }
                "repeat" => {
                    let (count_word, count_span) = self.p.atom()?;
                    let count = match gpu::literal(&count_word, count_span)? {
                        Some(Scalar::U32(n)) if (1..=MAX_REPEAT).contains(&n) => n,
                        Some(Scalar::U32(_)) => {
                            return Err(fail(
                                "E0502",
                                format!("repeat trip count must be 1..{MAX_REPEAT}"),
                                count_span,
                            ));
                        }
                        _ => {
                            return Err(fail(
                                "E0503",
                                "repeat requires a literal u32 trip count (bounded loops only)",
                                count_span,
                            ));
                        }
                    };
                    self.count(span)?;
                    self.open_block("repeat")?;
                    let body = self.block(&scope.locals, depth + 1, loops + 1, false)?;
                    nodes.push(Node::Repeat { count, body, span });
                }
                "else" => {
                    return Err(fail("E0500", "else without a matching if block", span));
                }
                "while" | "loop" | "break" | "continue" | "return" | "discard" => {
                    return Err(fail(
                        "E0503",
                        format!(
                            "unsupported GPU word/call/collective: {word} (only literal-bounded repeat and structured if exist; there is no early exit)"
                        ),
                        span,
                    ));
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
        if !scope.stack.is_empty() {
            return Err(fail(
                "E0501",
                "a GPU block must leave its stack empty",
                self.p.span(),
            ));
        }
        Ok(nodes)
    }
}

/// Parse and verify one structured kernel.
pub fn compile(
    source: &str,
    limits: &GpuLimits,
    schedule: &Schedule,
) -> Result<CheckedStructured, Diagnostic> {
    let mut p = gpu::Parser::new(source, limits)?;
    let (name, parameters, secret) = p.header_roles()?;
    let mut builder = Builder {
        p,
        parameters,
        arrays: Vec::new(),
        kinds: Vec::new(),
        nodes: 0,
        limits,
    };
    let body = builder.block(&BTreeMap::new(), 0, 0, true)?;
    if !builder.p.finished() {
        return Err(fail(
            "E0501",
            "GPU baseline requires one kernel and an empty final stack",
            builder.p.span(),
        ));
    }
    let ir = StructuredIr {
        name,
        parameters: builder.parameters,
        secret,
        arrays: builder.arrays,
        body,
        source_bytes: source.len(),
    };
    let mut checked = verify_with(ir, limits, schedule, Some(source))?;
    checked.source_fingerprint = gpu::fingerprint(source.as_bytes(), gpu::initial_hash());
    checked.source_identity = source.as_bytes().into();
    Ok(checked)
}

// ---------------------------------------------------------------------------------------------
// Verification: types, scopes, uniformity with provenance, secrets, workgroup memory
// ---------------------------------------------------------------------------------------------

/// Where a non-uniform or secret value comes from, plus the operations it flowed through.
#[derive(Clone, Debug)]
struct Why {
    origin: String,
    span: Span,
    hops: Vec<(&'static str, Span)>,
    skipped: usize,
}
impl Why {
    fn new(origin: impl Into<String>, span: Span) -> Self {
        Self {
            origin: origin.into(),
            span,
            hops: Vec::new(),
            skipped: 0,
        }
    }
    fn through(&self, word: &'static str, span: Span) -> Self {
        let mut next = self.clone();
        if next.hops.len() < 4 {
            next.hops.push((word, span));
        } else {
            next.skipped += 1;
        }
        next
    }
}
#[derive(Clone, Debug)]
struct Fact {
    level: Level,
    /// Present exactly when `level` is not launch-uniform.
    why: Option<Why>,
    /// Present exactly when the value derives from a `secret` parameter or array.
    secret: Option<Why>,
}
struct Locator<'a> {
    source: Option<&'a str>,
}
impl Locator<'_> {
    fn at(&self, span: Span) -> String {
        match self.source {
            Some(text) if span.start <= text.len() && text.is_char_boundary(span.start) => {
                let prefix = &text[..span.start];
                let line = prefix.bytes().filter(|b| *b == b'\n').count() + 1;
                let column = prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1;
                format!("{line}:{column}")
            }
            _ => format!("bytes {}..{}", span.start, span.end),
        }
    }
    fn why(&self, why: &Why) -> String {
        let mut text = format!("`{}` at {}", why.origin, self.at(why.span));
        for (word, span) in &why.hops {
            text.push_str(&format!(", through `{word}` at {}", self.at(*span)));
        }
        if why.skipped > 0 {
            text.push_str(&format!(", through {} more operations", why.skipped));
        }
        text
    }
}
/// Control context: the outermost enclosing `if` whose condition varies per invocation.
#[derive(Clone)]
struct Control {
    varying: Option<(Span, Why)>,
}
struct Analysis<'a> {
    ir: &'a StructuredIr,
    schedule: &'a Schedule,
    loc: Locator<'a>,
    types: Vec<Option<GpuType>>,
    facts: Vec<Fact>,
    kinds: Vec<ValueKind>,
    visible: Vec<bool>,
    array_secret: Vec<Option<Why>>,
    array_secret_next: Vec<Option<Why>>,
    barriers_static: usize,
}

fn is_integer(ty: GpuType) -> bool {
    matches!(ty, GpuType::I32 | GpuType::U32)
}
fn join(levels: [&Fact; 3], count: usize) -> (Level, Option<Why>, Option<Why>) {
    let mut level = Level::Launch;
    let mut why = None;
    let mut secret = None;
    for fact in &levels[..count] {
        if fact.level > level {
            level = fact.level;
            why = fact.why.clone();
        }
        if secret.is_none() {
            secret = fact.secret.clone();
        }
    }
    (level, why, secret)
}

impl Analysis<'_> {
    fn operand(&self, id: usize, span: Span) -> Result<(GpuType, Fact), Diagnostic> {
        if id < self.types.len()
            && self.visible[id]
            && let Some(ty) = self.types[id]
        {
            return Ok((ty, self.facts[id].clone()));
        }
        Err(fail(
            "E0501",
            format!("undefined/out-of-scope GPU SSA operand {id}"),
            span,
        ))
    }
    fn array(&self, array: usize, span: Span) -> Result<GpuType, Diagnostic> {
        self.ir
            .arrays
            .get(array)
            .map(|a| a.element)
            .ok_or_else(|| fail("E0501", "workgroup array operand mismatch", span))
    }
    fn binding(&self, binding: usize, span: Span) -> Result<(GpuType, Access, bool), Diagnostic> {
        match self.ir.parameters.get(binding).map(|p| &p.kind) {
            Some(ParameterKind::Storage { element, access }) => {
                Ok((*element, *access, self.ir.secret[binding]))
            }
            _ => Err(fail("E0501", "GPU storage binding operand mismatch", span)),
        }
    }
    fn block(&mut self, nodes: &[Node], control: &Control) -> Result<(), Diagnostic> {
        let start = self.types.len();
        for node in nodes {
            self.node(node, control)?;
        }
        for flag in &mut self.visible[start..] {
            *flag = false;
        }
        Ok(())
    }
    fn node(&mut self, node: &Node, control: &Control) -> Result<(), Diagnostic> {
        match node {
            Node::Value { id, kind, span } => {
                if *id != self.types.len() {
                    return Err(fail(
                        "E0501",
                        "GPU SSA ids must be dense and in program order",
                        *span,
                    ));
                }
                let (ty, fact) = self.value(kind, *span)?;
                self.kinds.push(kind.clone());
                self.types.push(Some(ty));
                self.facts.push(fact);
                self.visible.push(true);
            }
            Node::Store {
                binding,
                value,
                span,
            } => {
                let (element, access, _) = self.binding(*binding, *span)?;
                let (ty, _) = self.operand(*value, *span)?;
                if access != Access::InOut || ty != element {
                    return Err(fail(
                        "E0501",
                        "GPU store requires matching initialized inout storage",
                        *span,
                    ));
                }
            }
            Node::WorkgroupStore {
                array,
                index,
                value,
                span,
            } => {
                let element = self.array(*array, *span)?;
                let (index_ty, index_fact) = self.operand(*index, *span)?;
                let (ty, fact) = self.operand(*value, *span)?;
                if index_ty != GpuType::U32 || ty != element {
                    return Err(fail(
                        "E0501",
                        "workgroup store requires a u32 index and an element-typed value",
                        *span,
                    ));
                }
                self.secret_index(&index_fact, *span, "store to")?;
                if let Some(why) = fact.secret {
                    self.array_secret_next[*array].get_or_insert(why);
                }
            }
            Node::Barrier { span } => {
                self.barriers_static += 1;
                if let Some((if_span, why)) = &control.varying {
                    return Err(fail(
                        "E0521",
                        format!(
                            "workgroup barrier is under non-uniform control flow (K014): the `if` at {} branches on a value that varies per invocation, derived from {}; every invocation of the workgroup must reach the barrier",
                            self.loc.at(*if_span),
                            self.loc.why(why)
                        ),
                        *span,
                    ));
                }
            }
            Node::If {
                condition,
                then,
                otherwise,
                span,
            } => {
                let (ty, fact) = self.operand(*condition, *span)?;
                if ty != GpuType::Bool {
                    return Err(fail("E0501", "GPU if requires a bool condition", *span));
                }
                if let Some(why) = &fact.secret {
                    return Err(fail(
                        "E0524",
                        format!(
                            "secret-dependent control flow: the `if` condition derives from secret {}; secret-role kernels may not branch on secrets (source-shape lint, no constant-time claim)",
                            self.loc.why(why)
                        ),
                        *span,
                    ));
                }
                let mut inner = control.clone();
                if inner.varying.is_none() && fact.level == Level::Invocation {
                    inner.varying =
                        Some((*span, fact.why.clone().expect("varying value has a source")));
                }
                self.block(then, &inner)?;
                self.block(otherwise, &inner)?;
            }
            Node::Repeat { count, body, span } => {
                if !(1..=MAX_REPEAT).contains(count) {
                    return Err(fail(
                        "E0502",
                        format!("repeat trip count must be 1..{MAX_REPEAT}"),
                        *span,
                    ));
                }
                self.block(body, control)?;
            }
        }
        Ok(())
    }
    fn secret_index(&self, fact: &Fact, span: Span, what: &str) -> Result<(), Diagnostic> {
        if let Some(why) = &fact.secret {
            return Err(fail(
                "E0524",
                format!(
                    "secret-indexed memory access: the index of the {what} workgroup memory derives from secret {}; secret-role kernels may not index memory by secrets (source-shape lint, no constant-time claim)",
                    self.loc.why(why)
                ),
                span,
            ));
        }
        Ok(())
    }
    fn value(&mut self, kind: &ValueKind, span: Span) -> Result<(GpuType, Fact), Diagnostic> {
        let launch = |ty| {
            (
                ty,
                Fact {
                    level: Level::Launch,
                    why: None,
                    secret: None,
                },
            )
        };
        let varying = |ty, word: &str| {
            (
                ty,
                Fact {
                    level: Level::Invocation,
                    why: Some(Why::new(word, span)),
                    secret: None,
                },
            )
        };
        Ok(match kind {
            ValueKind::Constant(v) if !matches!(v, Scalar::F32(_)) => launch(v.ty()),
            ValueKind::Constant(_) => {
                return Err(fail(
                    "E0503",
                    "f32 is not admitted in the structured workgroup profile",
                    span,
                ));
            }
            ValueKind::Parameter(p) => match self.ir.parameters.get(*p).map(|p| &p.kind) {
                Some(ParameterKind::Scalar(t)) => {
                    let (ty, mut fact) = launch(*t);
                    if self.ir.secret[*p] {
                        fact.secret = Some(Why::new(
                            format!("parameter {}", self.ir.parameters[*p].name),
                            span,
                        ));
                    }
                    (ty, fact)
                }
                _ => {
                    return Err(fail("E0501", "GPU scalar parameter operand mismatch", span));
                }
            },
            ValueKind::GlobalIndex => varying(GpuType::U32, "gpu.index"),
            ValueKind::LocalIndex => varying(GpuType::U32, "gpu.local.index"),
            ValueKind::Active => varying(GpuType::Bool, "gpu.active"),
            ValueKind::WorkgroupId => (
                GpuType::U32,
                Fact {
                    level: Level::Workgroup,
                    why: Some(Why::new("gpu.workgroup.id", span)),
                    secret: None,
                },
            ),
            ValueKind::WorkgroupSize | ValueKind::RepeatIndex => launch(GpuType::U32),
            ValueKind::Load { binding } => {
                let (element, _, secret) = self.binding(*binding, span)?;
                let (ty, mut fact) = varying(element, "gpu.load");
                if secret {
                    fact.secret = Some(Why::new(
                        format!("binding {}", self.ir.parameters[*binding].name),
                        span,
                    ));
                }
                (ty, fact)
            }
            ValueKind::WorkgroupLoad { array, index } => {
                let element = self.array(*array, span)?;
                let (index_ty, index_fact) = self.operand(*index, span)?;
                if index_ty != GpuType::U32 {
                    return Err(fail("E0501", "workgroup load requires a u32 index", span));
                }
                self.secret_index(&index_fact, span, "load from")?;
                let (ty, mut fact) = varying(element, "gpu.workgroup.load");
                if let Some(why) = self.array_secret[*array].clone() {
                    fact.secret = Some(why);
                }
                (ty, fact)
            }
            ValueKind::Binary { op, left, right } => {
                let (a, fa) = self.operand(*left, span)?;
                let (b, fb) = self.operand(*right, span)?;
                let result = match op {
                    SBinary::WrapAdd | SBinary::WrapSub | SBinary::WrapMul
                        if a == b && is_integer(a) =>
                    {
                        a
                    }
                    SBinary::ShlMod | SBinary::ShrMod if a == GpuType::U32 && b == GpuType::U32 => {
                        GpuType::U32
                    }
                    SBinary::Eq | SBinary::Ne if a == b => GpuType::Bool,
                    SBinary::Lt | SBinary::Le | SBinary::Gt | SBinary::Ge
                        if a == b && is_integer(a) =>
                    {
                        GpuType::Bool
                    }
                    SBinary::And | SBinary::Or if a == GpuType::Bool && b == GpuType::Bool => {
                        GpuType::Bool
                    }
                    _ => {
                        return Err(fail(
                            "E0501",
                            "unsupported GPU operation/type combination",
                            span,
                        ));
                    }
                };
                let (level, why, secret) = join([&fa, &fb, &fb], 2);
                (
                    result,
                    Fact {
                        level,
                        why: why.map(|w| w.through(op.word(), span)),
                        secret: secret.map(|w| w.through(op.word(), span)),
                    },
                )
            }
            ValueKind::Select {
                otherwise,
                selected,
                condition,
            } => {
                let (c, fc) = self.operand(*condition, span)?;
                let (s, fs) = self.operand(*selected, span)?;
                let (o, fo) = self.operand(*otherwise, span)?;
                if c != GpuType::Bool || s != o {
                    return Err(fail("E0501", "GPU select type mismatch", span));
                }
                let (level, why, secret) = join([&fc, &fs, &fo], 3);
                (
                    s,
                    Fact {
                        level,
                        why: why.map(|w| w.through("select", span)),
                        secret: secret.map(|w| w.through("select", span)),
                    },
                )
            }
        })
    }
}

// --- workgroup-memory discipline -------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ArrayState {
    /// Every slot is written: an unconditional own-slot store has executed on this path.
    init: bool,
    /// A store may have happened since the last barrier.
    dirty: bool,
    /// A slot another invocation owns may have been read since the last barrier.
    foreign_read: bool,
}
fn merge(a: &[ArrayState], b: &[ArrayState]) -> Vec<ArrayState> {
    a.iter()
        .zip(b)
        .map(|(x, y)| ArrayState {
            init: x.init && y.init,
            dirty: x.dirty || y.dirty,
            foreign_read: x.foreign_read || y.foreign_read,
        })
        .collect()
}

impl Analysis<'_> {
    fn name(&self, array: usize) -> &str {
        &self.ir.arrays[array].name
    }
    /// Abstract execution of the unrolled program in program order. A store is only legal at the
    /// invocation's own slot; a read of any other slot needs a barrier after the last store, and
    /// a store needs a barrier after the last read of another slot. Branches that may run
    /// concurrently (varying condition) must not conflict with one another.
    fn discipline(
        &self,
        nodes: &[Node],
        state: &mut Vec<ArrayState>,
        under_if: bool,
    ) -> Result<(), Diagnostic> {
        for node in nodes {
            match node {
                Node::Value {
                    kind: ValueKind::WorkgroupLoad { array, index },
                    span,
                    ..
                } => {
                    let s = &mut state[*array];
                    if !s.init {
                        return Err(fail(
                            "E0522",
                            format!(
                                "read of workgroup array `{}` before every slot is written: an unconditional store of gpu.local.index must precede it (workgroup memory is uninitialized on native targets)",
                                self.name(*array)
                            ),
                            *span,
                        ));
                    }
                    if self.kinds[*index] != ValueKind::LocalIndex {
                        if s.dirty {
                            return Err(fail(
                                "E0522",
                                format!(
                                    "read-after-write race on workgroup array `{}`: this read may touch a slot another invocation wrote since the last barrier; add gpu.workgroup.barrier after the store",
                                    self.name(*array)
                                ),
                                *span,
                            ));
                        }
                        s.foreign_read = true;
                    }
                }
                Node::WorkgroupStore {
                    array, index, span, ..
                } => {
                    if self.kinds[*index] != ValueKind::LocalIndex {
                        return Err(fail(
                            "E0522",
                            format!(
                                "workgroup store to `{}` must use gpu.local.index as its index (each invocation owns one slot; no other store is provably race free)",
                                self.name(*array)
                            ),
                            *span,
                        ));
                    }
                    let s = &mut state[*array];
                    if s.foreign_read {
                        return Err(fail(
                            "E0522",
                            format!(
                                "write-after-read race on workgroup array `{}`: another invocation may still be reading this slot; add gpu.workgroup.barrier between the read and this store",
                                self.name(*array)
                            ),
                            *span,
                        ));
                    }
                    s.dirty = true;
                    if !under_if {
                        s.init = true;
                    }
                }
                Node::Barrier { .. } => {
                    for s in state.iter_mut() {
                        s.dirty = false;
                        s.foreign_read = false;
                    }
                }
                Node::If {
                    condition,
                    then,
                    otherwise,
                    span,
                } => {
                    let entry = state.clone();
                    let mut a = entry.clone();
                    self.discipline(then, &mut a, true)?;
                    let mut b = entry;
                    self.discipline(otherwise, &mut b, true)?;
                    if self.facts[*condition].level == Level::Invocation {
                        for (array, (x, y)) in a.iter().zip(&b).enumerate() {
                            if (x.dirty && y.foreign_read) || (y.dirty && x.foreign_read) {
                                return Err(fail(
                                    "E0522",
                                    format!(
                                        "branches of this `if` may run concurrently and conflict on workgroup array `{}`: one stores a slot the other reads (a barrier cannot separate them)",
                                        self.name(array)
                                    ),
                                    *span,
                                ));
                            }
                        }
                    }
                    *state = merge(&a, &b);
                }
                Node::Repeat { count, body, .. } => {
                    for _ in 0..*count {
                        self.discipline(body, state, under_if)?;
                    }
                }
                Node::Value { .. } | Node::Store { .. } => {}
            }
        }
        Ok(())
    }
}

/// Unrolled node count (checked) and barrier count of one invocation.
fn unrolled(nodes: &[Node], depth: usize) -> Option<(u64, u64)> {
    if depth > MAX_DEPTH + 1 {
        return None;
    }
    let (mut count, mut barriers) = (0u64, 0u64);
    for node in nodes {
        match node {
            Node::Value { .. } | Node::Store { .. } | Node::WorkgroupStore { .. } => count += 1,
            Node::Barrier { .. } => {
                count += 1;
                barriers += 1;
            }
            Node::If {
                then, otherwise, ..
            } => {
                let (a, ab) = unrolled(then, depth + 1)?;
                let (b, bb) = unrolled(otherwise, depth + 1)?;
                count = count.checked_add(1)?.checked_add(a)?.checked_add(b)?;
                barriers = barriers.checked_add(ab)?.checked_add(bb)?;
            }
            Node::Repeat { count: n, body, .. } => {
                let (a, ab) = unrolled(body, depth + 1)?;
                count = count
                    .checked_add(a.checked_mul(u64::from(*n))?)?
                    .checked_add(1)?;
                barriers = barriers.checked_add(ab.checked_mul(u64::from(*n))?)?;
            }
        }
    }
    Some((count, barriers))
}

pub fn verify(
    ir: StructuredIr,
    limits: &GpuLimits,
    schedule: &Schedule,
) -> Result<CheckedStructured, Diagnostic> {
    verify_with(ir, limits, schedule, None)
}

fn verify_with(
    ir: StructuredIr,
    limits: &GpuLimits,
    schedule: &Schedule,
    source: Option<&str>,
) -> Result<CheckedStructured, Diagnostic> {
    if limits.numeric_mode != gpu::NumericMode::PortableFinite {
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
    if ir.source_bytes > limits.source.max_source_bytes || ir.parameters.len() > 32 {
        return Err(fail("E0502", "GPU IR budget exhausted", Span::default()));
    }
    if ir.secret.len() != ir.parameters.len() {
        return Err(fail("E0501", "secret role table mismatch", Span::default()));
    }
    if !valid_identifier(&ir.name) || ir.name.len() > 64 {
        return Err(fail("E0501", "invalid GPU kernel name", Span::default()));
    }
    let mut names = BTreeSet::new();
    let (mut storage, mut scalars, mut writable) = (0, 0, 0);
    for p in &ir.parameters {
        if !valid_identifier(&p.name)
            || p.name.len() > 64
            || !names.insert(p.name.as_str())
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
            ParameterKind::Scalar(GpuType::F32)
            | ParameterKind::Storage {
                element: GpuType::F32,
                ..
            } => {
                return Err(fail(
                    "E0503",
                    "f32 is not admitted in the structured workgroup profile",
                    p.span,
                ));
            }
            ParameterKind::Scalar(GpuType::I32 | GpuType::U32 | GpuType::Bool) => {
                scalars += 1;
            }
            ParameterKind::Storage {
                element: GpuType::I32 | GpuType::U32,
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
    if ir.arrays.len() > MAX_ARRAYS {
        return Err(fail(
            "E0502",
            "workgroup array budget exhausted",
            Span::default(),
        ));
    }
    let mut array_names = BTreeSet::new();
    for array in &ir.arrays {
        if !valid_identifier(&array.name)
            || names.contains(array.name.as_str())
            || !array_names.insert(array.name.as_str())
            || !matches!(array.element, GpuType::I32 | GpuType::U32)
        {
            return Err(fail(
                "E0501",
                "invalid/duplicate workgroup array",
                array.span,
            ));
        }
    }
    let bytes = ir.arrays.len() as u32 * 4 * schedule.workgroup_size;
    if bytes > MAX_WORKGROUP_BYTES {
        return Err(fail(
            "E0502",
            "workgroup memory exceeds the 16384-byte portable limit",
            Span::default(),
        ));
    }
    let Some((unrolled_nodes, barriers_unrolled)) = unrolled(&ir.body, 0) else {
        return Err(fail(
            "E0502",
            "GPU control nesting or unrolled size budget exhausted",
            Span::default(),
        ));
    };
    if unrolled_nodes > limits.max_instructions.min(4096) as u64 {
        return Err(fail(
            "E0502",
            format!(
                "GPU unrolled instruction budget exhausted ({unrolled_nodes} instructions after bounded loops are unrolled)"
            ),
            Span::default(),
        ));
    }
    let mut array_secret: Vec<Option<Why>> = vec![None; ir.arrays.len()];
    let mut analysis;
    // Secret taint through workgroup memory is a monotone fixpoint over the arrays.
    let mut rounds = 0;
    loop {
        analysis = Analysis {
            ir: &ir,
            schedule,
            loc: Locator { source },
            types: Vec::new(),
            facts: Vec::new(),
            kinds: Vec::new(),
            visible: Vec::new(),
            array_secret: array_secret.clone(),
            array_secret_next: array_secret.clone(),
            barriers_static: 0,
        };
        analysis.block(&ir.body, &Control { varying: None })?;
        let stable = analysis
            .array_secret_next
            .iter()
            .zip(&array_secret)
            .all(|(next, current)| next.is_some() == current.is_some());
        if stable {
            break;
        }
        array_secret = analysis.array_secret_next.clone();
        rounds += 1;
        if rounds > ir.arrays.len() + 1 {
            break;
        }
    }
    let mut state = vec![ArrayState::default(); ir.arrays.len()];
    analysis.discipline(&ir.body, &mut state, false)?;
    if !contains_global_store(&ir.body) {
        return Err(fail(
            "E0501",
            "structured kernel requires a gpu.store",
            Span::default(),
        ));
    }
    let _ = analysis.schedule;
    let levels = analysis.facts.iter().map(|f| f.level).collect();
    let types = analysis.types.clone();
    let barriers_static = analysis.barriers_static;
    let source_identity: std::sync::Arc<[u8]> = format!("{ir:?}").into_bytes().into();
    let source_fingerprint = gpu::fingerprint(&source_identity, gpu::initial_hash());
    Ok(CheckedStructured {
        ir,
        types,
        levels,
        schedule: *schedule,
        limits: limits.clone(),
        unrolled_nodes,
        barriers_static,
        barriers_unrolled,
        source_fingerprint,
        source_identity,
    })
}
fn contains_global_store(nodes: &[Node]) -> bool {
    nodes.iter().any(|node| match node {
        Node::Store { .. } => true,
        Node::If {
            then, otherwise, ..
        } => contains_global_store(then) || contains_global_store(otherwise),
        Node::Repeat { body, .. } => contains_global_store(body),
        _ => false,
    })
}

// ---------------------------------------------------------------------------------------------
// Dispatch planning
// ---------------------------------------------------------------------------------------------

/// Bounded host-descriptor planner with the elementwise rules: every binding covers the logical
/// length, is initialized, is disjoint, and the launch is one-dimensional.
pub fn plan_dispatch(
    kernel: &CheckedStructured,
    length: u32,
    bindings: &[BindingDescriptor],
    limits: &LaunchLimits,
) -> Result<Option<gpu::DispatchPlan>, Diagnostic> {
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
    for b in bindings {
        let (bytes, end) = gpu::checked_binding_extent(b)?;
        if !identities.insert(b.identity)
            || !b.initialized
            || b.element_count < u64::from(length)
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
    let groups = gpu::checked_dispatch_groups(
        length,
        kernel.schedule.workgroup_size,
        limits.max_workgroups_per_dimension,
    )?;
    if total > limits.max_total_bytes {
        return Err(fail(
            "E0504",
            "GPU dispatch dimension/invocation/byte budget exhausted",
            Span::default(),
        ));
    }
    Ok(Some(gpu::DispatchPlan {
        workgroups: groups,
        logical_length: length,
        total_bytes: total,
    }))
}

// ---------------------------------------------------------------------------------------------
// CPU reference: lock-step workgroups with dynamic race, uninitialized-read and divergence checks
// ---------------------------------------------------------------------------------------------

fn bits(value: Scalar) -> u32 {
    match value {
        Scalar::F32(v) => v.to_bits(),
        Scalar::I32(v) => v as u32,
        Scalar::U32(v) => v,
        Scalar::Bool(v) => u32::from(v),
    }
}
fn scalar(ty: GpuType, bits: u32) -> Scalar {
    match ty {
        GpuType::F32 => Scalar::F32(f32::from_bits(bits)),
        GpuType::I32 => Scalar::I32(bits as i32),
        GpuType::U32 => Scalar::U32(bits),
        GpuType::Bool => Scalar::Bool(bits != 0),
        _ => unreachable!("verified GPU type"),
    }
}
struct Slots {
    value: Vec<Option<u32>>,
    writer: Vec<Option<u32>>,
    readers: Vec<Vec<u32>>,
}
struct Machine<'a> {
    kernel: &'a CheckedStructured,
    length: u32,
    parameters: &'a [Scalar],
    buffers: Vec<StorageData>,
    /// `values[id * wg + lane]` as raw bits.
    values: Vec<u32>,
    arrays: Vec<Slots>,
    wg: usize,
    workgroup: u32,
    repeats: Vec<u32>,
    fault: u32,
    storage_numbers: BTreeMap<usize, usize>,
    scalar_numbers: BTreeMap<usize, usize>,
}
impl Machine<'_> {
    fn gid(&self, lane: u32) -> u32 {
        self.workgroup
            .wrapping_mul(self.wg as u32)
            .wrapping_add(lane)
    }
    fn get(&self, id: usize, lane: u32) -> u32 {
        self.values[id * self.wg + lane as usize]
    }
    fn set(&mut self, id: usize, lane: u32, value: u32) {
        self.values[id * self.wg + lane as usize] = value;
    }
    fn race(
        &self,
        array: usize,
        slot: usize,
        a: u32,
        b: u32,
        what: &str,
        span: Span,
    ) -> Diagnostic {
        fail(
            "R007",
            format!(
                "workgroup memory data race ({what}) on `{}`[{slot}] between invocations {a} and {b} of workgroup {} within one barrier epoch",
                self.kernel.ir.arrays[array].name, self.workgroup
            ),
            span,
        )
    }
    fn exec(&mut self, nodes: &[Node], lanes: &[u32]) -> Result<(), Diagnostic> {
        let wg = self.wg;
        let schedule = self.kernel.schedule.workgroup_size;
        debug_assert_eq!(wg as u32, schedule);
        for node in nodes {
            match node {
                Node::Value { id, kind, span } => {
                    for &lane in lanes {
                        let gid = self.gid(lane);
                        let inside = gid < self.length;
                        let ty = self.kernel.types[*id].expect("verified value type");
                        let result = match kind {
                            ValueKind::Constant(v) => bits(*v),
                            ValueKind::Parameter(p) => {
                                bits(self.parameters[self.scalar_numbers[p]])
                            }
                            ValueKind::GlobalIndex => gid,
                            ValueKind::LocalIndex => lane,
                            ValueKind::WorkgroupId => self.workgroup,
                            ValueKind::WorkgroupSize => wg as u32,
                            ValueKind::Active => u32::from(inside),
                            ValueKind::RepeatIndex => *self.repeats.last().expect("verified loop"),
                            ValueKind::Load { binding } => {
                                if inside {
                                    bits(
                                        self.buffers[self.storage_numbers[binding]]
                                            .get(gid as usize),
                                    )
                                } else {
                                    0
                                }
                            }
                            ValueKind::WorkgroupLoad { array, index } => {
                                let at = self.get(*index, lane) as usize;
                                if at >= wg {
                                    if inside {
                                        self.fault = self.fault.min(gid);
                                    }
                                    0
                                } else {
                                    let slots = &mut self.arrays[*array];
                                    let Some(value) = slots.value[at] else {
                                        return Err(fail(
                                            "R006",
                                            format!(
                                                "read of uninitialized workgroup memory `{}`[{at}] by invocation {gid}",
                                                self.kernel.ir.arrays[*array].name
                                            ),
                                            *span,
                                        ));
                                    };
                                    if let Some(w) = slots.writer[at]
                                        && w != lane
                                    {
                                        return Err(self.race(
                                            *array,
                                            at,
                                            w,
                                            lane,
                                            "read after write",
                                            *span,
                                        ));
                                    }
                                    let slots = &mut self.arrays[*array];
                                    if !slots.readers[at].contains(&lane) {
                                        slots.readers[at].push(lane);
                                    }
                                    value
                                }
                            }
                            ValueKind::Binary { op, left, right } => {
                                let a = self.get(*left, lane);
                                let b = self.get(*right, lane);
                                let operand = self.kernel.types[*left].expect("operand type");
                                match op {
                                    SBinary::WrapAdd => a.wrapping_add(b),
                                    SBinary::WrapSub => a.wrapping_sub(b),
                                    SBinary::WrapMul => a.wrapping_mul(b),
                                    SBinary::ShlMod => a << (b & 31),
                                    SBinary::ShrMod => a >> (b & 31),
                                    SBinary::Eq => u32::from(a == b),
                                    SBinary::Ne => u32::from(a != b),
                                    SBinary::And => a & b,
                                    SBinary::Or => a | b,
                                    SBinary::Lt | SBinary::Le | SBinary::Gt | SBinary::Ge => {
                                        let ord = if operand == GpuType::I32 {
                                            (a as i32).cmp(&(b as i32))
                                        } else {
                                            a.cmp(&b)
                                        };
                                        u32::from(match op {
                                            SBinary::Lt => ord.is_lt(),
                                            SBinary::Le => ord.is_le(),
                                            SBinary::Gt => ord.is_gt(),
                                            _ => ord.is_ge(),
                                        })
                                    }
                                }
                            }
                            ValueKind::Select {
                                otherwise,
                                selected,
                                condition,
                            } => {
                                if self.get(*condition, lane) != 0 {
                                    self.get(*selected, lane)
                                } else {
                                    self.get(*otherwise, lane)
                                }
                            }
                        };
                        let _ = ty;
                        self.set(*id, lane, result);
                    }
                }
                Node::Store { binding, value, .. } => {
                    for &lane in lanes {
                        let gid = self.gid(lane);
                        if gid < self.length {
                            let n = self.storage_numbers[binding];
                            let ty = self.buffers[n].ty();
                            let v = scalar(ty, self.get(*value, lane));
                            self.buffers[n].set(gid as usize, v);
                        }
                    }
                }
                Node::WorkgroupStore {
                    array,
                    index,
                    value,
                    span,
                } => {
                    for &lane in lanes {
                        let at = self.get(*index, lane) as usize;
                        let v = self.get(*value, lane);
                        let slots = &mut self.arrays[*array];
                        if at >= wg {
                            return Err(fail(
                                "R006",
                                "workgroup store outside the array (verified stores use gpu.local.index)",
                                *span,
                            ));
                        }
                        if let Some(w) = slots.writer[at]
                            && w != lane
                        {
                            return Err(self.race(*array, at, w, lane, "write after write", *span));
                        }
                        let slots = &mut self.arrays[*array];
                        if let Some(&r) = slots.readers[at].iter().find(|r| **r != lane) {
                            return Err(self.race(*array, at, r, lane, "write after read", *span));
                        }
                        let slots = &mut self.arrays[*array];
                        slots.writer[at] = Some(lane);
                        slots.value[at] = Some(v);
                    }
                }
                Node::Barrier { span } => {
                    if lanes.len() != wg {
                        return Err(fail(
                            "R006",
                            format!(
                                "workgroup barrier reached by {} of {wg} invocations of workgroup {}",
                                lanes.len(),
                                self.workgroup
                            ),
                            *span,
                        ));
                    }
                    for slots in &mut self.arrays {
                        slots.writer.fill(None);
                        for readers in &mut slots.readers {
                            readers.clear();
                        }
                    }
                }
                Node::If {
                    condition,
                    then,
                    otherwise,
                    ..
                } => {
                    let (yes, no): (Vec<u32>, Vec<u32>) = lanes
                        .iter()
                        .copied()
                        .partition(|lane| self.get(*condition, *lane) != 0);
                    if !yes.is_empty() {
                        self.exec(then, &yes)?;
                    }
                    if !no.is_empty() {
                        self.exec(otherwise, &no)?;
                    }
                }
                Node::Repeat { count, body, .. } => {
                    for k in 0..*count {
                        self.repeats.push(k);
                        self.exec(body, lanes)?;
                        self.repeats.pop();
                    }
                }
            }
        }
        Ok(())
    }
}

/// CPU oracle for one dispatch, never a claim that emitted code executed. Workgroups run one
/// after another; inside a workgroup every instruction runs for all active invocations before
/// the next one starts, which is the lock-step schedule the race rules make the only observable
/// one. A workgroup-memory race, an uninitialized read or a barrier reached by a subset of the
/// workgroup is a typed error (R007/R006), so an analysis flaw cannot hide behind one schedule.
pub fn evaluate(
    kernel: &CheckedStructured,
    length: u32,
    parameters: &[Scalar],
    buffers: Vec<StorageData>,
) -> Result<Vec<StorageData>, Diagnostic> {
    kernel.pack_parameters(length, parameters)?;
    let storage = kernel.storage_parameters();
    if buffers.len() != storage.len() || length as usize > kernel.limits.max_reference_elements {
        return Err(fail(
            "E0502",
            "GPU reference buffer/element budget mismatch",
            Span::default(),
        ));
    }
    let wg = kernel.schedule.workgroup_size as usize;
    let groups = u64::from(length).div_ceil(wg as u64);
    let work = groups
        .checked_mul(wg as u64)
        .and_then(|lanes| lanes.checked_mul(kernel.unrolled_nodes.max(1)))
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
    for (buffer, (_, _, ty, _)) in buffers.iter().zip(&storage) {
        if buffer.ty() != *ty || buffer.len() < length as usize {
            return Err(fail(
                "R005",
                "GPU reference storage type/bounds mismatch",
                Span::default(),
            ));
        }
    }
    let storage_numbers: BTreeMap<usize, usize> = storage
        .iter()
        .enumerate()
        .map(|(i, (p, ..))| (*p, i))
        .collect();
    let scalar_numbers: BTreeMap<usize, usize> = kernel
        .scalar_parameters()
        .iter()
        .enumerate()
        .map(|(i, (p, ..))| (*p, i))
        .collect();
    let mut machine = Machine {
        kernel,
        length,
        parameters,
        buffers,
        values: vec![0; kernel.types.len() * wg],
        arrays: kernel
            .ir
            .arrays
            .iter()
            .map(|_| Slots {
                value: vec![None; wg],
                writer: vec![None; wg],
                readers: vec![Vec::new(); wg],
            })
            .collect(),
        wg,
        workgroup: 0,
        repeats: Vec::new(),
        fault: u32::MAX,
        storage_numbers,
        scalar_numbers,
    };
    let all: Vec<u32> = (0..wg as u32).collect();
    for group in 0..groups as u32 {
        machine.workgroup = group;
        for slots in &mut machine.arrays {
            slots.value.fill(None);
            slots.writer.fill(None);
            for readers in &mut slots.readers {
                readers.clear();
            }
        }
        machine.exec(&kernel.ir.body, &all)?;
    }
    if machine.fault != u32::MAX {
        return Err(fail(
            "R005",
            format!(
                "GPU reference workgroup-memory index out of bounds at invocation {}; every output invalid",
                machine.fault
            ),
            Span::default(),
        ));
    }
    Ok(machine.buffers)
}

// ---------------------------------------------------------------------------------------------
// WGSL emission
// ---------------------------------------------------------------------------------------------

fn wgsl_literal(value: Scalar) -> String {
    match value {
        Scalar::I32(v) => format!("bitcast<i32>(0x{:08x}u)", v as u32),
        Scalar::U32(v) => format!("{v}u"),
        Scalar::Bool(v) => v.to_string(),
        Scalar::F32(_) => unreachable!("verified profile excludes f32"),
    }
}
fn wgsl_zero(ty: GpuType) -> &'static str {
    if ty == GpuType::I32 { "0i" } else { "0u" }
}
fn entry_name(name: &str) -> String {
    format!(
        "khan_kernel_{}",
        name.bytes().map(|b| format!("{b:02x}")).collect::<String>()
    )
}
struct Wgsl<'a> {
    kernel: &'a CheckedStructured,
    out: String,
    line: usize,
    map: Vec<String>,
    names: Vec<String>,
    counter: usize,
    repeats: Vec<u32>,
    storage_numbers: BTreeMap<usize, usize>,
    scalar_numbers: BTreeMap<usize, usize>,
}
impl Wgsl<'_> {
    fn emit_line(
        &mut self,
        indent: usize,
        text: &str,
        span: Option<Span>,
    ) -> Result<(), Diagnostic> {
        if let Some(span) = span {
            self.map.push(format!(
                "{{\"generatedLine\":{},\"sourceStart\":{},\"sourceEnd\":{}}}",
                self.line, span.start, span.end
            ));
        }
        for _ in 0..indent {
            self.out.push_str("  ");
        }
        self.out.push_str(text);
        self.out.push('\n');
        self.line += 1 + text.bytes().filter(|b| *b == b'\n').count();
        if self.out.len() > self.kernel.limits.max_artifact_bytes {
            return Err(fail(
                "E0502",
                "WGSL artifact byte budget exhausted",
                span.unwrap_or_default(),
            ));
        }
        Ok(())
    }
    fn nodes(&mut self, nodes: &[Node], indent: usize) -> Result<(), Diagnostic> {
        for node in nodes {
            self.node(node, indent)?;
        }
        Ok(())
    }
    fn node(&mut self, node: &Node, indent: usize) -> Result<(), Diagnostic> {
        match node {
            Node::Value { id, kind, span } => {
                let ty = self.kernel.types[*id].expect("verified value type");
                let name = format!("t{}", self.counter);
                self.counter += 1;
                let t = ty.name();
                match kind {
                    ValueKind::Load { binding } => {
                        let n = self.storage_numbers[binding];
                        self.emit_line(
                            indent,
                            &format!(
                                "var {name}: {t} = {};\n{}if (live) {{ {name} = b{n}[gid]; }}",
                                wgsl_zero(ty),
                                "  ".repeat(indent)
                            ),
                            Some(*span),
                        )?;
                    }
                    ValueKind::WorkgroupLoad { array, index } => {
                        let at = self.names[*index].clone();
                        let wg = self.kernel.schedule.workgroup_size;
                        self.emit_line(
                            indent,
                            &format!(
                                "var {name}: {t} = {};\n{}if ({at} < {wg}u) {{ {name} = w{array}[{at}]; }} else if (inside) {{ _ = atomicMin(&fault, gid); }}",
                                wgsl_zero(ty),
                                "  ".repeat(indent)
                            ),
                            Some(*span),
                        )?;
                    }
                    _ => {
                        let expression = match kind {
                            ValueKind::Constant(v) => wgsl_literal(*v),
                            ValueKind::Parameter(p) => {
                                let n = self.scalar_numbers[p];
                                if ty == GpuType::Bool {
                                    format!("params.p{n} != 0u")
                                } else {
                                    format!("params.p{n}")
                                }
                            }
                            ValueKind::GlobalIndex => "gid".into(),
                            ValueKind::LocalIndex => "lid".into(),
                            ValueKind::WorkgroupId => "wgid".into(),
                            ValueKind::WorkgroupSize => {
                                format!("{}u", self.kernel.schedule.workgroup_size)
                            }
                            ValueKind::Active => "inside".into(),
                            ValueKind::RepeatIndex => {
                                format!("{}u", self.repeats.last().expect("verified loop"))
                            }
                            ValueKind::Binary { op, left, right } => {
                                let (l, r) = (&self.names[*left], &self.names[*right]);
                                match op {
                                    SBinary::WrapAdd => format!("{l} + {r}"),
                                    SBinary::WrapSub => format!("{l} - {r}"),
                                    SBinary::WrapMul => format!("{l} * {r}"),
                                    SBinary::ShlMod => format!("{l} << ({r} & 31u)"),
                                    SBinary::ShrMod => format!("{l} >> ({r} & 31u)"),
                                    SBinary::Eq => format!("{l} == {r}"),
                                    SBinary::Ne => format!("{l} != {r}"),
                                    SBinary::Lt => format!("{l} < {r}"),
                                    SBinary::Le => format!("{l} <= {r}"),
                                    SBinary::Gt => format!("{l} > {r}"),
                                    SBinary::Ge => format!("{l} >= {r}"),
                                    SBinary::And => format!("{l} && {r}"),
                                    SBinary::Or => format!("{l} || {r}"),
                                }
                            }
                            ValueKind::Select {
                                otherwise,
                                selected,
                                condition,
                            } => format!(
                                "select({}, {}, {})",
                                self.names[*otherwise],
                                self.names[*selected],
                                self.names[*condition]
                            ),
                            ValueKind::Load { .. } | ValueKind::WorkgroupLoad { .. } => {
                                unreachable!("handled above")
                            }
                        };
                        self.emit_line(
                            indent,
                            &format!("let {name}: {t} = {expression};"),
                            Some(*span),
                        )?;
                    }
                }
                if self.names.len() <= *id {
                    self.names.resize(*id + 1, String::new());
                }
                self.names[*id] = name;
            }
            Node::Store {
                binding,
                value,
                span,
            } => {
                let n = self.storage_numbers[binding];
                let v = self.names[*value].clone();
                self.emit_line(
                    indent,
                    &format!("if (live) {{ b{n}[gid] = {v}; }}"),
                    Some(*span),
                )?;
            }
            Node::WorkgroupStore {
                array,
                index,
                value,
                span,
            } => {
                let (i, v) = (self.names[*index].clone(), self.names[*value].clone());
                self.emit_line(indent, &format!("w{array}[{i}] = {v};"), Some(*span))?;
            }
            Node::Barrier { span } => {
                self.emit_line(indent, "workgroupBarrier();", Some(*span))?;
            }
            Node::If {
                condition,
                then,
                otherwise,
                span,
            } => {
                let c = self.names[*condition].clone();
                self.emit_line(indent, &format!("if ({c}) {{"), Some(*span))?;
                self.nodes(then, indent + 1)?;
                if otherwise.is_empty() {
                    self.emit_line(indent, "}", None)?;
                } else {
                    self.emit_line(indent, "} else {", None)?;
                    self.nodes(otherwise, indent + 1)?;
                    self.emit_line(indent, "}", None)?;
                }
            }
            Node::Repeat { count, body, span } => {
                self.emit_line(
                    indent,
                    &format!("// repeat {count}: unrolled; trip counts are literal"),
                    Some(*span),
                )?;
                for k in 0..*count {
                    self.repeats.push(k);
                    self.nodes(body, indent)?;
                    self.repeats.pop();
                }
            }
        }
        Ok(())
    }
}

fn storage_numbers(kernel: &CheckedStructured) -> BTreeMap<usize, usize> {
    kernel
        .storage_parameters()
        .iter()
        .enumerate()
        .map(|(number, (index, ..))| (*index, number))
        .collect()
}
fn scalar_numbers(kernel: &CheckedStructured) -> BTreeMap<usize, usize> {
    kernel
        .scalar_parameters()
        .iter()
        .enumerate()
        .map(|(number, (index, ..))| (*index, number))
        .collect()
}

/// WGSL for the checked structured kernel. The barrier is emitted only where verification proved
/// workgroup-uniform control; tail invocations run every statement and only global accesses are
/// masked, so no invocation leaves the kernel before a barrier.
pub fn emit_wgsl(kernel: &CheckedStructured, source_name: &str) -> Result<GpuArtifact, Diagnostic> {
    if source_name.len() > 65536 {
        return Err(fail(
            "E0502",
            "private source name budget exhausted",
            Span::default(),
        ));
    }
    let storage = kernel.storage_parameters();
    let scalars = kernel.scalar_parameters();
    let wg = kernel.schedule.workgroup_size;
    let entry = entry_name(&kernel.ir.name);
    let mut wgsl = format!(
        "// Experimental Khan {WGSL_ABI}; no browser qualification implied.\nstruct Params {{\n  @align(16) length: u32,\n"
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
    let uniform = storage.len();
    let fault = storage.len() + 1;
    wgsl.push_str(&format!(
        "@group(0) @binding({uniform}) var<uniform> params: Params;\n@group(0) @binding({fault}) var<storage, read_write> fault: atomic<u32>;\n"
    ));
    for (i, array) in kernel.ir.arrays.iter().enumerate() {
        wgsl.push_str(&format!(
            "var<workgroup> w{i}: array<{}, {wg}>;\n",
            array.element.name()
        ));
    }
    wgsl.push_str(&format!(
        "@compute @workgroup_size({wg}, 1, 1)\nfn {entry}(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) lid3: vec3<u32>, @builtin(workgroup_id) wid3: vec3<u32>) {{\n  let gid = id.x;\n  let lid = lid3.x;\n  let wgid = wid3.x;\n  let inside = gid < params.length && wid3.y == 0u && wid3.z == 0u;\n  var live = inside;\n"
    ));
    let short = storage
        .iter()
        .enumerate()
        .map(|(i, _)| format!("gid >= arrayLength(&b{i})"))
        .collect::<Vec<_>>()
        .join(" || ");
    wgsl.push_str(&format!(
        "  if (inside && ({short})) {{\n    _ = atomicMin(&fault, gid);\n    live = false;\n  }}\n"
    ));
    let line = wgsl.bytes().filter(|b| *b == b'\n').count() + 1;
    let mut emitter = Wgsl {
        kernel,
        out: wgsl,
        line,
        map: Vec::new(),
        names: vec![String::new(); kernel.types.len()],
        counter: 0,
        repeats: Vec::new(),
        storage_numbers: storage_numbers(kernel),
        scalar_numbers: scalar_numbers(kernel),
    };
    emitter.nodes(&kernel.ir.body, 1)?;
    emitter.out.push_str("}\n");
    let Wgsl {
        out: mut wgsl, map, ..
    } = emitter;

    let mut bindings = Vec::new();
    for (i, (_, p, ty, access)) in storage.iter().enumerate() {
        bindings.push(format!(
            "{{\"group\":0,\"binding\":{i},\"name\":{},\"role\":\"storage\",\"access\":{},\"elementType\":{},\"elementBytes\":4,\"usage\":140,\"initialized\":true}}",
            gpu::json(&p.name),
            gpu::json(if *access == Access::Read { "read" } else { "read_write" }),
            gpu::json(ty.name())
        ));
    }
    let parameter_bytes = kernel.parameter_bytes();
    bindings.push(format!("{{\"group\":0,\"binding\":{uniform},\"name\":\"params\",\"role\":\"uniform\",\"access\":\"read\",\"elementType\":\"Params\",\"elementBytes\":{parameter_bytes},\"usage\":72,\"initialized\":true}}"));
    bindings.push(format!("{{\"group\":0,\"binding\":{fault},\"name\":\"fault\",\"role\":\"fault\",\"access\":\"read_write\",\"elementType\":\"atomic<u32>\",\"elementBytes\":4,\"usage\":140,\"initialized\":true}}"));
    let fields = scalars
        .iter()
        .enumerate()
        .map(|(i, (_, p, t))| {
            format!(
                "{{\"name\":{},\"type\":{},\"wireType\":{},\"offset\":{}}}",
                gpu::json(&p.name),
                gpu::json(t.name()),
                gpu::json(t.wire()),
                4 + i * 4
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let arrays = kernel
        .ir
        .arrays
        .iter()
        .map(|a| {
            format!(
                "{{\"name\":{},\"element\":{},\"count\":{wg},\"bytes\":{},\"initialization\":\"statically-proved-before-read\"}}",
                gpu::json(&a.name),
                gpu::json(a.element.name()),
                4 * wg
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let secrets = kernel
        .ir
        .parameters
        .iter()
        .zip(&kernel.ir.secret)
        .filter(|(_, secret)| **secret)
        .map(|(p, _)| gpu::json(&p.name))
        .collect::<Vec<_>>()
        .join(",");
    let structured = format!(
        "\"structured\":{{\"profile\":{},\"workgroupMemory\":[{arrays}],\"workgroupBytes\":{},\"barriers\":{{\"scope\":\"workgroup\",\"static\":{},\"perInvocation\":{},\"control\":\"launch-or-workgroup-uniform-proved\",\"tailInvocations\":\"participate\"}},\"loops\":\"literal-bounded-unrolled\",\"globalAccess\":\"gpu-index-only-masked-by-active\",\"inactiveLoad\":\"zero\",\"workgroupBounds\":\"checked-load-fault-and-continue\",\"faultKey\":\"minimum-active-invocation-index\",\"secretRoles\":[{secrets}],\"secretLint\":\"source-shape-no-constant-time-claim\"}}",
        gpu::json(PROFILE),
        kernel.workgroup_bytes(),
        kernel.barriers_static,
        kernel.barriers_unrolled
    );
    let base = format!(
        "\"schemaVersion\":1,\"kind\":\"khan-wgsl-kernel\",\"abiVersion\":\"{WGSL_ABI}\",\"packingSchema\":\"gpu-scalars-le-0\",\"entryPoint\":{},\"workgroupSize\":[{wg},1,1],\"dispatchContract\":{{\"dimensions\":1,\"workgroupsY\":1,\"workgroupsZ\":1,\"workgroupsX\":\"ceil(logicalLength/workgroupSizeX)\",\"mandatory\":true}},\"parameterBytes\":{parameter_bytes},\"parameters\":[{fields}],\"bindings\":[{}],\"requiredFeatures\":[],\"requiredLimits\":{{\"maxComputeWorkgroupSizeX\":{wg},\"maxComputeInvocationsPerWorkgroup\":{wg},\"maxStorageBuffersPerShaderStage\":{},\"maxUniformBuffersPerShaderStage\":1,\"maxUniformBufferBindingSize\":{parameter_bytes},\"maxBindingsPerBindGroup\":{},\"maxComputeWorkgroupStorageSize\":{}}},\"aliasPolicy\":\"disjoint-storage-bindings\",\"numericContract\":{{\"floatMode\":\"portable-finite-f32\",\"requiresFloatDomain\":false,\"finiteDomain\":[\"inputs\",\"intermediates\",\"outputs\"],\"domainProof\":\"not-proved\",\"shaderFaultCoverage\":\"bounds-only\",\"comparison\":\"algorithm-declared-tolerance\",\"signedZero\":\"numeric-equivalence\",\"integerMode\":\"explicit-wrapping\"}},\"faultProtocol\":{{\"kind\":\"bounds-min-lane-v0\",\"binding\":{fault},\"initialValue\":4294967295,\"faultCode\":\"R005\",\"completion\":\"queue-and-fault-readback\",\"failedOutputs\":\"invalid\"}},\"zeroLength\":\"host-no-dispatch-no-allocation\",{structured}",
        gpu::json(&entry),
        bindings.join(","),
        storage.len() + 1,
        storage.len() + 2,
        kernel.workgroup_bytes().max(4)
    );
    let digest = crate::digest::sha256_hex(
        [
            wgsl.as_bytes(),
            base.as_bytes(),
            &kernel.source_fingerprint.to_le_bytes(),
        ]
        .concat()
        .as_slice(),
    );
    let build_id = format!("private-sha256-{}", &digest[..16]);
    let reflection = format!("{{\"buildId\":{},{base} }}\n", gpu::json(&build_id));
    wgsl.push_str(&format!(
        "// khan.abi {{\"schemaVersion\":1,\"kind\":\"khan-wgsl-abi\",\"reflection\":{}}}\n",
        reflection.trim()
    ));
    let private_source_map = format!(
        "{{\"schemaVersion\":1,\"kind\":\"khan-private-wgsl-source-map\",\"visibility\":\"private\",\"buildId\":{},\"sourceName\":{},\"mappings\":[{}]}}\n",
        gpu::json(&build_id),
        gpu::json(source_name),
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

// ---------------------------------------------------------------------------------------------
// NVPTX emission
// ---------------------------------------------------------------------------------------------

const SREGS: &str = "declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()\ndeclare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()\ndeclare i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()\ndeclare i32 @llvm.nvvm.read.ptx.sreg.ctaid.z()\n";
/// Convergence-control entry token and the workgroup barrier. Every barrier binds the entry
/// token; no loop or early exit exists (bounded loops are unrolled), so the token is the one
/// convergence instance of the kernel.
const BARRIERS: &str = "declare token @llvm.experimental.convergence.entry()\ndeclare void @llvm.nvvm.barrier.cta.sync.aligned.all(i32)\n";

struct Llvm<'a> {
    kernel: &'a CheckedStructured,
    out: String,
    names: Vec<String>,
    counter: usize,
    /// Label of the block currently being filled; phi nodes name it as the incoming edge.
    current: String,
    repeats: Vec<u32>,
    storage_numbers: BTreeMap<usize, usize>,
    scalar_numbers: BTreeMap<usize, usize>,
}
impl Llvm<'_> {
    fn line(&mut self, text: &str) -> Result<(), Diagnostic> {
        self.out.push_str("  ");
        self.out.push_str(text);
        self.out.push('\n');
        if self.out.len() > self.kernel.limits.max_artifact_bytes {
            return Err(fail(
                "N002",
                "LLVM GPU artifact byte budget exhausted",
                Span::default(),
            ));
        }
        Ok(())
    }
    fn label(&mut self, name: &str) {
        self.out.push_str(name);
        self.out.push_str(":\n");
        self.current = name.into();
    }
    fn nodes(&mut self, nodes: &[Node]) -> Result<(), Diagnostic> {
        for node in nodes {
            self.node(node)?;
        }
        Ok(())
    }
    fn node(&mut self, node: &Node) -> Result<(), Diagnostic> {
        let wg = self.kernel.schedule.workgroup_size;
        match node {
            Node::Value { id, kind, .. } => {
                let ty = self.kernel.types[*id].expect("verified value type");
                let n = self.counter;
                self.counter += 1;
                let name = format!("%t{n}");
                let llvm = gpu::llvm_gpu_type(ty);
                match kind {
                    ValueKind::Constant(Scalar::I32(v)) => {
                        self.line(&format!("{name} = add i32 0, {v}"))?
                    }
                    ValueKind::Constant(Scalar::U32(v)) => {
                        self.line(&format!("{name} = add i32 0, {v}"))?
                    }
                    ValueKind::Constant(Scalar::Bool(v)) => {
                        self.line(&format!("{name} = or i1 false, {v}"))?
                    }
                    ValueKind::Constant(Scalar::F32(_)) => {
                        unreachable!("verified profile excludes f32")
                    }
                    ValueKind::Parameter(p) => {
                        let k = self.scalar_numbers[p];
                        if ty == GpuType::Bool {
                            self.line(&format!("{name} = icmp ne i32 %p{k}, 0"))?;
                        } else {
                            self.line(&format!("{name} = add i32 %p{k}, 0"))?;
                        }
                    }
                    ValueKind::GlobalIndex => self.line(&format!("{name} = add i32 %gid, 0"))?,
                    ValueKind::LocalIndex => self.line(&format!("{name} = add i32 %tid, 0"))?,
                    ValueKind::WorkgroupId => self.line(&format!("{name} = add i32 %block, 0"))?,
                    ValueKind::WorkgroupSize => self.line(&format!("{name} = add i32 0, {wg}"))?,
                    ValueKind::Active => self.line(&format!("{name} = or i1 %inside, false"))?,
                    ValueKind::RepeatIndex => {
                        let k = *self.repeats.last().expect("verified loop");
                        self.line(&format!("{name} = add i32 0, {k}"))?;
                    }
                    ValueKind::Load { binding } => {
                        let k = self.storage_numbers[binding];
                        let before = self.current.clone();
                        self.line(&format!("br i1 %live, label %ld{n}, label %ldj{n}"))?;
                        self.label(&format!("ld{n}"));
                        self.line(&format!(
                            "%la{n} = getelementptr i32, ptr addrspace(1) %b{k}, i64 %gid64"
                        ))?;
                        self.line(&format!(
                            "%lx{n} = load i32, ptr addrspace(1) %la{n}, align 4"
                        ))?;
                        self.line(&format!("br label %ldj{n}"))?;
                        let loaded = self.current.clone();
                        self.label(&format!("ldj{n}"));
                        self.line(&format!(
                            "{name} = phi {llvm} [ %lx{n}, %{loaded} ], [ 0, %{before} ]"
                        ))?;
                    }
                    ValueKind::WorkgroupLoad { array, index } => {
                        let at = self.names[*index].clone();
                        self.line(&format!("%oob{n} = icmp uge i32 {at}, {wg}"))?;
                        self.line(&format!("br i1 %oob{n}, label %wlf{n}, label %wlr{n}"))?;
                        self.label(&format!("wlf{n}"));
                        self.line(&format!("%fk{n} = select i1 %inside, i32 %gid, i32 -1"))?;
                        self.line(&format!("%fo{n} = atomicrmw umin ptr addrspace(1) %fault, i32 %fk{n} monotonic, align 4"))?;
                        self.line(&format!("br label %wlj{n}"))?;
                        self.label(&format!("wlr{n}"));
                        self.line(&format!("%wp{n} = getelementptr [{wg} x i32], ptr addrspace(3) @wg{array}, i32 0, i32 {at}"))?;
                        self.line(&format!(
                            "%wx{n} = load i32, ptr addrspace(3) %wp{n}, align 4"
                        ))?;
                        self.line(&format!("br label %wlj{n}"))?;
                        self.label(&format!("wlj{n}"));
                        self.line(&format!(
                            "{name} = phi i32 [ 0, %wlf{n} ], [ %wx{n}, %wlr{n} ]"
                        ))?;
                    }
                    ValueKind::Binary { op, left, right } => {
                        let (l, r) = (self.names[*left].clone(), self.names[*right].clone());
                        let operand = self.kernel.types[*left].expect("operand type");
                        let t = gpu::llvm_gpu_type(operand);
                        match op {
                            SBinary::ShlMod | SBinary::ShrMod => {
                                self.line(&format!("%sh{n} = and i32 {r}, 31"))?;
                                let instruction = if *op == SBinary::ShlMod {
                                    "shl"
                                } else {
                                    "lshr"
                                };
                                self.line(&format!("{name} = {instruction} i32 {l}, %sh{n}"))?;
                            }
                            SBinary::WrapAdd => self.line(&format!("{name} = add i32 {l}, {r}"))?,
                            SBinary::WrapSub => self.line(&format!("{name} = sub i32 {l}, {r}"))?,
                            SBinary::WrapMul => self.line(&format!("{name} = mul i32 {l}, {r}"))?,
                            SBinary::And => self.line(&format!("{name} = and i1 {l}, {r}"))?,
                            SBinary::Or => self.line(&format!("{name} = or i1 {l}, {r}"))?,
                            SBinary::Eq => self.line(&format!("{name} = icmp eq {t} {l}, {r}"))?,
                            SBinary::Ne => self.line(&format!("{name} = icmp ne {t} {l}, {r}"))?,
                            SBinary::Lt | SBinary::Le | SBinary::Gt | SBinary::Ge => {
                                let signed = operand == GpuType::I32;
                                let predicate = match (op, signed) {
                                    (SBinary::Lt, true) => "slt",
                                    (SBinary::Le, true) => "sle",
                                    (SBinary::Gt, true) => "sgt",
                                    (SBinary::Ge, true) => "sge",
                                    (SBinary::Lt, false) => "ult",
                                    (SBinary::Le, false) => "ule",
                                    (SBinary::Gt, false) => "ugt",
                                    _ => "uge",
                                };
                                self.line(&format!("{name} = icmp {predicate} i32 {l}, {r}"))?;
                            }
                        }
                    }
                    ValueKind::Select {
                        otherwise,
                        selected,
                        condition,
                    } => {
                        let (o, s, c) = (
                            self.names[*otherwise].clone(),
                            self.names[*selected].clone(),
                            self.names[*condition].clone(),
                        );
                        self.line(&format!("{name} = select i1 {c}, {llvm} {s}, {llvm} {o}"))?;
                    }
                }
                self.names[*id] = name;
            }
            Node::Store { binding, value, .. } => {
                let n = self.counter;
                self.counter += 1;
                let k = self.storage_numbers[binding];
                let v = self.names[*value].clone();
                self.line(&format!("br i1 %live, label %st{n}, label %stj{n}"))?;
                self.label(&format!("st{n}"));
                self.line(&format!(
                    "%sa{n} = getelementptr i32, ptr addrspace(1) %b{k}, i64 %gid64"
                ))?;
                self.line(&format!("store i32 {v}, ptr addrspace(1) %sa{n}, align 4"))?;
                self.line(&format!("br label %stj{n}"))?;
                self.label(&format!("stj{n}"));
            }
            Node::WorkgroupStore {
                array,
                index,
                value,
                ..
            } => {
                let n = self.counter;
                self.counter += 1;
                let (i, v) = (self.names[*index].clone(), self.names[*value].clone());
                self.line(&format!("%ws{n} = getelementptr [{wg} x i32], ptr addrspace(3) @wg{array}, i32 0, i32 {i}"))?;
                self.line(&format!("store i32 {v}, ptr addrspace(3) %ws{n}, align 4"))?;
            }
            Node::Barrier { .. } => {
                self.line("call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ \"convergencectrl\"(token %conv) ]")?;
            }
            Node::If {
                condition,
                then,
                otherwise,
                ..
            } => {
                let n = self.counter;
                self.counter += 1;
                let c = self.names[*condition].clone();
                if otherwise.is_empty() {
                    self.line(&format!("br i1 {c}, label %then{n}, label %join{n}"))?;
                } else {
                    self.line(&format!("br i1 {c}, label %then{n}, label %else{n}"))?;
                }
                self.label(&format!("then{n}"));
                self.nodes(then)?;
                self.line(&format!("br label %join{n}"))?;
                if !otherwise.is_empty() {
                    self.label(&format!("else{n}"));
                    self.nodes(otherwise)?;
                    self.line(&format!("br label %join{n}"))?;
                }
                self.label(&format!("join{n}"));
            }
            Node::Repeat { count, body, .. } => {
                for k in 0..*count {
                    self.repeats.push(k);
                    self.nodes(body)?;
                    self.repeats.pop();
                }
            }
        }
        Ok(())
    }
}

/// Lower the checked structured kernel to a sealed native NVPTX artifact. Every function is
/// `convergent`; each barrier binds the entry convergence token. The artifact uses the shared
/// pointer/length/scalar/logical-length/fault ABI, so the existing CUDA runtime launches it.
pub fn emit_nvptx(
    kernel: &CheckedStructured,
    options: &NvptxOptions,
) -> Result<NvptxArtifact, Diagnostic> {
    let storage = kernel.storage_parameters();
    let wg = kernel.schedule.workgroup_size;
    let mut declarations = String::from(SREGS);
    declarations.push_str(BARRIERS);
    for (i, array) in kernel.ir.arrays.iter().enumerate() {
        let _ = array;
        declarations.push_str(&format!(
            "@wg{i} = internal addrspace(3) global [{wg} x i32] undef, align 4\n"
        ));
    }
    let mut body = String::from(
        "  %conv = call token @llvm.experimental.convergence.entry()\n  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()\n  %block = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()\n  %blocky = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()\n  %blockz = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.z()\n  %offy = icmp ne i32 %blocky, 0\n  %offz = icmp ne i32 %blockz, 0\n  %offaxis = or i1 %offy, %offz\n",
    );
    body += &format!(
        "  %gbase = mul i32 %block, {wg}\n  %gid = add i32 %gbase, %tid\n  %gid64 = zext i32 %gid to i64\n  %length64 = zext i32 %length to i64\n  %below = icmp ult i64 %gid64, %length64\n  %onaxis = xor i1 %offaxis, true\n  %inside = and i1 %below, %onaxis\n"
    );
    let mut any = String::from("false");
    for n in 0..storage.len() {
        body += &format!(
            "  %short{n} = icmp uge i64 %gid64, %len{n}\n  %anyshort{n} = or i1 {any}, %short{n}\n"
        );
        any = format!("%anyshort{n}");
    }
    body += &format!(
        "  %faultnow = and i1 %inside, {any}\n  br i1 %faultnow, label %sfault, label %sjoin\nsfault:\n  %sfo = atomicrmw umin ptr addrspace(1) %fault, i32 %gid monotonic, align 4\n  br label %sjoin\nsjoin:\n  %notshort = xor i1 {any}, true\n  %live = and i1 %inside, %notshort\n"
    );
    let mut emitter = Llvm {
        kernel,
        out: body,
        names: vec![String::new(); kernel.types.len()],
        counter: 0,
        current: "sjoin".into(),
        repeats: Vec::new(),
        storage_numbers: storage_numbers(kernel),
        scalar_numbers: scalar_numbers(kernel),
    };
    emitter.nodes(&kernel.ir.body)?;
    emitter.out.push_str("  ret void\n");
    let bindings = storage
        .iter()
        .map(|(_, p, element, access)| NvptxBinding {
            name: p.name.clone(),
            element: *element,
            access: *access,
            atomic: false,
        })
        .collect();
    let scalars = kernel
        .scalar_parameters()
        .iter()
        .map(|(_, _, ty)| *ty)
        .collect();
    gpu::assemble_native_pass(
        gpu::NativePassSpec {
            family: "structured",
            entry: entry_name(&kernel.ir.name),
            declarations: &declarations,
            body: emitter.out,
            bindings,
            scalars,
            workgroup_size: wg,
            convergent: true,
            identity: kernel.source_identity.to_vec(),
            variant: Some(gpu::NativeVariant {
                class: "portable-exact",
                schedule: PROFILE,
                numeric: "exact-integer",
            }),
        },
        options,
    )
}
