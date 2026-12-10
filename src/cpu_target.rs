//! Explicit x86-64 CPU feature levels for native AOT artifacts.
//!
//! A [`CpuPlan`] names a baseline level that every Khan function is compiled
//! for, and optional higher variants. [`apply`] rewrites generated LLVM so that
//! each Khan function exists once per level, carries an explicit `target-cpu`
//! attribute (independent of the driver's default CPU), and is reached through
//! a load-time dispatcher that probes the CPU with `cpuid`/`xgetbv`. Nothing
//! here selects a level by anything but a probed, OS-supported feature mask; the
//! dispatcher never silently retargets. AArch64 has no implementation and is
//! rejected: it needs native qualification on AArch64 hardware (gap-map B-ARM).
use crate::source::{Diagnostic, Span};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt::Write as _;

/// Environment variable holding a hexadecimal feature-bit mask that is removed
/// from the probed CPU before dispatch. It can only lower the selected level.
pub const ENV_CLEAR_FEATURES: &str = "KHAN_CPU_CLEAR_FEATURES";
/// When set (to anything), the first dispatch prints `khan-cpu: variant=<name>`
/// to standard error.
pub const ENV_REPORT: &str = "KHAN_CPU_REPORT";
pub const MANIFEST_FORMAT: &str = "khan-cpu-target";
pub const MANIFEST_VERSION: u32 = 1;
const MAX_IR_BYTES: usize = 64 * 1024 * 1024;

/// The x86-64 microarchitecture levels of the psABI. `Baseline` is the
/// original `x86-64` instruction set and needs nothing beyond SSE2.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Baseline,
    V2,
    V3,
    V4,
}

/// Feature bits of the probed mask, in the order the dispatcher assigns them.
/// Bits 7-11 and 15-19 only count when the OS has enabled the matching vector
/// register state (`xgetbv`).
pub const FEATURES: &[(&str, u8)] = &[
    ("sse3", 0),
    ("ssse3", 1),
    ("sse4.1", 2),
    ("sse4.2", 3),
    ("popcnt", 4),
    ("cx16", 5),
    ("lahf", 6),
    ("fma", 7),
    ("avx", 8),
    ("f16c", 9),
    ("avx2", 10),
    ("movbe", 11),
    ("bmi1", 12),
    ("bmi2", 13),
    ("lzcnt", 14),
    ("avx512f", 15),
    ("avx512dq", 16),
    ("avx512cd", 17),
    ("avx512bw", 18),
    ("avx512vl", 19),
];

impl Level {
    pub const ALL: [Level; 4] = [Level::Baseline, Level::V2, Level::V3, Level::V4];

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|level| level.name() == name)
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Baseline => "x86-64",
            Self::V2 => "x86-64-v2",
            Self::V3 => "x86-64-v3",
            Self::V4 => "x86-64-v4",
        }
    }
    /// LLVM `target-cpu` that selects exactly this level's instruction set.
    pub fn target_cpu(self) -> &'static str {
        self.name()
    }
    /// Feature bits the CPU must provide for this level.
    pub fn required_mask(self) -> u64 {
        match self {
            Self::Baseline => 0,
            Self::V2 => 0x7f,
            Self::V3 => 0x7fff,
            Self::V4 => 0xf_ffff,
        }
    }
    pub fn required_features(self) -> Vec<&'static str> {
        let mask = self.required_mask();
        FEATURES
            .iter()
            .filter(|(_, bit)| mask >> bit & 1 == 1)
            .map(|(name, _)| *name)
            .collect()
    }
    fn symbol_suffix(self) -> String {
        format!("__cpu_{}", self.name().replace('-', "_"))
    }
}

/// A validated baseline and its opt-in higher variants, ascending.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CpuPlan {
    baseline: Level,
    variants: Vec<Level>,
}
impl Default for CpuPlan {
    /// The `x86-64` baseline with no optional ISA and no variants.
    fn default() -> Self {
        Self {
            baseline: Level::Baseline,
            variants: Vec::new(),
        }
    }
}
fn fail(code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, message, Span::default())
}
impl CpuPlan {
    /// Rejects variants that are not strictly above the baseline and duplicates:
    /// a variant at or below the baseline could never be selected, so asking for
    /// one is a contradiction rather than a no-op.
    pub fn new(baseline: Level, variants: &[Level]) -> Result<Self, Diagnostic> {
        let mut sorted = variants.to_vec();
        sorted.sort();
        for pair in sorted.windows(2) {
            if pair[0] == pair[1] {
                return Err(fail(
                    "T002",
                    format!("CPU variant {} is requested twice", pair[0].name()),
                ));
            }
        }
        if let Some(low) = sorted.iter().find(|level| **level <= baseline) {
            return Err(fail(
                "T002",
                format!(
                    "CPU variant {} is not above the {} baseline and could never be selected",
                    low.name(),
                    baseline.name()
                ),
            ));
        }
        Ok(Self {
            baseline,
            variants: sorted,
        })
    }
    /// Parses the command-line spelling; unknown names are rejected with the
    /// accepted list rather than guessed.
    pub fn parse(baseline: Option<&str>, variants: &[&str]) -> Result<Self, Diagnostic> {
        let level = |name: &str| {
            Level::parse(name).ok_or_else(|| {
                fail(
                    "T001",
                    format!(
                        "unknown CPU level {name:?}; expected one of {}",
                        Level::ALL.map(Level::name).join(", ")
                    ),
                )
            })
        };
        let baseline = baseline.map(level).transpose()?.unwrap_or(Level::Baseline);
        let variants = variants
            .iter()
            .map(|name| level(name))
            .collect::<Result<Vec<_>, _>>()?;
        Self::new(baseline, &variants)
    }
    pub fn baseline(&self) -> Level {
        self.baseline
    }
    pub fn variants(&self) -> &[Level] {
        &self.variants
    }
    /// Baseline first, then variants ascending; the index is the variant number
    /// the dispatcher stores.
    pub fn levels(&self) -> Vec<Level> {
        std::iter::once(self.baseline)
            .chain(self.variants.iter().copied())
            .collect()
    }
}

/// The rewritten module and its inspectable description.
#[derive(Clone, Debug)]
pub struct CpuArtifact {
    pub ir: String,
    pub manifest: String,
}

/// Names of every Khan function that foreign code or a wrapper can reach, in
/// order of appearance in the module.
pub fn entry_functions(ir: &str) -> Result<Vec<String>, Diagnostic> {
    Ok(Module::parse(ir)?.entries())
}

#[derive(Debug)]
enum Piece {
    Text(String),
    Define(Define),
}
#[derive(Debug)]
struct Define {
    header: String,
    body: Vec<String>,
    name: String,
}
struct Module {
    pieces: Vec<Piece>,
    khan: BTreeSet<String>,
}

fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'$')
}
/// Every `@name` in `text`, with the name's byte range.
fn references(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'@' {
            let start = index + 1;
            let mut end = start;
            while end < bytes.len() && is_identifier_byte(bytes[end]) {
                end += 1;
            }
            if end > start {
                found.push((start, end));
            }
            index = end.max(index + 1);
        } else {
            index += 1;
        }
    }
    found
}
/// Appends `suffix` to every reference to a name in `set`.
fn rename_references(text: &str, set: &BTreeSet<String>, suffix: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut last = 0;
    for (start, end) in references(text) {
        if set.contains(&text[start..end]) {
            out.push_str(&text[last..end]);
            out.push_str(suffix);
            last = end;
        }
    }
    out.push_str(&text[last..]);
    out
}

fn khan_function_name(name: &str) -> bool {
    name.strip_prefix("khan_").is_some_and(|rest| {
        !rest.is_empty() && rest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

impl Module {
    fn parse(ir: &str) -> Result<Self, Diagnostic> {
        let mut pieces = Vec::new();
        let mut text = String::new();
        let mut lines = ir.lines();
        while let Some(line) = lines.next() {
            if !line.starts_with("define ") {
                text.push_str(line);
                text.push('\n');
                continue;
            }
            if !line.trim_end().ends_with('{') {
                return Err(fail("T003", "unsupported LLVM function header layout"));
            }
            if !text.is_empty() {
                pieces.push(Piece::Text(std::mem::take(&mut text)));
            }
            let name_start = line
                .find(" @")
                .ok_or_else(|| fail("T003", "LLVM function header has no name"))?
                + 2;
            let name_end = name_start
                + line[name_start..]
                    .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$')))
                    .unwrap_or(line.len() - name_start);
            let name = line[name_start..name_end].to_owned();
            let mut body = Vec::new();
            loop {
                let next = lines
                    .next()
                    .ok_or_else(|| fail("T003", "unterminated LLVM function"))?;
                if next == "}" {
                    break;
                }
                body.push(next.to_owned());
            }
            pieces.push(Piece::Define(Define {
                header: line.to_owned(),
                body,
                name,
            }));
        }
        if !text.is_empty() {
            pieces.push(Piece::Text(text));
        }
        let khan = pieces
            .iter()
            .filter_map(|piece| match piece {
                Piece::Define(define) if khan_function_name(&define.name) => {
                    Some(define.name.clone())
                }
                _ => None,
            })
            .collect();
        Ok(Self { pieces, khan })
    }

    fn entries(&self) -> Vec<String> {
        let mut seen = BTreeSet::new();
        let mut entries = Vec::new();
        for piece in &self.pieces {
            let Piece::Define(define) = piece else {
                continue;
            };
            if self.khan.contains(&define.name) {
                continue;
            }
            let text = define.body.join("\n");
            for (start, end) in references(&text) {
                let name = &text[start..end];
                if self.khan.contains(name) && seen.insert(name.to_owned()) {
                    entries.push(name.to_owned());
                }
            }
        }
        entries
    }
}

struct Header {
    linkage: String,
    ret: String,
    parameters: Vec<(String, String)>,
}
/// Splits `define [linkage] <ret> @name(<params>) ... {`.
fn split_header(header: &str, name: &str) -> Result<Header, Diagnostic> {
    let rest = &header["define ".len()..];
    let at = rest
        .find(&format!(" @{name}("))
        .ok_or_else(|| fail("T003", "LLVM function header has an unexpected shape"))?;
    let mut linkage = String::new();
    let mut ret = rest[..at].trim();
    while let Some(word) = ret.split_whitespace().next() {
        if matches!(
            word,
            "internal" | "private" | "dso_local" | "hidden" | "linkonce_odr" | "external"
        ) {
            linkage.push_str(word);
            linkage.push(' ');
            ret = ret[word.len()..].trim_start();
        } else {
            break;
        }
    }
    let after = &rest[at + name.len() + 3..];
    let mut depth = 1i32;
    let mut close = None;
    for (index, ch) in after.char_indices() {
        match ch {
            '(' | '{' | '<' | '[' => depth += 1,
            ')' | '}' | '>' | ']' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(index);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close.ok_or_else(|| fail("T003", "LLVM parameter list is unterminated"))?;
    let list = &after[..close];
    let mut parameters = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    let mut pieces = Vec::new();
    for ch in list.chars() {
        match ch {
            '(' | '{' | '<' | '[' => depth += 1,
            ')' | '}' | '>' | ']' => depth -= 1,
            ',' if depth == 0 => {
                pieces.push(std::mem::take(&mut current));
                continue;
            }
            _ => {}
        }
        current.push(ch);
    }
    if !current.trim().is_empty() {
        pieces.push(current);
    }
    for piece in pieces {
        let piece = piece.trim();
        let (ty, name) = piece
            .rsplit_once(' ')
            .filter(|(_, name)| name.starts_with('%'))
            .ok_or_else(|| fail("T003", "unnamed LLVM parameter"))?;
        parameters.push((ty.trim().to_owned(), name.to_owned()));
    }
    Ok(Header {
        linkage,
        ret: ret.to_owned(),
        parameters,
    })
}

fn group(level_index: usize) -> usize {
    9100 + level_index
}
/// LLVM feature names added by each level above the previous one.
const LEVEL_FEATURES: [&[&str]; 3] = [
    &[
        "cx16", "sse3", "ssse3", "sse4.1", "sse4.2", "popcnt", "sahf",
    ],
    &[
        "avx", "avx2", "bmi", "bmi2", "f16c", "fma", "lzcnt", "movbe", "xsave",
    ],
    &["avx512f", "avx512bw", "avx512cd", "avx512dq", "avx512vl"],
];
/// The complete feature string of a level: its own features on, every higher
/// level's features off. A function with an explicit string never inherits the
/// driver's `-march`/`-mattr` features, so neither a hostile nor a generous
/// default can move the code above or below the named level.
fn target_features(level: Level) -> String {
    let rank = Level::ALL.iter().position(|l| *l == level).unwrap();
    LEVEL_FEATURES
        .iter()
        .enumerate()
        .flat_map(|(index, names)| {
            names
                .iter()
                .map(move |name| format!("{}{name}", if index < rank { '+' } else { '-' }))
        })
        .collect::<Vec<_>>()
        .join(",")
}
fn attribute_group(index: usize, level: Level) -> String {
    format!(
        "attributes #{} = {{ \"target-cpu\"=\"{}\" \"target-features\"=\"{}\" \"tune-cpu\"=\"generic\" }}\n",
        group(index),
        level.target_cpu(),
        target_features(level)
    )
}
/// `define ... {` with the attribute group appended and `internal` linkage
/// ensured when `internalize` is set.
fn with_group(header: &str, group_id: usize, internalize: bool) -> String {
    let body = header.trim_end().trim_end_matches('{').trim_end();
    let body = if internalize
        && !["define internal ", "define private "]
            .iter()
            .any(|p| body.starts_with(p))
    {
        body.replacen("define ", "define internal ", 1)
    } else {
        body.to_owned()
    };
    format!("{body} #{group_id} {{")
}

fn llvm_string(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_graphic() && byte != b'"' && byte != b'\\' || byte == b' ' {
            out.push(byte as char);
        } else {
            write!(out, "\\{byte:02X}").unwrap();
        }
    }
    out
}

/// Rewrites `ir` for `plan`. Every Khan function gets one copy per level with an
/// explicit `target-cpu`; functions reachable from outside (`main`, C export
/// wrappers, any non-Khan definition) keep their symbol as a dispatcher.
pub fn apply(ir: &str, plan: &CpuPlan) -> Result<CpuArtifact, Diagnostic> {
    if !cfg!(target_arch = "x86_64") {
        return Err(fail(
            "T003",
            "CPU feature levels are implemented for x86-64 only; AArch64 needs native qualification on AArch64 hardware",
        ));
    }
    if ir.contains("!dbg") || ir.contains("llvm.dbg") {
        return Err(fail(
            "T003",
            "CPU multiversioning does not rewrite debug-information modules",
        ));
    }
    if let Some(triple) = ir.lines().find(|l| l.starts_with("target triple"))
        && !triple.contains("\"x86_64-")
    {
        return Err(fail(
            "T003",
            "CPU feature levels apply to x86_64 targets only",
        ));
    }
    let module = Module::parse(ir)?;
    let levels = plan.levels();
    let entries = module.entries();
    let entry_set: BTreeSet<String> = entries.iter().cloned().collect();
    let mut out = String::with_capacity(ir.len() * levels.len() + 4096);
    // A level above x86-64 as the only level still dispatches, so the baseline
    // is checked once and a CPU that lacks it exits cleanly.
    let dispatching = levels.len() > 1 || plan.baseline != Level::Baseline;
    for piece in &module.pieces {
        match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::Define(define) if !module.khan.contains(&define.name) => {
                // Wrappers, `main` and other glue run the baseline code.
                out.push_str(&with_group(&define.header, group(0), false));
                out.push('\n');
                for line in &define.body {
                    out.push_str(line);
                    out.push('\n');
                }
                out.push_str("}\n");
            }
            Piece::Define(define) => {
                for (index, level) in levels.iter().enumerate() {
                    let suffix = level.symbol_suffix();
                    out.push_str(&rename_references(
                        &with_group(&define.header, group(index), true),
                        &module.khan,
                        &suffix,
                    ));
                    out.push('\n');
                    for line in &define.body {
                        out.push_str(&rename_references(line, &module.khan, &suffix));
                        out.push('\n');
                    }
                    out.push_str("}\n");
                }
                if entry_set.contains(&define.name) && dispatching {
                    out.push_str(&dispatcher(define, &levels)?);
                } else if entry_set.contains(&define.name) {
                    // A single level needs no dispatch: the entry keeps its
                    // symbol and calls the one copy.
                    out.push_str(&forwarder(define, levels[0])?);
                }
            }
        }
        if out.len() > MAX_IR_BYTES {
            return Err(fail("C004", "CPU multiversion LLVM budget exceeded"));
        }
    }
    for (index, level) in levels.iter().enumerate() {
        out.push_str(&attribute_group(index, *level));
    }
    if dispatching {
        out.push_str(&support(&levels, ir));
    }
    out.push_str(&exported_inspection(&levels, dispatching));
    let manifest = manifest(plan, &entries, module.khan.len());
    Ok(CpuArtifact { ir: out, manifest })
}

fn call_arguments(header: &Header) -> String {
    header
        .parameters
        .iter()
        .map(|(ty, name)| format!("{ty} {name}"))
        .collect::<Vec<_>>()
        .join(", ")
}
fn parameter_list(header: &Header) -> String {
    header
        .parameters
        .iter()
        .map(|(ty, name)| format!("{ty} {name}"))
        .collect::<Vec<_>>()
        .join(", ")
}
fn call_and_return(header: &Header, callee: &str, label: &str) -> String {
    if header.ret == "void" {
        format!(
            "  call void @{callee}({})\n  ret void\n",
            call_arguments(header)
        )
    } else {
        format!(
            "  %{label}.r = call {} @{callee}({})\n  ret {} %{label}.r\n",
            header.ret,
            call_arguments(header),
            header.ret
        )
    }
}
/// With one level the entry simply forwards to the single copy.
fn forwarder(define: &Define, level: Level) -> Result<String, Diagnostic> {
    let header = split_header(&define.header, &define.name)?;
    Ok(format!(
        "define {}{} @{}({}) #{} {{\nentry:\n{}}}\n",
        header.linkage,
        header.ret,
        define.name,
        parameter_list(&header),
        group(0),
        call_and_return(
            &header,
            &format!("{}{}", define.name, level.symbol_suffix()),
            "fwd"
        ),
    ))
}
fn dispatcher(define: &Define, levels: &[Level]) -> Result<String, Diagnostic> {
    let header = split_header(&define.header, &define.name)?;
    let mut text = format!(
        "define {}{} @{}({}) #{} {{\nentry:\n  %cpu.v = load atomic i32, ptr @khan_cpu_variant monotonic, align 4\n  %cpu.u = icmp slt i32 %cpu.v, 0\n  br i1 %cpu.u, label %cpu.init, label %cpu.go\ncpu.init:\n  %cpu.r = call i32 @khan_cpu_resolve()\n  br label %cpu.go\ncpu.go:\n  %cpu.s = phi i32 [ %cpu.v, %entry ], [ %cpu.r, %cpu.init ]\n  switch i32 %cpu.s, label %cpu.l0 [\n",
        header.linkage,
        header.ret,
        define.name,
        parameter_list(&header),
        group(0)
    );
    for index in 1..levels.len() {
        writeln!(text, "    i32 {index}, label %cpu.l{index}").unwrap();
    }
    text.push_str("  ]\n");
    for (index, level) in levels.iter().enumerate() {
        writeln!(text, "cpu.l{index}:").unwrap();
        text.push_str(&call_and_return(
            &header,
            &format!("{}{}", define.name, level.symbol_suffix()),
            &format!("l{index}"),
        ));
    }
    text.push_str("}\n");
    Ok(text)
}

fn cpuid(leaf: i64, sub: i64) -> String {
    format!(
        "call {{ i32, i32, i32, i32 }} asm sideeffect \"cpuid\", \"={{ax}},={{bx}},={{cx}},={{dx}},{{ax}},{{cx}},~{{dirflag}},~{{fpsr}},~{{flags}}\"(i32 {leaf}, i32 {sub})"
    )
}

/// The probe, selector and resolver every dispatching module carries.
fn support(levels: &[Level], ir: &str) -> String {
    let n = levels.len();
    let mut t = String::new();
    t.push_str(
        "\n; Khan CPU dispatch support\n@khan_cpu_variant = internal global i32 -1, align 4\n",
    );
    for (index, level) in levels.iter().enumerate() {
        let name = llvm_string(level.name());
        writeln!(
            t,
            "@khan_cpu_name{index} = private unnamed_addr constant [{} x i8] c\"{name}\\00\"",
            level.name().len() + 1
        )
        .unwrap();
        let message = format!("khan-cpu: variant={}\n", level.name());
        writeln!(
            t,
            "@khan_cpu_report{index} = private unnamed_addr constant [{} x i8] c\"{}\"",
            message.len(),
            llvm_string(&message)
        )
        .unwrap();
    }
    let names = (0..n)
        .map(|i| format!("ptr @khan_cpu_name{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let reports = (0..n)
        .map(|i| format!("ptr @khan_cpu_report{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let lengths = levels
        .iter()
        .map(|l| format!("i64 {}", format!("khan-cpu: variant={}\n", l.name()).len()))
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(
        t,
        "@khan_cpu_names = private unnamed_addr constant [{n} x ptr] [{names}]"
    )
    .unwrap();
    writeln!(
        t,
        "@khan_cpu_reports = private unnamed_addr constant [{n} x ptr] [{reports}]"
    )
    .unwrap();
    writeln!(
        t,
        "@khan_cpu_report_lengths = private unnamed_addr constant [{n} x i64] [{lengths}]"
    )
    .unwrap();
    let clear = format!("{ENV_CLEAR_FEATURES}\0");
    let report = format!("{ENV_REPORT}\0");
    writeln!(
        t,
        "@khan_cpu_env_clear = private unnamed_addr constant [{} x i8] c\"{}\"",
        clear.len(),
        llvm_string(&clear)
    )
    .unwrap();
    writeln!(
        t,
        "@khan_cpu_env_report = private unnamed_addr constant [{} x i8] c\"{}\"",
        report.len(),
        llvm_string(&report)
    )
    .unwrap();
    let baseline = levels[0];
    let missing = format!(
        "khan-cpu: this CPU lacks the required {} features\n",
        baseline.name()
    );
    writeln!(
        t,
        "@khan_cpu_missing = private unnamed_addr constant [{} x i8] c\"{}\"",
        missing.len(),
        llvm_string(&missing)
    )
    .unwrap();
    for (name, decl) in [
        ("getenv", "declare ptr @getenv(ptr)"),
        ("strtoull", "declare i64 @strtoull(ptr, ptr, i32)"),
        ("write", "declare i64 @write(i32, ptr, i64)"),
        ("exit", "declare void @exit(i32) noreturn"),
    ] {
        if !ir.contains(&format!("@{name}(")) {
            writeln!(t, "{decl}").unwrap();
        }
    }
    let g = group(0);
    // Probe: one bit per feature, vector features only when the OS saves the
    // matching register state.
    t.push_str(&format!("\ndefine i64 @khan_cpu_probe() #{g} {{\nentry:\n"));
    let leaf = |t: &mut String, name: &str, leaf: i64, sub: i64| {
        writeln!(t, "  %{name} = {}", cpuid(leaf, sub)).unwrap();
    };
    leaf(&mut t, "l0", 0, 0);
    t.push_str("  %max = extractvalue { i32, i32, i32, i32 } %l0, 0\n");
    leaf(&mut t, "l1", 1, 0);
    t.push_str("  %c1 = extractvalue { i32, i32, i32, i32 } %l1, 2\n");
    leaf(&mut t, "l7", 7, 0);
    t.push_str("  %b7r = extractvalue { i32, i32, i32, i32 } %l7, 1\n  %has7 = icmp uge i32 %max, 7\n  %b7 = select i1 %has7, i32 %b7r, i32 0\n");
    leaf(&mut t, "e0", 0x8000_0000_u32 as i64 - (1 << 32), 0);
    t.push_str("  %emax = extractvalue { i32, i32, i32, i32 } %e0, 0\n");
    leaf(&mut t, "e1", 0x8000_0001_u32 as i64 - (1 << 32), 0);
    t.push_str("  %ec1r = extractvalue { i32, i32, i32, i32 } %e1, 2\n  %hasE = icmp uge i32 %emax, -2147483647\n  %ec1 = select i1 %hasE, i32 %ec1r, i32 0\n");
    t.push_str("  %osxb = lshr i32 %c1, 27\n  %osxm = and i32 %osxb, 1\n  %osx = icmp ne i32 %osxm, 0\n  br i1 %osx, label %xg, label %nox\nxg:\n  %xr = call { i32, i32 } asm sideeffect \"xgetbv\", \"={ax},={dx},{cx}\"(i32 0)\n  %xa = extractvalue { i32, i32 } %xr, 0\n  br label %join\nnox:\n  br label %join\njoin:\n  %xcr = phi i32 [ %xa, %xg ], [ 0, %nox ]\n  %yb = and i32 %xcr, 6\n  %ymm = icmp eq i32 %yb, 6\n  %zb = and i32 %xcr, 224\n  %zm0 = icmp eq i32 %zb, 224\n  %zmm = and i1 %ymm, %zm0\n");
    // (source register, bit in it, gate)
    let sources: &[(&str, u32, &str)] = &[
        ("c1", 0, ""),
        ("c1", 9, ""),
        ("c1", 19, ""),
        ("c1", 20, ""),
        ("c1", 23, ""),
        ("c1", 13, ""),
        ("ec1", 0, ""),
        ("c1", 12, "ymm"),
        ("c1", 28, "ymm"),
        ("c1", 29, "ymm"),
        ("b7", 5, "ymm"),
        ("c1", 22, ""),
        ("b7", 3, ""),
        ("b7", 8, ""),
        ("ec1", 5, ""),
        ("b7", 16, "zmm"),
        ("b7", 17, "zmm"),
        ("b7", 28, "zmm"),
        ("b7", 30, "zmm"),
        ("b7", 31, "zmm"),
    ];
    let mut accumulator = "0".to_owned();
    for (index, (source, bit, gate)) in sources.iter().enumerate() {
        writeln!(t, "  %f{index}s = lshr i32 %{source}, {bit}").unwrap();
        writeln!(t, "  %f{index}m = and i32 %f{index}s, 1").unwrap();
        writeln!(t, "  %f{index}p = icmp ne i32 %f{index}m, 0").unwrap();
        let present = if gate.is_empty() {
            format!("%f{index}p")
        } else {
            writeln!(t, "  %f{index}g = and i1 %f{index}p, %{gate}").unwrap();
            format!("%f{index}g")
        };
        writeln!(t, "  %f{index}z = zext i1 {present} to i64").unwrap();
        writeln!(t, "  %f{index}b = shl i64 %f{index}z, {index}").unwrap();
        writeln!(t, "  %acc{index} = or i64 {accumulator}, %f{index}b").unwrap();
        accumulator = format!("%acc{index}");
    }
    writeln!(t, "  ret i64 {accumulator}\n}}").unwrap();
    // Selector: the highest level whose features are all present; pure, so a
    // caller can ask what any synthetic CPU would select.
    writeln!(
        t,
        "\ndefine i32 @khan_cpu_select(i64 %mask) #{g} {{\nentry:"
    )
    .unwrap();
    let mut current = "0".to_owned();
    for (index, level) in levels.iter().enumerate().skip(1) {
        let required = level.required_mask();
        writeln!(t, "  %sa{index} = and i64 %mask, {required}").unwrap();
        writeln!(t, "  %sc{index} = icmp eq i64 %sa{index}, {required}").unwrap();
        writeln!(
            t,
            "  %ss{index} = select i1 %sc{index}, i32 {index}, i32 {current}"
        )
        .unwrap();
        current = format!("%ss{index}");
    }
    writeln!(t, "  ret i32 {current}\n}}").unwrap();
    // Resolver: probe, drop the requested features, enforce the baseline,
    // select, publish, optionally report.
    let required = baseline.required_mask();
    t.push_str(&format!(
        "\ndefine i32 @khan_cpu_resolve() #{g} {{\nentry:\n  %m0 = call i64 @khan_cpu_probe()\n  %env = call ptr @getenv(ptr @khan_cpu_env_clear)\n  %has = icmp ne ptr %env, null\n  br i1 %has, label %clear, label %go\nclear:\n  %cv = call i64 @strtoull(ptr %env, ptr null, i32 16)\n  %cn = xor i64 %cv, -1\n  %m1 = and i64 %m0, %cn\n  br label %go\ngo:\n  %m = phi i64 [ %m0, %entry ], [ %m1, %clear ]\n  %ba = and i64 %m, {required}\n  %bok = icmp eq i64 %ba, {required}\n  br i1 %bok, label %pick, label %die\ndie:\n  %w = call i64 @write(i32 2, ptr @khan_cpu_missing, i64 {})\n  call void @exit(i32 1)\n  unreachable\npick:\n  %i = call i32 @khan_cpu_select(i64 %m)\n  store atomic i32 %i, ptr @khan_cpu_variant monotonic, align 4\n  %rp = call ptr @getenv(ptr @khan_cpu_env_report)\n  %hasr = icmp ne ptr %rp, null\n  br i1 %hasr, label %rep, label %done\nrep:\n  %mp = getelementptr inbounds [{n} x ptr], ptr @khan_cpu_reports, i32 0, i32 %i\n  %msg = load ptr, ptr %mp, align 8\n  %lp = getelementptr inbounds [{n} x i64], ptr @khan_cpu_report_lengths, i32 0, i32 %i\n  %len = load i64, ptr %lp, align 8\n  %w2 = call i64 @write(i32 2, ptr %msg, i64 %len)\n  br label %done\ndone:\n  ret i32 %i\n}}\n",
        missing.len()
    ));
    t
}

/// Public inspection entry points: which variant was selected, and by name.
/// Without dispatch (baseline only) they report the baseline.
fn exported_inspection(levels: &[Level], dispatching: bool) -> String {
    let g = group(0);
    if !dispatching {
        let name = levels[0].name();
        return format!(
            "\n@khan_cpu_baseline_name = private unnamed_addr constant [{} x i8] c\"{}\\00\"\ndefine i32 @khan_cpu_selected() #{g} {{\nentry:\n  ret i32 0\n}}\ndefine ptr @khan_cpu_selected_name() #{g} {{\nentry:\n  ret ptr @khan_cpu_baseline_name\n}}\n",
            name.len() + 1,
            llvm_string(name)
        );
    }
    let n = levels.len();
    format!(
        "\ndefine i32 @khan_cpu_selected() #{g} {{\nentry:\n  %v = load atomic i32, ptr @khan_cpu_variant monotonic, align 4\n  %u = icmp slt i32 %v, 0\n  br i1 %u, label %init, label %go\ninit:\n  %r = call i32 @khan_cpu_resolve()\n  br label %go\ngo:\n  %s = phi i32 [ %v, %entry ], [ %r, %init ]\n  ret i32 %s\n}}\ndefine ptr @khan_cpu_selected_name() #{g} {{\nentry:\n  %i = call i32 @khan_cpu_selected()\n  %p = getelementptr inbounds [{n} x ptr], ptr @khan_cpu_names, i32 0, i32 %i\n  %s = load ptr, ptr %p, align 8\n  ret ptr %s\n}}\n"
    )
}

fn manifest(plan: &CpuPlan, entries: &[String], functions: usize) -> String {
    let describe = |index: usize, level: Level| {
        json!({
            "index": index,
            "level": level.name(),
            "target_cpu": level.target_cpu(),
            "target_features": target_features(level),
            "symbol_suffix": level.symbol_suffix(),
            "requires_mask": format!("{:x}", level.required_mask()),
            "requires": level.required_features(),
        })
    };
    let levels = plan.levels();
    let mut document = json!({
        "format": MANIFEST_FORMAT,
        "format_version": MANIFEST_VERSION,
        "arch": "x86_64",
        "baseline": describe(0, plan.baseline),
        "variants": levels
            .iter()
            .enumerate()
            .skip(1)
            .map(|(index, level)| describe(index, *level))
            .collect::<Vec<_>>(),
        "dispatch": {
            "enabled": levels.len() > 1 || plan.baseline != Level::Baseline,
            "probe": "khan_cpu_probe",
            "select": "khan_cpu_select",
            "selected": "khan_cpu_selected",
            "selected_name": "khan_cpu_selected_name",
            "clear_features_env": ENV_CLEAR_FEATURES,
            "report_env": ENV_REPORT,
            "baseline_missing": "exit 1 with a message, never an illegal instruction",
        },
        "features": FEATURES
            .iter()
            .map(|(name, bit)| json!({ "name": name, "bit": bit }))
            .collect::<Vec<_>>(),
        "entries": entries,
        "khan_functions": functions,
    });
    let digest = Sha256::digest(
        serde_json::to_string(&document)
            .expect("serializes")
            .as_bytes(),
    )
    .iter()
    .map(|b| format!("{b:02x}"))
    .collect::<String>();
    document["digest"] = json!(digest);
    let mut text = serde_json::to_string_pretty(&document).expect("serializes");
    text.push('\n');
    text
}
