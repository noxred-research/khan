//! Executed reference model for the AMDGPU LLVM IR text this crate emits.
//!
//! The model is a deterministic CPU interpreter of the small, regular IR subset produced by
//! [`super::emit`] and [`super::corpus`]. It proves **IR-level semantics only**: masked tails,
//! barrier participation, local-data-share (LDS) race freedom between barriers, atomic
//! order-independence and fault words. It is **not hardware evidence**: nothing here runs on an
//! AMD device, models wavefront width, instruction scheduling, memory ordering beyond the
//! barrier/fence boundary, or the AMDGPU backend (`llc`), so it says nothing about code-object
//! correctness on any gfx target. Every claim it supports is about the text that was handed in.
//!
//! # Kernel ABI
//!
//! The kernel parameters follow the emitted ABI and are bound by name: `ptr addrspace(1) %b{n}`
//! is binding `n`, `i64 %len{n}` its element count, `i32|float %p{n}` the `n`th scalar (raw
//! bits), `i32 %length` the logical length and `ptr addrspace(1) %fault` the single fault word.
//! Workgroups are one-dimensional (`workitem.id.x` is the lane index); `workgroup.id.{x,y,z}`
//! come from the launch grid.
//!
//! # Execution
//!
//! Each workgroup runs every lane to its next `s.barrier` or `ret`, one lane at a time in a
//! scheduled order ([`LaneOrder`]). A barrier is released only when every lane of the workgroup
//! waits at the same call site; a lane that exited, or lanes at different call sites, are
//! [`ModelError::BarrierDivergence`] (undefined behaviour on hardware). Within one barrier epoch
//! a word touched by two concurrent lanes (or by two different workgroups at any time) is a
//! [`ModelError::Race`] unless both accesses are loads or both are atomics. `fence` is accepted
//! as a visibility boundary and otherwise has no effect. Anything outside the subset fails
//! closed with [`ModelError::Unsupported`] carrying the exact offending text.
use super::corpus::AmdProgram;
use crate::gpu::{GpuType, Scalar};
use std::{collections::HashMap, fmt};

/// Default per-lane instruction budget.
pub const DEFAULT_STEP_BUDGET: u64 = 5_000_000;
const MAX_WORKGROUP: u32 = 1024;
/// Value an undefined LDS word reads as until the round that read it is reported.
const UNDEFINED_WORD: u32 = 0xCDCD_CDCD;

/// Order in which lanes (and workgroups) are scheduled; correct kernels are insensitive to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneOrder {
    Forward,
    Reverse,
    /// Deterministic pseudo-random permutation derived from the seed, per workgroup and epoch.
    Shuffled(u64),
}

/// One storage binding, as 32-bit words. Float bits (including NaN payloads) are preserved.
#[derive(Clone, Debug, PartialEq)]
pub enum Binding {
    U32(Vec<u32>),
    F32(Vec<f32>),
}
impl Binding {
    pub fn len(&self) -> usize {
        match self {
            Self::U32(v) => v.len(),
            Self::F32(v) => v.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Raw 32-bit words of the binding.
    pub fn words(&self) -> Vec<u32> {
        match self {
            Self::U32(v) => v.clone(),
            Self::F32(v) => v.iter().map(|f| f.to_bits()).collect(),
        }
    }
    fn like(&self, words: &[u32]) -> Self {
        match self {
            Self::U32(_) => Self::U32(words.to_vec()),
            Self::F32(_) => Self::F32(words.iter().map(|&w| f32::from_bits(w)).collect()),
        }
    }
}

/// One kernel launch.
#[derive(Clone, Debug)]
pub struct Launch<'a> {
    pub llvm_ir: &'a str,
    pub grid: [u32; 3],
    pub workgroup_size: u32,
    pub bindings: Vec<Binding>,
    /// Raw bits of the `%p{n}` scalars.
    pub scalars: Vec<u32>,
    pub logical_length: u32,
    /// Initial fault word; `u32::MAX` for a fresh fault allocation.
    pub fault: u32,
    pub order: LaneOrder,
    pub step_budget: u64,
}
impl<'a> Launch<'a> {
    /// Launch with no scalars, zero logical length, a fresh fault word, forward order and the
    /// default step budget.
    pub fn new(
        llvm_ir: &'a str,
        grid: [u32; 3],
        workgroup_size: u32,
        bindings: Vec<Binding>,
    ) -> Self {
        Self {
            llvm_ir,
            grid,
            workgroup_size,
            bindings,
            scalars: Vec::new(),
            logical_length: 0,
            fault: u32::MAX,
            order: LaneOrder::Forward,
            step_budget: DEFAULT_STEP_BUDGET,
        }
    }
}

/// Result of one launch.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub bindings: Vec<Binding>,
    /// Final fault word (the minimum failing logical key, or the initial value).
    pub fault: u32,
    /// Barrier releases summed over every workgroup.
    pub barriers_released: u64,
    /// Barrier epochs summed over every workgroup (releases plus one per workgroup).
    pub epochs: u64,
}

/// One side of a detected race.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RaceAccess {
    /// Linear workgroup index.
    pub group: u32,
    pub lane: u32,
    pub access: &'static str,
}

/// Why a launch could not be modelled or is undefined on hardware.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelError {
    /// Text outside the supported subset (the exact line, or a short description).
    Unsupported(String),
    /// The launch does not match the kernel ABI.
    Launch(String),
    OutOfBounds {
        kernel: String,
        group: [u32; 3],
        lane: u32,
        instruction: String,
        space: String,
        byte_offset: i64,
    },
    UninitializedLds {
        kernel: String,
        group: [u32; 3],
        lane: u32,
        instruction: String,
        space: String,
        word: usize,
    },
    InvalidOperation {
        kernel: String,
        group: [u32; 3],
        lane: u32,
        instruction: String,
        reason: &'static str,
    },
    BarrierDivergence {
        kernel: String,
        group: [u32; 3],
        detail: String,
    },
    Race {
        kernel: String,
        space: String,
        word: usize,
        first: RaceAccess,
        second: RaceAccess,
    },
    StepBudget {
        kernel: String,
        group: [u32; 3],
        lane: u32,
        budget: u64,
    },
}
impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(text) => write!(f, "unsupported AMDGPU IR: {text}"),
            Self::Launch(text) => write!(f, "launch does not match the kernel: {text}"),
            Self::OutOfBounds {
                kernel,
                group,
                lane,
                instruction,
                space,
                byte_offset,
            } => write!(
                f,
                "{kernel} group {group:?} lane {lane}: `{instruction}` accesses byte {byte_offset} outside {space}"
            ),
            Self::UninitializedLds {
                kernel,
                group,
                lane,
                instruction,
                space,
                word,
            } => write!(
                f,
                "{kernel} group {group:?} lane {lane}: `{instruction}` reads undefined word {word} of {space}"
            ),
            Self::InvalidOperation {
                kernel,
                group,
                lane,
                instruction,
                reason,
            } => write!(
                f,
                "{kernel} group {group:?} lane {lane}: `{instruction}`: {reason}"
            ),
            Self::BarrierDivergence {
                kernel,
                group,
                detail,
            } => write!(f, "{kernel} group {group:?}: barrier divergence: {detail}"),
            Self::Race {
                kernel,
                space,
                word,
                first,
                second,
            } => write!(
                f,
                "{kernel}: race on word {word} of {space}: group {} lane {} {} vs group {} lane {} {}",
                first.group, first.lane, first.access, second.group, second.lane, second.access
            ),
            Self::StepBudget {
                kernel,
                group,
                lane,
                budget,
            } => write!(
                f,
                "{kernel} group {group:?} lane {lane}: exceeded {budget} instructions"
            ),
        }
    }
}
impl std::error::Error for ModelError {}

// ---------------------------------------------------------------------------------------------
// Parsed program
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Region {
    Global(u32),
    Lds(u32),
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Val {
    Int(u64),
    Ptr(Region, i64),
}
#[derive(Clone, Copy, Debug)]
enum Op {
    Reg(u32),
    Imm(Val),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ty {
    I1,
    I32,
    I64,
    F32,
    Ptr(u8),
}
impl Ty {
    fn bits(self) -> Option<u32> {
        match self {
            Self::I1 => Some(1),
            Self::I32 | Self::F32 => Some(32),
            Self::I64 => Some(64),
            Self::Ptr(_) => None,
        }
    }
    fn word(self) -> bool {
        matches!(self, Self::I32 | Self::F32)
    }
}
#[derive(Clone, Copy, Debug)]
enum BinOp {
    Add,
    Sub,
    Mul,
    And,
    Or,
    Xor,
    Shl,
    Lshr,
}
#[derive(Clone, Copy, Debug)]
enum IPred {
    Eq,
    Ne,
    Ult,
    Ule,
    Ugt,
    Uge,
    Slt,
    Sle,
    Sgt,
    Sge,
}
#[derive(Clone, Copy, Debug)]
enum FPred {
    Oeq,
    One,
    Ogt,
    Oge,
    Olt,
    Ole,
    Ord,
    Uno,
    Ueq,
    Une,
    Ugt,
    Uge,
    Ult,
    Ule,
}
#[derive(Clone, Debug)]
enum Inst {
    Bin {
        dst: u32,
        op: BinOp,
        bits: u32,
        a: Op,
        b: Op,
    },
    Icmp {
        dst: u32,
        pred: IPred,
        bits: u32,
        a: Op,
        b: Op,
    },
    Fbin {
        dst: u32,
        mul: bool,
        a: Op,
        b: Op,
    },
    Fcmp {
        dst: u32,
        pred: FPred,
        a: Op,
        b: Op,
    },
    Select {
        dst: u32,
        c: Op,
        a: Op,
        b: Op,
    },
    /// `zext` and `bitcast` between 32-bit types: values are kept masked, so a move.
    Move {
        dst: u32,
        a: Op,
    },
    Trunc {
        dst: u32,
        bits: u32,
        a: Op,
    },
    Gep {
        dst: u32,
        base: Op,
        index: Op,
        index_bits: u32,
    },
    Load {
        dst: u32,
        space: u8,
        ptr: Op,
    },
    Store {
        space: u8,
        val: Op,
        ptr: Op,
    },
    Atomic {
        dst: u32,
        umin: bool,
        ptr: Op,
        val: Op,
    },
    Tid {
        dst: u32,
    },
    GroupId {
        dst: u32,
        axis: usize,
    },
    Barrier,
    Fence,
}
#[derive(Clone, Debug)]
enum Term {
    Ret,
    Br(usize),
    CondBr(Op, usize, usize),
}
#[derive(Clone, Debug)]
struct Phi {
    dst: u32,
    incoming: Vec<(usize, Op)>,
    text: String,
}
#[derive(Clone, Debug)]
struct Block {
    label: String,
    phis: Vec<Phi>,
    insts: Vec<Inst>,
    texts: Vec<String>,
    term: Option<Term>,
}
#[derive(Clone, Copy, Debug)]
enum Param {
    Buffer(usize),
    Len(usize),
    Scalar(usize),
    Length,
    Fault,
}
#[derive(Debug)]
struct LdsDecl {
    name: String,
    words: usize,
}
#[derive(Debug)]
struct Kernel {
    name: String,
    params: Vec<Param>,
    regs: usize,
    blocks: Vec<Block>,
    lds: Vec<LdsDecl>,
    required_workgroup: Option<[u32; 3]>,
}

fn unsupported(line: &str) -> ModelError {
    ModelError::Unsupported(line.to_string())
}

fn tokenize(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, ch) in line.char_indices() {
        if ch.is_whitespace() || matches!(ch, ',' | '[' | ']' | '=') {
            if let Some(s) = start.take() {
                out.push(&line[s..i]);
            }
            if !ch.is_whitespace() {
                out.push(&line[i..i + 1]);
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        out.push(&line[s..]);
    }
    out
}

struct Cur<'a> {
    toks: Vec<&'a str>,
    pos: usize,
}
impl<'a> Cur<'a> {
    fn new(line: &'a str) -> Self {
        Self {
            toks: tokenize(line),
            pos: 0,
        }
    }
    fn next(&mut self) -> Option<&'a str> {
        let t = self.toks.get(self.pos).copied();
        self.pos += 1;
        t
    }
    fn peek(&self) -> Option<&'a str> {
        self.toks.get(self.pos).copied()
    }
    fn eat(&mut self, want: &str) -> bool {
        if self.peek() == Some(want) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, want: &str) -> Option<()> {
        self.eat(want).then_some(())
    }
    /// Optional trailing `, align N`, then nothing else.
    fn finish_align(&mut self) -> Option<()> {
        if self.eat(",") {
            self.expect("align")?;
            self.next()?.parse::<u32>().ok()?;
        }
        self.peek().is_none().then_some(())
    }
    fn finish(&self) -> Option<()> {
        self.peek().is_none().then_some(())
    }
}

fn parse_ty(cur: &mut Cur<'_>) -> Option<Ty> {
    Some(match cur.next()? {
        "i1" => Ty::I1,
        "i32" => Ty::I32,
        "i64" => Ty::I64,
        "float" => Ty::F32,
        "ptr" => {
            let space = cur.next()?.strip_prefix("addrspace(")?.strip_suffix(')')?;
            Ty::Ptr(space.parse().ok()?)
        }
        _ => return None,
    })
}
fn mask(bits: u32) -> u64 {
    if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    }
}
fn float_const(tok: &str) -> Option<u64> {
    let wide = if let Some(hex) = tok.strip_prefix("0x") {
        f64::from_bits(u64::from_str_radix(hex, 16).ok()?)
    } else {
        tok.parse::<f64>().ok()?
    };
    let narrow = wide as f32;
    (f64::from(narrow) == wide || wide.is_nan()).then_some(u64::from(narrow.to_bits()))
}

struct Parser<'a> {
    regs: HashMap<&'a str, u32>,
    labels: HashMap<&'a str, usize>,
    lds: HashMap<&'a str, (u32, usize)>,
}
impl<'a> Parser<'a> {
    fn reg(&self, tok: &str) -> Option<u32> {
        self.regs.get(tok).copied()
    }
    fn dst(&self, name: Option<&str>) -> Option<u32> {
        self.reg(name?)
    }
    fn label(&self, tok: &str) -> Option<usize> {
        self.labels.get(tok.strip_prefix('%')?).copied()
    }
    fn operand(&self, tok: &str, ty: Ty) -> Option<Op> {
        if tok.starts_with('%') {
            return self.reg(tok).map(Op::Reg);
        }
        if let Some(name) = tok.strip_prefix('@') {
            let &(index, _) = self.lds.get(name)?;
            return (ty == Ty::Ptr(3)).then_some(Op::Imm(Val::Ptr(Region::Lds(index), 0)));
        }
        let bits = match ty {
            Ty::I1 => match tok {
                "true" => return Some(Op::Imm(Val::Int(1))),
                "false" => return Some(Op::Imm(Val::Int(0))),
                _ => return None,
            },
            Ty::F32 => return float_const(tok).map(|b| Op::Imm(Val::Int(b))),
            Ty::Ptr(_) => return None,
            Ty::I32 => 32,
            Ty::I64 => 64,
        };
        let v = tok.parse::<i128>().ok()?;
        Some(Op::Imm(Val::Int((v as u64) & mask(bits))))
    }
    /// `TY OPERAND` pair.
    fn typed(&self, cur: &mut Cur<'a>) -> Option<(Ty, Op)> {
        let ty = parse_ty(cur)?;
        let op = self.operand(cur.next()?, ty)?;
        Some((ty, op))
    }
    fn operand_of(&self, cur: &mut Cur<'a>, ty: Ty) -> Option<Op> {
        self.operand(cur.next()?, ty)
    }
    fn parse(&self, line: &'a str) -> Option<Item> {
        let mut cur = Cur::new(line);
        let first = cur.next()?;
        let (name, opcode) = if first.starts_with('%') {
            cur.expect("=")?;
            (Some(first), cur.next()?)
        } else {
            (None, first)
        };
        let dst = self.dst(name);
        let named = dst.is_some();
        let inst = match opcode {
            "add" | "sub" | "mul" | "and" | "or" | "xor" | "shl" | "lshr" => {
                let ty = parse_ty(&mut cur)?;
                let bits = ty.bits().filter(|_| ty != Ty::F32)?;
                let a = self.operand_of(&mut cur, ty)?;
                cur.expect(",")?;
                let b = self.operand_of(&mut cur, ty)?;
                cur.finish()?;
                let op = match opcode {
                    "add" => BinOp::Add,
                    "sub" => BinOp::Sub,
                    "mul" => BinOp::Mul,
                    "and" => BinOp::And,
                    "or" => BinOp::Or,
                    "xor" => BinOp::Xor,
                    "shl" => BinOp::Shl,
                    _ => BinOp::Lshr,
                };
                Inst::Bin {
                    dst: dst?,
                    op,
                    bits,
                    a,
                    b,
                }
            }
            "icmp" => {
                let pred = match cur.next()? {
                    "eq" => IPred::Eq,
                    "ne" => IPred::Ne,
                    "ult" => IPred::Ult,
                    "ule" => IPred::Ule,
                    "ugt" => IPred::Ugt,
                    "uge" => IPred::Uge,
                    "slt" => IPred::Slt,
                    "sle" => IPred::Sle,
                    "sgt" => IPred::Sgt,
                    "sge" => IPred::Sge,
                    _ => return None,
                };
                let ty = parse_ty(&mut cur)?;
                let bits = ty.bits().filter(|_| ty != Ty::F32)?;
                let a = self.operand_of(&mut cur, ty)?;
                cur.expect(",")?;
                let b = self.operand_of(&mut cur, ty)?;
                cur.finish()?;
                Inst::Icmp {
                    dst: dst?,
                    pred,
                    bits,
                    a,
                    b,
                }
            }
            "fadd" | "fmul" => {
                if parse_ty(&mut cur)? != Ty::F32 {
                    return None;
                }
                let a = self.operand_of(&mut cur, Ty::F32)?;
                cur.expect(",")?;
                let b = self.operand_of(&mut cur, Ty::F32)?;
                cur.finish()?;
                Inst::Fbin {
                    dst: dst?,
                    mul: opcode == "fmul",
                    a,
                    b,
                }
            }
            "fcmp" => {
                let pred = match cur.next()? {
                    "oeq" => FPred::Oeq,
                    "one" => FPred::One,
                    "ogt" => FPred::Ogt,
                    "oge" => FPred::Oge,
                    "olt" => FPred::Olt,
                    "ole" => FPred::Ole,
                    "ord" => FPred::Ord,
                    "uno" => FPred::Uno,
                    "ueq" => FPred::Ueq,
                    "une" => FPred::Une,
                    "ugt" => FPred::Ugt,
                    "uge" => FPred::Uge,
                    "ult" => FPred::Ult,
                    "ule" => FPred::Ule,
                    _ => return None,
                };
                if parse_ty(&mut cur)? != Ty::F32 {
                    return None;
                }
                let a = self.operand_of(&mut cur, Ty::F32)?;
                cur.expect(",")?;
                let b = self.operand_of(&mut cur, Ty::F32)?;
                cur.finish()?;
                Inst::Fcmp {
                    dst: dst?,
                    pred,
                    a,
                    b,
                }
            }
            "select" => {
                let (cty, c) = self.typed(&mut cur)?;
                if cty != Ty::I1 {
                    return None;
                }
                cur.expect(",")?;
                let (ta, a) = self.typed(&mut cur)?;
                cur.expect(",")?;
                let (tb, b) = self.typed(&mut cur)?;
                cur.finish()?;
                if ta != tb || matches!(ta, Ty::Ptr(_)) {
                    return None;
                }
                Inst::Select { dst: dst?, c, a, b }
            }
            "zext" | "trunc" | "bitcast" => {
                let (from, a) = self.typed(&mut cur)?;
                cur.expect("to")?;
                let to = parse_ty(&mut cur)?;
                cur.finish()?;
                let (fb, tb) = (from.bits()?, to.bits()?);
                match opcode {
                    "zext" if from != Ty::F32 && to != Ty::F32 && fb < tb => {
                        Inst::Move { dst: dst?, a }
                    }
                    "trunc" if from != Ty::F32 && to != Ty::F32 && fb > tb => Inst::Trunc {
                        dst: dst?,
                        bits: tb,
                        a,
                    },
                    "bitcast" if from != to && from.word() && to.word() => {
                        Inst::Move { dst: dst?, a }
                    }
                    _ => return None,
                }
            }
            "getelementptr" => {
                let array = cur.eat("[");
                let mut array_words = 0usize;
                if array {
                    array_words = cur.next()?.parse::<usize>().ok()?;
                    cur.expect("x")?;
                    if !parse_ty(&mut cur)?.word() {
                        return None;
                    }
                    cur.expect("]")?;
                } else if !parse_ty(&mut cur)?.word() {
                    return None;
                }
                cur.expect(",")?;
                let (bty, base) = self.typed(&mut cur)?;
                if !matches!(bty, Ty::Ptr(_)) {
                    return None;
                }
                if array {
                    let Op::Imm(Val::Ptr(Region::Lds(g), 0)) = base else {
                        return None;
                    };
                    if self.lds.values().find(|(i, _)| *i == g)?.1 != array_words {
                        return None;
                    }
                    cur.expect(",")?;
                    let (zty, zero) = self.typed(&mut cur)?;
                    if !matches!(zty, Ty::I32 | Ty::I64) || !matches!(zero, Op::Imm(Val::Int(0))) {
                        return None;
                    }
                }
                cur.expect(",")?;
                let (ity, index) = self.typed(&mut cur)?;
                if !matches!(ity, Ty::I32 | Ty::I64) {
                    return None;
                }
                cur.finish()?;
                Inst::Gep {
                    dst: dst?,
                    base,
                    index,
                    index_bits: ity.bits()?,
                }
            }
            "load" => {
                if !parse_ty(&mut cur)?.word() {
                    return None;
                }
                cur.expect(",")?;
                let (pty, ptr) = self.typed(&mut cur)?;
                let Ty::Ptr(space) = pty else { return None };
                cur.finish_align()?;
                Inst::Load {
                    dst: dst?,
                    space,
                    ptr,
                }
            }
            "store" => {
                let (vty, val) = self.typed(&mut cur)?;
                if !vty.word() {
                    return None;
                }
                cur.expect(",")?;
                let (pty, ptr) = self.typed(&mut cur)?;
                let Ty::Ptr(space) = pty else { return None };
                cur.finish_align()?;
                if named {
                    return None;
                }
                Inst::Store { space, val, ptr }
            }
            "atomicrmw" => {
                let umin = match cur.next()? {
                    "add" => false,
                    "umin" => true,
                    _ => return None,
                };
                let (pty, ptr) = self.typed(&mut cur)?;
                if pty != Ty::Ptr(1) {
                    return None;
                }
                cur.expect(",")?;
                let (vty, val) = self.typed(&mut cur)?;
                if vty != Ty::I32 {
                    return None;
                }
                cur.expect("monotonic")?;
                cur.finish_align()?;
                Inst::Atomic {
                    dst: dst?,
                    umin,
                    ptr,
                    val,
                }
            }
            "call" => {
                let ret = cur.next()?;
                let callee = cur.next()?;
                cur.finish()?;
                match (ret, callee) {
                    ("i32", "@llvm.amdgcn.workitem.id.x()") => Inst::Tid { dst: dst? },
                    ("i32", "@llvm.amdgcn.workgroup.id.x()") => {
                        Inst::GroupId { dst: dst?, axis: 0 }
                    }
                    ("i32", "@llvm.amdgcn.workgroup.id.y()") => {
                        Inst::GroupId { dst: dst?, axis: 1 }
                    }
                    ("i32", "@llvm.amdgcn.workgroup.id.z()") => {
                        Inst::GroupId { dst: dst?, axis: 2 }
                    }
                    ("void", "@llvm.amdgcn.s.barrier()") if !named => Inst::Barrier,
                    _ => return None,
                }
            }
            "fence" => {
                if cur.next()? != "syncscope(\"workgroup\")"
                    || !matches!(cur.next()?, "release" | "acquire" | "acq_rel" | "seq_cst")
                {
                    return None;
                }
                cur.finish()?;
                Inst::Fence
            }
            "phi" => {
                let ty = parse_ty(&mut cur)?;
                if matches!(ty, Ty::Ptr(_)) {
                    return None;
                }
                let mut incoming = Vec::new();
                loop {
                    cur.expect("[")?;
                    let value = self.operand_of(&mut cur, ty)?;
                    cur.expect(",")?;
                    let pred = self.label(cur.next()?)?;
                    cur.expect("]")?;
                    incoming.push((pred, value));
                    if !cur.eat(",") {
                        break;
                    }
                }
                cur.finish()?;
                return Some(Item::Phi(Phi {
                    dst: dst?,
                    incoming,
                    text: line.to_string(),
                }));
            }
            "br" => {
                if named {
                    return None;
                }
                let term = if cur.eat("label") {
                    Term::Br(self.label(cur.next()?)?)
                } else {
                    let (cty, cond) = self.typed(&mut cur)?;
                    if cty != Ty::I1 {
                        return None;
                    }
                    cur.expect(",")?;
                    cur.expect("label")?;
                    let t = self.label(cur.next()?)?;
                    cur.expect(",")?;
                    cur.expect("label")?;
                    let f = self.label(cur.next()?)?;
                    Term::CondBr(cond, t, f)
                };
                cur.finish()?;
                return Some(Item::Term(term));
            }
            "ret" => {
                cur.expect("void")?;
                cur.finish()?;
                if named {
                    return None;
                }
                return Some(Item::Term(Term::Ret));
            }
            _ => return None,
        };
        Some(Item::Inst(inst))
    }
}
enum Item {
    Phi(Phi),
    Inst(Inst),
    Term(Term),
}

fn is_label(line: &str) -> Option<&str> {
    let name = line.strip_suffix(':')?;
    (!name.is_empty() && !name.contains(char::is_whitespace)).then_some(name)
}

/// Parameter list of a `define` line: `(ptr addrspace(1) %b0, i64 %len0, ...)`.
fn parse_params(text: &str) -> Option<Vec<(Ty, &str)>> {
    let mut out = Vec::new();
    for piece in text.split(',') {
        let mut cur = Cur::new(piece);
        let ty = parse_ty(&mut cur)?;
        let name = cur.next()?.strip_prefix('%')?;
        cur.finish()?;
        out.push((ty, name));
    }
    Some(out)
}
fn classify_param(ty: Ty, name: &str) -> Option<Param> {
    let number = |prefix: &str| name.strip_prefix(prefix)?.parse::<usize>().ok();
    match (ty, name) {
        (Ty::Ptr(1), "fault") => Some(Param::Fault),
        (Ty::I32, "length") => Some(Param::Length),
        (Ty::Ptr(1), _) => number("b").map(Param::Buffer),
        (Ty::I64, _) => number("len").map(Param::Len),
        (Ty::I32 | Ty::F32, _) => number("p").map(Param::Scalar),
        _ => None,
    }
}

fn parse_module(text: &str) -> Result<Kernel, ModelError> {
    let mut lds: Vec<LdsDecl> = Vec::new();
    let mut metadata: HashMap<String, [u32; 3]> = HashMap::new();
    let mut header: Option<Define> = None;
    let mut body: Vec<&str> = Vec::new();
    let mut in_body = false;
    let mut kernel_done = false;
    for raw in text.lines() {
        let line = raw.trim();
        if in_body {
            if line == "}" {
                in_body = false;
                kernel_done = true;
            } else if !line.is_empty() {
                body.push(line);
            }
            continue;
        }
        if line.is_empty()
            || line.starts_with(';')
            || line.starts_with("declare ")
            || line.starts_with("attributes #")
            || line.starts_with("target triple")
            || line.starts_with("target datalayout")
        {
            continue;
        }
        if let Some(rest) = line.strip_prefix("define ") {
            if kernel_done || header.is_some() {
                return Err(unsupported(line));
            }
            header = Some(parse_define(rest).ok_or_else(|| unsupported(line))?);
            in_body = true;
        } else if line.starts_with('@') {
            lds.push(parse_lds(line).ok_or_else(|| unsupported(line))?);
        } else if line.starts_with('!') {
            let (key, dims) = parse_metadata(line).ok_or_else(|| unsupported(line))?;
            metadata.insert(key, dims);
        } else {
            return Err(unsupported(line));
        }
    }
    if in_body {
        return Err(ModelError::Unsupported("kernel body is not closed".into()));
    }
    let (name, params, param_names, reqd) =
        header.ok_or_else(|| ModelError::Unsupported("no amdgpu_kernel definition".into()))?;
    let required_workgroup = match reqd {
        Some(key) => Some(
            *metadata
                .get(&key)
                .ok_or_else(|| ModelError::Unsupported(format!("undefined metadata !{key}")))?,
        ),
        None => None,
    };

    let mut register_names: Vec<String> = param_names.iter().map(|n| format!("%{n}")).collect();
    let mut labels: Vec<&str> = Vec::new();
    for line in &body {
        if let Some(label) = is_label(line) {
            labels.push(label);
        } else if line.starts_with('%') {
            register_names.push(line.split_whitespace().next().unwrap_or("").to_string());
        }
    }
    let mut parser = Parser {
        regs: HashMap::new(),
        labels: HashMap::new(),
        lds: HashMap::new(),
    };
    for (i, decl) in lds.iter().enumerate() {
        parser.lds.insert(&decl.name, (i as u32, decl.words));
    }
    for (slot, name) in register_names.iter().enumerate() {
        if parser.regs.insert(name.as_str(), slot as u32).is_some() {
            return Err(ModelError::Unsupported(format!(
                "value {name} defined twice"
            )));
        }
    }
    let regs = register_names.len();
    for (i, label) in labels.iter().enumerate() {
        if parser.labels.insert(label, i).is_some() {
            return Err(ModelError::Unsupported(format!(
                "label {label} defined twice"
            )));
        }
    }

    let mut blocks: Vec<Block> = Vec::new();
    for line in &body {
        if let Some(label) = is_label(line) {
            blocks.push(Block {
                label: label.to_string(),
                phis: Vec::new(),
                insts: Vec::new(),
                texts: Vec::new(),
                term: None,
            });
            continue;
        }
        let entry = blocks.len() == 1;
        let block = blocks.last_mut().ok_or_else(|| unsupported(line))?;
        if block.term.is_some() {
            return Err(unsupported(line));
        }
        match parser.parse(line).ok_or_else(|| unsupported(line))? {
            Item::Phi(phi) => {
                if !block.insts.is_empty() || entry {
                    return Err(unsupported(line));
                }
                block.phis.push(phi);
            }
            Item::Inst(inst) => {
                block.insts.push(inst);
                block.texts.push((*line).to_string());
            }
            Item::Term(term) => block.term = Some(term),
        }
    }
    if let Some(block) = blocks.iter().find(|b| b.term.is_none()) {
        return Err(ModelError::Unsupported(format!(
            "block {} has no terminator",
            block.label
        )));
    }
    if blocks.is_empty() {
        return Err(ModelError::Unsupported("kernel has no blocks".into()));
    }
    Ok(Kernel {
        name,
        params,
        regs,
        blocks,
        lds,
        required_workgroup,
    })
}

/// Kernel name, classified parameters, parameter names and the `reqd_work_group_size` key.
type Define = (String, Vec<Param>, Vec<String>, Option<String>);

fn parse_define(rest: &str) -> Option<Define> {
    let rest = rest.strip_prefix("amdgpu_kernel void @")?;
    let open = rest.find('(')?;
    let name = rest[..open].to_string();
    let mut depth = 0usize;
    let mut close = None;
    for (i, ch) in rest.char_indices().skip(open) {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close?;
    let mut params = Vec::new();
    let mut names = Vec::new();
    for (ty, pname) in parse_params(&rest[open + 1..close])? {
        params.push(classify_param(ty, pname)?);
        names.push(pname.to_string());
    }
    let mut reqd = None;
    let mut tail = rest[close + 1..].split_whitespace().collect::<Vec<_>>();
    if tail.pop()? != "{" {
        return None;
    }
    let mut it = tail.into_iter();
    while let Some(tok) = it.next() {
        if tok.starts_with('#') {
            continue;
        }
        if tok == "!reqd_work_group_size" {
            reqd = Some(it.next()?.strip_prefix('!')?.to_string());
        } else {
            return None;
        }
    }
    Some((name, params, names, reqd))
}

/// `@name = internal addrspace(3) global [N x i32|float] undef, align 4`
fn parse_lds(line: &str) -> Option<LdsDecl> {
    let mut cur = Cur::new(line);
    let name = cur.next()?.strip_prefix('@')?.to_string();
    cur.expect("=")?;
    cur.expect("internal")?;
    cur.expect("addrspace(3)")?;
    cur.expect("global")?;
    cur.expect("[")?;
    let words = cur.next()?.parse::<usize>().ok()?;
    cur.expect("x")?;
    if !parse_ty(&mut cur)?.word() {
        return None;
    }
    cur.expect("]")?;
    cur.expect("undef")?;
    cur.finish_align()?;
    Some(LdsDecl { name, words })
}

/// `!0 = !{i32 64, i32 1, i32 1}`
fn parse_metadata(line: &str) -> Option<(String, [u32; 3])> {
    let mut cur = Cur::new(line);
    let key = cur.next()?.strip_prefix('!')?.to_string();
    cur.expect("=")?;
    cur.expect("!{i32")?;
    let x = cur.next()?.parse().ok()?;
    cur.expect(",")?;
    cur.expect("i32")?;
    let y = cur.next()?.parse().ok()?;
    cur.expect(",")?;
    cur.expect("i32")?;
    let z = cur.next()?.strip_suffix('}')?.parse().ok()?;
    cur.finish()?;
    Some((key, [x, y, z]))
}

// ---------------------------------------------------------------------------------------------
// Execution
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Read,
    Write,
    Atomic,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Read => "load",
            Self::Write => "store",
            Self::Atomic => "atomic",
        }
    }
    fn conflicts(self, other: Self) -> bool {
        !(self == other && self != Self::Write)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Actor {
    group: u32,
    epoch: u32,
    lane: u32,
}
impl Actor {
    /// Two accesses are unordered unless the same lane made them, or the same workgroup made
    /// them in different barrier epochs.
    fn concurrent(self, other: Self) -> bool {
        if self.group != other.group {
            return true;
        }
        self.epoch == other.epoch && self.lane != other.lane
    }
}
#[derive(Default)]
struct Word {
    reads: Vec<Actor>,
    writes: Vec<Actor>,
    atomics: Vec<Actor>,
}
impl Word {
    fn clear(&mut self) {
        self.reads.clear();
        self.writes.clear();
        self.atomics.clear();
    }
}

#[derive(Default)]
enum Status {
    #[default]
    Running,
    AtBarrier(usize, usize),
    Done,
}
#[derive(Default)]
struct Lane {
    regs: Vec<Val>,
    block: usize,
    pc: usize,
    steps: u64,
    status: Status,
    scratch: Vec<Val>,
}

/// Failure of one instruction, completed with its location by the lane loop.
enum Trap {
    Invalid(&'static str),
    OutOfBounds {
        space: String,
        offset: i64,
    },
    Race {
        space: String,
        word: usize,
        first: RaceAccess,
        second: RaceAccess,
    },
    Unsupported(String),
}

/// First undefined LDS word read in the current scheduling round.
struct Uninit {
    lane: u32,
    region: Region,
    word: usize,
    /// Block and instruction index of the load.
    at: (usize, usize),
}

struct Run<'k> {
    kernel: &'k Kernel,
    template: Vec<Val>,
    globals: Vec<Vec<u32>>,
    global_track: Vec<Vec<Word>>,
    lds: Vec<Vec<u32>>,
    lds_init: Vec<Vec<bool>>,
    lds_track: Vec<Vec<Word>>,
    lanes: Vec<Lane>,
    grid: [u32; 3],
    order: LaneOrder,
    budget: u64,
    group: u32,
    coords: [u32; 3],
    epoch: u32,
    barriers: u64,
    uninit: Option<Uninit>,
    epochs: u64,
}

fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}
fn schedule(order: LaneOrder, salt: u64, n: usize) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).collect();
    match order {
        LaneOrder::Forward => {}
        LaneOrder::Reverse => v.reverse(),
        LaneOrder::Shuffled(seed) => {
            let mut state = seed ^ salt.wrapping_mul(0xD6E8_FEB8_6659_FD93);
            for i in (1..n).rev() {
                let j = (splitmix(&mut state) % (i as u64 + 1)) as usize;
                v.swap(i, j);
            }
        }
    }
    v
}
fn signed(v: u64, bits: u32) -> i64 {
    let shift = 64 - bits;
    ((v << shift) as i64) >> shift
}
fn int(lane: &Lane, op: &Op) -> Result<u64, Trap> {
    match *op {
        Op::Reg(r) => match lane.regs[r as usize] {
            Val::Int(v) => Ok(v),
            Val::Ptr(..) => Err(Trap::Invalid("pointer used as an integer")),
        },
        Op::Imm(Val::Int(v)) => Ok(v),
        Op::Imm(Val::Ptr(..)) => Err(Trap::Invalid("pointer used as an integer")),
    }
}
fn value(lane: &Lane, op: &Op) -> Val {
    match *op {
        Op::Reg(r) => lane.regs[r as usize],
        Op::Imm(v) => v,
    }
}
fn float(lane: &Lane, op: &Op) -> Result<f32, Trap> {
    int(lane, op).map(|b| f32::from_bits(b as u32))
}

impl<'k> Run<'k> {
    fn group_count(&self) -> u64 {
        self.grid.iter().map(|&d| u64::from(d)).product()
    }
    fn set_group(&mut self, linear: u32) {
        self.group = linear;
        let [gx, gy, _] = self.grid;
        self.coords = [
            linear % gx,
            (linear / gx) % gy,
            linear / (gx.saturating_mul(gy)),
        ];
    }
    fn error_context(&self, lane: u32) -> (String, [u32; 3], u32) {
        (self.kernel.name.clone(), self.coords, lane)
    }
    fn complete(&self, lane: u32, instruction: &str, trap: Trap) -> ModelError {
        let (kernel, group, lane) = self.error_context(lane);
        let instruction = instruction.to_string();
        match trap {
            Trap::Invalid(reason) => ModelError::InvalidOperation {
                kernel,
                group,
                lane,
                instruction,
                reason,
            },
            Trap::OutOfBounds { space, offset } => ModelError::OutOfBounds {
                kernel,
                group,
                lane,
                instruction,
                space,
                byte_offset: offset,
            },
            Trap::Race {
                space,
                word,
                first,
                second,
            } => ModelError::Race {
                kernel,
                space,
                word,
                first,
                second,
            },
            Trap::Unsupported(text) => ModelError::Unsupported(text),
        }
    }
    fn describe(&self, region: Region) -> String {
        match region {
            Region::Global(i) if (i as usize) + 1 == self.globals.len() => "the fault word".into(),
            Region::Global(i) => format!("global binding {i}"),
            Region::Lds(i) => format!("lds @{}", self.kernel.lds[i as usize].name),
        }
    }
    /// Decode a pointer for an access of one word; bounds, address space and alignment.
    fn resolve(&self, space: u8, ptr: Val) -> Result<(Region, usize), Trap> {
        let Val::Ptr(region, offset) = ptr else {
            return Err(Trap::Invalid("integer used as a pointer"));
        };
        let (want, len) = match region {
            Region::Global(i) => (1, self.globals[i as usize].len()),
            Region::Lds(i) => (3, self.lds[i as usize].len()),
        };
        if want != space {
            return Err(Trap::Invalid("access through the wrong address space"));
        }
        if offset < 0 || offset % 4 != 0 || (offset / 4) as usize >= len {
            return Err(Trap::OutOfBounds {
                space: self.describe(region),
                offset,
            });
        }
        Ok((region, (offset / 4) as usize))
    }
    fn record(&mut self, region: Region, word: usize, kind: Kind, lane: u32) -> Result<(), Trap> {
        let me = Actor {
            group: self.group,
            epoch: self.epoch,
            lane,
        };
        let slot = match region {
            Region::Global(i) => &mut self.global_track[i as usize][word],
            Region::Lds(i) => &mut self.lds_track[i as usize][word],
        };
        let mut hit = None;
        for (list, other) in [
            (&slot.reads, Kind::Read),
            (&slot.writes, Kind::Write),
            (&slot.atomics, Kind::Atomic),
        ] {
            if kind.conflicts(other)
                && let Some(&found) = list.iter().find(|a| a.concurrent(me))
            {
                hit = Some((found, other));
                break;
            }
        }
        if let Some((found, other)) = hit {
            return Err(Trap::Race {
                space: self.describe(region),
                word,
                first: RaceAccess {
                    group: found.group,
                    lane: found.lane,
                    access: other.name(),
                },
                second: RaceAccess {
                    group: me.group,
                    lane: me.lane,
                    access: kind.name(),
                },
            });
        }
        let list = match kind {
            Kind::Read => &mut slot.reads,
            Kind::Write => &mut slot.writes,
            Kind::Atomic => &mut slot.atomics,
        };
        if list.last() != Some(&me) {
            list.push(me);
        }
        Ok(())
    }
    /// Read one word. An undefined LDS word reads as a fixed pattern and is reported once the
    /// scheduling round ends, so a race on the same word is always reported first and the
    /// verdict does not depend on lane order.
    fn read_word(&mut self, region: Region, word: usize, id: u32, at: (usize, usize)) -> u32 {
        match region {
            Region::Global(i) => self.globals[i as usize][word],
            Region::Lds(i) => {
                if !self.lds_init[i as usize][word] && self.uninit.is_none() {
                    self.uninit = Some(Uninit {
                        lane: id,
                        region,
                        word,
                        at,
                    });
                }
                if self.lds_init[i as usize][word] {
                    self.lds[i as usize][word]
                } else {
                    UNDEFINED_WORD
                }
            }
        }
    }
    fn write_word(&mut self, region: Region, word: usize, v: u32) {
        match region {
            Region::Global(i) => self.globals[i as usize][word] = v,
            Region::Lds(i) => {
                self.lds[i as usize][word] = v;
                self.lds_init[i as usize][word] = true;
            }
        }
    }

    /// Execute one instruction; `true` when the lane stopped at a barrier.
    fn exec(&mut self, id: u32, lane: &mut Lane, inst: &Inst) -> Result<bool, Trap> {
        match *inst {
            Inst::Bin {
                dst,
                op,
                bits,
                ref a,
                ref b,
            } => {
                let (x, y) = (int(lane, a)?, int(lane, b)?);
                let v = match op {
                    BinOp::Add => x.wrapping_add(y),
                    BinOp::Sub => x.wrapping_sub(y),
                    BinOp::Mul => x.wrapping_mul(y),
                    BinOp::And => x & y,
                    BinOp::Or => x | y,
                    BinOp::Xor => x ^ y,
                    BinOp::Shl | BinOp::Lshr if y >= u64::from(bits) => {
                        return Err(Trap::Invalid("shift amount out of range"));
                    }
                    BinOp::Shl => x << y,
                    BinOp::Lshr => x >> y,
                };
                lane.regs[dst as usize] = Val::Int(v & mask(bits));
            }
            Inst::Icmp {
                dst,
                pred,
                bits,
                ref a,
                ref b,
            } => {
                let (x, y) = (int(lane, a)?, int(lane, b)?);
                let (sx, sy) = (signed(x, bits), signed(y, bits));
                let r = match pred {
                    IPred::Eq => x == y,
                    IPred::Ne => x != y,
                    IPred::Ult => x < y,
                    IPred::Ule => x <= y,
                    IPred::Ugt => x > y,
                    IPred::Uge => x >= y,
                    IPred::Slt => sx < sy,
                    IPred::Sle => sx <= sy,
                    IPred::Sgt => sx > sy,
                    IPred::Sge => sx >= sy,
                };
                lane.regs[dst as usize] = Val::Int(u64::from(r));
            }
            Inst::Fbin {
                dst,
                mul,
                ref a,
                ref b,
            } => {
                let (x, y) = (float(lane, a)?, float(lane, b)?);
                // Separate IEEE-754 binary32 operations; Rust never contracts them into an FMA.
                let r = if mul { x * y } else { x + y };
                lane.regs[dst as usize] = Val::Int(u64::from(r.to_bits()));
            }
            Inst::Fcmp {
                dst,
                pred,
                ref a,
                ref b,
            } => {
                let (x, y) = (float(lane, a)?, float(lane, b)?);
                let nan = x.is_nan() || y.is_nan();
                let r = match pred {
                    FPred::Oeq => x == y,
                    FPred::One => !nan && x != y,
                    FPred::Ogt => x > y,
                    FPred::Oge => x >= y,
                    FPred::Olt => x < y,
                    FPred::Ole => x <= y,
                    FPred::Ord => !nan,
                    FPred::Uno => nan,
                    FPred::Ueq => nan || x == y,
                    FPred::Une => nan || x != y,
                    FPred::Ugt => nan || x > y,
                    FPred::Uge => nan || x >= y,
                    FPred::Ult => nan || x < y,
                    FPred::Ule => nan || x <= y,
                };
                lane.regs[dst as usize] = Val::Int(u64::from(r));
            }
            Inst::Select {
                dst,
                ref c,
                ref a,
                ref b,
            } => {
                let pick = if int(lane, c)? & 1 == 1 { a } else { b };
                lane.regs[dst as usize] = value(lane, pick);
            }
            Inst::Move { dst, ref a } => lane.regs[dst as usize] = value(lane, a),
            Inst::Trunc { dst, bits, ref a } => {
                lane.regs[dst as usize] = Val::Int(int(lane, a)? & mask(bits));
            }
            Inst::Gep {
                dst,
                ref base,
                ref index,
                index_bits,
            } => {
                let Val::Ptr(region, offset) = value(lane, base) else {
                    return Err(Trap::Invalid("integer used as a pointer"));
                };
                let idx = signed(int(lane, index)?, index_bits);
                // An overflowing address is parked at a sentinel that no access accepts.
                let moved = idx
                    .checked_mul(4)
                    .and_then(|bytes| offset.checked_add(bytes))
                    .unwrap_or(i64::MIN);
                lane.regs[dst as usize] = Val::Ptr(region, moved);
            }
            Inst::Load {
                dst,
                space,
                ref ptr,
            } => {
                let (region, word) = self.resolve(space, value(lane, ptr))?;
                self.record(region, word, Kind::Read, id)?;
                let v = self.read_word(region, word, id, (lane.block, lane.pc - 1));
                lane.regs[dst as usize] = Val::Int(u64::from(v));
            }
            Inst::Store {
                space,
                ref val,
                ref ptr,
            } => {
                let v = int(lane, val)? as u32;
                let (region, word) = self.resolve(space, value(lane, ptr))?;
                self.record(region, word, Kind::Write, id)?;
                self.write_word(region, word, v);
            }
            Inst::Atomic {
                dst,
                umin,
                ref ptr,
                ref val,
            } => {
                let v = int(lane, val)? as u32;
                let (region, word) = self.resolve(1, value(lane, ptr))?;
                self.record(region, word, Kind::Atomic, id)?;
                let old = self.read_word(region, word, id, (lane.block, lane.pc - 1));
                let new = if umin {
                    old.min(v)
                } else {
                    old.wrapping_add(v)
                };
                self.write_word(region, word, new);
                lane.regs[dst as usize] = Val::Int(u64::from(old));
            }
            Inst::Tid { dst } => lane.regs[dst as usize] = Val::Int(u64::from(id)),
            Inst::GroupId { dst, axis } => {
                lane.regs[dst as usize] = Val::Int(u64::from(self.coords[axis]));
            }
            Inst::Barrier => {
                lane.status = Status::AtBarrier(lane.block, lane.pc - 1);
                return Ok(true);
            }
            Inst::Fence => {}
        }
        Ok(false)
    }

    /// Enter `target`: all of its phis read the values from before the edge.
    fn enter(&self, lane: &mut Lane, target: usize) -> Result<(), Trap> {
        let pred = lane.block;
        let block = &self.kernel.blocks[target];
        if !block.phis.is_empty() {
            lane.scratch.clear();
            for phi in &block.phis {
                let Some((_, op)) = phi.incoming.iter().find(|(p, _)| *p == pred) else {
                    return Err(Trap::Unsupported(format!(
                        "phi without an incoming value for block {}: {}",
                        self.kernel.blocks[pred].label, phi.text
                    )));
                };
                let v = value(lane, op);
                lane.scratch.push(v);
            }
            lane.steps += block.phis.len() as u64;
            for (phi, v) in block.phis.iter().zip(lane.scratch.iter()) {
                lane.regs[phi.dst as usize] = *v;
            }
        }
        lane.block = target;
        lane.pc = 0;
        Ok(())
    }

    /// Run one lane to its next barrier or `ret`.
    fn run_lane(&mut self, id: usize) -> Result<(), ModelError> {
        let mut lane = std::mem::take(&mut self.lanes[id]);
        let result = self.step_lane(id as u32, &mut lane);
        self.lanes[id] = lane;
        result
    }
    fn step_lane(&mut self, id: u32, lane: &mut Lane) -> Result<(), ModelError> {
        let kernel = self.kernel;
        loop {
            lane.steps += 1;
            if lane.steps > self.budget {
                let (kernel, group, lane) = self.error_context(id);
                return Err(ModelError::StepBudget {
                    kernel,
                    group,
                    lane,
                    budget: self.budget,
                });
            }
            let block = &kernel.blocks[lane.block];
            if let Some(inst) = block.insts.get(lane.pc) {
                lane.pc += 1;
                match self.exec(id, lane, inst) {
                    Ok(true) => return Ok(()),
                    Ok(false) => {}
                    Err(trap) => {
                        return Err(self.complete(id, &block.texts[lane.pc - 1], trap));
                    }
                }
                continue;
            }
            let next = match block.term.as_ref().unwrap_or(&Term::Ret) {
                Term::Ret => {
                    lane.status = Status::Done;
                    return Ok(());
                }
                Term::Br(t) => *t,
                Term::CondBr(c, t, f) => match int(lane, c) {
                    Ok(v) if v & 1 == 1 => *t,
                    Ok(_) => *f,
                    Err(trap) => return Err(self.complete(id, "br", trap)),
                },
            };
            if let Err(trap) = self.enter(lane, next) {
                return Err(self.complete(id, "br", trap));
            }
        }
    }

    fn divergence(&self, detail: String) -> ModelError {
        ModelError::BarrierDivergence {
            kernel: self.kernel.name.clone(),
            group: self.coords,
            detail,
        }
    }
    fn site(&self, block: usize, pc: usize) -> String {
        format!("block {} instruction {pc}", self.kernel.blocks[block].label)
    }

    fn run_group(&mut self, linear: u32, workgroup: usize) -> Result<(), ModelError> {
        self.set_group(linear);
        self.epoch = 0;
        self.uninit = None;
        self.epochs += 1;
        for lane in &mut self.lanes {
            lane.regs.clone_from(&self.template);
            lane.block = 0;
            lane.pc = 0;
            lane.steps = 0;
            lane.status = Status::Running;
        }
        for (words, init) in self.lds.iter_mut().zip(&mut self.lds_init) {
            words.fill(0);
            init.fill(false);
        }
        for track in &mut self.lds_track {
            track.iter_mut().for_each(Word::clear);
        }
        loop {
            let salt = (u64::from(linear) << 32) | u64::from(self.epoch);
            for id in schedule(self.order, salt, workgroup) {
                if matches!(self.lanes[id].status, Status::Running) {
                    self.run_lane(id)?;
                }
            }
            if let Some(u) = self.uninit.take() {
                let (kernel, group, lane) = self.error_context(u.lane);
                return Err(ModelError::UninitializedLds {
                    kernel,
                    group,
                    lane,
                    instruction: self.kernel.blocks[u.at.0].texts[u.at.1].clone(),
                    space: self.describe(u.region),
                    word: u.word,
                });
            }
            let exited = self
                .lanes
                .iter()
                .position(|l| matches!(l.status, Status::Done));
            let waiting = self
                .lanes
                .iter()
                .position(|l| matches!(l.status, Status::AtBarrier(..)));
            let Some(waiting) = waiting else {
                return Ok(());
            };
            let Status::AtBarrier(block, pc) = self.lanes[waiting].status else {
                unreachable!("position matched AtBarrier");
            };
            if let Some(exited) = exited {
                return Err(self.divergence(format!(
                    "lane {exited} exited while lane {waiting} waits at the barrier at {}",
                    self.site(block, pc)
                )));
            }
            if let Some(other) = self
                .lanes
                .iter()
                .position(|l| !matches!(l.status, Status::AtBarrier(b, p) if (b, p) == (block, pc)))
            {
                let Status::AtBarrier(b, p) = self.lanes[other].status else {
                    unreachable!("every live lane waits at a barrier");
                };
                return Err(self.divergence(format!(
                    "lane {waiting} waits at {} but lane {other} waits at {}",
                    self.site(block, pc),
                    self.site(b, p)
                )));
            }
            self.epoch += 1;
            self.epochs += 1;
            self.barriers += 1;
            for track in &mut self.lds_track {
                track.iter_mut().for_each(Word::clear);
            }
            for lane in &mut self.lanes {
                lane.status = Status::Running;
            }
        }
    }
}

fn launch_error(text: impl Into<String>) -> ModelError {
    ModelError::Launch(text.into())
}

/// Interpret one kernel launch.
pub fn run(launch: Launch<'_>) -> Result<Outcome, ModelError> {
    let kernel = parse_module(launch.llvm_ir)?;
    let workgroup = launch.workgroup_size;
    if workgroup == 0 || workgroup > MAX_WORKGROUP {
        return Err(launch_error(format!(
            "workgroup size {workgroup} outside 1..={MAX_WORKGROUP}"
        )));
    }
    if let Some(required) = kernel.required_workgroup
        && required != [workgroup, 1, 1]
    {
        return Err(launch_error(format!(
            "kernel requires workgroup size {required:?}, launch gave {workgroup}"
        )));
    }
    let bindings = launch.bindings.len();
    let buffers = kernel
        .params
        .iter()
        .filter(|p| matches!(p, Param::Buffer(_)))
        .count();
    let scalars = kernel
        .params
        .iter()
        .filter(|p| matches!(p, Param::Scalar(_)))
        .count();
    if buffers != bindings {
        return Err(launch_error(format!(
            "kernel has {buffers} buffer parameters, launch gave {bindings} bindings"
        )));
    }
    if scalars != launch.scalars.len() {
        return Err(launch_error(format!(
            "kernel has {scalars} scalar parameters, launch gave {}",
            launch.scalars.len()
        )));
    }
    let mut template = vec![Val::Int(0); kernel.regs];
    for (slot, param) in kernel.params.iter().enumerate() {
        template[slot] = match *param {
            Param::Buffer(n) if n < bindings => Val::Ptr(Region::Global(n as u32), 0),
            Param::Len(n) if n < bindings => Val::Int(launch.bindings[n].len() as u64),
            Param::Scalar(n) if n < scalars => Val::Int(u64::from(launch.scalars[n])),
            Param::Length => Val::Int(u64::from(launch.logical_length)),
            Param::Fault => Val::Ptr(Region::Global(bindings as u32), 0),
            _ => return Err(launch_error("parameter index outside the launch")),
        };
    }
    let mut globals: Vec<Vec<u32>> = launch.bindings.iter().map(Binding::words).collect();
    globals.push(vec![launch.fault]);
    let global_track = globals
        .iter()
        .map(|g| (0..g.len()).map(|_| Word::default()).collect())
        .collect();
    let lds: Vec<Vec<u32>> = kernel.lds.iter().map(|d| vec![0; d.words]).collect();
    let lds_init = kernel.lds.iter().map(|d| vec![false; d.words]).collect();
    let lds_track = kernel
        .lds
        .iter()
        .map(|d| (0..d.words).map(|_| Word::default()).collect())
        .collect();
    let mut state = Run {
        kernel: &kernel,
        template,
        globals,
        global_track,
        lds,
        lds_init,
        lds_track,
        lanes: (0..workgroup).map(|_| Lane::default()).collect(),
        grid: launch.grid,
        order: launch.order,
        budget: launch.step_budget,
        group: 0,
        coords: [0; 3],
        epoch: 0,
        barriers: 0,
        uninit: None,
        epochs: 0,
    };
    let groups = state.group_count();
    if groups > u64::from(u32::MAX) {
        return Err(launch_error("grid exceeds 2^32 workgroups"));
    }
    for slot in schedule(launch.order, 0x9E37, groups as usize) {
        state.run_group(slot as u32, workgroup as usize)?;
    }
    let fault = state.globals.pop().map_or(u32::MAX, |f| f[0]);
    let out = launch
        .bindings
        .iter()
        .zip(&state.globals)
        .map(|(original, words)| original.like(words))
        .collect();
    Ok(Outcome {
        bindings: out,
        fault,
        barriers_released: state.barriers,
        epochs: state.epochs,
    })
}

/// Per-pass statistics of [`run_program`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassStats {
    /// Index of the kernel the pass ran.
    pub kernel: usize,
    pub barriers_released: u64,
    pub epochs: u64,
}

/// Result of a whole sealed program.
#[derive(Clone, Debug, PartialEq)]
pub struct ProgramOutcome {
    /// Every resource after the last pass, in `AmdProgram::resources` order.
    pub resources: Vec<Binding>,
    /// Final fault word shared by every pass; starts at `u32::MAX`.
    pub fault: u32,
    pub passes: Vec<PassStats>,
}

fn scalar_bits(scalar: Scalar) -> u32 {
    match scalar {
        Scalar::F32(v) => v.to_bits(),
        Scalar::I32(v) => v as u32,
        Scalar::U32(v) => v,
        Scalar::Bool(v) => u32::from(v),
    }
}

/// Execute the sealed passes of `program` in order over `resources` (inputs, then output, then
/// scratch, exactly as [`AmdProgram::resources`]). All passes share one fault word that starts
/// at `u32::MAX`, as the CUDA and HIP runtimes' private fault allocation does. A program without
/// passes returns its resources unchanged.
pub fn run_program(
    program: &AmdProgram,
    mut resources: Vec<Binding>,
    order: LaneOrder,
) -> Result<ProgramOutcome, ModelError> {
    if resources.len() != program.resources().len() {
        return Err(launch_error(format!(
            "program has {} resources, caller gave {}",
            program.resources().len(),
            resources.len()
        )));
    }
    for (i, (given, declared)) in resources.iter().zip(program.resources()).enumerate() {
        let matches_type = matches!(
            (given, declared.element),
            (Binding::U32(_), GpuType::U32) | (Binding::F32(_), GpuType::F32)
        );
        if !matches_type || given.len() != declared.elements as usize {
            return Err(launch_error(format!(
                "resource {i} must be {} elements of {:?}",
                declared.elements, declared.element
            )));
        }
    }
    let mut fault = u32::MAX;
    let mut stats = Vec::new();
    for pass in program.passes() {
        let kernel = program
            .kernels()
            .get(pass.kernel)
            .ok_or_else(|| launch_error("pass names a kernel outside the program"))?;
        let mut ids = pass.bindings.clone();
        ids.sort_unstable();
        if ids.windows(2).any(|w| w[0] == w[1]) {
            return Err(launch_error("pass binds one resource twice"));
        }
        let mut bindings = Vec::with_capacity(pass.bindings.len());
        for &id in &pass.bindings {
            bindings.push(
                resources
                    .get(id as usize)
                    .ok_or_else(|| launch_error("pass binds a resource outside the program"))?
                    .clone(),
            );
        }
        let mut launch = Launch::new(
            kernel.artifact.llvm_ir(),
            pass.grid,
            kernel.artifact.workgroup_size(),
            bindings,
        );
        launch.scalars = pass.scalars.iter().copied().map(scalar_bits).collect();
        launch.logical_length = pass.logical_length;
        launch.fault = fault;
        launch.order = order;
        let outcome = run(launch)?;
        fault = outcome.fault;
        for (&id, binding) in pass.bindings.iter().zip(outcome.bindings) {
            resources[id as usize] = binding;
        }
        stats.push(PassStats {
            kernel: pass.kernel,
            barriers_released: outcome.barriers_released,
            epochs: outcome.epochs,
        });
    }
    Ok(ProgramOutcome {
        resources,
        fault,
        passes: stats,
    })
}
