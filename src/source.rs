use std::fmt;

/// Half-open UTF-8 byte offsets into the original source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub span: Span,
}

impl Diagnostic {
    pub fn new(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            message: message.into(),
            span,
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at {}..{}: {}",
            self.code, self.span.start, self.span.end, self.message
        )
    }
}
impl std::error::Error for Diagnostic {}

/// Deterministic compilation budgets. Exhaustion is distinct from a type error.
#[derive(Clone, Debug)]
pub struct Limits {
    pub max_source_bytes: usize,
    pub max_tokens: usize,
    pub max_depth: usize,
    pub max_steps: usize,
    pub max_functions: usize,
    pub max_locals: usize,
    pub max_stack_items: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_source_bytes: 1_048_576,
            max_tokens: 100_000,
            max_depth: 128,
            max_steps: 1_000_000,
            max_functions: 4096,
            max_locals: 4096,
            max_stack_items: 65_536,
        }
    }
}
