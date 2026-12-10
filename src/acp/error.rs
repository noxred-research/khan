//! Typed ACP client errors. Every failure is a value; nothing in this module panics.

use std::fmt;

/// Why a disclosure grant refused to produce a prompt. Nothing is sent when any of these fires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantRefusal {
    Unknown,
    Revoked,
    AlreadyUsed,
    Expired,
    WrongEpoch,
    WrongSession,
    WrongAgent,
    DocumentMismatch,
    StaleVersion,
    DigestMismatch,
    InconsistentApprovedText,
    ByteCapExceeded,
    SourceUnavailable,
    InvalidRange,
}

impl GrantRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::Unknown => "grant_unknown",
            Self::Revoked => "grant_revoked",
            Self::AlreadyUsed => "grant_already_used",
            Self::Expired => "grant_expired",
            Self::WrongEpoch => "grant_wrong_epoch",
            Self::WrongSession => "grant_wrong_session",
            Self::WrongAgent => "grant_wrong_agent",
            Self::DocumentMismatch => "grant_document_mismatch",
            Self::StaleVersion => "grant_stale_version",
            Self::DigestMismatch => "grant_digest_mismatch",
            Self::InconsistentApprovedText => "grant_inconsistent_approved_text",
            Self::ByteCapExceeded => "grant_byte_cap_exceeded",
            Self::SourceUnavailable => "grant_source_unavailable",
            Self::InvalidRange => "grant_invalid_range",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorKind {
    // Schema snapshot.
    SnapshotHashMismatch,
    SnapshotInvalid,
    SchemaKeywordUnsupported,
    SchemaDefinitionUnknown,
    SchemaViolation,
    ValidationBudgetExceeded,
    // Transport.
    FrameTooLarge,
    EmptyFrame,
    InvalidUtf8,
    InvalidJson,
    DuplicateJsonKey,
    JsonBudgetExceeded,
    StdoutNoise,
    InvalidEnvelope,
    TruncatedFrame,
    DuplicateResponseId,
    UnknownResponseId,
    DuplicateRequestId,
    OutputExhausted,
    UnexpectedEof,
    WriteFailed,
    OutboundTooLarge,
    StaleEpochFrame,
    // Process.
    LaunchFailed,
    LaunchRefused,
    // Lifecycle.
    InvalidState,
    ResponseTimeout,
    CancelTimeout,
    UnsupportedProtocolVersion,
    AuthenticationRequired,
    AgentError,
    WrongSession,
    CwdNotAbsolute,
    UnsupportedByProfile,
    GrantRefused(GrantRefusal),
    ReviewRequired,
    PromptTooLarge,
}

impl ErrorKind {
    pub fn code(&self) -> &'static str {
        match self {
            Self::SnapshotHashMismatch => "snapshot_hash_mismatch",
            Self::SnapshotInvalid => "snapshot_invalid",
            Self::SchemaKeywordUnsupported => "schema_keyword_unsupported",
            Self::SchemaDefinitionUnknown => "schema_definition_unknown",
            Self::SchemaViolation => "schema_violation",
            Self::ValidationBudgetExceeded => "validation_budget_exceeded",
            Self::FrameTooLarge => "frame_too_large",
            Self::EmptyFrame => "empty_frame",
            Self::InvalidUtf8 => "invalid_utf8",
            Self::InvalidJson => "invalid_json",
            Self::DuplicateJsonKey => "duplicate_json_key",
            Self::JsonBudgetExceeded => "json_budget_exceeded",
            Self::StdoutNoise => "stdout_noise",
            Self::InvalidEnvelope => "invalid_envelope",
            Self::TruncatedFrame => "truncated_frame",
            Self::DuplicateResponseId => "duplicate_response_id",
            Self::UnknownResponseId => "unknown_response_id",
            Self::DuplicateRequestId => "duplicate_request_id",
            Self::OutputExhausted => "output_exhausted",
            Self::UnexpectedEof => "unexpected_eof",
            Self::WriteFailed => "write_failed",
            Self::OutboundTooLarge => "outbound_too_large",
            Self::StaleEpochFrame => "stale_epoch_frame",
            Self::LaunchFailed => "launch_failed",
            Self::LaunchRefused => "launch_refused",
            Self::InvalidState => "invalid_state",
            Self::ResponseTimeout => "response_timeout",
            Self::CancelTimeout => "cancel_timeout",
            Self::UnsupportedProtocolVersion => "unsupported_protocol_version",
            Self::AuthenticationRequired => "authentication_required",
            Self::AgentError => "agent_error",
            Self::WrongSession => "wrong_session",
            Self::CwdNotAbsolute => "cwd_not_absolute",
            Self::UnsupportedByProfile => "unsupported_by_profile",
            Self::GrantRefused(refusal) => refusal.code(),
            Self::ReviewRequired => "review_required",
            Self::PromptTooLarge => "prompt_too_large",
        }
    }
}

/// Typed error with a stable machine code and a bounded human detail.
///
/// `detail` is built from client-controlled text and schema paths. It never embeds
/// agent-supplied strings verbatim beyond a short escaped excerpt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpError {
    pub kind: ErrorKind,
    pub detail: String,
}

impl AcpError {
    pub fn new(kind: ErrorKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }

    pub fn code(&self) -> &'static str {
        self.kind.code()
    }

    pub fn grant(refusal: GrantRefusal, detail: impl Into<String>) -> Self {
        Self::new(ErrorKind::GrantRefused(refusal), detail)
    }
}

impl fmt::Display for AcpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind.code(), self.detail)
    }
}

impl std::error::Error for AcpError {}

pub type AcpResult<T> = Result<T, AcpError>;
