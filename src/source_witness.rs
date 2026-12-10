//! Exact compiler-owned input bytes. AST checking never fabricates this authority.
use crate::{CheckedProgram, Diagnostic, Span, ast, modules};
use std::sync::Arc;

// Separate logical copied metadata allowance, charged before any witness allocation.
const MAX_METADATA_BYTES: usize = 1_048_576;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SourceWitness {
    root_id: Option<String>,
    legacy_root: bool,
    units: Vec<Unit>,
    declarations: Vec<Declaration>,
    source_bytes: usize,
}
#[derive(Debug, PartialEq, Eq)]
struct Unit {
    id: Option<String>,
    name: Option<String>,
    text: Arc<str>,
    virtual_span: Span,
    routes: Vec<(String, String)>,
}
#[derive(Debug, PartialEq, Eq)]
struct Declaration {
    resolved_name: String,
    original_name: String,
    unit: usize,
    ordinal: usize,
    local_span: Span,
    virtual_span: Span,
    template: Option<u32>,
}

#[derive(Clone, Copy)]
pub(crate) struct DeclarationWitness<'a> {
    source: &'a SourceWitness,
    declaration: &'a Declaration,
}
#[derive(Clone, Copy)]
pub(crate) struct SourceUnitWitness<'a> {
    unit: &'a Unit,
}
impl SourceUnitWitness<'_> {
    pub(crate) fn text(&self) -> &str {
        &self.unit.text
    }
    pub(crate) fn source_id(&self) -> Option<&str> {
        self.unit.id.as_deref()
    }
    pub(crate) fn source_name(&self) -> Option<&str> {
        self.unit.name.as_deref()
    }
    pub(crate) fn virtual_span(&self) -> Span {
        self.unit.virtual_span
    }
    pub(crate) fn routes(&self) -> &[(String, String)] {
        &self.unit.routes
    }
}
impl DeclarationWitness<'_> {
    pub(crate) fn text(&self) -> &str {
        let span = self.declaration.local_span;
        &self.unit().text[span.start..span.end]
    }
    fn unit(&self) -> &Unit {
        &self.source.units[self.declaration.unit]
    }
    pub(crate) fn resolved_name(&self) -> &str {
        &self.declaration.resolved_name
    }
    pub(crate) fn original_name(&self) -> &str {
        &self.declaration.original_name
    }
    pub(crate) fn local_ordinal(&self) -> usize {
        self.declaration.ordinal
    }
    pub(crate) fn local_span(&self) -> Span {
        self.declaration.local_span
    }
    pub(crate) fn virtual_span(&self) -> Span {
        self.declaration.virtual_span
    }
    pub(crate) fn source_id(&self) -> Option<&str> {
        self.unit().id.as_deref()
    }
    pub(crate) fn source_name(&self) -> Option<&str> {
        self.unit().name.as_deref()
    }
    pub(crate) fn root_id(&self) -> Option<&str> {
        self.source.root_id.as_deref()
    }
    pub(crate) fn unit_routes(&self) -> &[(String, String)] {
        &self.unit().routes
    }
    pub(crate) fn template_id(&self) -> Option<u32> {
        self.declaration.template
    }
}

fn invalid(span: Span) -> Diagnostic {
    Diagnostic::new(
        "S001",
        "source witness does not match original UTF-8 source extent",
        span,
    )
}
fn budget_error() -> Diagnostic {
    Diagnostic::new(
        "S900",
        "source witness copy budget exceeded",
        Span::default(),
    )
}
fn charge(total: &mut usize, bytes: usize, cap: usize) -> Result<(), Diagnostic> {
    *total = total
        .checked_add(bytes)
        .filter(|n| *n <= cap)
        .ok_or_else(budget_error)?;
    Ok(())
}
fn validate_span(
    text: &str,
    local: Span,
    virtual_span: Span,
    extent: Span,
) -> Result<(), Diagnostic> {
    if local.start > local.end
        || text.get(local.start..local.end).is_none()
        || extent.end.checked_sub(extent.start) != Some(text.len())
        || virtual_span.start.checked_sub(extent.start) != Some(local.start)
        || virtual_span.end.checked_sub(extent.start) != Some(local.end)
    {
        return Err(invalid(virtual_span));
    }
    Ok(())
}
fn declaration_size(name: &str, original: &str) -> Result<usize, Diagnostic> {
    128usize
        .checked_add(name.len())
        .and_then(|n| n.checked_add(original.len()))
        .ok_or_else(budget_error)
}

// Relationship metadata cannot acquire source authority from an unsupported tag,
// even when the supplied source spans and nominal descriptors are genuine.
fn validate_source_result_paths(source: &ast::SourceProgram) -> Result<(), Diagnostic> {
    if !source.profile.is_cpu()
        && (!source.controls.is_empty() || !source.control_expressions.is_empty())
    {
        return Err(invalid(Span::default()));
    }
    let mut work = 0;
    for declaration in &source.declarations {
        let (loans, span) = match declaration {
            ast::Declaration::Function(function) => (&function.result_loans, function.span),
            ast::Declaration::GenericWord(word) => (&word.result_loans, word.span),
        };
        charge(&mut work, loans.len().saturating_add(1), 16_000_000)?;
        for loan in loans.iter().flatten() {
            charge(&mut work, loan.path.len(), 16_000_000)?;
            if loan.path.len() >= 128 {
                return Err(invalid(span));
            }
            for step in &loan.path {
                if !matches!(step, ast::LoanPathStep::RecordField(_))
                    && !(source.profile.is_shared() || source.profile.is_cpu())
                {
                    return Err(invalid(span));
                }
            }
        }
    }
    if !source.profile.is_cpu() {
        let mut pending = Vec::new();
        for declaration in &source.declarations {
            pending.push(match declaration {
                ast::Declaration::Function(function) => &function.body,
                ast::Declaration::GenericWord(word) => &word.body,
            });
        }
        while let Some(body) = pending.pop() {
            for node in body {
                charge(&mut work, 1, 16_000_000)?;
                match &node.kind {
                    ast::NodeKind::Cpu(_) => return Err(invalid(node.span)),
                    ast::NodeKind::If {
                        then_body,
                        else_body,
                    }
                    | ast::NodeKind::SharedMatch {
                        success_body: then_body,
                        failure_body: else_body,
                        ..
                    } => {
                        pending.extend([then_body, else_body]);
                    }
                    ast::NodeKind::While { condition, body } => pending.extend([condition, body]),
                    ast::NodeKind::VariantMatch { arms, .. }
                    | ast::NodeKind::VariantMatchExpr { arms, .. } => {
                        pending.extend(arms.iter().map(|(_, body)| body));
                    }
                    ast::NodeKind::OctetWith { body, .. }
                    | ast::NodeKind::FieldWith { body, .. }
                    | ast::NodeKind::FieldWithExpr { body, .. } => pending.push(body),
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

fn record_header_matches(text: &str, name: &str) -> bool {
    let Some(mut rest) = text.strip_prefix("record") else {
        return false;
    };
    if !rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '#') {
        return false;
    }
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
        if !rest.starts_with('#') {
            break;
        }
        let Some(end) = rest.find(['\r', '\n']) else {
            return false;
        };
        rest = &rest[end..];
    }
    let end = rest
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(rest.len());
    &rest[..end] == name
}

/// Re-derive type provenance from original units, never from visibility flags
/// or raw descriptors alone. Function and type ordinals are separate namespaces.
fn validate_module_types(
    sources: &[modules::ModuleSource],
    units: &[modules::SourceOrigin],
    origins: &[modules::ModuleTypeOrigin],
    checked: &CheckedProgram,
    metadata: &mut usize,
) -> Result<(), Diagnostic> {
    use crate::type_context::{RawTypeTable, TypeDefinition};
    use std::collections::BTreeMap;
    let table = &checked.program().types;
    if !checked.profile().is_data() {
        return if origins.is_empty() {
            Ok(())
        } else {
            Err(invalid(Span::default()))
        };
    }
    let primitive = RawTypeTable::legacy();
    if !table.types.starts_with(&primitive.types)
        || table.types.len() != 6 + origins.len()
        || checked.program().type_origins.len() != origins.len()
    {
        return Err(invalid(Span::default()));
    }
    // Admit copied metadata before tokenization or record collection.
    for d in origins {
        charge(
            metadata,
            declaration_size(&d.resolved_name, &d.original_name)?,
            MAX_METADATA_BYTES,
        )?;
        charge(
            metadata,
            d.source_id.len() + d.field_public.len(),
            MAX_METADATA_BYTES,
        )?;
        for f in &d.fields {
            charge(metadata, 128, MAX_METADATA_BYTES)?;
            charge(metadata, f.name.len(), MAX_METADATA_BYTES)?;
            charge(metadata, f.type_name.len(), MAX_METADATA_BYTES)?;
        }
    }
    let mut headers = BTreeMap::new();
    let mut records = BTreeMap::new();
    let mut digests = BTreeMap::new();
    let mut total_tokens = 0usize;
    for unit in units {
        let source = sources
            .iter()
            .find(|s| s.id == unit.id)
            .ok_or_else(|| invalid(unit.virtual_span))?;
        let frontend = crate::Limits {
            max_source_bytes: source.text.len(),
            max_tokens: 100_000usize.saturating_sub(total_tokens),
            max_depth: 256,
            max_steps: 16_000_000,
            ..Default::default()
        };
        let limits = modules::ModuleLimits {
            frontend: frontend.clone(),
            language_profile: checked.profile(),
            ..Default::default()
        };
        let tokens =
            crate::lexer::lex(&source.text, &frontend).map_err(|_| invalid(unit.virtual_span))?;
        total_tokens += tokens.len();
        let (cursor, imports) = modules::parse_header(source, &tokens, &limits)
            .map_err(|_| invalid(unit.virtual_span))?;
        let declarations =
            crate::parser::collect_module_type_declarations(&tokens[cursor..], &frontend)
                .map_err(|_| invalid(unit.virtual_span))?;
        headers.insert(unit.id.as_str(), imports);
        records.insert(unit.id.as_str(), declarations);
        digests.insert(
            unit.id.as_str(),
            crate::digest::sha256_bytes(unit.text.as_bytes()),
        );
    }
    if records.values().map(Vec::len).sum::<usize>() != origins.len() {
        return Err(invalid(Span::default()));
    }
    let mut catalog = BTreeMap::new();
    for (index, d) in origins.iter().enumerate() {
        let unit_index = units
            .iter()
            .position(|u| u.id == d.source_id)
            .ok_or_else(|| invalid(d.virtual_span))?;
        let unit = &units[unit_index];
        validate_span(&unit.text, d.local_span, d.virtual_span, unit.virtual_span)?;
        let record = records[unit.id.as_str()]
            .get(d.local_ordinal)
            .ok_or_else(|| invalid(d.virtual_span))?;
        let ast_origin = &checked.program().type_origins[index];
        let ast::Type::Defined(type_index) = d.ty else {
            return Err(invalid(d.virtual_span));
        };
        let Some(TypeDefinition::Record { identity, fields }) = table.types.get(type_index) else {
            return Err(invalid(d.virtual_span));
        };
        if type_index != 6 + index
            || d.resolved_name != format!("__km_t_{unit_index}_{}", record.name)
            || d.original_name != record.name
            || d.local_span != record.span
            || d.public != record.public
            || d.fields.len() != record.fields.len()
            || d.field_public.len() != record.fields.len()
            || fields.len() != record.fields.len()
            || ast_origin.name != d.original_name
            || ast_origin.ty != d.ty
            || ast_origin.span != d.virtual_span
            || identity.source_digest != digests[unit.id.as_str()]
            || identity.declaration != d.original_name
            || !identity.arguments.is_empty()
            || catalog
                .insert(
                    (unit.id.as_str(), d.original_name.as_str()),
                    (type_index, d.public),
                )
                .is_some()
        {
            return Err(invalid(d.virtual_span));
        }
        for (i, (actual, supplied)) in record.fields.iter().zip(&d.fields).enumerate() {
            if actual.name != supplied.name
                || actual.name_span != supplied.name_span
                || actual.type_name != supplied.type_name
                || actual.type_span != supplied.type_span
                || actual.span != supplied.span
                || actual.public != supplied.public
                || d.field_public[i] != actual.public
                || fields[i].name != actual.name
            {
                return Err(invalid(d.virtual_span));
            }
        }
    }
    for d in origins {
        let ast::Type::Defined(index) = d.ty else {
            unreachable!()
        };
        let TypeDefinition::Record { fields, .. } = &table.types[index] else {
            unreachable!()
        };
        for (actual, field) in d.fields.iter().zip(fields) {
            let resolved = match actual.type_name.as_str() {
                "i64" => Some(0),
                "i32" => Some(1),
                "bool" => Some(2),
                "f32" => Some(3),
                "f64" => Some(4),
                "Buffer<i64>" => Some(5),
                "Text" | "Bytes" => table.types.iter().position(|definition| {
                    matches!(
                        (definition, actual.type_name.as_str()),
                        (TypeDefinition::OwnedText, "Text") | (TypeDefinition::OwnedBytes, "Bytes")
                    )
                }),
                name => {
                    let target = if let Some((alias, name)) = name.split_once('.') {
                        headers[d.source_id.as_str()].get(alias).and_then(|i| {
                            catalog
                                .get(&(i.target_id.as_str(), name))
                                .filter(|(_, public)| *public)
                        })
                    } else {
                        catalog.get(&(d.source_id.as_str(), name))
                    };
                    target.map(|(index, _)| *index)
                }
            };
            if resolved != Some(field.ty)
                || actual.public
                    && field
                        .ty
                        .checked_sub(
                            origins
                                .first()
                                .and_then(|origin| {
                                    if let ast::Type::Defined(index) = origin.ty {
                                        Some(index)
                                    } else {
                                        None
                                    }
                                })
                                .unwrap_or(6),
                        )
                        .and_then(|index| origins.get(index))
                        .is_some_and(|other| !other.public)
            {
                return Err(invalid(d.virtual_span));
            }
        }
    }
    Ok(())
}

fn constructor_catalogues_match(
    actual: &crate::constructors::Catalogue,
    supplied: &crate::constructors::Catalogue,
) -> Result<(), Diagnostic> {
    if actual.declarations.len() != supplied.declarations.len() {
        return Err(invalid(Span::default()));
    }
    let mut work = 0usize;
    for (a, b) in actual.declarations.iter().zip(&supplied.declarations) {
        if a.tagged_union != b.tagged_union
            || a.name != b.name
            || a.source_digest != b.source_digest
            || a.binders != b.binders
            || a.span != b.span
            || a.public != b.public
            || a.fields.len() != b.fields.len()
        {
            return Err(invalid(b.span));
        }
        for (af, bf) in a.fields.iter().zip(&b.fields) {
            if af.name != bf.name
                || af.span != bf.span
                || af.name_span != bf.name_span
                || af.type_span != bf.type_span
                || af.public != bf.public
            {
                return Err(invalid(bf.span));
            }
            let mut pending = vec![(af.expression, bf.expression)];
            let mut seen = std::collections::BTreeSet::new();
            while let Some((left, right)) = pending.pop() {
                work = work.saturating_add(1);
                if work > 16_000_000 || pending.len() > 65_536 {
                    return Err(budget_error());
                }
                match (left, right) {
                    (ast::TypeExpr::Ground(a), ast::TypeExpr::Ground(b)) if a == b => {}
                    (ast::TypeExpr::Parameter(a), ast::TypeExpr::Parameter(b)) if a == b => {}
                    (ast::TypeExpr::Application(a), ast::TypeExpr::Application(b)) => {
                        if !seen.insert((a, b)) {
                            continue;
                        }
                        let a = actual
                            .applications
                            .get(a)
                            .ok_or_else(|| invalid(af.type_span))?;
                        let b = supplied
                            .applications
                            .get(b)
                            .ok_or_else(|| invalid(bf.type_span))?;
                        if a.target != b.target
                            || a.arguments.len() != b.arguments.len()
                            || a.span != b.span
                        {
                            return Err(invalid(b.span));
                        }
                        pending
                            .extend(a.arguments.iter().copied().zip(b.arguments.iter().copied()));
                    }
                    _ => return Err(invalid(bf.type_span)),
                }
            }
        }
    }
    Ok(())
}

fn charge_constructors(
    catalogue: &crate::constructors::Catalogue,
    metadata: &mut usize,
) -> Result<(), Diagnostic> {
    for declaration in &catalogue.declarations {
        charge(metadata, 256 + declaration.name.len(), MAX_METADATA_BYTES)?;
        for binder in &declaration.binders {
            charge(metadata, 128 + binder.name.len(), MAX_METADATA_BYTES)?;
        }
        for field in &declaration.fields {
            charge(metadata, 128 + field.name.len(), MAX_METADATA_BYTES)?;
        }
    }
    for app in &catalogue.applications {
        charge(
            metadata,
            64 + app.arguments.len().saturating_mul(16),
            MAX_METADATA_BYTES,
        )?;
    }
    for instance in &catalogue.instances {
        charge(
            metadata,
            64 + instance.arguments.len().saturating_mul(16),
            MAX_METADATA_BYTES,
        )?;
    }
    Ok(())
}

fn validate_module_constructors(
    sources: &[modules::ModuleSource],
    units: &[modules::SourceOrigin],
    type_origins: &[modules::ModuleTypeOrigin],
    origins: &[modules::ModuleConstructorOrigin],
    constructors: &crate::constructors::Catalogue,
    checked: &CheckedProgram,
    metadata: &mut usize,
) -> Result<(), Diagnostic> {
    charge_constructors(constructors, metadata)?;
    for origin in origins {
        let unit = units
            .iter()
            .find(|unit| unit.id == origin.source_id)
            .ok_or_else(|| invalid(origin.virtual_span))?;
        validate_span(
            &unit.text,
            origin.local_span,
            origin.virtual_span,
            unit.virtual_span,
        )?;
        charge(
            metadata,
            declaration_size(&origin.resolved_name, &origin.original_name)?,
            MAX_METADATA_BYTES,
        )?;
        charge(metadata, origin.source_id.len(), MAX_METADATA_BYTES)?;
    }
    let limits = modules::ModuleLimits {
        language_profile: checked.profile(),
        frontend: crate::Limits {
            max_source_bytes: units.iter().map(|u| u.text.len()).max().unwrap_or(0),
            max_tokens: 100_000,
            max_depth: 256,
            max_steps: 16_000_000,
            ..Default::default()
        },
        ..Default::default()
    };
    let (actual_table, actual_types, actual_origins, actual, _) =
        modules::rederive_module_constructors(sources, units, &limits)
            .map_err(|_| invalid(Span::default()))?;
    if origins != actual_origins
        || !checked
            .program()
            .types
            .types
            .starts_with(&actual_table.types)
    {
        return Err(invalid(Span::default()));
    }
    if type_origins.len() != actual_types.len()
        || checked.program().type_origins.len() != actual_types.len()
    {
        return Err(invalid(Span::default()));
    }
    for ((a, b), raw) in actual_types
        .iter()
        .zip(type_origins)
        .zip(&checked.program().type_origins)
    {
        if a.source_id != b.source_id
            || a.original_name != b.original_name
            || a.resolved_name != b.resolved_name
            || a.local_ordinal != b.local_ordinal
            || a.local_span != b.local_span
            || a.virtual_span != b.virtual_span
            || a.ty != b.ty
            || a.public != b.public
            || a.field_public != b.field_public
            || a.fields.len() != b.fields.len()
            || raw.name != a.original_name
            || raw.span != a.virtual_span
            || raw.ty != a.ty
        {
            return Err(invalid(b.virtual_span));
        }
        for (a, b) in a.fields.iter().zip(&b.fields) {
            if a.name != b.name
                || a.name_span != b.name_span
                || a.type_name != b.type_name
                || a.type_span != b.type_span
                || a.span != b.span
                || a.public != b.public
            {
                return Err(invalid(b.span));
            }
        }
    }
    constructor_catalogues_match(&actual, constructors)?;
    if !constructors.applications.starts_with(&actual.applications)
        || !constructors.instances.starts_with(&actual.instances)
    {
        return Err(invalid(Span::default()));
    }
    let context = checked.type_context();
    if context.len() != checked.program().types.types.len() {
        return Err(invalid(Span::default()));
    }
    for (index, definition) in checked.program().types.types.iter().enumerate() {
        let ty = context
            .ground_type(index)
            .map_err(|_| invalid(Span::default()))?;
        if context
            .definition_of(ty)
            .map_err(|_| invalid(Span::default()))?
            != definition
        {
            return Err(invalid(Span::default()));
        }
    }
    constructors
        .validate_instances(&checked.program().types, &limits.frontend)
        .map_err(|_| invalid(Span::default()))?;
    Ok(())
}

impl SourceWitness {
    pub(crate) fn root_id(&self) -> Option<&str> {
        self.root_id.as_deref()
    }
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    pub(crate) fn is_legacy_root(&self) -> bool {
        self.legacy_root
    }
    pub(crate) fn raw_sources(&self) -> impl Iterator<Item = SourceUnitWitness<'_>> {
        self.units.iter().map(|unit| SourceUnitWitness { unit })
    }
    pub(crate) fn legacy_module(
        root: &modules::ModuleSource,
        original: &Self,
        cap: usize,
    ) -> Result<Arc<Self>, Diagnostic> {
        if original.root_id.is_some()
            || original.units.len() != 1
            || original.units[0].text.as_ref() != root.text
        {
            return Err(invalid(Span::default()));
        }
        let mut source_bytes = 0;
        charge(&mut source_bytes, root.text.len(), cap)?;
        let mut metadata = 384;
        charge(&mut metadata, root.id.len(), MAX_METADATA_BYTES)?;
        charge(&mut metadata, root.id.len(), MAX_METADATA_BYTES)?;
        charge(&mut metadata, root.name.len(), MAX_METADATA_BYTES)?;
        for d in &original.declarations {
            charge(
                &mut metadata,
                declaration_size(&d.resolved_name, &d.original_name)?,
                MAX_METADATA_BYTES,
            )?;
        }
        for (path, target) in &root.imports {
            charge(&mut metadata, 64, MAX_METADATA_BYTES)?;
            charge(&mut metadata, path.len(), MAX_METADATA_BYTES)?;
            charge(&mut metadata, target.len(), MAX_METADATA_BYTES)?;
        }
        Ok(Arc::new(Self {
            root_id: Some(root.id.clone()),
            legacy_root: true,
            units: vec![Unit {
                id: Some(root.id.clone()),
                name: Some(root.name.clone()),
                text: original.units[0].text.clone(),
                virtual_span: original.units[0].virtual_span,
                routes: root
                    .imports
                    .iter()
                    .map(|(a, b)| (a.clone(), b.clone()))
                    .collect(),
            }],
            declarations: original
                .declarations
                .iter()
                .map(|d| Declaration {
                    resolved_name: d.resolved_name.clone(),
                    original_name: d.original_name.clone(),
                    unit: 0,
                    ordinal: d.ordinal,
                    local_span: d.local_span,
                    virtual_span: d.virtual_span,
                    template: d.template,
                })
                .collect(),
            source_bytes,
        }))
    }
    pub(crate) fn source_bytes(&self) -> usize {
        self.source_bytes
    }
    pub(crate) fn declaration(&self, name: &str) -> Option<DeclarationWitness<'_>> {
        self.declarations
            .iter()
            .find(|d| d.resolved_name == name)
            .map(|declaration| DeclarationWitness {
                source: self,
                declaration,
            })
    }
    pub(crate) fn generic_declaration(&self, id: u32) -> Option<DeclarationWitness<'_>> {
        self.declarations
            .iter()
            .find(|d| d.template == Some(id))
            .map(|declaration| DeclarationWitness {
                source: self,
                declaration,
            })
    }
    pub(crate) fn standalone_program(
        text: &str,
        checked: &CheckedProgram,
        cap: usize,
    ) -> Result<Arc<Self>, Diagnostic> {
        if checked.profile().is_cpu() || !checked.program().controls.is_empty() {
            return Err(invalid(Span::default()));
        }
        Self::standalone_with_types(
            text,
            checked
                .program()
                .functions
                .iter()
                .enumerate()
                .map(|(i, f)| (i, f.name.as_str(), f.span, None)),
            &checked.program().type_origins,
            &checked.program().types,
            cap,
        )
    }
    pub(crate) fn standalone_generic(
        text: &str,
        source: &ast::SourceProgram,
        cap: usize,
    ) -> Result<Arc<Self>, Diagnostic> {
        if source.profile.is_cpu() {
            return Self::standalone_generic_with_constructors(
                text,
                source,
                &source.constructors,
                &source.types,
                cap,
            );
        }
        validate_source_result_paths(source)?;
        Self::standalone_with_types(
            text,
            source
                .declarations
                .iter()
                .enumerate()
                .map(|(i, d)| match d {
                    ast::Declaration::Function(f) => (i, f.name.as_str(), f.span, None),
                    ast::Declaration::GenericWord(w) => {
                        (i, w.name.as_str(), w.span, Some(i as u32))
                    }
                }),
            &source.type_origins,
            &source.types,
            cap,
        )
    }
    pub(crate) fn standalone_generic_with_constructors(
        text: &str,
        source: &ast::SourceProgram,
        constructors: &crate::constructors::Catalogue,
        types: &crate::type_context::RawTypeTable,
        cap: usize,
    ) -> Result<Arc<Self>, Diagnostic> {
        if types.types.len() > 65_536 || source.types.types.len() > 65_536 {
            return Err(budget_error());
        }
        let mut source_bytes = 0;
        charge(&mut source_bytes, text.len(), cap)?;
        let scan_work = types
            .types
            .len()
            .checked_add(source.types.types.len())
            .ok_or_else(budget_error)?;
        // Raw semantic validity and supplied digests do not authenticate source families.
        if !(source.profile.is_shared() || source.profile.is_cpu())
            && (types
                .types
                .iter()
                .any(crate::type_context::TypeDefinition::is_shared_descriptor)
                || source
                    .types
                    .types
                    .iter()
                    .any(crate::type_context::TypeDefinition::is_shared_descriptor))
        {
            return Err(invalid(Span::default()));
        }
        if constructors.declarations.is_empty()
            && !(source.profile.is_shared() || source.profile.is_cpu())
        {
            return Self::standalone_generic(text, source, cap);
        }
        validate_source_result_paths(source)?;
        let mut metadata = 256;
        charge_constructors(constructors, &mut metadata)?;
        charge(
            &mut metadata,
            source.controls.len().saturating_mul(128),
            MAX_METADATA_BYTES,
        )?;
        charge(
            &mut metadata,
            source.control_expressions.len().saturating_mul(128),
            MAX_METADATA_BYTES,
        )?;
        for control in &source.controls {
            if let ast::ControlType::Task(worker)
            | ast::ControlType::TaskSpawn(worker)
            | ast::ControlType::TaskOutcome(worker) = control
            {
                charge(
                    &mut metadata,
                    worker
                        .callee
                        .len()
                        .saturating_add(worker.type_arguments.len().saturating_mul(16)),
                    MAX_METADATA_BYTES,
                )?;
            }
        }
        for control in &source.control_expressions {
            if let ast::ControlExpr::Task(worker)
            | ast::ControlExpr::TaskSpawn(worker)
            | ast::ControlExpr::TaskOutcome(worker) = control
            {
                charge(
                    &mut metadata,
                    worker
                        .callee
                        .len()
                        .saturating_add(worker.type_arguments.len().saturating_mul(16)),
                    MAX_METADATA_BYTES,
                )?;
            }
        }
        let limits = crate::Limits {
            max_source_bytes: text.len(),
            max_tokens: 100_000,
            max_depth: 256,
            max_steps: 16_000_000usize
                .checked_sub(scan_work)
                .ok_or_else(budget_error)?,
            ..Default::default()
        };
        let tokens = crate::lexer::lex(text, &limits).map_err(|_| invalid(Span::default()))?;
        let reparsed = crate::parser::parse_source_with_identity(
            &tokens,
            &limits,
            source.profile,
            crate::digest::sha256_bytes(text.as_bytes()),
        )
        .map_err(|_| invalid(Span::default()))?;
        if source.declarations != reparsed.declarations
            || source.controls != reparsed.controls
            || source.control_expressions != reparsed.control_expressions
            || source.types != reparsed.types
        {
            return Err(invalid(Span::default()));
        }
        constructor_catalogues_match(&reparsed.constructors, &source.constructors)?;
        constructor_catalogues_match(&reparsed.constructors, constructors)?;
        if source.constructors.applications != reparsed.constructors.applications
            || source.constructors.instances != reparsed.constructors.instances
            || !constructors
                .applications
                .starts_with(&reparsed.constructors.applications)
            || !constructors
                .instances
                .starts_with(&reparsed.constructors.instances)
        {
            return Err(invalid(Span::default()));
        }
        if source.type_origins != reparsed.type_origins {
            return Err(invalid(Span::default()));
        }
        constructors
            .validate_instances(types, &limits)
            .map_err(|_| invalid(Span::default()))?;
        let extent = Span::new(0, text.len());
        let mut declarations = Vec::new();
        for (ordinal, declaration) in source.declarations.iter().enumerate() {
            let (name, span, template) = match declaration {
                ast::Declaration::Function(f) => (f.name.as_str(), f.span, None),
                ast::Declaration::GenericWord(w) => (w.name.as_str(), w.span, Some(ordinal as u32)),
            };
            validate_span(text, span, span, extent)?;
            charge(
                &mut metadata,
                declaration_size(name, name)?,
                MAX_METADATA_BYTES,
            )?;
            declarations.push(Declaration {
                resolved_name: name.into(),
                original_name: name.into(),
                unit: 0,
                ordinal,
                local_span: span,
                virtual_span: span,
                template,
            });
        }
        for (ordinal, declaration) in reparsed.constructors.declarations.iter().enumerate() {
            validate_span(text, declaration.span, declaration.span, extent)?;
            charge(
                &mut metadata,
                declaration_size(&declaration.name, &declaration.name)?,
                MAX_METADATA_BYTES,
            )?;
            declarations.push(Declaration {
                resolved_name: format!("record {}", declaration.name),
                original_name: declaration.name.clone(),
                unit: 0,
                ordinal,
                local_span: declaration.span,
                virtual_span: declaration.span,
                template: None,
            });
        }
        Ok(Arc::new(Self {
            root_id: None,
            legacy_root: false,
            units: vec![Unit {
                id: None,
                name: None,
                text: Arc::from(text),
                virtual_span: extent,
                routes: vec![],
            }],
            declarations,
            source_bytes,
        }))
    }
    #[cfg(test)]
    fn standalone<'a>(
        text: &str,
        declarations: impl Iterator<Item = (usize, &'a str, Span, Option<u32>)> + Clone,
        cap: usize,
    ) -> Result<Arc<Self>, Diagnostic> {
        Self::standalone_with_types(
            text,
            declarations,
            &[],
            &crate::type_context::RawTypeTable::legacy(),
            cap,
        )
    }
    fn standalone_with_types<'a>(
        text: &str,
        declarations: impl Iterator<Item = (usize, &'a str, Span, Option<u32>)> + Clone,
        type_origins: &[ast::TypeDeclarationOrigin],
        types: &crate::type_context::RawTypeTable,
        cap: usize,
    ) -> Result<Arc<Self>, Diagnostic> {
        // Descriptor visits have a separate bound; they do not copy witness metadata.
        if types.types.len() > 65_536 {
            return Err(budget_error());
        }
        let mut source_bytes = 0;
        charge(&mut source_bytes, text.len(), cap)?;
        // This witness authenticates current source declarations, not raw shared descriptors.
        if types
            .types
            .iter()
            .any(crate::type_context::TypeDefinition::is_shared_descriptor)
        {
            return Err(invalid(Span::default()));
        }
        let mut metadata = 256;
        let extent = Span::new(0, text.len());
        for (_, name, span, _) in declarations.clone() {
            validate_span(text, span, span, extent)?;
            charge(
                &mut metadata,
                declaration_size(name, name)?,
                MAX_METADATA_BYTES,
            )?;
        }
        let digest = crate::digest::sha256_bytes(text.as_bytes());
        let mut previous_end = 0;
        if types
            .types
            .iter()
            .filter(|t| matches!(t, crate::type_context::TypeDefinition::Record { .. }))
            .count()
            != type_origins.len()
        {
            return Err(invalid(extent));
        }
        for origin in type_origins {
            validate_span(text, origin.span, origin.span, extent)?;
            if origin.span.start < previous_end || !crate::parser::valid_identifier(&origin.name) {
                return Err(invalid(origin.span));
            }
            previous_end = origin.span.end;
            let ast::Type::Defined(index) = origin.ty else {
                return Err(invalid(origin.span));
            };
            let Some(crate::type_context::TypeDefinition::Record { identity, .. }) =
                types.types.get(index)
            else {
                return Err(invalid(origin.span));
            };
            if identity.source_digest != digest
                || identity.declaration != origin.name
                || !record_header_matches(&text[origin.span.start..origin.span.end], &origin.name)
            {
                return Err(invalid(origin.span));
            }
            let size = origin
                .name
                .len()
                .checked_mul(2)
                .and_then(|n| n.checked_add(135))
                .ok_or_else(budget_error)?;
            charge(&mut metadata, size, MAX_METADATA_BYTES)?;
        }
        // Every size/span is admitted before Arc/String/Vec copies begin.
        Ok(Arc::new(Self {
            root_id: None,
            legacy_root: false,
            units: vec![Unit {
                id: None,
                name: None,
                text: Arc::from(text),
                virtual_span: extent,
                routes: vec![],
            }],
            declarations: declarations
                .map(|(ordinal, name, span, template)| Declaration {
                    resolved_name: name.into(),
                    original_name: name.into(),
                    unit: 0,
                    ordinal,
                    local_span: span,
                    virtual_span: span,
                    template,
                })
                .chain(
                    type_origins
                        .iter()
                        .enumerate()
                        .map(|(ordinal, origin)| Declaration {
                            resolved_name: format!("record {}", origin.name),
                            original_name: origin.name.clone(),
                            unit: 0,
                            ordinal,
                            local_span: origin.span,
                            virtual_span: origin.span,
                            template: None,
                        }),
                )
                .collect(),
            source_bytes,
        }))
    }
    pub(crate) fn modules(
        context: crate::generics::ModuleSourceContext<'_>,
        source: Option<&ast::SourceProgram>,
        constructors: &crate::constructors::Catalogue,
        checked: &CheckedProgram,
        cap: usize,
    ) -> Result<Arc<Self>, Diagnostic> {
        if checked.type_context().has_shared_descriptors()
            && !(checked.profile().is_shared() || checked.profile().is_cpu())
        {
            return Err(invalid(Span::default()));
        }
        let crate::generics::ModuleSourceContext {
            root_id,
            sources,
            origins,
            declarations,
            type_origins,
            constructor_origins,
            profile,
        } = context;
        if profile != checked.profile() {
            return Err(invalid(Span::default()));
        }
        if sources.is_empty()
            || sources.len() > 64
            || sources.len() != origins.len()
            || !sources.iter().any(|s| s.id == root_id)
        {
            return Err(invalid(Span::default()));
        }
        let mut metadata = 256;
        let mut source_bytes = 0;
        charge(&mut metadata, root_id.len(), MAX_METADATA_BYTES)?;
        for (index, origin) in origins.iter().enumerate() {
            let source = sources
                .iter()
                .find(|s| s.id == origin.id)
                .ok_or_else(|| invalid(origin.virtual_span))?;
            if source.name != origin.name
                || source.text != origin.text
                || origins[..index].iter().any(|s| s.id == origin.id)
                || origin
                    .virtual_span
                    .end
                    .checked_sub(origin.virtual_span.start)
                    != Some(source.text.len())
                || (index > 0
                    && origins[index - 1].virtual_span.end.checked_add(1)
                        != Some(origin.virtual_span.start))
            {
                return Err(invalid(origin.virtual_span));
            }
            charge(&mut source_bytes, source.text.len(), cap)?;
            charge(&mut metadata, 128, MAX_METADATA_BYTES)?;
            charge(&mut metadata, source.id.len(), MAX_METADATA_BYTES)?;
            charge(&mut metadata, source.name.len(), MAX_METADATA_BYTES)?;
            for (path, target) in &source.imports {
                charge(&mut metadata, 64, MAX_METADATA_BYTES)?;
                charge(&mut metadata, path.len(), MAX_METADATA_BYTES)?;
                charge(&mut metadata, target.len(), MAX_METADATA_BYTES)?;
            }
        }
        for (index, d) in declarations.iter().enumerate() {
            let unit = origins
                .iter()
                .find(|u| u.id == d.source_id)
                .ok_or_else(|| invalid(d.virtual_span))?;
            validate_span(&unit.text, d.local_span, d.virtual_span, unit.virtual_span)?;
            let function = checked
                .program()
                .functions
                .iter()
                .any(|f| f.name == d.resolved_name && f.span == d.virtual_span);
            let template = checked.generics().is_some_and(|p| {
                p.templates()
                    .iter()
                    .any(|t| t.name() == d.resolved_name && t.span() == d.virtual_span)
            });
            if (!function && !template)
                || declarations[..index].iter().any(|prior| {
                    prior.resolved_name == d.resolved_name
                        || (prior.source_id == d.source_id
                            && prior.local_ordinal == d.local_ordinal)
                })
            {
                return Err(invalid(d.virtual_span));
            }
            charge(
                &mut metadata,
                declaration_size(&d.resolved_name, &d.original_name)?,
                MAX_METADATA_BYTES,
            )?;
        }
        if profile.is_cpu() {
            let source = source.ok_or_else(|| invalid(Span::default()))?;
            let limits = modules::ModuleLimits {
                language_profile: profile,
                max_total_source_bytes: cap,
                frontend: crate::Limits {
                    max_source_bytes: cap,
                    max_tokens: 100_000,
                    max_depth: 256,
                    max_steps: 16_000_000,
                    ..Default::default()
                },
                ..Default::default()
            };
            let reparsed = modules::rederive_cpu_source_program(sources, origins, root_id, &limits)
                .map_err(|_| invalid(Span::default()))?;
            if source != &reparsed
                || !checked.program().controls.starts_with(&source.controls)
                || !checked
                    .program()
                    .types
                    .types
                    .starts_with(&source.types.types)
            {
                return Err(invalid(Span::default()));
            }
            let provenance = checked.generics().ok_or_else(|| invalid(Span::default()))?;
            if provenance.source_controls() != source.controls.as_slice()
                || provenance.control_expressions() != source.control_expressions.as_slice()
            {
                return Err(invalid(Span::default()));
            }
            validate_source_result_paths(source)?;
            charge_constructors(constructors, &mut metadata)?;
            constructor_catalogues_match(&reparsed.constructors, constructors)?;
            if !constructors
                .applications
                .starts_with(&reparsed.constructors.applications)
                || !constructors
                    .instances
                    .starts_with(&reparsed.constructors.instances)
            {
                return Err(invalid(Span::default()));
            }
            constructors
                .validate_instances(&checked.program().types, &limits.frontend)
                .map_err(|_| invalid(Span::default()))?;
        } else if constructors.declarations.is_empty()
            && !checked.program().types.types.iter().any(|definition| {
                matches!(
                    definition,
                    crate::type_context::TypeDefinition::OwnedText
                        | crate::type_context::TypeDefinition::OwnedBytes
                )
            })
        {
            if !constructor_origins.is_empty() {
                return Err(invalid(Span::default()));
            }
            validate_module_types(sources, origins, type_origins, checked, &mut metadata)?;
        } else {
            validate_module_constructors(
                sources,
                origins,
                type_origins,
                constructor_origins,
                constructors,
                checked,
                &mut metadata,
            )?;
        }
        Ok(Arc::new(Self {
            root_id: Some(root_id.into()),
            legacy_root: false,
            units: origins
                .iter()
                .map(|origin| {
                    let source = sources
                        .iter()
                        .find(|s| s.id == origin.id)
                        .expect("admitted source");
                    Unit {
                        id: Some(source.id.clone()),
                        name: Some(source.name.clone()),
                        text: Arc::from(source.text.as_str()),
                        virtual_span: origin.virtual_span,
                        routes: source
                            .imports
                            .iter()
                            .map(|(a, b)| (a.clone(), b.clone()))
                            .collect(),
                    }
                })
                .collect(),
            declarations: declarations
                .iter()
                .map(|d| Declaration {
                    resolved_name: d.resolved_name.clone(),
                    original_name: d.original_name.clone(),
                    unit: origins
                        .iter()
                        .position(|u| u.id == d.source_id)
                        .expect("admitted origin"),
                    ordinal: d.local_ordinal,
                    local_span: d.local_span,
                    virtual_span: d.virtual_span,
                    template: checked.generics().and_then(|p| {
                        p.templates()
                            .iter()
                            .find(|t| t.name() == d.resolved_name)
                            .map(|t| t.declaration())
                    }),
                })
                .chain(constructor_origins.iter().map(|d| {
                    Declaration {
                        resolved_name: format!("record {}", d.resolved_name),
                        original_name: d.original_name.clone(),
                        unit: origins
                            .iter()
                            .position(|u| u.id == d.source_id)
                            .expect("admitted type origin"),
                        ordinal: d.local_ordinal,
                        local_span: d.local_span,
                        virtual_span: d.virtual_span,
                        template: None,
                    }
                }))
                .collect(),
            source_bytes,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn generic(text: &str) -> CheckedProgram {
        crate::compile_with_profile(
            text,
            &crate::Limits::default(),
            crate::check::LanguageProfile::AnnotatedGenericsExperiment0,
        )
        .unwrap()
    }
    fn unit(id: &str, name: &str, text: &str, routes: &[(&str, &str)]) -> modules::ModuleSource {
        modules::ModuleSource {
            id: id.into(),
            name: name.into(),
            text: text.into(),
            imports: routes
                .iter()
                .map(|(a, b)| ((*a).into(), (*b).into()))
                .collect(),
        }
    }
    #[test]
    fn equal_ast_distinct_comment_bytes_and_clone_recheck() {
        let a = crate::compile("fn main(){# alpha\n}").unwrap();
        let b = crate::compile("fn main(){# bravo\n}").unwrap();
        assert_eq!(a.program(), b.program());
        let wa = a
            .source_witness()
            .expect("source compile carries original bytes");
        let wb = b.source_witness().unwrap();
        assert_ne!(
            wa.declaration("main").unwrap().text(),
            wb.declaration("main").unwrap().text()
        );
        let clone = a.clone();
        assert!(Arc::ptr_eq(
            a.source_witness.as_ref().unwrap(),
            clone.source_witness.as_ref().unwrap()
        ));
        let rechecked =
            crate::check::check(clone.into_program(), &crate::Limits::default()).unwrap();
        assert!(rechecked.source_witness().is_none());
        assert!(crate::kir::lower(&rechecked).is_ok());
    }
    #[test]
    fn whole_input_bytes_include_comments_and_units_without_declarations() {
        let text = "# retained prefix\nfn main(){} # retained suffix";
        let checked = crate::compile(text).unwrap();
        let witness = checked.source_witness().unwrap();
        let original_unit = witness.raw_sources().next().unwrap();
        assert_eq!(original_unit.text(), text);
        assert_eq!(original_unit.source_id(), None);
        assert_eq!(original_unit.source_name(), None);
        assert_eq!(original_unit.virtual_span(), Span::new(0, text.len()));
        assert!(original_unit.routes().is_empty());
        assert_eq!(witness.root_id(), None);
        let sources = [
            unit("a", "app", "module app; fn main(){}", &[]),
            unit("b", "unused", "module unused; # exact unused unit", &[]),
        ];
        let package = modules::compile_package("a", &sources, &Default::default()).unwrap();
        let witness = package.program().source_witness().unwrap();
        assert_eq!(witness.root_id(), Some("a"));
        assert_eq!(witness.raw_sources().count(), 2);
        let unused = witness
            .raw_sources()
            .find(|s| s.source_id() == Some("b"))
            .unwrap();
        assert_eq!(unused.source_name(), Some("unused"));
        assert_eq!(unused.text(), sources[1].text);
        assert!(unused.routes().is_empty());
    }
    #[test]
    fn budgets_and_utf8_boundaries_are_checked_before_capture() {
        let text = "fn main(){# é\n}";
        let checked = crate::compile(text).unwrap();
        assert_eq!(
            SourceWitness::standalone_program(text, &checked, text.len() - 1)
                .unwrap_err()
                .code,
            "S900"
        );
        assert_eq!(
            SourceWitness::standalone_program(text, &checked, text.len())
                .unwrap()
                .source_bytes(),
            text.len()
        );
        let split = text.find('é').unwrap() + 1;
        let bad = [(0, "main", Span::new(0, split), None)];
        assert_eq!(
            SourceWitness::standalone(text, bad.into_iter(), text.len())
                .unwrap_err()
                .code,
            "S001"
        );
        let huge_name = "a".repeat(MAX_METADATA_BYTES);
        let oversized = [(0, huge_name.as_str(), Span::new(0, text.len()), None)];
        assert_eq!(
            SourceWitness::standalone(text, oversized.into_iter(), text.len())
                .unwrap_err()
                .code,
            "S900"
        );
        let exact_name = "a".repeat((MAX_METADATA_BYTES - 256 - 128) / 2);
        let exact = [(0, exact_name.as_str(), Span::new(0, text.len()), None)];
        assert!(SourceWitness::standalone(text, exact.into_iter(), text.len()).is_ok());
        for span in [
            Span::new(5, 4),
            Span::new(0, text.len() + 1),
            Span::new(usize::MAX, usize::MAX),
        ] {
            let bad = [(0, "main", span, None)];
            assert_eq!(
                SourceWitness::standalone(text, bad.into_iter(), text.len())
                    .unwrap_err()
                    .code,
                "S001"
            );
        }
    }
    #[test]
    fn erased_template_bytes_are_bound_to_the_actual_declaration_id() {
        let a = generic(
            "fn unused() effects []{} word id generic [T] where [T Copy] [T -- T] effects []{# alpha\n} fn main() effects []{1 generic.call id [i64] drop}",
        );
        let b = generic(
            "fn unused() effects []{} word id generic [T] where [T Copy] [T -- T] effects []{# bravo\n} fn main() effects []{1 generic.call id [i64] drop}",
        );
        assert_eq!(a.program(), b.program());
        let id = a.generics().unwrap().instances()[0].declaration();
        assert_eq!(id, 1);
        let wa = a.source_witness().unwrap().generic_declaration(id).unwrap();
        let wb = b.source_witness().unwrap().generic_declaration(id).unwrap();
        assert_eq!(wa.original_name(), "id");
        assert_eq!(wa.template_id(), Some(id));
        assert!(wa.text().contains("# alpha"));
        assert_ne!(wa.text(), wb.text());
        assert!(a.source_witness().unwrap().generic_declaration(0).is_none());
        assert!(
            a.source_witness()
                .unwrap()
                .declaration(a.generics().unwrap().instances()[0].symbol())
                .is_none()
        );
        let rechecked = crate::check::check_with_profile(
            a.into_program(),
            &crate::Limits::default(),
            crate::check::LanguageProfile::AnnotatedGenericsExperiment0,
        )
        .unwrap();
        assert!(rechecked.source_witness().is_none());
        assert!(rechecked.generics().is_none());
    }
    #[test]
    fn original_module_bytes_names_routes_and_spans_survive_resolution() {
        let sources = [
            unit(
                "app-id",
                "app",
                "module app; use math as m; fn main(){9 m.square println}",
                &[("math", "math-id")],
            ),
            unit(
                "math-id",
                "math",
                "module math; pub fn square(x i64)->i64{# 原文\nx x *}",
                &[],
            ),
        ];
        let package =
            modules::compile_package("app-id", &sources, &modules::ModuleLimits::default())
                .unwrap();
        let symbol = package.exported_symbol("math-id", "square").unwrap();
        let checked = package.program();
        let witness = checked.source_witness().unwrap();
        let declaration = witness.declaration(symbol).unwrap();
        assert_eq!(declaration.original_name(), "square");
        assert_eq!(declaration.resolved_name(), symbol);
        assert_eq!(declaration.source_id(), Some("math-id"));
        assert_eq!(declaration.source_name(), Some("math"));
        assert_eq!(declaration.root_id(), Some("app-id"));
        assert_eq!(declaration.local_ordinal(), 0);
        assert_eq!(declaration.text(), "fn square(x i64)->i64{# 原文\nx x *}");
        let origin = package
            .sources()
            .iter()
            .find(|s| s.id == "math-id")
            .unwrap();
        assert_eq!(
            declaration.virtual_span().start,
            origin.virtual_span.start + declaration.local_span().start
        );
        assert_eq!(
            declaration.virtual_span().end,
            origin.virtual_span.start + declaration.local_span().end
        );
        let main = witness.declaration("main").unwrap();
        assert_eq!(main.unit_routes(), &[("math".into(), "math-id".into())]);
        assert_eq!(main.source_id(), Some("app-id"));
        assert_eq!(
            witness.source_bytes(),
            sources.iter().map(|s| s.text.len()).sum::<usize>()
        );
        let mut altered = sources.clone();
        altered[1].text = altered[1].text.replace("原文", "新文");
        let second =
            modules::compile_package("app-id", &altered, &modules::ModuleLimits::default())
                .unwrap();
        assert_ne!(
            declaration.text(),
            second
                .program()
                .source_witness()
                .unwrap()
                .declaration(symbol)
                .unwrap()
                .text()
        );
        let rechecked =
            crate::check::check(checked.clone().into_program(), &crate::Limits::default()).unwrap();
        assert!(rechecked.source_witness().is_none());
        assert!(!rechecked.jit_leaf_module_origin);
    }
    #[test]
    fn generic_module_and_legacy_root_keep_package_origins() {
        let sources = [
            unit(
                "root",
                "app",
                "module app; use util as u; fn main() effects []{1 generic.call u.id [i64] drop}",
                &[("util", "helper")],
            ),
            unit(
                "helper",
                "util",
                "module util; pub word id generic [T] where [T Copy] [T -- T] effects []{# exact\n}",
                &[],
            ),
        ];
        let limits = modules::ModuleLimits {
            language_profile: crate::check::LanguageProfile::AnnotatedGenericsExperiment0,
            ..Default::default()
        };
        let package = modules::compile_package("root", &sources, &limits).unwrap();
        let checked = package.program();
        let id = checked.generics().unwrap().instances()[0].declaration();
        let declaration = checked
            .source_witness()
            .unwrap()
            .generic_declaration(id)
            .unwrap();
        assert_eq!(declaration.source_id(), Some("helper"));
        assert_eq!(declaration.root_id(), Some("root"));
        assert_eq!(declaration.original_name(), "id");
        assert!(declaration.text().contains("# exact"));
        let source = unit(
            "legacy-root",
            "app",
            "word id generic [T] where [T Copy] [T -- T] effects []{} fn main() effects []{1 generic.call id [i64] drop}",
            &[],
        );
        let limits = modules::ModuleLimits {
            allow_legacy_root: true,
            ..limits
        };
        let package = modules::compile_package("legacy-root", &[source], &limits).unwrap();
        let declaration = package
            .program()
            .source_witness()
            .unwrap()
            .generic_declaration(0)
            .unwrap();
        assert_eq!(declaration.root_id(), Some("legacy-root"));
        assert_eq!(declaration.source_id(), Some("legacy-root"));
        assert_eq!(declaration.virtual_span(), declaration.local_span());
    }
    #[test]
    fn configured_source_limits_remain_usable_above_incremental_arena_limit() {
        let text = format!("fn main(){{}} #{}", "a".repeat(1_048_576));
        let limits = crate::Limits {
            max_source_bytes: text.len(),
            ..Default::default()
        };
        let checked = crate::compile_with_limits(&text, &limits).unwrap();
        assert_eq!(checked.source_witness().unwrap().source_bytes(), text.len());
        assert_eq!(crate::compile(&text).unwrap_err().code, "E0001");
    }
}

#[cfg(test)]
mod record_source_witness_tests {
    use super::*;
    fn parsed() -> (String, ast::SourceProgram) {
        let text = "record # origin\n Point { x i64 } fn main() effects [] {}".to_string();
        let tokens = crate::lexer::lex(&text, &Default::default()).unwrap();
        let source = crate::parser::parse_source_with_identity(
            &tokens,
            &Default::default(),
            crate::check::LanguageProfile::DataTypesExperiment0,
            crate::digest::sha256_bytes(text.as_bytes()),
        )
        .unwrap();
        (text, source)
    }
    #[test]
    fn record_declaration_witness_preserves_real_header_and_function_ordinals() {
        let (text, source) = parsed();
        let witness = SourceWitness::standalone_generic(&text, &source, text.len()).unwrap();
        let record = witness.declaration("record Point").unwrap();
        assert_eq!(record.text(), "record # origin\n Point { x i64 }");
        assert_eq!(record.original_name(), "Point");
        assert_eq!(record.local_ordinal(), 0);
        assert_eq!(witness.declaration("main").unwrap().local_ordinal(), 0);
    }
    #[test]
    fn fabricated_record_digest_name_span_and_omitted_origin_cannot_mint_source_authority() {
        let (text, source) = parsed();
        for mutation in 0..4 {
            let mut changed = source.clone();
            match mutation {
                0 => {
                    let ast::Type::Defined(i) = changed.type_origins[0].ty else {
                        panic!()
                    };
                    let crate::type_context::TypeDefinition::Record { identity, .. } =
                        &mut changed.types.types[i]
                    else {
                        panic!()
                    };
                    identity.source_digest = [0; 32];
                }
                1 => changed.type_origins[0].name = "Other".into(),
                2 => changed.type_origins[0].span = Span::new(1, 4),
                _ => changed.type_origins.clear(),
            }
            assert_eq!(
                SourceWitness::standalone_generic(&text, &changed, text.len())
                    .unwrap_err()
                    .code,
                "S001"
            );
        }
    }
}

#[cfg(test)]
mod module_record_witness_tests {
    use super::*;
    fn fixture() -> (
        Vec<modules::ModuleSource>,
        modules::CheckedPackage,
        Vec<modules::ModuleTypeOrigin>,
    ) {
        let sources = vec![
            modules::ModuleSource { id: "a".into(), name: "app".into(),
                text: "module app; use geometry as g; record Box { p g.Point } fn main() effects [] {g.point record.new Box drop}".into(),
                imports: [("geometry".into(), "b".into())].into() },
            modules::ModuleSource { id: "b".into(), name: "geometry".into(),
                text: "# λ original\nmodule geometry; pub record Point {pub x i64,y i64} pub fn point()->Point effects [] {2 3 record.new Point}".into(),
                imports: Default::default() },
        ];
        let limits = modules::ModuleLimits {
            language_profile: crate::check::LanguageProfile::DataTypesExperiment0,
            ..Default::default()
        };
        let package = modules::compile_package("a", &sources, &limits).unwrap();
        let mut origins = Vec::new();
        for (unit_index, unit) in package.sources().iter().enumerate() {
            let source = sources.iter().find(|s| s.id == unit.id).unwrap();
            let tokens = crate::lexer::lex(&unit.text, &limits.frontend).unwrap();
            let (cursor, _) = modules::parse_header(source, &tokens, &limits).unwrap();
            for (ordinal, record) in
                crate::parser::collect_module_type_declarations(&tokens[cursor..], &limits.frontend)
                    .unwrap()
                    .into_iter()
                    .enumerate()
            {
                origins.push(modules::ModuleTypeOrigin {
                    source_id: unit.id.clone(),
                    original_name: record.name.clone(),
                    resolved_name: format!("__km_t_{unit_index}_{}", record.name),
                    local_ordinal: ordinal,
                    local_span: record.span,
                    virtual_span: Span::new(
                        record.span.start + unit.virtual_span.start,
                        record.span.end + unit.virtual_span.start,
                    ),
                    ty: ast::Type::Defined(6 + origins.len()),
                    public: record.public,
                    field_public: record.fields.iter().map(|f| f.public).collect(),
                    fields: record.fields,
                });
            }
        }
        (sources, package, origins)
    }
    #[test]
    fn module_record_witness_keeps_pub_tokens_original_utf8_and_separate_ordinals() {
        let (sources, package, origins) = fixture();
        validate_module_types(
            &sources,
            package.sources(),
            &origins,
            package.program(),
            &mut 256,
        )
        .unwrap();
        let witness = package.program().source_witness().unwrap();
        let point = witness.declaration("record __km_t_1_Point").unwrap();
        assert_eq!(point.text(), "pub record Point {pub x i64,y i64}");
        assert_eq!(point.source_id(), Some("b"));
        assert_eq!(point.local_ordinal(), 0);
        assert_eq!(
            witness
                .declaration(package.exported_symbol("b", "point").unwrap())
                .unwrap()
                .local_ordinal(),
            0
        );
        let rechecked = crate::check::check_with_profile(
            package.program().clone().into_program(),
            &Default::default(),
            crate::check::LanguageProfile::DataTypesExperiment0,
        )
        .unwrap();
        assert!(rechecked.source_witness().is_none());
    }
    #[test]
    fn module_record_witness_rejects_fabricated_origin_visibility_field_and_table_authority() {
        let (sources, package, origins) = fixture();
        for mutation in 0..16 {
            let mut changed = origins.clone();
            let mut checked = package.program().clone();
            match mutation {
                0 => changed[1].public = false,
                1 => changed[1].field_public[0] = false,
                2 => changed[1].fields[0].public = false,
                3 => changed[1].original_name = "Other".into(),
                4 => changed[1].resolved_name = "guessed".into(),
                5 => changed[1].local_ordinal = 1,
                6 => changed[1].local_span.start += 4,
                7 => changed[1].virtual_span.start += 4,
                8 => changed[1].source_id = "a".into(),
                9 => {
                    changed.pop();
                }
                10 => changed[1].fields[0].type_span.start += 1,
                11 => changed[1].fields[0].type_name = "i32".into(),
                12 => changed[1].fields[0].name_span.start += 1,
                13 => changed[1].ty = ast::Type::Defined(6),
                14 => {
                    let crate::type_context::TypeDefinition::Record { identity, .. } =
                        &mut std::sync::Arc::make_mut(&mut checked.program).types.types[7]
                    else {
                        panic!()
                    };
                    identity.source_digest = [0; 32];
                }
                _ => {
                    let crate::type_context::TypeDefinition::Record { fields, .. } =
                        &mut std::sync::Arc::make_mut(&mut checked.program).types.types[6]
                    else {
                        panic!()
                    };
                    fields[0].ty = 0;
                }
            }
            assert_eq!(
                validate_module_types(&sources, package.sources(), &changed, &checked, &mut 256)
                    .unwrap_err()
                    .code,
                "S001",
                "mutation {mutation}"
            );
        }
        let mut full_metadata = MAX_METADATA_BYTES;
        assert_eq!(
            validate_module_types(
                &sources,
                package.sources(),
                &origins,
                package.program(),
                &mut full_metadata
            )
            .unwrap_err()
            .code,
            "S900"
        );
    }
    #[test]
    fn module_record_witness_rejects_unwritten_or_retargeted_import_authority() {
        let (sources, package, origins) = fixture();
        let mut changed = sources.clone();
        changed[0].imports.clear();
        assert_eq!(
            validate_module_types(
                &changed,
                package.sources(),
                &origins,
                package.program(),
                &mut 256
            )
            .unwrap_err()
            .code,
            "S001"
        );
        changed[0].imports.insert("geometry".into(), "a".into());
        assert_eq!(
            validate_module_types(
                &changed,
                package.sources(),
                &origins,
                package.program(),
                &mut 256
            )
            .unwrap_err()
            .code,
            "S001"
        );
    }
}

#[cfg(test)]
mod constructor_witness_tests {
    use super::*;
    #[test]
    fn standalone_constructor_witness_rederives_bounds_fields_and_body_applications() {
        let text = "record Box generic [T] where [T Copy] {value T} fn main() effects [] {1 record.new Box[i64] drop true record.new Box[bool] drop}";
        let limits = crate::Limits::default();
        let profile = crate::check::LanguageProfile::DataTypesExperiment0;
        let tokens = crate::lexer::lex(text, &limits).unwrap();
        let source = crate::parser::parse_source_with_identity(
            &tokens,
            &limits,
            profile,
            crate::digest::sha256_bytes(text.as_bytes()),
        )
        .unwrap();
        let checked = crate::compile_with_profile(text, &limits, profile).unwrap();
        let final_catalogue = checked.generics().unwrap().constructors().unwrap();
        let witness = SourceWitness::standalone_generic_with_constructors(
            text,
            &source,
            final_catalogue,
            &checked.program().types,
            text.len(),
        )
        .unwrap();
        assert_eq!(
            witness.declaration("record Box").unwrap().text(),
            "record Box generic [T] where [T Copy] {value T}"
        );
        for mutation in 0..6 {
            let mut forged = source.clone();
            match mutation {
                0 => {
                    forged.constructors.declarations[0].binders[0].bounds =
                        ast::CapabilitySet::single(ast::TypeConstraint::Numeric)
                }
                1 => {
                    forged.constructors.declarations[0].fields[0].expression =
                        ast::TypeExpr::Ground(ast::Type::I64)
                }
                2 => {
                    forged.constructors.applications[0].arguments[0] =
                        ast::TypeExpr::Ground(ast::Type::I32)
                }
                3 => forged.constructors.applications[0].span.start += 1,
                4 => forged.constructors.declarations[0].public = true,
                _ => forged.constructors.declarations[0].source_digest = [0; 32],
            }
            assert_eq!(
                SourceWitness::standalone_generic_with_constructors(
                    text,
                    &forged,
                    final_catalogue,
                    &checked.program().types,
                    text.len()
                )
                .unwrap_err()
                .code,
                "S001",
                "mutation {mutation}"
            );
        }
    }
    fn fixture() -> (
        Vec<modules::ModuleSource>,
        modules::CheckedPackage,
        Vec<modules::ModuleTypeOrigin>,
        Vec<modules::ModuleConstructorOrigin>,
    ) {
        let sources=vec![
            modules::ModuleSource{id:"a".into(),name:"app".into(),text:"module app; use dep as d; fn main() effects [] {1 record.new d.Box[i64] drop true record.new d.Box[bool] drop}".into(),imports:[("dep".into(),"b".into())].into()},
            modules::ModuleSource{id:"b".into(),name:"dep".into(),text:"# λ\nmodule dep; pub record Box generic [T] where [T Copy] {pub value T}".into(),imports:Default::default()},
        ];
        let limits = modules::ModuleLimits {
            language_profile: crate::check::LanguageProfile::DataTypesExperiment0,
            ..Default::default()
        };
        let package = modules::compile_package("a", &sources, &limits).unwrap();
        let (_, types, origins, _, _) =
            modules::rederive_module_constructors(&sources, package.sources(), &limits).unwrap();
        (sources, package, types, origins)
    }
    #[test]
    fn imported_constructor_multiple_instances_have_one_exact_original_declaration() {
        let (_, package, _, _) = fixture();
        let witness = package.program().source_witness().unwrap();
        let record = witness.declaration("record __km_t_1_Box").unwrap();
        assert_eq!(
            record.text(),
            "pub record Box generic [T] where [T Copy] {pub value T}"
        );
        assert_eq!(record.local_ordinal(), 0);
        assert_eq!(record.source_id(), Some("b"));
        assert_eq!(witness.declaration("main").unwrap().local_ordinal(), 0);
        assert!(witness.declaration("record __km_t_1_Box[i64]").is_none());
        let checked = crate::check::check_with_profile(
            package.program().clone().into_program(),
            &Default::default(),
            crate::check::LanguageProfile::DataTypesExperiment0,
        )
        .unwrap();
        assert!(checked.source_witness().is_none());
    }
    #[test]
    fn forged_constructor_bounds_arguments_fields_and_origin_reject_source_authority() {
        let (sources, package, types, origins) = fixture();
        let actual = package
            .program()
            .generics()
            .unwrap()
            .constructors()
            .unwrap();
        for mutation in 0..22 {
            let mut catalogue = actual.clone();
            let mut mapped = origins.clone();
            let mut checked = package.program().clone();
            match mutation {
                0 => catalogue.declarations[0].source_digest = [0; 32],
                1 => catalogue.declarations[0].name = "Other".into(),
                2 => {
                    catalogue.declarations[0].binders[0].bounds =
                        ast::CapabilitySet::single(ast::TypeConstraint::Integer)
                }
                3 => catalogue.declarations[0].binders[0].span.start += 1,
                4 => catalogue.declarations[0].fields[0].public = false,
                5 => {
                    catalogue.declarations[0].fields[0].expression =
                        ast::TypeExpr::Ground(ast::Type::I64)
                }
                6 => catalogue.declarations[0].fields[0].expression = ast::TypeExpr::Parameter(7),
                7 => catalogue.declarations[0].fields[0].type_span.end -= 1,
                8 => catalogue.instances[0].constructor = usize::MAX,
                9 => catalogue.instances[0].arguments[0] = ast::Type::I32,
                10 => catalogue.instances[0].ty = catalogue.instances[1].ty,
                11 => {
                    catalogue.instances.pop();
                }
                12 => mapped[0].constructor = 1,
                13 => mapped[0].local_ordinal = 1,
                14 => mapped[0].local_span.start += 4,
                15 => mapped[0].resolved_name = "__km_t_0_Box".into(),
                16 => mapped[0].source_id = "a".into(),
                17 => {
                    let crate::type_context::TypeDefinition::Record { fields, .. } =
                        &mut std::sync::Arc::make_mut(&mut checked.program).types.types[6]
                    else {
                        panic!()
                    };
                    fields[0].ty = 2;
                }
                18 => {
                    catalogue.applications[0].target =
                        crate::constructors::ApplicationTarget::Nominal(usize::MAX)
                }
                19 => {
                    catalogue.applications[0].arguments[0] = ast::TypeExpr::Ground(ast::Type::I32)
                }
                20 => catalogue.applications[0].span.start += 1,
                _ => {
                    catalogue.instances[0].arguments[0] = ast::Type::I32;
                    let crate::type_context::TypeDefinition::Record { identity, fields } =
                        &mut std::sync::Arc::make_mut(&mut checked.program).types.types[6]
                    else {
                        panic!()
                    };
                    identity.arguments[0] = 1;
                    fields[0].ty = 1;
                }
            }
            assert_eq!(
                validate_module_constructors(
                    &sources,
                    package.sources(),
                    &types,
                    &mapped,
                    &catalogue,
                    &checked,
                    &mut 256
                )
                .unwrap_err()
                .code,
                "S001",
                "mutation {mutation}"
            );
        }
        let mut full_metadata = MAX_METADATA_BYTES;
        assert_eq!(
            validate_module_constructors(
                &sources,
                package.sources(),
                &types,
                &origins,
                actual,
                package.program(),
                &mut full_metadata
            )
            .unwrap_err()
            .code,
            "S900"
        );
    }
    #[test]
    fn authentic_source_digest_does_not_authenticate_unused_shared_descriptors() {
        use crate::type_context::{TypeContext, TypeDefinition};
        let text = "record Marker {value i64} fn main() effects []{42 drop}";
        let limits = crate::Limits::default();
        let tokens = crate::lexer::lex(text, &limits).unwrap();
        let parsed = crate::parser::parse_source_with_identity(
            &tokens,
            &limits,
            crate::check::LanguageProfile::DataTypesExperiment0,
            crate::digest::sha256_bytes(text.as_bytes()),
        )
        .unwrap();
        assert!(SourceWitness::standalone_generic(text, &parsed, text.len()).is_ok());
        for definition in [
            TypeDefinition::LocalShared { payload: 0 },
            TypeDefinition::LocalWeak { payload: 0 },
            TypeDefinition::AtomicShared { payload: 0 },
            TypeDefinition::AtomicWeak { payload: 0 },
            TypeDefinition::LocalUpgrade { payload: 0 },
            TypeDefinition::AtomicUpgrade { payload: 0 },
            TypeDefinition::LocalUnwrap { payload: 0 },
            TypeDefinition::AtomicUnwrap { payload: 0 },
        ] {
            let mut source = parsed.clone();
            source.types.types.push(definition);
            assert!(TypeContext::validate(&source.types, &Default::default()).is_ok());
            assert_eq!(
                SourceWitness::standalone_generic(text, &source, text.len())
                    .unwrap_err()
                    .code,
                "S001"
            );
            assert_eq!(
                SourceWitness::standalone_generic_with_constructors(
                    text,
                    &parsed,
                    &parsed.constructors,
                    &source.types,
                    text.len(),
                )
                .unwrap_err()
                .code,
                "S001"
            );
        }
    }

    #[test]
    fn genuine_payload_field_source_cannot_authenticate_shared_relationship_tags() {
        use crate::type_context::SharedHandleFamily;
        for text in [
            "record Envelope { payload Buffer<i64> } fn view(in e Envelope) -> in e.payload Buffer<i64> effects [] { e field.borrow Envelope payload in }",
            "record Envelope generic [T] where [T Copy] { payload Buffer<i64>, tag T } word view generic [T] where [T Copy] [in Envelope[T] -- in arg0.payload Buffer<i64>] effects [] { field.borrow Envelope[T] payload in }",
        ] {
            let limits = crate::Limits::default();
            let tokens = crate::lexer::lex(text, &limits).unwrap();
            let parsed = crate::parser::parse_source_with_identity(
                &tokens,
                &limits,
                crate::check::LanguageProfile::ReturnedLoansExperiment0,
                crate::digest::sha256_bytes(text.as_bytes()),
            )
            .unwrap();
            SourceWitness::standalone_generic(text, &parsed, text.len()).unwrap();
            SourceWitness::standalone_generic_with_constructors(
                text,
                &parsed,
                &parsed.constructors,
                &parsed.types,
                text.len(),
            )
            .unwrap();
            for family in [
                SharedHandleFamily::LocalStrong,
                SharedHandleFamily::LocalWeak,
                SharedHandleFamily::AtomicStrong,
                SharedHandleFamily::AtomicWeak,
            ] {
                let mut forged = parsed.clone();
                let loans = match &mut forged.declarations[0] {
                    ast::Declaration::Function(function) => &mut function.result_loans,
                    ast::Declaration::GenericWord(word) => &mut word.result_loans,
                };
                loans[0].as_mut().unwrap().path = vec![ast::LoanPathStep::SharedPayload { family }];
                assert_eq!(
                    SourceWitness::standalone_generic(text, &forged, text.len())
                        .unwrap_err()
                        .code,
                    "S001",
                );
                assert_eq!(
                    SourceWitness::standalone_generic_with_constructors(
                        text,
                        &forged,
                        &forged.constructors,
                        &forged.types,
                        text.len(),
                    )
                    .unwrap_err()
                    .code,
                    "S001",
                );
            }
        }
    }
}

#[cfg(test)]
mod cpu_source_witness_tests {
    use super::*;

    fn parsed(text: &str) -> ast::SourceProgram {
        let limits = crate::Limits::default();
        let tokens = crate::lexer::lex(text, &limits).unwrap();
        crate::parser::parse_source_with_identity(
            &tokens,
            &limits,
            crate::check::LanguageProfile::CpuConcurrencyExperiment0,
            crate::digest::sha256_bytes(text.as_bytes()),
        )
        .unwrap()
    }

    #[test]
    fn cpu_witness_binds_control_tables_and_complete_capture_source() {
        let text = "fn worker(x i64)->i64 effects []{x} fn sink(take h Task[worker []]) effects []{h drop} fn main() effects []{1 task.scope s {2 task.spawn s worker [] drop}}";
        let original = parsed(text);
        SourceWitness::standalone_generic(text, &original, text.len()).unwrap();
        for mutation in 0..6 {
            let mut forged = original.clone();
            match mutation {
                0 => forged.controls[0] = ast::ControlType::TaskError,
                1 => forged.control_expressions[0] = ast::ControlExpr::TaskError,
                2 => {
                    let ast::ControlType::Task(worker) = &mut forged.controls[0] else {
                        panic!()
                    };
                    worker.callee = "sink".into();
                }
                3 => {
                    let ast::Declaration::Function(main) = &mut forged.declarations[2] else {
                        panic!()
                    };
                    let ast::NodeKind::Cpu(ast::CpuOperation::Scope { body, .. }) =
                        &mut main.body[1].kind
                    else {
                        panic!()
                    };
                    let ast::NodeKind::Cpu(ast::CpuOperation::Spawn { worker, .. }) =
                        &mut body[1].kind
                    else {
                        panic!()
                    };
                    worker
                        .type_arguments
                        .push(ast::TypeExpr::Ground(ast::Type::I64));
                }
                4 => forged.controls.clear(),
                _ => forged.control_expressions.clear(),
            }
            assert_eq!(
                SourceWitness::standalone_generic(text, &forged, text.len())
                    .unwrap_err()
                    .code,
                "S001",
            );
        }
    }

    #[test]
    fn cpu_witness_checks_omitted_nested_source_not_a_snippet() {
        let text = "fn main() effects []{1 task.scope s {trap task.join.match {} {} {1 task.scope inner {task.cancel inner}}}}";
        let mut source = parsed(text);
        SourceWitness::standalone_generic(text, &source, text.len()).unwrap();
        let ast::Declaration::Function(main) = &mut source.declarations[0] else {
            panic!()
        };
        let ast::NodeKind::Cpu(ast::CpuOperation::Scope { body, .. }) = &mut main.body[1].kind
        else {
            panic!()
        };
        let ast::NodeKind::Cpu(ast::CpuOperation::Match { arms, .. }) = &mut body[1].kind else {
            panic!()
        };
        arms[2].clear();
        assert_eq!(
            SourceWitness::standalone_generic(text, &source, text.len())
                .unwrap_err()
                .code,
            "S001",
        );
    }
}
