//! Client-local disclosure grants. A grant is bookkeeping, not an ACP field and not a bearer token:
//! it binds one approved selection to one agent identity, connection epoch, session, document
//! identity, version, exact-byte digest, expiry and byte cap, and it is consumed by one prompt.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::error::{AcpError, AcpResult, ErrorKind, GrantRefusal};
use super::process::AgentIdentity;
use crate::digest::sha256_hex;

pub type GrantId = u64;

/// Source of "now" for grant expiry; injectable so tests do not sleep.
pub trait Clock: Send {
    fn now_ms(&self) -> u64;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

const MAX_BUFFER_ID_BYTES: usize = 256;

/// Document identity: a canonical file path or an explicit non-file buffer id. A matching
/// basename, agent-reported path or session id is never an identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocumentIdentity {
    File(PathBuf),
    Buffer(String),
}

impl DocumentIdentity {
    /// Resolve symlinks, `.` and `..` of an existing absolute path and keep the canonical result.
    pub fn file(path: &Path) -> AcpResult<Self> {
        if !path.is_absolute() {
            return Err(AcpError::grant(
                GrantRefusal::DocumentMismatch,
                "document path must be absolute",
            ));
        }
        let canonical = std::fs::canonicalize(path).map_err(|e| {
            AcpError::grant(
                GrantRefusal::DocumentMismatch,
                format!("cannot canonicalize document: {e}"),
            )
        })?;
        Ok(Self::File(canonical))
    }

    /// Explicit identity of a buffer with no disk path. Never guessed from a file name.
    pub fn buffer(id: &str) -> AcpResult<Self> {
        if id.is_empty() || id.len() > MAX_BUFFER_ID_BYTES || id.chars().any(char::is_control) {
            return Err(AcpError::grant(
                GrantRefusal::DocumentMismatch,
                "buffer id must be 1..=256 bytes without control characters",
            ));
        }
        Ok(Self::Buffer(id.to_owned()))
    }
}

/// Selected byte range of the document (start inclusive, end exclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectedRange {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisclosureGrant {
    pub agent: AgentIdentity,
    pub epoch: u64,
    pub session_id: String,
    pub document: DocumentIdentity,
    pub range: SelectedRange,
    /// Lowercase hex SHA-256 of the exact selected bytes the user approved.
    pub digest_sha256: String,
    pub document_version: i64,
    pub expires_at_ms: u64,
    /// Maximum source bytes this grant discloses.
    pub byte_cap: usize,
    /// Exactly the selection the user saw and approved.
    pub approved_text: String,
    /// User-approved display label for the destination agent; `None` sends no path metadata.
    pub disclosed_label: Option<String>,
}

/// What the editor currently holds for the grant's document and range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSelection {
    pub document: DocumentIdentity,
    pub version: i64,
    /// Lowercase hex SHA-256 of the bytes currently in the grant's range.
    pub digest_sha256: String,
}

/// Editor-side view used for the immediate pre-send re-check.
pub trait LiveDocument {
    fn current(&self, document: &DocumentIdentity, range: SelectedRange) -> Option<LiveSelection>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Active,
    Revoked,
    Used,
}

#[derive(Debug)]
struct Record {
    grant: DisclosureGrant,
    status: Status,
}

/// What the client knows at send time.
pub struct SendContext<'a> {
    pub epoch: u64,
    pub session_id: &'a str,
    pub agent: &'a AgentIdentity,
    pub now_ms: u64,
}

#[derive(Debug, Default)]
pub struct GrantBook {
    next: GrantId,
    records: HashMap<GrantId, Record>,
}

impl GrantBook {
    pub fn register(&mut self, grant: DisclosureGrant) -> GrantId {
        self.next += 1;
        self.records.insert(
            self.next,
            Record {
                grant,
                status: Status::Active,
            },
        );
        self.next
    }

    /// Revoke every active grant; returns how many were active.
    pub fn revoke_all(&mut self) -> usize {
        let mut revoked = 0;
        for record in self.records.values_mut() {
            if record.status == Status::Active {
                record.status = Status::Revoked;
                revoked += 1;
            }
        }
        revoked
    }

    pub fn active_count(&self) -> usize {
        self.records
            .values()
            .filter(|r| r.status == Status::Active)
            .count()
    }

    /// Re-check every grant condition and consume the grant. On success returns the grant.
    /// On any refusal the grant is left unchanged and nothing may be sent.
    pub fn check_and_consume(
        &mut self,
        id: GrantId,
        context: &SendContext<'_>,
        live: &dyn LiveDocument,
    ) -> AcpResult<DisclosureGrant> {
        let record = self
            .records
            .get_mut(&id)
            .ok_or_else(|| AcpError::grant(GrantRefusal::Unknown, "no such grant"))?;
        match record.status {
            Status::Revoked => return Err(AcpError::grant(GrantRefusal::Revoked, "grant revoked")),
            Status::Used => {
                return Err(AcpError::grant(
                    GrantRefusal::AlreadyUsed,
                    "grant already consumed",
                ));
            }
            Status::Active => {}
        }
        let grant = &record.grant;
        let refuse =
            |refusal: GrantRefusal, why: &str| Err(AcpError::grant(refusal, why.to_owned()));
        if grant.epoch != context.epoch {
            return refuse(
                GrantRefusal::WrongEpoch,
                "grant belongs to another connection epoch",
            );
        }
        if grant.session_id != context.session_id {
            return refuse(
                GrantRefusal::WrongSession,
                "grant belongs to another session",
            );
        }
        if &grant.agent != context.agent {
            return refuse(
                GrantRefusal::WrongAgent,
                "grant names another agent identity",
            );
        }
        if context.now_ms >= grant.expires_at_ms {
            return refuse(GrantRefusal::Expired, "grant expired");
        }
        let range_len = grant.range.end.checked_sub(grant.range.start);
        if range_len != Some(grant.approved_text.len()) {
            return refuse(
                GrantRefusal::InconsistentApprovedText,
                "range length differs from the approved text length",
            );
        }
        if sha256_hex(grant.approved_text.as_bytes()) != grant.digest_sha256 {
            return refuse(
                GrantRefusal::InconsistentApprovedText,
                "approved text does not hash to the grant digest",
            );
        }
        if grant.approved_text.len() > grant.byte_cap {
            return refuse(
                GrantRefusal::ByteCapExceeded,
                "approved text exceeds the grant byte cap",
            );
        }
        let Some(live_now) = live.current(&grant.document, grant.range) else {
            return refuse(
                GrantRefusal::SourceUnavailable,
                "editor cannot supply the document",
            );
        };
        if live_now.document != grant.document {
            return refuse(
                GrantRefusal::DocumentMismatch,
                "live document identity differs",
            );
        }
        if live_now.version != grant.document_version {
            return refuse(
                GrantRefusal::StaleVersion,
                "document version changed since approval",
            );
        }
        if live_now.digest_sha256 != grant.digest_sha256 {
            return refuse(
                GrantRefusal::DigestMismatch,
                "selected bytes changed since approval",
            );
        }
        let grant = grant.clone();
        record.status = Status::Used;
        Ok(grant)
    }
}

/// Build the prompt text solely from the grant plus the user-typed instruction.
pub fn build_prompt_text(
    grant: &DisclosureGrant,
    instruction: &str,
    max_prompt_text_bytes: usize,
) -> AcpResult<String> {
    use std::fmt::Write;
    let mut text = String::with_capacity(instruction.len() + grant.approved_text.len() + 96);
    text.push_str(instruction);
    text.push_str("\n\n--- selection");
    if let Some(label) = &grant.disclosed_label {
        let _ = write!(text, " ({label})");
    }
    let _ = writeln!(
        text,
        " bytes {}..{} version {} ---",
        grant.range.start, grant.range.end, grant.document_version
    );
    text.push_str(&grant.approved_text);
    text.push_str("\n--- end selection ---");
    if text.len() > max_prompt_text_bytes {
        return Err(AcpError::new(
            ErrorKind::PromptTooLarge,
            format!(
                "prompt text {} bytes exceeds {}",
                text.len(),
                max_prompt_text_bytes
            ),
        ));
    }
    Ok(text)
}
