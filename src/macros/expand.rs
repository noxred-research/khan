//! Bounded, hygienic token-tree macro expansion over the production lexer.
//!
//! Expansion is a deterministic transform of one source text plus explicitly
//! declared, digest-pinned inputs. Compile-time computation reuses the real
//! compiler (`compile_with_profile`) and `const_eval::evaluate`. Nothing here
//! confers operating-system isolation: that is observed separately by
//! [`super::host`].
use crate::{
    CheckedProgram,
    check::LanguageProfile,
    const_eval::{ConstantLimits, evaluate},
    digest::sha256_hex,
    eval::{RunLimits, Value},
    lexer::{self, Token, TokenKind},
    parser::valid_identifier,
    source::{Diagnostic, Limits, Span},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    rc::Rc,
};

pub const GENERATOR_VERSION: &str = "khan-macros-1";
pub const PRNG_ALGORITHM: &str = "khan-splitmix64-reject-v1";
pub const MANIFEST_SCHEMA: &str = "khan-macro-manifest-v1";
/// Hard cap for one declared input, independent of caller limits.
pub const MAX_INPUT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_INPUTS: usize = 256;
/// Hard aggregate limit, including all canonical request bytes and framing.
pub const MAX_REQUEST_BYTES: usize = 64 * 1024 * 1024;

/// Stable error codes: MX0xx grammar/semantics, MX1xx budgets (the violated
/// budget is named), MX2xx inputs/grants, MX3xx cache, MX6xx sandbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacroError {
    pub code: &'static str,
    pub message: String,
    pub span: Option<Span>,
    pub budget: Option<&'static str>,
}

impl MacroError {
    pub fn new(code: &'static str, message: impl Into<String>, span: Option<Span>) -> Self {
        Self {
            code,
            message: message.into(),
            span,
            budget: None,
        }
    }
    pub fn budget(
        code: &'static str,
        budget: &'static str,
        message: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            span,
            budget: Some(budget),
        }
    }
}

impl fmt::Display for MacroError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code)?;
        if let Some(span) = self.span {
            write!(f, " at {}..{}", span.start, span.end)?;
        }
        if let Some(budget) = self.budget {
            write!(f, " [budget {budget}]")?;
        }
        write!(f, ": {}", self.message)
    }
}
impl std::error::Error for MacroError {}

/// Every code the wire format may carry; decoding maps unknown text to MX620.
pub(crate) const CODES: &[&str] = &[
    "MX001", "MX002", "MX003", "MX004", "MX005", "MX006", "MX007", "MX101", "MX102", "MX103",
    "MX104", "MX105", "MX106", "MX107", "MX108", "MX109", "MX110", "MX111", "MX112", "MX113",
    "MX201", "MX202", "MX203", "MX204", "MX205", "MX301", "MX302", "MX303", "MX601", "MX602",
    "MX610", "MX611", "MX612", "MX613", "MX614", "MX620", "MX621", "MX622", "MX623", "MX624",
    "MX114",
];
pub(crate) const BUDGETS: &[&str] = &[
    "source-bytes",
    "tokens",
    "nesting",
    "expansion-depth",
    "expansions",
    "match-steps",
    "repetitions",
    "generated-tokens",
    "output-tokens",
    "output-bytes",
    "evals",
    "macros",
    "const-eval",
    "generated-bytes",
    "request-bytes",
    "wall-time",
    "cpu-time",
    "memory",
    "output-size",
    "descriptors",
];

/// Caller-visible, documented defaults. Every field is a hard budget.
#[derive(Clone, Debug)]
pub struct MacroLimits {
    /// Lexing, token-count and comptime compilation budgets (source, inputs, comptime).
    pub frontend: Limits,
    /// Delimiter nesting of any token tree.
    pub max_nesting: usize,
    pub max_macros: usize,
    /// Nested macro expansion depth.
    pub max_expansion_depth: usize,
    pub max_expansions: usize,
    /// Pattern-matching work across the whole request.
    pub max_match_steps: usize,
    /// Iterations of one repetition, when matching and when transcribing.
    pub max_repetitions: usize,
    /// Tokens produced by transcription across the whole request, charged before allocation.
    pub max_generated_tokens: usize,
    pub max_output_tokens: usize,
    pub max_output_bytes: usize,
    pub max_evals: usize,
    pub eval_analysis_steps: usize,
    pub eval_steps: usize,
    pub eval_heap_bytes: usize,
    /// Text and node bytes materialized by transcription across the whole request,
    /// charged before each allocation (includes, substitutions, repetitions).
    pub max_generated_bytes: usize,
}

impl Default for MacroLimits {
    fn default() -> Self {
        Self {
            frontend: Limits::default(),
            max_nesting: 128,
            max_macros: 256,
            max_expansion_depth: 64,
            max_expansions: 10_000,
            max_match_steps: 1_000_000,
            max_repetitions: 4096,
            max_generated_tokens: 1_000_000,
            max_output_tokens: 100_000,
            max_output_bytes: 1_048_576,
            max_evals: 1024,
            eval_analysis_steps: 1_000_000,
            eval_steps: 100_000,
            eval_heap_bytes: 1_048_576,
            max_generated_bytes: 64 * 1024 * 1024,
        }
    }
}

impl MacroLimits {
    fn validate(&self) -> Result<(), MacroError> {
        let values = [
            self.frontend.max_source_bytes,
            self.frontend.max_tokens,
            self.frontend.max_depth,
            self.frontend.max_steps,
            self.frontend.max_functions,
            self.frontend.max_locals,
            self.frontend.max_stack_items,
            self.max_nesting,
            self.max_macros,
            self.max_expansion_depth,
            self.max_expansions,
            self.max_match_steps,
            self.max_repetitions,
            self.max_generated_tokens,
            self.max_output_tokens,
            self.max_output_bytes,
            self.max_evals,
            self.eval_analysis_steps,
            self.eval_steps,
            self.eval_heap_bytes,
            self.max_generated_bytes,
        ];
        if values.contains(&0) {
            return Err(MacroError::new(
                "MX202",
                "every macro budget must be nonzero",
                None,
            ));
        }
        // Recursion bound: nesting plus expansion depth stays small enough for a default stack.
        if self.max_nesting > 256 || self.max_expansion_depth > 256 {
            return Err(MacroError::new(
                "MX202",
                "nesting and expansion depth budgets are capped at 256",
                None,
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputKind {
    /// Lexed with the production lexer and spliced as inert tokens.
    Tokens,
    /// Spliced as one escaped bytes literal.
    Octets,
}

impl InputKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Tokens => "tokens",
            Self::Octets => "octets",
        }
    }
}

/// A declared, digest-pinned read-only input. The pin is the grant: bytes that
/// do not hash to it are rejected before any expansion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclaredInput {
    pub name: String,
    pub kind: InputKind,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

impl DeclaredInput {
    pub fn new(
        name: &str,
        kind: InputKind,
        pinned_sha256: &str,
        bytes: Vec<u8>,
    ) -> Result<Self, MacroError> {
        let input = Self {
            name: name.to_owned(),
            kind,
            sha256: pinned_sha256.to_owned(),
            bytes,
        };
        input.validate()?;
        Ok(input)
    }

    fn validate(&self) -> Result<(), MacroError> {
        if self.name.is_empty()
            || self.name.len() > 64
            || !self
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        {
            return Err(MacroError::new(
                "MX202",
                format!("invalid declared input name {:?}", self.name),
                None,
            ));
        }
        if !is_sha256_hex(&self.sha256) {
            return Err(MacroError::new(
                "MX202",
                format!("input {} pin is not lowercase SHA-256 hex", self.name),
                None,
            ));
        }
        if self.bytes.len() > MAX_INPUT_BYTES {
            return Err(MacroError::budget(
                "MX101",
                "source-bytes",
                format!("input {} exceeds {MAX_INPUT_BYTES} bytes", self.name),
                None,
            ));
        }
        let actual = sha256_hex(&self.bytes);
        if actual != self.sha256 {
            return Err(MacroError::new(
                "MX201",
                format!(
                    "input {} drifted from its pin: pinned {}, actual {actual}",
                    self.name, self.sha256
                ),
                None,
            ));
        }
        Ok(())
    }
}

pub(crate) fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Everything that determines an expansion. Its canonical encoding is the cache
/// key; nothing outside it (clock, environment, filesystem) affects the result.
#[derive(Clone, Debug)]
pub struct ExpandRequest {
    pub source_id: String,
    pub source: String,
    /// Reviewed compiler identity bound into the key and manifest.
    pub compiler_sha256: String,
    pub profile: LanguageProfile,
    pub limits: MacroLimits,
    /// Strictly ascending by name.
    pub inputs: Vec<DeclaredInput>,
    /// Required by `$rand`; absent means randomness is denied.
    pub seed: Option<u64>,
}

impl ExpandRequest {
    pub fn new(source_id: &str, source: &str, compiler_sha256: &str) -> Self {
        Self {
            source_id: source_id.to_owned(),
            source: source.to_owned(),
            compiler_sha256: compiler_sha256.to_owned(),
            profile: LanguageProfile::Legacy,
            limits: MacroLimits::default(),
            inputs: Vec::new(),
            seed: None,
        }
    }

    /// Allocation-free exact size of the versioned canonical request encoding.
    /// Call before capturing/encoding/hashing a grant graph; even unused inputs
    /// consume the same aggregate authority budget.
    pub fn canonical_request_bytes(&self) -> Result<usize, MacroError> {
        if self.profile.is_cpu() {
            return Err(MacroError::new(
                "MX202",
                "CPU source has no admitted macro expansion contract",
                None,
            ));
        }
        if self.inputs.len() > MAX_INPUTS {
            return Err(MacroError::new("MX202", "too many declared inputs", None));
        }
        let exceeded = || {
            MacroError::budget(
                "MX101",
                "request-bytes",
                "canonical request exceeds the 64 MiB aggregate budget",
                None,
            )
        };
        // Magic, five length-prefixed strings, 21 limits, input count, seed tag.
        let mut size: usize = 8 + 5 * 8 + 21 * 8 + 4 + 1;
        let mut add = |bytes: usize| -> Result<(), MacroError> {
            size = size
                .checked_add(bytes)
                .filter(|n| *n <= MAX_REQUEST_BYTES)
                .ok_or_else(exceeded)?;
            Ok(())
        };
        for text in [
            GENERATOR_VERSION,
            self.source_id.as_str(),
            self.source.as_str(),
            self.compiler_sha256.as_str(),
            self.profile.name(),
        ] {
            add(text.len())?;
        }
        for input in &self.inputs {
            // Name, digest and payload length fields plus kind tag.
            add(3 * 8 + 1)?;
            add(input.name.len())?;
            add(input.sha256.len())?;
            add(input.bytes.len())?;
        }
        if self.seed.is_some() {
            add(8)?;
        }
        Ok(size)
    }

    pub fn validate(&self) -> Result<(), MacroError> {
        // Count the complete wire payload without copying or hashing any input.
        self.canonical_request_bytes()?;
        self.limits.validate()?;
        if self.source.len() > self.limits.frontend.max_source_bytes {
            return Err(MacroError::budget(
                "MX101",
                "source-bytes",
                "source byte limit exceeded",
                Some(Span::new(0, self.source.len())),
            ));
        }
        if self.source_id.is_empty()
            || self.source_id.len() > 128
            || !self
                .source_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'/'))
        {
            return Err(MacroError::new("MX202", "invalid source id", None));
        }
        if !is_sha256_hex(&self.compiler_sha256) {
            return Err(MacroError::new(
                "MX202",
                "compiler identity is not lowercase SHA-256 hex",
                None,
            ));
        }
        if self.inputs.len() > MAX_INPUTS {
            return Err(MacroError::new("MX202", "too many declared inputs", None));
        }
        for pair in self.inputs.windows(2) {
            if pair[0].name >= pair[1].name {
                return Err(MacroError::new(
                    "MX202",
                    "declared inputs must have unique, strictly ascending names",
                    None,
                ));
            }
        }
        for input in &self.inputs {
            input.validate()?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginKind {
    /// Copied verbatim from the original source.
    Source,
    /// Introduced by a macro template; `span` is the template token.
    Template,
    /// Computed by `$eval`, `$include` or `$rand`; `span` is that construct.
    Generated,
}

/// All spans are byte ranges of the original source text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Origin {
    pub kind: OriginKind,
    pub span: Span,
    pub expansion: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapEntry {
    /// Byte range of one token in the expanded source.
    pub out: Span,
    pub origin: Origin,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpansionRecord {
    pub id: u32,
    pub macro_name: String,
    /// Invocation tokens, in original-source coordinates.
    pub call: Span,
    pub definition: Span,
    /// Expansion whose output contained this invocation.
    pub parent: Option<u32>,
    pub depth: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputRecord {
    pub name: String,
    pub kind: InputKind,
    pub sha256: String,
    pub used: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacroRecord {
    pub name: String,
    pub span: Span,
    pub arms: u32,
}

/// Facts the host observed about one sandboxed run. Absent for in-process use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxObservation {
    pub bwrap_sha256: String,
    pub worker_sha256: String,
    /// (path inside the sandbox, SHA-256) of every mapped dynamic dependency.
    pub worker_dependencies: Vec<(String, String)>,
    /// (namespace, host inode, sandbox inode) as reported by bwrap.
    pub namespaces: Vec<(String, u64, u64)>,
    /// Limits the host applied.
    pub limits: Vec<(String, u64)>,
    /// Self-reported by the worker after installing its filter.
    pub worker_reported: Vec<(String, u64)>,
    pub cpu_ms_used: u64,
    pub wall_ms_used: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Execution {
    /// Deterministic transform of declared inputs inside the calling process:
    /// no operating-system isolation is claimed or provided.
    InProcess,
    Sandbox(SandboxObservation),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub generator: String,
    pub compiler_sha256: String,
    pub profile: String,
    pub source_id: String,
    pub source_sha256: String,
    pub expanded_sha256: String,
    pub map_sha256: String,
    pub request_sha256: String,
    pub inputs: Vec<InputRecord>,
    pub seed: Option<u64>,
    pub macros: Vec<MacroRecord>,
    pub expansions: u32,
    pub evals: u32,
    pub rand_draws: u64,
    pub execution: Execution,
    pub from_cache: bool,
}

/// An expansion this process produced: in-process by [`expand`], or by a pinned
/// worker whose run the host observed. The fields are private and no API edits
/// them, so nothing that decodes bytes (a worker reply, a cache file) can mint
/// one; those are [`UntrustedExpansion`] until [`UntrustedExpansion::into_verified`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expansion {
    expanded: String,
    /// One entry per expanded token, ascending and non-overlapping.
    map: Vec<MapEntry>,
    expansions: Vec<ExpansionRecord>,
    manifest: Manifest,
}

/// Immutable capture of the actual source transform inputs and outputs.
/// Constructible only from a sealed Expansion with its matching full request.
/// It is not a compiler certificate, publisher authentication, or sandbox proof.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DerivedSourceBundle {
    original: String,
    request_bytes: Vec<u8>,
    expanded: String,
    span_map: Vec<u8>,
    manifest: String,
    sha256: String,
}

impl DerivedSourceBundle {
    pub fn original(&self) -> &str {
        &self.original
    }
    pub fn request_bytes(&self) -> &[u8] {
        &self.request_bytes
    }
    pub fn expanded(&self) -> &str {
        &self.expanded
    }
    pub fn span_map_bytes(&self) -> &[u8] {
        &self.span_map
    }
    pub fn manifest_text(&self) -> &str {
        &self.manifest
    }
    /// Domain-separated SHA-256 over length-prefixed canonical request,
    /// expanded bytes, exact span-map bytes, and captured manifest bytes.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

/// Data from the wire or a cache file. Every field is public because it may have
/// been forged freely; structural checks cannot establish that computed values
/// (`$eval`, `$rand`, included bytes) are the true results, so it cannot be
/// compiled or relied on until verified by rederivation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UntrustedExpansion {
    pub expanded: String,
    pub map: Vec<MapEntry>,
    pub expansions: Vec<ExpansionRecord>,
    pub manifest: Manifest,
}

fn derivation_manifest(m: &Manifest) -> Manifest {
    let mut m = m.clone();
    m.execution = Execution::InProcess;
    m.from_cache = false;
    m
}

impl UntrustedExpansion {
    /// Structural provenance checks only (digests, token tiling, origins, records).
    pub fn validate(&self, request: &ExpandRequest) -> Result<(), MacroError> {
        super::wire::validate_expansion(request, self)
    }

    /// Mint a trusted expansion only by exact agreement with an independent
    /// producer's rederivation of the same request. The returned expansion is the
    /// producer's (so its execution record is that fresh run's, never this data's).
    /// An isolated producer keeps the rederivation isolated.
    pub fn into_verified(
        self,
        request: &ExpandRequest,
        producer: impl FnOnce(&ExpandRequest) -> Result<Expansion, MacroError>,
    ) -> Result<Expansion, MacroError> {
        self.validate(request)?;
        let fresh = producer(request)?;
        if !fresh.derives_same_as(&self) {
            return Err(MacroError::new(
                "MX622",
                "data differs from the independent rederivation of the same request",
                None,
            ));
        }
        Ok(fresh)
    }
}

impl Expansion {
    pub fn expanded(&self) -> &str {
        &self.expanded
    }
    pub fn map(&self) -> &[MapEntry] {
        &self.map
    }
    pub fn expansion_records(&self) -> &[ExpansionRecord] {
        &self.expansions
    }
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Bind every consuming authority field to the sealed producer request before
    /// compilation, publication, or source-bundle capture.
    pub fn verify_request(&self, request: &ExpandRequest) -> Result<(), MacroError> {
        request.validate()?;
        if self.manifest.request_sha256 != super::wire::request_digest(request)? {
            return Err(MacroError::new(
                "MX622",
                "consuming request differs from the sealed expansion request",
                None,
            ));
        }
        Ok(())
    }

    /// Capture actual original/expanded bytes and the exact canonical span map.
    /// This is a derived source bundle, NOT a replacement for the compiler's
    /// private checked-program SourceWitness (which witnesses expanded source).
    pub fn source_bundle(
        &self,
        request: &ExpandRequest,
    ) -> Result<DerivedSourceBundle, MacroError> {
        self.verify_request(request)?;
        let request_bytes = super::wire::encode_request(request)?;
        let span_map = self.span_map_bytes();
        let manifest = self.manifest_text();
        let mut bound = super::wire::Writer::new(b"KMXBND\x01\0");
        bound.bytes(&request_bytes);
        bound.bytes(self.expanded.as_bytes());
        bound.bytes(&span_map);
        bound.bytes(manifest.as_bytes());
        let sha256 = sha256_hex(&bound.0);
        Ok(DerivedSourceBundle {
            original: request.source.clone(),
            request_bytes,
            expanded: self.expanded.clone(),
            span_map,
            manifest,
            sha256,
        })
    }
    pub fn to_untrusted(&self) -> UntrustedExpansion {
        UntrustedExpansion {
            expanded: self.expanded.clone(),
            map: self.map.clone(),
            expansions: self.expansions.clone(),
            manifest: self.manifest.clone(),
        }
    }
    /// Exact agreement of expanded text, map, records and manifest, ignoring only
    /// where/whether the producing run was isolated or cached.
    pub fn derives_same_as(&self, other: &UntrustedExpansion) -> bool {
        self.expanded == other.expanded
            && self.map == other.map
            && self.expansions == other.expansions
            && derivation_manifest(&self.manifest) == derivation_manifest(&other.manifest)
    }
    /// Only the host, after observing a fresh run, records an observed execution.
    pub(crate) fn mint_observed(untrusted: UntrustedExpansion, execution: Execution) -> Self {
        let mut manifest = untrusted.manifest;
        manifest.execution = execution;
        manifest.from_cache = false;
        Self {
            expanded: untrusted.expanded,
            map: untrusted.map,
            expansions: untrusted.expansions,
            manifest,
        }
    }
    pub(crate) fn marked_cache_verified(mut self) -> Self {
        self.manifest.from_cache = true;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpansionFrame {
    pub macro_name: String,
    pub call: Span,
    pub definition: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Located {
    /// The user-visible original-source span.
    pub span: Span,
    pub origins: Vec<Origin>,
    /// Innermost-first macro frames when any overlapped token is macro-made.
    pub trace: Vec<ExpansionFrame>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MappedDiagnostic {
    /// Original source identity, including when a mismatched consuming request is rejected.
    pub source_id: String,
    pub code: &'static str,
    pub message: String,
    pub expanded_span: Span,
    pub span: Span,
    pub trace: Vec<ExpansionFrame>,
}

impl Expansion {
    /// Map an expanded-source span back to the original source.
    pub fn locate(&self, out: Span) -> Located {
        let wanted_end = out.end.max(out.start.saturating_add(1));
        let first = self.map.partition_point(|e| e.out.end <= out.start);
        let mut origins = Vec::new();
        let mut index = first;
        while index < self.map.len() && self.map[index].out.start < wanted_end && origins.len() < 64
        {
            origins.push(self.map[index].origin);
            index += 1;
        }
        if origins.is_empty()
            && let Some(last) = self.map.last()
        {
            origins.push(last.origin);
        }
        let macro_made = origins.iter().find(|o| o.kind != OriginKind::Source);
        let mut trace = Vec::new();
        let span = if let Some(origin) = macro_made {
            let mut current = origin.expansion;
            let mut root_call = origin.span;
            let mut guard = 0usize;
            while let Some(id) = current {
                let Some(record) = self.expansions.get(id as usize) else {
                    break;
                };
                trace.push(ExpansionFrame {
                    macro_name: record.macro_name.clone(),
                    call: record.call,
                    definition: record.definition,
                });
                root_call = record.call;
                current = record.parent;
                guard += 1;
                if guard > self.expansions.len() {
                    break;
                }
            }
            root_call
        } else if let (Some(a), Some(b)) = (origins.first(), origins.last()) {
            let start = origins
                .iter()
                .map(|o| o.span.start)
                .min()
                .unwrap_or(a.span.start);
            let end = origins
                .iter()
                .map(|o| o.span.end)
                .max()
                .unwrap_or(b.span.end);
            Span::new(start, end)
        } else {
            Span::default()
        };
        Located {
            span,
            origins,
            trace,
        }
    }

    /// Re-express a compiler diagnostic on the expanded source against the original.
    pub fn map_diagnostic(&self, diagnostic: &Diagnostic) -> MappedDiagnostic {
        let located = self.locate(diagnostic.span);
        MappedDiagnostic {
            source_id: self.manifest.source_id.clone(),
            code: diagnostic.code,
            message: diagnostic.message.clone(),
            expanded_span: diagnostic.span,
            span: located.span,
            trace: located.trace,
        }
    }

    /// Canonical, byte-exact span map for source-witness binding.
    pub fn span_map_bytes(&self) -> Vec<u8> {
        super::wire::span_map_bytes(&self.map)
    }

    /// Canonical audit/package metadata. The isolation claim is only what the
    /// host observed; configuration never upgrades it.
    pub fn manifest_text(&self) -> String {
        use std::fmt::Write;
        let m = &self.manifest;
        let mut t = String::new();
        let mut line = |k: &str, v: &str| {
            let _ = writeln!(t, "{k} {v}");
        };
        line("schema", MANIFEST_SCHEMA);
        line("generator", &m.generator);
        line("compiler-sha256", &m.compiler_sha256);
        line("profile", &m.profile);
        line("source-id", &m.source_id);
        line("source-sha256", &m.source_sha256);
        line("expanded-sha256", &m.expanded_sha256);
        line("span-map-sha256", &m.map_sha256);
        line("request-sha256", &m.request_sha256);
        line("determinism", "declared-input-transform");
        match &m.seed {
            Some(seed) => {
                line("seed", &seed.to_string());
                line("prng", PRNG_ALGORITHM);
            }
            None => line("seed", "none"),
        }
        line("rand-draws", &m.rand_draws.to_string());
        line("expansions", &m.expansions.to_string());
        line("evals", &m.evals.to_string());
        // This engine never runs an external generator; generator grants and
        // provenance belong to the separate, visibly non-hermetic workflow.
        line("external-generators", "not-executed-by-this-engine");
        line("from-cache", if m.from_cache { "yes" } else { "no" });
        for input in &m.inputs {
            line(
                "input",
                &format!(
                    "{} {} {} {}",
                    input.name,
                    input.kind.name(),
                    input.sha256,
                    if input.used { "used" } else { "unused" }
                ),
            );
        }
        for item in &m.macros {
            line(
                "macro",
                &format!(
                    "{} {}..{} arms={}",
                    item.name, item.span.start, item.span.end, item.arms
                ),
            );
        }
        match &m.execution {
            Execution::InProcess => {
                line("os-isolation", "none");
            }
            Execution::Sandbox(s) => {
                line("os-isolation", "observed-bwrap");
                line("bwrap-sha256", &s.bwrap_sha256);
                line("worker-sha256", &s.worker_sha256);
                for (path, digest) in &s.worker_dependencies {
                    line("worker-dependency", &format!("{path} {digest}"));
                }
                for (name, host, sandbox) in &s.namespaces {
                    line(
                        "namespace",
                        &format!("{name} host={host} sandbox={sandbox}"),
                    );
                }
                for (name, value) in &s.limits {
                    line("limit", &format!("{name}={value}"));
                }
                for (name, value) in &s.worker_reported {
                    line("worker-reported", &format!("{name}={value}"));
                }
                line("cpu-ms-used", &s.cpu_ms_used.to_string());
                line("wall-ms-used", &s.wall_ms_used.to_string());
            }
        }
        t
    }
}

/// Expand `request.source` in this process. This is a deterministic
/// declared-input transform, **not** an isolated or hermetic execution.
pub fn expand(request: &ExpandRequest) -> Result<Expansion, MacroError> {
    request.validate()?;
    let request_sha256 = super::wire::request_digest(request)?;
    let limits = &request.limits;
    let tokens = lex_checked(&request.source, &limits.frontend)?;
    let top = build_nodes(&request.source, &tokens, limits.max_nesting)?;
    let mut atoms: BTreeSet<String> = BTreeSet::new();
    for token in &tokens {
        if let TokenKind::Atom(text) = &token.kind {
            atoms.insert(text.clone());
        }
    }
    // Every spelling a declared token input can splice is reserved up front, with
    // the production bounded lexer and before any fresh binder name is chosen, so a
    // later `$include` can never collide with a renamed binder. Inputs that fail to
    // lex are reported only if a template actually includes them.
    for input in &request.inputs {
        if input.kind != InputKind::Tokens {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&input.bytes) else {
            continue;
        };
        if let Ok(input_tokens) = lex_checked(text, &limits.frontend) {
            for token in &input_tokens {
                if let TokenKind::Atom(atom) = &token.kind {
                    atoms.insert(atom.clone());
                }
            }
        }
    }
    let Collected {
        rest,
        macros,
        records,
        comptime,
    } = collect(top, limits)?;
    let (program, comptime_map) = if comptime.is_empty() {
        (None, Vec::new())
    } else {
        compile_comptime(&comptime, request)?
    };
    let mut engine = Engine {
        request,
        macros,
        program,
        comptime_map,
        atoms,
        records: Vec::new(),
        used: BTreeSet::new(),
        match_steps: 0,
        generated: 0,
        generated_bytes: 0,
        evals: 0,
        rand_state: request.seed,
        rand_draws: 0,
        live: 0,
        scopes: Vec::new(),
    };
    let nodes = engine.expand_nodes(rest, 0, None)?;
    if exceeds_nesting(&nodes, limits.max_nesting) {
        return Err(MacroError::budget(
            "MX103",
            "nesting",
            "expanded output exceeds the nesting budget",
            None,
        ));
    }
    let (expanded, map) = render(&nodes, limits)?;
    let expanded_sha256 = sha256_hex(expanded.as_bytes());
    let map_sha256 = sha256_hex(&super::wire::span_map_bytes(&map));
    let inputs = request
        .inputs
        .iter()
        .map(|input| InputRecord {
            name: input.name.clone(),
            kind: input.kind,
            sha256: input.sha256.clone(),
            used: engine.used.contains(&input.name),
        })
        .collect();
    let manifest = Manifest {
        generator: GENERATOR_VERSION.to_owned(),
        compiler_sha256: request.compiler_sha256.clone(),
        profile: request.profile.name().to_owned(),
        source_id: request.source_id.clone(),
        source_sha256: sha256_hex(request.source.as_bytes()),
        expanded_sha256,
        map_sha256,
        request_sha256,
        inputs,
        seed: request.seed,
        macros: records,
        expansions: engine.records.len() as u32,
        evals: engine.evals as u32,
        rand_draws: engine.rand_draws,
        execution: Execution::InProcess,
        from_cache: false,
    };
    let expansion = Expansion {
        expanded,
        map,
        expansions: engine.records,
        manifest,
    };
    check_residual(&expansion.expanded, limits)?;
    Ok(expansion)
}

/// Expand in-process then compile the result with the real compiler. The
/// returned diagnostic is on the *expanded* text; use
/// [`Expansion::map_diagnostic`] for original-source locations.
pub fn compile_expanded(
    request: &ExpandRequest,
) -> Result<(Expansion, CheckedProgram), CompileExpandedError> {
    let expansion = expand(request).map_err(CompileExpandedError::Expand)?;
    let program = compile_expansion(&expansion, request).map_err(CompileExpandedError::Compile)?;
    Ok((expansion, program))
}

/// Compile an expansion (from any trusted route) under the request's profile and limits.
pub fn compile_expansion(
    expansion: &Expansion,
    request: &ExpandRequest,
) -> Result<CheckedProgram, MappedDiagnostic> {
    if let Err(error) = expansion.verify_request(request) {
        return Err(MappedDiagnostic {
            source_id: expansion.manifest.source_id.clone(),
            code: error.code,
            message: error.message,
            expanded_span: Span::default(),
            span: Span::default(),
            trace: Vec::new(),
        });
    }
    crate::compile_with_profile(
        &expansion.expanded,
        &request.limits.frontend,
        request.profile,
    )
    .map_err(|d| expansion.map_diagnostic(&d))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompileExpandedError {
    Expand(MacroError),
    Compile(MappedDiagnostic),
}

impl fmt::Display for CompileExpandedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Expand(e) => write!(f, "{e}"),
            Self::Compile(d) => write!(
                f,
                "{} at {}..{}: {}",
                d.code, d.span.start, d.span.end, d.message
            ),
        }
    }
}
impl std::error::Error for CompileExpandedError {}

// ---------------------------------------------------------------------------
// Token trees

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Delim {
    Paren,
    Brace,
    Bracket,
}

impl Delim {
    fn open(self) -> &'static str {
        match self {
            Self::Paren => "(",
            Self::Brace => "{",
            Self::Bracket => "[",
        }
    }
    fn close(self) -> &'static str {
        match self {
            Self::Paren => ")",
            Self::Brace => "}",
            Self::Bracket => "]",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Atom,
    Octets,
    Comma,
    Semicolon,
    Arrow,
    StackArrow,
}

#[derive(Clone, Debug)]
struct Tok {
    text: String,
    class: Class,
    origin: Origin,
}

#[derive(Clone, Debug)]
struct Group {
    delim: Delim,
    open: Origin,
    close: Origin,
    inner: Vec<Node>,
}

#[derive(Clone, Debug)]
enum Node {
    Tok(Tok),
    Group(Group),
}

pub(crate) fn lex_checked(source: &str, limits: &Limits) -> Result<Vec<Token>, MacroError> {
    lexer::lex(source, limits).map_err(|d| match d.code {
        "E0001" => MacroError::budget("MX101", "source-bytes", d.message, Some(d.span)),
        "E0003" => MacroError::budget("MX102", "tokens", d.message, Some(d.span)),
        _ => MacroError::new("MX001", format!("{}: {}", d.code, d.message), Some(d.span)),
    })
}

struct OpenFrame {
    delim: Delim,
    open: Origin,
    inner: Vec<Node>,
}

fn push_node(stack: &mut [OpenFrame], top: &mut Vec<Node>, node: Node) {
    match stack.last_mut() {
        Some(frame) => frame.inner.push(node),
        None => top.push(node),
    }
}

/// Iterative: input nesting cannot recurse the host stack.
fn build_nodes(
    source: &str,
    tokens: &[Token],
    max_nesting: usize,
) -> Result<Vec<Node>, MacroError> {
    let mut stack: Vec<OpenFrame> = Vec::new();
    let mut top = Vec::new();
    for token in tokens {
        let origin = Origin {
            kind: OriginKind::Source,
            span: token.span,
            expansion: None,
        };
        let simple = |text: &str, class| {
            Node::Tok(Tok {
                text: text.to_owned(),
                class,
                origin,
            })
        };
        let node = match &token.kind {
            TokenKind::LParen | TokenKind::LBrace | TokenKind::LBracket => {
                if stack.len() >= max_nesting {
                    return Err(MacroError::budget(
                        "MX103",
                        "nesting",
                        "delimiter nesting budget exceeded",
                        Some(token.span),
                    ));
                }
                let delim = match token.kind {
                    TokenKind::LParen => Delim::Paren,
                    TokenKind::LBrace => Delim::Brace,
                    _ => Delim::Bracket,
                };
                stack.push(OpenFrame {
                    delim,
                    open: origin,
                    inner: Vec::new(),
                });
                continue;
            }
            TokenKind::RParen | TokenKind::RBrace | TokenKind::RBracket => {
                let delim = match token.kind {
                    TokenKind::RParen => Delim::Paren,
                    TokenKind::RBrace => Delim::Brace,
                    _ => Delim::Bracket,
                };
                let frame = stack.pop().ok_or_else(|| {
                    MacroError::new("MX001", "unbalanced closing delimiter", Some(token.span))
                })?;
                if frame.delim != delim {
                    return Err(MacroError::new(
                        "MX001",
                        "mismatched closing delimiter",
                        Some(token.span),
                    ));
                }
                Node::Group(Group {
                    delim,
                    open: frame.open,
                    close: origin,
                    inner: frame.inner,
                })
            }
            TokenKind::Comma => simple(",", Class::Comma),
            TokenKind::Semicolon => simple(";", Class::Semicolon),
            TokenKind::Arrow => simple("->", Class::Arrow),
            TokenKind::StackArrow => simple("--", Class::StackArrow),
            TokenKind::Atom(text) => simple(text, Class::Atom),
            TokenKind::Octets(_) => {
                simple(&source[token.span.start..token.span.end], Class::Octets)
            }
        };
        push_node(&mut stack, &mut top, node);
    }
    if let Some(frame) = stack.last() {
        return Err(MacroError::new(
            "MX001",
            "unclosed delimiter",
            Some(frame.open.span),
        ));
    }
    Ok(top)
}

fn exceeds_nesting(nodes: &[Node], limit: usize) -> bool {
    fn deeper(nodes: &[Node], depth: usize, limit: usize) -> bool {
        nodes.iter().any(|n| match n {
            Node::Tok(_) => false,
            Node::Group(g) => depth + 1 > limit || deeper(&g.inner, depth + 1, limit),
        })
    }
    deeper(nodes, 0, limit)
}

fn count_nodes(nodes: &[Node]) -> usize {
    nodes
        .iter()
        .map(|n| match n {
            Node::Tok(_) => 1,
            Node::Group(g) => 2usize.saturating_add(count_nodes(&g.inner)),
        })
        .fold(0usize, usize::saturating_add)
}

/// Approximate live bytes of one node, charged per generated token.
const NODE_OVERHEAD_BYTES: usize = 96;

fn node_bytes(node: &Node) -> usize {
    match node {
        Node::Tok(t) => t.text.len(),
        Node::Group(g) => g
            .inner
            .iter()
            .map(node_bytes)
            .fold(2usize, usize::saturating_add),
    }
}

fn node_count(node: &Node) -> usize {
    match node {
        Node::Tok(_) => 1,
        Node::Group(g) => 2usize.saturating_add(count_nodes(&g.inner)),
    }
}

fn set_origin(nodes: &mut [Node], origin: Origin) {
    for node in nodes {
        match node {
            Node::Tok(t) => t.origin = origin,
            Node::Group(g) => {
                g.open = origin;
                g.close = origin;
                set_origin(&mut g.inner, origin);
            }
        }
    }
}

fn node_span(node: &Node) -> Span {
    match node {
        Node::Tok(t) => t.origin.span,
        Node::Group(g) => union(g.open.span, g.close.span),
    }
}

fn union(a: Span, b: Span) -> Span {
    Span::new(a.start.min(b.start), a.end.max(b.end))
}

/// Count tokens and bytes before allocating the output, then print
/// deterministically: single spaces, one newline after each top-level `}`.
fn render(nodes: &[Node], limits: &MacroLimits) -> Result<(String, Vec<MapEntry>), MacroError> {
    fn measure(nodes: &[Node], tokens: &mut usize, bytes: &mut usize) {
        for node in nodes {
            match node {
                Node::Tok(t) => {
                    *tokens = tokens.saturating_add(1);
                    *bytes = bytes.saturating_add(t.text.len());
                }
                Node::Group(g) => {
                    *tokens = tokens.saturating_add(2);
                    *bytes = bytes.saturating_add(2);
                    measure(&g.inner, tokens, bytes);
                }
            }
        }
    }
    fn push(text: &mut String, map: &mut Vec<MapEntry>, piece: &str, origin: Origin) {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push(' ');
        }
        let start = text.len();
        text.push_str(piece);
        map.push(MapEntry {
            out: Span::new(start, text.len()),
            origin,
        });
    }
    fn emit(nodes: &[Node], top: bool, text: &mut String, map: &mut Vec<MapEntry>) {
        for node in nodes {
            match node {
                Node::Tok(t) => push(text, map, &t.text, t.origin),
                Node::Group(g) => {
                    push(text, map, g.delim.open(), g.open);
                    emit(&g.inner, false, text, map);
                    push(text, map, g.delim.close(), g.close);
                    if top && g.delim == Delim::Brace {
                        text.push('\n');
                    }
                }
            }
        }
    }
    let (mut tokens, mut bytes) = (0usize, 0usize);
    measure(nodes, &mut tokens, &mut bytes);
    if tokens > limits.max_output_tokens {
        return Err(MacroError::budget(
            "MX109",
            "output-tokens",
            format!(
                "expanded output has {tokens} tokens; budget {}",
                limits.max_output_tokens
            ),
            None,
        ));
    }
    let total = bytes.saturating_add(tokens).saturating_add(1);
    if total > limits.max_output_bytes {
        return Err(MacroError::budget(
            "MX110",
            "output-bytes",
            format!(
                "expanded output needs up to {total} bytes; budget {}",
                limits.max_output_bytes
            ),
            None,
        ));
    }
    let mut text = String::with_capacity(total);
    let mut map = Vec::with_capacity(tokens);
    emit(nodes, true, &mut text, &mut map);
    Ok((text, map))
}

/// Source and expansion output may not retain macro syntax: that would let
/// macro-generated text smuggle declarations or unexpanded invocations past the
/// expander's provenance accounting.
pub(crate) fn check_residual(expanded: &str, limits: &MacroLimits) -> Result<(), MacroError> {
    let tokens = lex_checked(expanded, &limits.frontend)?;
    let mut depth = 0usize;
    for token in &tokens {
        match &token.kind {
            TokenKind::LParen | TokenKind::LBrace | TokenKind::LBracket => depth += 1,
            TokenKind::RParen | TokenKind::RBrace | TokenKind::RBracket => {
                depth = depth.saturating_sub(1)
            }
            TokenKind::Atom(text) => {
                let residual = text.starts_with('$')
                    || (text.len() > 1 && text.ends_with('!'))
                    || (depth == 0 && (text == "macro" || text == "comptime"));
                if residual {
                    return Err(MacroError::new(
                        "MX004",
                        format!("macro syntax {text:?} survived expansion"),
                        Some(token.span),
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Declarations

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Frag {
    Tt,
    Ident,
    Int,
    Lit,
    Ty,
    Block,
}

#[derive(Clone, Debug)]
enum Pat {
    Tok {
        text: String,
        class: Class,
    },
    Group {
        delim: Delim,
        inner: Vec<Pat>,
    },
    Frag {
        name: String,
        frag: Frag,
    },
    Rep {
        inner: Vec<Pat>,
        sep: Option<(String, Class)>,
        plus: bool,
    },
}

#[derive(Clone, Debug)]
enum Tpl {
    Tok(Tok),
    Group {
        delim: Delim,
        open: Origin,
        close: Origin,
        inner: Vec<Tpl>,
    },
    Var {
        name: String,
        origin: Origin,
    },
    Rep {
        inner: Vec<Tpl>,
        sep: Option<Tok>,
        plus: bool,
    },
    Eval {
        args: Vec<Tpl>,
        origin: Origin,
    },
    Include {
        name: String,
        origin: Origin,
    },
    Rand {
        args: Vec<Tpl>,
        origin: Origin,
    },
}

struct Arm {
    pat: Vec<Pat>,
    tpl: Vec<Tpl>,
}

struct MacroDef {
    span: Span,
    arms: Vec<Arm>,
}

struct Collected {
    rest: Vec<Node>,
    macros: BTreeMap<String, Rc<MacroDef>>,
    records: Vec<MacroRecord>,
    comptime: Vec<Node>,
}

fn is_atom(node: &Node, text: &str) -> bool {
    matches!(node, Node::Tok(t) if t.class == Class::Atom && t.text == text)
}

fn syntax(message: &str, span: Span) -> MacroError {
    MacroError::new("MX003", message, Some(span))
}

fn collect(top: Vec<Node>, limits: &MacroLimits) -> Result<Collected, MacroError> {
    let mut rest = Vec::new();
    let mut macros: BTreeMap<String, Rc<MacroDef>> = BTreeMap::new();
    let mut records = Vec::new();
    let mut comptime = Vec::new();
    let mut iter = top.into_iter().peekable();
    while let Some(node) = iter.next() {
        if is_atom(&node, "macro") {
            let start = node_span(&node);
            let name = match iter.next() {
                Some(Node::Tok(t))
                    if t.class == Class::Atom
                        && valid_identifier(&t.text)
                        && !t.text.contains('.') =>
                {
                    t.text
                }
                _ => {
                    return Err(MacroError::new(
                        "MX001",
                        "macro requires a simple identifier name",
                        Some(start),
                    ));
                }
            };
            let body = match iter.next() {
                Some(Node::Group(g)) if g.delim == Delim::Brace => g,
                _ => {
                    return Err(MacroError::new(
                        "MX001",
                        "macro requires a braced arm list",
                        Some(start),
                    ));
                }
            };
            if macros.len() >= limits.max_macros {
                return Err(MacroError::budget(
                    "MX112",
                    "macros",
                    "macro declaration budget exceeded",
                    Some(start),
                ));
            }
            if macros.contains_key(&name) {
                return Err(MacroError::new(
                    "MX003",
                    format!("macro {name} declared twice"),
                    Some(start),
                ));
            }
            let span = union(start, body.close.span);
            let arms = parse_arms(&body.inner, span)?;
            records.push(MacroRecord {
                name: name.clone(),
                span,
                arms: arms.len() as u32,
            });
            macros.insert(name, Rc::new(MacroDef { span, arms }));
        } else if is_atom(&node, "comptime") {
            match iter.next() {
                Some(Node::Group(g)) if g.delim == Delim::Brace => comptime.extend(g.inner),
                _ => {
                    return Err(MacroError::new(
                        "MX001",
                        "comptime requires a braced block",
                        Some(node_span(&node)),
                    ));
                }
            }
        } else {
            rest.push(node);
        }
    }
    records.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Collected {
        rest,
        macros,
        records,
        comptime,
    })
}

fn parse_arms(nodes: &[Node], span: Span) -> Result<Vec<Arm>, MacroError> {
    let mut arms = Vec::new();
    let mut i = 0;
    while i < nodes.len() {
        let pattern = match &nodes[i] {
            Node::Group(g) if g.delim == Delim::Paren => g,
            other => {
                return Err(syntax(
                    "macro arm must start with a parenthesized pattern",
                    node_span(other),
                ));
            }
        };
        if !nodes.get(i + 1).is_some_and(|n| is_atom(n, "=>")) {
            return Err(syntax(
                "macro arm requires `=>` after its pattern",
                pattern.close.span,
            ));
        }
        let template = match nodes.get(i + 2) {
            Some(Node::Group(g)) if g.delim == Delim::Brace => g,
            _ => {
                return Err(syntax(
                    "macro arm requires a braced template",
                    pattern.close.span,
                ));
            }
        };
        i += 3;
        if matches!(nodes.get(i), Some(Node::Tok(t)) if matches!(t.class, Class::Comma | Class::Semicolon))
        {
            i += 1;
        }
        let mut depths = BTreeMap::new();
        let pat = parse_pat(&pattern.inner, &mut depths, 0)?;
        let tpl = parse_tpl(&template.inner, &depths, 0)?;
        arms.push(Arm { pat, tpl });
    }
    if arms.is_empty() {
        return Err(syntax("macro has no arms", span));
    }
    Ok(arms)
}

fn repetition_op(nodes: &[Node], i: usize) -> Option<(Option<&Tok>, usize)> {
    match nodes.get(i)? {
        Node::Tok(o) if o.class == Class::Atom && (o.text == "*" || o.text == "+") => {
            Some((None, i + 1))
        }
        Node::Tok(s) if matches!(s.class, Class::Comma | Class::Semicolon) => {
            match nodes.get(i + 1)? {
                Node::Tok(o) if o.class == Class::Atom && (o.text == "*" || o.text == "+") => {
                    Some((Some(s), i + 2))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn parse_pat(
    nodes: &[Node],
    depths: &mut BTreeMap<String, usize>,
    depth: usize,
) -> Result<Vec<Pat>, MacroError> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < nodes.len() {
        match &nodes[i] {
            Node::Tok(t) if t.class == Class::Atom && t.text == "$" => {
                let group = match nodes.get(i + 1) {
                    Some(Node::Group(g)) if g.delim == Delim::Paren => g,
                    _ => return Err(syntax("`$` must start a repetition group", t.origin.span)),
                };
                let inner = parse_pat(&group.inner, depths, depth + 1)?;
                let Some((sep, next)) = repetition_op(nodes, i + 2) else {
                    return Err(syntax("repetition requires `*` or `+`", group.close.span));
                };
                let plus = matches!(&nodes[next - 1], Node::Tok(o) if o.text == "+");
                out.push(Pat::Rep {
                    inner,
                    sep: sep.map(|s| (s.text.clone(), s.class)),
                    plus,
                });
                i = next;
            }
            Node::Tok(t) if t.class == Class::Atom && t.text.starts_with('$') => {
                let body = &t.text[1..];
                let (name, frag) = body.split_once(':').ok_or_else(|| {
                    syntax("pattern variable requires `$name:fragment`", t.origin.span)
                })?;
                if !valid_identifier(name) || name.contains('.') {
                    return Err(syntax("invalid pattern variable name", t.origin.span));
                }
                let frag = match frag {
                    "tt" => Frag::Tt,
                    "ident" => Frag::Ident,
                    "int" => Frag::Int,
                    "lit" => Frag::Lit,
                    "ty" => Frag::Ty,
                    "block" => Frag::Block,
                    _ => return Err(syntax("unknown fragment kind", t.origin.span)),
                };
                if depths.insert(name.to_owned(), depth).is_some() {
                    return Err(syntax("pattern variable bound twice", t.origin.span));
                }
                out.push(Pat::Frag {
                    name: name.to_owned(),
                    frag,
                });
                i += 1;
            }
            Node::Tok(t) => {
                out.push(Pat::Tok {
                    text: t.text.clone(),
                    class: t.class,
                });
                i += 1;
            }
            Node::Group(g) => {
                out.push(Pat::Group {
                    delim: g.delim,
                    inner: parse_pat(&g.inner, depths, depth)?,
                });
                i += 1;
            }
        }
    }
    Ok(out)
}

fn parse_tpl(
    nodes: &[Node],
    depths: &BTreeMap<String, usize>,
    depth: usize,
) -> Result<Vec<Tpl>, MacroError> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < nodes.len() {
        match &nodes[i] {
            Node::Tok(t) if t.class == Class::Atom && t.text == "$" => {
                let group = match nodes.get(i + 1) {
                    Some(Node::Group(g)) if g.delim == Delim::Paren => g,
                    _ => return Err(syntax("`$` must start a repetition group", t.origin.span)),
                };
                let inner = parse_tpl(&group.inner, depths, depth + 1)?;
                let Some((sep, next)) = repetition_op(nodes, i + 2) else {
                    return Err(syntax("repetition requires `*` or `+`", group.close.span));
                };
                let plus = matches!(&nodes[next - 1], Node::Tok(o) if o.text == "+");
                let mut vars = Vec::new();
                tpl_vars(&inner, &mut vars);
                let driven = vars
                    .iter()
                    .any(|v| depths.get(v).is_some_and(|d| *d > depth));
                if !driven {
                    return Err(syntax(
                        "repetition uses no repeated pattern variable",
                        group.close.span,
                    ));
                }
                out.push(Tpl::Rep {
                    inner,
                    sep: sep.cloned(),
                    plus,
                });
                i = next;
            }
            Node::Tok(t)
                if t.class == Class::Atom
                    && matches!(t.text.as_str(), "$eval" | "$include" | "$rand") =>
            {
                let group = match nodes.get(i + 1) {
                    Some(Node::Group(g)) if g.delim == Delim::Paren => g,
                    _ => {
                        return Err(syntax(
                            "`$eval`, `$include` and `$rand` take a parenthesized form",
                            t.origin.span,
                        ));
                    }
                };
                let origin = Origin {
                    kind: OriginKind::Generated,
                    span: union(t.origin.span, group.close.span),
                    expansion: None,
                };
                match t.text.as_str() {
                    "$include" => {
                        let name = match group.inner.as_slice() {
                            [Node::Tok(n)] if n.class == Class::Atom => n.text.clone(),
                            _ => {
                                return Err(syntax(
                                    "`$include` takes exactly one input name",
                                    origin.span,
                                ));
                            }
                        };
                        out.push(Tpl::Include { name, origin });
                    }
                    "$eval" => out.push(Tpl::Eval {
                        args: parse_tpl(&group.inner, depths, depth)?,
                        origin,
                    }),
                    _ => out.push(Tpl::Rand {
                        args: parse_tpl(&group.inner, depths, depth)?,
                        origin,
                    }),
                }
                i += 2;
            }
            Node::Tok(t) if t.class == Class::Atom && t.text.starts_with('$') => {
                let name = &t.text[1..];
                match depths.get(name) {
                    Some(d) if *d == depth => out.push(Tpl::Var {
                        name: name.to_owned(),
                        origin: t.origin,
                    }),
                    Some(_) => {
                        return Err(syntax(
                            "template variable is used at a different repetition depth than it was matched",
                            t.origin.span,
                        ));
                    }
                    None => {
                        return Err(syntax(
                            "template variable is not bound by the pattern",
                            t.origin.span,
                        ));
                    }
                }
                i += 1;
            }
            Node::Tok(t) => {
                out.push(Tpl::Tok(t.clone()));
                i += 1;
            }
            Node::Group(g) => {
                out.push(Tpl::Group {
                    delim: g.delim,
                    open: g.open,
                    close: g.close,
                    inner: parse_tpl(&g.inner, depths, depth)?,
                });
                i += 1;
            }
        }
    }
    Ok(out)
}

fn tpl_vars(tpl: &[Tpl], out: &mut Vec<String>) {
    for item in tpl {
        match item {
            Tpl::Var { name, .. } => out.push(name.clone()),
            Tpl::Group { inner, .. } | Tpl::Rep { inner, .. } => tpl_vars(inner, out),
            Tpl::Eval { args, .. } | Tpl::Rand { args, .. } => tpl_vars(args, out),
            Tpl::Tok(_) | Tpl::Include { .. } => {}
        }
    }
}

fn tpl_tokens(tpl: &[Tpl]) -> usize {
    tpl.iter()
        .map(|item| match item {
            Tpl::Tok(_) | Tpl::Var { .. } | Tpl::Include { .. } => 1,
            Tpl::Group { inner, .. } => 2usize.saturating_add(tpl_tokens(inner)),
            Tpl::Rep { inner, sep, .. } => {
                tpl_tokens(inner).saturating_add(usize::from(sep.is_some()))
            }
            Tpl::Eval { args, .. } | Tpl::Rand { args, .. } => tpl_tokens(args).saturating_add(1),
        })
        .fold(0usize, usize::saturating_add)
}

fn param_binders(group: &[Tpl]) -> Vec<String> {
    let mut out = Vec::new();
    let mut expect_name = true;
    for item in group {
        match item {
            Tpl::Tok(t) if t.class == Class::Comma => expect_name = true,
            Tpl::Tok(t)
                if expect_name
                    && t.class == Class::Atom
                    && valid_identifier(&t.text)
                    && !t.text.contains('.') =>
            {
                out.push(t.text.clone());
                expect_name = false;
            }
            _ => expect_name = false,
        }
    }
    out
}

/// `fn name ( p T, ... ) [-> results] { body }` introduced by a template: the
/// parameter spellings are in scope in the parameter list (index of that group)
/// and in the body (the next braced group of the same list).
fn fn_scopes(tpl: &[Tpl]) -> BTreeMap<usize, Vec<String>> {
    let mut out = BTreeMap::new();
    for (i, item) in tpl.iter().enumerate() {
        if !matches!(item, Tpl::Tok(t) if t.class == Class::Atom && t.text == "fn") {
            continue;
        }
        let Some(Tpl::Group {
            delim: Delim::Paren,
            inner,
            ..
        }) = tpl.get(i + 2)
        else {
            continue;
        };
        let names = param_binders(inner);
        if names.is_empty() {
            continue;
        }
        out.insert(i + 2, names.clone());
        for (k, later) in tpl.iter().enumerate().skip(i + 3) {
            match later {
                Tpl::Group {
                    delim: Delim::Brace,
                    ..
                } => {
                    out.insert(k, names);
                    break;
                }
                Tpl::Tok(t) if t.class == Class::Atom && t.text == "fn" => break,
                _ => {}
            }
        }
    }
    out
}

/// Every spelling the template introduces as a binder (`let` and `fn` parameters);
/// whether a given occurrence is renamed is decided by scope at transcription.
fn binders(tpl: &[Tpl], out: &mut BTreeSet<String>) {
    for names in fn_scopes(tpl).values() {
        out.extend(names.iter().cloned());
    }
    for (i, item) in tpl.iter().enumerate() {
        match item {
            Tpl::Tok(t) if t.class == Class::Atom && t.text == "let" => {
                if let Some(Tpl::Tok(name)) = tpl.get(i + 1)
                    && name.class == Class::Atom
                    && valid_identifier(&name.text)
                {
                    out.insert(name.text.clone());
                }
            }
            Tpl::Group { inner, .. } | Tpl::Rep { inner, .. } => binders(inner, out),
            Tpl::Eval { args, .. } | Tpl::Rand { args, .. } => binders(args, out),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// Comptime

fn compile_comptime(
    nodes: &[Node],
    request: &ExpandRequest,
) -> Result<(Option<CheckedProgram>, Vec<MapEntry>), MacroError> {
    let limits = &request.limits;
    let mut forbidden = false;
    fn scan(nodes: &[Node], forbidden: &mut bool) {
        for node in nodes {
            match node {
                Node::Tok(t) => {
                    if t.class == Class::Atom
                        && (t.text.starts_with('$') || (t.text.len() > 1 && t.text.ends_with('!')))
                    {
                        *forbidden = true;
                    }
                }
                Node::Group(g) => scan(&g.inner, forbidden),
            }
        }
    }
    scan(nodes, &mut forbidden);
    if forbidden {
        return Err(MacroError::new(
            "MX005",
            "comptime blocks are plain Khan source and may not contain macro syntax",
            None,
        ));
    }
    if exceeds_nesting(nodes, limits.max_nesting) {
        return Err(MacroError::budget(
            "MX103",
            "nesting",
            "comptime nesting budget exceeded",
            None,
        ));
    }
    let (text, map) = render(nodes, limits)?;
    match crate::compile_with_profile(&text, &limits.frontend, request.profile) {
        Ok(program) => Ok((Some(program), map)),
        Err(d) => {
            let span = map_comptime_span(&map, d.span);
            Err(MacroError::new(
                "MX005",
                format!(
                    "comptime source failed to compile: {}: {}",
                    d.code, d.message
                ),
                Some(span),
            ))
        }
    }
}

fn map_comptime_span(map: &[MapEntry], span: Span) -> Span {
    let wanted_end = span.end.max(span.start.saturating_add(1));
    let first = map.partition_point(|e| e.out.end <= span.start);
    let mut found: Option<Span> = None;
    for entry in map[first..].iter().take_while(|e| e.out.start < wanted_end) {
        found = Some(match found {
            Some(prev) => union(prev, entry.origin.span),
            None => entry.origin.span,
        });
    }
    found
        .or_else(|| map.last().map(|e| e.origin.span))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Matching and transcription

#[derive(Clone, Debug)]
enum Bind {
    Leaf(Node),
    Seq(Vec<Bind>),
}

struct Engine<'a> {
    request: &'a ExpandRequest,
    macros: BTreeMap<String, Rc<MacroDef>>,
    program: Option<CheckedProgram>,
    comptime_map: Vec<MapEntry>,
    atoms: BTreeSet<String>,
    records: Vec<ExpansionRecord>,
    used: BTreeSet<String>,
    match_steps: usize,
    generated: usize,
    generated_bytes: usize,
    evals: usize,
    rand_state: Option<u64>,
    rand_draws: u64,
    live: usize,
    /// Template-introduced binder spellings currently in scope (renamed on use).
    scopes: Vec<String>,
}

struct Ctx<'c> {
    id: u32,
    rename: &'c BTreeMap<String, String>,
}

fn is_numeric_atom(text: &str) -> bool {
    let b = text.as_bytes();
    b.first().is_some_and(u8::is_ascii_digit)
        || (matches!(b.first(), Some(b'-' | b'+')) && b.get(1).is_some_and(u8::is_ascii_digit))
}

fn parse_scalar(atom: &str) -> Option<Value> {
    match atom {
        "true" => return Some(Value::Bool(true)),
        "false" => return Some(Value::Bool(false)),
        _ => {}
    }
    if !is_numeric_atom(atom) {
        return None;
    }
    let (digits, suffix) = ["i64", "i32", "f32", "f64"]
        .iter()
        .find_map(|s| atom.strip_suffix(s).map(|n| (n, *s)))
        .unwrap_or((atom, ""));
    let b = digits.as_bytes();
    for (i, c) in b.iter().enumerate() {
        if *c == b'_'
            && (i == 0
                || i + 1 == b.len()
                || !b[i - 1].is_ascii_digit()
                || !b[i + 1].is_ascii_digit())
        {
            return None;
        }
    }
    let digits = digits.replace('_', "");
    match suffix {
        "i32" => digits.parse::<i32>().ok().map(Value::I32),
        "i64" => digits.parse::<i64>().ok().map(Value::I64),
        "f32" => digits
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .map(Value::F32),
        "f64" => digits
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(Value::F64),
        _ if digits.contains(['.', 'e', 'E']) => digits
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(Value::F64),
        _ => digits.parse::<i64>().ok().map(Value::I64),
    }
}

fn is_int_atom(text: &str) -> bool {
    matches!(parse_scalar(text), Some(Value::I64(_) | Value::I32(_)))
}

fn value_text(value: &Value) -> Option<String> {
    Some(match value {
        Value::I64(v) => v.to_string(),
        Value::I32(v) => format!("{v}i32"),
        Value::Bool(v) => v.to_string(),
        Value::F32(v) if v.is_finite() => format!("{v:?}f32"),
        Value::F64(v) if v.is_finite() => format!("{v:?}f64"),
        _ => return None,
    })
}

/// Khan-owned generator: SplitMix64 stream, rejection sampling for ranges.
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn draw_range(state: &mut u64, draws: &mut u64, lo: i64, hi: i64) -> Option<i64> {
    let span = (i128::from(hi) - i128::from(lo) + 1) as u128;
    if span == 1u128 << 64 {
        *draws += 1;
        return Some(splitmix64(state) as i64);
    }
    let span = span as u64;
    let threshold = span.wrapping_neg() % span;
    for _ in 0..1024 {
        *draws += 1;
        let x = splitmix64(state);
        if x >= threshold {
            return Some((i128::from(lo) + i128::from(x % span)) as i64);
        }
    }
    None
}

fn pat_names(pats: &[Pat], out: &mut Vec<String>) {
    for pat in pats {
        match pat {
            Pat::Frag { name, .. } => out.push(name.clone()),
            Pat::Group { inner, .. } | Pat::Rep { inner, .. } => pat_names(inner, out),
            Pat::Tok { .. } => {}
        }
    }
}

impl Engine<'_> {
    fn enter(&mut self) -> Result<(), MacroError> {
        self.live += 1;
        let cap = self.request.limits.max_nesting + self.request.limits.max_expansion_depth;
        if self.live > cap {
            self.live -= 1;
            return Err(MacroError::budget(
                "MX103",
                "nesting",
                "combined nesting and expansion recursion budget exceeded",
                None,
            ));
        }
        Ok(())
    }

    fn charge(&mut self, tokens: usize, span: Span) -> Result<(), MacroError> {
        let next = self.generated.saturating_add(tokens);
        if next > self.request.limits.max_generated_tokens {
            return Err(MacroError::budget(
                "MX108",
                "generated-tokens",
                format!(
                    "expansion would generate {next} tokens; budget {}",
                    self.request.limits.max_generated_tokens
                ),
                Some(span),
            ));
        }
        self.generated = next;
        self.charge_bytes(tokens.saturating_mul(NODE_OVERHEAD_BYTES), span)
    }

    /// Charge live/generated text and node bytes before the allocation they describe.
    fn charge_bytes(&mut self, bytes: usize, span: Span) -> Result<(), MacroError> {
        let next = self.generated_bytes.saturating_add(bytes);
        if next > self.request.limits.max_generated_bytes {
            return Err(MacroError::budget(
                "MX114",
                "generated-bytes",
                format!(
                    "expansion would materialize {next} bytes; budget {}",
                    self.request.limits.max_generated_bytes
                ),
                Some(span),
            ));
        }
        self.generated_bytes = next;
        Ok(())
    }

    fn tick(&mut self, span: Span) -> Result<(), MacroError> {
        self.match_steps += 1;
        if self.match_steps > self.request.limits.max_match_steps {
            return Err(MacroError::budget(
                "MX106",
                "match-steps",
                "pattern matching work budget exceeded",
                Some(span),
            ));
        }
        Ok(())
    }

    fn expand_nodes(
        &mut self,
        nodes: Vec<Node>,
        depth: u32,
        parent: Option<u32>,
    ) -> Result<Vec<Node>, MacroError> {
        self.enter()?;
        let result = self.expand_inner(nodes, depth, parent);
        self.live -= 1;
        result
    }

    fn expand_inner(
        &mut self,
        nodes: Vec<Node>,
        depth: u32,
        parent: Option<u32>,
    ) -> Result<Vec<Node>, MacroError> {
        let mut out = Vec::with_capacity(nodes.len());
        let mut iter = nodes.into_iter().peekable();
        while let Some(node) = iter.next() {
            match node {
                Node::Tok(t)
                    if t.class == Class::Atom && t.text.len() > 1 && t.text.ends_with('!') =>
                {
                    if !matches!(iter.peek(), Some(Node::Group(_))) {
                        return Err(MacroError::new(
                            "MX002",
                            format!(
                                "macro invocation {} requires a delimited argument group",
                                t.text
                            ),
                            Some(t.origin.span),
                        ));
                    }
                    let Some(Node::Group(group)) = iter.next() else {
                        return Err(MacroError::new(
                            "MX002",
                            "invocation group vanished",
                            Some(t.origin.span),
                        ));
                    };
                    let expanded = self.invoke(&t, group, depth, parent)?;
                    out.extend(expanded);
                }
                Node::Group(mut g) => {
                    g.inner = self.expand_nodes(g.inner, depth, parent)?;
                    out.push(Node::Group(g));
                }
                tok @ Node::Tok(_) => out.push(tok),
            }
        }
        Ok(out)
    }

    fn invoke(
        &mut self,
        head: &Tok,
        group: Group,
        depth: u32,
        parent: Option<u32>,
    ) -> Result<Vec<Node>, MacroError> {
        let name = &head.text[..head.text.len() - 1];
        let call = union(head.origin.span, group.close.span);
        let limits = &self.request.limits;
        if depth as usize >= limits.max_expansion_depth {
            return Err(MacroError::budget(
                "MX104",
                "expansion-depth",
                format!(
                    "macro {name} exceeds expansion depth {}",
                    limits.max_expansion_depth
                ),
                Some(call),
            ));
        }
        if self.records.len() >= limits.max_expansions {
            return Err(MacroError::budget(
                "MX105",
                "expansions",
                format!("expansion count budget {} exceeded", limits.max_expansions),
                Some(call),
            ));
        }
        let Some(def) = self.macros.get(name).cloned() else {
            return Err(MacroError::new(
                "MX002",
                format!("unknown macro {name}"),
                Some(call),
            ));
        };
        let id = self.records.len() as u32;
        self.records.push(ExpansionRecord {
            id,
            macro_name: name.to_owned(),
            call,
            definition: def.span,
            parent,
            depth: depth + 1,
        });
        let mut chosen = None;
        for arm in &def.arms {
            let mut binds = BTreeMap::new();
            let consumed = self.match_prefix(&arm.pat, &group.inner, &mut binds)?;
            if consumed == Some(group.inner.len()) {
                chosen = Some((arm, binds));
                break;
            }
        }
        let Some((arm, binds)) = chosen else {
            return Err(MacroError::new(
                "MX002",
                format!("no arm of macro {name} matches this invocation"),
                Some(call),
            ));
        };
        let mut names = BTreeSet::new();
        binders(&arm.tpl, &mut names);
        let mut rename = BTreeMap::new();
        for binder in names {
            let mut fresh = format!("{binder}_m{id}");
            while self.atoms.contains(&fresh) {
                fresh.push('x');
            }
            self.atoms.insert(fresh.clone());
            rename.insert(binder, fresh);
        }
        let ctx = Ctx {
            id,
            rename: &rename,
        };
        self.scopes.clear();
        self.charge(tpl_tokens(&arm.tpl), call)?;
        let mut out = Vec::new();
        self.transcribe(&arm.tpl, &binds, &mut Vec::new(), &ctx, &mut out)?;
        if exceeds_nesting(&out, self.request.limits.max_nesting) {
            return Err(MacroError::budget(
                "MX103",
                "nesting",
                "macro output exceeds the nesting budget",
                Some(call),
            ));
        }
        self.expand_nodes(out, depth + 1, Some(id))
    }

    /// Match a prefix greedily without backtracking; returns the nodes consumed.
    fn match_prefix(
        &mut self,
        pats: &[Pat],
        nodes: &[Node],
        binds: &mut BTreeMap<String, Bind>,
    ) -> Result<Option<usize>, MacroError> {
        self.enter()?;
        let result = self.match_prefix_inner(pats, nodes, binds);
        self.live -= 1;
        result
    }

    fn match_prefix_inner(
        &mut self,
        pats: &[Pat],
        nodes: &[Node],
        binds: &mut BTreeMap<String, Bind>,
    ) -> Result<Option<usize>, MacroError> {
        let mut pos = 0usize;
        for pat in pats {
            let here = nodes.get(pos).map(node_span).unwrap_or_default();
            self.tick(here)?;
            match pat {
                Pat::Tok { text, class } => match nodes.get(pos) {
                    Some(Node::Tok(t)) if t.text == *text && t.class == *class => pos += 1,
                    _ => return Ok(None),
                },
                Pat::Group { delim, inner } => match nodes.get(pos) {
                    Some(Node::Group(g)) if g.delim == *delim => {
                        match self.match_prefix(inner, &g.inner, binds)? {
                            Some(n) if n == g.inner.len() => pos += 1,
                            _ => return Ok(None),
                        }
                    }
                    _ => return Ok(None),
                },
                Pat::Frag { name, frag } => {
                    let Some(node) = nodes.get(pos) else {
                        return Ok(None);
                    };
                    let ok = match (frag, node) {
                        (Frag::Tt, _) => true,
                        (Frag::Ident, Node::Tok(t)) => {
                            t.class == Class::Atom && valid_identifier(&t.text)
                        }
                        (Frag::Int, Node::Tok(t)) => t.class == Class::Atom && is_int_atom(&t.text),
                        (Frag::Lit, Node::Tok(t)) => {
                            t.class == Class::Octets
                                || (t.class == Class::Atom && parse_scalar(&t.text).is_some())
                        }
                        (Frag::Ty, Node::Tok(t)) => {
                            t.class == Class::Atom
                                && t.text
                                    .starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                                && t.text.chars().all(|c| {
                                    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '<' | '>')
                                })
                        }
                        (Frag::Block, Node::Group(g)) => g.delim == Delim::Brace,
                        _ => false,
                    };
                    if !ok {
                        return Ok(None);
                    }
                    binds.insert(name.clone(), Bind::Leaf(node.clone()));
                    pos += 1;
                }
                Pat::Rep { inner, sep, plus } => {
                    let mut iterations: Vec<BTreeMap<String, Bind>> = Vec::new();
                    loop {
                        let mut p = pos;
                        if !iterations.is_empty()
                            && let Some((text, class)) = sep
                        {
                            match nodes.get(p) {
                                Some(Node::Tok(t)) if t.text == *text && t.class == *class => {
                                    p += 1
                                }
                                _ => break,
                            }
                        }
                        self.tick(here)?;
                        let mut local = BTreeMap::new();
                        match self.match_prefix(inner, &nodes[p..], &mut local)? {
                            Some(n) if n > 0 => {
                                // Only a real positive-length candidate counts against the cap.
                                if iterations.len() >= self.request.limits.max_repetitions {
                                    return Err(MacroError::budget(
                                        "MX107",
                                        "repetitions",
                                        "repetition match budget exceeded",
                                        Some(here),
                                    ));
                                }
                                iterations.push(local);
                                pos = p + n;
                            }
                            _ => break,
                        }
                    }
                    if *plus && iterations.is_empty() {
                        return Ok(None);
                    }
                    let mut names = Vec::new();
                    pat_names(inner, &mut names);
                    for name in names {
                        let seq = iterations
                            .iter()
                            .filter_map(|b| b.get(&name).cloned())
                            .collect();
                        binds.insert(name, Bind::Seq(seq));
                    }
                }
            }
        }
        Ok(Some(pos))
    }

    fn lookup<'b>(
        binds: &'b BTreeMap<String, Bind>,
        name: &str,
        idx: &[usize],
        span: Span,
    ) -> Result<&'b Bind, MacroError> {
        let mut current = binds
            .get(name)
            .ok_or_else(|| syntax("template variable has no binding", span))?;
        for i in idx {
            match current {
                Bind::Seq(items) => {
                    current = items
                        .get(*i)
                        .ok_or_else(|| syntax("repetition index outside binding", span))?;
                }
                Bind::Leaf(_) => break,
            }
        }
        Ok(current)
    }

    fn transcribe(
        &mut self,
        tpl: &[Tpl],
        binds: &BTreeMap<String, Bind>,
        idx: &mut Vec<usize>,
        ctx: &Ctx<'_>,
        out: &mut Vec<Node>,
    ) -> Result<(), MacroError> {
        self.enter()?;
        let result = self.transcribe_inner(tpl, binds, idx, ctx, out);
        self.live -= 1;
        result
    }

    fn template_origin(ctx: &Ctx<'_>, origin: Origin, kind: OriginKind) -> Origin {
        Origin {
            kind,
            span: origin.span,
            expansion: Some(ctx.id),
        }
    }

    fn transcribe_inner(
        &mut self,
        tpl: &[Tpl],
        binds: &BTreeMap<String, Bind>,
        idx: &mut Vec<usize>,
        ctx: &Ctx<'_>,
        out: &mut Vec<Node>,
    ) -> Result<(), MacroError> {
        let base = self.scopes.len();
        let fn_groups = fn_scopes(tpl);
        for (index, item) in tpl.iter().enumerate() {
            // A template-introduced `let` binder is in scope from its token to the
            // end of the enclosing template list.
            if let Tpl::Tok(t) = item
                && t.class == Class::Atom
                && t.text == "let"
                && let Some(Tpl::Tok(n)) = tpl.get(index + 1)
                && n.class == Class::Atom
                && ctx.rename.contains_key(&n.text)
            {
                self.scopes.push(n.text.clone());
            }
            match item {
                Tpl::Tok(t) => {
                    let renamed = if t.class == Class::Atom && self.scopes.contains(&t.text) {
                        ctx.rename.get(&t.text)
                    } else {
                        None
                    };
                    let text = match renamed {
                        Some(fresh) => fresh.clone(),
                        None => t.text.clone(),
                    };
                    self.charge_bytes(text.len(), t.origin.span)?;
                    out.push(Node::Tok(Tok {
                        text,
                        class: t.class,
                        origin: Self::template_origin(ctx, t.origin, OriginKind::Template),
                    }));
                }
                Tpl::Group {
                    delim,
                    open,
                    close,
                    inner,
                } => {
                    let mark = self.scopes.len();
                    if let Some(names) = fn_groups.get(&index) {
                        self.scopes.extend(names.iter().cloned());
                    }
                    let mut nodes = Vec::new();
                    self.transcribe(inner, binds, idx, ctx, &mut nodes)?;
                    self.scopes.truncate(mark);
                    out.push(Node::Group(Group {
                        delim: *delim,
                        open: Self::template_origin(ctx, *open, OriginKind::Template),
                        close: Self::template_origin(ctx, *close, OriginKind::Template),
                        inner: nodes,
                    }));
                }
                Tpl::Var { name, origin } => match Self::lookup(binds, name, idx, origin.span)? {
                    Bind::Leaf(node) => {
                        let size = node_count(node);
                        self.charge(size, origin.span)?;
                        self.charge_bytes(node_bytes(node), origin.span)?;
                        out.push(node.clone());
                    }
                    Bind::Seq(_) => {
                        return Err(syntax(
                            "repeated variable used outside its repetition",
                            origin.span,
                        ));
                    }
                },
                Tpl::Rep { inner, sep, plus } => {
                    let mut vars = Vec::new();
                    tpl_vars(inner, &mut vars);
                    let span = Span::default();
                    let mut length: Option<usize> = None;
                    for var in &vars {
                        if let Bind::Seq(items) = Self::lookup(binds, var, idx, span)? {
                            match length {
                                None => length = Some(items.len()),
                                Some(n) if n != items.len() => {
                                    return Err(syntax(
                                        "repeated variables have different lengths",
                                        span,
                                    ));
                                }
                                Some(_) => {}
                            }
                        }
                    }
                    let count =
                        length.ok_or_else(|| syntax("repetition has no driving variable", span))?;
                    if *plus && count == 0 {
                        return Err(syntax("one-or-more repetition has no elements", span));
                    }
                    if count > self.request.limits.max_repetitions {
                        return Err(MacroError::budget(
                            "MX107",
                            "repetitions",
                            format!(
                                "repetition of {count} exceeds budget {}",
                                self.request.limits.max_repetitions
                            ),
                            None,
                        ));
                    }
                    let per = tpl_tokens(inner).saturating_add(usize::from(sep.is_some()));
                    let precharge = count.saturating_mul(per);
                    self.charge(precharge, span)?;
                    for i in 0..count {
                        if i > 0
                            && let Some(sep) = sep
                        {
                            self.charge_bytes(sep.text.len(), span)?;
                            out.push(Node::Tok(Tok {
                                text: sep.text.clone(),
                                class: sep.class,
                                origin: Self::template_origin(
                                    ctx,
                                    sep.origin,
                                    OriginKind::Template,
                                ),
                            }));
                        }
                        idx.push(i);
                        let step = self.transcribe(inner, binds, idx, ctx, out);
                        idx.pop();
                        step?;
                    }
                }
                Tpl::Eval { args, origin } => {
                    let mut nodes = Vec::new();
                    self.transcribe(args, binds, idx, ctx, &mut nodes)?;
                    let generated = Self::template_origin(ctx, *origin, OriginKind::Generated);
                    self.eval_call(&nodes, generated, out)?;
                }
                Tpl::Include { name, origin } => {
                    let generated = Self::template_origin(ctx, *origin, OriginKind::Generated);
                    self.include(name, generated, out)?;
                }
                Tpl::Rand { args, origin } => {
                    let mut nodes = Vec::new();
                    self.transcribe(args, binds, idx, ctx, &mut nodes)?;
                    let generated = Self::template_origin(ctx, *origin, OriginKind::Generated);
                    self.rand(&nodes, generated, out)?;
                }
            }
        }
        self.scopes.truncate(base);
        Ok(())
    }

    fn eval_call(
        &mut self,
        nodes: &[Node],
        origin: Origin,
        out: &mut Vec<Node>,
    ) -> Result<(), MacroError> {
        let span = origin.span;
        let limits = &self.request.limits;
        if self.evals >= limits.max_evals {
            return Err(MacroError::budget(
                "MX111",
                "evals",
                "compile-time evaluation budget exceeded",
                Some(span),
            ));
        }
        self.evals += 1;
        let Some(program) = self.program.as_ref() else {
            return Err(MacroError::new(
                "MX006",
                "$eval requires a comptime block",
                Some(span),
            ));
        };
        let mut atoms = nodes.iter();
        let function = match atoms.next() {
            Some(Node::Tok(t)) if t.class == Class::Atom && valid_identifier(&t.text) => {
                t.text.clone()
            }
            _ => {
                return Err(MacroError::new(
                    "MX006",
                    "$eval requires a function name first",
                    Some(span),
                ));
            }
        };
        let mut args = Vec::new();
        for node in atoms {
            let value = match node {
                Node::Tok(t) if t.class == Class::Atom => parse_scalar(&t.text),
                _ => None,
            };
            args.push(value.ok_or_else(|| {
                MacroError::new(
                    "MX006",
                    "$eval arguments must be scalar literals",
                    Some(span),
                )
            })?);
        }
        let constant = ConstantLimits {
            max_analysis_steps: limits.eval_analysis_steps,
            execution: RunLimits {
                max_steps: limits.eval_steps,
                max_heap_bytes: limits.eval_heap_bytes,
                max_output_bytes: 0,
                ..RunLimits::default()
            },
        };
        let result = evaluate(program, &function, args, &constant).map_err(|d| {
            let note = format!("{}: {}", d.code, d.message);
            let at = if d.span == Span::default() {
                span
            } else {
                map_comptime_span(&self.comptime_map, d.span)
            };
            if matches!(
                d.code,
                "CE900" | "R100" | "R101" | "R102" | "R103" | "R104" | "R105"
            ) {
                MacroError::budget("MX113", "const-eval", note, Some(at))
            } else {
                MacroError::new("MX006", note, Some(at))
            }
        })?;
        self.charge(result.values.len(), span)?;
        for value in &result.values {
            let text = value_text(value).ok_or_else(|| {
                MacroError::new(
                    "MX006",
                    "$eval produced a non-finite or non-scalar value",
                    Some(span),
                )
            })?;
            out.push(Node::Tok(Tok {
                text,
                class: Class::Atom,
                origin,
            }));
        }
        Ok(())
    }

    fn include(
        &mut self,
        name: &str,
        origin: Origin,
        out: &mut Vec<Node>,
    ) -> Result<(), MacroError> {
        let span = origin.span;
        let request = self.request;
        let input = request
            .inputs
            .iter()
            .find(|i| i.name == name)
            .ok_or_else(|| {
                MacroError::new(
                    "MX203",
                    format!("input {name} was not declared"),
                    Some(span),
                )
            })?;
        self.used.insert(input.name.clone());
        match input.kind {
            InputKind::Octets => {
                let size = input.bytes.len().saturating_mul(4).saturating_add(3);
                if size > request.limits.max_output_bytes {
                    return Err(MacroError::budget(
                        "MX110",
                        "output-bytes",
                        format!("input {name} cannot fit the output byte budget"),
                        Some(span),
                    ));
                }
                self.charge(1, span)?;
                self.charge_bytes(size, span)?;
                let mut text = String::with_capacity(size);
                text.push_str("b\"");
                for byte in &input.bytes {
                    text.push_str(&format!("\\x{byte:02x}"));
                }
                text.push('"');
                out.push(Node::Tok(Tok {
                    text,
                    class: Class::Octets,
                    origin,
                }));
            }
            InputKind::Tokens => {
                self.charge_bytes(input.bytes.len(), span)?;
                let text = std::str::from_utf8(&input.bytes).map_err(|_| {
                    MacroError::new("MX204", format!("input {name} is not UTF-8"), Some(span))
                })?;
                let tokens = lex_checked(text, &request.limits.frontend)?;
                for token in &tokens {
                    if let TokenKind::Atom(atom) = &token.kind
                        && (atom.starts_with('$')
                            || (atom.len() > 1 && atom.ends_with('!'))
                            || atom == "macro"
                            || atom == "comptime")
                    {
                        return Err(MacroError::new(
                            "MX204",
                            format!(
                                "declared input {name} may not contain macro syntax ({atom:?})"
                            ),
                            Some(span),
                        ));
                    }
                }
                self.charge(tokens.len(), span)?;
                let mut nodes = build_nodes(text, &tokens, request.limits.max_nesting)?;
                set_origin(&mut nodes, origin);
                out.extend(nodes);
            }
        }
        Ok(())
    }

    fn rand(
        &mut self,
        nodes: &[Node],
        origin: Origin,
        out: &mut Vec<Node>,
    ) -> Result<(), MacroError> {
        let span = origin.span;
        let Some(mut state) = self.rand_state else {
            return Err(MacroError::new(
                "MX007",
                "randomness is denied: no seed was granted",
                Some(span),
            ));
        };
        let bound = |node: Option<&Node>| match node {
            Some(Node::Tok(t)) if t.class == Class::Atom => match parse_scalar(&t.text) {
                Some(Value::I64(v)) => Some(v),
                _ => None,
            },
            _ => None,
        };
        let (Some(lo), Some(hi), 2) = (bound(nodes.first()), bound(nodes.get(1)), nodes.len())
        else {
            return Err(MacroError::new(
                "MX007",
                "$rand takes two i64 literal bounds",
                Some(span),
            ));
        };
        if lo > hi {
            return Err(MacroError::new(
                "MX007",
                "$rand lower bound exceeds upper bound",
                Some(span),
            ));
        }
        let value = draw_range(&mut state, &mut self.rand_draws, lo, hi).ok_or_else(|| {
            MacroError::new("MX007", "range reduction did not converge", Some(span))
        })?;
        self.rand_state = Some(state);
        self.charge(1, span)?;
        out.push(Node::Tok(Tok {
            text: value.to_string(),
            class: Class::Atom,
            origin,
        }));
        Ok(())
    }
}
