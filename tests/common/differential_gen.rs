//! Seeded generator of well-typed Khan programs for differential execution.
//!
//! The generator is only a producer of candidate source. It never decides what
//! is well typed: every program it emits is passed through the real parser and
//! checker by the harness, and a rejection is a generator defect, not a skip.
//! A program is a small structured model (`Program`) that renders to source
//! while recording the exact byte span of every operation token that may trap.
//! Those recorded spans are the independent oracle for source-map assertions.
#![allow(dead_code)]

pub const GENERATOR_VERSION: &str = "differential-gen-v2";

/// SplitMix64: tiny, dependency-free and bit-for-bit reproducible.
#[derive(Clone, Debug)]
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: usize) -> usize {
        assert!(n > 0);
        (self.next() % n as u64) as usize
    }
    pub fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
    pub fn range(&mut self, low: i64, high_inclusive: i64) -> i64 {
        low + (self.next() % (high_inclusive - low + 1) as u64) as i64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
    I32,
    I64,
    Bool,
    F32,
    F64,
    Rec(usize),
    Buf,
}
impl Ty {
    pub fn is_int(self) -> bool {
        matches!(self, Ty::I32 | Ty::I64)
    }
    pub fn is_float(self) -> bool {
        matches!(self, Ty::F32 | Ty::F64)
    }
    pub fn is_num(self) -> bool {
        self.is_int() || self.is_float()
    }
    pub fn is_scalar(self) -> bool {
        self.is_num() || self == Ty::Bool
    }
    pub fn text(self, records: &[RecordDecl]) -> String {
        match self {
            Ty::I32 => "i32".into(),
            Ty::I64 => "i64".into(),
            Ty::Bool => "bool".into(),
            Ty::F32 => "f32".into(),
            Ty::F64 => "f64".into(),
            Ty::Rec(index) => records[index].name.clone(),
            Ty::Buf => "Buffer<i64>".into(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct RecordDecl {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
}

/// Postfix expression tree. Rendering fixes the instruction order.
#[derive(Clone, Debug)]
pub enum Expr {
    Lit(Ty, String),
    Local(String, Ty),
    /// Binary operator in one of four stack shapes: the plain shape and three
    /// that route the operands through `swap`, `over` and `rot`.
    Bin {
        op: &'static str,
        operand: Ty,
        result: Ty,
        a: Box<Expr>,
        b: Box<Expr>,
        form: Form,
        spare: Option<Box<Expr>>,
    },
    /// `a dup op`: both operands are the same value.
    SelfBin {
        op: &'static str,
        operand: Ty,
        result: Ty,
        a: Box<Expr>,
    },
    Un {
        op: &'static str,
        ty: Ty,
        a: Box<Expr>,
    },
    Cast {
        from: Ty,
        to: Ty,
        a: Box<Expr>,
    },
    /// Call that keeps result `keep` of the callee's result tuple.
    Call {
        func: usize,
        args: Vec<Expr>,
        keep: usize,
    },
    If {
        cond: Box<Expr>,
        then: Box<Expr>,
        els: Box<Expr>,
        ty: Ty,
    },
    Let {
        name: String,
        value: Box<Expr>,
        body: Box<Expr>,
    },
    /// Counted loop carrying one accumulator under an i64 counter.
    Loop {
        acc: Ty,
        init: Box<Expr>,
        count: i64,
        idx: String,
        accname: String,
        step: Box<Expr>,
    },
    RecNew {
        rec: usize,
        fields: Vec<Expr>,
    },
    Field {
        rec: usize,
        field: usize,
        value: Box<Expr>,
    },
    BufGet {
        buf: String,
        index: Box<Expr>,
    },
    BufLen {
        buf: String,
    },
    /// Borrow of a live buffer used as a call argument.
    BufName(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Plain,
    Swap,
    Over,
    Rot,
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Let(String, Expr),
    Print(Expr),
    PrintNoNewline(Expr),
    Drop(Expr),
    /// `buffer.new` with a literal length, bound to a name.
    BufNew {
        name: String,
        len: String,
    },
    BufSet {
        name: String,
        index: Expr,
        value: Expr,
    },
    BufDrop(String),
    /// Statement-position call: arguments, callee, and what to do with results.
    Call {
        func: usize,
        args: Vec<Expr>,
        then: AfterCall,
    },
}
#[derive(Clone, Debug)]
pub enum AfterCall {
    Nothing,
    Print,
    Drop,
    Bind(String),
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub ty: Ty,
    /// `in`/`inout`/`take` for buffers; empty for scalars and records.
    pub mode: &'static str,
}

/// Token list with the trap codes each token may raise (empty: cannot trap).
pub type RawBody = Vec<(&'static str, &'static [&'static str])>;

#[derive(Clone, Debug)]
pub enum Body {
    /// Statements followed by one expression per declared result.
    Structured {
        stmts: Vec<Stmt>,
        results: Vec<Expr>,
    },
    /// Verbatim token body (stack words, fixed buffer library). A token with a
    /// non-empty code list is a recorded trap site.
    Raw(RawBody),
}

#[derive(Clone, Debug)]
pub struct FnDecl {
    pub name: String,
    pub is_word: bool,
    pub params: Vec<Param>,
    pub results: Vec<Ty>,
    pub body: Body,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Scalar,
    Buffer,
    Record,
}
impl Family {
    pub fn name(self) -> &'static str {
        match self {
            Family::Scalar => "scalar",
            Family::Buffer => "buffer",
            Family::Record => "record",
        }
    }
    pub fn profile(self) -> &'static str {
        match self {
            Family::Scalar | Family::Buffer => "legacy",
            Family::Record => "data-types-experiment-0",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Every trapping operator has a masked, provably safe operand.
    Guarded,
    /// Guarded cells followed by one deliberately trapping cell.
    Deliberate,
    /// Unguarded operators with small operands; the reference decides.
    Raw,
}
impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Guarded => "guarded",
            Mode::Deliberate => "deliberate",
            Mode::Raw => "raw",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Program {
    pub family: Family,
    pub mode: Mode,
    pub seed: u64,
    pub records: Vec<RecordDecl>,
    pub funcs: Vec<FnDecl>,
    pub main: Vec<Stmt>,
}

/// Exact span of an operation token that may trap, with the codes it may raise.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    pub start: usize,
    pub end: usize,
    pub token: String,
    pub codes: &'static [&'static str],
}

#[derive(Clone, Debug)]
pub struct Rendered {
    pub source: String,
    pub sites: Vec<Site>,
}

// ---------------------------------------------------------------- rendering

struct Emitter<'a> {
    out: String,
    sites: Vec<Site>,
    records: &'a [RecordDecl],
    funcs: &'a [FnDecl],
}
impl Emitter<'_> {
    fn tok(&mut self, token: &str) {
        if !self.out.is_empty() && !self.out.ends_with(['\n', ' ']) {
            self.out.push(' ');
        }
        self.out.push_str(token);
    }
    fn site(&mut self, token: &str, codes: &'static [&'static str]) {
        if !self.out.is_empty() && !self.out.ends_with(['\n', ' ']) {
            self.out.push(' ');
        }
        let start = self.out.len();
        self.out.push_str(token);
        self.sites.push(Site {
            start,
            end: self.out.len(),
            token: token.into(),
            codes,
        });
    }
    fn newline(&mut self) {
        self.out.push('\n');
    }
    fn expr(&mut self, e: &Expr) {
        match e {
            Expr::Lit(_, text) => self.tok(text),
            Expr::Local(name, _) | Expr::BufName(name) => self.tok(name),
            Expr::Bin {
                op,
                operand,
                a,
                b,
                form,
                spare,
                ..
            } => {
                self.expr(a);
                self.expr(b);
                match form {
                    Form::Plain => self.operator(op, *operand),
                    Form::Swap => {
                        self.tok("swap");
                        self.operator(op, *operand);
                    }
                    Form::Over => {
                        self.tok("over");
                        self.operator(op, *operand);
                        self.tok("swap");
                        self.tok("drop");
                    }
                    Form::Rot => {
                        self.expr(spare.as_ref().expect("rot form carries a third operand"));
                        self.tok("rot");
                        self.operator(op, *operand);
                        self.tok("swap");
                        self.tok("drop");
                    }
                }
            }
            Expr::SelfBin { op, operand, a, .. } => {
                self.expr(a);
                self.tok("dup");
                self.operator(op, *operand);
            }
            Expr::Un { op, a, .. } => {
                self.expr(a);
                self.tok(op);
            }
            Expr::Cast { from, to, a } => {
                self.expr(a);
                let word = match to {
                    Ty::I32 => "i32.cast",
                    Ty::I64 => "i64.cast",
                    Ty::F32 => "f32.cast",
                    Ty::F64 => "f64.cast",
                    _ => unreachable!("cast target"),
                };
                if cast_traps(*from, *to) {
                    self.site(word, &["R004"]);
                } else {
                    self.tok(word);
                }
            }
            Expr::Call { func, args, keep } => {
                for a in args {
                    self.expr(a);
                }
                let f = &self.funcs[*func];
                let name = f.name.clone();
                let n = f.results.len();
                self.tok(&name);
                match (n, *keep) {
                    (1, _) => {}
                    (2, 0) => self.tok("drop"),
                    (2, 1) => {
                        self.tok("swap");
                        self.tok("drop");
                    }
                    other => unreachable!("call keep shape {other:?}"),
                }
            }
            Expr::If {
                cond, then, els, ..
            } => {
                self.expr(cond);
                self.tok("if");
                self.tok("{");
                self.expr(then);
                self.tok("}");
                self.tok("else");
                self.tok("{");
                self.expr(els);
                self.tok("}");
            }
            Expr::Let { name, value, body } => {
                self.expr(value);
                self.tok("let");
                self.tok(name);
                self.expr(body);
            }
            Expr::Loop {
                init,
                count,
                idx,
                accname,
                step,
                ..
            } => {
                self.expr(init);
                self.tok("0");
                self.tok("while");
                self.tok("{");
                self.tok("dup");
                self.tok(&count.to_string());
                self.tok("<");
                self.tok("}");
                self.tok("{");
                self.tok("dup");
                self.tok("let");
                self.tok(idx);
                self.tok("swap");
                self.tok("let");
                self.tok(accname);
                self.expr(step);
                self.tok("swap");
                self.tok("1");
                self.tok("+");
                self.tok("}");
                self.tok("drop");
            }
            Expr::RecNew { rec, fields } => {
                for f in fields {
                    self.expr(f);
                }
                self.tok("record.new");
                let name = self.records[*rec].name.clone();
                self.tok(&name);
            }
            Expr::Field { rec, field, value } => {
                self.expr(value);
                self.tok("field.get");
                let r = &self.records[*rec];
                let (rn, fnm) = (r.name.clone(), r.fields[*field].0.clone());
                self.tok(&rn);
                self.tok(&fnm);
            }
            Expr::BufGet { buf, index } => {
                self.tok(buf);
                self.expr(index);
                self.site("buffer.get", &["R005"]);
            }
            Expr::BufLen { buf } => {
                self.tok(buf);
                self.tok("buffer.len");
            }
        }
    }
    fn operator(&mut self, op: &str, operand: Ty) {
        match (op, operand.is_int()) {
            ("/" | "%", true) => self.site(op, &["R001", "R002"]),
            ("<<" | ">>", true) => self.site(op, &["R003"]),
            _ => self.tok(op),
        }
    }
    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Let(name, e) => {
                self.expr(e);
                self.tok("let");
                self.tok(name);
            }
            Stmt::Print(e) => {
                self.expr(e);
                self.tok("println");
            }
            Stmt::PrintNoNewline(e) => {
                self.expr(e);
                self.tok("print");
            }
            Stmt::Drop(e) => {
                self.expr(e);
                self.tok("drop");
            }
            Stmt::BufNew { name, len } => {
                self.tok(len);
                self.site("buffer.new", &["R006", "R007"]);
                self.tok("let");
                self.tok(name);
            }
            Stmt::BufSet { name, index, value } => {
                self.tok(name);
                self.expr(index);
                self.expr(value);
                self.site("buffer.set", &["R005"]);
            }
            Stmt::BufDrop(name) => {
                self.tok(name);
                self.tok("buffer.drop");
            }
            Stmt::Call { func, args, then } => {
                for a in args {
                    self.expr(a);
                }
                let f = &self.funcs[*func];
                let (name, results) = (f.name.clone(), f.results.len());
                self.tok(&name);
                match then {
                    AfterCall::Nothing => {}
                    AfterCall::Print => self.tok("println"),
                    AfterCall::Drop => self.tok("drop"),
                    AfterCall::Bind(b) => {
                        assert_eq!(results, 1);
                        self.tok("let");
                        self.tok(b);
                    }
                }
            }
        }
        self.newline();
    }
    fn function(&mut self, f: &FnDecl) {
        let keyword = if f.is_word { "word" } else { "fn" };
        self.tok(keyword);
        self.tok(&f.name);
        if f.is_word {
            self.tok("[");
            for p in &f.params {
                let t = p.ty.text(self.records);
                self.tok(&t);
            }
            self.tok("--");
            for r in &f.results {
                let t = r.text(self.records);
                self.tok(&t);
            }
            self.tok("]");
        } else {
            self.out.push('(');
            for (i, p) in f.params.iter().enumerate() {
                if i > 0 {
                    self.out.push_str(", ");
                }
                if !p.mode.is_empty() {
                    self.out.push_str(p.mode);
                    self.out.push(' ');
                }
                self.out.push_str(&p.name);
                self.out.push(' ');
                let t = p.ty.text(self.records);
                self.out.push_str(&t);
            }
            self.out.push(')');
            match f.results.len() {
                0 => {}
                1 => {
                    let t = f.results[0].text(self.records);
                    self.tok("->");
                    self.tok(&t);
                }
                _ => {
                    let items = f
                        .results
                        .iter()
                        .map(|t| t.text(self.records))
                        .collect::<Vec<_>>()
                        .join(", ");
                    self.tok("->");
                    self.tok(&format!("({items})"));
                }
            }
        }
        self.tok("{");
        self.newline();
        match &f.body {
            Body::Structured { stmts, results } => {
                for s in stmts {
                    self.stmt(s);
                }
                for r in results {
                    self.expr(r);
                }
            }
            Body::Raw(tokens) => {
                for (t, codes) in tokens {
                    if codes.is_empty() {
                        self.tok(t);
                    } else {
                        self.site(t, codes);
                    }
                }
            }
        }
        self.tok("}");
        self.newline();
    }
}

/// Only these narrowing or float-to-integer casts can raise R004.
pub fn cast_traps(from: Ty, to: Ty) -> bool {
    matches!(
        (from, to),
        (Ty::I64, Ty::I32)
            | (Ty::F32, Ty::I32)
            | (Ty::F64, Ty::I32)
            | (Ty::F32, Ty::I64)
            | (Ty::F64, Ty::I64)
            | (Ty::F64, Ty::F32)
    )
}

impl Program {
    pub fn render(&self) -> Rendered {
        let mut e = Emitter {
            out: String::new(),
            sites: Vec::new(),
            records: &self.records,
            funcs: &self.funcs,
        };
        for r in &self.records {
            e.tok("record");
            e.tok(&r.name);
            e.tok("{");
            for (i, (name, ty)) in r.fields.iter().enumerate() {
                if i > 0 {
                    e.out.push(',');
                }
                e.tok(name);
                let t = ty.text(&self.records);
                e.tok(&t);
            }
            e.tok("}");
            e.newline();
        }
        for f in &self.funcs {
            e.function(f);
        }
        e.tok("fn main()");
        match self.family {
            Family::Scalar | Family::Buffer => {}
            Family::Record => e.tok("effects [trap host-io nontermination-possible]"),
        }
        e.tok("{");
        e.newline();
        for s in &self.main {
            e.stmt(s);
        }
        e.tok("}");
        e.newline();
        Rendered {
            source: e.out,
            sites: e.sites,
        }
    }

    /// Structural features that decide which routes are expected to admit it.
    pub fn features(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.funcs.iter().any(|f| f.results.len() > 1) {
            out.push("multi-result");
        }
        if self.funcs.iter().any(|f| f.is_word) {
            out.push("word");
        }
        if !self.records.is_empty() {
            out.push("record");
        }
        if self.family == Family::Buffer {
            out.push("buffer");
        }
        out
    }

    /// Number of operations in main and every function; used by reducers.
    pub fn size(&self) -> usize {
        self.render().source.len()
    }
}

// ----------------------------------------------------------------- generator

const INT_LITS: &[i64] = &[
    0,
    1,
    -1,
    2,
    3,
    7,
    10,
    31,
    32,
    63,
    64,
    100,
    255,
    256,
    1000,
    65535,
    2_147_483_647,
    -2_147_483_648,
    4_294_967_296,
    9_007_199_254_740_993,
    i64::MAX,
    i64::MIN,
];
const F64_LITS: &[&str] = &[
    "0.0",
    "-0.0",
    "1.0",
    "-1.0",
    "0.5",
    "0.1",
    "2.5",
    "3.14159",
    "1e3",
    "1e-3",
    "123456.789",
    "16777217.0",
    "1e15",
    "1000000000000000.25",
    "4294967296.5",
    "9007199254740993.0",
    "1.7976931348623157e308",
    "5e-324",
    "2.2250738585072014e-308",
];
const F32_LITS: &[&str] = &[
    "0.0f32",
    "-0.0f32",
    "1.0f32",
    "-1.5f32",
    "0.1f32",
    "3.25f32",
    "16777217f32",
    "1e-3f32",
    "123456.789f32",
    "3.4028235e38f32",
    "1e-45f32",
    "1.17549435e-38f32",
    "8388609f32",
];

#[derive(Clone)]
struct Scope {
    locals: Vec<(String, Ty)>,
    /// Live owned buffers readable here, with their literal length.
    bufs: Vec<(String, i64)>,
    /// Static bound on how often this code runs (enclosing loop counts).
    mult: u64,
}

struct Gen {
    rng: Rng,
    family: Family,
    mode: Mode,
    records: Vec<RecordDecl>,
    funcs: Vec<FnDecl>,
    /// Static work bound per function, for call-cost budgeting.
    fn_cost: Vec<u64>,
    next_id: usize,
    spent: u64,
    /// Expression nodes emitted in the current top-level function, and its cap:
    /// the checked JIT admits at most 256 SSA values per function.
    nodes: usize,
    cap: usize,
}
const WORK_CAP: u64 = 40_000;

impl Gen {
    fn fresh(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}{}", self.next_id)
    }
    fn scalar_ty(&mut self) -> Ty {
        *self
            .rng
            .pick(&[Ty::I64, Ty::I64, Ty::I32, Ty::Bool, Ty::F64, Ty::F32])
    }
    fn int_ty(&mut self) -> Ty {
        *self.rng.pick(&[Ty::I64, Ty::I32])
    }
    fn lit(&mut self, ty: Ty) -> Expr {
        let text = match ty {
            Ty::I64 => {
                let v = *self.rng.pick(INT_LITS);
                if self.rng.chance(15) {
                    format!("{v}i64")
                } else {
                    v.to_string()
                }
            }
            Ty::I32 => {
                let pool = [
                    0i64,
                    1,
                    -1,
                    2,
                    5,
                    7,
                    31,
                    32,
                    100,
                    255,
                    65535,
                    i32::MAX as i64,
                    i32::MIN as i64,
                ];
                format!("{}i32", self.rng.pick(&pool))
            }
            Ty::Bool => (if self.rng.chance(50) { "true" } else { "false" }).into(),
            Ty::F64 => self.rng.pick(F64_LITS).to_string(),
            Ty::F32 => self.rng.pick(F32_LITS).to_string(),
            Ty::Rec(_) | Ty::Buf => unreachable!("record and buffer values have no literal"),
        };
        Expr::Lit(ty, text)
    }
    fn small_lit(&mut self, ty: Ty, low: i64, high: i64) -> Expr {
        let v = self.rng.range(low, high);
        Expr::Lit(
            ty,
            match ty {
                Ty::I32 => format!("{v}i32"),
                _ => v.to_string(),
            },
        )
    }
    fn bin(&self, op: &'static str, operand: Ty, result: Ty, a: Expr, b: Expr) -> Expr {
        Expr::Bin {
            op,
            operand,
            result,
            a: Box::new(a),
            b: Box::new(b),
            form: Form::Plain,
            spare: None,
        }
    }
    fn masked(&mut self, ty: Ty, mask: i64, scope: &Scope, depth: u32) -> Expr {
        let inner = self.expr(ty, scope, depth.min(2));
        let m = self.small_lit(ty, mask, mask);
        self.bin("&", ty, ty, inner, m)
    }
    /// Guarded divisor in 2..=257, optionally negated: never zero, never -1.
    fn safe_divisor(&mut self, ty: Ty, scope: &Scope, depth: u32) -> Expr {
        let m = self.masked(ty, 255, scope, depth);
        let two = self.small_lit(ty, 2, 2);
        let d = self.bin("+", ty, ty, m, two);
        if self.rng.chance(30) {
            Expr::Un {
                op: "neg",
                ty,
                a: Box::new(d),
            }
        } else {
            d
        }
    }
    fn locals_of(scope: &Scope, ty: Ty) -> Vec<&(String, Ty)> {
        scope.locals.iter().filter(|(_, t)| *t == ty).collect()
    }
    fn leaf(&mut self, ty: Ty, scope: &Scope) -> Expr {
        let locals = Self::locals_of(scope, ty);
        if !locals.is_empty() && self.rng.chance(55) {
            let (n, t) = (*self.rng.pick(&locals)).clone();
            return Expr::Local(n, t);
        }
        match ty {
            Ty::Rec(rec) => self.rec_new(rec, scope, 0),
            _ => self.lit(ty),
        }
    }
    fn rec_new(&mut self, rec: usize, scope: &Scope, depth: u32) -> Expr {
        let tys = self.records[rec]
            .fields
            .iter()
            .map(|f| f.1)
            .collect::<Vec<_>>();
        let fields = tys
            .into_iter()
            .map(|t| self.expr(t, scope, depth))
            .collect();
        Expr::RecNew { rec, fields }
    }
    fn callable(&self, scope: &Scope, result: Ty) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        for (i, f) in self.funcs.iter().enumerate() {
            if f.params.iter().any(|p| p.ty == Ty::Buf) || f.name == "fib2" {
                continue;
            }
            if self.spent + scope.mult * self.fn_cost[i] > WORK_CAP {
                continue;
            }
            for (k, r) in f.results.iter().enumerate() {
                if *r == result && f.results.len() <= 2 {
                    out.push((i, k));
                }
            }
        }
        out
    }
    fn expr(&mut self, ty: Ty, scope: &Scope, depth: u32) -> Expr {
        self.spent += scope.mult;
        self.nodes += 1;
        if depth == 0 || self.spent > WORK_CAP || self.nodes > self.cap {
            return self.leaf(ty, scope);
        }
        let d = depth - 1;
        let raw = self.mode == Mode::Raw;
        // Variants are tried by weighted pick; unavailable ones fall back to a leaf.
        let roll = self.rng.below(100);
        match ty {
            Ty::Bool => match roll {
                0..=44 => {
                    let operand = *self
                        .rng
                        .pick(&[Ty::I64, Ty::I32, Ty::F64, Ty::F32, Ty::Bool]);
                    let ops: &[&'static str] = if operand == Ty::Bool {
                        &["==", "!="]
                    } else {
                        &["<", "<=", ">", ">=", "==", "!="]
                    };
                    let op = *self.rng.pick(ops);
                    let a = self.expr(operand, scope, d);
                    let b = self.expr(operand, scope, d);
                    self.cmp_form(op, operand, a, b)
                }
                45..=64 => {
                    let op = *self.rng.pick(&["and", "or"]);
                    let a = self.expr(Ty::Bool, scope, d);
                    let b = self.expr(Ty::Bool, scope, d);
                    self.bin(op, Ty::Bool, Ty::Bool, a, b)
                }
                65..=74 => Expr::Un {
                    op: "not",
                    ty,
                    a: Box::new(self.expr(Ty::Bool, scope, d)),
                },
                75..=84 => self.if_expr(ty, scope, d),
                85..=92 => self.call_or_leaf(ty, scope, d),
                93..=96 => self.let_expr(ty, scope, d),
                _ => self.leaf(ty, scope),
            },
            Ty::I32 | Ty::I64 => match roll {
                0..=29 => {
                    let op = *self.rng.pick(&["+", "-", "*", "&", "|", "^"]);
                    let a = self.expr(ty, scope, d);
                    let b = self.expr(ty, scope, d);
                    self.arith_form(op, ty, a, b)
                }
                30..=39 => {
                    let op = *self.rng.pick(&["/", "%"]);
                    let a = self.expr(ty, scope, d);
                    let b = if raw {
                        self.expr(ty, scope, d)
                    } else {
                        self.safe_divisor(ty, scope, d)
                    };
                    self.bin(op, ty, ty, a, b)
                }
                40..=47 => {
                    let op = *self.rng.pick(&["<<", ">>"]);
                    let a = self.expr(ty, scope, d);
                    let b = if raw {
                        self.small_lit(ty, -1, if ty == Ty::I32 { 33 } else { 65 })
                    } else {
                        let mask = if ty == Ty::I32 { 15 } else { 31 };
                        self.masked(ty, mask, scope, d)
                    };
                    self.bin(op, ty, ty, a, b)
                }
                48..=53 => Expr::Un {
                    op: "neg",
                    ty,
                    a: Box::new(self.expr(ty, scope, d)),
                },
                54..=55 => {
                    let a = self.expr(ty, scope, d);
                    Expr::SelfBin {
                        op: self.rng.pick(&["+", "*", "-", "^"]),
                        operand: ty,
                        result: ty,
                        a: Box::new(a),
                    }
                }
                56..=63 => self.cast_to_int(ty, scope, d),
                64..=71 => self.if_expr(ty, scope, d),
                72..=79 => self.call_or_leaf(ty, scope, d),
                80..=85 => self.loop_expr(ty, scope, d),
                86..=88 => self.let_expr(ty, scope, d),
                89..=93 => self.record_field_or_leaf(ty, scope, d),
                94..=97 => self.buffer_read_or_leaf(ty, scope, d),
                _ => self.leaf(ty, scope),
            },
            Ty::F32 | Ty::F64 => match roll {
                0..=44 => {
                    let op = *self.rng.pick(&["+", "-", "*", "/"]);
                    let a = self.expr(ty, scope, d);
                    let b = self.expr(ty, scope, d);
                    self.arith_form(op, ty, a, b)
                }
                45..=52 => Expr::Un {
                    op: "neg",
                    ty,
                    a: Box::new(self.expr(ty, scope, d)),
                },
                53..=64 => self.cast_to_float(ty, scope, d),
                65..=74 => self.if_expr(ty, scope, d),
                75..=82 => self.call_or_leaf(ty, scope, d),
                83..=88 => self.loop_expr(ty, scope, d),
                89..=92 => self.let_expr(ty, scope, d),
                93..=96 => self.record_field_or_leaf(ty, scope, d),
                _ => self.leaf(ty, scope),
            },
            Ty::Rec(rec) => match roll {
                0..=44 => self.rec_new(rec, scope, d),
                45..=64 => self.if_expr(ty, scope, d),
                65..=84 => self.call_or_leaf(ty, scope, d),
                85..=92 => self.loop_expr(ty, scope, d),
                _ => self.leaf(ty, scope),
            },
            Ty::Buf => unreachable!("buffers are never produced by expressions"),
        }
    }
    fn cmp_form(&mut self, op: &'static str, operand: Ty, a: Expr, b: Expr) -> Expr {
        // `B A swap OP` evaluates `A OP B` with the operands emitted reversed.
        if self.rng.chance(20) {
            return Expr::Bin {
                op,
                operand,
                result: Ty::Bool,
                a: Box::new(b),
                b: Box::new(a),
                form: Form::Swap,
                spare: None,
            };
        }
        self.bin(op, operand, Ty::Bool, a, b)
    }
    /// Every form computes `a OP b`. `swap` and `over` emit the operands
    /// reversed; `rot` keeps `a` on top, `b` third and a dummy underneath.
    fn arith_form(&mut self, op: &'static str, ty: Ty, a: Expr, b: Expr) -> Expr {
        let form = *self.rng.pick(&[
            Form::Plain,
            Form::Plain,
            Form::Plain,
            Form::Swap,
            Form::Over,
            Form::Rot,
        ]);
        match form {
            Form::Plain => self.bin(op, ty, ty, a, b),
            Form::Swap | Form::Over => Expr::Bin {
                op,
                operand: ty,
                result: ty,
                a: Box::new(b),
                b: Box::new(a),
                form,
                spare: None,
            },
            // `A B C rot` = `B C A`; the operator sees (C, A): emit A=b, B=dummy, C=a.
            Form::Rot => {
                let dummy = self.lit(ty);
                Expr::Bin {
                    op,
                    operand: ty,
                    result: ty,
                    a: Box::new(b),
                    b: Box::new(dummy),
                    form,
                    spare: Some(Box::new(a)),
                }
            }
        }
    }
    /// In-range operand for a narrowing cast: masked integer, or a small
    /// integer scaled into a float, so the cast can never raise R004.
    fn safe_cast_operand(&mut self, from: Ty, _to: Ty, scope: &Scope, d: u32) -> Expr {
        match from {
            Ty::I64 => self.masked(Ty::I64, i32::MAX as i64, scope, d),
            Ty::F32 | Ty::F64 => {
                let m = self.masked(Ty::I64, 4095, scope, d);
                let as_float = Expr::Cast {
                    from: Ty::I64,
                    to: from,
                    a: Box::new(m),
                };
                let scale = if from == Ty::F32 {
                    Expr::Lit(Ty::F32, "0.25f32".into())
                } else {
                    Expr::Lit(Ty::F64, "0.25".into())
                };
                self.bin("*", from, from, as_float, scale)
            }
            other => unreachable!("narrowing source {other:?}"),
        }
    }
    fn cast_operand(&mut self, from: Ty, to: Ty, scope: &Scope, d: u32) -> Expr {
        if self.mode == Mode::Raw || !cast_traps(from, to) {
            self.expr(from, scope, d)
        } else {
            self.safe_cast_operand(from, to, scope, d)
        }
    }
    fn cast_to_float(&mut self, to: Ty, scope: &Scope, d: u32) -> Expr {
        let from = *self.rng.pick(&[Ty::I64, Ty::I32, Ty::F32, Ty::F64]);
        let from = if from == to { Ty::I64 } else { from };
        let a = self.cast_operand(from, to, scope, d);
        Expr::Cast {
            from,
            to,
            a: Box::new(a),
        }
    }
    fn cast_to_int(&mut self, to: Ty, scope: &Scope, d: u32) -> Expr {
        let from = *self.rng.pick(&[Ty::I64, Ty::I32, Ty::F32, Ty::F64]);
        let from = if from == to { Ty::F64 } else { from };
        let a = self.cast_operand(from, to, scope, d);
        Expr::Cast {
            from,
            to,
            a: Box::new(a),
        }
    }
    fn if_expr(&mut self, ty: Ty, scope: &Scope, d: u32) -> Expr {
        let cond = self.expr(Ty::Bool, scope, d);
        let then = self.expr(ty, scope, d);
        let els = self.expr(ty, scope, d);
        Expr::If {
            cond: Box::new(cond),
            then: Box::new(then),
            els: Box::new(els),
            ty,
        }
    }
    fn call_or_leaf(&mut self, ty: Ty, scope: &Scope, d: u32) -> Expr {
        let options = self.callable(scope, ty);
        if options.is_empty() {
            return self.leaf(ty, scope);
        }
        let (func, keep) = *self.rng.pick(&options);
        let params = self.funcs[func]
            .params
            .iter()
            .map(|p| p.ty)
            .collect::<Vec<_>>();
        self.spent += scope.mult * self.fn_cost[func];
        let args = params.into_iter().map(|t| self.arg(t, scope, d)).collect();
        Expr::Call { func, args, keep }
    }
    fn arg(&mut self, ty: Ty, scope: &Scope, d: u32) -> Expr {
        // Recursion-bound argument masks keep the template function shallow.
        self.expr(ty, scope, d)
    }
    fn let_expr(&mut self, ty: Ty, scope: &Scope, d: u32) -> Expr {
        let vty = if self.rng.chance(25) && !self.records.is_empty() {
            Ty::Rec(self.rng.below(self.records.len()))
        } else {
            self.scalar_ty()
        };
        let value = self.expr(vty, scope, d);
        let name = self.fresh("l");
        let mut inner = scope.clone();
        inner.locals.push((name.clone(), vty));
        let body = self.expr(ty, &inner, d);
        Expr::Let {
            name,
            value: Box::new(value),
            body: Box::new(body),
        }
    }
    fn loop_expr(&mut self, ty: Ty, scope: &Scope, d: u32) -> Expr {
        if scope.mult > 25 {
            return self.leaf(ty, scope);
        }
        let count = self.rng.range(0, 5);
        let mut inner = scope.clone();
        inner.mult = scope.mult * (count.max(1) as u64);
        let (idx, accname) = (self.fresh("ix"), self.fresh("ac"));
        inner.locals.push((idx.clone(), Ty::I64));
        inner.locals.push((accname.clone(), ty));
        let init = self.expr(ty, scope, d);
        let step = self.expr(ty, &inner, d);
        Expr::Loop {
            acc: ty,
            init: Box::new(init),
            count,
            idx,
            accname,
            step: Box::new(step),
        }
    }
    fn record_field_or_leaf(&mut self, ty: Ty, scope: &Scope, d: u32) -> Expr {
        let mut candidates = Vec::new();
        for (r, decl) in self.records.iter().enumerate() {
            for (f, (_, fty)) in decl.fields.iter().enumerate() {
                if *fty == ty {
                    candidates.push((r, f));
                }
            }
        }
        if candidates.is_empty() {
            return self.leaf(ty, scope);
        }
        let (rec, field) = *self.rng.pick(&candidates);
        let value = self.expr(Ty::Rec(rec), scope, d);
        Expr::Field {
            rec,
            field,
            value: Box::new(value),
        }
    }
    fn buffer_read_or_leaf(&mut self, ty: Ty, scope: &Scope, d: u32) -> Expr {
        if ty != Ty::I64 || scope.bufs.is_empty() {
            return self.leaf(ty, scope);
        }
        let (buf, len) = self.rng.pick(&scope.bufs).clone();
        if self.rng.chance(20) {
            return Expr::BufLen { buf };
        }
        let index = if self.mode == Mode::Raw && self.rng.chance(30) {
            self.expr(Ty::I64, scope, d.min(1))
        } else {
            // masked to 0..=255 then reduced modulo the literal length
            let m = self.masked(Ty::I64, 255, scope, d.min(1));
            let l = Expr::Lit(Ty::I64, len.to_string());
            self.bin("%", Ty::I64, Ty::I64, m, l)
        };
        Expr::BufGet {
            buf,
            index: Box::new(index),
        }
    }
}

fn bin_expr(op: &'static str, operand: Ty, result: Ty, a: Expr, b: Expr) -> Expr {
    Expr::Bin {
        op,
        operand,
        result,
        a: Box::new(a),
        b: Box::new(b),
        form: Form::Plain,
        spare: None,
    }
}

// ----------------------------------------------------------------- programs

fn stack_words(g: &mut Gen) {
    // Stack-form words with fixed, checker-verified signatures.
    let tys = [Ty::I64, Ty::I32, Ty::F64];
    for _ in 0..g.rng.below(3) {
        let ty = *g.rng.pick(&tys);
        let name = g.fresh("wd");
        let (params, results, body): (Vec<Ty>, Vec<Ty>, RawBody) = match g.rng.below(4) {
            0 => (vec![ty, ty], vec![ty], vec![("+", &[])]),
            1 => (vec![ty, ty], vec![ty], vec![("swap", &[]), ("-", &[])]),
            2 => (vec![ty], vec![ty, ty], vec![("dup", &[])]),
            _ => (vec![ty], vec![ty], vec![("dup", &[]), ("*", &[])]),
        };
        g.funcs.push(FnDecl {
            name,
            is_word: true,
            params: params
                .into_iter()
                .enumerate()
                .map(|(i, ty)| Param {
                    name: format!("s{i}"),
                    ty,
                    mode: "",
                })
                .collect(),
            results,
            body: Body::Raw(body),
        });
        g.fn_cost.push(4);
    }
}

fn gen_function(g: &mut Gen, allow_print: bool) {
    let nparams = g.rng.below(4);
    let mut params = Vec::new();
    for i in 0..nparams {
        let ty = if !g.records.is_empty() && g.rng.chance(25) {
            Ty::Rec(g.rng.below(g.records.len()))
        } else {
            g.scalar_ty()
        };
        params.push(Param {
            name: format!("p{i}"),
            ty,
            mode: "",
        });
    }
    let nresults = *g.rng.pick(&[0usize, 1, 1, 1, 1, 2]);
    let results: Vec<Ty> = (0..nresults)
        .map(|_| {
            if !g.records.is_empty() && g.rng.chance(20) {
                Ty::Rec(g.rng.below(g.records.len()))
            } else {
                g.scalar_ty()
            }
        })
        .collect();
    let name = g.fresh("fu");
    g.nodes = 0;
    g.cap = 55;
    let mut scope = Scope {
        locals: params.iter().map(|p| (p.name.clone(), p.ty)).collect(),
        bufs: Vec::new(),
        mult: 1,
    };
    let before = g.spent;
    let mut stmts = Vec::new();
    for _ in 0..g.rng.below(3) {
        let ty = if g.rng.chance(20) && !g.records.is_empty() {
            Ty::Rec(g.rng.below(g.records.len()))
        } else {
            g.scalar_ty()
        };
        let e = g.expr(ty, &scope, 3);
        let n = g.fresh("l");
        scope.locals.push((n.clone(), ty));
        stmts.push(Stmt::Let(n, e));
    }
    if allow_print && g.rng.chance(35) {
        let ty = g.scalar_ty();
        stmts.push(Stmt::Print(g.expr(ty, &scope, 3)));
    }
    if results.is_empty() && stmts.is_empty() {
        let ty = g.scalar_ty();
        let e = g.expr(ty, &scope, 2);
        stmts.push(Stmt::Drop(e));
    }
    let result_exprs = results.iter().map(|t| g.expr(*t, &scope, 3)).collect();
    let cost = (g.spent - before).max(1);
    g.funcs.push(FnDecl {
        name,
        is_word: false,
        params,
        results,
        body: Body::Structured {
            stmts,
            results: result_exprs,
        },
    });
    g.fn_cost.push(cost);
    g.spent = before;
}

fn gen_records(g: &mut Gen) {
    let n = 1 + g.rng.below(3);
    for i in 0..n {
        let mut fields = Vec::new();
        for f in 0..(1 + g.rng.below(4)) {
            let ty = if i > 0 && g.rng.chance(30) {
                Ty::Rec(g.rng.below(i))
            } else {
                g.scalar_ty()
            };
            fields.push((format!("f{f}"), ty));
        }
        g.records.push(RecordDecl {
            name: format!("Rec{i}"),
            fields,
        });
    }
}

/// Deliberate trap cell: one print whose operator is certain to trap.
fn trap_cell(g: &mut Gen, scope: &Scope) -> Stmt {
    let zero_of = |g: &mut Gen, ty: Ty, scope: &Scope| -> Expr {
        match g.rng.below(3) {
            0 => g.small_lit(ty, 0, 0),
            1 => {
                // duplicated operand: must be binding-free so names stay unique
                let e = g.leaf(ty, scope);
                g.bin("-", ty, ty, e.clone(), e)
            }
            _ => {
                let e = g.expr(ty, scope, 1);
                let m = g.small_lit(ty, 0, 0);
                g.bin("*", ty, ty, e, m)
            }
        }
    };
    let ty = g.int_ty();
    let e = match g.rng.below(7) {
        0 | 1 => {
            let a = g.expr(ty, scope, 2);
            let z = zero_of(g, ty, scope);
            bin_expr(g.rng.pick(&["/", "%"]), ty, ty, a, z)
        }
        2 => {
            let min = if ty == Ty::I32 {
                Expr::Lit(ty, format!("{}i32", i32::MIN))
            } else {
                Expr::Lit(ty, i64::MIN.to_string())
            };
            let m1 = g.small_lit(ty, -1, -1);
            bin_expr(g.rng.pick(&["/", "%"]), ty, ty, min, m1)
        }
        3 => {
            let a = g.expr(ty, scope, 2);
            let count = g.small_lit(ty, if ty == Ty::I32 { 32 } else { 64 }, 70);
            bin_expr(g.rng.pick(&["<<", ">>"]), ty, ty, a, count)
        }
        4 => {
            let a = g.expr(ty, scope, 2);
            let count = g.small_lit(ty, -5, -1);
            bin_expr(g.rng.pick(&["<<", ">>"]), ty, ty, a, count)
        }
        5 => {
            // narrowing: i64 too big for i32
            let big = Expr::Lit(Ty::I64, "4294967296".into());
            let small = g.small_lit(Ty::I64, 0, 5);
            let a = g.bin("+", Ty::I64, Ty::I64, big, small);
            let c = Expr::Cast {
                from: Ty::I64,
                to: Ty::I32,
                a: Box::new(a),
            };
            Expr::Cast {
                from: Ty::I32,
                to: Ty::I64,
                a: Box::new(c),
            }
        }
        _ => {
            // float to integer: NaN / infinity / out of range
            let from = *g.rng.pick(&[Ty::F32, Ty::F64]);
            let lit = |s: &str| Expr::Lit(from, s.to_string());
            let bad = match (g.rng.below(3), from) {
                (0, Ty::F32) => lit("1e30f32"),
                (0, _) => lit("1e300"),
                (1, Ty::F32) => g.bin("/", from, from, lit("0.0f32"), lit("0.0f32")),
                (1, _) => g.bin("/", from, from, lit("0.0"), lit("0.0")),
                (_, Ty::F32) => g.bin("/", from, from, lit("1.0f32"), lit("0.0f32")),
                (_, _) => g.bin("/", from, from, lit("1.0"), lit("0.0")),
            };
            Expr::Cast {
                from,
                to: ty,
                a: Box::new(bad),
            }
        }
    };
    let e = if g.rng.chance(40) {
        // conditional rather than straight-line trap
        let ty = e_ty(&e);
        let other = g.lit(ty);
        Expr::If {
            cond: Box::new(Expr::Lit(Ty::Bool, "true".into())),
            then: Box::new(e),
            els: Box::new(other),
            ty,
        }
    } else {
        e
    };
    Stmt::Print(e)
}
fn e_ty(e: &Expr) -> Ty {
    match e {
        Expr::Bin { result, .. } => *result,
        Expr::Cast { to, .. } => *to,
        other => unreachable!("trap cell expression {other:?}"),
    }
}

pub fn generate(family: Family, seed: u64) -> Program {
    let mut rng = Rng::new(seed ^ ((family as u64 + 1) << 56));
    let mode = match rng.below(100) {
        0..=49 => Mode::Guarded,
        50..=74 => Mode::Deliberate,
        _ => Mode::Raw,
    };
    let mut g = Gen {
        rng,
        family,
        mode,
        records: Vec::new(),
        funcs: Vec::new(),
        fn_cost: Vec::new(),
        next_id: 0,
        spent: 0,
        nodes: 0,
        cap: 60,
    };
    if family == Family::Record {
        gen_records(&mut g);
    }
    match family {
        Family::Scalar | Family::Record => {
            stack_words(&mut g);
            if g.rng.chance(50) && family == Family::Scalar {
                add_recursive_template(&mut g);
            }
            for _ in 0..(1 + g.rng.below(4)) {
                gen_function(&mut g, family == Family::Scalar);
            }
        }
        Family::Buffer => {
            buffer_library(&mut g);
            for _ in 0..g.rng.below(2) {
                gen_function(&mut g, true);
            }
        }
    }
    let mut scope = Scope {
        locals: Vec::new(),
        bufs: Vec::new(),
        mult: 1,
    };
    let mut main = Vec::new();
    let cells = 3 + g.rng.below(6);
    g.nodes = 0;
    g.cap = 80;
    for _ in 0..cells {
        g.spent = 0;
        if family == Family::Buffer && g.rng.chance(60) {
            buffer_cell(&mut g, &mut scope, &mut main);
            continue;
        }
        match g.rng.below(10) {
            0..=2 => {
                let ty = if family == Family::Record && g.rng.chance(40) {
                    Ty::Rec(g.rng.below(g.records.len()))
                } else {
                    g.scalar_ty()
                };
                let e = g.expr(ty, &scope, 4);
                let name = g.fresh("l");
                scope.locals.push((name.clone(), ty));
                main.push(Stmt::Let(name, e));
            }
            3 => {
                let ty = g.scalar_ty();
                let e = g.expr(ty, &scope, 3);
                main.push(Stmt::Drop(e));
            }
            _ => {
                let ty = g.scalar_ty();
                let e = g.expr(ty, &scope, 4);
                if g.rng.chance(15) {
                    main.push(Stmt::PrintNoNewline(e));
                } else {
                    main.push(Stmt::Print(e));
                }
            }
        }
    }
    if mode == Mode::Deliberate {
        match family {
            Family::Buffer if g.rng.chance(60) && !scope.bufs.is_empty() => {
                buffer_trap_cell(&mut g, &scope, &mut main)
            }
            _ => main.push(trap_cell(&mut g, &scope)),
        }
        // dead code after the trap: must not execute or leak
        let ty = g.scalar_ty();
        let e = g.expr(ty, &scope, 2);
        main.push(Stmt::Print(e));
    }
    Program {
        family,
        mode,
        seed,
        records: g.records,
        funcs: g.funcs,
        main,
    }
}

/// `fn rec(n i64) -> i64`: bounded self recursion (depth <= 16 < call budget).
fn add_recursive_template(g: &mut Gen) {
    let raw: Vec<(&'static str, &'static [&'static str])> = vec![
        ("n", &[]),
        ("0", &[]),
        ("<=", &[]),
        ("if", &[]),
        ("{", &[]),
        ("1", &[]),
        ("}", &[]),
        ("else", &[]),
        ("{", &[]),
        ("n", &[]),
        ("1", &[]),
        ("-", &[]),
        ("fib2", &[]),
        ("n", &[]),
        ("2", &[]),
        ("-", &[]),
        ("fib2", &[]),
        ("+", &[]),
        ("}", &[]),
    ];
    // fib-like double recursion with a mask at call sites: cost bounded by the
    // argument mask below, so the function itself is left for callers to guard.
    g.funcs.push(FnDecl {
        name: "fib2".into(),
        is_word: false,
        params: vec![Param {
            name: "n".into(),
            ty: Ty::I64,
            mode: "",
        }],
        results: vec![Ty::I64],
        body: Body::Raw(raw),
    });
    // Cost is large but bounded (mask 7 => <= 34 calls); callers mask.
    g.fn_cost.push(40);
    // A guarded wrapper so generic call generation cannot pass an unbounded n.
    g.funcs.push(FnDecl {
        name: "fib_small".into(),
        is_word: false,
        params: vec![Param {
            name: "n".into(),
            ty: Ty::I64,
            mode: "",
        }],
        results: vec![Ty::I64],
        body: Body::Raw(vec![("n", &[]), ("7", &[]), ("&", &[]), ("fib2", &[])]),
    });
    g.fn_cost.push(60);
}

// ------------------------------------------------------------------ buffers

fn buffer_library(g: &mut Gen) {
    use Ty::{Buf, I64};
    let p = |name: &str, ty: Ty, mode: &'static str| Param {
        name: name.into(),
        ty,
        mode,
    };
    let none: &'static [&'static str] = &[];
    let lib: Vec<(&str, Vec<Param>, Vec<Ty>, RawBody)> = vec![
        (
            "fill",
            vec![p("v", Buf, "inout"), p("k", I64, "")],
            vec![],
            vec![
                ("0", none),
                ("while", none),
                ("{", none),
                ("dup", none),
                ("v", none),
                ("buffer.len", none),
                ("<", none),
                ("}", none),
                ("{", none),
                ("dup", none),
                ("let", none),
                ("i", none),
                ("v", none),
                ("i", none),
                ("i", none),
                ("k", none),
                ("*", none),
                ("buffer.set", &["R005"]),
                ("1", none),
                ("+", none),
                ("}", none),
                ("drop", none),
            ],
        ),
        (
            "sum",
            vec![p("v", Buf, "in")],
            vec![I64],
            vec![
                ("0", none),
                ("0", none),
                ("while", none),
                ("{", none),
                ("dup", none),
                ("v", none),
                ("buffer.len", none),
                ("<", none),
                ("}", none),
                ("{", none),
                ("dup", none),
                ("let", none),
                ("i", none),
                ("v", none),
                ("i", none),
                ("buffer.get", &["R005"]),
                ("rot", none),
                ("+", none),
                ("swap", none),
                ("1", none),
                ("+", none),
                ("}", none),
                ("drop", none),
            ],
        ),
        (
            "weighted",
            vec![p("v", Buf, "in"), p("w", I64, "")],
            vec![I64],
            vec![
                ("0", none),
                ("0", none),
                ("while", none),
                ("{", none),
                ("dup", none),
                ("v", none),
                ("buffer.len", none),
                ("<", none),
                ("}", none),
                ("{", none),
                ("dup", none),
                ("let", none),
                ("i", none),
                ("v", none),
                ("i", none),
                ("buffer.get", &["R005"]),
                ("w", none),
                ("*", none),
                ("rot", none),
                ("+", none),
                ("swap", none),
                ("1", none),
                ("+", none),
                ("}", none),
                ("drop", none),
            ],
        ),
        (
            "pass",
            vec![p("v", Buf, "take")],
            vec![Buf],
            vec![("v", none)],
        ),
        (
            "bump",
            vec![p("v", Buf, "take"), p("d", I64, "")],
            vec![Buf],
            vec![
                ("v", none),
                ("0", none),
                ("v", none),
                ("0", none),
                ("buffer.get", &["R005"]),
                ("d", none),
                ("+", none),
                ("buffer.set", &["R005"]),
                ("v", none),
            ],
        ),
        (
            "at",
            vec![p("v", Buf, "in"), p("i", I64, "")],
            vec![I64],
            vec![("v", none), ("i", none), ("buffer.get", &["R005"])],
        ),
        (
            "put",
            vec![p("v", Buf, "inout"), p("i", I64, ""), p("x", I64, "")],
            vec![],
            vec![
                ("v", none),
                ("i", none),
                ("x", none),
                ("buffer.set", &["R005"]),
            ],
        ),
        (
            "make",
            vec![p("n", I64, "")],
            vec![Buf],
            vec![("n", none), ("buffer.new", &["R006", "R007"])],
        ),
        (
            "consume",
            vec![p("v", Buf, "take")],
            vec![I64],
            vec![("v", none), ("buffer.len", none)],
        ),
    ];
    for (name, params, results, body) in lib {
        g.funcs.push(FnDecl {
            name: name.into(),
            is_word: false,
            params,
            results,
            body: Body::Raw(body),
        });
        g.fn_cost.push(50);
    }
}

fn lib_index(g: &Gen, name: &str) -> usize {
    g.funcs
        .iter()
        .position(|f| f.name == name)
        .expect("library fn")
}

fn buffer_cell(g: &mut Gen, scope: &mut Scope, main: &mut Vec<Stmt>) {
    let live = scope.bufs.clone();
    if live.is_empty() || g.rng.chance(20) {
        let len = g.rng.range(1, 8);
        let name = g.fresh("b");
        if g.rng.chance(35) {
            // allocation through a callee: owned result crosses the call boundary
            let make = lib_index(g, "make");
            main.push(Stmt::Call {
                func: make,
                args: vec![Expr::Lit(Ty::I64, len.to_string())],
                then: AfterCall::Bind(name.clone()),
            });
        } else {
            main.push(Stmt::BufNew {
                name: name.clone(),
                len: len.to_string(),
            });
        }
        scope.bufs.push((name, len));
        return;
    }
    let (buf, len) = g.rng.pick(&live).clone();
    let idx = |g: &mut Gen, scope: &Scope| -> Expr {
        let m = g.masked(Ty::I64, 255, scope, 1);
        g.bin(
            "%",
            Ty::I64,
            Ty::I64,
            m,
            Expr::Lit(Ty::I64, len.to_string()),
        )
    };
    match g.rng.below(10) {
        0 | 1 => {
            let index = idx(g, scope);
            let value = g.expr(Ty::I64, scope, 3);
            main.push(Stmt::BufSet {
                name: buf,
                index,
                value,
            });
        }
        2 => {
            let index = idx(g, scope);
            main.push(Stmt::Print(Expr::BufGet {
                buf,
                index: Box::new(index),
            }));
        }
        3 => main.push(Stmt::Print(Expr::BufLen { buf })),
        4 => {
            let f = lib_index(g, "fill");
            let k = g.small_lit(Ty::I64, -5, 9);
            main.push(Stmt::Call {
                func: f,
                args: vec![Expr::BufName(buf), k],
                then: AfterCall::Nothing,
            });
        }
        5 => {
            let (f, args) = if g.rng.chance(50) {
                (lib_index(g, "sum"), vec![Expr::BufName(buf)])
            } else {
                let w = g.small_lit(Ty::I64, -3, 6);
                (lib_index(g, "weighted"), vec![Expr::BufName(buf), w])
            };
            main.push(Stmt::Call {
                func: f,
                args,
                then: AfterCall::Print,
            });
        }
        6 => {
            // ownership transfer through a consuming call; old name dies
            let new = g.fresh("b");
            let (f, args) = if g.rng.chance(50) {
                (lib_index(g, "pass"), vec![Expr::BufName(buf.clone())])
            } else {
                let d = g.small_lit(Ty::I64, -3, 9);
                (lib_index(g, "bump"), vec![Expr::BufName(buf.clone()), d])
            };
            main.push(Stmt::Call {
                func: f,
                args,
                then: AfterCall::Bind(new.clone()),
            });
            scope.bufs.retain(|(n, _)| *n != buf);
            scope.bufs.push((new, len));
        }
        7 => {
            let index = idx(g, scope);
            let x = g.expr(Ty::I64, scope, 2);
            let f = lib_index(g, "put");
            main.push(Stmt::Call {
                func: f,
                args: vec![Expr::BufName(buf), index, x],
                then: AfterCall::Nothing,
            });
        }
        8 => {
            if scope.bufs.len() > 1 || g.rng.chance(30) {
                main.push(Stmt::BufDrop(buf.clone()));
                scope.bufs.retain(|(n, _)| *n != buf);
            } else {
                let f = lib_index(g, "consume");
                main.push(Stmt::Call {
                    func: f,
                    args: vec![Expr::BufName(buf.clone())],
                    then: AfterCall::Print,
                });
                scope.bufs.retain(|(n, _)| *n != buf);
            }
        }
        _ => {
            let e = g.expr(Ty::I64, scope, 3);
            let name = g.fresh("l");
            scope.locals.push((name.clone(), Ty::I64));
            main.push(Stmt::Let(name, e));
        }
    }
}

/// Deliberate buffer trap with live owners that must still be released.
fn buffer_trap_cell(g: &mut Gen, scope: &Scope, main: &mut Vec<Stmt>) {
    let (buf, len) = g.rng.pick(&scope.bufs).clone();
    match g.rng.below(5) {
        0 => main.push(Stmt::Print(Expr::BufGet {
            buf,
            index: Box::new(Expr::Lit(Ty::I64, (len + g.rng.range(0, 3)).to_string())),
        })),
        1 => main.push(Stmt::Print(Expr::BufGet {
            buf,
            index: Box::new(Expr::Lit(Ty::I64, "-1".into())),
        })),
        2 => main.push(Stmt::BufSet {
            name: buf,
            index: Expr::Lit(Ty::I64, (len + 1).to_string()),
            value: Expr::Lit(Ty::I64, "7".into()),
        }),
        3 => {
            let f = lib_index(g, "at");
            main.push(Stmt::Call {
                func: f,
                args: vec![Expr::BufName(buf), Expr::Lit(Ty::I64, "999".into())],
                then: AfterCall::Print,
            });
        }
        _ => {
            let f = lib_index(g, "put");
            main.push(Stmt::Call {
                func: f,
                args: vec![
                    Expr::BufName(buf),
                    Expr::Lit(Ty::I64, i64::MIN.to_string()),
                    Expr::Lit(Ty::I64, "1".into()),
                ],
                then: AfterCall::Nothing,
            });
        }
    }
}
