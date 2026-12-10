//! Experimental Debug Adapter Protocol server over the bounded reference evaluator.
//!
//! Scope. Source-line breakpoints, continue, line-granular step in/over/out, stack
//! frames, locals/operand-stack variables and program output, for the Legacy,
//! row-effects and annotated-generics profiles, one `main` entry, one thread.
//! The evaluator runs on a private thread under the ordinary `RunLimits`; nothing
//! native, JIT, Wasm or GPU is debugged here. This is not DAP over `lldb-dap` and
//! not a native-debug claim (see `native-debug.md` for that separate contract).
//!
//! Authority. The adapter reads exactly one `.kh` file named by `launch`, which must
//! lie strictly below the operator-supplied source root. It never writes files,
//! runs shells, attaches to processes, listens on sockets or evaluates expressions:
//! breakpoint conditions, hit counts, log messages, `evaluate`, `setVariable`,
//! `attach`, `restart` and every other unlisted request are refused with typed
//! errors. Opening a source or setting a breakpoint never starts execution; only
//! `configurationDone` after a successful `launch` does.
use crate::ast::{Block, NodeKind};
use crate::check::LanguageProfile;
use crate::eval::RunLimits;
use crate::eval::debug::{ExecutionObserver, FrameState, FrameView, SnapshotLimits, Variable};
use crate::source::{Diagnostic, Limits, Span};
use serde_json::{Map, Value as Json, json};
use std::collections::BTreeSet;
use std::fmt;
use std::fs::File;
use std::io::{self, BufRead, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// Typed refusal codes. The numeric id is stable; `name` is the response `message`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    UnsupportedRequest,
    UnsupportedProfile,
    InvalidArguments,
    UnsupportedArgument,
    LaunchDenied,
    SourceUnreadable,
    CompileFailed,
    NotStopped,
    WrongState,
    BudgetExceeded,
}

impl Refusal {
    pub const fn id(self) -> u32 {
        match self {
            Self::UnsupportedRequest => 1001,
            Self::UnsupportedProfile => 1002,
            Self::InvalidArguments => 1003,
            Self::UnsupportedArgument => 1004,
            Self::LaunchDenied => 1005,
            Self::SourceUnreadable => 1006,
            Self::CompileFailed => 1007,
            Self::NotStopped => 1008,
            Self::WrongState => 1009,
            Self::BudgetExceeded => 1010,
        }
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::UnsupportedRequest => "unsupported_request",
            Self::UnsupportedProfile => "unsupported_profile",
            Self::InvalidArguments => "invalid_arguments",
            Self::UnsupportedArgument => "unsupported_argument",
            Self::LaunchDenied => "launch_denied",
            Self::SourceUnreadable => "source_unreadable",
            Self::CompileFailed => "compile_failed",
            Self::NotStopped => "not_stopped",
            Self::WrongState => "wrong_state",
            Self::BudgetExceeded => "budget_exceeded",
        }
    }
}

struct Rejected {
    kind: Refusal,
    detail: String,
}
fn refuse<T>(kind: Refusal, detail: impl Into<String>) -> Result<T, Rejected> {
    Err(Rejected {
        kind,
        detail: detail.into(),
    })
}

#[derive(Debug)]
pub enum DapError {
    Io(io::Error),
    Protocol(&'static str),
    UnsupportedProfile(&'static str),
    Config(String),
}
impl fmt::Display for DapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "DAP I/O failed: {error}"),
            Self::Protocol(message) => write!(f, "DAP protocol error: {message}"),
            Self::UnsupportedProfile(name) => write!(
                f,
                "DAP configuration refused: unsupported_profile: the debug adapter supports legacy, row-effects-experiment-0 and annotated-generics-experiment-0, not {name}"
            ),
            Self::Config(message) => write!(f, "DAP configuration refused: {message}"),
        }
    }
}
impl std::error::Error for DapError {}
impl From<io::Error> for DapError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Explicit budgets. All are ceilings; none is raised by a client request.
#[derive(Clone, Debug)]
pub struct DapLimits {
    pub max_header_bytes: usize,
    pub max_message_bytes: usize,
    pub max_output_message_bytes: usize,
    pub max_breakpoints: usize,
    pub max_frames: usize,
    pub max_variables: usize,
    pub max_children: usize,
    pub max_preview_elements: usize,
    pub max_value_chars: usize,
    pub max_output_event_bytes: usize,
    pub run: RunLimits,
}
impl Default for DapLimits {
    fn default() -> Self {
        Self {
            max_header_bytes: 1024,
            max_message_bytes: 1_048_576,
            max_output_message_bytes: 2_097_152,
            max_breakpoints: 256,
            max_frames: 128,
            max_variables: 128,
            max_children: 64,
            max_preview_elements: 8,
            max_value_chars: 256,
            max_output_event_bytes: 8192,
            run: RunLimits::default(),
        }
    }
}

const SUPPORTED_PROFILES: [LanguageProfile; 3] = [
    LanguageProfile::Legacy,
    LanguageProfile::RowEffectsExperiment0,
    LanguageProfile::AnnotatedGenericsExperiment0,
];

/// Trusted, operator-chosen adapter configuration (argv, not DAP requests).
#[derive(Clone, Debug)]
pub struct DapConfig {
    profile: LanguageProfile,
    source_root: PathBuf,
    limits: DapLimits,
}
impl DapConfig {
    /// `source_root` must be an existing absolute directory; it is canonicalized.
    pub fn new(profile: LanguageProfile, source_root: &Path) -> Result<Self, DapError> {
        if !SUPPORTED_PROFILES.contains(&profile) {
            return Err(DapError::UnsupportedProfile(profile.name()));
        }
        if !source_root.is_absolute() {
            return Err(DapError::Config(
                "the source root must be an absolute directory".into(),
            ));
        }
        let source_root = source_root
            .canonicalize()
            .map_err(|e| DapError::Config(format!("source root unavailable: {e}")))?;
        if !source_root.is_dir() {
            return Err(DapError::Config(
                "the source root is not a directory".into(),
            ));
        }
        Ok(Self {
            profile,
            source_root,
            limits: DapLimits::default(),
        })
    }
    pub fn limits(&self) -> &DapLimits {
        &self.limits
    }
}

// ---------------------------------------------------------------- framing

fn read_frame(reader: &mut impl BufRead, limits: &DapLimits) -> Result<Option<Vec<u8>>, DapError> {
    let mut header = Vec::new();
    loop {
        let mut byte = [0];
        if reader.read(&mut byte)? == 0 {
            return if header.is_empty() {
                Ok(None)
            } else {
                Err(DapError::Protocol("truncated DAP header"))
            };
        }
        if header.len() >= limits.max_header_bytes {
            return Err(DapError::Protocol("DAP header budget exceeded"));
        }
        if !byte[0].is_ascii() {
            return Err(DapError::Protocol("non-ASCII DAP header"));
        }
        header.push(byte[0]);
        if header.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let text = std::str::from_utf8(&header)
        .map_err(|_| DapError::Protocol("non-ASCII DAP header"))?
        .trim_end_matches("\r\n");
    let mut length = None;
    for line in text.split("\r\n") {
        let (name, value) = line
            .split_once(':')
            .ok_or(DapError::Protocol("invalid DAP header"))?;
        if !name.eq_ignore_ascii_case("content-length") {
            return Err(DapError::Protocol("unsupported DAP header"));
        }
        let value = value.trim();
        if length.is_some() || value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
            return Err(DapError::Protocol("invalid or duplicate Content-Length"));
        }
        length = Some(
            value
                .parse::<usize>()
                .map_err(|_| DapError::Protocol("invalid Content-Length"))?,
        );
    }
    let length = length.ok_or(DapError::Protocol("missing Content-Length"))?;
    if length > limits.max_message_bytes {
        return Err(DapError::Protocol("DAP message budget exceeded"));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok(Some(body))
}

struct Sink {
    writer: Box<dyn Write + Send>,
    seq: i64,
}
/// Serialized, ordered, bounded output shared by the request loop and the debuggee.
struct Out {
    sink: Mutex<Sink>,
    closed: AtomicBool,
    maximum: usize,
}
impl Out {
    fn send(&self, mut message: Json) -> io::Result<()> {
        if self.closed.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut sink = self.sink.lock().unwrap_or_else(|e| e.into_inner());
        sink.seq += 1;
        message["seq"] = json!(sink.seq);
        let body = serde_json::to_vec(&message).map_err(io::Error::other)?;
        if body.len() > self.maximum {
            return Err(io::Error::other("DAP output budget exceeded"));
        }
        write!(sink.writer, "Content-Length: {}\r\n\r\n", body.len())?;
        sink.writer.write_all(&body)?;
        sink.writer.flush()
    }
    fn event(&self, name: &str, body: Json) -> io::Result<()> {
        self.send(json!({"type": "event", "event": name, "body": body}))
    }
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }
}

// ---------------------------------------------------------------- source

struct SourceInfo {
    path: String,
    name: String,
    text: String,
    line_starts: Vec<usize>,
    executable_lines: BTreeSet<usize>,
}
impl SourceInfo {
    fn line_of(&self, offset: usize) -> usize {
        self.line_starts.partition_point(|start| *start <= offset)
    }
    /// 1-based line and UTF-16 column, as the adapter advertises.
    fn position(&self, offset: usize) -> (usize, usize) {
        let line = self.line_of(offset).max(1);
        let start = self.line_starts.get(line - 1).copied().unwrap_or(0);
        let column = self
            .text
            .get(start..offset.min(self.text.len()))
            .map_or(offset.saturating_sub(start), |s| s.encode_utf16().count());
        (line, column + 1)
    }
}
fn line_starts(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut starts = vec![0];
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\n' => starts.push(index + 1),
            b'\r' if bytes.get(index + 1) != Some(&b'\n') => starts.push(index + 1),
            _ => {}
        }
        index += 1;
    }
    starts
}
fn child_blocks(kind: &NodeKind) -> Vec<&Block> {
    match kind {
        NodeKind::If {
            then_body,
            else_body,
        } => vec![then_body, else_body],
        NodeKind::While { condition, body } => vec![condition, body],
        NodeKind::OctetWith { body, .. }
        | NodeKind::FieldWith { body, .. }
        | NodeKind::FieldWithExpr { body, .. } => vec![body],
        NodeKind::SharedMatch {
            success_body,
            failure_body,
            ..
        } => vec![success_body, failure_body],
        NodeKind::VariantMatch { arms, .. } | NodeKind::VariantMatchExpr { arms, .. } => {
            arms.iter().map(|(_, body)| body).collect()
        }
        _ => Vec::new(),
    }
}
fn collect_lines(block: &Block, source: &SourceInfoDraft, lines: &mut BTreeSet<usize>) {
    for node in block {
        lines.insert(source.line_of(node.span.start));
        for child in child_blocks(&node.kind) {
            collect_lines(child, source, lines);
        }
    }
}
struct SourceInfoDraft<'a> {
    line_starts: &'a [usize],
}
impl SourceInfoDraft<'_> {
    fn line_of(&self, offset: usize) -> usize {
        self.line_starts.partition_point(|start| *start <= offset)
    }
}

fn read_source(config: &DapConfig, requested: &str) -> Result<(String, String), Rejected> {
    let path = Path::new(requested);
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return refuse(
            Refusal::LaunchDenied,
            "program must be an absolute path without . or .. components",
        );
    }
    if path.extension().and_then(|e| e.to_str()) != Some("kh") {
        return refuse(Refusal::LaunchDenied, "program must be a .kh source file");
    }
    let canonical = path.canonicalize().map_err(|e| Rejected {
        kind: Refusal::SourceUnreadable,
        detail: format!("program is unavailable: {e}"),
    })?;
    if canonical != path
        || !canonical.starts_with(&config.source_root)
        || canonical == config.source_root
    {
        return refuse(
            Refusal::LaunchDenied,
            "program must be a non-symlink path strictly inside the operator source root",
        );
    }
    let file = File::open(&canonical).map_err(|e| Rejected {
        kind: Refusal::SourceUnreadable,
        detail: format!("program cannot be opened: {e}"),
    })?;
    let metadata = file.metadata().map_err(|e| Rejected {
        kind: Refusal::SourceUnreadable,
        detail: format!("program metadata unavailable: {e}"),
    })?;
    let maximum = Limits::default().max_source_bytes;
    if !metadata.is_file() || metadata.len() > maximum as u64 {
        return refuse(
            Refusal::BudgetExceeded,
            "program must be a regular file within the source byte budget",
        );
    }
    let mut bytes = Vec::new();
    file.take(maximum as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Rejected {
            kind: Refusal::SourceUnreadable,
            detail: format!("program read failed: {e}"),
        })?;
    if bytes.len() > maximum {
        return refuse(
            Refusal::BudgetExceeded,
            "program exceeds the source byte budget",
        );
    }
    let text = String::from_utf8(bytes).map_err(|_| Rejected {
        kind: Refusal::SourceUnreadable,
        detail: "program is not UTF-8".into(),
    })?;
    let name = canonical
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("program.kh")
        .to_owned();
    Ok((text, name))
}

// ---------------------------------------------------------------- debuggee

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Resume {
    Start,
    Continue,
    StepIn,
    StepOver,
    StepOut,
    Terminate,
}

struct FrameDto {
    name: String,
    line: usize,
    column: usize,
    locals_reference: i64,
    operands_reference: i64,
}
struct VarDto {
    name: String,
    value: String,
    type_name: String,
    reference: i64,
}
struct StopState {
    frames: Vec<FrameDto>,
    tables: Vec<Vec<VarDto>>,
}

struct Shared {
    out: Arc<Out>,
    breakpoints: Mutex<BTreeSet<usize>>,
    stop: Mutex<Option<StopState>>,
    pause: AtomicBool,
    terminate: AtomicBool,
    no_debug: bool,
    stop_on_entry: bool,
    limits: DapLimits,
    source: Arc<SourceInfo>,
}

const TERMINATED: &str = "D001";
fn terminated(span: Span) -> Diagnostic {
    Diagnostic::new(TERMINATED, "debug session terminated", span)
}

struct Activation {
    name: String,
    call_span: Span,
    last_line: Option<usize>,
    caller_state: Option<FrameState>,
}

#[derive(Clone, Copy)]
enum Mode {
    Run,
    Entry,
    StepIn,
    Over(usize),
    Out(usize),
}

struct Debugger {
    shared: Arc<Shared>,
    commands: Receiver<Resume>,
    frames: Vec<Activation>,
    mode: Mode,
}

impl Debugger {
    fn snapshot_limits(&self, expand_children: bool) -> SnapshotLimits {
        let limits = &self.shared.limits;
        SnapshotLimits {
            max_variables: limits.max_variables,
            max_children: limits.max_children,
            max_preview_elements: limits.max_preview_elements,
            max_value_chars: limits.max_value_chars,
            expand_children,
        }
    }

    fn push_variables(tables: &mut Vec<Vec<VarDto>>, variables: &[Variable]) -> Vec<VarDto> {
        variables
            .iter()
            .map(|variable| {
                let reference = if variable.children.is_empty() {
                    0
                } else {
                    let index = tables.len();
                    tables.push(Vec::new());
                    let children = Self::push_variables(tables, &variable.children);
                    tables[index] = children;
                    index as i64 + 1
                };
                VarDto {
                    name: variable.name.clone(),
                    value: variable.value.clone(),
                    type_name: variable.type_name.clone(),
                    reference,
                }
            })
            .collect()
    }

    fn scope_tables(tables: &mut Vec<Vec<VarDto>>, state: Option<&FrameState>) -> (i64, i64) {
        let (locals, operands) = match state {
            Some(state) => {
                let mut locals = Self::push_variables(tables, &state.locals);
                let mut operands = Self::push_variables(tables, &state.operands);
                if state.truncated {
                    let note = |what: &str| VarDto {
                        name: "…".into(),
                        value: format!("{what} truncated at the adapter budget"),
                        type_name: String::new(),
                        reference: 0,
                    };
                    locals.push(note("locals"));
                    operands.push(note("operands"));
                }
                (locals, operands)
            }
            None => {
                let note = VarDto {
                    name: "<unavailable>".into(),
                    value: "state of this suspended caller was not captured at its call form"
                        .into(),
                    type_name: String::new(),
                    reference: 0,
                };
                (
                    vec![VarDto {
                        name: note.name.clone(),
                        value: note.value.clone(),
                        type_name: String::new(),
                        reference: 0,
                    }],
                    vec![note],
                )
            }
        };
        tables.push(locals);
        let locals_reference = tables.len() as i64;
        tables.push(operands);
        (locals_reference, tables.len() as i64)
    }

    fn build_stop(&self, span: Span, top: &FrameState) -> StopState {
        let source = &self.shared.source;
        let mut tables = Vec::new();
        let mut frames = Vec::new();
        // Top frame first; each caller's location is its callee's call site.
        for index in (0..self.frames.len()).rev() {
            if frames.len() >= self.shared.limits.max_frames {
                break;
            }
            let activation = &self.frames[index];
            let at = if index + 1 == self.frames.len() {
                span
            } else {
                self.frames[index + 1].call_span
            };
            let (line, column) = source.position(at.start);
            let state = if index + 1 == self.frames.len() {
                Some(top)
            } else {
                activation.caller_state.as_ref()
            };
            let (locals_reference, operands_reference) = Self::scope_tables(&mut tables, state);
            frames.push(FrameDto {
                name: activation.name.clone(),
                line,
                column,
                locals_reference,
                operands_reference,
            });
        }
        StopState { frames, tables }
    }

    fn stop(
        &mut self,
        reason: &'static str,
        span: Span,
        frame: &FrameView<'_>,
    ) -> Result<(), Diagnostic> {
        let top = frame.snapshot(&self.snapshot_limits(true));
        let stop = self.build_stop(span, &top);
        *self.shared.stop.lock().unwrap_or_else(|e| e.into_inner()) = Some(stop);
        self.shared
            .out
            .event(
                "stopped",
                json!({"reason": reason, "threadId": 1, "allThreadsStopped": true}),
            )
            .map_err(|_| terminated(span))?;
        let depth = self.frames.len();
        match self.commands.recv() {
            Ok(Resume::Continue) | Ok(Resume::Start) => self.mode = Mode::Run,
            Ok(Resume::StepIn) => self.mode = Mode::StepIn,
            Ok(Resume::StepOver) => self.mode = Mode::Over(depth),
            Ok(Resume::StepOut) => self.mode = Mode::Out(depth),
            Ok(Resume::Terminate) | Err(_) => {
                self.shared.terminate.store(true, Ordering::Release);
                return Err(terminated(span));
            }
        }
        Ok(())
    }
}

impl ExecutionObserver for Debugger {
    fn enter(&mut self, function: &str, call_span: Span) {
        self.frames.push(Activation {
            name: function.to_owned(),
            call_span,
            last_line: None,
            caller_state: None,
        });
    }
    fn leave(&mut self) {
        self.frames.pop();
    }
    fn call_site(&mut self, frame: FrameView<'_>) {
        if self.shared.no_debug {
            return;
        }
        let limits = self.snapshot_limits(false);
        if let Some(top) = self.frames.last_mut() {
            top.caller_state = Some(frame.snapshot(&limits));
        }
    }
    fn node(&mut self, span: Span, frame: FrameView<'_>) -> Result<(), Diagnostic> {
        if self.shared.terminate.load(Ordering::Acquire) {
            return Err(terminated(span));
        }
        if self.shared.no_debug {
            return Ok(());
        }
        let line = self.shared.source.line_of(span.start);
        let depth = self.frames.len();
        let Some(top) = self.frames.last_mut() else {
            return Ok(());
        };
        let new_line = top.last_line != Some(line);
        top.last_line = Some(line);
        let mut reason = None;
        if new_line {
            let hit = self
                .shared
                .breakpoints
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&line);
            reason = if hit {
                Some("breakpoint")
            } else {
                match self.mode {
                    Mode::Entry => Some("entry"),
                    Mode::StepIn => Some("step"),
                    Mode::Over(limit) if depth <= limit => Some("step"),
                    Mode::Out(limit) if depth < limit => Some("step"),
                    _ => None,
                }
            };
        }
        if reason.is_none()
            && self.shared.pause.load(Ordering::Acquire)
            && self.shared.pause.swap(false, Ordering::AcqRel)
        {
            reason = Some("pause");
        }
        match reason {
            Some(reason) => self.stop(reason, span, &frame),
            None => Ok(()),
        }
    }
}

/// Streams program output as DAP `output` events under the evaluator's own budget.
struct OutputWriter {
    out: Arc<Out>,
    chunk: usize,
}
impl Write for OutputWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut rest = buf;
        while !rest.is_empty() {
            let mut take = rest.len().min(self.chunk);
            while take < rest.len() && take > 0 && (rest[take] & 0b1100_0000) == 0b1000_0000 {
                take -= 1;
            }
            if take == 0 {
                take = rest.len().min(self.chunk);
            }
            self.out.event(
                "output",
                json!({"category": "stdout", "output": String::from_utf8_lossy(&rest[..take])}),
            )?;
            rest = &rest[take..];
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Worker {
    commands: Sender<Resume>,
    handle: JoinHandle<()>,
    shared: Arc<Shared>,
}

struct LaunchPlan {
    profile: LanguageProfile,
    text: String,
    path: String,
    name: String,
    no_debug: bool,
    stop_on_entry: bool,
    limits: DapLimits,
    out: Arc<Out>,
}

/// Compile on the debuggee thread (checked programs are not `Send`), report the
/// result, then wait. Nothing executes before `configurationDone`.
fn spawn_worker(plan: LaunchPlan) -> Result<Worker, Rejected> {
    let (command_tx, command_rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::channel();
    let handle = std::thread::Builder::new()
        .name("khan-dap-debuggee".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || debuggee(plan, command_rx, ready_tx))
        .map_err(|e| Rejected {
            kind: Refusal::BudgetExceeded,
            detail: format!("debuggee thread could not start: {e}"),
        })?;
    match ready_rx.recv() {
        Ok(Ok(shared)) => Ok(Worker {
            commands: command_tx,
            handle,
            shared,
        }),
        Ok(Err(detail)) => {
            let _ = handle.join();
            refuse(Refusal::CompileFailed, detail)
        }
        Err(_) => {
            let _ = handle.join();
            refuse(Refusal::CompileFailed, "debuggee stopped before compiling")
        }
    }
}

fn debuggee(
    plan: LaunchPlan,
    commands: Receiver<Resume>,
    ready: Sender<Result<Arc<Shared>, String>>,
) {
    let starts = line_starts(&plan.text);
    let program = match crate::compile_with_profile(&plan.text, &Limits::default(), plan.profile) {
        Ok(program) => program,
        Err(diagnostic) => {
            let line = starts.partition_point(|start| *start <= diagnostic.span.start);
            let _ = ready.send(Err(format!(
                "{}: {} (line {line})",
                diagnostic.code, diagnostic.message
            )));
            return;
        }
    };
    let mut lines = BTreeSet::new();
    let draft = SourceInfoDraft {
        line_starts: &starts,
    };
    for function in &program.program().functions {
        collect_lines(&function.body, &draft, &mut lines);
    }
    let limits = plan.limits;
    let shared = Arc::new(Shared {
        out: plan.out,
        breakpoints: Mutex::new(BTreeSet::new()),
        stop: Mutex::new(None),
        pause: AtomicBool::new(false),
        terminate: AtomicBool::new(false),
        no_debug: plan.no_debug,
        stop_on_entry: plan.stop_on_entry,
        limits: limits.clone(),
        source: Arc::new(SourceInfo {
            path: plan.path,
            name: plan.name,
            text: plan.text,
            line_starts: starts,
            executable_lines: lines,
        }),
    });
    if ready.send(Ok(shared.clone())).is_err() {
        return;
    }
    match commands.recv() {
        Ok(Resume::Start) => {}
        _ => return,
    }
    let mut debugger = Debugger {
        shared: shared.clone(),
        commands,
        frames: Vec::new(),
        mode: if shared.stop_on_entry && !shared.no_debug {
            Mode::Entry
        } else {
            Mode::Run
        },
    };
    let mut writer = OutputWriter {
        out: shared.out.clone(),
        chunk: limits.max_output_event_bytes,
    };
    let result = crate::eval::debug::execute_observed(
        &program,
        "main",
        &limits.run,
        &mut writer,
        &mut debugger,
    );
    let out = &shared.out;
    match result {
        Ok(_) => {
            let _ = out.event("exited", json!({"exitCode": 0}));
        }
        Err(diagnostic) if diagnostic.code == TERMINATED => {}
        Err(diagnostic) => {
            let (line, column) = shared.source.position(diagnostic.span.start);
            let _ = out.event(
                "output",
                json!({"category": "stderr", "output": format!(
                    "{}: {} ({}:{}:{})\n", diagnostic.code, diagnostic.message,
                    shared.source.name, line, column)}),
            );
            let _ = out.event("exited", json!({"exitCode": 1}));
        }
    }
    let _ = out.event("terminated", json!({}));
}

// ---------------------------------------------------------------- requests

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    Fresh,
    Initialized,
    Launched,
    Running,
}

struct Adapter {
    config: DapConfig,
    out: Arc<Out>,
    phase: Phase,
    worker: Option<Worker>,
    disconnected: bool,
}

fn object<'a>(arguments: &'a Json, what: &str) -> Result<&'a Map<String, Json>, Rejected> {
    arguments.as_object().ok_or_else(|| Rejected {
        kind: Refusal::InvalidArguments,
        detail: format!("{what} requires an arguments object"),
    })
}
fn only_keys(map: &Map<String, Json>, allowed: &[&str], what: &str) -> Result<(), Rejected> {
    match map.keys().find(|key| !allowed.contains(&key.as_str())) {
        Some(key) => refuse(
            Refusal::UnsupportedArgument,
            format!("{what} does not accept argument {key:?}"),
        ),
        None => Ok(()),
    }
}
fn optional_bool(map: &Map<String, Json>, key: &str) -> Result<Option<bool>, Rejected> {
    match map.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Bool(value)) => Ok(Some(*value)),
        Some(_) => refuse(
            Refusal::InvalidArguments,
            format!("{key} must be a boolean"),
        ),
    }
}
fn optional_count(map: &Map<String, Json>, key: &str) -> Result<Option<usize>, Rejected> {
    match map.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(|n| Some(n as usize))
            .ok_or_else(|| Rejected {
                kind: Refusal::InvalidArguments,
                detail: format!("{key} must be a nonnegative integer"),
            }),
    }
}
fn thread_id(arguments: &Json) -> Result<(), Rejected> {
    match arguments.get("threadId") {
        None | Some(Json::Null) => Ok(()),
        Some(value) if value.as_i64() == Some(1) => Ok(()),
        Some(_) => refuse(Refusal::InvalidArguments, "the only thread has id 1"),
    }
}

impl Adapter {
    fn require(&self, phase: Phase, what: &str) -> Result<(), Rejected> {
        if self.phase == phase {
            Ok(())
        } else {
            refuse(
                Refusal::WrongState,
                format!("{what} is not valid in the current session phase"),
            )
        }
    }

    fn worker(&self) -> Result<&Worker, Rejected> {
        self.worker.as_ref().ok_or_else(|| Rejected {
            kind: Refusal::WrongState,
            detail: "no launched program".into(),
        })
    }

    fn initialize(&mut self, arguments: &Json) -> Result<Json, Rejected> {
        self.require(Phase::Fresh, "initialize")?;
        let map = object(arguments, "initialize")?;
        for key in ["linesStartAt1", "columnsStartAt1"] {
            if optional_bool(map, key)? == Some(false) {
                return refuse(
                    Refusal::UnsupportedArgument,
                    format!("{key}=false: only 1-based lines and columns are supported"),
                );
            }
        }
        match map.get("pathFormat") {
            None | Some(Json::Null) => {}
            Some(Json::String(format)) if format == "path" => {}
            Some(_) => {
                return refuse(Refusal::UnsupportedArgument, "pathFormat must be \"path\"");
            }
        }
        self.phase = Phase::Initialized;
        Ok(json!({
            "supportsConfigurationDoneRequest": true,
            "supportsTerminateRequest": true,
            "exceptionBreakpointFilters": []
        }))
    }

    fn launch(&mut self, arguments: &Json) -> Result<Json, Rejected> {
        self.require(Phase::Initialized, "launch")?;
        let map = object(arguments, "launch")?;
        only_keys(
            map,
            &[
                "program",
                "stopOnEntry",
                "noDebug",
                "languageProfile",
                "name",
                "type",
                "request",
            ],
            "launch",
        )?;
        let program = map
            .get("program")
            .and_then(Json::as_str)
            .ok_or_else(|| Rejected {
                kind: Refusal::InvalidArguments,
                detail: "launch requires a string program path".into(),
            })?;
        match map.get("languageProfile") {
            None | Some(Json::Null) => {}
            Some(Json::String(name)) if name == self.config.profile.name() => {}
            Some(_) => {
                return refuse(
                    Refusal::UnsupportedProfile,
                    format!(
                        "the session profile is {} and cannot change",
                        self.config.profile.name()
                    ),
                );
            }
        }
        let no_debug = optional_bool(map, "noDebug")?.unwrap_or(false);
        let stop_on_entry = optional_bool(map, "stopOnEntry")?.unwrap_or(false);
        let (text, name) = read_source(&self.config, program)?;
        let plan = LaunchPlan {
            profile: self.config.profile,
            text,
            path: program.to_owned(),
            name,
            no_debug,
            stop_on_entry,
            limits: self.config.limits.clone(),
            out: self.out.clone(),
        };
        let worker = spawn_worker(plan)?;
        self.worker = Some(worker);
        self.phase = Phase::Launched;
        Ok(Json::Null)
    }

    fn set_breakpoints(&mut self, arguments: &Json) -> Result<Json, Rejected> {
        if self.phase < Phase::Launched {
            return refuse(
                Refusal::WrongState,
                "setBreakpoints needs a launched program",
            );
        }
        let map = object(arguments, "setBreakpoints")?;
        let worker = self.worker()?;
        let source = &worker.shared.source;
        let path = map
            .get("source")
            .and_then(|s| s.get("path"))
            .and_then(Json::as_str);
        let requests: Vec<Json> = match (map.get("breakpoints"), map.get("lines")) {
            (Some(Json::Array(items)), _) => items.clone(),
            (None | Some(Json::Null), Some(Json::Array(lines))) => {
                lines.iter().map(|line| json!({"line": line})).collect()
            }
            (None | Some(Json::Null), None | Some(Json::Null)) => Vec::new(),
            _ => return refuse(Refusal::InvalidArguments, "breakpoints must be an array"),
        };
        if requests.len() > self.config.limits.max_breakpoints {
            return refuse(Refusal::BudgetExceeded, "too many breakpoints requested");
        }
        let same_source = path == Some(source.path.as_str());
        let mut verified_lines = BTreeSet::new();
        let mut answers = Vec::with_capacity(requests.len());
        for request in &requests {
            let Some(line) = request
                .get("line")
                .and_then(Json::as_u64)
                .filter(|line| *line >= 1)
            else {
                return refuse(
                    Refusal::InvalidArguments,
                    "breakpoint line must be an integer >= 1",
                );
            };
            let line = line as usize;
            let refused = ["condition", "hitCondition", "logMessage", "column"]
                .into_iter()
                .find(|key| request.get(key).is_some_and(|v| !v.is_null()));
            let message = if !same_source {
                Some("not the launched program source".to_owned())
            } else if let Some(key) = refused {
                Some(format!(
                    "{key} is refused: expression, counter and column breakpoints need execution consent this adapter does not grant"
                ))
            } else if !source.executable_lines.contains(&line) {
                Some("no executable statement starts on this line".to_owned())
            } else {
                None
            };
            match message {
                None => {
                    verified_lines.insert(line);
                    answers.push(json!({"verified": true, "line": line}));
                }
                Some(message) => {
                    answers.push(json!({"verified": false, "line": line, "message": message}));
                }
            }
        }
        if same_source {
            *worker
                .shared
                .breakpoints
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = verified_lines;
        }
        Ok(json!({"breakpoints": answers}))
    }

    fn set_exception_breakpoints(&mut self, arguments: &Json) -> Result<Json, Rejected> {
        if self.phase < Phase::Launched {
            return refuse(
                Refusal::WrongState,
                "setExceptionBreakpoints needs a launched program",
            );
        }
        let map = object(arguments, "setExceptionBreakpoints")?;
        for key in ["filters", "filterOptions", "exceptionOptions"] {
            if map
                .get(key)
                .is_some_and(|v| v.as_array().is_none_or(|a| !a.is_empty()))
            {
                return refuse(
                    Refusal::UnsupportedArgument,
                    "no exception breakpoint filters are supported",
                );
            }
        }
        Ok(json!({}))
    }

    fn configuration_done(&mut self) -> Result<Json, Rejected> {
        self.require(Phase::Launched, "configurationDone")?;
        self.worker()?
            .commands
            .send(Resume::Start)
            .map_err(|_| Rejected {
                kind: Refusal::WrongState,
                detail: "debuggee is no longer running".into(),
            })?;
        self.phase = Phase::Running;
        Ok(Json::Null)
    }

    fn stopped<T>(
        &self,
        use_state: impl FnOnce(&StopState) -> Result<T, Rejected>,
    ) -> Result<T, Rejected> {
        let worker = self.worker()?;
        let guard = worker.shared.stop.lock().unwrap_or_else(|e| e.into_inner());
        match guard.as_ref() {
            Some(state) => use_state(state),
            None => refuse(Refusal::NotStopped, "the program is not stopped"),
        }
    }

    fn stack_trace(&self, arguments: &Json) -> Result<Json, Rejected> {
        let map = object(arguments, "stackTrace")?;
        thread_id(arguments)?;
        let start = optional_count(map, "startFrame")?.unwrap_or(0);
        let levels = optional_count(map, "levels")?.filter(|n| *n > 0);
        let source = self.worker()?.shared.source.clone();
        self.stopped(|state| {
            let total = state.frames.len();
            let frames = state
                .frames
                .iter()
                .enumerate()
                .skip(start)
                .take(levels.unwrap_or(usize::MAX))
                .map(|(id, frame)| {
                    json!({
                        "id": id,
                        "name": frame.name,
                        "source": {"name": source.name, "path": source.path},
                        "line": frame.line,
                        "column": frame.column,
                    })
                })
                .collect::<Vec<_>>();
            Ok(json!({"stackFrames": frames, "totalFrames": total}))
        })
    }

    fn scopes(&self, arguments: &Json) -> Result<Json, Rejected> {
        let map = object(arguments, "scopes")?;
        let frame_id = optional_count(map, "frameId")?.ok_or_else(|| Rejected {
            kind: Refusal::InvalidArguments,
            detail: "scopes requires frameId".into(),
        })?;
        self.stopped(|state| {
            let frame = state.frames.get(frame_id).ok_or_else(|| Rejected {
                kind: Refusal::InvalidArguments,
                detail: "unknown frameId for this stop".into(),
            })?;
            Ok(json!({"scopes": [
                {"name": "Locals", "variablesReference": frame.locals_reference, "expensive": false},
                {"name": "Operand stack", "variablesReference": frame.operands_reference, "expensive": false},
            ]}))
        })
    }

    fn variables(&self, arguments: &Json) -> Result<Json, Rejected> {
        let map = object(arguments, "variables")?;
        let reference = optional_count(map, "variablesReference")?.ok_or_else(|| Rejected {
            kind: Refusal::InvalidArguments,
            detail: "variables requires variablesReference".into(),
        })?;
        let start = optional_count(map, "start")?.unwrap_or(0);
        let count = optional_count(map, "count")?.filter(|n| *n > 0);
        self.stopped(|state| {
            let table = reference
                .checked_sub(1)
                .and_then(|index| state.tables.get(index))
                .ok_or_else(|| Rejected {
                    kind: Refusal::InvalidArguments,
                    detail: "unknown variablesReference for this stop".into(),
                })?;
            let variables = table
                .iter()
                .skip(start)
                .take(count.unwrap_or(usize::MAX))
                .map(|v| {
                    let mut entry = json!({
                        "name": v.name,
                        "value": v.value,
                        "variablesReference": v.reference,
                    });
                    if !v.type_name.is_empty() {
                        entry["type"] = json!(v.type_name);
                    }
                    entry
                })
                .collect::<Vec<_>>();
            Ok(json!({"variables": variables}))
        })
    }

    fn resume(&mut self, command: &str, arguments: &Json) -> Result<Json, Rejected> {
        let map = object(arguments, command)?;
        thread_id(arguments)?;
        if let Some(granularity) = map.get("granularity").and_then(Json::as_str)
            && !matches!(granularity, "statement" | "line")
        {
            return refuse(
                Refusal::UnsupportedArgument,
                "only statement/line stepping granularity is supported",
            );
        }
        let resume = match command {
            "continue" => Resume::Continue,
            "next" => Resume::StepOver,
            "stepIn" => Resume::StepIn,
            _ => Resume::StepOut,
        };
        let worker = self.worker()?;
        let mut guard = worker.shared.stop.lock().unwrap_or_else(|e| e.into_inner());
        if guard.take().is_none() {
            return refuse(Refusal::NotStopped, "the program is not stopped");
        }
        // The stop state is cleared before the debuggee can produce another stop.
        let sent = worker.commands.send(resume);
        drop(guard);
        sent.map_err(|_| Rejected {
            kind: Refusal::WrongState,
            detail: "debuggee is no longer running".into(),
        })?;
        Ok(if command == "continue" {
            json!({"allThreadsContinued": true})
        } else {
            json!({})
        })
    }

    fn pause(&mut self, arguments: &Json) -> Result<Json, Rejected> {
        thread_id(arguments)?;
        if self.phase != Phase::Running {
            return refuse(Refusal::WrongState, "pause needs a running program");
        }
        let worker = self.worker()?;
        if worker
            .shared
            .stop
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            return refuse(Refusal::WrongState, "the program is already stopped");
        }
        worker.shared.pause.store(true, Ordering::Release);
        Ok(Json::Null)
    }

    fn stop_debuggee(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker.shared.terminate.store(true, Ordering::Release);
            let _ = worker.commands.send(Resume::Terminate);
            let _ = worker.handle.join();
        }
    }

    /// Returns the response body and whether the session ends.
    fn dispatch(&mut self, command: &str, arguments: &Json) -> Result<(Json, Vec<Json>), Rejected> {
        let no_events = Vec::new;
        match command {
            "initialize" => self.initialize(arguments).map(|b| (b, no_events())),
            "launch" => self.launch(arguments).map(|b| {
                (
                    b,
                    vec![json!({"type": "event", "event": "initialized", "body": {}})],
                )
            }),
            "setBreakpoints" => self.set_breakpoints(arguments).map(|b| (b, no_events())),
            "setExceptionBreakpoints" => self
                .set_exception_breakpoints(arguments)
                .map(|b| (b, no_events())),
            "configurationDone" => self.configuration_done().map(|b| (b, no_events())),
            "threads" => {
                let threads = if self.phase >= Phase::Launched {
                    json!([{"id": 1, "name": "main"}])
                } else {
                    json!([])
                };
                Ok((json!({"threads": threads}), no_events()))
            }
            "stackTrace" => self.stack_trace(arguments).map(|b| (b, no_events())),
            "scopes" => self.scopes(arguments).map(|b| (b, no_events())),
            "variables" => self.variables(arguments).map(|b| (b, no_events())),
            "continue" | "next" | "stepIn" | "stepOut" => {
                self.resume(command, arguments).map(|b| (b, no_events()))
            }
            "pause" => self.pause(arguments).map(|b| (b, no_events())),
            "terminate" => {
                if let Some(worker) = &self.worker {
                    worker.shared.terminate.store(true, Ordering::Release);
                    let _ = worker.commands.send(Resume::Terminate);
                }
                Ok((Json::Null, no_events()))
            }
            "disconnect" => {
                if let Some(map) = arguments.as_object() {
                    only_keys(map, &["terminateDebuggee", "suspendDebuggee"], "disconnect")?;
                    if optional_bool(map, "restart")?.unwrap_or(false) {
                        return refuse(Refusal::UnsupportedArgument, "restart is refused");
                    }
                }
                self.disconnected = true;
                Ok((Json::Null, no_events()))
            }
            other => refuse(
                Refusal::UnsupportedRequest,
                format!(
                    "{other} is refused: this adapter grants no attach, evaluate, mutation, memory, restart or reverse-execution authority"
                ),
            ),
        }
    }
}

fn response(request_seq: i64, command: &str, outcome: Result<Json, Rejected>) -> Json {
    match outcome {
        Ok(body) => {
            let mut message = json!({
                "type": "response", "request_seq": request_seq,
                "success": true, "command": command,
            });
            if !body.is_null() {
                message["body"] = body;
            }
            message
        }
        Err(rejected) => json!({
            "type": "response", "request_seq": request_seq, "success": false,
            "command": command, "message": rejected.kind.name(),
            "body": {"error": {
                "id": rejected.kind.id(),
                "format": format!("{}: {}", rejected.kind.name(), rejected.detail),
                "showUser": false,
            }},
        }),
    }
}

/// Serve one DAP session. Malformed framing or messages fail closed: the debuggee
/// is stopped and an error is returned. EOF and `disconnect` end the session
/// normally.
pub fn serve<R: BufRead, W: Write + Send + 'static>(
    mut reader: R,
    writer: W,
    config: &DapConfig,
) -> Result<(), DapError> {
    let out = Arc::new(Out {
        sink: Mutex::new(Sink {
            writer: Box::new(writer),
            seq: 0,
        }),
        closed: AtomicBool::new(false),
        maximum: config.limits.max_output_message_bytes,
    });
    let mut adapter = Adapter {
        config: config.clone(),
        out: out.clone(),
        phase: Phase::Fresh,
        worker: None,
        disconnected: false,
    };
    let outcome = (|| -> Result<(), DapError> {
        while let Some(frame) = read_frame(&mut reader, &config.limits)? {
            let request = crate::protocol::parse_json(&frame, 64, 100_000)
                .map_err(|_| DapError::Protocol("invalid DAP JSON"))?;
            let seq = request
                .get("seq")
                .and_then(Json::as_i64)
                .filter(|seq| *seq >= 0)
                .ok_or(DapError::Protocol(
                    "request seq must be a nonnegative integer",
                ))?;
            if request.get("type").and_then(Json::as_str) != Some("request") {
                return Err(DapError::Protocol("only DAP requests are accepted"));
            }
            let command = request
                .get("command")
                .and_then(Json::as_str)
                .ok_or(DapError::Protocol("request command must be a string"))?;
            let empty = Json::Object(Map::new());
            let arguments = match request.get("arguments") {
                None | Some(Json::Null) => &empty,
                Some(arguments) => arguments,
            };
            let outcome = adapter.dispatch(command, arguments);
            let (body, events) = match outcome {
                Ok((body, events)) => (Ok(body), events),
                Err(rejected) => (Err(rejected), Vec::new()),
            };
            out.send(response(seq, command, body))?;
            for event in events {
                out.send(event)?;
            }
            if adapter.disconnected {
                break;
            }
        }
        Ok(())
    })();
    out.close();
    adapter.stop_debuggee();
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_tables_follow_lf_crlf_and_lone_cr() {
        assert_eq!(line_starts("a\nb\r\nc\rd"), vec![0, 2, 5, 7]);
    }

    #[test]
    fn positions_count_utf16_columns() {
        let text = "x\n😀 ab".to_owned();
        let source = SourceInfo {
            path: "/p.kh".into(),
            name: "p.kh".into(),
            line_starts: line_starts(&text),
            text,
            executable_lines: BTreeSet::new(),
        };
        // "😀 " is 3 UTF-16 units (surrogate pair + space); `a` is column 4.
        let offset = "x\n😀 ".len();
        assert_eq!(source.position(offset), (2, 4));
    }

    #[test]
    fn refusal_ids_are_unique_and_named() {
        let all = [
            Refusal::UnsupportedRequest,
            Refusal::UnsupportedProfile,
            Refusal::InvalidArguments,
            Refusal::UnsupportedArgument,
            Refusal::LaunchDenied,
            Refusal::SourceUnreadable,
            Refusal::CompileFailed,
            Refusal::NotStopped,
            Refusal::WrongState,
            Refusal::BudgetExceeded,
        ];
        let ids = all.iter().map(|r| r.id()).collect::<BTreeSet<_>>();
        let names = all.iter().map(|r| r.name()).collect::<BTreeSet<_>>();
        assert_eq!(ids.len(), all.len());
        assert_eq!(names.len(), all.len());
    }

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_pause_request_stops_at_the_next_statement_of_a_running_program() {
        let capture = Capture::default();
        let out = Arc::new(Out {
            sink: Mutex::new(Sink {
                writer: Box::new(capture.clone()),
                seq: 0,
            }),
            closed: AtomicBool::new(false),
            maximum: 1 << 20,
        });
        let text = "fn main(){\n21 21 +\nprintln\n}\n".to_owned();
        let worker = spawn_worker(LaunchPlan {
            profile: LanguageProfile::Legacy,
            text,
            path: "/p.kh".into(),
            name: "p.kh".into(),
            no_debug: false,
            stop_on_entry: false,
            limits: DapLimits::default(),
            out,
        })
        .unwrap_or_else(|e| panic!("{}", e.detail));
        // The flag is what `pause` sets while the program runs; no breakpoint exists.
        worker.shared.pause.store(true, Ordering::Release);
        worker.commands.send(Resume::Start).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            if let Some(stop) = worker.shared.stop.lock().unwrap().as_ref() {
                assert_eq!(stop.frames[0].name, "main");
                assert_eq!(stop.frames[0].line, 2);
                break;
            }
            assert!(std::time::Instant::now() < deadline, "pause never stopped");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            !worker.shared.pause.load(Ordering::Acquire),
            "the pause request is consumed"
        );
        let written = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
        assert!(written.contains("\"reason\":\"pause\""), "{written}");
        worker.shared.terminate.store(true, Ordering::Release);
        worker.commands.send(Resume::Terminate).unwrap();
        worker.handle.join().unwrap();
    }
}
