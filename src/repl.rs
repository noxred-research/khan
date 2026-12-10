//! Transactional source generations with explicitly selected execution.
//! Native handles retain code, never invocation-local runtime resources.
use crate::{
    ast::{Literal, NodeKind, Type},
    check::{CheckedProgram, LanguageProfile},
    eval::{self, RunLimits, Value},
    jit::{NativeFunction, NativeGeneration, ScalarJit},
    lexer, parser,
    source::{Diagnostic, Limits, Span},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    io::{self, Read, Write},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scalar {
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    Bool(bool),
}
/// Selection is immutable across commits and reset. The ORC backend requires
/// the exact pinned local LLVM loader; load failures never select reference execution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionBackend {
    Reference,
    ExperimentalLlvmOrc,
}
impl Scalar {
    fn value(self) -> Value {
        match self {
            Self::I32(v) => Value::I32(v),
            Self::I64(v) => Value::I64(v),
            Self::F32(v) => Value::F32(v),
            Self::F64(v) => Value::F64(v),
            Self::Bool(v) => Value::Bool(v),
        }
    }
    fn ty(self) -> Type {
        self.value().ty()
    }
    fn display(self) -> String {
        match self {
            Self::I32(v) => format!("{v}i32"),
            Self::I64(v) => format!("{v}i64"),
            Self::F32(v) => format!("{v}f32"),
            Self::F64(v) => format!("{v}f64"),
            Self::Bool(v) => v.to_string(),
        }
    }
}
#[derive(Clone, Debug)]
pub struct ReplLimits {
    pub frontend: Limits,
    pub runtime: RunLimits,
    pub max_line_bytes: usize,
    pub max_chunk_bytes: usize,
    pub max_generation_bytes: usize,
    /// Reserved bytes of complete candidate sources, including failed checks.
    pub max_session_generation_bytes: usize,
    pub max_session_input_bytes: usize,
    pub max_session_output_bytes: usize,
    pub max_lines: usize,
    pub max_commands: usize,
    pub max_generations: usize,
    pub max_invocations: usize,
    pub max_session_steps: usize,
}
impl Default for ReplLimits {
    fn default() -> Self {
        Self {
            frontend: Limits::default(),
            runtime: RunLimits::default(),
            max_line_bytes: 16_384,
            max_chunk_bytes: 262_144,
            max_generation_bytes: 1_048_576,
            max_session_generation_bytes: 16_777_216,
            max_session_input_bytes: 4_194_304,
            max_session_output_bytes: 4_194_304,
            max_lines: 8192,
            max_commands: 1024,
            max_generations: 256,
            max_invocations: 128,
            max_session_steps: 100_000_000,
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionStats {
    pub commands: usize,
    pub generations: usize,
    pub invocation_attempts: usize,
    pub input_bytes: usize,
    pub output_bytes: usize,
    pub physical_lines: usize,
    pub charged_steps: usize,
    pub charged_generation_bytes: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    Eof,
    Quit,
    Limit,
}
#[derive(Clone, Debug)]
pub struct SessionReport {
    pub stop: StopReason,
    pub stats: SessionStats,
    pub diagnostics: usize,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Invocation {
    pub generation: usize,
    pub values: Vec<Scalar>,
    pub steps: usize,
}
#[derive(Clone, Debug)]
pub struct ReplError {
    pub source_name: String,
    pub line: usize,
    pub column: usize,
    pub diagnostic: Diagnostic,
    terminal: bool,
}
impl fmt::Display for ReplError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}:{}: {}: {}",
            self.source_name, self.line, self.column, self.diagnostic.code, self.diagnostic.message
        )
    }
}
impl std::error::Error for ReplError {}
impl ReplError {
    pub fn terminal(&self) -> bool {
        self.terminal
    }
}
fn error(code: &'static str, message: impl Into<String>, terminal: bool) -> ReplError {
    ReplError {
        source_name: "<repl-command>".into(),
        line: 1,
        column: 1,
        diagnostic: Diagnostic::new(code, message, Span::default()),
        terminal,
    }
}
fn position(text: &str, offset: usize) -> (usize, usize) {
    let mut at = offset.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let prefix = &text[..at];
    (
        prefix.bytes().filter(|b| *b == b'\n').count() + 1,
        prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1,
    )
}
fn located(name: &str, text: &str, base_line: usize, diagnostic: Diagnostic) -> ReplError {
    let (line, column) = position(text, diagnostic.span.start);
    ReplError {
        source_name: name.into(),
        line: base_line + line - 1,
        column,
        diagnostic,
        terminal: false,
    }
}
#[derive(Clone, Debug)]
struct Declaration {
    name: String,
    text: String,
    origin: String,
    original_start: usize,
    line: usize,
    column: usize,
}
struct Generation {
    number: usize,
    source: String,
    declarations: Vec<Declaration>,
    ranges: Vec<Span>,
    program: CheckedProgram,
    native: Option<NativeGeneration>,
}
fn locate_declaration(
    declarations: &[Declaration],
    ranges: &[Span],
    mut diagnostic: Diagnostic,
) -> ReplError {
    let index = ranges
        .iter()
        .position(|range| diagnostic.span.start >= range.start && diagnostic.span.start < range.end)
        .unwrap_or_else(|| ranges.len().saturating_sub(1));
    let declaration = &declarations[index];
    let range = ranges[index];
    let relative_start = diagnostic
        .span
        .start
        .saturating_sub(range.start)
        .min(declaration.text.len());
    let relative_end = diagnostic
        .span
        .end
        .saturating_sub(range.start)
        .min(declaration.text.len())
        .max(relative_start);
    let (line, column) = position(&declaration.text, relative_start);
    diagnostic.span = Span::new(
        declaration.original_start + relative_start,
        declaration.original_start + relative_end,
    );
    ReplError {
        source_name: declaration.origin.clone(),
        line: declaration.line + line - 1,
        column: if line == 1 {
            declaration.column + column - 1
        } else {
            column
        },
        diagnostic,
        terminal: false,
    }
}
impl Generation {
    fn locate(&self, diagnostic: Diagnostic) -> ReplError {
        locate_declaration(&self.declarations, &self.ranges, diagnostic)
    }
}

pub struct Repl {
    limits: ReplLimits,
    profile: LanguageProfile,
    backend: ExecutionBackend,
    jit: Option<ScalarJit>,
    terminal_native_error: Option<ReplError>,
    stats: SessionStats,
    current: Option<Generation>,
}
impl fmt::Debug for Repl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Repl")
            .field("limits", &self.limits)
            .field("profile", &self.profile)
            .field("backend", &self.backend)
            .field("stats", &self.stats)
            .field("generation", &self.generation())
            .finish_non_exhaustive()
    }
}
impl Repl {
    pub fn new(limits: ReplLimits) -> Result<Self, ReplError> {
        Self::with_profile(limits, LanguageProfile::Legacy)
    }
    /// Select a language profile once for the entire source session.
    pub fn with_profile(limits: ReplLimits, profile: LanguageProfile) -> Result<Self, ReplError> {
        Self::with_backend(limits, profile, ExecutionBackend::Reference)
    }
    /// Load the selected backend before accepting any session input.
    pub fn with_backend(
        limits: ReplLimits,
        profile: LanguageProfile,
        backend: ExecutionBackend,
    ) -> Result<Self, ReplError> {
        Self::with_backend_options(limits, profile, backend, None)
    }
    pub fn with_private_jit_cache(
        limits: ReplLimits,
        profile: LanguageProfile,
        path: &std::path::Path,
    ) -> Result<Self, ReplError> {
        Self::with_backend_options(
            limits,
            profile,
            ExecutionBackend::ExperimentalLlvmOrc,
            Some(path),
        )
    }
    fn with_backend_options(
        limits: ReplLimits,
        profile: LanguageProfile,
        backend: ExecutionBackend,
        cache: Option<&std::path::Path>,
    ) -> Result<Self, ReplError> {
        if profile.is_cpu() {
            return Err(error(
                "Q100",
                "CPU source execution and persistent controls are not admitted by the REPL",
                true,
            ));
        }
        if profile.is_data() {
            return Err(error(
                "Q100",
                "data profile REPL sessions are not implemented",
                true,
            ));
        }
        if cache.is_some() && backend != ExecutionBackend::ExperimentalLlvmOrc {
            return Err(error(
                "Q100",
                "a private JIT cache requires experimental native execution",
                true,
            ));
        }
        let f = &limits.frontend;
        let r = &limits.runtime;
        let bounds = [
            (limits.max_line_bytes, 65_536),
            (limits.max_chunk_bytes, 1_048_576),
            (limits.max_generation_bytes, 1_048_576),
            (limits.max_session_generation_bytes, 268_435_456),
            (limits.max_session_input_bytes, 16_777_216),
            (limits.max_session_output_bytes, 16_777_216),
            (limits.max_lines, 65_536),
            (limits.max_commands, 4096),
            (limits.max_generations, 1024),
            (limits.max_invocations, 1024),
            (limits.max_session_steps, 100_000_000),
            (f.max_source_bytes, 1_048_576),
            (f.max_tokens, 100_000),
            (f.max_depth, 128),
            (f.max_steps, 1_000_000),
            (f.max_functions, 4096),
            (f.max_locals, 4096),
            (f.max_stack_items, 65_536),
            (r.max_steps, 10_000_000),
            (r.max_call_depth, 128),
            (r.max_control_frames, 128),
            (r.max_output_bytes, 1_048_576),
            (r.max_stack_values, 65_536),
            (r.max_heap_bytes, 16_777_216),
        ];
        if bounds.iter().any(|(value, max)| *value == 0 || value > max) {
            return Err(error(
                "Q100",
                "REPL limit configuration is outside the bounded profile",
                true,
            ));
        }
        let jit = match backend {
            ExecutionBackend::Reference => None,
            ExecutionBackend::ExperimentalLlvmOrc => Some(
                match cache {
                    Some(path) => ScalarJit::load_pinned_local_llvm_with_cache(path),
                    None => ScalarJit::load_pinned_local_llvm(),
                }
                .map_err(|diagnostic| ReplError {
                    source_name: "<repl-backend>".into(),
                    line: 1,
                    column: 1,
                    diagnostic,
                    terminal: true,
                })?,
            ),
        };
        Ok(Self {
            limits,
            profile,
            backend,
            jit,
            terminal_native_error: None,
            stats: SessionStats::default(),
            current: None,
        })
    }
    pub fn generation(&self) -> Option<usize> {
        self.current.as_ref().map(|g| g.number)
    }
    pub fn profile(&self) -> LanguageProfile {
        self.profile
    }
    pub fn backend(&self) -> ExecutionBackend {
        self.backend
    }
    /// Number of live native engines, including code retained outside this REPL.
    pub fn live_native_generations(&self) -> usize {
        self.jit.as_ref().map_or(0, ScalarJit::live_generations)
    }
    /// Observe bounded native compiler/session/cleanup diagnostics, including
    /// late errors from engines quarantined while a code handle was released.
    pub fn take_native_cleanup_diagnostics(&self) -> Vec<Diagnostic> {
        self.jit
            .as_ref()
            .map_or_else(Vec::new, ScalarJit::take_cleanup_diagnostics)
    }
    pub fn take_native_cache_diagnostics(&self) -> Vec<Diagnostic> {
        self.jit
            .as_ref()
            .map_or_else(Vec::new, ScalarJit::take_cache_diagnostics)
    }
    /// Detach an immutable scalar code handle from the current generation.
    /// Its calls have separate invocation limits and do not belong to the
    /// REPL's session accounting. Retention still occupies this loader's engine quota.
    pub fn native_handle(&self, function: &str) -> Result<NativeFunction, ReplError> {
        let generation = self
            .current
            .as_ref()
            .ok_or_else(|| error("Q101", "no committed source generation", false))?;
        if !generation.declarations.iter().any(|d| d.name == function) {
            return Err(error(
                "Q101",
                "entry must name an original source declaration",
                false,
            ));
        }
        generation
            .native
            .as_ref()
            .ok_or_else(|| error("Q101", "current backend has no native code handles", false))?
            .function(function)
            .and_then(|handle| {
                handle.with_repl_origins(
                    generation
                        .declarations
                        .iter()
                        .zip(&generation.ranges)
                        .map(|(declaration, range)| {
                            (
                                declaration.origin.clone(),
                                *range,
                                declaration.original_start,
                            )
                        })
                        .collect(),
                )
            })
            .map_err(|diagnostic| generation.locate(diagnostic))
    }
    /// Immutable certificate for the current complete source generation.
    pub fn checked_program(&self) -> Option<&CheckedProgram> {
        self.current.as_ref().map(|g| &g.program)
    }
    pub fn source(&self) -> Option<&str> {
        self.current.as_ref().map(|g| g.source.as_str())
    }
    pub fn stats(&self) -> &SessionStats {
        &self.stats
    }
    fn check_native_health(&mut self) -> Result<(), ReplError> {
        if let Some(failure) = &self.terminal_native_error {
            return Err(failure.clone());
        }
        let diagnostics = self
            .jit
            .as_ref()
            .map_or_else(Vec::new, ScalarJit::take_terminal_diagnostics);
        let Some(first) = diagnostics.first() else {
            return Ok(());
        };
        const MAX_SUMMARY_BYTES: usize = 4096;
        const TRUNCATION: &str = " [diagnostic truncated]";
        let mut message = format!(
            "native backend terminal failure ({} queued diagnostics): ",
            diagnostics.len()
        );
        let available = MAX_SUMMARY_BYTES.saturating_sub(message.len());
        if first.message.len() <= available {
            message.push_str(&first.message);
        } else {
            let mut end = available.saturating_sub(TRUNCATION.len());
            while !first.message.is_char_boundary(end) {
                end -= 1;
            }
            message.push_str(&first.message[..end]);
            message.push_str(TRUNCATION);
        }
        let failure = ReplError {
            source_name: "<repl-backend>".into(),
            line: 1,
            column: 1,
            diagnostic: Diagnostic::new(first.code, message, Span::default()),
            terminal: true,
        };
        self.terminal_native_error = Some(failure.clone());
        Err(failure)
    }
    fn request(&mut self) -> Result<(), ReplError> {
        self.check_native_health()?;
        if self.stats.commands >= self.limits.max_commands {
            return Err(error("Q100", "session command budget exhausted", true));
        }
        self.stats.commands += 1;
        Ok(())
    }
    fn input(&mut self, bytes: usize) -> Result<(), ReplError> {
        self.stats.input_bytes = self.stats.input_bytes.saturating_add(bytes);
        if self.stats.input_bytes > self.limits.max_session_input_bytes {
            Err(error("Q100", "session input byte budget exhausted", true))
        } else {
            Ok(())
        }
    }
    pub fn submit(&mut self, name: &str, source: &str) -> Result<usize, ReplError> {
        self.check_native_health()?;
        self.input(source.len())?;
        self.commit(name, source, 1)
    }
    fn commit(&mut self, name: &str, source: &str, base_line: usize) -> Result<usize, ReplError> {
        self.request()?;
        if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
            return Err(error(
                "Q101",
                "source name must be bounded and contain no controls",
                false,
            ));
        }
        if source.len() > self.limits.max_chunk_bytes {
            return Err(error("Q100", "source chunk byte budget exhausted", false));
        }
        if self.stats.generations >= self.limits.max_generations {
            return Err(error("Q100", "generation budget exhausted", false));
        }
        let tokens = lexer::lex(source, &self.limits.frontend)
            .map_err(|e| located(name, source, base_line, e))?;
        let parsed = parser::parse_source(&tokens, &self.limits.frontend, self.profile)
            .map_err(|e| located(name, source, base_line, e))?;
        if parsed.declarations.is_empty() {
            return Err(error(
                "Q101",
                "commit requires complete declarations",
                false,
            ));
        }
        let mut incoming = BTreeMap::new();
        let mut start = 0;
        for (index, declaration) in parsed.declarations.iter().enumerate() {
            let (declaration_name, span) = match declaration {
                crate::ast::Declaration::Function(f) => (&f.name, f.span),
                crate::ast::Declaration::GenericWord(w) => (&w.name, w.span),
            };
            let end = if index + 1 == parsed.declarations.len() {
                source.len()
            } else {
                span.end
            };
            if incoming
                .insert(declaration_name.as_str(), Span::new(start, end))
                .is_some()
            {
                return Err(located(
                    name,
                    source,
                    base_line,
                    Diagnostic::new(
                        "E0201",
                        "duplicate declaration in one submitted chunk",
                        span,
                    ),
                ));
            }
            start = end;
        }
        // Charge the final source and declaration arenas before cloning any retained
        // source text or replacement. A failed edit never acquires a generation.
        let old = self
            .current
            .as_ref()
            .map(|g| g.declarations.as_slice())
            .unwrap_or(&[]);
        let old_names: BTreeSet<_> = old.iter().map(|d| d.name.as_str()).collect();
        let count = old.len()
            + incoming
                .keys()
                .filter(|name| !old_names.contains(**name))
                .count();
        if count > self.limits.frontend.max_functions {
            return Err(error(
                "Q100",
                "generation declaration budget exhausted",
                false,
            ));
        }
        let retained = old
            .iter()
            .filter(|d| !incoming.contains_key(d.name.as_str()));
        let length = retained
            .map(|d| d.text.len())
            .chain(incoming.values().map(|s| s.end - s.start))
            .try_fold(0usize, |total, n| {
                total.checked_add(n).and_then(|n| n.checked_add(1))
            })
            .ok_or_else(|| error("Q100", "generation size overflow", false))?;
        if length > self.limits.max_generation_bytes
            || length > self.limits.frontend.max_source_bytes
        {
            return Err(error(
                "Q100",
                "generation source byte budget exhausted",
                false,
            ));
        }
        let charged = self
            .stats
            .charged_generation_bytes
            .checked_add(length)
            .filter(|n| *n <= self.limits.max_session_generation_bytes)
            .ok_or_else(|| {
                error(
                    "Q100",
                    "session candidate source byte budget exhausted",
                    true,
                )
            })?;
        self.stats.charged_generation_bytes = charged;
        let replacement = |declaration_name: &str| {
            let span = incoming[declaration_name];
            let (line, column) = position(source, span.start);
            Declaration {
                name: declaration_name.into(),
                text: source[span.start..span.end].into(),
                origin: name.into(),
                original_start: span.start,
                line: base_line + line - 1,
                column,
            }
        };
        let mut declarations = Vec::new();
        declarations
            .try_reserve(count)
            .map_err(|_| error("Q100", "declaration allocation failed", false))?;
        for previous in old {
            declarations.push(if incoming.contains_key(previous.name.as_str()) {
                replacement(&previous.name)
            } else {
                previous.clone()
            });
        }
        for declaration in &parsed.declarations {
            let declaration_name = match declaration {
                crate::ast::Declaration::Function(f) => &f.name,
                crate::ast::Declaration::GenericWord(w) => &w.name,
            };
            if !old_names.contains(declaration_name.as_str()) {
                declarations.push(replacement(declaration_name));
            }
        }
        let mut combined = String::new();
        combined
            .try_reserve(length)
            .map_err(|_| error("Q100", "generation allocation failed", false))?;
        let mut ranges = Vec::new();
        for declaration in &declarations {
            let start = combined.len();
            combined.push_str(&declaration.text);
            ranges.push(Span::new(start, combined.len()));
            combined.push('\n');
        }
        let program =
            match crate::compile_with_profile(&combined, &self.limits.frontend, self.profile) {
                Ok(program) => program,
                Err(diagnostic) => {
                    return Err(locate_declaration(&declarations, &ranges, diagnostic));
                }
            };
        // Materialize every admitted source entry before replacing either the
        // source certificate or code handles. The old engine remains owned on failure.
        let native = self.jit.as_ref().map(|jit| {
            jit.compile_generation(&program)
                .map_err(|diagnostic| locate_declaration(&declarations, &ranges, diagnostic))
        });
        self.check_native_health()?;
        let native = native.transpose()?;
        self.stats.generations += 1;
        let number = self.stats.generations;
        self.current = Some(Generation {
            number,
            source: combined,
            declarations,
            ranges,
            program,
            native,
        });
        // Destruction of an unretained old engine can report a late native
        // failure. Stop before announcing success; quarantined code is never
        // represented as executable rollback state.
        self.check_native_health()?;
        Ok(number)
    }
    pub fn reset(&mut self) -> Result<(), ReplError> {
        self.request()?;
        self.current = None;
        if let Some(jit) = &self.jit {
            jit.clear_incremental_cache();
        }
        self.check_native_health()?;
        Ok(())
    }
    fn output(&mut self, writer: &mut dyn Write, bytes: &[u8]) -> Result<(), ReplError> {
        let mut limited = QuotaWriter {
            writer,
            used: &mut self.stats.output_bytes,
            limit: self.limits.max_session_output_bytes,
        };
        limited
            .write_all(bytes)
            .map_err(|e| error("Q103", format!("REPL output failed: {e}"), true))
    }
    pub fn show(&mut self, writer: &mut dyn Write) -> Result<(), ReplError> {
        self.request()?;
        let text = match &self.current {
            Some(g) => format!("generation {}\n{}", g.number, g.source),
            None => "no committed generation\n".into(),
        };
        self.output(writer, text.as_bytes())
    }
    pub fn run(
        &mut self,
        function: &str,
        args: Vec<Scalar>,
        writer: &mut dyn Write,
    ) -> Result<Invocation, ReplError> {
        self.request()?;
        if self.profile.is_cpu() {
            return Err(error(
                "Q101",
                "CPU source execution and persistent controls are not admitted by the REPL",
                false,
            ));
        }
        if self.stats.invocation_attempts >= self.limits.max_invocations {
            return Err(error("Q100", "invocation budget exhausted", true));
        }
        self.stats.invocation_attempts += 1;
        let generation = self
            .current
            .as_ref()
            .ok_or_else(|| error("Q101", "no committed source generation", false))?;
        if !generation.declarations.iter().any(|d| d.name == function) {
            return Err(error(
                "Q101",
                "entry must name an original source declaration",
                false,
            ));
        }
        let signature = generation
            .program
            .signatures()
            .get(function)
            .ok_or_else(|| error("Q101", "unknown function in current generation", false))?;
        if signature
            .inputs
            .iter()
            .chain(&signature.outputs)
            .any(|ty| !ty.is_scalar())
        {
            return Err(error(
                "Q101",
                "REPL function boundary accepts and returns scalars only",
                false,
            ));
        }
        if signature.inputs.len() != args.len()
            || !signature.inputs.iter().copied().eq(args
                .iter()
                .copied()
                .map(|arg| crate::ast::InterfaceSort::Data(arg.ty())))
        {
            return Err(error(
                "Q101",
                "typed scalar arguments disagree with function signature",
                false,
            ));
        }
        let remaining = self
            .limits
            .max_session_steps
            .saturating_sub(self.stats.charged_steps);
        if remaining == 0 {
            return Err(error(
                "Q100",
                "session execution step budget exhausted",
                true,
            ));
        }
        let allowance = self.limits.runtime.max_steps.min(remaining);
        self.stats.charged_steps += allowance;
        let mut runtime = self.limits.runtime.clone();
        runtime.max_steps = allowance;
        runtime.max_output_bytes = runtime.max_output_bytes.min(
            self.limits
                .max_session_output_bytes
                .saturating_sub(self.stats.output_bytes),
        );
        let mut limited = QuotaWriter {
            writer,
            used: &mut self.stats.output_bytes,
            limit: self.limits.max_session_output_bytes,
        };
        let arguments: Vec<_> = args.into_iter().map(Scalar::value).collect();
        let (run_values, steps) = if let Some(native) = &generation.native {
            let native_function = native
                .function(function)
                .map_err(|d| generation.locate(d))?;
            match native_function.run_with_writer(&arguments, &runtime, &mut limited) {
                Ok(run) => (run.values, run.steps),
                Err(failure) => {
                    // Failed invocations spend their full reservation, matching
                    // the established session contract of reference execution.
                    let terminal = failure.diagnostic.code == "R104";
                    let mut e = generation.locate(failure.diagnostic);
                    e.terminal = terminal;
                    return Err(e);
                }
            }
        } else {
            let run = eval::execute_with_writer(
                &generation.program,
                function,
                arguments,
                &runtime,
                &mut limited,
            )
            .map_err(|diagnostic| {
                let terminal = diagnostic.code == "R104";
                let mut e = generation.locate(diagnostic);
                e.terminal = terminal;
                e
            })?;
            (run.values, run.steps)
        };
        self.stats.charged_steps -= allowance.saturating_sub(steps);
        let mut values = Vec::new();
        for value in run_values {
            values.push(match value {
                Value::I32(v) => Scalar::I32(v),
                Value::I64(v) => Scalar::I64(v),
                Value::F32(v) => Scalar::F32(v),
                Value::F64(v) => Scalar::F64(v),
                Value::Bool(v) => Scalar::Bool(v),
                #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
                Value::Shared(_) | Value::Owned(_) => {
                    return Err(error(
                        "Q101",
                        "shared owner cannot escape the scalar REPL boundary",
                        true,
                    ));
                }
                Value::Octets(_) | Value::Buffer(_) => {
                    return Err(error(
                        "Q101",
                        "runtime resource cannot escape the REPL boundary",
                        true,
                    ));
                }
                Value::Record(_) | Value::Variant(_) => {
                    return Err(error(
                        "Q101",
                        "runtime aggregate cannot escape the scalar REPL boundary",
                        true,
                    ));
                }
            });
        }
        Ok(Invocation {
            generation: generation.number,
            values,
            steps,
        })
    }
}
struct QuotaWriter<'a> {
    writer: &'a mut dyn Write,
    used: &'a mut usize,
    limit: usize,
}
impl Write for QuotaWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(*self.used) {
            return Err(io::Error::other("session output byte budget exhausted"));
        }
        let count = self.writer.write(bytes)?;
        if count > bytes.len() {
            return Err(io::Error::other("writer violated byte count contract"));
        }
        *self.used += count;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}
fn scalar_literal(text: &str, limits: &Limits) -> Result<Scalar, ReplError> {
    let literal_tokens =
        lexer::lex(text, limits).map_err(|_| error("Q101", "invalid scalar argument", false))?;
    if literal_tokens.len() != 1
        || literal_tokens[0].span != Span::new(0, text.len())
        || !matches!(literal_tokens[0].kind, lexer::TokenKind::Atom(_))
    {
        return Err(error(
            "Q101",
            "argument must be exactly one complete literal token",
            false,
        ));
    }
    let wrapped = format!("fn __repl_argument(){{{text}}}");
    let tokens = lexer::lex(&wrapped, limits)
        .map_err(|_| error("Q101", "invalid scalar argument", false))?;
    let parsed = parser::parse(&tokens, limits)
        .map_err(|_| error("Q101", "invalid scalar literal argument", false))?;
    if parsed.functions.len() != 1 || parsed.functions[0].body.len() != 1 {
        return Err(error(
            "Q101",
            "each argument must be one scalar literal",
            false,
        ));
    }
    match &parsed.functions[0].body[0].kind {
        NodeKind::Push(value) => Ok(match value {
            Literal::I32(v) => Scalar::I32(*v),
            Literal::I64(v) => Scalar::I64(*v),
            Literal::F32(v) => Scalar::F32(*v),
            Literal::F64(v) => Scalar::F64(*v),
            Literal::Bool(v) => Scalar::Bool(*v),
        }),
        _ => Err(error(
            "Q101",
            "argument words are not executed; a scalar literal is required",
            false,
        )),
    }
}

/// The caller owns stream capabilities. Blocking host I/O has no wall-clock guarantee.
pub fn serve(
    reader: &mut dyn Read,
    writer: &mut dyn Write,
    limits: ReplLimits,
) -> Result<SessionReport, ReplError> {
    serve_with_profile(reader, writer, limits, LanguageProfile::Legacy)
}

/// Each stream has one immutable profile, including after reset.
pub fn serve_with_profile(
    reader: &mut dyn Read,
    writer: &mut dyn Write,
    limits: ReplLimits,
    profile: LanguageProfile,
) -> Result<SessionReport, ReplError> {
    serve_with_backend(reader, writer, limits, profile, ExecutionBackend::Reference)
}

/// Each stream has one immutable execution backend, including after reset.
pub fn serve_with_backend(
    reader: &mut dyn Read,
    writer: &mut dyn Write,
    limits: ReplLimits,
    profile: LanguageProfile,
    backend: ExecutionBackend,
) -> Result<SessionReport, ReplError> {
    serve_with_backend_and_cache(reader, writer, limits, profile, backend, None)
}
pub fn serve_with_backend_and_cache(
    reader: &mut dyn Read,
    writer: &mut dyn Write,
    limits: ReplLimits,
    profile: LanguageProfile,
    backend: ExecutionBackend,
    cache: Option<&std::path::Path>,
) -> Result<SessionReport, ReplError> {
    let repl = Repl::with_backend_options(limits, profile, backend, cache)?;
    serve_session(reader, writer, repl)
}

fn serve_session(
    reader: &mut dyn Read,
    writer: &mut dyn Write,
    mut repl: Repl,
) -> Result<SessionReport, ReplError> {
    let mut pending = String::new();
    let mut pending_line = 1;
    let mut diagnostics = 0;
    loop {
        repl.check_native_health()?;
        let mut bytes = Vec::new();
        let mut overflow = false;
        let mut eof = false;
        loop {
            let mut byte = [0u8; 1];
            match reader.read(&mut byte) {
                Ok(0) => {
                    eof = true;
                    break;
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(error("Q103", format!("REPL input failed: {e}"), true)),
            }
            if let Err(e) = repl.input(1) {
                diagnostics += 1;
                repl.output(writer, format!("{e}\n").as_bytes())?;
                return Ok(SessionReport {
                    stop: StopReason::Limit,
                    stats: repl.stats,
                    diagnostics,
                });
            }
            if bytes.len() < repl.limits.max_line_bytes {
                bytes.push(byte[0]);
            } else {
                overflow = true;
            }
            if byte[0] == b'\n' {
                break;
            }
        }
        if bytes.is_empty() && eof {
            repl.check_native_health()?;
            if !pending.is_empty() {
                diagnostics += 1;
                repl.output(
                    writer,
                    b"<repl-input>: Q102: EOF discarded uncommitted source\n",
                )?;
            }
            writer
                .flush()
                .map_err(|e| error("Q103", format!("REPL output flush failed: {e}"), true))?;
            return Ok(SessionReport {
                stop: StopReason::Eof,
                stats: repl.stats,
                diagnostics,
            });
        }
        repl.stats.physical_lines += 1;
        if repl.stats.physical_lines > repl.limits.max_lines {
            let e = error("Q100", "session line budget exhausted", true);
            diagnostics += 1;
            repl.output(writer, format!("{e}\n").as_bytes())?;
            return Ok(SessionReport {
                stop: StopReason::Limit,
                stats: repl.stats,
                diagnostics,
            });
        }
        let line_number = repl.stats.physical_lines;
        let line = if overflow {
            pending.clear();
            Err(error("Q100", "input line byte budget exhausted", false))
        } else {
            String::from_utf8(bytes).map_err(|_| {
                pending.clear();
                error("Q102", "input line is not UTF-8", false)
            })
        };
        let result = match line {
            Err(e) => {
                repl.request()?;
                Err(e)
            }
            Ok(line) => {
                let trimmed = line.trim();
                if trimmed.starts_with(':') {
                    let words: Vec<_> = trimmed.split_whitespace().collect();
                    match words.as_slice() {
                        [":commit"] => {
                            let chunk = std::mem::take(&mut pending);
                            repl.commit("<repl-input>", &chunk, pending_line)
                                .and_then(|number| {
                                    repl.output(
                                        writer,
                                        format!("committed generation {number}\n").as_bytes(),
                                    )
                                })
                        }
                        [":reset"] => {
                            pending.clear();
                            repl.reset().and_then(|()| repl.output(writer, b"reset\n"))
                        }
                        [":show"] => repl.show(writer),
                        [":quit"] => {
                            repl.request()?;
                            writer.flush().map_err(|e| {
                                error("Q103", format!("REPL flush failed: {e}"), true)
                            })?;
                            return Ok(SessionReport {
                                stop: StopReason::Quit,
                                stats: repl.stats,
                                diagnostics,
                            });
                        }
                        [":run", function, args @ ..] => {
                            let values = args
                                .iter()
                                .map(|arg| scalar_literal(arg, &repl.limits.frontend))
                                .collect::<Result<Vec<_>, _>>();
                            match values {
                                Ok(values) => repl.run(function, values, writer).and_then(|run| {
                                    for value in run.values {
                                        repl.output(
                                            writer,
                                            format!("=> {}\n", value.display()).as_bytes(),
                                        )?;
                                    }
                                    Ok(())
                                }),
                                Err(e) => {
                                    repl.request()?;
                                    Err(e)
                                }
                            }
                        }
                        _ => {
                            repl.request()?;
                            Err(error(
                                "Q101",
                                "unknown command or invalid command arguments",
                                false,
                            ))
                        }
                    }
                } else if pending
                    .len()
                    .checked_add(line.len())
                    .is_none_or(|n| n > repl.limits.max_chunk_bytes)
                {
                    pending.clear();
                    repl.request()?;
                    Err(error(
                        "Q100",
                        "pending source chunk byte budget exhausted",
                        false,
                    ))
                } else {
                    if pending.is_empty() {
                        pending_line = line_number;
                    }
                    pending.push_str(&line);
                    Ok(())
                }
            }
        };
        for diagnostic in repl.take_native_cache_diagnostics() {
            diagnostics += 1;
            repl.output(
                writer,
                format!(
                    "<repl-cache>:1:1: {}: {}\n",
                    diagnostic.code, diagnostic.message
                )
                .as_bytes(),
            )?;
        }
        if let Err(mut e) = result {
            diagnostics += 1;
            if e.source_name == "<repl-command>" {
                e.source_name = "<repl-input>".into();
                e.line = line_number;
            }
            if e.diagnostic.code == "Q103" || e.diagnostic.code == "R104" {
                return Err(e);
            }
            repl.output(writer, format!("{e}\n").as_bytes())?;
            if e.terminal {
                return Ok(SessionReport {
                    stop: StopReason::Limit,
                    stats: repl.stats,
                    diagnostics,
                });
            }
        }
    }
}

#[cfg(test)]
mod native_diagnostic_tests {
    use super::*;

    // These cases model a queued reporter failure. They do not claim that an
    // actual LLVM destruction failure happened during this successful SDK run.
    #[test]
    fn modeled_pending_native_cleanup_failure_preserves_current_certificate_and_latches() {
        let mut repl = Repl::with_backend(
            ReplLimits::default(),
            LanguageProfile::Legacy,
            ExecutionBackend::ExperimentalLlvmOrc,
        )
        .unwrap();
        repl.submit("good.kh", "fn answer()->i64{42}").unwrap();
        let certificate = repl.checked_program().unwrap().clone();
        let source = repl.source().unwrap().to_owned();
        repl.jit
            .as_ref()
            .unwrap()
            .inject_terminal_diagnostic(Diagnostic::new(
                "J001",
                "modeled queued cleanup failure",
                Span::default(),
            ));
        let failure = repl.reset().unwrap_err();
        assert!(failure.terminal());
        assert_eq!(failure.source_name, "<repl-backend>");
        assert!(
            failure
                .diagnostic
                .message
                .contains("modeled queued cleanup failure")
        );
        assert_eq!(repl.checked_program().unwrap(), &certificate);
        assert_eq!(repl.source(), Some(source.as_str()));
        let mut output = Vec::new();
        let again = repl.run("answer", vec![], &mut output).unwrap_err();
        assert_eq!(again.diagnostic, failure.diagnostic);
        assert!(output.is_empty());
    }

    #[test]
    fn modeled_pending_native_cleanup_failure_stops_stream_before_success_or_input() {
        let repl = Repl::with_backend(
            ReplLimits::default(),
            LanguageProfile::Legacy,
            ExecutionBackend::ExperimentalLlvmOrc,
        )
        .unwrap();
        repl.jit
            .as_ref()
            .unwrap()
            .inject_terminal_diagnostic(Diagnostic::new(
                "J001",
                "modeled stream cleanup failure",
                Span::default(),
            ));
        let mut input = io::Cursor::new(b":reset\n:quit\n");
        let mut output = Vec::new();
        let failure = serve_session(&mut input, &mut output, repl).unwrap_err();
        assert!(failure.terminal());
        assert_eq!(input.position(), 0);
        assert!(output.is_empty());
    }

    #[test]
    fn modeled_native_diagnostic_summary_is_bounded_and_valid_utf8() {
        let mut repl = Repl::with_backend(
            ReplLimits::default(),
            LanguageProfile::Legacy,
            ExecutionBackend::ExperimentalLlvmOrc,
        )
        .unwrap();
        for _ in 0..3 {
            repl.jit
                .as_ref()
                .unwrap()
                .inject_terminal_diagnostic(Diagnostic::new(
                    "J001",
                    "界".repeat(4096),
                    Span::default(),
                ));
        }
        let failure = repl.reset().unwrap_err();
        assert!(failure.terminal());
        assert!(failure.diagnostic.message.len() <= 4096);
        assert!(failure.diagnostic.message.contains("3 queued"));
        assert!(failure.diagnostic.message.contains("truncated"));
    }
}
