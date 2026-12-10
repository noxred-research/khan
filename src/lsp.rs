//! Experimental, synchronous, memory-only LSP 3.17 profile. No execution or I/O authority.
use crate::{
    Limits, Span,
    check::LanguageProfile,
    diagnostics::{self, DiagnosticReport, RecoveryLimits, ReportedDiagnostic},
    modules::{self, CheckedPackage, ModuleLimits, ModuleSource, ModuleSymbol},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    io::{self, BufRead, Write},
};

#[derive(Clone, Debug)]
pub struct LspLimits {
    pub max_header_bytes: usize,
    pub max_message_bytes: usize,
    pub max_json_depth: usize,
    pub max_json_tokens: usize,
    pub max_documents: usize,
    pub max_name_bytes: usize,
    pub max_total_source_bytes: usize,
    pub max_output_bytes: usize,
    pub frontend: Limits,
    pub recovery: RecoveryLimits,
}
impl Default for LspLimits {
    fn default() -> Self {
        Self {
            max_header_bytes: 4096,
            max_message_bytes: 1_048_576,
            max_json_depth: 32,
            max_json_tokens: 100_000,
            max_documents: 64,
            max_name_bytes: 256,
            max_total_source_bytes: 4_194_304,
            max_output_bytes: 2_097_152,
            frontend: Limits::default(),
            recovery: RecoveryLimits::default(),
        }
    }
}
#[derive(Debug)]
pub enum LspError {
    Io(io::Error),
    Protocol(&'static str),
    ExitWithoutShutdown,
}
impl fmt::Display for LspError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => e.fmt(f),
            Self::Protocol(e) => f.write_str(e),
            Self::ExitWithoutShutdown => f.write_str("exit received before shutdown"),
        }
    }
}
impl std::error::Error for LspError {}
impl From<io::Error> for LspError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

fn read_frame(reader: &mut impl BufRead, limits: &LspLimits) -> Result<Option<Vec<u8>>, LspError> {
    let mut header = Vec::new();
    loop {
        let mut byte = [0];
        if reader.read(&mut byte)? == 0 {
            return if header.is_empty() {
                Ok(None)
            } else {
                Err(LspError::Protocol("truncated LSP header"))
            };
        }
        if header.len() >= limits.max_header_bytes.min(4096) {
            return Err(LspError::Protocol("LSP header budget exceeded"));
        }
        if !byte[0].is_ascii() {
            return Err(LspError::Protocol("non-ASCII LSP header"));
        }
        header.push(byte[0]);
        if header.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let mut length = None;
    for line in std::str::from_utf8(&header)
        .unwrap()
        .trim_end_matches("\r\n")
        .split("\r\n")
    {
        let (name, value) = line
            .split_once(':')
            .ok_or(LspError::Protocol("invalid LSP header"))?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() || value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(LspError::Protocol("invalid or duplicate Content-Length"));
            }
            length = Some(
                value
                    .parse::<usize>()
                    .map_err(|_| LspError::Protocol("invalid Content-Length"))?,
            );
        } else if name.eq_ignore_ascii_case("content-type") {
            let normalized = value.to_ascii_lowercase();
            if !matches!(
                normalized.as_str(),
                "application/vscode-jsonrpc; charset=utf-8"
                    | "application/vscode-jsonrpc; charset=utf8"
                    | "application/vscode-jsonrpc"
            ) {
                return Err(LspError::Protocol("unsupported LSP content type"));
            }
        } else {
            return Err(LspError::Protocol("unsupported LSP header"));
        }
    }
    let length = length.ok_or(LspError::Protocol("missing Content-Length"))?;
    if length > limits.max_message_bytes.min(1_048_576) {
        return Err(LspError::Protocol("LSP message budget exceeded"));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok(Some(body))
}
struct BoundedJson {
    bytes: Vec<u8>,
    maximum: usize,
}
impl Write for BoundedJson {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.maximum.saturating_sub(self.bytes.len()) {
            return Err(io::Error::other("LSP output budget exceeded"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn encode_bounded(value: &Value, maximum: usize) -> Result<Vec<u8>, LspError> {
    let mut output = BoundedJson {
        bytes: Vec::new(),
        maximum,
    };
    serde_json::to_writer(&mut output, value)
        .map_err(|_| LspError::Protocol("LSP output budget exceeded"))?;
    Ok(output.bytes)
}
fn emit(writer: &mut impl Write, value: &Value, limits: &LspLimits) -> Result<(), LspError> {
    let body = encode_bounded(value, limits.max_output_bytes.min(2_097_152))?;
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    writer.flush()?;
    Ok(())
}
fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str, &'static str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or("missing string parameter")
}
fn version(value: &Value) -> Result<i64, &'static str> {
    value
        .get("version")
        .and_then(Value::as_i64)
        .filter(|v| i32::try_from(*v).is_ok())
        .ok_or("invalid document version")
}
fn plain_uri(uri: &str) -> bool {
    uri.len() <= 512
        && uri.starts_with("file:///")
        && uri.is_ascii()
        && !uri
            .bytes()
            .any(|b| b <= 32 || b == 127 || matches!(b, b'%' | b'?' | b'#' | b'\\'))
        && uri[8..]
            .split('/')
            .all(|part| !matches!(part, "." | "..") && !part.is_empty())
}
fn profile_name(profile: LanguageProfile) -> &'static str {
    profile.name()
}
fn parse_profile(name: &str) -> Option<LanguageProfile> {
    use LanguageProfile as P;
    [
        P::Legacy,
        P::RowEffectsExperiment0,
        P::AnnotatedGenericsExperiment0,
        P::DataTypesExperiment0,
        P::TextBytesExperiment0,
        P::TextViewsExperiment0,
        P::TextViewsVariantsExperiment0,
        P::ActiveVariantsExperiment0,
        P::TextVariantsExperiment0,
        P::ReturnedLoansExperiment0,
        P::SharedOwnershipExperiment0,
        P::CpuConcurrencyExperiment0,
    ]
    .into_iter()
    .find(|profile| profile.name() == name)
}
struct Document {
    text: String,
    version: i64,
    invalid: Option<&'static str>,
    khan_language: bool,
}
struct Route {
    name: String,
    imports: BTreeMap<String, String>,
}
struct Server {
    profile: LanguageProfile,
    pinned_profile: Option<LanguageProfile>,
    root: Option<String>,
    shutdown: bool,
    documents: BTreeMap<String, Document>,
    routes: BTreeMap<String, Route>,
    root_module: Option<String>,
    versioned_code_actions: bool,
}
impl Server {
    fn new(pinned_profile: Option<LanguageProfile>) -> Self {
        Self {
            profile: pinned_profile.unwrap_or(LanguageProfile::Legacy),
            pinned_profile,
            root: None,
            shutdown: false,
            documents: BTreeMap::new(),
            routes: BTreeMap::new(),
            root_module: None,
            versioned_code_actions: false,
        }
    }
    fn authorized(&self, uri: &str) -> bool {
        plain_uri(uri)
            && self
                .root
                .as_ref()
                .is_some_and(|root| uri.starts_with(&format!("{root}/")))
    }
    fn initialize(&mut self, params: &Value, limits: &LspLimits) -> Result<Value, &'static str> {
        if self.root.is_some() {
            return Err("server already initialized");
        }
        let root = string(params, "rootUri")?;
        let root = root.trim_end_matches('/');
        if !plain_uri(root) {
            return Err("explicit normalized file rootUri required");
        }
        let options = params
            .get("initializationOptions")
            .filter(|v| !v.is_null())
            .map(|v| v.as_object().ok_or("initializationOptions object required"))
            .transpose()?
            .and_then(|v| v.get("khan"));
        let options = options
            .map(|v| v.as_object().ok_or("khan options object required"))
            .transpose()?;
        if options.is_some_and(|o| {
            o.keys()
                .any(|k| !matches!(k.as_str(), "languageProfile" | "modules" | "rootModuleUri"))
        }) {
            return Err("unknown khan initialization option");
        }
        let selected_profile = options
            .and_then(|o| o.get("languageProfile"))
            .map(|v| {
                v.as_str()
                    .and_then(parse_profile)
                    .ok_or("unknown language profile")
            })
            .transpose()?
            .unwrap_or(self.profile);
        if selected_profile.is_cpu() {
            return Err("CPU profile language-server sessions are not implemented");
        }
        // Data sources must be module-form: the module compiler supports records
        // (data-types) and variants/shared handles (shared-ownership). The variant,
        // text-view and returned-loan compositions have no module contract yet.
        if selected_profile.is_data()
            && !matches!(
                selected_profile,
                LanguageProfile::DataTypesExperiment0 | LanguageProfile::SharedOwnershipExperiment0
            )
        {
            return Err("data profile language-server sessions are not implemented");
        }
        if self
            .pinned_profile
            .is_some_and(|profile| profile != selected_profile)
        {
            return Err("initialize profile conflicts with the pinned session profile");
        }
        let mut routes = BTreeMap::new();
        let mut root_module = None;
        if let Some(options) =
            options.filter(|o| o.contains_key("modules") || o.contains_key("rootModuleUri"))
        {
            let modules = options
                .get("modules")
                .and_then(Value::as_array)
                .ok_or("modules array required")?;
            if modules.is_empty() || modules.len() > limits.max_documents.min(64) {
                return Err("module grant budget exceeded");
            }
            let mut names = BTreeSet::new();
            let mut route_count = 0usize;
            for module in modules {
                let fields = module.as_object().ok_or("module grant object required")?;
                if fields
                    .keys()
                    .any(|k| !matches!(k.as_str(), "uri" | "name" | "imports"))
                {
                    return Err("unknown module grant option");
                }
                let uri = string(module, "uri")?;
                let name = string(module, "name")?;
                if !plain_uri(uri)
                    || !uri.starts_with(&format!("{root}/"))
                    || !crate::parser::valid_identifier(name)
                    || name.len() > 64
                    || !names.insert(name.to_owned())
                {
                    return Err("invalid module grant");
                }
                let mut imports = BTreeMap::new();
                if let Some(grants) = module.get("imports") {
                    let grants = grants.as_object().ok_or("imports object required")?;
                    if grants.len() > 256 {
                        return Err("import grant budget exceeded");
                    }
                    route_count = route_count
                        .checked_add(grants.len())
                        .ok_or("import grant budget exceeded")?;
                    if route_count > 4096 {
                        return Err("import grant budget exceeded");
                    }
                    for (path, target) in grants {
                        let target = target.as_str().ok_or("import target URI required")?;
                        if path.len() > 256
                            || !path.split('.').all(crate::parser::valid_identifier)
                            || !plain_uri(target)
                            || !target.starts_with(&format!("{root}/"))
                        {
                            return Err("invalid import grant");
                        }
                        imports.insert(path.clone(), target.to_owned());
                    }
                }
                if routes
                    .insert(
                        uri.into(),
                        Route {
                            name: name.into(),
                            imports,
                        },
                    )
                    .is_some()
                {
                    return Err("duplicate module grant");
                }
            }
            let selected = options
                .get("rootModuleUri")
                .and_then(Value::as_str)
                .ok_or("rootModuleUri required")?;
            if !routes.contains_key(selected)
                || routes
                    .values()
                    .any(|r| r.imports.values().any(|uri| !routes.contains_key(uri)))
            {
                return Err("undeclared module grant target");
            }
            root_module = Some(selected.into());
        }
        if selected_profile.is_data() && routes.is_empty() {
            return Err("data profile sessions require explicit module grants");
        }
        self.profile = selected_profile;
        self.root = Some(root.into());
        self.routes = routes;
        self.root_module = root_module;
        self.versioned_code_actions = supports_versioned_code_actions(params);
        let code_action_provider = if self.versioned_code_actions {
            json!({"codeActionKinds":["quickfix"],"resolveProvider":false})
        } else {
            json!(false)
        };
        Ok(
            json!({"capabilities":{"positionEncoding":"utf-16","textDocumentSync":{"openClose":true,"change":1},"completionProvider":{"resolveProvider":false,"triggerCharacters":["."]},"hoverProvider":true,"definitionProvider":true,"referencesProvider":true,"documentSymbolProvider":true,"documentFormattingProvider":true,"codeActionProvider":code_action_provider},"serverInfo":{"name":"khan-experimental-memory-lsp","version":env!("CARGO_PKG_VERSION"),"languageProfile":profile_name(self.profile)}}),
        )
    }
    fn compile(
        &self,
        uri: &str,
        limits: &LspLimits,
    ) -> Result<CheckedPackage, modules::ModuleDiagnostic> {
        let failure = |id: &str, message: &str| modules::ModuleDiagnostic {
            source_id: Some(id.into()),
            diagnostic: crate::Diagnostic::new("LSP0001", message, Span::default()),
        };
        let ids: Vec<&str> = if self.routes.contains_key(uri) {
            self.routes.keys().map(String::as_str).collect()
        } else {
            vec![uri]
        };
        // Bound the full overlay before cloning any source text or grant map.
        let total = ids
            .iter()
            .try_fold(0usize, |sum, id| {
                self.documents
                    .get(*id)
                    .and_then(|doc| sum.checked_add(doc.text.len()))
            })
            .ok_or_else(|| failure(uri, "declared module has not been opened"))?;
        if total > limits.max_total_source_bytes.min(4_194_304) {
            return Err(failure(uri, "document source budget exceeded"));
        }
        let mut sources = vec![];
        for id in ids {
            let doc = self
                .documents
                .get(id)
                .ok_or_else(|| failure(uri, "declared module has not been opened"))?;
            if let Some(message) = doc.invalid {
                return Err(failure(id, message));
            }
            let route = self.routes.get(id);
            sources.push(ModuleSource {
                id: id.into(),
                name: route.map_or("document", |r| r.name.as_str()).into(),
                text: doc.text.clone(),
                imports: route.map_or_else(BTreeMap::new, |r| r.imports.clone()),
            });
        }
        let root = if self.routes.contains_key(uri) {
            self.root_module.as_deref().unwrap()
        } else {
            uri
        };
        modules::compile_package(
            root,
            &sources,
            &ModuleLimits {
                frontend: limits.frontend.clone(),
                language_profile: self.profile,
                max_modules: limits.max_documents.min(64),
                max_total_source_bytes: limits.max_total_source_bytes,
                max_total_tokens: limits.frontend.max_tokens,
                allow_legacy_root: !self.routes.contains_key(uri),
                ..ModuleLimits::default()
            },
        )
    }
    fn report(&self, uri: &str, limits: &LspLimits, recovery: &RecoveryLimits) -> DiagnosticReport {
        let doc = &self.documents[uri];
        if let Some(message) = doc.invalid {
            return single_report(crate::Diagnostic::new("LSP0001", message, Span::default()));
        }
        if !valid_recovery_limits(recovery) {
            // Let the compiler produce its bounded configuration diagnostic
            // before constructing an owned module input.
            return diagnostics::analyze(&doc.text, &limits.frontend, self.profile, recovery);
        }
        if let Some(route) = self.routes.get(uri) {
            // didOpen/didChange bound sources before storage; grant maps were
            // bounded at initialize, before this owned module input is cloned.
            let clone_work = doc
                .text
                .len()
                .saturating_add(route.name.len())
                .saturating_add(route.imports.iter().fold(0usize, |sum, (path, target)| {
                    sum.saturating_add(path.len()).saturating_add(target.len())
                }));
            if clone_work >= recovery.max_work.min(16_000_000) {
                return exhausted_report("module input work allowance exhausted");
            }
            let mut local_limits = recovery.clone();
            local_limits.max_work = local_limits.max_work.saturating_sub(clone_work);
            let module = ModuleSource {
                id: uri.into(),
                name: route.name.clone(),
                text: doc.text.clone(),
                imports: route.imports.clone(),
            };
            // Recovered per-unit syntax cannot authorize imported nominal types,
            // so a data module has no local report; the complete graph compile in
            // `diagnostics` supplies its first strict error instead.
            let mut report = if self.profile.is_data() {
                DiagnosticReport::default()
            } else {
                diagnostics::analyze_module(&module, &limits.frontend, self.profile, &local_limits)
            };
            report.work = report.work.saturating_add(clone_work);
            report
        } else {
            diagnostics::analyze(&doc.text, &limits.frontend, self.profile, recovery)
        }
    }
    fn diagnostics(&self, limits: &LspLimits) -> Result<Vec<Value>, &'static str> {
        let mut problems = BTreeMap::<&str, DiagnosticReport>::new();
        let mut remaining_work = limits.recovery.max_work.min(16_000_000);
        let mut module_errors = false;
        for uri in self.documents.keys() {
            let mut recovery = limits.recovery.clone();
            if valid_recovery_limits(&recovery) {
                recovery.max_work = recovery.max_work.min(remaining_work);
            }
            let report = self.report(uri, limits, &recovery);
            remaining_work = remaining_work.saturating_sub(report.work);
            module_errors |= self.routes.contains_key(uri) && report.has_errors();
            problems.insert(uri.as_str(), report);
        }
        // Local recovery never certifies a module graph. Only the original,
        // strictly parsed full overlay can supply name/type/ownership errors.
        if !module_errors
            && let Some(uri) = self
                .root_module
                .as_ref()
                .filter(|uri| self.documents.contains_key(*uri))
                .or_else(|| {
                    self.documents
                        .keys()
                        .find(|uri| self.routes.contains_key(*uri))
                })
        {
            let graph_work = self
                .routes
                .keys()
                .filter_map(|id| self.documents.get(id))
                .fold(limits.frontend.max_steps, |sum, doc| {
                    sum.saturating_add(doc.text.len().saturating_mul(3))
                })
                .saturating_add(limits.frontend.max_tokens);
            if graph_work > remaining_work {
                problems.insert(
                    uri.as_str(),
                    exhausted_report("module graph work allowance exhausted"),
                );
            } else if let Err(failure) = self.compile(uri, limits) {
                let owner = failure
                    .source_id
                    .as_deref()
                    .filter(|id| self.documents.contains_key(*id))
                    .unwrap_or(uri);
                if let Some(report) = problems.get_mut(owner) {
                    if failure.diagnostic.message.len().saturating_add(64)
                        > limits
                            .recovery
                            .max_retained_bytes
                            .min(1_048_576)
                            .saturating_sub(128)
                    {
                        *report =
                            exhausted_report("module diagnostic retained-byte allowance exhausted");
                    } else {
                        report.diagnostics.push(ReportedDiagnostic {
                            diagnostic: failure.diagnostic,
                            fixits: vec![],
                        });
                    }
                }
            }
        }
        let mut output = Vec::new();
        for (uri, doc) in &self.documents {
            let positions = Positions::new(&doc.text);
            let snapshot = snapshot_hash(&doc.text);
            let mut remaining = limits.max_output_bytes.min(2_097_152).saturating_sub(1024);
            let mut entries = Vec::new();
            for (index, reported) in problems[uri.as_str()].diagnostics.iter().enumerate() {
                // JSON escaping can expand each UTF-8 byte sixfold. Charge
                // before json! clones any compiler message or identity data.
                let cost = reported
                    .diagnostic
                    .message
                    .len()
                    .saturating_mul(6)
                    .saturating_add(1024);
                if cost > remaining {
                    return Err("diagnostic output budget exceeded");
                }
                remaining -= cost;
                entries.push(published_diagnostic(
                    uri, doc, &positions, &snapshot, index, reported,
                ));
            }
            output.push(json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":uri,"version":doc.version,"diagnostics":entries}}));
        }
        Ok(output)
    }
    fn update(
        &mut self,
        method: &str,
        params: &Value,
        limits: &LspLimits,
    ) -> Result<Vec<Value>, &'static str> {
        let descriptor = params.get("textDocument").ok_or("textDocument required")?;
        if descriptor.get("languageProfile").is_some() || params.get("languageProfile").is_some() {
            return Err("document profile overrides are unsupported; session profile is immutable");
        }
        let uri = string(descriptor, "uri")?;
        if !self.authorized(uri) {
            return Err("document outside explicit workspace root");
        }
        if method == "textDocument/didClose" {
            self.documents.remove(uri);
            let mut output = vec![
                json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":uri,"diagnostics":[]}}),
            ];
            output.extend(self.diagnostics(limits)?);
            return Ok(output);
        }
        let incoming_version = version(descriptor)?;
        let text = if method == "textDocument/didOpen" {
            if self.documents.contains_key(uri) {
                self.invalidate(uri, "duplicate didOpen");
                return self.diagnostics(limits);
            }
            if self.documents.len() >= limits.max_documents.min(64) {
                return Err("document count budget exceeded");
            }
            string(descriptor, "text")?
        } else {
            let current = self.documents.get(uri).ok_or("document not open")?;
            if incoming_version <= current.version {
                self.invalidate(
                    uri,
                    "out-of-order document version; newer full text required",
                );
                return self.diagnostics(limits);
            }
            self.documents.get_mut(uri).unwrap().version = incoming_version;
            let changes = params
                .get("contentChanges")
                .and_then(Value::as_array)
                .ok_or("contentChanges array required")?;
            if changes.is_empty()
                || changes.iter().any(|c| {
                    c.get("range").is_some()
                        || c.get("rangeLength").is_some()
                        || c.get("text").and_then(Value::as_str).is_none()
                })
            {
                self.invalidate(uri, "only full-document changes are supported");
                return self.diagnostics(limits);
            }
            changes.last().unwrap()["text"].as_str().unwrap()
        };
        let total = self
            .documents
            .iter()
            .filter(|(id, _)| id.as_str() != uri)
            .fold(text.len(), |sum, (_, d)| sum.saturating_add(d.text.len()));
        if text.len() > limits.frontend.max_source_bytes
            || total > limits.max_total_source_bytes.min(4_194_304)
        {
            self.invalidate(uri, "document source budget exceeded");
            return Err("document source budget exceeded");
        }
        let khan_language = if method == "textDocument/didOpen" {
            descriptor.get("languageId").and_then(Value::as_str) == Some("khan")
        } else {
            self.documents.get(uri).is_some_and(|doc| doc.khan_language)
        };
        self.documents.insert(
            uri.into(),
            Document {
                text: text.into(),
                version: incoming_version,
                invalid: None,
                khan_language,
            },
        );
        self.diagnostics(limits)
    }
    fn invalidate(&mut self, uri: &str, message: &'static str) {
        if let Some(doc) = self.documents.get_mut(uri) {
            doc.invalid = Some(message);
        }
    }

    fn formatting(
        &self,
        params: &Value,
        id: &Value,
        limits: &LspLimits,
    ) -> Result<Value, (i64, &'static str)> {
        let invalid = |message| (-32602, message);
        let failed = |message| (-32803, message);
        if !params.as_object().is_some_and(|fields| {
            fields
                .keys()
                .all(|key| matches!(key.as_str(), "textDocument" | "options"))
        }) {
            return Err(invalid("unsupported formatting parameter"));
        }
        let descriptor = params
            .get("textDocument")
            .ok_or_else(|| invalid("textDocument required"))?;
        if !descriptor
            .as_object()
            .is_some_and(|fields| fields.keys().all(|key| key == "uri"))
        {
            return Err(invalid("formatting textDocument must contain only uri"));
        }
        let uri = string(descriptor, "uri").map_err(invalid)?;
        if !self.authorized(uri) {
            return Err(invalid("document outside explicit workspace root"));
        }
        let doc = self
            .documents
            .get(uri)
            .ok_or_else(|| invalid("document not open"))?;
        if !doc.khan_language {
            return Err(invalid("formatting requires didOpen languageId khan"));
        }
        if let Some(message) = doc.invalid {
            return Err(failed(message));
        }
        let options = params
            .get("options")
            .and_then(Value::as_object)
            .ok_or_else(|| invalid("formatting options object required"))?;
        if options.get("tabSize").and_then(Value::as_u64) != Some(4)
            || options.get("insertSpaces").and_then(Value::as_bool) != Some(true)
            || options
                .keys()
                .any(|key| !matches!(key.as_str(), "tabSize" | "insertSpaces"))
        {
            return Err(invalid(
                "formatter requires only tabSize 4 and insertSpaces true",
            ));
        }
        if self.routes.contains_key(uri) {
            return Err(failed(
                "module-overlay formatting is unsupported; no standalone certification of modules",
            ));
        }
        // The immutable document borrow holds the exact current version/source
        // throughout synchronous validation. No notification can change it here.
        let positions = Positions::new(&doc.text);
        let range = positions.range(Span {
            start: 0,
            end: doc.text.len(),
        });
        let maximum = limits.max_output_bytes.min(2_097_152);
        let envelope = json!({"jsonrpc":"2.0","id":id,"result":[{"range":range,"newText":""}]});
        let overhead = encode_bounded(&envelope, maximum)
            .map_err(|_| failed("formatting output budget exceeded"))?
            .len();
        let formatted = crate::tooling::format_source_bounded(
            &doc.text,
            &limits.frontend,
            self.profile,
            maximum.saturating_sub(overhead),
        )
        .map_err(|diagnostic| {
            failed(if diagnostic.code == "T001" {
                "formatted source or output budget exceeded"
            } else {
                "formatting requires statically valid standalone source in the session profile"
            })
        })?;
        if formatted == doc.text {
            return Ok(json!([]));
        }
        // Charge exact JSON escaping before json! materializes the edit string.
        let escaped = formatted.bytes().fold(0usize, |sum, byte| {
            sum.saturating_add(match byte {
                b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 8 | 12 => 2,
                0..=31 => 6,
                _ => 1,
            })
        });
        if escaped > maximum.saturating_sub(overhead) {
            return Err(failed("formatting output budget exceeded"));
        }
        Ok(json!([{"range":range,"newText":formatted}]))
    }
}

/// Serve framed JSON-RPC until EOF or exit. EOF permits finite embedding clients;
/// the CLI must use `exit` following `shutdown` for a clean process lifecycle.
pub fn serve<R: BufRead, W: Write>(
    reader: R,
    writer: W,
    limits: &LspLimits,
) -> Result<(), LspError> {
    serve_session(reader, writer, limits, None)
}
/// Serve with an explicit immutable session profile. Initialize may confirm it,
/// but a conflicting profile is rejected before granting any document authority.
pub fn serve_with_profile<R: BufRead, W: Write>(
    reader: R,
    writer: W,
    limits: &LspLimits,
    profile: LanguageProfile,
) -> Result<(), LspError> {
    serve_session(reader, writer, limits, Some(profile))
}
fn serve_session<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    limits: &LspLimits,
    profile: Option<LanguageProfile>,
) -> Result<(), LspError> {
    let mut server = Server::new(profile);
    while let Some(body) = read_frame(&mut reader, limits)? {
        let message =
            match crate::protocol::parse_json(&body, limits.max_json_depth, limits.max_json_tokens)
            {
                Ok(value) => value,
                Err(_) => {
                    emit(
                        &mut writer,
                        &error(Value::Null, -32700, "Parse error"),
                        limits,
                    )?;
                    continue;
                }
            };
        let id = message.get("id").cloned();
        let valid_id = id
            .as_ref()
            .is_none_or(|v| v.is_string() || v.as_i64().is_some_and(|i| i32::try_from(i).is_ok()));
        let method = message.get("method").and_then(Value::as_str);
        if !message.is_object()
            || message.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
            || !valid_id
            || method.is_none()
            || message
                .get("params")
                .is_some_and(|p| !p.is_object() && !p.is_array() && !p.is_null())
        {
            emit(
                &mut writer,
                &error(
                    if valid_id {
                        id.unwrap_or(Value::Null)
                    } else {
                        Value::Null
                    },
                    -32600,
                    "Invalid Request",
                ),
                limits,
            )?;
            continue;
        }
        let method = method.unwrap();
        let params = message.get("params").unwrap_or(&Value::Null);
        if method == "exit" && id.is_none() {
            return if server.shutdown {
                Ok(())
            } else {
                Err(LspError::ExitWithoutShutdown)
            };
        }
        if server.root.is_none() && method != "initialize" {
            if let Some(id) = id {
                emit(
                    &mut writer,
                    &error(id, -32002, "Server not initialized"),
                    limits,
                )?;
            }
            continue;
        }
        if server.shutdown {
            if let Some(id) = id {
                emit(
                    &mut writer,
                    &error(id, -32600, "Server has shut down"),
                    limits,
                )?;
            }
            continue;
        }
        if method == "textDocument/formatting"
            && let Some(id) = id.as_ref()
        {
            let response = match server.formatting(params, id, limits) {
                Ok(value) => json!({"jsonrpc":"2.0","id":id,"result":value}),
                Err((code, message)) => error(id.clone(), code, message),
            };
            emit(&mut writer, &response, limits)?;
            continue;
        }
        let result = match method {
            "initialize" if id.is_some() => server.initialize(params, limits),
            "shutdown" if id.is_some() => {
                server.shutdown = true;
                Ok(Value::Null)
            }
            "textDocument/didOpen" | "textDocument/didChange" | "textDocument/didClose"
                if id.is_none() =>
            {
                match server.update(method, params, limits) {
                    Ok(notifications) => {
                        for notification in notifications {
                            emit(&mut writer, &notification, limits)?;
                        }
                    }
                    Err(message) => {
                        if let Some(uri) =
                            params.pointer("/textDocument/uri").and_then(Value::as_str)
                        {
                            server.invalidate(uri, message);
                        }
                        for notification in
                            server.diagnostics(limits).map_err(LspError::Protocol)?
                        {
                            emit(&mut writer, &notification, limits)?;
                        }
                        emit(
                            &mut writer,
                            &json!({"jsonrpc":"2.0","method":"window/logMessage","params":{"type":1,"message":message}}),
                            limits,
                        )?;
                    }
                }
                continue;
            }
            "textDocument/completion"
            | "textDocument/hover"
            | "textDocument/definition"
            | "textDocument/references"
            | "textDocument/documentSymbol"
                if id.is_some() =>
            {
                server.feature(method, params, limits)
            }
            "textDocument/codeAction" if id.is_some() => server.code_actions(params, limits),
            _ => {
                if let Some(id) = id {
                    emit(&mut writer, &error(id, -32601, "Method not found"), limits)?;
                }
                continue;
            }
        };
        if let Some(id) = id {
            emit(
                &mut writer,
                &match result {
                    Ok(value) => json!({"jsonrpc":"2.0","id":id,"result":value}),
                    Err(message) => error(id, -32602, message),
                },
                limits,
            )?;
        }
    }
    Ok(())
}

fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    let bytes = text.as_bytes();
    let mut byte = 0;
    while byte < bytes.len() {
        if bytes[byte] == b'\r' {
            byte += 1;
            if bytes.get(byte) == Some(&b'\n') {
                byte += 1;
            }
            starts.push(byte);
        } else if bytes[byte] == b'\n' {
            byte += 1;
            starts.push(byte);
        } else {
            byte += 1;
        }
    }
    starts
}
fn single_report(diagnostic: crate::Diagnostic) -> DiagnosticReport {
    DiagnosticReport {
        diagnostics: vec![ReportedDiagnostic {
            diagnostic,
            fixits: vec![],
        }],
        ..DiagnosticReport::default()
    }
}
fn supports_versioned_code_actions(params: &Value) -> bool {
    if params
        .pointer("/capabilities/workspace/workspaceEdit/documentChanges")
        .and_then(Value::as_bool)
        != Some(true)
    {
        return false;
    }
    let Some(kinds) = params.pointer("/capabilities/textDocument/codeAction/codeActionLiteralSupport/codeActionKind/valueSet").and_then(Value::as_array) else {
        return false;
    };
    // No capability names are cloned. A valid literal capability guarantees
    // graceful fallback for kinds outside valueSet, including an empty set.
    kinds.len() <= 256
        && kinds
            .iter()
            .all(|kind| kind.as_str().is_some_and(|kind| kind.len() <= 256))
}
fn exhausted_report(message: &'static str) -> DiagnosticReport {
    let mut report = single_report(crate::Diagnostic::new("R900", message, Span::default()));
    report.truncated = true;
    report
}
fn valid_recovery_limits(limits: &RecoveryLimits) -> bool {
    (2..=256).contains(&limits.max_diagnostics)
        && (1..=16_000_000).contains(&limits.max_work)
        && (256..=1_048_576).contains(&limits.max_retained_bytes)
}
fn snapshot_hash(text: &str) -> String {
    crate::digest::sha256_hex(text.as_bytes())
}
fn published_diagnostic(
    uri: &str,
    doc: &Document,
    positions: &Positions<'_>,
    snapshot: &str,
    index: usize,
    reported: &ReportedDiagnostic,
) -> Value {
    let d = &reported.diagnostic;
    json!({"range":positions.range(d.span),"severity":1,"code":d.code,"source":"khan","message":d.message,
        "data":{"uri":uri,"version":doc.version,"snapshotSha256":snapshot,"index":index,"byteKey":{"start":d.span.start,"end":d.span.end}}})
}
struct Positions<'a> {
    text: &'a str,
    starts: Vec<usize>,
    adjustments: Vec<(usize, usize)>,
}
impl<'a> Positions<'a> {
    fn new(text: &'a str) -> Self {
        let mut difference = 0;
        let adjustments = text
            .char_indices()
            .filter_map(|(byte, ch)| {
                if ch.is_ascii() {
                    None
                } else {
                    difference += ch.len_utf8() - ch.len_utf16();
                    Some((byte + ch.len_utf8(), difference))
                }
            })
            .collect();
        Self {
            text,
            starts: line_starts(text),
            adjustments,
        }
    }
    fn position(&self, offset: usize) -> Value {
        let offset = offset.min(self.text.len());
        let line = self
            .starts
            .partition_point(|s| *s <= offset)
            .saturating_sub(1);
        let line_end = self
            .starts
            .get(line + 1)
            .copied()
            .unwrap_or(self.text.len());
        let mut content_end = line_end;
        while content_end > self.starts[line]
            && matches!(self.text.as_bytes()[content_end - 1], b'\r' | b'\n')
        {
            content_end -= 1;
        }
        let offset = offset.min(content_end);
        let adjustment = |at: usize| {
            self.adjustments
                .partition_point(|(end, _)| *end <= at)
                .checked_sub(1)
                .map_or(0, |i| self.adjustments[i].1)
        };
        let character =
            offset - self.starts[line] - (adjustment(offset) - adjustment(self.starts[line]));
        json!({"line":line,"character":character})
    }
    fn range(&self, span: Span) -> Value {
        json!({"start":self.position(span.start),"end":self.position(span.end)})
    }
}
fn range(text: &str, span: Span) -> Value {
    Positions::new(text).range(span)
}
fn offset(text: &str, pos: &Value) -> Result<usize, &'static str> {
    let line = pos
        .get("line")
        .and_then(Value::as_u64)
        .filter(|i| *i <= i32::MAX as u64)
        .ok_or("invalid position line")?;
    let character = pos
        .get("character")
        .and_then(Value::as_u64)
        .filter(|i| *i <= i32::MAX as u64)
        .ok_or("invalid position character")?;
    let starts = line_starts(text);
    let start = *starts
        .get(line as usize)
        .ok_or("position outside document")?;
    let mut column = 0;
    for (byte, ch) in text[start..].char_indices() {
        if column == character {
            return Ok(start + byte);
        }
        if ch == '\n' || ch == '\r' || column + ch.len_utf16() as u64 > character {
            return Err("position outside line or inside UTF-16 surrogate pair");
        }
        column += ch.len_utf16() as u64;
    }
    if column == character {
        Ok(text.len())
    } else {
        Err("position outside document")
    }
}
fn name_span(tokens: &[crate::lexer::Token], symbol: &ModuleSymbol) -> Option<Span> {
    atom_span(tokens, symbol.span, &symbol.name)
}

/// A source view of the already certified program. The parser reads original
/// declaration slices only; this view never supplies a second type checker or
/// treats generated specialization symbols as source declarations.
struct SourceCatalog {
    symbols: Vec<ModuleSymbol>,
    declarations: BTreeMap<(String, String), crate::ast::Declaration>,
}
impl SourceCatalog {
    fn new(
        package: &CheckedPackage,
        limits: &LspLimits,
        work: &mut FeatureWork,
    ) -> Result<Self, &'static str> {
        let provenance = package.program().generics();
        work.charge(
            package
                .symbols()
                .iter()
                .fold(0usize, |sum, s| {
                    sum.saturating_add(s.name.len() + s.internal_name.len() + s.source_id.len() + 1)
                })
                .saturating_add(
                    provenance.map_or(0, |p| p.templates().len() + p.instances().len()),
                ),
        )?;
        let generated: BTreeSet<_> = provenance
            .into_iter()
            .flat_map(|p| p.instances().iter().map(|i| i.symbol()))
            .collect();
        if package
            .symbols()
            .iter()
            .any(|s| s.name.len() > limits.max_name_bytes.min(256))
            || provenance
                .into_iter()
                .flat_map(|p| p.templates().iter())
                .any(|t| t.name().len() > limits.max_name_bytes.min(256))
        {
            return Err("source symbol name budget exceeded");
        }
        let count = package
            .symbols()
            .iter()
            .filter(|s| !generated.contains(s.internal_name.as_str()))
            .count()
            .checked_add(
                provenance
                    .filter(|p| {
                        p.source_identity().kind()
                            == crate::generics::SourceIdentityKind::Standalone
                    })
                    .map_or(0, |p| p.templates().len()),
            )
            .ok_or("source symbol budget exceeded")?;
        if count > limits.frontend.max_functions.min(4096) {
            return Err("source symbol budget exceeded");
        }
        let template_index: BTreeMap<_, _> = provenance
            .into_iter()
            .flat_map(|p| p.templates().iter())
            .map(|t| ((t.name(), t.span().start, t.span().end), t))
            .collect();
        let mut symbols: Vec<_> = package
            .symbols()
            .iter()
            .filter(|s| !generated.contains(s.internal_name.as_str()))
            .cloned()
            .collect();
        if let Some(p) = provenance.filter(|p| {
            p.source_identity().kind() == crate::generics::SourceIdentityKind::Standalone
        }) {
            for template in p.templates() {
                symbols.push(ModuleSymbol {
                    source_id: package.root().into(),
                    name: template.name().into(),
                    internal_name: template.name().into(),
                    public: false,
                    foreign: false,
                    span: template.span(),
                });
            }
        }
        if symbols.len() > limits.frontend.max_functions.min(4096) {
            return Err("source symbol budget exceeded");
        }
        symbols.sort_by(|a, b| (&a.source_id, a.span.start).cmp(&(&b.source_id, b.span.start)));
        let mut declarations = BTreeMap::new();
        let mut token_count = 0usize;
        // A module graph keeps the exact declarations its own parser produced,
        // including the data type context a bare declaration slice cannot rebuild.
        // Only the headerless legacy route lacks them and re-parses its slices.
        work.charge(package.original_declarations().len())?;
        let retained: Option<BTreeMap<(&str, &str), &crate::ast::Declaration>> =
            (!package.original_declarations().is_empty()).then(|| {
                package
                    .original_declarations()
                    .iter()
                    .map(|d| {
                        let name = match &d.declaration {
                            crate::ast::Declaration::Function(f) => f.name.as_str(),
                            crate::ast::Declaration::GenericWord(w) => w.name.as_str(),
                        };
                        ((d.source_id.as_str(), name), &d.declaration)
                    })
                    .collect()
            });
        for origin in package.sources() {
            work.charge(origin.text.len())?;
            let tokens = crate::lexer::lex(&origin.text, &limits.frontend)
                .map_err(|_| "checked source tokens unavailable")?;
            if tokens.iter().any(|t|matches!(&t.kind,crate::lexer::TokenKind::Atom(n) if crate::parser::valid_identifier(n) && n.len() > limits.max_name_bytes.min(256))) {
                return Err("source name budget exceeded");
            }
            token_count = token_count
                .checked_add(tokens.len())
                .ok_or("source token budget exceeded")?;
            work.charge(tokens.len().saturating_add(symbols.len()))?;
            if token_count > limits.frontend.max_tokens.min(100_000) {
                return Err("source token budget exceeded");
            }
            for symbol in symbols.iter().filter(|s| s.source_id == origin.id) {
                let declaration = if let Some(retained) = &retained {
                    work.charge(symbol.name.len().max(1))?;
                    (*retained
                        .get(&(origin.id.as_str(), symbol.name.as_str()))
                        .ok_or("source declaration coverage mismatch")?)
                    .clone()
                } else {
                    let begin = tokens.partition_point(|t| t.span.start < symbol.span.start);
                    let end = tokens.partition_point(|t| t.span.end <= symbol.span.end);
                    work.charge(end.saturating_sub(begin))?;
                    let mut source = crate::parser::parse_source(
                        &tokens[begin..end],
                        &limits.frontend,
                        package.program().profile(),
                    )
                    .map_err(|_| "checked source declaration unavailable")?;
                    if source.declarations.len() != 1 {
                        return Err("source declaration coverage mismatch");
                    }
                    source.declarations.remove(0)
                };
                let name = match &declaration {
                    crate::ast::Declaration::Function(f) => &f.name,
                    crate::ast::Declaration::GenericWord(w) => {
                        let verified =
                            template_index
                                .get(&(
                                    symbol.internal_name.as_str(),
                                    w.span.start + origin.virtual_span.start,
                                    w.span.end + origin.virtual_span.start,
                                ))
                                .is_some_and(|t| {
                                    t.parameters().iter().zip(&w.binders).all(
                                        |((name, bound), b)| *name == b.name && *bound == b.bounds,
                                    ) && t.parameters().len() == w.binders.len()
                                });
                        if !verified {
                            return Err("generic source provenance mismatch");
                        }
                        &w.name
                    }
                };
                if name != &symbol.name {
                    return Err("source declaration name mismatch");
                }
                declarations.insert((symbol.source_id.clone(), symbol.name.clone()), declaration);
            }
        }
        Ok(Self {
            symbols,
            declarations,
        })
    }
    fn declaration(&self, symbol: &ModuleSymbol) -> Option<&crate::ast::Declaration> {
        self.declarations
            .get(&(symbol.source_id.clone(), symbol.name.clone()))
    }
    fn resolve(&self, package: &CheckedPackage, uri: &str, written: &str) -> Option<&ModuleSymbol> {
        if let Some((alias, name)) = written.split_once('.') {
            let route = package
                .imports()
                .iter()
                .find(|i| i.source_id == uri && i.alias == alias)?;
            self.symbols.iter().find(|s| {
                s.source_id == route.target_id && s.name == name && s.public && !s.foreign
            })
        } else {
            self.symbols
                .iter()
                .find(|s| s.source_id == uri && s.name == written)
        }
    }
}
struct FeatureWork {
    used: usize,
    maximum: usize,
}
impl FeatureWork {
    fn new(limits: &LspLimits) -> Self {
        Self {
            used: 0,
            maximum: limits.frontend.max_steps.min(10_000_000),
        }
    }
    fn charge(&mut self, amount: usize) -> Result<(), &'static str> {
        self.used = self
            .used
            .checked_add(amount)
            .ok_or("source feature work budget exceeded")?;
        if self.used > self.maximum {
            return Err("source feature work budget exceeded");
        }
        Ok(())
    }
}
enum LocalKind {
    Parameter(crate::ast::ParameterMode, crate::ast::InterfaceSort),
    Binding,
    TypeParameter(crate::ast::CapabilitySet),
}
struct LocalTarget<'a> {
    name: &'a str,
    span: Span,
    kind: LocalKind,
}
impl LocalTarget<'_> {
    fn detail(&self) -> String {
        match self.kind {
            LocalKind::Parameter(mode, ty) => format!("{}: {mode:?} {ty}", self.name),
            LocalKind::Binding => format!("{}: inferred binding", self.name),
            LocalKind::TypeParameter(bound) => format!("{}: {bound:?}", self.name),
        }
    }
}
fn atom_span(tokens: &[crate::lexer::Token], span: Span, name: &str) -> Option<Span> {
    let begin = tokens.partition_point(|t| t.span.start < span.start);
    tokens[begin..]
        .iter()
        .take(4)
        .take_while(|t| t.span.start < span.end)
        .find(|t| matches!(&t.kind,crate::lexer::TokenKind::Atom(n) if n == name))
        .map(|t| t.span)
}
/// A parameter, `let` binding or generic binder of one checked declaration,
/// with every source use that lexically resolves to it.
struct LocalBinding<'d> {
    target: LocalTarget<'d>,
    uses: Vec<Span>,
}
/// A source word that no local binding captures: a call to a declaration.
struct CallSite<'d> {
    name: &'d str,
    node: Span,
}
/// Lexical binding index of one declaration, built from the original parsed
/// source nodes only. Parameters are visible in the whole body; a `let` is
/// visible after it in its block and nested blocks; `if`/`while` blocks fork the
/// scope exactly as the checker forks its binding maps, so sibling branches may
/// reuse a name for distinct bindings.
struct DeclarationIndex<'d> {
    bindings: Vec<LocalBinding<'d>>,
    calls: Vec<CallSite<'d>>,
}
impl DeclarationIndex<'_> {
    fn binding_at(&self, byte: usize) -> Option<&LocalBinding<'_>> {
        self.bindings.iter().find(|b| {
            std::iter::once(&b.target.span)
                .chain(&b.uses)
                .any(|s| s.start <= byte && byte < s.end)
        })
    }
    fn call_at(&self, byte: usize) -> Option<&CallSite<'_>> {
        self.calls
            .iter()
            .find(|c| c.node.start <= byte && byte < c.node.end)
    }
}
struct IndexBuilder<'a, 'd> {
    tokens: &'a [crate::lexer::Token],
    work: &'a mut FeatureWork,
    bindings: Vec<LocalBinding<'d>>,
    calls: Vec<CallSite<'d>>,
}
fn index_declaration<'d>(
    tokens: &[crate::lexer::Token],
    declaration: &'d crate::ast::Declaration,
    work: &mut FeatureWork,
) -> Result<DeclarationIndex<'d>, &'static str> {
    use crate::ast::Declaration;
    let mut builder = IndexBuilder {
        tokens,
        work,
        bindings: Vec::new(),
        calls: Vec::new(),
    };
    let mut visible = Vec::new();
    let body = match declaration {
        Declaration::Function(f) => {
            for parameter in &f.params {
                builder.lookup_cost(&parameter.name)?;
                let start = tokens.partition_point(|t| t.span.start < parameter.span.start);
                let span = tokens[start..].iter().take(2).find(|t|matches!(&t.kind,crate::lexer::TokenKind::Atom(n) if n == &parameter.name))
                    .ok_or("source parameter span unavailable")?.span;
                visible.push(builder.bindings.len());
                builder.bindings.push(LocalBinding {
                    target: LocalTarget {
                        name: &parameter.name,
                        span,
                        kind: LocalKind::Parameter(parameter.mode, parameter.ty),
                    },
                    uses: Vec::new(),
                });
            }
            &f.body
        }
        Declaration::GenericWord(w) => &w.body,
    };
    builder.block(body, &mut visible)?;
    if let Declaration::GenericWord(w) = declaration {
        builder.type_parameters(w)?;
    }
    Ok(DeclarationIndex {
        bindings: builder.bindings,
        calls: builder.calls,
    })
}
impl<'d> IndexBuilder<'_, 'd> {
    fn lookup_cost(&mut self, name: &str) -> Result<(), &'static str> {
        self.work.charge(
            (usize::BITS - self.tokens.len().max(1).leading_zeros()) as usize
                + name.len().saturating_mul(4),
        )
    }
    fn block(
        &mut self,
        body: &'d crate::ast::Block,
        visible: &mut Vec<usize>,
    ) -> Result<(), &'static str> {
        use crate::ast::NodeKind;
        let mark = visible.len();
        for node in body {
            self.work.charge(1)?;
            match &node.kind {
                NodeKind::Let(name) => {
                    self.lookup_cost(name)?;
                    let span = atom_span(self.tokens, node.span, name)
                        .ok_or("source binding span unavailable")?;
                    visible.push(self.bindings.len());
                    self.bindings.push(LocalBinding {
                        target: LocalTarget {
                            name,
                            span,
                            kind: LocalKind::Binding,
                        },
                        uses: Vec::new(),
                    });
                }
                NodeKind::Word(name) => {
                    self.work
                        .charge(visible.len().saturating_mul(name.len().max(1)))?;
                    let captured = visible
                        .iter()
                        .rev()
                        .copied()
                        .find(|i| self.bindings[*i].target.name == name);
                    if let Some(i) = captured {
                        let span = atom_span(self.tokens, node.span, name)
                            .ok_or("source binding span unavailable")?;
                        self.bindings[i].uses.push(span);
                    } else {
                        self.calls.push(CallSite {
                            name,
                            node: node.span,
                        });
                    }
                }
                NodeKind::ForeignCall(name) => self.calls.push(CallSite {
                    name,
                    node: node.span,
                }),
                NodeKind::GenericCall { callee, .. } => self.calls.push(CallSite {
                    name: callee,
                    node: node.span,
                }),
                NodeKind::If {
                    then_body,
                    else_body,
                } => {
                    self.block(then_body, visible)?;
                    self.block(else_body, visible)?;
                }
                NodeKind::While { condition, body } => {
                    self.block(condition, visible)?;
                    self.block(body, visible)?;
                }
                // Each of these blocks forks scope as the checker forks its binding
                // map: variant arms, shared-match bodies and `with` bodies.
                NodeKind::VariantMatch { arms, .. } | NodeKind::VariantMatchExpr { arms, .. } => {
                    for (_, arm) in arms {
                        self.block(arm, visible)?;
                    }
                }
                NodeKind::SharedMatch {
                    success_body,
                    failure_body,
                    ..
                } => {
                    self.block(success_body, visible)?;
                    self.block(failure_body, visible)?;
                }
                NodeKind::OctetWith { body, .. }
                | NodeKind::FieldWith { body, .. }
                | NodeKind::FieldWithExpr { body, .. } => self.block(body, visible)?,
                // CPU scopes bind task-scope names and spawn worker references; no
                // CPU session is accepted, so refuse rather than omit those names.
                NodeKind::Cpu(_) => {
                    return Err("source control node is outside binding navigation");
                }
                _ => {}
            }
        }
        visible.truncate(mark);
        Ok(())
    }
    /// Generic binders are used by the interface after their declaration and by
    /// every type argument group `[...]` in the body (`generic.call f [T]`,
    /// `record.new Box[T]`, `shared.new[T]`), never by a value word, so a callee,
    /// field or local that merely shares the spelling is not a use.
    fn type_parameters(&mut self, word: &'d crate::ast::GenericWord) -> Result<(), &'static str> {
        use crate::lexer::TokenKind;
        self.work.charge(self.tokens.len())?;
        let body_start = self
            .tokens
            .iter()
            .find(|t| t.span.start >= word.span.start && t.kind == TokenKind::LBrace)
            .map(|t| t.span.start)
            .ok_or("source generic body unavailable")?;
        let end = self
            .tokens
            .partition_point(|t| t.span.start < word.span.end);
        for binder in &word.binders {
            self.lookup_cost(&binder.name)?;
            let begin = self
                .tokens
                .partition_point(|t| t.span.start < binder.span.start);
            let mut uses = Vec::new();
            let mut depth = 0usize;
            for token in &self.tokens[begin..end.max(begin)] {
                if token.span.start >= body_start {
                    match token.kind {
                        TokenKind::LBracket => depth += 1,
                        TokenKind::RBracket => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                }
                if token.span == binder.span
                    || !matches!(&token.kind, TokenKind::Atom(n) if n == &binder.name)
                {
                    continue;
                }
                if token.span.start < body_start || depth > 0 {
                    uses.push(token.span);
                }
            }
            self.bindings.push(LocalBinding {
                target: LocalTarget {
                    name: &binder.name,
                    span: binder.span,
                    kind: LocalKind::TypeParameter(binder.bounds),
                },
                uses,
            });
        }
        Ok(())
    }
}
/// Bounded `Location[]` under the same output allowance as document symbols.
struct LocationList {
    items: Vec<Value>,
    bytes: usize,
    maximum: usize,
}
impl LocationList {
    fn new(limits: &LspLimits) -> Self {
        Self {
            items: Vec::new(),
            bytes: 256,
            maximum: limits.max_output_bytes.min(2_097_152),
        }
    }
    fn push(&mut self, uri: &str, range: Value) -> Result<(), &'static str> {
        let item = json!({"uri":uri,"range":range});
        let encoded = encode_bounded(&item, self.maximum.saturating_sub(self.bytes))
            .map_err(|_| "source reference output budget exceeded")?;
        self.bytes = self.bytes.saturating_add(encoded.len() + 1);
        self.items.push(item);
        Ok(())
    }
}
/// Every checked source call that the explicit module graph resolves to `symbol`,
/// across all opened sources of the granted overlay. Locals cannot capture a call
/// because the declaration index resolves them first; generated specialization
/// symbols never appear because only original source nodes are walked.
fn symbol_references(
    package: &CheckedPackage,
    catalog: &SourceCatalog,
    symbol: &ModuleSymbol,
    include_declaration: bool,
    limits: &LspLimits,
    work: &mut FeatureWork,
) -> Result<Value, &'static str> {
    let mut list = LocationList::new(limits);
    for origin in package.sources() {
        let own: Vec<_> = catalog
            .symbols
            .iter()
            .filter(|s| s.source_id == origin.id)
            .collect();
        if own.is_empty() {
            continue;
        }
        work.charge(origin.text.len())?;
        let tokens = crate::lexer::lex(&origin.text, &limits.frontend)
            .map_err(|_| "source tokens unavailable")?;
        let mut spans = Vec::new();
        if include_declaration && origin.id == symbol.source_id {
            spans.push(name_span(&tokens, symbol).ok_or("symbol span unavailable")?);
        }
        for owner in own {
            let Some(declaration) = catalog.declaration(owner) else {
                continue;
            };
            let index = index_declaration(&tokens, declaration, work)?;
            for call in &index.calls {
                work.charge(
                    catalog
                        .symbols
                        .len()
                        .saturating_add(package.imports().len())
                        .saturating_mul(call.name.len().max(1)),
                )?;
                let Some(resolved) = catalog.resolve(package, &origin.id, call.name) else {
                    continue;
                };
                if resolved.source_id != symbol.source_id || resolved.name != symbol.name {
                    continue;
                }
                let written = atom_span(&tokens, call.node, call.name)
                    .ok_or("source call span unavailable")?;
                spans.push(Span::new(written.end - symbol.name.len(), written.end));
            }
        }
        spans.sort_by_key(|s| s.start);
        spans.dedup();
        work.charge(origin.text.len().saturating_add(spans.len()))?;
        let positions = Positions::new(&origin.text);
        for span in spans {
            list.push(&origin.id, positions.range(span))?;
        }
    }
    Ok(Value::Array(list.items))
}

impl Server {
    fn code_actions(&self, params: &Value, limits: &LspLimits) -> Result<Value, &'static str> {
        let descriptor = params.get("textDocument").ok_or("textDocument required")?;
        let uri = string(descriptor, "uri")?;
        if !self.authorized(uri) {
            return Err("document outside explicit workspace root");
        }
        let doc = self.documents.get(uri).ok_or("document not open")?;
        if !self.versioned_code_actions {
            return Ok(json!([]));
        }
        if doc.invalid.is_some() {
            return Ok(json!([]));
        }
        if descriptor
            .get("version")
            .is_some_and(|v| v.as_i64() != Some(doc.version))
        {
            return Ok(json!([]));
        }
        let requested = params.get("range").ok_or("range required")?;
        let start = offset(
            &doc.text,
            requested.get("start").ok_or("range start required")?,
        )?;
        let end = offset(&doc.text, requested.get("end").ok_or("range end required")?)?;
        if start > end {
            return Err("invalid reversed range");
        }
        let context = params.get("context").ok_or("context required")?;
        let supplied = context
            .get("diagnostics")
            .and_then(Value::as_array)
            .ok_or("diagnostics array required")?;
        if let Some(only) = context.get("only") {
            let only = only.as_array().ok_or("code action kinds array required")?;
            if !only.iter().any(|v| {
                v.as_str()
                    .is_some_and(|kind| kind == "quickfix" || kind.is_empty())
            }) {
                return Ok(json!([]));
            }
        }
        // Client diagnostics carry no authority: recompute bounded compiler
        // fixes from this open document under its actual grant and profile.
        let report = self.report(uri, limits, &limits.recovery);
        if report.truncated {
            return Ok(json!([]));
        }
        let positions = Positions::new(&doc.text);
        let snapshot = snapshot_hash(&doc.text);
        let mut remaining = limits.max_output_bytes.min(2_097_152).saturating_sub(1024);
        let mut actions = Vec::new();
        for (index, reported) in report.diagnostics.iter().enumerate() {
            let span = reported.diagnostic.span;
            if reported.fixits.is_empty() || span.end < start || span.start > end {
                continue;
            }
            let cost = reported
                .diagnostic
                .message
                .len()
                .saturating_mul(6)
                .saturating_add(2048)
                .saturating_add(reported.fixits.iter().fold(0usize, |sum, fix| {
                    sum.saturating_add(fix.replacement.len().saturating_mul(6).saturating_add(512))
                }));
            if cost > remaining {
                return Err("code action output budget exceeded");
            }
            let diagnostic = published_diagnostic(uri, doc, &positions, &snapshot, index, reported);
            if !supplied.is_empty() && !supplied.iter().any(|d| d == &diagnostic) {
                continue;
            }
            // Defense in depth: this provider offers compiler-produced EOF
            // insertions only, never arbitrary client-provided edits.
            if reported
                .fixits
                .iter()
                .any(|fix| fix.span != Span::new(doc.text.len(), doc.text.len()))
            {
                continue;
            }
            remaining -= cost;
            let edits: Vec<_> = reported
                .fixits
                .iter()
                .map(|fix| json!({"range":positions.range(fix.span),"newText":fix.replacement}))
                .collect();
            actions.push(json!({"title":"Insert missing closing delimiter","kind":"quickfix","diagnostics":[diagnostic],
                "edit":{"documentChanges":[{"textDocument":{"uri":uri,"version":doc.version},"edits":edits}]}}));
        }
        Ok(Value::Array(actions))
    }
    fn feature(
        &self,
        method: &str,
        params: &Value,
        limits: &LspLimits,
    ) -> Result<Value, &'static str> {
        let uri = params
            .pointer("/textDocument/uri")
            .and_then(Value::as_str)
            .ok_or("document URI required")?;
        if !self.authorized(uri) {
            return Err("document outside explicit workspace root");
        }
        let document = self.documents.get(uri).ok_or("document not open")?;
        let include_declaration = if method == "textDocument/references" {
            params
                .pointer("/context/includeDeclaration")
                .and_then(Value::as_bool)
                .ok_or("references context.includeDeclaration required")?
        } else {
            false
        };
        let byte = if method == "textDocument/documentSymbol" {
            None
        } else {
            Some(offset(
                &document.text,
                params.get("position").ok_or("position required")?,
            )?)
        };
        let package = match self.compile(uri, limits) {
            Ok(p) => p,
            Err(_) => {
                return Ok(
                    if matches!(
                        method,
                        "textDocument/completion" | "textDocument/documentSymbol"
                    ) {
                        json!([])
                    } else {
                        Value::Null
                    },
                );
            }
        };
        let mut work = FeatureWork::new(limits);
        let catalog = SourceCatalog::new(&package, limits, &mut work)?;
        work.charge(document.text.len())?;
        let tokens = crate::lexer::lex(&document.text, &limits.frontend)
            .map_err(|_| "checked document tokens unavailable")?;
        let positions = Positions::new(&document.text);
        work.charge(catalog.symbols.len())?;
        let own: Vec<_> = catalog
            .symbols
            .iter()
            .filter(|s| s.source_id == uri)
            .collect();
        if method == "textDocument/documentSymbol" {
            let mut items = Vec::new();
            let mut bytes = 256usize;
            for symbol in own {
                work.charge(
                    tokens.len().max(1).ilog2() as usize + symbol.name.len().saturating_mul(4),
                )?;
                if let Some(selection) = name_span(&tokens, symbol) {
                    let item = json!({"name":symbol.name,"kind":12,"range":positions.range(symbol.span),"selectionRange":positions.range(selection)});
                    let encoded = encode_bounded(
                        &item,
                        limits.max_output_bytes.min(2_097_152).saturating_sub(bytes),
                    )
                    .map_err(|_| "source symbol output budget exceeded")?;
                    bytes = bytes.saturating_add(encoded.len() + 1);
                    items.push(item);
                }
            }
            return Ok(Value::Array(items));
        }
        if method == "textDocument/completion" {
            work.charge(tokens.len())?;
            let prefix = tokens
                .iter()
                .find(|t| t.span.start <= byte.unwrap() && byte.unwrap() <= t.span.end)
                .and_then(|t| match &t.kind {
                    crate::lexer::TokenKind::Atom(_) => {
                        document.text.get(t.span.start..byte.unwrap())
                    }
                    _ => None,
                })
                .unwrap_or("");
            return completions(&package, &catalog, uri, prefix, limits, &mut work);
        }

        let byte = byte.unwrap();
        work.charge(tokens.len().saturating_add(own.len()))?;
        let token = tokens
            .iter()
            .find(|t| t.span.start <= byte && byte < t.span.end);
        let Some((spelling, token_span)) = token.and_then(|t| match &t.kind {
            crate::lexer::TokenKind::Atom(name) => Some((name.as_str(), t.span)),
            _ => None,
        }) else {
            return Ok(Value::Null);
        };
        let enclosing = own
            .iter()
            .copied()
            .find(|s| s.span.start <= byte && byte < s.span.end);
        let index = match enclosing.and_then(|s| catalog.declaration(s)) {
            Some(source) => Some(index_declaration(&tokens, source, &mut work)?),
            None => None,
        };
        if let Some(local) = index.as_ref().and_then(|i| i.binding_at(byte)) {
            return match method {
                "textDocument/hover" => Ok(
                    json!({"contents":{"kind":"plaintext","value":local.target.detail()},"range":positions.range(token_span)}),
                ),
                "textDocument/references" => {
                    let mut spans = local.uses.clone();
                    if include_declaration {
                        spans.push(local.target.span);
                    }
                    spans.sort_by_key(|s| s.start);
                    work.charge(spans.len())?;
                    let mut list = LocationList::new(limits);
                    for span in spans {
                        list.push(uri, positions.range(span))?;
                    }
                    Ok(Value::Array(list.items))
                }
                _ => Ok(json!({"uri":uri,"range":positions.range(local.target.span)})),
            };
        }
        work.charge(own.len().saturating_mul(
            tokens.len().max(1).ilog2() as usize + spelling.len().saturating_mul(4),
        ))?;
        let declaration = own
            .iter()
            .find(|s| {
                name_span(&tokens, s).is_some_and(|span| span.start <= byte && byte < span.end)
            })
            .copied();
        let symbol = if declaration.is_some() {
            declaration
        } else if let Some(call) = index.as_ref().and_then(|i| i.call_at(byte)) {
            work.charge(
                catalog
                    .symbols
                    .len()
                    .saturating_add(package.imports().len())
                    .saturating_mul(call.name.len().max(1)),
            )?;
            if call.name == spelling {
                catalog.resolve(&package, uri, call.name)
            } else {
                None
            }
        } else {
            None
        };
        let Some(symbol) = symbol else {
            return Ok(Value::Null);
        };
        if declaration.is_none()
            && spelling != symbol.name
            && !spelling.ends_with(&format!(".{}", symbol.name))
        {
            return Ok(Value::Null);
        }
        if method == "textDocument/hover" {
            work.charge(signature_work(&catalog, symbol, &package))?;
            return Ok(
                json!({"contents":{"kind":"plaintext","value":signature(&package,&catalog,symbol,limits.max_output_bytes.min(2_097_152).saturating_sub(256))?},"range":positions.range(token_span)}),
            );
        }
        if method == "textDocument/references" {
            return symbol_references(
                &package,
                &catalog,
                symbol,
                include_declaration,
                limits,
                &mut work,
            );
        }
        let origin = package
            .sources()
            .iter()
            .find(|s| s.id == symbol.source_id)
            .ok_or("symbol source unavailable")?;
        work.charge(origin.text.len())?;
        let target_tokens = crate::lexer::lex(&origin.text, &limits.frontend)
            .map_err(|_| "symbol tokens unavailable")?;
        Ok(
            json!({"uri":symbol.source_id,"range":range(&origin.text,name_span(&target_tokens,symbol).ok_or("symbol span unavailable")?)}),
        )
    }
}
fn completions(
    package: &CheckedPackage,
    catalog: &SourceCatalog,
    uri: &str,
    prefix: &str,
    limits: &LspLimits,
    work: &mut FeatureWork,
) -> Result<Value, &'static str> {
    // Index original symbols once. Repeated aliases reuse these borrowed groups;
    // no qualified name is allocated until its prefix matches and budgets pass.
    work.charge(
        catalog
            .symbols
            .len()
            .saturating_add(package.imports().len()),
    )?;
    let mut by_source = BTreeMap::<&str, Vec<&ModuleSymbol>>::new();
    for symbol in &catalog.symbols {
        by_source.entry(&symbol.source_id).or_default().push(symbol);
    }
    let own = by_source
        .get(uri)
        .into_iter()
        .flat_map(|s| s.iter())
        .map(|s| (None, *s));
    let imported = package
        .imports()
        .iter()
        .filter(|i| i.source_id == uri)
        .flat_map(|import| {
            by_source
                .get(import.target_id.as_str())
                .into_iter()
                .flat_map(|s| s.iter())
                .map(move |s| (Some(import.alias.as_str()), *s))
        });
    let mut items = Vec::new();
    let mut bytes = 0usize;
    let mut incomplete = false;
    let budget = limits.max_output_bytes.min(2_097_152).saturating_sub(256);
    for (alias, symbol) in own.chain(imported) {
        work.charge(prefix.len().saturating_add(1))?;
        if alias.is_some() && (!symbol.public || symbol.foreign) {
            continue;
        }
        let matches = if let Some(alias) = alias {
            let len = alias.len() + 1 + symbol.name.len();
            prefix.len() <= len
                && alias
                    .bytes()
                    .chain(std::iter::once(b'.'))
                    .chain(symbol.name.bytes())
                    .zip(prefix.bytes())
                    .all(|(a, b)| a == b)
        } else {
            symbol.name.starts_with(prefix)
        };
        if !matches {
            continue;
        }
        let name_len = alias
            .map_or(0, |a| a.len() + 1)
            .saturating_add(symbol.name.len());
        work.charge(name_len.saturating_add(signature_work(catalog, symbol, package)))?;
        if name_len > limits.max_name_bytes.min(256) {
            return Err("completion name budget exceeded");
        }
        let Ok(detail) = signature(package, catalog, symbol, budget.saturating_sub(bytes)) else {
            incomplete = true;
            break;
        };
        let name = alias.map_or_else(|| symbol.name.clone(), |a| format!("{a}.{}", symbol.name));
        let item = json!({"label":name,"kind":3,"detail":detail});
        let Ok(encoded) = encode_bounded(&item, budget.saturating_sub(bytes)) else {
            incomplete = true;
            break;
        };
        let size = encoded.len() + 1;
        if items.len() >= limits.frontend.max_functions.min(4096)
            || size > budget.saturating_sub(bytes)
        {
            incomplete = true;
            break;
        }
        bytes += size;
        items.push(item);
    }
    Ok(if incomplete {
        json!({"isIncomplete":true,"items":items})
    } else {
        Value::Array(items)
    })
}
fn signature_work(
    catalog: &SourceCatalog,
    symbol: &ModuleSymbol,
    package: &CheckedPackage,
) -> usize {
    if let Some(crate::ast::Declaration::GenericWord(word)) = catalog.declaration(symbol) {
        word.inputs
            .len()
            .saturating_add(word.outputs.len())
            .saturating_add(word.binders.len().saturating_mul(2))
            .saturating_add(6)
    } else {
        package
            .program()
            .signatures()
            .get(&symbol.internal_name)
            .map_or(1, |s| {
                s.inputs
                    .len()
                    .saturating_add(s.outputs.len())
                    .saturating_add(6)
            })
    }
}
struct BoundedText {
    text: String,
    maximum: usize,
}
impl fmt::Write for BoundedText {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        if value.len() > self.maximum.saturating_sub(self.text.len()) {
            return Err(fmt::Error);
        }
        self.text.push_str(value);
        Ok(())
    }
}
fn signature(
    package: &CheckedPackage,
    catalog: &SourceCatalog,
    symbol: &ModuleSymbol,
    maximum: usize,
) -> Result<String, &'static str> {
    use fmt::Write;
    let mut output = BoundedText {
        text: String::new(),
        maximum,
    };
    let result = (|| -> fmt::Result {
        write!(output, "{}", symbol.name)?;
        if let Some(crate::ast::Declaration::GenericWord(word)) = catalog.declaration(symbol) {
            output.write_str(" generic [")?;
            for (i, binder) in word.binders.iter().enumerate() {
                if i > 0 {
                    output.write_str(" ")?;
                }
                output.write_str(&binder.name)?;
            }
            output.write_str("] where [")?;
            let mut separator = false;
            for binder in &word.binders {
                for bound in binder.bounds.facts() {
                    if separator {
                        output.write_str(" ")?;
                    }
                    write!(output, "{} {bound:?}", binder.name)?;
                    separator = true;
                }
            }
            output.write_str("] [")?;
            for (i, ty) in word.inputs.iter().enumerate() {
                if i > 0 {
                    output.write_str(" ")?;
                }
                write_type_expr(&mut output, word, ty)?;
            }
            output.write_str(" -- ")?;
            for (i, ty) in word.outputs.iter().enumerate() {
                if i > 0 {
                    output.write_str(" ")?;
                }
                write_type_expr(&mut output, word, ty)?;
            }
            output.write_str("] effects [")?;
            write_effects(&mut output, word.declared_effects)?;
            return output.write_str("]");
        }
        let Some(signature) = package.program().signatures().get(&symbol.internal_name) else {
            return Ok(());
        };
        output.write_str(" [")?;
        for (i, (ty, mode)) in signature.inputs.iter().zip(&signature.modes).enumerate() {
            if i > 0 {
                output.write_str(", ")?;
            }
            write!(output, "{mode:?} {ty}")?;
        }
        output.write_str(" -- ")?;
        for (i, ty) in signature.outputs.iter().enumerate() {
            if i > 0 {
                output.write_str(", ")?;
            }
            write!(output, "{ty}")?;
        }
        output.write_str("]")?;
        if let Some(effects) = package
            .program()
            .effects()
            .and_then(|r| r.functions.get(&symbol.internal_name))
        {
            output.write_str(" effects [")?;
            write_effects(&mut output, effects.interface)?;
            output.write_str("]")?;
        }
        Ok(())
    })();
    result.map_err(|_| "signature output budget exceeded")?;
    Ok(output.text)
}
fn write_effects(output: &mut impl fmt::Write, effects: crate::effects::EffectSet) -> fmt::Result {
    for (i, effect) in effects.iter().enumerate() {
        if i > 0 {
            output.write_str(" ")?;
        }
        output.write_str(effect.name())?;
    }
    Ok(())
}
fn write_type_expr(
    output: &mut impl fmt::Write,
    word: &crate::ast::GenericWord,
    ty: &crate::ast::InterfaceExpr,
) -> fmt::Result {
    match ty {
        crate::ast::InterfaceExpr::Data(crate::ast::TypeExpr::Ground(ty)) => write!(output, "{ty}"),
        crate::ast::InterfaceExpr::Data(crate::ast::TypeExpr::Parameter(i)) => {
            output.write_str(&word.binders[*i as usize].name)
        }
        // The checked node holds only a constructor index; the written name is not
        // recoverable here, so mark the position instead of failing the hover.
        crate::ast::InterfaceExpr::Data(crate::ast::TypeExpr::Application(_)) => {
            output.write_str("<type application>")
        }
        crate::ast::InterfaceExpr::Control(_) => output.write_str("<control type>"),
    }
}
