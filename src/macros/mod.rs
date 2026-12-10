//! Compile-time macro expansion (ADR-K017 / P007-T04).
//!
//! * [`expand`]: pure, bounded, hygienic token-tree expansion plus the source
//!   map, expansion records and manifest. Portable: it imports no operating
//!   system authority and is available wherever the compiler is.
//! * [`wire`]: canonical request/expansion encodings, the structural provenance
//!   check, and (Unix) the immutable expansion cache.
//! * `host` (Linux/glibc only): the `bwrap` supervisor, the ELF-closure-pinned
//!   worker, declared-file capture and `worker_main` for the
//!   `khan-macro-worker` binary. Nothing here falls back to unconfined
//!   execution.
//!
//! Trust: an [`Expansion`] can only come from [`expand`] in this process or from
//! a fresh, observed run of the pinned worker. Anything decoded from bytes (a
//! worker reply, a cache file) is an [`UntrustedExpansion`] and becomes trusted
//! only by exact agreement with an independent producer's rederivation.
pub mod expand;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub mod host;
pub mod wire;

pub use expand::{
    CompileExpandedError, DeclaredInput, DerivedSourceBundle, Execution, ExpandRequest, Expansion,
    ExpansionFrame, ExpansionRecord, GENERATOR_VERSION, InputKind, Located, MAX_INPUT_BYTES,
    MAX_INPUTS, MAX_REQUEST_BYTES, MacroError, MacroLimits, Manifest, MapEntry, MappedDiagnostic,
    Origin, OriginKind, SandboxObservation, UntrustedExpansion, compile_expanded,
    compile_expansion, expand,
};
#[cfg(unix)]
pub use wire::ExpansionCache;
pub use wire::validate_expansion;
