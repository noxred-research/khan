//! Explicit in-memory source modules over the existing parser/checker/KIR.
//! This experiment grants no filesystem authority or language approval.
use crate::{
    CheckedProgram, Diagnostic, Limits, Span,
    ast::{self, Block, FunctionKind, NodeKind},
    check,
    lexer::{self, Token, TokenKind},
    parser,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

const PREFIX: &str = "__km_";
#[derive(Clone, Debug)]
pub struct ModuleSource {
    pub id: String,
    pub name: String,
    pub text: String,
    /// Authorized written use paths -> supplied source identities.
    pub imports: BTreeMap<String, String>,
}
#[derive(Clone, Debug)]
pub struct ModuleLimits {
    pub frontend: Limits,
    pub generic_limits: crate::generics::GenericLimits,
    pub language_profile: check::LanguageProfile,
    pub max_modules: usize,
    pub max_imports: usize,
    pub max_total_source_bytes: usize,
    pub max_total_tokens: usize,
    pub allow_legacy_root: bool,
}
impl Default for ModuleLimits {
    fn default() -> Self {
        Self {
            frontend: Limits::default(),
            generic_limits: crate::generics::GenericLimits::default(),
            language_profile: check::LanguageProfile::Legacy,
            max_modules: 64,
            max_imports: 256,
            max_total_source_bytes: 4_194_304,
            max_total_tokens: 100_000,
            allow_legacy_root: false,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleDiagnostic {
    pub source_id: Option<String>,
    pub diagnostic: Diagnostic,
}
impl fmt::Display for ModuleDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.source_id {
            Some(id) => write!(f, "{id}: {}", self.diagnostic),
            None => self.diagnostic.fmt(f),
        }
    }
}
impl std::error::Error for ModuleDiagnostic {}
#[derive(Clone, Debug)]
pub struct SourceOrigin {
    pub id: String,
    pub name: String,
    pub text: String,
    pub virtual_span: Span,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleSymbol {
    pub source_id: String,
    pub name: String,
    pub internal_name: String,
    pub public: bool,
    pub foreign: bool,
    pub span: Span,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedImport {
    pub source_id: String,
    pub path: String,
    pub alias: String,
    pub target_id: String,
    pub span: Span,
}
/// Immutable checked package. Visibility is source access control, not secrecy
/// from a host with access to compiler data or native object symbols.
#[derive(Clone, Debug)]
pub struct CheckedPackage {
    program: CheckedProgram,
    root: String,
    sources: Vec<SourceOrigin>,
    symbols: Vec<ModuleSymbol>,
    imports: Vec<ResolvedImport>,
    names: Vec<(String, String)>,
    original_declarations: std::sync::Arc<Vec<SourceDeclaration>>,
}
/// One declaration exactly as the source parser produced it, before module
/// renaming and span relocation: original names and original-source spans.
#[derive(Clone, Debug)]
pub struct SourceDeclaration {
    pub source_id: String,
    pub declaration: ast::Declaration,
}
impl CheckedPackage {
    pub fn program(&self) -> &CheckedProgram {
        &self.program
    }
    pub fn entry(&self) -> &str {
        "main"
    }
    pub fn root(&self) -> &str {
        &self.root
    }
    pub fn sources(&self) -> &[SourceOrigin] {
        &self.sources
    }
    pub fn symbols(&self) -> &[ModuleSymbol] {
        &self.symbols
    }
    pub fn imports(&self) -> &[ResolvedImport] {
        &self.imports
    }
    /// Original parsed declarations of every source (empty for the headerless
    /// legacy-root route, which delegates to the single-source compiler).
    pub fn original_declarations(&self) -> &[SourceDeclaration] {
        &self.original_declarations
    }
    pub fn exported_symbol(&self, source_id: &str, name: &str) -> Option<&str> {
        self.symbols
            .iter()
            .find(|s| {
                s.source_id == source_id
                    && s.name == name
                    && s.public
                    && !s.foreign
                    && self.program.signatures().contains_key(&s.internal_name)
            })
            .map(|s| s.internal_name.as_str())
    }
    pub fn locate(&self, diagnostic: &Diagnostic) -> ModuleDiagnostic {
        locate(&self.sources, &self.names, diagnostic)
    }
}
fn failure(
    id: Option<&str>,
    code: &'static str,
    message: impl Into<String>,
    span: Span,
) -> ModuleDiagnostic {
    ModuleDiagnostic {
        source_id: id.map(str::to_owned),
        diagnostic: Diagnostic::new(code, message, span),
    }
}
fn local_error(id: &str, diagnostic: Diagnostic) -> ModuleDiagnostic {
    ModuleDiagnostic {
        source_id: Some(id.into()),
        diagnostic,
    }
}
fn basic(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.as_bytes()[0].is_ascii_alphabetic()
        || (!name.is_empty() && name.len() <= 64 && name.starts_with('_'))
}
fn spelling(name: &str) -> bool {
    basic(name)
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !name.starts_with(PREFIX)
}
fn reserved(name: &str, profile: check::LanguageProfile) -> bool {
    check::reserved_in_profile(name, profile) || matches!(name, "module" | "use" | "as" | "pub")
}
fn name_ok(name: &str, profile: check::LanguageProfile) -> bool {
    spelling(name) && !reserved(name, profile)
}
fn atom(token: Option<&Token>) -> Option<&str> {
    match token.map(|t| &t.kind) {
        Some(TokenKind::Atom(text)) => Some(text),
        _ => None,
    }
}
fn token_span(tokens: &[Token], index: usize) -> Span {
    tokens.get(index).map_or_else(
        || {
            tokens
                .last()
                .map_or(Span::default(), |t| Span::new(t.span.end, t.span.end))
        },
        |t| t.span,
    )
}
#[derive(Clone)]
struct Declaration {
    source: ast::Declaration,
    public: bool,
}
impl Declaration {
    fn name(&self) -> &str {
        match &self.source {
            ast::Declaration::Function(f) => &f.name,
            ast::Declaration::GenericWord(w) => &w.name,
        }
    }
    fn span(&self) -> Span {
        match &self.source {
            ast::Declaration::Function(f) => f.span,
            ast::Declaration::GenericWord(w) => w.span,
        }
    }
    fn function(&self) -> Option<&ast::Function> {
        match &self.source {
            ast::Declaration::Function(f) => Some(f),
            ast::Declaration::GenericWord(_) => None,
        }
    }
    fn body(&self) -> &Block {
        match &self.source {
            ast::Declaration::Function(f) => &f.body,
            ast::Declaration::GenericWord(w) => &w.body,
        }
    }
}
struct Parsed {
    declarations: Vec<Declaration>,
    imports: BTreeMap<String, ResolvedImport>,
    constructor_headers: Vec<parser::ConstructorHeader>,
}

/// One original declaration; applications never manufacture source ordinals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModuleConstructorOrigin {
    pub(crate) constructor: usize,
    pub(crate) source_id: String,
    pub(crate) original_name: String,
    pub(crate) resolved_name: String,
    pub(crate) local_ordinal: usize,
    pub(crate) local_span: Span,
    pub(crate) virtual_span: Span,
}

/// Compiler-owned metadata; final source witness binds these to original tokens.
#[derive(Clone, Debug)]
pub(crate) struct ModuleTypeOrigin {
    pub(crate) source_id: String,
    pub(crate) original_name: String,
    pub(crate) resolved_name: String,
    pub(crate) local_ordinal: usize,
    pub(crate) local_span: Span,
    pub(crate) virtual_span: Span,
    pub(crate) ty: ast::Type,
    pub(crate) public: bool,
    pub(crate) field_public: Vec<bool>,
    pub(crate) fields: Vec<parser::ModuleRecordField>,
}

pub(crate) fn parse_header(
    source: &ModuleSource,
    tokens: &[Token],
    limits: &ModuleLimits,
) -> Result<(usize, BTreeMap<String, ResolvedImport>), ModuleDiagnostic> {
    let id = source.id.as_str();
    let mut cursor = 0;
    if atom(tokens.get(cursor)) != Some("module")
        || atom(tokens.get(cursor + 1)) != Some(source.name.as_str())
        || tokens.get(cursor + 2).map(|t| &t.kind) != Some(&TokenKind::Semicolon)
    {
        return Err(failure(
            Some(id),
            "M001",
            "source must begin with its declared module name and semicolon",
            token_span(tokens, cursor),
        ));
    }
    cursor += 3;
    let mut imports = BTreeMap::new();
    while atom(tokens.get(cursor)) == Some("use") {
        let start = token_span(tokens, cursor);
        let path = atom(tokens.get(cursor + 1)).ok_or_else(|| {
            failure(
                Some(id),
                "M001",
                "expected module path",
                token_span(tokens, cursor + 1),
            )
        })?;
        let alias = atom(tokens.get(cursor + 3)).ok_or_else(|| {
            failure(
                Some(id),
                "M001",
                "expected import alias",
                token_span(tokens, cursor + 3),
            )
        })?;
        if path.len() > 256
            || !path
                .split('.')
                .all(|part| name_ok(part, limits.language_profile))
            || atom(tokens.get(cursor + 2)) != Some("as")
            || !name_ok(alias, limits.language_profile)
            || matches!(alias, "buffer" | "unsafe")
            || tokens.get(cursor + 4).map(|t| &t.kind) != Some(&TokenKind::Semicolon)
        {
            return Err(failure(
                Some(id),
                "M001",
                "use requires a valid path, as, nonreserved alias and semicolon",
                start,
            ));
        }
        let target = source.imports.get(path).ok_or_else(|| {
            failure(
                Some(id),
                "M002",
                format!("module path {path} has no authorized source route"),
                start,
            )
        })?;
        let import = ResolvedImport {
            source_id: id.into(),
            path: path.into(),
            alias: alias.into(),
            target_id: target.clone(),
            span: Span::new(start.start, tokens[cursor + 4].span.end),
        };
        if imports.insert(alias.to_owned(), import).is_some() {
            return Err(failure(
                Some(id),
                "M002",
                format!("duplicate import alias {alias}"),
                start,
            ));
        }
        cursor += 5;
    }
    Ok((cursor, imports))
}

fn parse_unit(
    source: &ModuleSource,
    tokens: &[Token],
    limits: &ModuleLimits,
) -> Result<Parsed, ModuleDiagnostic> {
    let id = source.id.as_str();
    let (mut cursor, imports) = parse_header(source, tokens, limits)?;
    let mut declarations = Vec::new();
    while cursor < tokens.len() {
        let public = atom(tokens.get(cursor)) == Some("pub");
        if public {
            cursor += 1;
        }
        let head = atom(tokens.get(cursor));
        if !matches!(head, Some("fn" | "word" | "extern")) || public && head == Some("extern") {
            return Err(failure(
                Some(id),
                "M001",
                "expected fn/word/extern declaration; pub applies only to fn/word",
                token_span(tokens, cursor),
            ));
        }
        let start = cursor;
        let mut braces = 0usize;
        let mut opened = false;
        while cursor < tokens.len() {
            match tokens[cursor].kind {
                TokenKind::LBrace => {
                    opened = true;
                    braces += 1;
                }
                TokenKind::RBrace if opened => {
                    braces -= 1;
                    if braces == 0 {
                        cursor += 1;
                        break;
                    }
                }
                TokenKind::Semicolon if !opened => {
                    cursor += 1;
                    break;
                }
                _ => {}
            }
            cursor += 1;
        }
        let mut parsed = parser::parse_source(
            &tokens[start..cursor],
            &limits.frontend,
            limits.language_profile,
        )
        .map_err(|d| local_error(id, d))?;
        if parsed.declarations.len() != 1 {
            return Err(failure(
                Some(id),
                "M001",
                "one function required per declaration",
                token_span(tokens, start),
            ));
        }
        let declaration = parsed.declarations.remove(0);
        if public
            && limits.language_profile.is_experimental()
            && let ast::Declaration::Function(function) = &declaration
            && (function.signature_origin != ast::SignatureOrigin::Explicit
                || function.declared_effects.is_none())
        {
            return Err(failure(
                Some(id),
                "I903",
                "public experimental interfaces require declared stack signatures and effects",
                function.span,
            ));
        }
        declarations.push(Declaration {
            source: declaration,
            public,
        });
        if declarations.len() > limits.frontend.max_functions {
            return Err(failure(
                Some(id),
                "M900",
                "declaration budget exceeded",
                token_span(tokens, start),
            ));
        }
    }
    Ok(Parsed {
        declarations,
        imports,
        constructor_headers: Vec::new(),
    })
}

/// Validate a speculative delimiter repair with the actual module grammar.
/// This helper returns no checked package, AST or source witness.
pub(crate) fn syntax_accepts_unit(
    source: &ModuleSource,
    tokens: &[Token],
    frontend: &Limits,
    profile: check::LanguageProfile,
) -> bool {
    parse_unit(
        source,
        tokens,
        &ModuleLimits {
            frontend: frontend.clone(),
            language_profile: profile,
            ..ModuleLimits::default()
        },
    )
    .is_ok()
}

/// Report original unit syntax under its explicit host-supplied module context.
pub(crate) fn recover_unit(
    source: &ModuleSource,
    tokens: &[Token],
    frontend: &Limits,
    profile: check::LanguageProfile,
    collector: &mut crate::diagnostics::Collector,
) {
    if collector.halted() {
        return;
    }
    if source.id.is_empty()
        || source.id.len() > 512
        || source.id.contains('\0')
        || !name_ok(&source.name, profile)
        || source.imports.len() > 4096
    {
        collector.push(Diagnostic::new(
            "M900",
            "invalid source module context",
            Span::default(),
        ));
        return;
    }
    for (path, target) in &source.imports {
        if !collector.work(1) {
            return;
        }
        if path.len() > 256 || target.is_empty() || target.len() > 512 || target.contains('\0') {
            collector.push(Diagnostic::new(
                "M002",
                "invalid authorized module route",
                Span::default(),
            ));
            return;
        }
        if !collector.work(path.len().saturating_add(target.len())) {
            return;
        }
        if !path.split('.').all(|part| name_ok(part, profile)) {
            collector.push(Diagnostic::new(
                "M002",
                "invalid authorized module route",
                Span::default(),
            ));
            return;
        }
    }
    if !collector.work(3) {
        return;
    }
    let header_end = tokens.len().min(3);
    let header_valid = syntax_accepts_unit(source, &tokens[..header_end], frontend, profile);
    let mut cursor = header_end;
    if !header_valid {
        collector.push(Diagnostic::new(
            "M001",
            "source must begin with its declared module name and semicolon",
            token_span(tokens, 0),
        ));
        cursor = 0;
        while cursor < tokens.len()
            && atom(tokens.get(cursor)) != Some("use")
            && !parser::declaration_boundary(tokens, cursor)
        {
            if !collector.work(1) {
                return;
            }
            cursor += 1;
        }
    }
    let mut seen_aliases = BTreeSet::new();
    while atom(tokens.get(cursor)) == Some("use") && !collector.halted() {
        let start = cursor;
        cursor += 1;
        while cursor < tokens.len()
            && tokens[cursor].kind != TokenKind::Semicolon
            && atom(tokens.get(cursor)) != Some("use")
            && !parser::declaration_boundary(tokens, cursor)
        {
            if !collector.work(1) {
                return;
            }
            cursor += 1;
        }
        if matches!(
            tokens.get(cursor).map(|t| &t.kind),
            Some(TokenKind::Semicolon)
        ) {
            cursor += 1;
        }
        if !header_valid {
            collector.push(Diagnostic::new(
                "M001",
                "import requires a valid declared module header",
                token_span(tokens, start),
            ));
            continue;
        }
        // Reuse the normative header/import parser for each fixed-size import,
        // without repeatedly reparsing all preceding imports.
        if cursor - start != 5 {
            collector.push(Diagnostic::new(
                "M001",
                "use requires a valid path, as, nonreserved alias and semicolon",
                token_span(tokens, start),
            ));
            continue;
        }
        let copy_cost =
            tokens[..3]
                .iter()
                .chain(tokens[start..cursor].iter())
                .fold(8usize, |n, token| {
                    n.saturating_add(match &token.kind {
                        TokenKind::Atom(atom) => atom.len(),
                        _ => 0,
                    })
                });
        let route_copy_cost = atom(tokens.get(start + 1))
            .and_then(|path| source.imports.get(path))
            .map_or(0, String::len)
            .saturating_add(source.id.len());
        if !collector.work(copy_cost.saturating_add(route_copy_cost)) {
            return;
        }
        let mut import_tokens = tokens[..3].to_vec();
        import_tokens.extend_from_slice(&tokens[start..cursor]);
        let limits = ModuleLimits {
            frontend: frontend.clone(),
            language_profile: profile,
            ..ModuleLimits::default()
        };
        match parse_unit(source, &import_tokens, &limits) {
            Err(failure) => {
                collector.push(failure.diagnostic);
            }
            Ok(_) => {
                if let Some(alias) = atom(tokens.get(start + 3)) {
                    if !collector.work(alias.len()) {
                        return;
                    }
                    if !seen_aliases.insert(alias.to_owned()) {
                        collector.push(Diagnostic::new(
                            "M002",
                            "duplicate import alias",
                            token_span(tokens, start),
                        ));
                    }
                }
            }
        }
    }
    let mut attempts = 0;
    while cursor < tokens.len() && !collector.halted() {
        if attempts >= frontend.max_functions {
            collector.push(Diagnostic::new(
                "M900",
                "declaration budget exceeded",
                token_span(tokens, cursor),
            ));
            return;
        }
        attempts += 1;
        if atom(tokens.get(cursor)) == Some("pub") {
            if !collector.work(1) {
                return;
            }
            cursor += 1;
            if !matches!(atom(tokens.get(cursor)), Some("fn" | "word")) {
                collector.push(Diagnostic::new(
                    "M001",
                    "pub applies only to fn/word",
                    token_span(tokens, cursor),
                ));
            }
        }
        if matches!(atom(tokens.get(cursor)), Some("module" | "use")) {
            collector.push(Diagnostic::new(
                "M001",
                "module headers and imports must precede declarations",
                token_span(tokens, cursor),
            ));
            cursor += 1;
            while cursor < tokens.len() && !parser::declaration_boundary(tokens, cursor) {
                if !collector.work(1) {
                    return;
                }
                cursor += 1;
            }
        } else {
            cursor = parser::recover_declaration(tokens, cursor, frontend, profile, collector);
        }
    }
}

fn locate(
    sources: &[SourceOrigin],
    names: &[(String, String)],
    diagnostic: &Diagnostic,
) -> ModuleDiagnostic {
    let mut result = diagnostic.clone();
    for (internal, original) in names {
        result.message = result.message.replace(internal, original);
    }
    if result.span.start <= result.span.end {
        for source in sources {
            let range = source.virtual_span;
            if result.span.start >= range.start && result.span.end <= range.end {
                let span = Span::new(
                    result.span.start - range.start,
                    result.span.end - range.start,
                );
                if source.text.is_char_boundary(span.start)
                    && source.text.is_char_boundary(span.end)
                {
                    result.span = span;
                    return local_error(&source.id, result);
                }
            }
        }
    }
    ModuleDiagnostic {
        source_id: None,
        diagnostic: result,
    }
}
fn collect_bindings<'a>(body: &'a Block, bindings: &mut Vec<(&'a str, Span)>) {
    for node in body {
        match &node.kind {
            NodeKind::Cpu(ast::CpuOperation::Scope { name, body }) => {
                bindings.push((name, node.span));
                collect_bindings(body, bindings);
            }
            NodeKind::Cpu(ast::CpuOperation::Match { arms, .. }) => {
                for body in arms {
                    collect_bindings(body, bindings);
                }
            }
            NodeKind::VariantMatch { arms, .. } | NodeKind::VariantMatchExpr { arms, .. } => {
                for (_, body) in arms {
                    collect_bindings(body, bindings);
                }
            }
            NodeKind::Let(name) => bindings.push((name, node.span)),
            NodeKind::If {
                then_body,
                else_body,
            }
            | NodeKind::SharedMatch {
                success_body: then_body,
                failure_body: else_body,
                ..
            } => {
                collect_bindings(then_body, bindings);
                collect_bindings(else_body, bindings);
            }
            NodeKind::FieldWith { body, .. }
            | NodeKind::FieldWithExpr { body, .. }
            | NodeKind::OctetWith { body, .. } => collect_bindings(body, bindings),
            NodeKind::While { condition, body } => {
                collect_bindings(condition, bindings);
                collect_bindings(body, bindings);
            }
            _ => {}
        }
    }
}
fn shift(span: &mut Span, offset: usize) {
    span.start += offset;
    span.end += offset;
}
#[derive(Clone, Copy)]
struct RewriteTypes<'a> {
    offset: usize,
    origins: &'a [ModuleTypeOrigin],
    constructor_origins: &'a [ModuleConstructorOrigin],
    constructors: &'a crate::constructors::Catalogue,
}
fn authorize_variant(
    expression: ast::TypeExpr,
    selected: Option<usize>,
    source: &ModuleSource,
    types: RewriteTypes<'_>,
    span: Span,
) -> Result<(), ModuleDiagnostic> {
    if !types.constructors.shared_source {
        return Err(failure(
            Some(&source.id),
            "M003",
            "active variants require a distinct module/package contract",
            span,
        ));
    }
    let constructor = match expression {
        ast::TypeExpr::Application(at) => types
            .constructors
            .applications
            .get(at)
            .and_then(|app| app.nominal().ok()),
        ast::TypeExpr::Ground(ty) => {
            ground_instance(ty, types.constructors).map(|instance| instance.constructor)
        }
        _ => None,
    }
    .ok_or_else(|| {
        failure(
            Some(&source.id),
            "M004",
            "variant lacks source constructor authority",
            span,
        )
    })?;
    let origin = types
        .constructor_origins
        .get(constructor)
        .filter(|origin| origin.constructor == constructor)
        .ok_or_else(|| {
            failure(
                Some(&source.id),
                "M004",
                "variant lacks original declaration",
                span,
            )
        })?;
    let declaration = &types.constructors.declarations[constructor];
    let visible = if let Some(selected) = selected {
        declaration
            .fields
            .get(selected)
            .is_some_and(|field| field.public)
    } else {
        declaration.fields.iter().all(|field| field.public)
    };
    if origin.source_id != source.id && (!declaration.public || !visible) {
        return Err(failure(
            Some(&source.id),
            "M004",
            "variant operation exposes a private variant",
            span,
        ));
    }
    Ok(())
}

fn rewrite(
    body: &mut Block,
    source: &ModuleSource,
    locals: &BTreeMap<String, String>,
    declarations: &BTreeMap<String, ModuleSymbol>,
    imports: &BTreeMap<String, ResolvedImport>,
    all_symbols: &BTreeMap<(String, String), ModuleSymbol>,
    types: RewriteTypes<'_>,
) -> Result<(), ModuleDiagnostic> {
    let offset = types.offset;
    let type_origins = types.origins;
    for node in body {
        match &mut node.kind {
            NodeKind::Cpu(operation) => match operation {
                ast::CpuOperation::Scope { name, body } => {
                    *name = locals[name].clone();
                    rewrite(
                        body,
                        source,
                        locals,
                        declarations,
                        imports,
                        all_symbols,
                        types,
                    )?;
                }
                ast::CpuOperation::Match { arms, .. } => {
                    for body in arms {
                        rewrite(
                            body,
                            source,
                            locals,
                            declarations,
                            imports,
                            all_symbols,
                            types,
                        )?;
                    }
                }
                ast::CpuOperation::Spawn { scope, worker } => {
                    *scope = locals.get(scope).cloned().ok_or_else(|| {
                        failure(Some(&source.id), "M003", "unknown task scope", node.span)
                    })?;
                    worker.callee = resolve_worker_name(
                        &worker.callee,
                        worker.span,
                        source,
                        declarations,
                        imports,
                        all_symbols,
                        false,
                    )?;
                    shift(&mut worker.span, offset);
                }
                ast::CpuOperation::ChannelNew { scope, .. }
                | ast::CpuOperation::Cancel { scope } => {
                    *scope = locals.get(scope).cloned().ok_or_else(|| {
                        failure(Some(&source.id), "M003", "unknown task scope", node.span)
                    })?;
                }
                ast::CpuOperation::Join
                | ast::CpuOperation::Channel { .. }
                | ast::CpuOperation::CancelCurrent
                | ast::CpuOperation::Cancelled
                | ast::CpuOperation::WaitCancelled
                | ast::CpuOperation::ErrorPropagate
                | ast::CpuOperation::Atomic { .. } => {}
            },
            NodeKind::VariantMatch { union_type, arms } => {
                authorize_variant(
                    ast::TypeExpr::Ground(*union_type),
                    None,
                    source,
                    types,
                    node.span,
                )?;
                for (_, body) in arms {
                    rewrite(
                        body,
                        source,
                        locals,
                        declarations,
                        imports,
                        all_symbols,
                        types,
                    )?;
                }
            }
            NodeKind::VariantMatchExpr { union_type, arms } => {
                authorize_variant(*union_type, None, source, types, node.span)?;
                for (_, body) in arms {
                    rewrite(
                        body,
                        source,
                        locals,
                        declarations,
                        imports,
                        all_symbols,
                        types,
                    )?;
                }
            }
            NodeKind::VariantNewExpr {
                union_type,
                variant,
            } => {
                authorize_variant(*union_type, Some(*variant), source, types, node.span)?;
            }
            NodeKind::VariantNew {
                union_type,
                variant,
            }
            | NodeKind::VariantTest {
                union_type,
                variant,
            }
            | NodeKind::VariantPayload {
                union_type,
                variant,
            } => {
                authorize_variant(
                    ast::TypeExpr::Ground(*union_type),
                    Some(*variant),
                    source,
                    types,
                    node.span,
                )?;
            }
            NodeKind::OctetWith { .. } => {}
            NodeKind::Let(name) => *name = locals[name].clone(),
            NodeKind::Word(name) | NodeKind::GenericCall { callee: name, .. } => {
                if name.starts_with(PREFIX) {
                    return Err(failure(
                        Some(&source.id),
                        "M003",
                        "reserved internal symbol cannot be named",
                        node.span,
                    ));
                }
                if let Some(local) = locals.get(name) {
                    *name = local.clone();
                } else if let Some(symbol) = declarations.get(name) {
                    *name = symbol.internal_name.clone();
                } else if check::is_builtin(name) {
                } else if let Some((alias, member)) = name.split_once('.') {
                    let import = imports.get(alias).ok_or_else(|| {
                        failure(
                            Some(&source.id),
                            "M003",
                            format!("unknown import alias {alias}"),
                            node.span,
                        )
                    })?;
                    let symbol = all_symbols
                        .get(&(import.target_id.clone(), member.to_owned()))
                        .ok_or_else(|| {
                            failure(
                                Some(&source.id),
                                "M003",
                                format!("unknown imported member {name}"),
                                node.span,
                            )
                        })?;
                    if !symbol.public || symbol.foreign {
                        return Err(failure(
                            Some(&source.id),
                            "M004",
                            format!("imported member {name} is private"),
                            node.span,
                        ));
                    }
                    *name = symbol.internal_name.clone();
                } else {
                    return Err(failure(
                        Some(&source.id),
                        "M003",
                        format!("unknown module-local name {name}"),
                        node.span,
                    ));
                }
            }
            NodeKind::ForeignCall(name) => {
                if !declarations.get(name).is_some_and(|s| s.foreign) {
                    return Err(failure(
                        Some(&source.id),
                        "M004",
                        "unsafe.call requires an extern C declaration in this source module",
                        node.span,
                    ));
                }
            }
            NodeKind::If {
                then_body,
                else_body,
            }
            | NodeKind::SharedMatch {
                success_body: then_body,
                failure_body: else_body,
                ..
            } => {
                rewrite(
                    then_body,
                    source,
                    locals,
                    declarations,
                    imports,
                    all_symbols,
                    types,
                )?;
                rewrite(
                    else_body,
                    source,
                    locals,
                    declarations,
                    imports,
                    all_symbols,
                    types,
                )?;
            }
            NodeKind::While { condition, body } => {
                rewrite(
                    condition,
                    source,
                    locals,
                    declarations,
                    imports,
                    all_symbols,
                    types,
                )?;
                rewrite(
                    body,
                    source,
                    locals,
                    declarations,
                    imports,
                    all_symbols,
                    types,
                )?;
            }
            NodeKind::RecordNew(ty)
            | NodeKind::FieldAction {
                record_type: ty, ..
            }
            | NodeKind::RecordGet {
                record_type: ty, ..
            }
            | NodeKind::FieldBorrow {
                record_type: ty, ..
            }
            | NodeKind::FieldWith {
                record_type: ty, ..
            } => {
                if let Some(origin) = module_type_origin(*ty, type_origins) {
                    if origin.source_id != source.id {
                        let allowed = match node.kind {
                            NodeKind::RecordNew(_) => {
                                origin.public && origin.field_public.iter().all(|p| *p)
                            }
                            NodeKind::RecordGet { field, .. }
                            | NodeKind::FieldAction { field, .. }
                            | NodeKind::FieldBorrow { field, .. }
                            | NodeKind::FieldWith { field, .. } => {
                                origin.public
                                    && origin.field_public.get(field).copied().unwrap_or(false)
                            }
                            _ => false,
                        };
                        if !allowed {
                            return Err(failure(
                                Some(&source.id),
                                "M004",
                                "record field access requires defining module authority",
                                node.span,
                            ));
                        }
                    }
                } else {
                    let constructor = ground_instance(*ty, types.constructors)
                        .map(|i| i.constructor)
                        .ok_or_else(|| {
                            failure(
                                Some(&source.id),
                                "M004",
                                "record operation has no defining module authority",
                                node.span,
                            )
                        })?;
                    let origin = types
                        .constructor_origins
                        .get(constructor)
                        .filter(|o| o.constructor == constructor)
                        .ok_or_else(|| {
                            failure(
                                Some(&source.id),
                                "M004",
                                "record operation has no original constructor",
                                node.span,
                            )
                        })?;
                    let declaration = &types.constructors.declarations[constructor];
                    if origin.source_id != source.id {
                        let allowed = match node.kind {
                            NodeKind::RecordNew(_) => {
                                declaration.public && declaration.fields.iter().all(|f| f.public)
                            }
                            NodeKind::RecordGet { field, .. }
                            | NodeKind::FieldAction { field, .. }
                            | NodeKind::FieldBorrow { field, .. }
                            | NodeKind::FieldWith { field, .. } => {
                                declaration.public
                                    && declaration.fields.get(field).is_some_and(|f| f.public)
                            }
                            _ => false,
                        };
                        if !allowed {
                            return Err(failure(
                                Some(&source.id),
                                "M004",
                                "record field access requires defining module authority",
                                node.span,
                            ));
                        }
                    }
                }
            }
            NodeKind::RecordNewExpr(expression)
            | NodeKind::FieldActionExpr {
                record_type: expression,
                ..
            }
            | NodeKind::RecordGetExpr {
                record_type: expression,
                ..
            }
            | NodeKind::FieldBorrowExpr {
                record_type: expression,
                ..
            }
            | NodeKind::FieldWithExpr {
                record_type: expression,
                ..
            } => {
                let constructor = match *expression {
                    ast::TypeExpr::Application(index) => types
                        .constructors
                        .applications
                        .get(index)
                        .and_then(|a| a.nominal().ok()),
                    ast::TypeExpr::Ground(ty) => {
                        ground_instance(ty, types.constructors).map(|i| i.constructor)
                    }
                    ast::TypeExpr::Parameter(_) => None,
                }
                .ok_or_else(|| {
                    failure(
                        Some(&source.id),
                        "M004",
                        "record expression has no defining constructor authority",
                        node.span,
                    )
                })?;
                let origin = types
                    .constructor_origins
                    .get(constructor)
                    .filter(|o| o.constructor == constructor)
                    .ok_or_else(|| {
                        failure(
                            Some(&source.id),
                            "M004",
                            "record expression has no original declaration",
                            node.span,
                        )
                    })?;
                let declaration = &types.constructors.declarations[constructor];
                if origin.source_id != source.id {
                    let allowed = match node.kind {
                        NodeKind::RecordNewExpr(_) => {
                            declaration.public && declaration.fields.iter().all(|f| f.public)
                        }
                        NodeKind::RecordGetExpr { field, .. }
                        | NodeKind::FieldActionExpr { field, .. }
                        | NodeKind::FieldBorrowExpr { field, .. }
                        | NodeKind::FieldWithExpr { field, .. } => {
                            declaration.public
                                && declaration.fields.get(field).is_some_and(|f| f.public)
                        }
                        _ => false,
                    };
                    if !allowed {
                        return Err(failure(
                            Some(&source.id),
                            "M004",
                            "record field access requires defining module authority",
                            node.span,
                        ));
                    }
                }
            }
            NodeKind::OctetLiteral { .. }
            | NodeKind::SharedOperation { .. }
            | NodeKind::OctetOperation(_)
            | NodeKind::Push(_)
            | NodeKind::Trap => {}
        }
        if let NodeKind::FieldWith { body, .. }
        | NodeKind::FieldWithExpr { body, .. }
        | NodeKind::OctetWith { body, .. } = &mut node.kind
        {
            rewrite(
                body,
                source,
                locals,
                declarations,
                imports,
                all_symbols,
                types,
            )?;
        }
        shift(&mut node.span, offset);
    }
    Ok(())
}

fn module_type_origin(ty: ast::Type, origins: &[ModuleTypeOrigin]) -> Option<&ModuleTypeOrigin> {
    origins
        .binary_search_by_key(&ty, |origin| origin.ty)
        .ok()
        .and_then(|index| origins.get(index))
}

fn ground_instance(
    ty: ast::Type,
    catalogue: &crate::constructors::Catalogue,
) -> Option<&crate::constructors::GroundInstance> {
    catalogue
        .instances
        .binary_search_by_key(&ty, |instance| instance.ty)
        .ok()
        .and_then(|index| catalogue.instances.get(index))
}

type DataTypeEnvironments = BTreeMap<String, BTreeMap<String, usize>>;
type PreparedDataTypes = (
    crate::type_context::RawTypeTable,
    Vec<ModuleTypeOrigin>,
    Vec<ModuleConstructorOrigin>,
    crate::constructors::Catalogue,
    DataTypeEnvironments,
);
fn prepare_data_types(
    units: &BTreeMap<String, &ModuleSource>,
    parsed: &BTreeMap<String, Parsed>,
    tokens: &BTreeMap<String, Vec<Token>>,
    origins: &[SourceOrigin],
    limits: &ModuleLimits,
) -> Result<PreparedDataTypes, ModuleDiagnostic> {
    let mut catalogue = crate::constructors::Catalogue::default();
    let mut provenance = Vec::new();
    let mut names = BTreeMap::new();
    let mut metadata = 0usize;
    let mut work = 0usize;
    let mut nominal = BTreeSet::new();
    for (source_index, (id, unit)) in parsed.iter().enumerate() {
        validate_constructor_binders(id, unit, &unit.declarations, limits)?;
        for (ordinal, header) in unit.constructor_headers.iter().enumerate() {
            let record = &header.declaration;
            metadata = metadata
                .saturating_add(id.len() + record.name.len() + 256)
                .saturating_add(
                    record
                        .binders
                        .iter()
                        .map(|b| b.name.len() + 64)
                        .sum::<usize>(),
                );
            work = work.saturating_add(1 + record.binders.len());
            if metadata > 1_048_576
                || work > limits.frontend.max_steps
                || provenance.len() >= limits.frontend.max_functions.min(4090)
            {
                return Err(failure(
                    Some(id),
                    "M900",
                    "module constructor metadata/work/count budget exceeded",
                    record.span,
                ));
            }
            if !name_ok(&record.name, limits.language_profile)
                || crate::check::reserved_in_profile(&record.name, limits.language_profile)
                || unit.imports.contains_key(&record.name)
            {
                return Err(failure(
                    Some(id),
                    "M006",
                    "invalid constructor name or import-alias collision",
                    header.name_span,
                ));
            }
            if !nominal.insert((record.source_digest, record.name.clone())) {
                return Err(failure(
                    Some(id),
                    "M006",
                    "different sources have duplicate nominal record identity",
                    record.span,
                ));
            }
            let constructor = catalogue.declarations.len();
            if names
                .insert(
                    (id.clone(), record.name.clone()),
                    (constructor, record.public),
                )
                .is_some()
            {
                return Err(failure(
                    Some(id),
                    "M006",
                    "duplicate module record",
                    header.name_span,
                ));
            }
            let offset = origins[source_index].virtual_span.start;
            provenance.push(ModuleConstructorOrigin {
                constructor,
                source_id: id.clone(),
                original_name: record.name.clone(),
                resolved_name: format!("{PREFIX}t_{source_index}_{}", record.name),
                local_ordinal: ordinal,
                local_span: record.span,
                virtual_span: Span::new(record.span.start + offset, record.span.end + offset),
            });
            catalogue.declarations.push(record.clone());
        }
    }
    let mut environments = BTreeMap::new();
    for (id, unit) in parsed {
        let mut env = names
            .iter()
            .filter(|((owner, _), _)| owner == id)
            .map(|((_, name), (index, _))| (name.clone(), *index))
            .collect::<BTreeMap<_, _>>();
        for (alias, import) in &unit.imports {
            for ((owner, name), (index, public)) in &names {
                work = work.saturating_add(1);
                if work > limits.frontend.max_steps {
                    return Err(failure(
                        Some(id),
                        "M900",
                        "module constructor route work exceeded",
                        import.span,
                    ));
                }
                if owner == &import.target_id && *public {
                    metadata = metadata.saturating_add(alias.len() + name.len() + 64);
                    if metadata > 1_048_576 {
                        return Err(failure(
                            Some(id),
                            "M900",
                            "module constructor route metadata exceeded",
                            import.span,
                        ));
                    }
                    env.insert(format!("{alias}.{name}"), *index);
                }
            }
        }
        environments.insert(id.clone(), env);
    }
    for (id, unit) in parsed {
        let (cursor, _) = parse_header(units[id], &tokens[id], limits)?;
        let headers = unit
            .constructor_headers
            .iter()
            .map(|h| {
                (
                    h.clone(),
                    names[&(id.clone(), h.declaration.name.clone())].0,
                )
            })
            .collect::<Vec<_>>();
        parser::parse_module_constructor_fields(
            &tokens[id][cursor..],
            &limits.frontend,
            &headers,
            &environments[id],
            &mut catalogue,
            limits.language_profile,
        )
        .map_err(|d| local_error(id, d))?;
    }
    let mut table = crate::type_context::RawTypeTable::legacy();
    catalogue.shared_source =
        limits.language_profile.is_shared() || limits.language_profile.is_cpu();
    catalogue.cpu_source = limits.language_profile.is_cpu();
    if limits.language_profile.is_shared()
        || limits.language_profile.is_cpu()
        || limits.language_profile.is_text_bytes()
            && tokens
                .values()
                .any(|unit| parser::uses_octets(unit, limits.language_profile))
    {
        table
            .types
            .push(crate::type_context::TypeDefinition::OwnedText);
        table
            .types
            .push(crate::type_context::TypeDefinition::OwnedBytes);
    }
    // Public contracts include phantom arguments, not only represented fields.
    for origin in &provenance {
        let record = &catalogue.declarations[origin.constructor];
        for field in &record.fields {
            if field.public
                && !public_expression(
                    field.expression,
                    &catalogue,
                    Some(&table),
                    &mut work,
                    limits.frontend.max_steps,
                )?
            {
                return Err(failure(
                    Some(&origin.source_id),
                    "M004",
                    "public field exposes a private constructor or argument",
                    field.type_span,
                ));
            }
        }
    }
    catalogue
        .seed_zero_arity(&mut table, &limits.frontend)
        .map_err(|d| locate(origins, &[], &d))?;
    let mut ground_origins = Vec::new();
    // Instance allocation order is actual descriptor order, including gaps for
    // intrinsic descriptors. Preserve that order for bounded type-ID lookup.
    for instance in &catalogue.instances {
        if !instance.arguments.is_empty() {
            continue;
        }
        let origin = &provenance[instance.constructor];
        let record = &catalogue.declarations[instance.constructor];
        let ty = instance.ty;
        ground_origins.push(ModuleTypeOrigin {
            source_id: origin.source_id.clone(),
            original_name: origin.original_name.clone(),
            resolved_name: origin.resolved_name.clone(),
            local_ordinal: origin.local_ordinal,
            local_span: origin.local_span,
            virtual_span: origin.virtual_span,
            ty,
            public: record.public,
            field_public: record.fields.iter().map(|f| f.public).collect(),
            fields: record
                .fields
                .iter()
                .map(|f| parser::ModuleRecordField {
                    name: f.name.clone(),
                    name_span: f.name_span,
                    type_name: units[&origin.source_id].text[f.type_span.start..f.type_span.end]
                        .into(),
                    type_span: f.type_span,
                    span: f.span,
                    public: f.public,
                })
                .collect(),
        });
    }
    Ok((table, ground_origins, provenance, catalogue, environments))
}

fn validate_constructor_binders(
    id: &str,
    unit: &Parsed,
    declarations: &[Declaration],
    limits: &ModuleLimits,
) -> Result<(), ModuleDiagnostic> {
    let mut namespace = BTreeSet::new();
    let mut work = 0usize;
    for name in unit
        .constructor_headers
        .iter()
        .map(|h| h.declaration.name.as_str())
        .chain(unit.imports.keys().map(String::as_str))
        .chain(declarations.iter().map(Declaration::name))
    {
        work = work.saturating_add(1 + name.len());
        if work > limits.frontend.max_steps {
            return Err(failure(
                Some(id),
                "M900",
                "constructor binder namespace budget exceeded",
                Span::default(),
            ));
        }
        namespace.insert(name);
    }
    for header in &unit.constructor_headers {
        for binder in &header.declaration.binders {
            work = work.saturating_add(1 + binder.name.len());
            if work > limits.frontend.max_steps {
                return Err(failure(
                    Some(id),
                    "M900",
                    "constructor binder namespace budget exceeded",
                    binder.span,
                ));
            }
            if !name_ok(&binder.name, limits.language_profile)
                || namespace.contains(binder.name.as_str())
            {
                return Err(failure(
                    Some(id),
                    "M006",
                    "invalid/reserved constructor binder or module namespace shadowing",
                    binder.span,
                ));
            }
        }
    }
    Ok(())
}

fn public_expression(
    expression: ast::TypeExpr,
    catalogue: &crate::constructors::Catalogue,
    table: Option<&crate::type_context::RawTypeTable>,
    work: &mut usize,
    max_work: usize,
) -> Result<bool, ModuleDiagnostic> {
    let mut pending = vec![expression];
    while let Some(expr) = pending.pop() {
        *work = work.saturating_add(1);
        if *work > max_work || pending.len() > 65_536 {
            return Err(failure(
                None,
                "M900",
                "module public type traversal budget exceeded",
                Span::default(),
            ));
        }
        match expr {
            ast::TypeExpr::Parameter(_) => {}
            ast::TypeExpr::Ground(ast::Type::Defined(index)) => {
                if catalogue.shared_source
                    && let Some(definition) = table.and_then(|table| table.types.get(index))
                {
                    let payload = match definition {
                        crate::type_context::TypeDefinition::LocalShared { payload }
                        | crate::type_context::TypeDefinition::LocalWeak { payload }
                        | crate::type_context::TypeDefinition::AtomicShared { payload }
                        | crate::type_context::TypeDefinition::AtomicWeak { payload }
                        | crate::type_context::TypeDefinition::LocalUpgrade { payload }
                        | crate::type_context::TypeDefinition::AtomicUpgrade { payload }
                        | crate::type_context::TypeDefinition::LocalUnwrap { payload }
                        | crate::type_context::TypeDefinition::AtomicUnwrap { payload } => {
                            Some(*payload)
                        }
                        _ => None,
                    };
                    if let Some(payload) = payload {
                        let ty = table
                            .unwrap()
                            .types
                            .get(payload)
                            .map(|definition| match definition {
                                crate::type_context::TypeDefinition::Primitive(ty) => *ty,
                                _ => ast::Type::Defined(payload),
                            })
                            .ok_or_else(|| {
                                failure(None, "M004", "invalid intrinsic payload", Span::default())
                            })?;
                        pending.push(ast::TypeExpr::Ground(ty));
                        continue;
                    }
                }
                if table.is_some_and(|table| {
                    matches!(
                        table.types.get(index),
                        Some(
                            crate::type_context::TypeDefinition::OwnedText
                                | crate::type_context::TypeDefinition::OwnedBytes
                        )
                    )
                }) {
                    continue;
                }
                let Some(instance) = ground_instance(ast::Type::Defined(index), catalogue) else {
                    return Ok(false);
                };
                if !catalogue
                    .declarations
                    .get(instance.constructor)
                    .is_some_and(|d| d.public)
                {
                    return Ok(false);
                }
                pending.extend(
                    instance
                        .arguments
                        .iter()
                        .copied()
                        .map(ast::TypeExpr::Ground),
                );
                if let Some(table) = table
                    && table.types.get(index).is_none()
                {
                    return Ok(false);
                }
            }
            ast::TypeExpr::Ground(_) => {}
            ast::TypeExpr::Application(index) => {
                let Some(app) = catalogue.applications.get(index) else {
                    return Ok(false);
                };
                if catalogue.shared_source
                    && matches!(
                        app.target,
                        crate::constructors::ApplicationTarget::Intrinsic(_)
                    )
                {
                    pending.extend(app.arguments.iter().copied());
                    continue;
                }
                if !catalogue
                    .declarations
                    .get(match app.nominal() {
                        Ok(index) => index,
                        Err(_) => return Ok(false),
                    })
                    .is_some_and(|d| d.public)
                {
                    return Ok(false);
                }
                pending.extend(app.arguments.iter().copied());
            }
        }
    }
    Ok(true)
}

/// Reconstruct constructor authority from exact unit tokens and admitted routes.
/// This returns no checked program or witness and never trusts origin flags.
pub(crate) fn rederive_module_constructors(
    sources: &[ModuleSource],
    origins: &[SourceOrigin],
    limits: &ModuleLimits,
) -> Result<PreparedDataTypes, ModuleDiagnostic> {
    let units = sources
        .iter()
        .map(|s| (s.id.clone(), s))
        .collect::<BTreeMap<_, _>>();
    let mut tokens = BTreeMap::new();
    let mut parsed = BTreeMap::new();
    let mut total = 0usize;
    for (id, source) in &units {
        let lexed = lexer::lex(&source.text, &limits.frontend).map_err(|d| local_error(id, d))?;
        total = total.saturating_add(lexed.len());
        if total > limits.max_total_tokens {
            return Err(failure(
                Some(id),
                "M900",
                "source constructor rederivation token budget exceeded",
                Span::default(),
            ));
        }
        let (cursor, imports) = parse_header(source, &lexed, limits)?;
        let collect = if limits.language_profile.is_shared() || limits.language_profile.is_cpu() {
            parser::collect_shared_module_constructor_headers
        } else {
            parser::collect_module_constructor_headers
        };
        let constructor_headers = collect(
            &lexed[cursor..],
            &limits.frontend,
            crate::digest::sha256_bytes(source.text.as_bytes()),
        )
        .map_err(|d| local_error(id, d))?;
        parsed.insert(
            id.clone(),
            Parsed {
                declarations: Vec::new(),
                imports,
                constructor_headers,
            },
        );
        tokens.insert(id.clone(), lexed);
    }
    let (mut table, type_origins, constructor_origins, mut catalogue, environments) =
        prepare_data_types(&units, &parsed, &tokens, origins, limits)?;
    for (id, unit) in &parsed {
        let (cursor, _) = parse_header(units[id], &tokens[id], limits)?;
        let (declarations, controls, control_expressions) =
            parser::parse_module_declarations_with_controls(
                &tokens[id][cursor..],
                &limits.frontend,
                &environments[id],
                &mut catalogue,
                &mut table,
                &unit.constructor_headers,
                limits.language_profile,
            )
            .map_err(|d| local_error(id, d))?;
        let declarations = declarations
            .into_iter()
            .map(|d| Declaration {
                source: d.declaration,
                public: d.public,
            })
            .collect::<Vec<_>>();
        validate_constructor_binders(id, unit, &declarations, limits)?;
        for declaration in &declarations {
            validate_public_types(
                id,
                declaration,
                &catalogue,
                &table,
                &controls,
                &control_expressions,
                limits,
            )?;
            validate_module_result_loans(
                id,
                declaration,
                unit,
                (&constructor_origins, &type_origins),
                &mut catalogue,
                &table,
                limits,
            )?;
        }
    }
    Ok((
        table,
        type_origins,
        constructor_origins,
        catalogue,
        environments,
    ))
}

fn validate_module_result_loans(
    id: &str,
    declaration: &Declaration,
    unit: &Parsed,
    origins: (&[ModuleConstructorOrigin], &[ModuleTypeOrigin]),
    catalogue: &mut crate::constructors::Catalogue,
    table: &crate::type_context::RawTypeTable,
    limits: &ModuleLimits,
) -> Result<(), ModuleDiagnostic> {
    let (origins, type_origins) = origins;
    let loans = match &declaration.source {
        ast::Declaration::Function(function) => &function.result_loans,
        ast::Declaration::GenericWord(word) => &word.result_loans,
    };
    let mut work = 0usize;
    for loan in loans.iter().flatten() {
        work = work
            .checked_add(loan.path.len().saturating_add(1))
            .filter(|work| *work <= limits.frontend.max_steps)
            .ok_or_else(|| {
                failure(
                    Some(id),
                    "M900",
                    "returned loan visibility budget exceeded",
                    declaration.span(),
                )
            })?;
        if loan.path.len() >= limits.frontend.max_depth.min(128) {
            return Err(failure(
                Some(id),
                "M900",
                "returned loan visibility budget exceeded",
                declaration.span(),
            ));
        }
        let input = match &declaration.source {
            ast::Declaration::Function(function) => function
                .inputs
                .get(loan.input)
                .copied()
                .and_then(ast::InterfaceSort::data)
                .map(ast::TypeExpr::Ground),
            ast::Declaration::GenericWord(word) => word
                .inputs
                .get(loan.input)
                .copied()
                .and_then(ast::InterfaceExpr::data),
        };
        let mut expression = input.ok_or_else(|| {
            failure(
                Some(id),
                "RL003",
                "invalid returned loan input ordinal",
                declaration.span(),
            )
        })?;
        for &step in &loan.path {
            if let ast::LoanPathStep::SharedPayload { family } = step {
                let projected = catalogue.shared_payload_expression(expression, table);
                if !(limits.language_profile.is_shared() || limits.language_profile.is_cpu())
                    || projected.map(|p| p.0) != Some(family)
                {
                    return Err(failure(
                        Some(id),
                        "RL005",
                        "invalid shared payload result path",
                        declaration.span(),
                    ));
                }
                expression = projected.unwrap().1;
                continue;
            }
            let ast::LoanPathStep::RecordField(field) = step else {
                return Err(failure(
                    Some(id),
                    "RL005",
                    "shared payload returned loan steps are unsupported",
                    declaration.span(),
                ));
            };
            let constructor = match expression {
                ast::TypeExpr::Application(at) => catalogue
                    .applications
                    .get(at)
                    .and_then(|a| a.nominal().ok()),
                ast::TypeExpr::Ground(ty) => ground_instance(ty, catalogue).map(|i| i.constructor),
                _ => None,
            };
            let (name, defining_id, public_record, public_field) =
                if let Some(constructor) = constructor {
                    let descriptor = &catalogue.declarations[constructor];
                    let selected = descriptor.fields.get(field).ok_or_else(|| {
                        failure(
                            Some(id),
                            "RL005",
                            "invalid returned loan field ordinal",
                            declaration.span(),
                        )
                    })?;
                    let origin = origins
                        .get(constructor)
                        .filter(|o| o.constructor == constructor)
                        .ok_or_else(|| {
                            failure(
                                Some(id),
                                "M004",
                                "returned loan path has no defining authority",
                                declaration.span(),
                            )
                        })?;
                    (
                        selected.name.clone(),
                        origin.source_id.as_str(),
                        descriptor.public,
                        selected.public,
                    )
                } else if let ast::TypeExpr::Ground(ty) = expression {
                    let origin = module_type_origin(ty, type_origins).ok_or_else(|| {
                        failure(
                            Some(id),
                            "M004",
                            "returned loan path requires a nominal record",
                            declaration.span(),
                        )
                    })?;
                    let ast::Type::Defined(at) = ty else {
                        unreachable!()
                    };
                    let Some(crate::type_context::TypeDefinition::Record { fields, .. }) =
                        table.types.get(at)
                    else {
                        return Err(failure(
                            Some(id),
                            "RL005",
                            "returned loan path requires a record",
                            declaration.span(),
                        ));
                    };
                    let selected = fields.get(field).ok_or_else(|| {
                        failure(
                            Some(id),
                            "RL005",
                            "invalid returned loan field ordinal",
                            declaration.span(),
                        )
                    })?;
                    (
                        selected.name.clone(),
                        origin.source_id.as_str(),
                        origin.public,
                        origin.field_public.get(field).copied().unwrap_or(false),
                    )
                } else {
                    return Err(failure(
                        Some(id),
                        "RL005",
                        "returned loan path cannot cross a binder",
                        declaration.span(),
                    ));
                };
            let imported = defining_id != id;
            if (declaration.public || imported) && !(public_record && public_field)
                || imported
                    && !unit
                        .imports
                        .values()
                        .any(|route| route.target_id == defining_id)
            {
                return Err(failure(
                    Some(id),
                    "M004",
                    "returned loan path exposes a private or non-directly imported field",
                    declaration.span(),
                ));
            }
            expression = catalogue
                .loan_field(
                    expression,
                    &name,
                    table,
                    &limits.frontend,
                    declaration.span(),
                )
                .map_err(|error| local_error(id, error))?
                .1;
        }
    }
    Ok(())
}

fn resolve_worker_name(
    name: &str,
    span: Span,
    source: &ModuleSource,
    declarations: &BTreeMap<String, ModuleSymbol>,
    imports: &BTreeMap<String, ResolvedImport>,
    all_symbols: &BTreeMap<(String, String), ModuleSymbol>,
    require_public: bool,
) -> Result<String, ModuleDiagnostic> {
    let symbol = if let Some(symbol) = declarations.get(name) {
        symbol
    } else if let Some((alias, member)) = name.split_once('.') {
        let import = imports.get(alias).ok_or_else(|| {
            failure(
                Some(&source.id),
                "M003",
                "unknown worker import alias",
                span,
            )
        })?;
        all_symbols
            .get(&(import.target_id.clone(), member.to_owned()))
            .filter(|symbol| symbol.public)
            .ok_or_else(|| {
                failure(
                    Some(&source.id),
                    "M004",
                    "worker is not a public direct import",
                    span,
                )
            })?
    } else {
        return Err(failure(
            Some(&source.id),
            "M003",
            "unknown worker declaration",
            span,
        ));
    };
    if symbol.foreign {
        return Err(failure(
            Some(&source.id),
            "M004",
            "foreign declarations cannot be CPU workers",
            span,
        ));
    }
    if require_public && !symbol.public {
        return Err(failure(
            Some(&source.id),
            "M004",
            "public control interface exposes a private worker",
            span,
        ));
    }
    Ok(symbol.internal_name.clone())
}

fn validate_public_types(
    id: &str,
    declaration: &Declaration,
    catalogue: &crate::constructors::Catalogue,
    table: &crate::type_context::RawTypeTable,
    controls: &[ast::ControlType],
    control_expressions: &[ast::ControlExpr],
    limits: &ModuleLimits,
) -> Result<(), ModuleDiagnostic> {
    if !declaration.public {
        return Ok(());
    }
    let mut types = Vec::new();
    let invalid = || {
        failure(
            Some(id),
            "M004",
            "invalid control interface",
            declaration.span(),
        )
    };
    match &declaration.source {
        ast::Declaration::Function(f) => {
            for sort in f.inputs.iter().chain(&f.outputs) {
                match sort {
                    ast::InterfaceSort::Data(ty) => types.push(ast::TypeExpr::Ground(*ty)),
                    ast::InterfaceSort::Control(reference) => {
                        match controls.get(reference.0).ok_or_else(invalid)? {
                            ast::ControlType::Task(worker)
                            | ast::ControlType::TaskSpawn(worker)
                            | ast::ControlType::TaskOutcome(worker) => {
                                types.extend(
                                    worker
                                        .type_arguments
                                        .iter()
                                        .copied()
                                        .map(ast::TypeExpr::Ground),
                                );
                            }
                            ast::ControlType::Sender(ty)
                            | ast::ControlType::Receiver(ty)
                            | ast::ControlType::ChannelSend(ty)
                            | ast::ControlType::ChannelReceive(ty) => {
                                types.push(ast::TypeExpr::Ground(*ty));
                            }
                            ast::ControlType::TaskError => {}
                        }
                    }
                }
            }
        }
        ast::Declaration::GenericWord(w) => {
            for expression in w.inputs.iter().chain(&w.outputs) {
                match expression {
                    ast::InterfaceExpr::Data(ty) => types.push(*ty),
                    ast::InterfaceExpr::Control(reference) => {
                        match control_expressions.get(reference.0).ok_or_else(invalid)? {
                            ast::ControlExpr::Task(worker)
                            | ast::ControlExpr::TaskSpawn(worker)
                            | ast::ControlExpr::TaskOutcome(worker) => {
                                types.extend(worker.type_arguments.iter().copied());
                            }
                            ast::ControlExpr::Sender(ty)
                            | ast::ControlExpr::Receiver(ty)
                            | ast::ControlExpr::ChannelSend(ty)
                            | ast::ControlExpr::ChannelReceive(ty) => types.push(*ty),
                            ast::ControlExpr::TaskError => {}
                        }
                    }
                }
            }
        }
    }
    let mut work = 0;
    for expression in types {
        if !public_expression(
            expression,
            catalogue,
            Some(table),
            &mut work,
            limits.frontend.max_steps,
        )? {
            return Err(failure(
                Some(id),
                "M004",
                "public interface exposes a private constructor or argument",
                declaration.span(),
            ));
        }
    }
    Ok(())
}

struct ResolvedSources {
    source: ast::SourceProgram,
    origins: Vec<SourceOrigin>,
    module_types: Vec<ModuleTypeOrigin>,
    constructor_origins: Vec<ModuleConstructorOrigin>,
    declaration_origins: Vec<crate::generics::DeclarationOrigin>,
    all_symbols: BTreeMap<(String, String), ModuleSymbol>,
    imports: Vec<ResolvedImport>,
    names: Vec<(String, String)>,
    original_declarations: Vec<SourceDeclaration>,
}

enum PackageResolution {
    Legacy(Box<CheckedPackage>),
    Source(Box<ResolvedSources>),
}

fn resolve_package(
    root_id: &str,
    sources: &[ModuleSource],
    limits: &ModuleLimits,
) -> Result<PackageResolution, ModuleDiagnostic> {
    let data = limits.language_profile.is_data() || limits.language_profile.is_cpu();
    if sources.is_empty() || sources.len() > limits.max_modules.min(64) {
        return Err(failure(
            None,
            "M900",
            "module count budget exceeded or empty package",
            Span::default(),
        ));
    }
    let mut units = BTreeMap::new();
    let mut bytes = 0usize;
    let mut routes = 0usize;
    let mut duplicates = BTreeSet::new();
    if sources
        .iter()
        .any(|source| source.id.is_empty() || source.id.len() > 512 || source.id.contains('\0'))
    {
        return Err(failure(
            None,
            "M900",
            "invalid or oversized source identity",
            Span::default(),
        ));
    }
    for source in sources {
        bytes = bytes
            .checked_add(source.text.len())
            .ok_or_else(|| failure(None, "M900", "source byte budget overflow", Span::default()))?;
        routes = routes.saturating_add(source.imports.len());
        if units.insert(source.id.clone(), source).is_some() {
            duplicates.insert(source.id.clone());
        }
    }
    if bytes > limits.max_total_source_bytes || routes > 4096 {
        return Err(failure(
            None,
            "M900",
            "package source/route budget exceeded",
            Span::default(),
        ));
    }
    if let Some(id) = duplicates.first() {
        return Err(failure(
            Some(id),
            "M002",
            "duplicate source identity",
            Span::default(),
        ));
    }
    for (id, source) in &units {
        if !name_ok(&source.name, limits.language_profile) {
            return Err(failure(
                Some(id),
                "M900",
                "invalid source module name",
                Span::default(),
            ));
        }
    }
    let root = units.get(root_id).ok_or_else(|| {
        failure(
            None,
            "M002",
            "root source identity is missing",
            Span::default(),
        )
    })?;
    let mut tokens = BTreeMap::new();
    let mut token_count = 0usize;
    for (id, source) in &units {
        let lexed = lexer::lex(&source.text, &limits.frontend).map_err(|d| local_error(id, d))?;
        token_count = token_count.saturating_add(lexed.len());
        if token_count > limits.max_total_tokens {
            return Err(failure(
                Some(id),
                "M900",
                "package token budget exceeded",
                Span::default(),
            ));
        }
        for (path, target) in &source.imports {
            if path.len() > 256
                || !path
                    .split('.')
                    .all(|part| name_ok(part, limits.language_profile))
                || !units.contains_key(target)
            {
                return Err(failure(
                    Some(id),
                    "M002",
                    "invalid authorized module route or missing target",
                    Span::default(),
                ));
            }
        }
        tokens.insert(id.clone(), lexed);
    }
    if !data
        && limits.allow_legacy_root
        && sources.len() == 1
        && root.imports.is_empty()
        && atom(tokens[root_id].first()) != Some("module")
    {
        let mut program =
            if limits.language_profile == check::LanguageProfile::AnnotatedGenericsExperiment0 {
                crate::generics::compile(&root.text, &limits.frontend, &limits.generic_limits)
            } else {
                crate::compile_with_profile(&root.text, &limits.frontend, limits.language_profile)
            }
            .map_err(|d| local_error(root_id, d))?;
        let symbols = program
            .program()
            .functions
            .iter()
            .map(|f| ModuleSymbol {
                source_id: root_id.into(),
                name: f.name.clone(),
                internal_name: f.name.clone(),
                public: false,
                foreign: f.kind == FunctionKind::ExternC,
                span: f.span,
            })
            .collect();
        program.source_witness = Some(
            crate::source_witness::SourceWitness::legacy_module(
                root,
                program
                    .source_witness()
                    .expect("actual source compile witness"),
                limits.max_total_source_bytes,
            )
            .map_err(|d| local_error(root_id, d))?,
        );
        program.jit_leaf_module_origin = true;
        return Ok(PackageResolution::Legacy(Box::new(CheckedPackage {
            program,
            root: root_id.into(),
            sources: vec![SourceOrigin {
                id: root.id.clone(),
                name: root.name.clone(),
                text: root.text.clone(),
                virtual_span: Span::new(0, root.text.len()),
            }],
            symbols,
            imports: vec![],
            names: vec![],
            original_declarations: std::sync::Arc::new(Vec::new()),
        })));
    }
    let mut parsed = BTreeMap::new();
    let mut origins = Vec::new();
    let mut offset = 1usize;
    let mut import_count = 0usize;
    for (id, source) in &units {
        let unit = if data {
            let (cursor, imports) = parse_header(source, &tokens[id], limits)?;
            let collect = if limits.language_profile.is_shared() || limits.language_profile.is_cpu()
            {
                parser::collect_shared_module_constructor_headers
            } else {
                parser::collect_module_constructor_headers
            };
            let constructor_headers = collect(
                &tokens[id][cursor..],
                &limits.frontend,
                crate::digest::sha256_bytes(source.text.as_bytes()),
            )
            .map_err(|d| local_error(id, d))?;
            Parsed {
                declarations: Vec::new(),
                imports,
                constructor_headers,
            }
        } else {
            parse_unit(source, &tokens[id], limits)?
        };
        import_count = import_count.saturating_add(unit.imports.len());
        if import_count > limits.max_imports.min(256) {
            return Err(failure(
                Some(id),
                "M900",
                "declared import edge budget exceeded",
                Span::default(),
            ));
        }
        let end = offset.checked_add(source.text.len()).ok_or_else(|| {
            failure(
                None,
                "M900",
                "virtual source span overflow",
                Span::default(),
            )
        })?;
        origins.push(SourceOrigin {
            id: id.clone(),
            name: source.name.clone(),
            text: source.text.clone(),
            virtual_span: Span::new(offset, end),
        });
        offset = end.checked_add(1).ok_or_else(|| {
            failure(
                None,
                "M900",
                "virtual source span overflow",
                Span::default(),
            )
        })?;
        parsed.insert(id.clone(), unit);
    }
    // Kahn's deterministic ordering rejects every cycle, including unused modules.
    let mut pending: BTreeSet<_> = units.keys().cloned().collect();
    let mut done = BTreeSet::new();
    while !pending.is_empty() {
        let next = pending
            .iter()
            .find(|id| {
                parsed[*id]
                    .imports
                    .values()
                    .all(|i| done.contains(&i.target_id))
            })
            .cloned();
        let Some(next) = next else {
            let id = pending.first().unwrap();
            let span = parsed[id]
                .imports
                .values()
                .find(|i| pending.contains(&i.target_id))
                .map_or(Span::default(), |i| i.span);
            return Err(failure(Some(id), "M005", "module import cycle", span));
        };
        pending.remove(&next);
        done.insert(next);
    }
    let (mut raw_types, module_types, constructor_origins, mut constructors, type_names) = if data {
        prepare_data_types(&units, &parsed, &tokens, &origins, limits)?
    } else {
        (
            crate::type_context::RawTypeTable::legacy(),
            Vec::new(),
            Vec::new(),
            crate::constructors::Catalogue::default(),
            BTreeMap::new(),
        )
    };
    let mut module_controls = BTreeMap::new();
    let mut module_control_expressions = BTreeMap::new();
    if data {
        for (id, unit) in &mut parsed {
            let (cursor, _) = parse_header(units[id], &tokens[id], limits)?;
            let (declarations, controls, control_expressions) =
                parser::parse_module_declarations_with_controls(
                    &tokens[id][cursor..],
                    &limits.frontend,
                    &type_names[id],
                    &mut constructors,
                    &mut raw_types,
                    &unit.constructor_headers,
                    limits.language_profile,
                )
                .map_err(|d| local_error(id, d))?;
            unit.declarations = declarations
                .into_iter()
                .map(|d| {
                    let span = match &d.declaration {
                        ast::Declaration::Function(f) => f.span,
                        ast::Declaration::GenericWord(w) => w.span,
                    };
                    debug_assert!(d.span.start <= span.start && d.span.end == span.end);
                    Declaration {
                        source: d.declaration,
                        public: d.public,
                    }
                })
                .collect();
            validate_constructor_binders(id, unit, &unit.declarations, limits)?;
            for declaration in &unit.declarations {
                if declaration.public
                    && let Some(f) = declaration.function()
                    && (f.signature_origin != ast::SignatureOrigin::Explicit
                        || f.declared_effects.is_none())
                {
                    return Err(failure(
                        Some(id),
                        "I903",
                        "public experimental interfaces require declared stack signatures and effects",
                        f.span,
                    ));
                }
                validate_public_types(
                    id,
                    declaration,
                    &constructors,
                    &raw_types,
                    &controls,
                    &control_expressions,
                    limits,
                )?;
                validate_module_result_loans(
                    id,
                    declaration,
                    unit,
                    (&constructor_origins, &module_types),
                    &mut constructors,
                    &raw_types,
                    limits,
                )?;
            }
            module_controls.insert(id.clone(), controls);
            module_control_expressions.insert(id.clone(), control_expressions);
        }
    }
    let mut all_symbols = BTreeMap::new();
    let mut names = Vec::new();
    let mut externs = BTreeMap::<
        String,
        (
            Vec<ast::InterfaceSort>,
            Vec<ast::InterfaceSort>,
            Vec<ast::ParameterMode>,
        ),
    >::new();
    for (index, (id, unit)) in parsed.iter().enumerate() {
        for declaration in &unit.declarations {
            let name = declaration.name();
            let span = declaration.span();
            if !name_ok(name, limits.language_profile)
                || unit.imports.contains_key(name)
                || unit
                    .constructor_headers
                    .iter()
                    .any(|r| r.declaration.name == name)
            {
                return Err(failure(
                    Some(id),
                    "M006",
                    "invalid/reserved declaration or import-alias collision",
                    span,
                ));
            }
            if name == "main" && matches!(declaration.source, ast::Declaration::GenericWord(_)) {
                return Err(failure(
                    Some(id),
                    "M008",
                    "main must be an ordinary fn, not a generic template",
                    span,
                ));
            }
            let foreign = declaration
                .function()
                .is_some_and(|f| f.kind == FunctionKind::ExternC);
            if foreign && let Some(f) = declaration.function() {
                crate::c_abi::validate_foreign_interface(&f.name, &f.inputs, &f.outputs).map_err(
                    |mut d| {
                        d.span = f.span;
                        local_error(id, d)
                    },
                )?;
                let signature = (
                    f.inputs.clone(),
                    f.outputs.clone(),
                    f.params.iter().map(|p| p.mode).collect(),
                );
                if let Some(previous) = externs.insert(f.name.clone(), signature.clone())
                    && previous != signature
                {
                    return Err(failure(
                        Some(id),
                        "M007",
                        "conflicting global C symbol prototypes",
                        f.span,
                    ));
                }
            }
            let internal_name = if foreign || id == root_id && name == "main" {
                name.to_owned()
            } else {
                format!("{PREFIX}f_{index}_{name}")
            };
            let symbol = ModuleSymbol {
                source_id: id.clone(),
                name: name.to_owned(),
                internal_name: internal_name.clone(),
                public: declaration.public,
                foreign,
                span,
            };
            if all_symbols
                .insert((id.clone(), name.to_owned()), symbol)
                .is_some()
            {
                return Err(failure(
                    Some(id),
                    "M006",
                    "duplicate module declaration",
                    span,
                ));
            }
            names.push((internal_name, name.to_owned()));
        }
    }
    let entry = parsed[root_id]
        .declarations
        .iter()
        .find(|d| d.name() == "main")
        .ok_or_else(|| {
            failure(
                Some(root_id),
                "M008",
                "root module requires its own fn main()",
                Span::default(),
            )
        })?;
    if !entry
        .function()
        .is_some_and(|f| f.kind == FunctionKind::Fn && f.inputs.is_empty() && f.outputs.is_empty())
    {
        return Err(failure(
            Some(root_id),
            "M008",
            "package main must be an ordinary fn with no inputs or results",
            entry.span(),
        ));
    }
    let mut resolved = ast::SourceProgram {
        declarations: Vec::new(),
        types: raw_types,
        controls: Vec::new(),
        control_expressions: Vec::new(),
        type_origins: module_types
            .iter()
            .map(|r| ast::TypeDeclarationOrigin {
                name: r.original_name.clone(),
                ty: r.ty,
                span: r.virtual_span,
            })
            .collect(),
        profile: limits.language_profile,
        constructors,
    };
    let mut declaration_origins = Vec::new();
    let mut original_declarations = Vec::new();
    let mut emitted_externs = BTreeSet::new();
    let mut imports = Vec::new();
    for (index, (id, unit)) in parsed.iter().enumerate() {
        let source = units[id];
        let offset = origins[index].virtual_span.start;
        let declarations = all_symbols
            .iter()
            .filter(|((unit, _), _)| unit == id)
            .map(|((_, name), symbol)| (name.clone(), symbol.clone()))
            .collect::<BTreeMap<_, _>>();
        let control_offset = resolved.controls.len();
        let expression_offset = resolved.control_expressions.len();
        let mut public_controls = BTreeSet::new();
        let mut public_expressions = BTreeSet::new();
        for declaration in &unit.declarations {
            if !declaration.public {
                continue;
            }
            match &declaration.source {
                ast::Declaration::Function(function) => {
                    for sort in function.inputs.iter().chain(&function.outputs) {
                        if let ast::InterfaceSort::Control(reference) = sort {
                            public_controls.insert(reference.0);
                        }
                    }
                }
                ast::Declaration::GenericWord(word) => {
                    for expression in word.inputs.iter().chain(&word.outputs) {
                        if let ast::InterfaceExpr::Control(reference) = expression {
                            public_expressions.insert(reference.0);
                        }
                    }
                }
            }
        }
        for (ordinal, mut control) in module_controls.remove(id).into_iter().flatten().enumerate() {
            match &mut control {
                ast::ControlType::Task(worker)
                | ast::ControlType::TaskSpawn(worker)
                | ast::ControlType::TaskOutcome(worker) => {
                    worker.callee = resolve_worker_name(
                        &worker.callee,
                        worker.span,
                        source,
                        &declarations,
                        &unit.imports,
                        &all_symbols,
                        public_controls.contains(&ordinal),
                    )?;
                    shift(&mut worker.span, offset);
                }
                ast::ControlType::Sender(_)
                | ast::ControlType::Receiver(_)
                | ast::ControlType::ChannelSend(_)
                | ast::ControlType::ChannelReceive(_)
                | ast::ControlType::TaskError => {}
            }
            resolved.controls.push(control);
        }
        for (ordinal, mut control) in module_control_expressions
            .remove(id)
            .into_iter()
            .flatten()
            .enumerate()
        {
            match &mut control {
                ast::ControlExpr::Task(worker)
                | ast::ControlExpr::TaskSpawn(worker)
                | ast::ControlExpr::TaskOutcome(worker) => {
                    worker.callee = resolve_worker_name(
                        &worker.callee,
                        worker.span,
                        source,
                        &declarations,
                        &unit.imports,
                        &all_symbols,
                        public_expressions.contains(&ordinal),
                    )?;
                    shift(&mut worker.span, offset);
                }
                ast::ControlExpr::Sender(_)
                | ast::ControlExpr::Receiver(_)
                | ast::ControlExpr::ChannelSend(_)
                | ast::ControlExpr::ChannelReceive(_)
                | ast::ControlExpr::TaskError => {}
            }
            resolved.control_expressions.push(control);
        }
        imports.extend(unit.imports.values().cloned());
        for (local_ordinal, declaration) in unit.declarations.iter().enumerate() {
            original_declarations.push(SourceDeclaration {
                source_id: id.clone(),
                declaration: declaration.source.clone(),
            });
            let mut bindings = declaration.function().map_or_else(Vec::new, |f| {
                f.params
                    .iter()
                    .map(|p| (p.name.as_str(), p.span))
                    .collect::<Vec<_>>()
            });
            collect_bindings(declaration.body(), &mut bindings);
            let mut locals = BTreeMap::new();
            for (name, span) in bindings {
                if !name_ok(name, limits.language_profile)
                    || declarations.contains_key(name)
                    || unit.imports.contains_key(name)
                    || unit
                        .constructor_headers
                        .iter()
                        .any(|r| r.declaration.name == name)
                {
                    return Err(failure(
                        Some(id),
                        "M006",
                        format!("invalid/reserved binding or declaration/alias shadowing: {name}"),
                        span,
                    ));
                }
                let internal = format!("{PREFIX}l_{index}_{name}");
                names.push((internal.clone(), name.into()));
                locals.insert(name.into(), internal);
            }
            let mut rewritten = declaration.source.clone();
            match &mut rewritten {
                ast::Declaration::Function(function) => {
                    for sort in function
                        .inputs
                        .iter_mut()
                        .chain(&mut function.outputs)
                        .chain(function.params.iter_mut().map(|param| &mut param.ty))
                    {
                        if let ast::InterfaceSort::Control(reference) = sort {
                            reference.0 += control_offset;
                        }
                    }
                }
                ast::Declaration::GenericWord(word) => {
                    for expression in word.inputs.iter_mut().chain(&mut word.outputs) {
                        if let ast::InterfaceExpr::Control(reference) = expression {
                            reference.0 += expression_offset;
                        }
                    }
                }
            }
            let (body, span) = match &mut rewritten {
                ast::Declaration::Function(function) => {
                    function.name = declarations[&function.name].internal_name.clone();
                    for p in &mut function.params {
                        p.name = locals[&p.name].clone();
                        shift(&mut p.span, offset);
                    }
                    (&mut function.body, &mut function.span)
                }
                ast::Declaration::GenericWord(word) => {
                    word.name = declarations[&word.name].internal_name.clone();
                    for binder in &mut word.binders {
                        if !name_ok(&binder.name, limits.language_profile)
                            || declarations.contains_key(&binder.name)
                            || unit.imports.contains_key(&binder.name)
                            || unit
                                .constructor_headers
                                .iter()
                                .any(|r| r.declaration.name == binder.name)
                        {
                            return Err(failure(
                                Some(id),
                                "M006",
                                "invalid/reserved type binder",
                                binder.span,
                            ));
                        }
                        shift(&mut binder.span, offset);
                    }
                    (&mut word.body, &mut word.span)
                }
            };
            rewrite(
                body,
                source,
                &locals,
                &declarations,
                &unit.imports,
                &all_symbols,
                RewriteTypes {
                    offset,
                    origins: &module_types,
                    constructor_origins: &constructor_origins,
                    constructors: &resolved.constructors,
                },
            )?;
            shift(span, offset);
            if let ast::Declaration::Function(function) = &rewritten
                && function.kind == FunctionKind::ExternC
                && !emitted_externs.insert(function.name.clone())
            {
                continue;
            }
            declaration_origins.push(crate::generics::DeclarationOrigin {
                resolved_name: declarations[declaration.name()].internal_name.clone(),
                source_id: id.clone(),
                original_name: declaration.name().to_owned(),
                local_ordinal,
                local_span: declaration.span(),
                virtual_span: Span::new(
                    declaration.span().start + offset,
                    declaration.span().end + offset,
                ),
            });
            resolved.declarations.push(rewritten);
            if resolved.declarations.len() > limits.frontend.max_functions {
                return Err(failure(
                    None,
                    "M900",
                    "package function budget exceeded",
                    Span::default(),
                ));
            }
        }
    }
    names.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.0.cmp(&b.0)));
    names.dedup();
    Ok(PackageResolution::Source(Box::new(ResolvedSources {
        source: resolved,
        origins,
        module_types,
        constructor_origins,
        declaration_origins,
        all_symbols,
        imports,
        names,
        original_declarations,
    })))
}

/// Re-resolve the captured CPU source graph without checking or granting execution authority.
pub(crate) fn rederive_cpu_source_program(
    sources: &[ModuleSource],
    origins: &[SourceOrigin],
    root_id: &str,
    limits: &ModuleLimits,
) -> Result<ast::SourceProgram, ModuleDiagnostic> {
    if !limits.language_profile.is_cpu() {
        return Err(failure(
            None,
            "M004",
            "CPU source rederivation requires the exact CPU profile",
            Span::default(),
        ));
    }
    let PackageResolution::Source(resolved) = resolve_package(root_id, sources, limits)? else {
        return Err(failure(
            None,
            "M004",
            "CPU source cannot use legacy module authority",
            Span::default(),
        ));
    };
    if resolved.origins.len() != origins.len()
        || !resolved
            .origins
            .iter()
            .zip(origins)
            .all(|(actual, supplied)| {
                actual.id == supplied.id
                    && actual.name == supplied.name
                    && actual.text == supplied.text
                    && actual.virtual_span == supplied.virtual_span
            })
    {
        return Err(failure(
            None,
            "M004",
            "CPU source origins differ from captured modules",
            Span::default(),
        ));
    }
    Ok(resolved.source)
}

pub fn compile_package(
    root_id: &str,
    sources: &[ModuleSource],
    limits: &ModuleLimits,
) -> Result<CheckedPackage, ModuleDiagnostic> {
    let resolved = match resolve_package(root_id, sources, limits)? {
        PackageResolution::Legacy(checked) => return Ok(*checked),
        PackageResolution::Source(resolved) => *resolved,
    };
    let ResolvedSources {
        source: resolved,
        origins,
        module_types,
        constructor_origins,
        declaration_origins,
        all_symbols,
        imports,
        names,
        original_declarations,
    } = resolved;
    let (program, source) = if matches!(
        limits.language_profile,
        check::LanguageProfile::AnnotatedGenericsExperiment0
            | check::LanguageProfile::DataTypesExperiment0
            | crate::check::LanguageProfile::ActiveVariantsExperiment0
            | crate::check::LanguageProfile::TextVariantsExperiment0
            | check::LanguageProfile::TextBytesExperiment0
            | check::LanguageProfile::TextViewsExperiment0
            | check::LanguageProfile::TextViewsVariantsExperiment0
            | check::LanguageProfile::ReturnedLoansExperiment0
            | check::LanguageProfile::SharedOwnershipExperiment0
            | check::LanguageProfile::CpuConcurrencyExperiment0
    ) {
        let resolved = crate::generics::SourceProgramOwner::new(resolved);
        let program = crate::generics::compile_source_program(
            &resolved,
            crate::generics::ModuleSourceContext {
                root_id,
                profile: limits.language_profile,
                sources,
                origins: &origins,
                declarations: &declaration_origins,
                type_origins: &module_types,
                constructor_origins: &constructor_origins,
            },
            &limits.frontend,
            &limits.generic_limits,
        );
        (
            program,
            limits.language_profile.is_cpu().then_some(resolved),
        )
    } else {
        let functions = resolved
            .declarations
            .into_iter()
            .map(|d| match d {
                ast::Declaration::Function(f) => Ok(f),
                ast::Declaration::GenericWord(w) => Err(Diagnostic::new(
                    "G001",
                    "generic declarations require the annotated generic profile",
                    w.span,
                )),
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|d| locate(&origins, &names, &d))?;
        let program = check::check_with_profile(
            ast::Program {
                functions,
                types: resolved.types,
                controls: resolved.controls,
                type_origins: resolved.type_origins,
            },
            &limits.frontend,
            limits.language_profile,
        );
        (program, None)
    };
    let mut program = program.map_err(|d| locate(&origins, &names, &d))?;
    if limits.language_profile.is_experimental() {
        let allowed = all_symbols
            .values()
            .filter(|s| s.source_id == root_id && (s.public || s.name == "main"))
            .filter(|s| program.signatures().contains_key(&s.internal_name))
            .map(|s| s.internal_name.clone())
            .collect();
        program.typed_ir = program.typed_ir.restrict_exports(&allowed);
    }
    let no_constructors = crate::constructors::Catalogue::default();
    program.source_witness = Some(
        crate::source_witness::SourceWitness::modules(
            crate::generics::ModuleSourceContext {
                root_id,
                profile: limits.language_profile,
                sources,
                origins: &origins,
                declarations: &declaration_origins,
                type_origins: &module_types,
                constructor_origins: &constructor_origins,
            },
            source
                .as_ref()
                .map(crate::generics::SourceProgramOwner::program),
            program
                .generics()
                .and_then(|p| p.constructors())
                .unwrap_or(&no_constructors),
            &program,
            limits.max_total_source_bytes,
        )
        .map_err(|d| locate(&origins, &names, &d))?,
    );
    if limits.language_profile.is_cpu() {
        program
            .bind_cpu_original_source()
            .map_err(|diagnostic| locate(&origins, &names, &diagnostic))?;
    }
    program.jit_leaf_module_origin = true;
    Ok(CheckedPackage {
        program,
        root: root_id.into(),
        sources: origins,
        symbols: all_symbols.into_values().collect(),
        imports,
        names,
        original_declarations: std::sync::Arc::new(original_declarations),
    })
}
