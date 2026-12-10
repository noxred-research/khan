//! Agent Client Protocol (ACP) client library: text/suggestions-only profile, v1, stdio.
//!
//! No CLI, language server or REPL entry point reaches this module, and nothing here launches a
//! third-party agent: only the in-repo test fixture is launched, by tests. Budgets are
//! test-profile defaults pending owner approval. See `docs/spec/acp-client.md`.
//!
//! This is not interoperability with any real agent.

pub mod client;
pub mod descendants;
pub mod error;
pub mod grant;
pub mod process;
pub mod render;
pub mod schema;
pub mod transcript;
pub mod transport;

pub use client::{
    AcpClient, AuthMethodSummary, AuthorityKind, ClientConfig, ClientEvent, CloseReport,
    Negotiated, PermissionPolicy, PromptEnd, PromptOutcome, State, StopReason,
};
pub use error::{AcpError, AcpResult, ErrorKind, GrantRefusal};
pub use grant::{
    DisclosureGrant, DocumentIdentity, GrantId, LiveDocument, LiveSelection, SelectedRange,
};
pub use process::{AgentIdentity, EnvPolicy, LaunchSpec};
pub use schema::Schema;
pub use transport::Budgets;
