//! Canonical, length-bounded encodings for requests, expansions and errors; the
//! provenance check applied to every expansion that crosses a trust boundary;
//! and the verified, immutable on-disk expansion cache.
use super::expand::{
    BUDGETS, CODES, DeclaredInput, Execution, ExpandRequest, Expansion, ExpansionRecord,
    GENERATOR_VERSION, InputKind, InputRecord, MacroError, MacroLimits, MacroRecord, Manifest,
    MapEntry, Origin, OriginKind, SandboxObservation, UntrustedExpansion, check_residual,
    lex_checked,
};
use crate::{check::LanguageProfile, digest::sha256_hex, source::Span};
#[cfg(unix)]
use std::{
    io::{Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

const NONE32: u32 = u32::MAX;

pub(crate) struct Writer(pub Vec<u8>);

impl Writer {
    pub fn new(magic: &[u8; 8]) -> Self {
        Self(magic.to_vec())
    }
    pub fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    pub fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    pub fn bytes(&mut self, v: &[u8]) {
        self.u64(v.len() as u64);
        self.0.extend_from_slice(v);
    }
    pub fn str(&mut self, v: &str) {
        self.bytes(v.as_bytes());
    }
    pub fn opt_u64(&mut self, v: Option<u64>) {
        match v {
            Some(v) => {
                self.u8(1);
                self.u64(v);
            }
            None => self.u8(0),
        }
    }
    pub fn span(&mut self, s: Span) {
        self.u64(s.start as u64);
        self.u64(s.end as u64);
    }
}

pub(crate) struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    code: &'static str,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8], magic: &[u8; 8], code: &'static str) -> Result<Self, MacroError> {
        if data.len() < 8 || &data[..8] != magic {
            return Err(MacroError::new(
                code,
                "wrong magic or truncated header",
                None,
            ));
        }
        Ok(Self { data, pos: 8, code })
    }
    fn fail(&self, what: &str) -> MacroError {
        MacroError::new(self.code, format!("malformed data: {what}"), None)
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], MacroError> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|end| *end <= self.data.len())
            .ok_or_else(|| self.fail("truncated"))?;
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }
    pub fn u8(&mut self) -> Result<u8, MacroError> {
        Ok(self.take(1)?[0])
    }
    pub fn u32(&mut self) -> Result<u32, MacroError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub fn u64(&mut self) -> Result<u64, MacroError> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(u64::from_le_bytes(a))
    }
    pub fn usize(&mut self) -> Result<usize, MacroError> {
        usize::try_from(self.u64()?).map_err(|_| self.fail("size overflow"))
    }
    pub fn bytes(&mut self) -> Result<&'a [u8], MacroError> {
        let n = self.usize()?;
        self.take(n)
    }
    pub fn str(&mut self) -> Result<String, MacroError> {
        String::from_utf8(self.bytes()?.to_vec()).map_err(|_| self.fail("invalid UTF-8"))
    }
    pub fn opt_u64(&mut self) -> Result<Option<u64>, MacroError> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.u64()?)),
            _ => Err(self.fail("bad option tag")),
        }
    }
    pub fn span(&mut self) -> Result<Span, MacroError> {
        Ok(Span::new(self.usize()?, self.usize()?))
    }
    /// An element count that the remaining bytes can actually contain, so a
    /// hostile count never drives allocation.
    pub fn count(&mut self, min_element: usize) -> Result<usize, MacroError> {
        let n = self.u32()? as usize;
        let remaining = self.data.len() - self.pos;
        if n.checked_mul(min_element.max(1))
            .is_none_or(|need| need > remaining)
        {
            return Err(self.fail("element count exceeds remaining bytes"));
        }
        Ok(n)
    }
    pub fn finish(&self) -> Result<(), MacroError> {
        if self.pos == self.data.len() {
            Ok(())
        } else {
            Err(self.fail("trailing bytes"))
        }
    }
}

const PROFILES: [LanguageProfile; 9] = [
    LanguageProfile::Legacy,
    LanguageProfile::RowEffectsExperiment0,
    LanguageProfile::AnnotatedGenericsExperiment0,
    LanguageProfile::DataTypesExperiment0,
    LanguageProfile::TextBytesExperiment0,
    LanguageProfile::ActiveVariantsExperiment0,
    LanguageProfile::TextVariantsExperiment0,
    LanguageProfile::TextViewsExperiment0,
    LanguageProfile::TextViewsVariantsExperiment0,
];

fn write_limits(w: &mut Writer, l: &MacroLimits) {
    for v in [
        l.frontend.max_source_bytes,
        l.frontend.max_tokens,
        l.frontend.max_depth,
        l.frontend.max_steps,
        l.frontend.max_functions,
        l.frontend.max_locals,
        l.frontend.max_stack_items,
        l.max_nesting,
        l.max_macros,
        l.max_expansion_depth,
        l.max_expansions,
        l.max_match_steps,
        l.max_repetitions,
        l.max_generated_tokens,
        l.max_output_tokens,
        l.max_output_bytes,
        l.max_evals,
        l.eval_analysis_steps,
        l.eval_steps,
        l.eval_heap_bytes,
        l.max_generated_bytes,
    ] {
        w.u64(v as u64);
    }
}

fn read_limits(r: &mut Reader<'_>) -> Result<MacroLimits, MacroError> {
    let mut v = [0usize; 21];
    for slot in &mut v {
        *slot = r.usize()?;
    }
    Ok(MacroLimits {
        frontend: crate::source::Limits {
            max_source_bytes: v[0],
            max_tokens: v[1],
            max_depth: v[2],
            max_steps: v[3],
            max_functions: v[4],
            max_locals: v[5],
            max_stack_items: v[6],
        },
        max_nesting: v[7],
        max_macros: v[8],
        max_expansion_depth: v[9],
        max_expansions: v[10],
        max_match_steps: v[11],
        max_repetitions: v[12],
        max_generated_tokens: v[13],
        max_output_tokens: v[14],
        max_output_bytes: v[15],
        max_evals: v[16],
        eval_analysis_steps: v[17],
        eval_steps: v[18],
        eval_heap_bytes: v[19],
        max_generated_bytes: v[20],
    })
}

const REQUEST_MAGIC: &[u8; 8] = b"KMXREQ\x01\0";
const EXPANSION_MAGIC: &[u8; 8] = b"KMXEXP\x01\0";
const MAP_MAGIC: &[u8; 8] = b"KMXMAP\x01\0";
const ERROR_MAGIC: &[u8; 8] = b"KMXERR\x01\0";
#[cfg(unix)]
const CACHE_MAGIC: &[u8; 8] = b"KMXCCH\x01\0";

/// Canonical request bytes: the exact input of the expander and the cache key.
pub fn encode_request(request: &ExpandRequest) -> Result<Vec<u8>, MacroError> {
    let size = request.canonical_request_bytes()?;
    let mut bytes = Vec::with_capacity(size);
    bytes.extend_from_slice(REQUEST_MAGIC);
    let mut w = Writer(bytes);
    w.str(GENERATOR_VERSION);
    w.str(&request.source_id);
    w.str(&request.source);
    w.str(&request.compiler_sha256);
    w.str(request.profile.name());
    write_limits(&mut w, &request.limits);
    w.u32(request.inputs.len() as u32);
    for input in &request.inputs {
        w.str(&input.name);
        w.u8(match input.kind {
            InputKind::Tokens => 0,
            InputKind::Octets => 1,
        });
        w.str(&input.sha256);
        w.bytes(&input.bytes);
    }
    w.opt_u64(request.seed);
    Ok(w.0)
}

pub fn request_digest(request: &ExpandRequest) -> Result<String, MacroError> {
    Ok(sha256_hex(&encode_request(request)?))
}

pub fn decode_request(data: &[u8]) -> Result<ExpandRequest, MacroError> {
    if data.len() > super::expand::MAX_REQUEST_BYTES {
        return Err(MacroError::budget(
            "MX101",
            "request-bytes",
            "request frame exceeds 64 MiB",
            None,
        ));
    }
    let mut r = Reader::new(data, REQUEST_MAGIC, "MX620")?;
    if r.str()? != GENERATOR_VERSION {
        return Err(MacroError::new(
            "MX620",
            "request names another generator version",
            None,
        ));
    }
    let source_id = r.str()?;
    let source = r.str()?;
    let compiler_sha256 = r.str()?;
    let profile_name = r.str()?;
    let profile = PROFILES
        .iter()
        .copied()
        .find(|p| p.name() == profile_name)
        .ok_or_else(|| MacroError::new("MX620", "unknown language profile", None))?;
    let limits = read_limits(&mut r)?;
    let count = r.count(17)?;
    let mut inputs = Vec::with_capacity(count);
    for _ in 0..count {
        let name = r.str()?;
        let kind = match r.u8()? {
            0 => InputKind::Tokens,
            1 => InputKind::Octets,
            _ => return Err(MacroError::new("MX620", "unknown input kind", None)),
        };
        let sha256 = r.str()?;
        let bytes = r.bytes()?.to_vec();
        inputs.push(DeclaredInput {
            name,
            kind,
            sha256,
            bytes,
        });
    }
    let seed = r.opt_u64()?;
    r.finish()?;
    Ok(ExpandRequest {
        source_id,
        source,
        compiler_sha256,
        profile,
        limits,
        inputs,
        seed,
    })
}

/// Canonical span-map bytes: what a source witness binds beside the original
/// and expanded source bytes.
pub fn span_map_bytes(map: &[MapEntry]) -> Vec<u8> {
    let mut w = Writer::new(MAP_MAGIC);
    w.u64(map.len() as u64);
    for entry in map {
        w.span(entry.out);
        write_origin(&mut w, entry.origin);
    }
    w.0
}

fn write_origin(w: &mut Writer, o: Origin) {
    w.u8(match o.kind {
        OriginKind::Source => 0,
        OriginKind::Template => 1,
        OriginKind::Generated => 2,
    });
    w.span(o.span);
    w.u32(o.expansion.unwrap_or(NONE32));
}

fn read_origin(r: &mut Reader<'_>) -> Result<Origin, MacroError> {
    let kind = match r.u8()? {
        0 => OriginKind::Source,
        1 => OriginKind::Template,
        2 => OriginKind::Generated,
        _ => return Err(MacroError::new("MX620", "unknown origin kind", None)),
    };
    let span = r.span()?;
    let expansion = match r.u32()? {
        NONE32 => None,
        id => Some(id),
    };
    Ok(Origin {
        kind,
        span,
        expansion,
    })
}

pub(crate) fn write_pairs(w: &mut Writer, pairs: &[(String, u64)]) {
    w.u32(pairs.len() as u32);
    for (name, value) in pairs {
        w.str(name);
        w.u64(*value);
    }
}

pub(crate) fn read_pairs(r: &mut Reader<'_>) -> Result<Vec<(String, u64)>, MacroError> {
    let n = r.count(16)?;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        out.push((r.str()?, r.u64()?));
    }
    Ok(out)
}

pub fn encode_expansion(e: &Expansion) -> Vec<u8> {
    encode_untrusted(&e.to_untrusted())
}

/// Cache-file bytes for any data, trusted or not. Exposed (hidden) so regression
/// tests can show that a self-consistent file proves nothing about its contents.
#[cfg(unix)]
#[doc(hidden)]
pub fn encode_cache_entry(
    request: &ExpandRequest,
    entry: &UntrustedExpansion,
) -> Result<Vec<u8>, MacroError> {
    let key = request_digest(request)?;
    let body = encode_untrusted(entry);
    let mut bound = key.as_bytes().to_vec();
    bound.extend_from_slice(&body);
    let mut w = Writer::new(CACHE_MAGIC);
    w.str(&key);
    w.bytes(&body);
    w.bytes(sha256_hex(&bound).as_bytes());
    Ok(w.0)
}

pub fn encode_untrusted(e: &UntrustedExpansion) -> Vec<u8> {
    let mut w = Writer::new(EXPANSION_MAGIC);
    w.str(&e.expanded);
    w.u32(e.map.len() as u32);
    for entry in &e.map {
        w.span(entry.out);
        write_origin(&mut w, entry.origin);
    }
    w.u32(e.expansions.len() as u32);
    for r in &e.expansions {
        w.u32(r.id);
        w.str(&r.macro_name);
        w.span(r.call);
        w.span(r.definition);
        w.u32(r.parent.unwrap_or(NONE32));
        w.u32(r.depth);
    }
    let m = &e.manifest;
    for s in [
        &m.generator,
        &m.compiler_sha256,
        &m.profile,
        &m.source_id,
        &m.source_sha256,
        &m.expanded_sha256,
        &m.map_sha256,
        &m.request_sha256,
    ] {
        w.str(s);
    }
    w.u32(m.inputs.len() as u32);
    for i in &m.inputs {
        w.str(&i.name);
        w.u8(match i.kind {
            InputKind::Tokens => 0,
            InputKind::Octets => 1,
        });
        w.str(&i.sha256);
        w.u8(u8::from(i.used));
    }
    w.opt_u64(m.seed);
    w.u32(m.macros.len() as u32);
    for item in &m.macros {
        w.str(&item.name);
        w.span(item.span);
        w.u32(item.arms);
    }
    w.u32(m.expansions);
    w.u32(m.evals);
    w.u64(m.rand_draws);
    match &m.execution {
        Execution::InProcess => w.u8(0),
        Execution::Sandbox(s) => {
            w.u8(1);
            w.str(&s.bwrap_sha256);
            w.str(&s.worker_sha256);
            w.u32(s.worker_dependencies.len() as u32);
            for (path, digest) in &s.worker_dependencies {
                w.str(path);
                w.str(digest);
            }
            w.u32(s.namespaces.len() as u32);
            for (name, host, sandbox) in &s.namespaces {
                w.str(name);
                w.u64(*host);
                w.u64(*sandbox);
            }
            write_pairs(&mut w, &s.limits);
            write_pairs(&mut w, &s.worker_reported);
            w.u64(s.cpu_ms_used);
            w.u64(s.wall_ms_used);
        }
    }
    w.u8(u8::from(m.from_cache));
    w.0
}

pub fn decode_expansion(data: &[u8], code: &'static str) -> Result<UntrustedExpansion, MacroError> {
    let mut r = Reader::new(data, EXPANSION_MAGIC, code)?;
    let expanded = r.str()?;
    let n = r.count(37)?;
    let mut map = Vec::with_capacity(n);
    for _ in 0..n {
        let out = r.span()?;
        let origin = read_origin(&mut r)?;
        map.push(MapEntry { out, origin });
    }
    let n = r.count(44)?;
    let mut expansions = Vec::with_capacity(n);
    for _ in 0..n {
        let id = r.u32()?;
        let macro_name = r.str()?;
        let call = r.span()?;
        let definition = r.span()?;
        let parent = match r.u32()? {
            NONE32 => None,
            p => Some(p),
        };
        let depth = r.u32()?;
        expansions.push(ExpansionRecord {
            id,
            macro_name,
            call,
            definition,
            parent,
            depth,
        });
    }
    let generator = r.str()?;
    let compiler_sha256 = r.str()?;
    let profile = r.str()?;
    let source_id = r.str()?;
    let source_sha256 = r.str()?;
    let expanded_sha256 = r.str()?;
    let map_sha256 = r.str()?;
    let request_sha256 = r.str()?;
    let n = r.count(8)?;
    let mut inputs = Vec::with_capacity(n);
    for _ in 0..n {
        let name = r.str()?;
        let kind = match r.u8()? {
            0 => InputKind::Tokens,
            1 => InputKind::Octets,
            _ => return Err(MacroError::new(code, "unknown input kind", None)),
        };
        let sha256 = r.str()?;
        let used = r.u8()? == 1;
        inputs.push(InputRecord {
            name,
            kind,
            sha256,
            used,
        });
    }
    let seed = r.opt_u64()?;
    let n = r.count(20)?;
    let mut macros = Vec::with_capacity(n);
    for _ in 0..n {
        macros.push(MacroRecord {
            name: r.str()?,
            span: r.span()?,
            arms: r.u32()?,
        });
    }
    let manifest_expansions = r.u32()?;
    let evals = r.u32()?;
    let rand_draws = r.u64()?;
    let execution = match r.u8()? {
        0 => Execution::InProcess,
        1 => {
            let bwrap_sha256 = r.str()?;
            let worker_sha256 = r.str()?;
            let n = r.count(16)?;
            let mut worker_dependencies = Vec::with_capacity(n);
            for _ in 0..n {
                worker_dependencies.push((r.str()?, r.str()?));
            }
            let n = r.count(24)?;
            let mut namespaces = Vec::with_capacity(n);
            for _ in 0..n {
                namespaces.push((r.str()?, r.u64()?, r.u64()?));
            }
            let limits = read_pairs(&mut r)?;
            let worker_reported = read_pairs(&mut r)?;
            Execution::Sandbox(SandboxObservation {
                bwrap_sha256,
                worker_sha256,
                worker_dependencies,
                namespaces,
                limits,
                worker_reported,
                cpu_ms_used: r.u64()?,
                wall_ms_used: r.u64()?,
            })
        }
        _ => return Err(MacroError::new(code, "unknown execution tag", None)),
    };
    let from_cache = r.u8()? == 1;
    r.finish()?;
    Ok(UntrustedExpansion {
        expanded,
        map,
        expansions,
        manifest: Manifest {
            generator,
            compiler_sha256,
            profile,
            source_id,
            source_sha256,
            expanded_sha256,
            map_sha256,
            request_sha256,
            inputs,
            seed,
            macros,
            expansions: manifest_expansions,
            evals,
            rand_draws,
            execution,
            from_cache,
        },
    })
}

pub(crate) fn encode_error(e: &MacroError) -> Vec<u8> {
    let mut w = Writer::new(ERROR_MAGIC);
    w.str(e.code);
    w.str(&e.message);
    match e.span {
        Some(s) => {
            w.u8(1);
            w.span(s);
        }
        None => w.u8(0),
    }
    match e.budget {
        Some(b) => {
            w.u8(1);
            w.str(b);
        }
        None => w.u8(0),
    }
    w.0
}

pub(crate) fn decode_error(data: &[u8]) -> Result<MacroError, MacroError> {
    let mut r = Reader::new(data, ERROR_MAGIC, "MX620")?;
    let code = r.str()?;
    let message = r.str()?;
    let span = match r.u8()? {
        0 => None,
        1 => Some(r.span()?),
        _ => return Err(MacroError::new("MX620", "bad error span tag", None)),
    };
    let budget = match r.u8()? {
        0 => None,
        1 => Some(r.str()?),
        _ => return Err(MacroError::new("MX620", "bad error budget tag", None)),
    };
    r.finish()?;
    // A worker may only name codes this build knows; anything else is a protocol fault.
    let code = CODES.iter().copied().find(|c| *c == code).ok_or_else(|| {
        MacroError::new(
            "MX620",
            format!("worker reported unknown code {code:?}"),
            None,
        )
    })?;
    let budget = match budget {
        None => None,
        Some(name) => Some(
            BUDGETS
                .iter()
                .copied()
                .find(|b| *b == name)
                .ok_or_else(|| MacroError::new("MX620", "worker reported unknown budget", None))?,
        ),
    };
    Ok(MacroError {
        code,
        message,
        span,
        budget,
    })
}

/// Provenance boundary: independently re-derive every checkable claim of an
/// expansion produced by an untrusted worker or read from the cache. A forged
/// map, digest, expansion record, input record or residual macro syntax fails.
pub fn validate_expansion(
    request: &ExpandRequest,
    exp: &UntrustedExpansion,
) -> Result<(), MacroError> {
    let bad = |what: &str| {
        MacroError::new(
            "MX622",
            format!("expansion provenance check failed: {what}"),
            None,
        )
    };
    request.validate()?;
    let limits = &request.limits;
    let m = &exp.manifest;
    if m.generator != GENERATOR_VERSION {
        return Err(bad("generator version"));
    }
    if m.request_sha256 != request_digest(request)? {
        return Err(bad("request digest"));
    }
    if m.source_sha256 != sha256_hex(request.source.as_bytes())
        || m.source_id != request.source_id
        || m.compiler_sha256 != request.compiler_sha256
        || m.profile != request.profile.name()
        || m.seed != request.seed
    {
        return Err(bad("request identity fields"));
    }
    if m.expanded_sha256 != sha256_hex(exp.expanded.as_bytes())
        || m.map_sha256 != sha256_hex(&span_map_bytes(&exp.map))
    {
        return Err(bad("output digests"));
    }
    if exp.expanded.len() > limits.max_output_bytes {
        return Err(bad("output exceeds byte budget"));
    }
    if m.inputs.len() != request.inputs.len()
        || m.inputs
            .iter()
            .zip(&request.inputs)
            .any(|(r, i)| r.name != i.name || r.kind != i.kind || r.sha256 != i.sha256)
    {
        return Err(bad("input records differ from the declared grants"));
    }
    if m.seed.is_none() && m.rand_draws != 0 {
        return Err(bad("random draws without a granted seed"));
    }
    if m.evals as usize > limits.max_evals {
        return Err(bad("eval count exceeds budget"));
    }
    if m.expansions as usize != exp.expansions.len() || exp.expansions.len() > limits.max_expansions
    {
        return Err(bad("expansion count"));
    }
    if m.macros.len() > limits.max_macros {
        return Err(bad("macro count"));
    }
    let source_len = request.source.len();
    let inside = |s: Span| s.start <= s.end && s.end <= source_len;
    for item in &m.macros {
        if !inside(item.span) || item.arms == 0 {
            return Err(bad("macro record span"));
        }
    }
    for (index, record) in exp.expansions.iter().enumerate() {
        if record.id as usize != index || !inside(record.call) || !inside(record.definition) {
            return Err(bad("expansion record identity or span"));
        }
        let expected_depth = match record.parent {
            None => 1,
            Some(p) => match exp.expansions.get(p as usize) {
                Some(parent) if (p as usize) < index => parent.depth + 1,
                _ => return Err(bad("expansion parent")),
            },
        };
        if record.depth != expected_depth || record.depth as usize > limits.max_expansion_depth {
            return Err(bad("expansion depth"));
        }
        if !m
            .macros
            .iter()
            .any(|d| d.name == record.macro_name && d.span == record.definition)
        {
            return Err(bad("expansion names an undeclared macro"));
        }
    }
    let tokens = lex_checked(&exp.expanded, &limits.frontend)?;
    if tokens.len() != exp.map.len() || tokens.len() > limits.max_output_tokens {
        return Err(bad("span map does not tile the expanded tokens"));
    }
    for (token, entry) in tokens.iter().zip(&exp.map) {
        if token.span != entry.out {
            return Err(bad("span map entry differs from token span"));
        }
        let origin = entry.origin;
        if !inside(origin.span) {
            return Err(bad("origin span outside source"));
        }
        let out_text = &exp.expanded[entry.out.start..entry.out.end];
        let source_text = request.source.get(origin.span.start..origin.span.end);
        match origin.kind {
            OriginKind::Source => {
                if origin.expansion.is_some() || source_text != Some(out_text) {
                    return Err(bad("source-origin token is not verbatim source"));
                }
            }
            OriginKind::Template | OriginKind::Generated => {
                let record = origin
                    .expansion
                    .and_then(|id| exp.expansions.get(id as usize))
                    .ok_or_else(|| bad("macro-made token without an expansion"))?;
                if origin.span.start < record.definition.start
                    || origin.span.end > record.definition.end
                {
                    return Err(bad(
                        "macro-made token originates outside its macro definition",
                    ));
                }
                if origin.kind == OriginKind::Template {
                    let ok = source_text.is_some_and(|s| {
                        out_text == s
                            || (out_text.starts_with(s) && out_text[s.len()..].starts_with("_m"))
                    });
                    if !ok {
                        return Err(bad("template token text differs from its template"));
                    }
                }
            }
        }
    }
    check_residual(&exp.expanded, limits)?;
    Ok(())
}

/// Content-addressed store of expansion *candidates*. Entries are published by
/// hard link (never overwritten) and bound to the exact request digest. The cache
/// directory is opened once and every operation is `openat`/`linkat`/`unlinkat`
/// relative to that descriptor, so renaming the original path or replacing it
/// with a symlink cannot redirect reads, publication or eviction. Opening
/// requires a real directory owned by the caller that is not group/other-writable.
/// Ancestors of the given path are resolved normally at open time; only the final
/// component is `O_NOFOLLOW`. Nothing read back is trusted: see
/// [`ExpansionCache::get_or_expand`].
#[cfg(unix)]
pub struct ExpansionCache {
    dir: std::os::fd::OwnedFd,
    max_entry_bytes: usize,
}

#[cfg(unix)]
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[cfg(unix)]
fn entry_name(key: &str) -> std::ffi::CString {
    // Keys are lowercase hex digests: never a NUL or a separator.
    std::ffi::CString::new(format!("{key}.kmx")).unwrap_or_default()
}

#[cfg(unix)]
impl ExpansionCache {
    pub fn open(dir: &Path) -> Result<Self, MacroError> {
        use std::os::{
            fd::{AsRawFd, FromRawFd},
            unix::ffi::OsStrExt,
        };
        let fail = |what: &str| {
            MacroError::new(
                "MX302",
                format!(
                    "cache directory {what}: {}",
                    std::io::Error::last_os_error()
                ),
                None,
            )
        };
        let path = std::ffi::CString::new(dir.as_os_str().as_bytes())
            .map_err(|_| MacroError::new("MX302", "cache path contains NUL", None))?;
        // SAFETY: valid NUL-terminated path; the descriptor is owned by `OwnedFd` below.
        let fd = unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(fail("cannot be opened as a real directory"));
        }
        // SAFETY: just opened above.
        let dir = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
        // SAFETY: zeroed `stat` is a valid out-parameter.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: `dir` is an open descriptor.
        if unsafe { libc::fstat(dir.as_raw_fd(), &mut st) } != 0 {
            return Err(fail("cannot be inspected"));
        }
        // SAFETY: geteuid has no preconditions.
        if st.st_uid != unsafe { libc::geteuid() } || st.st_mode & 0o022 != 0 {
            return Err(MacroError::new(
                "MX302",
                "cache directory must be owned by the caller and not group/other-writable",
                None,
            ));
        }
        Ok(Self {
            dir,
            max_entry_bytes: 64 * 1024 * 1024,
        })
    }

    fn read_entry(&self, key: &str) -> Result<Option<Vec<u8>>, MacroError> {
        use std::os::fd::{AsRawFd, FromRawFd};
        let name = entry_name(key);
        // SAFETY: `dir` is an open directory descriptor; `name` is NUL-terminated.
        let fd = unsafe {
            libc::openat(
                self.dir.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            let e = std::io::Error::last_os_error();
            return if e.kind() == std::io::ErrorKind::NotFound {
                Ok(None)
            } else {
                Err(MacroError::new(
                    "MX301",
                    format!("cache entry unreadable: {e}"),
                    None,
                ))
            };
        }
        // SAFETY: just opened above.
        let file = unsafe { std::fs::File::from_raw_fd(fd) };
        let meta = file
            .metadata()
            .map_err(|e| MacroError::new("MX302", format!("cache entry metadata: {e}"), None))?;
        if !meta.is_file() || meta.len() > self.max_entry_bytes as u64 {
            return Err(MacroError::new(
                "MX301",
                "cache entry is not a bounded regular file",
                None,
            ));
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        file.take(self.max_entry_bytes as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| MacroError::new("MX302", format!("cache read: {e}"), None))?;
        Ok(Some(bytes))
    }

    /// `Ok(None)` is a miss. A present entry that fails any structural check is
    /// `MX301` and is never served; it stays on disk for inspection until `evict`.
    /// A returned entry is an [`UntrustedExpansion`]: the file's digests are
    /// public, so anyone able to write the directory can mint a self-consistent
    /// entry. Its recorded execution is a historical claim and is downgraded to
    /// `InProcess` (no observed isolation) on load; only a fresh host run mints
    /// `observed-bwrap`.
    pub fn get(&self, request: &ExpandRequest) -> Result<Option<UntrustedExpansion>, MacroError> {
        let key = request_digest(request)?;
        let Some(bytes) = self.read_entry(&key)? else {
            return Ok(None);
        };
        let stale = |what: &str| {
            MacroError::new("MX301", format!("cache entry {key} rejected: {what}"), None)
        };
        let mut r = Reader::new(&bytes, CACHE_MAGIC, "MX301")?;
        let stored_key = r.str()?;
        let body = r.bytes()?;
        let footer = r.bytes()?;
        r.finish()?;
        if stored_key != key {
            return Err(stale("entry is bound to another request"));
        }
        let mut bound = key.as_bytes().to_vec();
        bound.extend_from_slice(body);
        if sha256_hex(&bound).as_bytes() != footer {
            return Err(stale("integrity digest mismatch"));
        }
        let mut entry = decode_expansion(body, "MX301")?;
        validate_expansion(request, &entry).map_err(|e| stale(&e.message))?;
        entry.manifest.execution = Execution::InProcess;
        entry.manifest.from_cache = true;
        Ok(Some(entry))
    }

    /// Publish a trusted expansion. Returns whether this call created the
    /// entry; an existing structurally valid entry is kept unchanged.
    pub fn put(&self, request: &ExpandRequest, expansion: &Expansion) -> Result<bool, MacroError> {
        expansion.verify_request(request)?;
        let key = request_digest(request)?;
        let mut stored = expansion.to_untrusted();
        stored.manifest.from_cache = false;
        let entry = encode_cache_entry(request, &stored)?;
        let w = Writer(entry);
        use std::os::fd::{AsRawFd, FromRawFd};
        let dirfd = self.dir.as_raw_fd();
        let temp = std::ffi::CString::new(format!(
            ".tmp-{}-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed),
            &key[..16]
        ))
        .unwrap_or_default();
        let final_name = entry_name(&key);
        let io = |e: std::io::Error| MacroError::new("MX302", format!("cache publish: {e}"), None);
        let written = (|| -> std::io::Result<()> {
            // SAFETY: descriptor-relative exclusive create; the new descriptor is owned by `File`.
            let fd = unsafe {
                libc::openat(
                    dirfd,
                    temp.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600 as libc::c_uint,
                )
            };
            if fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: just opened above.
            let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
            file.write_all(&w.0)?;
            file.sync_all()
        })();
        let linked = match written {
            // SAFETY: both names are relative to the same pinned directory descriptor.
            Ok(()) => {
                if unsafe { libc::linkat(dirfd, temp.as_ptr(), dirfd, final_name.as_ptr(), 0) } == 0
                {
                    Ok(())
                } else {
                    Err(std::io::Error::last_os_error())
                }
            }
            Err(e) => Err(e),
        };
        // SAFETY: removes only the temporary name inside the pinned directory.
        unsafe { libc::unlinkat(dirfd, temp.as_ptr(), 0) };
        match linked {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => match self.get(request) {
                Ok(Some(_)) => Ok(false),
                _ => Err(MacroError::new(
                    "MX303",
                    format!("existing cache entry {key} is invalid; evict it explicitly"),
                    None,
                )),
            },
            Err(e) => Err(io(e)),
        }
    }

    pub fn evict(&self, request: &ExpandRequest) -> Result<bool, MacroError> {
        use std::os::fd::AsRawFd;
        let name = entry_name(&request_digest(request)?);
        // SAFETY: `dir` is an open directory descriptor; `name` is NUL-terminated.
        if unsafe { libc::unlinkat(self.dir.as_raw_fd(), name.as_ptr(), 0) } == 0 {
            return Ok(true);
        }
        let e = std::io::Error::last_os_error();
        if e.kind() == std::io::ErrorKind::NotFound {
            Ok(false)
        } else {
            Err(MacroError::new("MX302", format!("cache evict: {e}"), None))
        }
    }

    /// Verified service: a hit is only a *candidate*. It is accepted if and only if
    /// `producer` (the caller's trusted, possibly isolated, expander) rederives the
    /// exact same expansion, so a forged or stale entry never becomes a trusted
    /// result and the cache cannot launder an execution claim. The returned value
    /// is the fresh producer result; a miss runs the producer and publishes only a
    /// successful result. A failed producer publishes nothing and leaves committed
    /// entries untouched.
    pub fn get_or_expand(
        &self,
        request: &ExpandRequest,
        producer: impl FnOnce(&ExpandRequest) -> Result<Expansion, MacroError>,
    ) -> Result<Expansion, MacroError> {
        match self.get(request)? {
            Some(candidate) => {
                let fresh = producer(request)?;
                if !fresh.derives_same_as(&candidate) {
                    return Err(MacroError::new(
                        "MX301",
                        "cache entry differs from the independent rederivation; it was not used",
                        None,
                    ));
                }
                Ok(fresh.marked_cache_verified())
            }
            None => {
                let expansion = producer(request)?;
                self.put(request, &expansion)?;
                Ok(expansion)
            }
        }
    }
}
