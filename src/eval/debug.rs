//! Observation points for the reference evaluator, used by the debug adapter.
//!
//! The observer sees bounded plain-data snapshots, never evaluator handles, so an
//! observer cannot retain a buffer, extend a loan or alter ownership. It can only
//! stop (by blocking inside `node`) or abort the run (by returning a diagnostic).
//! Observation does not change instruction accounting.
use super::*;

/// Bounds for one frame snapshot.
#[derive(Clone, Copy, Debug)]
pub struct SnapshotLimits {
    pub max_variables: usize,
    pub max_children: usize,
    pub max_preview_elements: usize,
    pub max_value_chars: usize,
    pub expand_children: bool,
}

/// One rendered value. Children exist only for expandable buffers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    pub type_name: String,
    pub value: String,
    pub children: Vec<Variable>,
}

/// Named locals (including parameters) and the operand stack, bottom to top.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrameState {
    pub locals: Vec<Variable>,
    pub operands: Vec<Variable>,
    pub truncated: bool,
}

/// Borrowed evaluator state for one activation. It exposes no evaluator types.
pub struct FrameView<'a> {
    pub(super) stack: &'a [Operand],
    pub(super) locals: &'a Locals,
}

impl FrameView<'_> {
    pub fn snapshot(&self, limits: &SnapshotLimits) -> FrameState {
        let mut state = FrameState::default();
        for (name, operand) in self.locals.iter() {
            if state.locals.len() >= limits.max_variables {
                state.truncated = true;
                break;
            }
            state.locals.push(render(name.clone(), operand, limits));
        }
        let skipped = self.stack.len().saturating_sub(limits.max_variables);
        state.truncated |= skipped > 0;
        for (offset, operand) in self.stack[skipped..].iter().enumerate() {
            state
                .operands
                .push(render(format!("[{}]", skipped + offset), operand, limits));
        }
        state
    }
}

/// Hooks called by the reference evaluator. Calls are strictly nested:
/// `enter` for the entry function precedes every `node`, `leave` follows the last.
pub trait ExecutionObserver {
    /// A user function is about to run its body; `call_span` is the call site.
    fn enter(&mut self, function: &str, call_span: Span);
    /// The function entered last has finished, successfully or not.
    fn leave(&mut self);
    /// The caller's state just before it calls a user function.
    fn call_site(&mut self, frame: FrameView<'_>);
    /// A node is about to execute in the innermost active function. An error
    /// aborts the run; cleanup of owners then proceeds as for any trap.
    fn node(&mut self, span: Span, frame: FrameView<'_>) -> Result<(), Diagnostic>;
}

/// Run `function` (no arguments) under the reference evaluator with an observer.
/// Output streams to `writer` as it is produced, exactly as `execute_with_writer`.
pub fn execute_observed(
    program: &CheckedProgram,
    function: &str,
    limits: &RunLimits,
    writer: &mut dyn Write,
    observer: &mut dyn ExecutionObserver,
) -> Result<RunResult, Diagnostic> {
    run(
        program.into(),
        function,
        Vec::new(),
        limits,
        Some(ReferenceWriter::Writer(writer)),
        None,
        false,
        Some(observer),
    )
}

fn clip(mut text: String, limits: &SnapshotLimits) -> String {
    if let Some((index, _)) = text.char_indices().nth(limits.max_value_chars) {
        text.truncate(index);
        text.push('…');
    }
    text
}

fn render(name: String, operand: &Operand, limits: &SnapshotLimits) -> Variable {
    match operand {
        Operand::Scalar(value) => Variable {
            name,
            type_name: value.ty().to_string(),
            value: clip(value.to_string(), limits),
            children: Vec::new(),
        },
        Operand::Owned(handle) => render_handle(name, handle, "", limits),
        Operand::Reference(binding) => {
            let suffix = if binding.loan.is_some() { " view" } else { "" };
            match binding.value.try_borrow() {
                Ok(slot) => match slot.as_ref() {
                    Some(handle) => render_handle(name, handle, suffix, limits),
                    None => Variable {
                        name,
                        type_name: format!("{}{suffix}", binding.ty),
                        value: "<moved or released>".into(),
                        children: Vec::new(),
                    },
                },
                Err(_) => Variable {
                    name,
                    type_name: format!("{}{suffix}", binding.ty),
                    value: "<unavailable>".into(),
                    children: Vec::new(),
                },
            }
        }
        Operand::Retired(ty) => Variable {
            name,
            type_name: ty.to_string(),
            value: "<consumed>".into(),
            children: Vec::new(),
        },
    }
}

fn render_handle(
    name: String,
    handle: &OwnerHandle,
    suffix: &str,
    limits: &SnapshotLimits,
) -> Variable {
    match handle {
        OwnerHandle::Buffer(buffer) => match buffer.storage.try_borrow() {
            Ok(storage) if storage.octets.is_none() && storage.view.is_none() => {
                let length = storage.values.len();
                let preview = storage
                    .values
                    .iter()
                    .take(limits.max_preview_elements)
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                let more = if length > limits.max_preview_elements {
                    ", …"
                } else {
                    ""
                };
                let children = if limits.expand_children {
                    storage
                        .values
                        .iter()
                        .take(limits.max_children)
                        .enumerate()
                        .map(|(index, value)| Variable {
                            name: format!("[{index}]"),
                            type_name: "i64".into(),
                            value: value.to_string(),
                            children: Vec::new(),
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                Variable {
                    name,
                    type_name: format!("{}{suffix}", storage.ty),
                    value: clip(format!("len {length} [{preview}{more}]"), limits),
                    children,
                }
            }
            Ok(storage) => Variable {
                name,
                type_name: format!("{}{suffix}", storage.ty),
                value: "<byte or view storage; contents not rendered>".into(),
                children: Vec::new(),
            },
            Err(_) => Variable {
                name,
                type_name: format!("Buffer<i64>{suffix}"),
                value: "<unavailable>".into(),
                children: Vec::new(),
            },
        },
        other => Variable {
            name,
            type_name: format!("{}{suffix}", other.ty()),
            value: "<owned aggregate; contents not rendered>".into(),
            children: Vec::new(),
        },
    }
}
